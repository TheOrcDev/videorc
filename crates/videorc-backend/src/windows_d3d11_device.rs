use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Instant;

use crate::windows_displays::WindowsScreenId;

const D3D11_MAX_TEXTURE_DIMENSION: u32 = 16_384;
const D3D11_MAX_TEXTURES_PER_FORMAT: usize = 8;
/// NV12 gets a deeper ceiling than BGRA: a Record encoder queues a time
/// budget of inputs, 12 at 60 fps (#1042). 16 NV12 textures are about 50 MB
/// at 1080p and 200 MB at 4K.
pub(crate) const D3D11_MAX_NV12_TEXTURES: usize = 16;
const D3D11_MAX_MEDIA_QUEUE_CAPACITY: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct DxgiAdapterLuid(u64);

impl DxgiAdapterLuid {
    pub(crate) const fn from_u64(value: u64) -> Self {
        Self(value)
    }

    pub(crate) const fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for DxgiAdapterLuid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:016x}", self.0)
    }
}

/// The chosen monitor, and the output it was on when a session began. Only the
/// monitor says which screen to capture: every open looks it up again
/// (`windows_d3d11_capture::bind_selected_output`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsDxgiOutputSelection {
    pub(crate) screen: WindowsScreenId,
    /// The adapter the media device runs on: the monitor's own, unless its
    /// encoder can't start ([`Self::on_adapter`]).
    pub(crate) adapter_luid: DxgiAdapterLuid,
    /// The adapter that drives the monitor.
    pub(crate) monitor_adapter_luid: DxgiAdapterLuid,
    /// The monitor's output on `monitor_adapter_luid`.
    pub(crate) output_index: u32,
}

impl WindowsDxgiOutputSelection {
    /// The same monitor with the media device on `adapter_luid` (#3619).
    pub(crate) const fn on_adapter(self, adapter_luid: DxgiAdapterLuid) -> Self {
        Self {
            adapter_luid,
            ..self
        }
    }

    /// The media device runs on another adapter than the one that drives the
    /// monitor. Desktop Duplication needs the monitor's own; Windows Graphics
    /// Capture reads it from any.
    pub(crate) const fn crosses_adapters(&self) -> bool {
        self.adapter_luid.as_u64() != self.monitor_adapter_luid.as_u64()
    }

    /// The chosen monitor's output right now.
    #[cfg(all(target_os = "windows", not(test)))]
    pub(crate) fn resolve(screen_id: &str) -> Result<Self, WindowsD3d11Error> {
        let screen = Self::parse_screen(screen_id)?;
        let display = crate::windows_displays::lookup(screen).map_err(|error| {
            WindowsD3d11Error::new(WindowsD3d11ErrorCode::OutputNotFound, error.to_string())
        })?;
        Ok(Self {
            screen,
            adapter_luid: DxgiAdapterLuid::from_u64(display.adapter_luid),
            monitor_adapter_luid: DxgiAdapterLuid::from_u64(display.adapter_luid),
            output_index: display.output_index,
        })
    }

    /// Tests name an output by its numbers; they never open it.
    #[cfg(any(test, not(target_os = "windows")))]
    pub(crate) fn resolve(screen_id: &str) -> Result<Self, WindowsD3d11Error> {
        let screen = Self::parse_screen(screen_id)?;
        let numbers = screen_id
            .strip_prefix("screen:dxgi:")
            .and_then(|value| value.rsplit_once(':'))
            .and_then(|(luid, index)| {
                Some((u64::from_str_radix(luid, 16).ok()?, index.parse().ok()?))
            });
        let Some((adapter_luid, output_index)) = numbers else {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::OutputNotFound,
                "the chosen monitor is not attached",
            ));
        };
        Ok(Self {
            screen,
            adapter_luid: DxgiAdapterLuid::from_u64(adapter_luid),
            monitor_adapter_luid: DxgiAdapterLuid::from_u64(adapter_luid),
            output_index,
        })
    }

    fn parse_screen(screen_id: &str) -> Result<WindowsScreenId, WindowsD3d11Error> {
        WindowsScreenId::parse(screen_id).ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidScreenId,
                "screen ID does not name a Windows monitor",
            )
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum WindowsD3d11TextureFormat {
    Bgra8Unorm,
    Nv12,
}

impl WindowsD3d11TextureFormat {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Bgra8Unorm => "bgra8-unorm",
            Self::Nv12 => "nv12",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11TextureDimensions {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl WindowsD3d11TextureDimensions {
    fn validate(width: u32, height: u32) -> Result<Self, WindowsD3d11Error> {
        if width == 0 || height == 0 {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                "texture dimensions must be non-zero",
            ));
        }
        if width > D3D11_MAX_TEXTURE_DIMENSION || height > D3D11_MAX_TEXTURE_DIMENSION {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                format!(
                    "texture dimensions {width}x{height} exceed the D3D11 2D limit of {D3D11_MAX_TEXTURE_DIMENSION}"
                ),
            ));
        }
        Ok(Self { width, height })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11BgraTextureDescriptor {
    dimensions: WindowsD3d11TextureDimensions,
}

impl WindowsD3d11BgraTextureDescriptor {
    pub(crate) fn new(width: u32, height: u32) -> Result<Self, WindowsD3d11Error> {
        Ok(Self {
            dimensions: WindowsD3d11TextureDimensions::validate(width, height)?,
        })
    }

    pub(crate) const fn dimensions(self) -> WindowsD3d11TextureDimensions {
        self.dimensions
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11Nv12TextureDescriptor {
    dimensions: WindowsD3d11TextureDimensions,
}

impl WindowsD3d11Nv12TextureDescriptor {
    pub(crate) fn new(width: u32, height: u32) -> Result<Self, WindowsD3d11Error> {
        let dimensions = WindowsD3d11TextureDimensions::validate(width, height)?;
        if !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                "NV12 texture dimensions must both be even",
            ));
        }
        Ok(Self { dimensions })
    }

    pub(crate) const fn dimensions(self) -> WindowsD3d11TextureDimensions {
        self.dimensions
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11TexturePoolConfig {
    /// Desktop-capture BGRA resources.
    pub(crate) bgra: WindowsD3d11BgraTextureDescriptor,
    pub(crate) bgra_slots: usize,
    /// Primary encoded NV12 resources.
    pub(crate) nv12: WindowsD3d11Nv12TextureDescriptor,
    pub(crate) nv12_slots: usize,
    /// Independently sized compositor-preview resources. `None` preserves the
    /// legacy single-BGRA-dimension constructor.
    preview_bgra: Option<WindowsD3d11BgraTextureDescriptor>,
    preview_bgra_slots: usize,
    /// Independently sized auxiliary encoded resources.
    auxiliary_nv12: Option<WindowsD3d11Nv12TextureDescriptor>,
    auxiliary_nv12_slots: usize,
}

impl WindowsD3d11TexturePoolConfig {
    pub(crate) fn new(
        bgra: WindowsD3d11BgraTextureDescriptor,
        bgra_slots: usize,
        nv12: WindowsD3d11Nv12TextureDescriptor,
        nv12_slots: usize,
    ) -> Result<Self, WindowsD3d11Error> {
        validate_pool_size("BGRA", bgra_slots, D3D11_MAX_TEXTURES_PER_FORMAT)?;
        validate_pool_size("NV12", nv12_slots, D3D11_MAX_NV12_TEXTURES)?;
        Ok(Self {
            bgra,
            bgra_slots,
            nv12,
            nv12_slots,
            preview_bgra: None,
            preview_bgra_slots: 0,
            auxiliary_nv12: None,
            auxiliary_nv12_slots: 0,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dimension_keyed(
        capture_bgra: WindowsD3d11BgraTextureDescriptor,
        capture_bgra_slots: usize,
        preview_bgra: WindowsD3d11BgraTextureDescriptor,
        preview_bgra_slots: usize,
        primary_nv12: WindowsD3d11Nv12TextureDescriptor,
        primary_nv12_slots: usize,
        auxiliary_nv12: Option<(WindowsD3d11Nv12TextureDescriptor, usize)>,
    ) -> Result<Self, WindowsD3d11Error> {
        validate_pool_size(
            "capture BGRA",
            capture_bgra_slots,
            D3D11_MAX_TEXTURES_PER_FORMAT,
        )?;
        validate_pool_size(
            "preview BGRA",
            preview_bgra_slots,
            D3D11_MAX_TEXTURES_PER_FORMAT,
        )?;
        validate_pool_size("primary NV12", primary_nv12_slots, D3D11_MAX_NV12_TEXTURES)?;
        let (auxiliary_nv12, auxiliary_nv12_slots) = match auxiliary_nv12 {
            Some((descriptor, slots)) => {
                validate_pool_size("auxiliary NV12", slots, D3D11_MAX_NV12_TEXTURES)?;
                (Some(descriptor), slots)
            }
            None => (None, 0),
        };
        validate_combined_pool_size(
            "BGRA",
            capture_bgra_slots,
            preview_bgra_slots,
            D3D11_MAX_TEXTURES_PER_FORMAT,
        )?;
        validate_combined_pool_size(
            "NV12",
            primary_nv12_slots,
            auxiliary_nv12_slots,
            D3D11_MAX_NV12_TEXTURES,
        )?;
        Ok(Self {
            bgra: capture_bgra,
            bgra_slots: capture_bgra_slots,
            nv12: primary_nv12,
            nv12_slots: primary_nv12_slots,
            preview_bgra: Some(preview_bgra),
            preview_bgra_slots,
            auxiliary_nv12,
            auxiliary_nv12_slots,
        })
    }

    fn buckets(self) -> Vec<WindowsD3d11TexturePoolBucket> {
        let mut buckets = Vec::with_capacity(4);
        add_pool_bucket(
            &mut buckets,
            WindowsD3d11TextureFormat::Bgra8Unorm,
            self.bgra.dimensions(),
            self.bgra_slots,
        );
        if let Some(preview) = self.preview_bgra {
            add_pool_bucket(
                &mut buckets,
                WindowsD3d11TextureFormat::Bgra8Unorm,
                preview.dimensions(),
                self.preview_bgra_slots,
            );
        }
        add_pool_bucket(
            &mut buckets,
            WindowsD3d11TextureFormat::Nv12,
            self.nv12.dimensions(),
            self.nv12_slots,
        );
        if let Some(auxiliary) = self.auxiliary_nv12 {
            add_pool_bucket(
                &mut buckets,
                WindowsD3d11TextureFormat::Nv12,
                auxiliary.dimensions(),
                self.auxiliary_nv12_slots,
            );
        }
        buckets
    }

    fn total_slots(self) -> usize {
        self.buckets().iter().map(|bucket| bucket.slots).sum()
    }

    fn capture_bgra_dimensions(self) -> WindowsD3d11TextureDimensions {
        self.bgra.dimensions()
    }

    fn preview_bgra_dimensions(self) -> WindowsD3d11TextureDimensions {
        self.preview_bgra
            .map(WindowsD3d11BgraTextureDescriptor::dimensions)
            .unwrap_or_else(|| self.bgra.dimensions())
    }

    fn slot_capacity(
        self,
        format: WindowsD3d11TextureFormat,
        dimensions: WindowsD3d11TextureDimensions,
    ) -> usize {
        self.buckets()
            .into_iter()
            .find(|bucket| bucket.format == format && bucket.dimensions == dimensions)
            .map(|bucket| bucket.slots)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowsD3d11TexturePoolBucket {
    format: WindowsD3d11TextureFormat,
    dimensions: WindowsD3d11TextureDimensions,
    slots: usize,
}

fn add_pool_bucket(
    buckets: &mut Vec<WindowsD3d11TexturePoolBucket>,
    format: WindowsD3d11TextureFormat,
    dimensions: WindowsD3d11TextureDimensions,
    slots: usize,
) {
    if let Some(bucket) = buckets
        .iter_mut()
        .find(|bucket| bucket.format == format && bucket.dimensions == dimensions)
    {
        bucket.slots += slots;
    } else {
        buckets.push(WindowsD3d11TexturePoolBucket {
            format,
            dimensions,
            slots,
        });
    }
}

fn validate_pool_size(label: &str, slots: usize, ceiling: usize) -> Result<(), WindowsD3d11Error> {
    if !(1..=ceiling).contains(&slots) {
        return Err(WindowsD3d11Error::new(
            WindowsD3d11ErrorCode::InvalidTextureDescriptor,
            format!("{label} texture pool size must be between 1 and {ceiling}"),
        ));
    }
    Ok(())
}

fn validate_combined_pool_size(
    label: &str,
    first: usize,
    second: usize,
    ceiling: usize,
) -> Result<(), WindowsD3d11Error> {
    let combined = first.checked_add(second).ok_or_else(|| {
        WindowsD3d11Error::new(
            WindowsD3d11ErrorCode::InvalidTextureDescriptor,
            format!("{label} texture pool size overflowed"),
        )
    })?;
    if combined > ceiling {
        return Err(WindowsD3d11Error::new(
            WindowsD3d11ErrorCode::InvalidTextureDescriptor,
            format!("combined {label} texture pool size must not exceed {ceiling}"),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11ErrorCode {
    InvalidScreenId,
    AdapterNotFound,
    OutputNotFound,
    SoftwareAdapter,
    ComInitializationFailed,
    DeviceCreationFailed,
    FenceUnavailable,
    InvalidTextureDescriptor,
    TextureCreationFailed,
    TexturePoolExhausted,
    FenceTimelineViolation,
    AdapterMismatch,
    GenerationClosing,
    GenerationExhausted,
    StaleGeneration,
    InvalidLease,
    RoleNotHeld,
    CommandQueueFull,
    CommandChannelClosed,
    ResponseTimeout,
    CaptureUnavailable,
    CompositorUnavailable,
    EncoderUnavailable,
    EncoderBackpressure,
    UnsupportedCapability,
    DeviceLost,
}

impl WindowsD3d11ErrorCode {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidScreenId => "d3d11-invalid-screen-id",
            Self::AdapterNotFound => "d3d11-adapter-not-found",
            Self::OutputNotFound => "d3d11-output-not-found",
            Self::SoftwareAdapter => "d3d11-software-adapter",
            Self::ComInitializationFailed => "d3d11-com-initialization-failed",
            Self::DeviceCreationFailed => "d3d11-device-creation-failed",
            Self::FenceUnavailable => "d3d11-fence-unavailable",
            Self::InvalidTextureDescriptor => "d3d11-invalid-texture-descriptor",
            Self::TextureCreationFailed => "d3d11-texture-creation-failed",
            Self::TexturePoolExhausted => "d3d11-texture-pool-exhausted",
            Self::FenceTimelineViolation => "d3d11-fence-timeline-violation",
            Self::AdapterMismatch => "d3d11-adapter-mismatch",
            Self::GenerationClosing => "d3d11-generation-closing",
            Self::GenerationExhausted => "d3d11-generation-exhausted",
            Self::StaleGeneration => "d3d11-stale-generation",
            Self::InvalidLease => "d3d11-invalid-lease",
            Self::RoleNotHeld => "d3d11-role-not-held",
            Self::CommandQueueFull => "d3d11-command-queue-full",
            Self::CommandChannelClosed => "d3d11-command-channel-closed",
            Self::ResponseTimeout => "d3d11-response-timeout",
            Self::CaptureUnavailable => "d3d11-capture-unavailable",
            Self::CompositorUnavailable => "d3d11-compositor-unavailable",
            Self::EncoderUnavailable => "d3d11-encoder-unavailable",
            Self::EncoderBackpressure => "d3d11-encoder-backpressure",
            Self::UnsupportedCapability => "d3d11-unsupported-capability",
            Self::DeviceLost => "d3d11-device-lost",
        }
    }
}

impl fmt::Display for WindowsD3d11ErrorCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {detail}")]
pub(crate) struct WindowsD3d11Error {
    pub(crate) code: WindowsD3d11ErrorCode,
    pub(crate) detail: String,
}

impl WindowsD3d11Error {
    pub(crate) fn new(code: WindowsD3d11ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsD3d11PreviewStatusAuthority {
    Error,
    Presenter,
    Missing,
}

#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_preview_status_authority(
    has_last_error: bool,
    has_presenter: bool,
) -> WindowsD3d11PreviewStatusAuthority {
    if has_last_error {
        WindowsD3d11PreviewStatusAuthority::Error
    } else if has_presenter {
        WindowsD3d11PreviewStatusAuthority::Presenter
    } else {
        WindowsD3d11PreviewStatusAuthority::Missing
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum WindowsD3d11MediaRole {
    Compositor,
    Preview,
    Record,
    Stream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct WindowsD3d11TextureLeaseId(u64);

impl WindowsD3d11TextureLeaseId {
    pub(crate) const fn from_u64(value: u64) -> Self {
        Self(value)
    }

    pub(crate) const fn as_u64(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct WindowsD3d11TextureSlotId(u16);

impl WindowsD3d11TextureSlotId {
    pub(crate) const fn as_u16(self) -> u16 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11SynchronizationToken {
    pub(crate) generation: u64,
    pub(crate) fence_value: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11ProducerTextureLease {
    pub(crate) generation: u64,
    pub(crate) lease_id: WindowsD3d11TextureLeaseId,
    pub(crate) slot_id: WindowsD3d11TextureSlotId,
    pub(crate) format: WindowsD3d11TextureFormat,
    pub(crate) dimensions: WindowsD3d11TextureDimensions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsD3d11PublishedTextureLease {
    pub(crate) generation: u64,
    pub(crate) lease_id: WindowsD3d11TextureLeaseId,
    pub(crate) slot_id: WindowsD3d11TextureSlotId,
    pub(crate) format: WindowsD3d11TextureFormat,
    pub(crate) dimensions: WindowsD3d11TextureDimensions,
    pub(crate) synchronization: WindowsD3d11SynchronizationToken,
    pub(crate) consumers: BTreeSet<WindowsD3d11MediaRole>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11LeaseRelease {
    pub(crate) generation: u64,
    pub(crate) lease_id: WindowsD3d11TextureLeaseId,
    pub(crate) role: WindowsD3d11MediaRole,
}

/// Shared ownership for the media-thread wake event. Client and texture-ticket
/// clones can outlive the media thread's command loop during cancellation, so
/// the kernel HANDLE must remain valid until the last possible signaler drops.
#[cfg(target_os = "windows")]
struct WindowsD3d11WakeEvent(windows::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl WindowsD3d11WakeEvent {
    fn create() -> Result<Self, WindowsD3d11Error> {
        use windows::Win32::System::Threading::CreateEventW;
        use windows::core::PCWSTR;

        // SAFETY: unnamed auto-reset event with default security.
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map(Self)
            .map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceCreationFailed,
                    format!("creating D3D11 media command event failed: {error}"),
                )
            })
    }

    fn signal(&self) -> Result<(), WindowsD3d11Error> {
        use windows::Win32::System::Threading::SetEvent;

        // SAFETY: Arc ownership keeps the event alive through this call.
        unsafe { SetEvent(self.0) }.map_err(|error| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::CommandChannelClosed,
                format!("signaling D3D11 media command event failed: {error}"),
            )
        })
    }

    /// Returns once signalled (also if that came first), or after `limit`.
    fn wait(&self, limit: std::time::Duration) {
        use windows::Win32::System::Threading::WaitForSingleObject;

        let limit = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: the event outlives the wait.
        let _ = unsafe { WaitForSingleObject(self.0, limit) };
    }
}

#[cfg(target_os = "windows")]
impl Drop for WindowsD3d11WakeEvent {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;

        // SAFETY: this final Arc owner closes the event exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// Win32 event handles may be waited/signaled from any thread. Access is only
// through SetEvent/MsgWaitForMultipleObjectsEx and final Arc-owned close.
#[cfg(target_os = "windows")]
unsafe impl Send for WindowsD3d11WakeEvent {}
#[cfg(target_os = "windows")]
unsafe impl Sync for WindowsD3d11WakeEvent {}

#[derive(Clone)]
pub(crate) struct WindowsD3d11TextureLeaseReleaseSender {
    sender: SyncSender<WindowsD3d11LeaseRelease>,
    #[cfg(target_os = "windows")]
    wake_event: Option<Arc<WindowsD3d11WakeEvent>>,
    failed_releases: Arc<AtomicU64>,
}

impl fmt::Debug for WindowsD3d11TextureLeaseReleaseSender {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WindowsD3d11TextureLeaseReleaseSender")
            .field("bounded", &true)
            .field("failed_releases", &self.failed_release_count())
            .finish()
    }
}

impl WindowsD3d11TextureLeaseReleaseSender {
    pub(crate) fn bounded(
        capacity: usize,
    ) -> Result<(Self, Receiver<WindowsD3d11LeaseRelease>), WindowsD3d11Error> {
        if !(1..=D3D11_MAX_MEDIA_QUEUE_CAPACITY).contains(&capacity) {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                format!(
                    "lease release queue capacity must be between 1 and {D3D11_MAX_MEDIA_QUEUE_CAPACITY}"
                ),
            ));
        }
        let (sender, receiver) = mpsc::sync_channel(capacity);
        Ok((
            Self {
                sender,
                #[cfg(target_os = "windows")]
                wake_event: None,
                failed_releases: Arc::new(AtomicU64::new(0)),
            },
            receiver,
        ))
    }

    #[cfg(target_os = "windows")]
    fn with_wake_event(mut self, wake_event: Arc<WindowsD3d11WakeEvent>) -> Self {
        self.wake_event = Some(wake_event);
        self
    }

    fn try_release(&self, release: WindowsD3d11LeaseRelease) {
        if self.sender.try_send(release).is_err() {
            self.failed_releases.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.wake();
    }

    pub(crate) fn failed_release_count(&self) -> u64 {
        self.failed_releases.load(Ordering::Relaxed)
    }

    fn wake(&self) {
        #[cfg(target_os = "windows")]
        if let Some(wake_event) = self.wake_event.as_ref() {
            // A failed signal after shutdown is harmless: the dropped release
            // remains fail-closed and cannot be recycled by another generation.
            let _ = wake_event.signal();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11TextureLeaseMetadata {
    pub(crate) generation: u64,
    pub(crate) lease_id: WindowsD3d11TextureLeaseId,
    pub(crate) adapter_luid: DxgiAdapterLuid,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: WindowsD3d11TextureFormat,
    pub(crate) sequence: u64,
    pub(crate) synchronization: WindowsD3d11SynchronizationToken,
    pub(crate) role: WindowsD3d11MediaRole,
}

#[derive(Clone)]
pub(crate) struct WindowsD3d11TextureLeaseTicket {
    inner: Arc<WindowsD3d11TextureLeaseTicketInner>,
}

struct WindowsD3d11TextureLeaseTicketInner {
    metadata: WindowsD3d11TextureLeaseMetadata,
    release_sender: WindowsD3d11TextureLeaseReleaseSender,
}

impl Drop for WindowsD3d11TextureLeaseTicketInner {
    fn drop(&mut self) {
        self.release_sender.try_release(WindowsD3d11LeaseRelease {
            generation: self.metadata.generation,
            lease_id: self.metadata.lease_id,
            role: self.metadata.role,
        });
    }
}

impl fmt::Debug for WindowsD3d11TextureLeaseTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WindowsD3d11TextureLeaseTicket")
            .field("metadata", &self.inner.metadata)
            .finish_non_exhaustive()
    }
}

impl WindowsD3d11TextureLeaseTicket {
    pub(crate) fn new(
        metadata: WindowsD3d11TextureLeaseMetadata,
        release_sender: WindowsD3d11TextureLeaseReleaseSender,
    ) -> Result<Self, WindowsD3d11Error> {
        if metadata.generation == 0
            || metadata.lease_id.as_u64() == 0
            || metadata.synchronization.generation != metadata.generation
            || metadata.synchronization.fence_value == 0
            || metadata.width == 0
            || metadata.height == 0
        {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "D3D11 export ticket metadata is incomplete or generation-mismatched",
            ));
        }
        Ok(Self {
            inner: Arc::new(WindowsD3d11TextureLeaseTicketInner {
                metadata,
                release_sender,
            }),
        })
    }

    pub(crate) fn metadata(&self) -> WindowsD3d11TextureLeaseMetadata {
        self.inner.metadata
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowsD3d11FenceTimeline {
    last_signaled: u64,
    completed: u64,
}

impl WindowsD3d11FenceTimeline {
    const fn new() -> Self {
        Self {
            last_signaled: 0,
            completed: 0,
        }
    }

    fn reserve_signal(&mut self) -> Result<u64, WindowsD3d11Error> {
        let value = self.last_signaled.checked_add(1).ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::FenceTimelineViolation,
                "D3D11 fence timeline was exhausted",
            )
        })?;
        self.last_signaled = value;
        Ok(value)
    }

    fn observe_completed(&mut self, value: u64) -> Result<(), WindowsD3d11Error> {
        if value < self.completed || value > self.last_signaled {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::FenceTimelineViolation,
                format!(
                    "completed fence value {value} is outside [{}, {}]",
                    self.completed, self.last_signaled
                ),
            ));
        }
        self.completed = value;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WindowsD3d11TextureSlotPhase {
    Free {
        reusable_after_fence: u64,
    },
    Writing {
        lease_id: WindowsD3d11TextureLeaseId,
    },
    Published {
        lease_id: WindowsD3d11TextureLeaseId,
        fence_value: u64,
        pending_roles: BTreeSet<WindowsD3d11MediaRole>,
        /// When the producer published it; each role's release measures its
        /// hold from here (#1042).
        published_at: Instant,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WindowsD3d11TextureSlotState {
    slot_id: WindowsD3d11TextureSlotId,
    format: WindowsD3d11TextureFormat,
    dimensions: WindowsD3d11TextureDimensions,
    phase: WindowsD3d11TextureSlotPhase,
}

/// Who held the slots of a bucket that an acquire found exhausted (#1042).
/// Each field sums, over every exhaustion, the slots in that state; a slot
/// published to two roles counts once per role still holding it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11TexturePoolHolders {
    /// Acquired by a producer that had not yet published it.
    pub(crate) writing: u64,
    pub(crate) compositor: u64,
    pub(crate) preview: u64,
    pub(crate) record: u64,
    pub(crate) stream: u64,
    /// Released by every role, but its GPU fence had not completed.
    pub(crate) awaiting_fence: u64,
}

/// How long one consumer role held its published textures (#1042).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11RoleHoldStats {
    pub(crate) releases: u64,
    pub(crate) total_micros: u64,
    pub(crate) max_micros: u64,
}

impl WindowsD3d11RoleHoldStats {
    fn observe(&mut self, micros: u64) {
        self.releases = self.releases.saturating_add(1);
        self.total_micros = self.total_micros.saturating_add(micros);
        self.max_micros = self.max_micros.max(micros);
    }

    pub(crate) fn mean_micros(self) -> Option<u64> {
        (self.releases > 0).then(|| self.total_micros / self.releases)
    }
}

/// Per-stage evidence for texture-pool pressure (#1042): which format ran
/// out, who held that bucket when it did, and how long each consumer role
/// keeps a texture between publication and release.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11TexturePoolDiagnostics {
    pub(crate) bgra_exhaustions: u64,
    pub(crate) nv12_exhaustions: u64,
    pub(crate) holders: WindowsD3d11TexturePoolHolders,
    pub(crate) compositor_hold: WindowsD3d11RoleHoldStats,
    pub(crate) preview_hold: WindowsD3d11RoleHoldStats,
    pub(crate) record_hold: WindowsD3d11RoleHoldStats,
    pub(crate) stream_hold: WindowsD3d11RoleHoldStats,
}

impl WindowsD3d11TexturePoolDiagnostics {
    fn role_hold_mut(&mut self, role: WindowsD3d11MediaRole) -> &mut WindowsD3d11RoleHoldStats {
        match role {
            WindowsD3d11MediaRole::Compositor => &mut self.compositor_hold,
            WindowsD3d11MediaRole::Preview => &mut self.preview_hold,
            WindowsD3d11MediaRole::Record => &mut self.record_hold,
            WindowsD3d11MediaRole::Stream => &mut self.stream_hold,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct WindowsD3d11BoundedTexturePool {
    generation: u64,
    slots: Vec<WindowsD3d11TextureSlotState>,
    next_lease_id: u64,
    timeline: WindowsD3d11FenceTimeline,
    pressure_events: u64,
    diagnostics: WindowsD3d11TexturePoolDiagnostics,
}

impl WindowsD3d11BoundedTexturePool {
    pub(crate) fn new(
        generation: u64,
        config: WindowsD3d11TexturePoolConfig,
    ) -> Result<Self, WindowsD3d11Error> {
        if generation == 0 {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                "D3D11 generation zero is reserved",
            ));
        }
        let buckets = config.buckets();
        let total_slots = config.total_slots();
        let mut slots = Vec::with_capacity(total_slots);
        for bucket in buckets {
            for _ in 0..bucket.slots {
                let slot_id = u16::try_from(slots.len()).map_err(|error| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                        format!("texture slot index overflowed: {error}"),
                    )
                })?;
                slots.push(WindowsD3d11TextureSlotState {
                    slot_id: WindowsD3d11TextureSlotId(slot_id),
                    format: bucket.format,
                    dimensions: bucket.dimensions,
                    phase: WindowsD3d11TextureSlotPhase::Free {
                        reusable_after_fence: 0,
                    },
                });
            }
        }
        Ok(Self {
            generation,
            slots,
            next_lease_id: 1,
            timeline: WindowsD3d11FenceTimeline::new(),
            pressure_events: 0,
            diagnostics: WindowsD3d11TexturePoolDiagnostics::default(),
        })
    }

    pub(crate) fn acquire_for_write(
        &mut self,
        format: WindowsD3d11TextureFormat,
    ) -> Result<WindowsD3d11ProducerTextureLease, WindowsD3d11Error> {
        let dimensions = self
            .slots
            .iter()
            .find(|slot| slot.format == format)
            .map(|slot| slot.dimensions)
            .ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                    format!("the bounded pool has no {} texture bucket", format.as_str()),
                )
            })?;
        self.acquire_for_write_dimensions(format, dimensions)
    }

    pub(crate) fn acquire_for_write_dimensions(
        &mut self,
        format: WindowsD3d11TextureFormat,
        dimensions: WindowsD3d11TextureDimensions,
    ) -> Result<WindowsD3d11ProducerTextureLease, WindowsD3d11Error> {
        let slot_index = self.slots.iter().position(|slot| {
            slot.format == format
                && slot.dimensions == dimensions
                && matches!(
                    slot.phase,
                    WindowsD3d11TextureSlotPhase::Free {
                        reusable_after_fence
                    } if reusable_after_fence <= self.timeline.completed
                )
        });
        let Some(slot_index) = slot_index else {
            self.pressure_events = self.pressure_events.saturating_add(1);
            self.record_exhaustion(format, dimensions);
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::TexturePoolExhausted,
                format!(
                    "no completed and fully released {} {}x{} texture is available",
                    format.as_str(),
                    dimensions.width,
                    dimensions.height
                ),
            ));
        };
        let lease_id = WindowsD3d11TextureLeaseId(self.next_lease_id);
        self.next_lease_id = self.next_lease_id.checked_add(1).ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "texture lease identifier space was exhausted",
            )
        })?;
        let slot = &mut self.slots[slot_index];
        slot.phase = WindowsD3d11TextureSlotPhase::Writing { lease_id };
        Ok(WindowsD3d11ProducerTextureLease {
            generation: self.generation,
            lease_id,
            slot_id: slot.slot_id,
            format,
            dimensions,
        })
    }

    pub(crate) fn capacity(&self) -> usize {
        self.slots.len()
    }

    pub(crate) fn in_use(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| !matches!(slot.phase, WindowsD3d11TextureSlotPhase::Free { .. }))
            .count()
    }

    pub(crate) const fn pressure_events(&self) -> u64 {
        self.pressure_events
    }

    pub(crate) const fn diagnostics(&self) -> WindowsD3d11TexturePoolDiagnostics {
        self.diagnostics
    }

    fn record_exhaustion(
        &mut self,
        format: WindowsD3d11TextureFormat,
        dimensions: WindowsD3d11TextureDimensions,
    ) {
        let completed = self.timeline.completed;
        let diagnostics = &mut self.diagnostics;
        match format {
            WindowsD3d11TextureFormat::Bgra8Unorm => {
                diagnostics.bgra_exhaustions = diagnostics.bgra_exhaustions.saturating_add(1);
            }
            WindowsD3d11TextureFormat::Nv12 => {
                diagnostics.nv12_exhaustions = diagnostics.nv12_exhaustions.saturating_add(1);
            }
        }
        let holders = &mut diagnostics.holders;
        for slot in self
            .slots
            .iter()
            .filter(|slot| slot.format == format && slot.dimensions == dimensions)
        {
            match &slot.phase {
                WindowsD3d11TextureSlotPhase::Free {
                    reusable_after_fence,
                } => {
                    if *reusable_after_fence > completed {
                        holders.awaiting_fence = holders.awaiting_fence.saturating_add(1);
                    }
                }
                WindowsD3d11TextureSlotPhase::Writing { .. } => {
                    holders.writing = holders.writing.saturating_add(1);
                }
                WindowsD3d11TextureSlotPhase::Published { pending_roles, .. } => {
                    for role in pending_roles {
                        let count = match role {
                            WindowsD3d11MediaRole::Compositor => &mut holders.compositor,
                            WindowsD3d11MediaRole::Preview => &mut holders.preview,
                            WindowsD3d11MediaRole::Record => &mut holders.record,
                            WindowsD3d11MediaRole::Stream => &mut holders.stream,
                        };
                        *count = count.saturating_add(1);
                    }
                }
            }
        }
    }

    pub(crate) fn cancel_write(
        &mut self,
        lease: WindowsD3d11ProducerTextureLease,
    ) -> Result<(), WindowsD3d11Error> {
        self.validate_generation(lease.generation)?;
        let slot = self.slot_mut(lease.slot_id)?;
        match slot.phase {
            WindowsD3d11TextureSlotPhase::Writing { lease_id }
                if lease_id == lease.lease_id
                    && slot.format == lease.format
                    && slot.dimensions == lease.dimensions =>
            {
                slot.phase = WindowsD3d11TextureSlotPhase::Free {
                    reusable_after_fence: 0,
                };
                Ok(())
            }
            _ => Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "producer lease does not own the requested texture slot",
            )),
        }
    }

    /// Release a destination that may contain submitted GPU commands only
    /// after publishing a synchronization fence. Signal failures leave its
    /// internal role held, quarantining the slot for device-loss teardown.
    pub(crate) fn retire_written_destination(
        &mut self,
        producer: WindowsD3d11ProducerTextureLease,
        signal: impl FnOnce(u64) -> Result<(), WindowsD3d11Error>,
    ) -> Result<(), WindowsD3d11Error> {
        let published = self.publish(producer, [WindowsD3d11MediaRole::Compositor])?;
        signal(published.synchronization.fence_value)?;
        self.release_role(WindowsD3d11LeaseRelease {
            generation: producer.generation,
            lease_id: published.lease_id,
            role: WindowsD3d11MediaRole::Compositor,
        })?;
        Ok(())
    }

    fn retire_failed_capture_write(
        &mut self,
        producer: WindowsD3d11ProducerTextureLease,
        error: WindowsD3d11Error,
        signal: impl FnOnce(u64) -> Result<(), WindowsD3d11Error>,
    ) -> WindowsD3d11Error {
        if self.still_writing(producer)
            && let Err(retirement_error) = self.retire_written_destination(producer, signal)
        {
            return retirement_error;
        }
        error
    }

    fn still_writing(&self, producer: WindowsD3d11ProducerTextureLease) -> bool {
        self.slots.get(usize::from(producer.slot_id.as_u16())).is_some_and(|slot| {
            matches!(slot.phase, WindowsD3d11TextureSlotPhase::Writing { lease_id } if lease_id == producer.lease_id)
        })
    }

    pub(crate) fn publish(
        &mut self,
        lease: WindowsD3d11ProducerTextureLease,
        consumers: impl IntoIterator<Item = WindowsD3d11MediaRole>,
    ) -> Result<WindowsD3d11PublishedTextureLease, WindowsD3d11Error> {
        self.validate_generation(lease.generation)?;
        let mut pending_roles = BTreeSet::new();
        for role in consumers {
            if !pending_roles.insert(role) {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    format!("consumer role {role:?} was requested more than once"),
                ));
            }
        }
        if pending_roles.is_empty() {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "published texture must have at least one consumer role",
            ));
        }
        let slot_index = usize::from(lease.slot_id.as_u16());
        let slot = self.slots.get(slot_index).ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "producer texture slot is outside the bounded pool",
            )
        })?;
        if !matches!(
            slot.phase,
            WindowsD3d11TextureSlotPhase::Writing { lease_id }
                if lease_id == lease.lease_id
                    && slot.format == lease.format
                    && slot.dimensions == lease.dimensions
        ) {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "producer lease is not the current writer for its texture slot",
            ));
        }
        let fence_value = self.timeline.reserve_signal()?;
        self.slots[slot_index].phase = WindowsD3d11TextureSlotPhase::Published {
            lease_id: lease.lease_id,
            fence_value,
            pending_roles: pending_roles.clone(),
            published_at: Instant::now(),
        };
        Ok(WindowsD3d11PublishedTextureLease {
            generation: self.generation,
            lease_id: lease.lease_id,
            slot_id: lease.slot_id,
            format: lease.format,
            dimensions: lease.dimensions,
            synchronization: WindowsD3d11SynchronizationToken {
                generation: self.generation,
                fence_value,
            },
            consumers: pending_roles,
        })
    }

    pub(crate) fn publish_batch(
        &mut self,
        submissions: Vec<(WindowsD3d11ProducerTextureLease, Vec<WindowsD3d11MediaRole>)>,
    ) -> Result<Vec<WindowsD3d11PublishedTextureLease>, WindowsD3d11Error> {
        if submissions.is_empty() {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "a D3D11 publication batch must contain at least one texture",
            ));
        }
        let mut trial = self.clone();
        let mut published = Vec::with_capacity(submissions.len());
        for (lease, consumers) in submissions {
            published.push(trial.publish(lease, consumers)?);
        }
        *self = trial;
        Ok(published)
    }

    pub(crate) fn validate_read_ticket(
        &self,
        metadata: WindowsD3d11TextureLeaseMetadata,
    ) -> Result<WindowsD3d11TextureSlotId, WindowsD3d11Error> {
        self.validate_generation(metadata.generation)?;
        let slot = self
            .slots
            .iter()
            .find(|slot| {
                matches!(
                    &slot.phase,
                    WindowsD3d11TextureSlotPhase::Published { lease_id, .. }
                        if *lease_id == metadata.lease_id
                )
            })
            .ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    "composition source ticket is no longer published",
                )
            })?;
        let WindowsD3d11TextureSlotPhase::Published {
            fence_value,
            pending_roles,
            ..
        } = &slot.phase
        else {
            unreachable!("published source slot was selected above");
        };
        if slot.format != metadata.format
            || slot.dimensions.width != metadata.width
            || slot.dimensions.height != metadata.height
            || *fence_value != metadata.synchronization.fence_value
            || metadata.synchronization.generation != metadata.generation
        {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "composition source ticket metadata does not match the active texture",
            ));
        }
        if !pending_roles.contains(&metadata.role) {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::RoleNotHeld,
                format!(
                    "role {:?} no longer holds composition source lease {}",
                    metadata.role,
                    metadata.lease_id.as_u64()
                ),
            ));
        }
        Ok(slot.slot_id)
    }

    pub(crate) fn release_role(
        &mut self,
        release: WindowsD3d11LeaseRelease,
    ) -> Result<bool, WindowsD3d11Error> {
        self.validate_generation(release.generation)?;
        let slot_index = self
            .slots
            .iter()
            .position(|slot| {
                matches!(
                    slot.phase,
                    WindowsD3d11TextureSlotPhase::Published { lease_id, .. }
                        if lease_id == release.lease_id
                )
            })
            .ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    "published texture lease is not active",
                )
            })?;
        let slot = &mut self.slots[slot_index];
        let WindowsD3d11TextureSlotPhase::Published {
            fence_value,
            pending_roles,
            published_at,
            ..
        } = &mut slot.phase
        else {
            unreachable!("published slot was selected above");
        };
        let held_micros = u64::try_from(published_at.elapsed().as_micros()).unwrap_or(u64::MAX);
        if !pending_roles.remove(&release.role) {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::RoleNotHeld,
                format!(
                    "role {:?} does not hold texture lease {}",
                    release.role,
                    release.lease_id.as_u64()
                ),
            ));
        }
        let reusable_after_fence = *fence_value;
        let fully_released = pending_roles.is_empty();
        self.diagnostics
            .role_hold_mut(release.role)
            .observe(held_micros);
        if fully_released {
            slot.phase = WindowsD3d11TextureSlotPhase::Free {
                reusable_after_fence,
            };
        }
        Ok(fully_released)
    }

    pub(crate) fn observe_completed_fence(
        &mut self,
        completed: u64,
    ) -> Result<(), WindowsD3d11Error> {
        self.timeline.observe_completed(completed)
    }

    pub(crate) const fn last_signaled_fence(&self) -> u64 {
        self.timeline.last_signaled
    }

    pub(crate) const fn completed_fence(&self) -> u64 {
        self.timeline.completed
    }

    fn validate_generation(&self, generation: u64) -> Result<(), WindowsD3d11Error> {
        if generation != self.generation {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                format!(
                    "texture generation {generation} does not match active generation {}",
                    self.generation
                ),
            ));
        }
        Ok(())
    }

    fn slot_mut(
        &mut self,
        slot_id: WindowsD3d11TextureSlotId,
    ) -> Result<&mut WindowsD3d11TextureSlotState, WindowsD3d11Error> {
        self.slots
            .get_mut(usize::from(slot_id.as_u16()))
            .ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    "texture slot is outside the bounded pool",
                )
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11RoleLease {
    pub(crate) generation: u64,
    pub(crate) lease_id: u64,
    pub(crate) role: WindowsD3d11MediaRole,
}

/// Keeps a running media thread alive with no role on it (#1330). A Record
/// that hands over from the Clips session holds the thread across the gap,
/// so it reuses the Clips session's thread instead of retiring it and
/// starting a new one (about 180 ms on a GTX 1650 SUPER).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11MediaHold {
    pub(crate) generation: u64,
    hold_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CoordinatorAcquireAction {
    StartMediaThread,
    ReuseMediaThread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CoordinatorReleaseAction {
    KeepMediaThread,
    DrainAndJoin {
        retired_generation: u64,
        next_generation: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CoordinatorRetireReason {
    LastRoleReleased,
    DeviceLost,
    AppShutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsD3d11CoordinatorPhase {
    Idle,
    Running {
        adapter_luid: DxgiAdapterLuid,
    },
    Closing {
        retired_generation: u64,
        reason: WindowsD3d11CoordinatorRetireReason,
    },
}

#[derive(Debug)]
pub(crate) struct WindowsD3d11MediaCoordinatorState {
    generation: u64,
    phase: WindowsD3d11CoordinatorPhase,
    next_role_lease_id: u64,
    role_leases: BTreeMap<u64, WindowsD3d11MediaRole>,
    holds: BTreeSet<u64>,
}

impl WindowsD3d11MediaCoordinatorState {
    pub(crate) fn new(initial_generation: u64) -> Result<Self, WindowsD3d11Error> {
        if initial_generation == 0 {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                "D3D11 coordinator generation zero is reserved",
            ));
        }
        Ok(Self {
            generation: initial_generation,
            phase: WindowsD3d11CoordinatorPhase::Idle,
            next_role_lease_id: 1,
            role_leases: BTreeMap::new(),
            holds: BTreeSet::new(),
        })
    }

    fn next_lease_id(&mut self) -> Result<u64, WindowsD3d11Error> {
        let lease_id = self.next_role_lease_id;
        self.next_role_lease_id = self.next_role_lease_id.checked_add(1).ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "role lease identifier space was exhausted",
            )
        })?;
        Ok(lease_id)
    }

    /// Holds the running media thread (#1330). `None` when no thread runs:
    /// there is nothing to keep, and the next acquire starts one as before.
    pub(crate) fn hold(&mut self) -> Result<Option<WindowsD3d11MediaHold>, WindowsD3d11Error> {
        if !matches!(self.phase, WindowsD3d11CoordinatorPhase::Running { .. }) {
            return Ok(None);
        }
        let hold_id = self.next_lease_id()?;
        self.holds.insert(hold_id);
        Ok(Some(WindowsD3d11MediaHold {
            generation: self.generation,
            hold_id,
        }))
    }

    /// Ends a hold. The thread retires here when nothing else uses it. A hold
    /// from a generation that already retired (device loss, shutdown, or a
    /// replaced thread) is a no-op.
    pub(crate) fn release_hold(
        &mut self,
        hold: WindowsD3d11MediaHold,
    ) -> Result<WindowsD3d11CoordinatorReleaseAction, WindowsD3d11Error> {
        if self.validate_running_generation(hold.generation).is_err()
            || !self.holds.remove(&hold.hold_id)
        {
            return Ok(WindowsD3d11CoordinatorReleaseAction::KeepMediaThread);
        }
        self.release_if_unused()
    }

    /// True while only holds keep the thread: no role uses it.
    pub(crate) fn only_held(&self) -> bool {
        matches!(self.phase, WindowsD3d11CoordinatorPhase::Running { .. })
            && self.role_leases.is_empty()
            && !self.holds.is_empty()
    }

    /// Retires a thread that only holds keep, so the next acquire starts a
    /// fresh one: the held thread cannot serve that acquire (#1330).
    pub(crate) fn retire_held(
        &mut self,
    ) -> Result<Option<WindowsD3d11CoordinatorReleaseAction>, WindowsD3d11Error> {
        if !self.only_held() {
            return Ok(None);
        }
        self.holds.clear();
        self.begin_closing(WindowsD3d11CoordinatorRetireReason::LastRoleReleased)
            .map(Some)
    }

    fn release_if_unused(
        &mut self,
    ) -> Result<WindowsD3d11CoordinatorReleaseAction, WindowsD3d11Error> {
        if !self.role_leases.is_empty() || !self.holds.is_empty() {
            return Ok(WindowsD3d11CoordinatorReleaseAction::KeepMediaThread);
        }
        self.begin_closing(WindowsD3d11CoordinatorRetireReason::LastRoleReleased)
    }

    pub(crate) fn acquire(
        &mut self,
        adapter_luid: DxgiAdapterLuid,
        role: WindowsD3d11MediaRole,
    ) -> Result<(WindowsD3d11RoleLease, WindowsD3d11CoordinatorAcquireAction), WindowsD3d11Error>
    {
        let action = match self.phase {
            WindowsD3d11CoordinatorPhase::Idle => {
                self.phase = WindowsD3d11CoordinatorPhase::Running { adapter_luid };
                WindowsD3d11CoordinatorAcquireAction::StartMediaThread
            }
            WindowsD3d11CoordinatorPhase::Running {
                adapter_luid: active_adapter,
            } if active_adapter == adapter_luid => {
                WindowsD3d11CoordinatorAcquireAction::ReuseMediaThread
            }
            WindowsD3d11CoordinatorPhase::Running {
                adapter_luid: active_adapter,
            } => {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::AdapterMismatch,
                    format!(
                        "active adapter {active_adapter} cannot serve requested adapter {adapter_luid}"
                    ),
                ));
            }
            WindowsD3d11CoordinatorPhase::Closing { .. } => {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::GenerationClosing,
                    "the previous D3D11 generation is still draining",
                ));
            }
        };
        let lease_id = self.next_lease_id()?;
        self.role_leases.insert(lease_id, role);
        Ok((
            WindowsD3d11RoleLease {
                generation: self.generation,
                lease_id,
                role,
            },
            action,
        ))
    }

    pub(crate) fn release(
        &mut self,
        lease: WindowsD3d11RoleLease,
    ) -> Result<WindowsD3d11CoordinatorReleaseAction, WindowsD3d11Error> {
        self.validate_running_generation(lease.generation)?;
        match self.role_leases.remove(&lease.lease_id) {
            Some(role) if role == lease.role => {}
            Some(role) => {
                self.role_leases.insert(lease.lease_id, role);
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    "role lease type does not match the active coordinator lease",
                ));
            }
            None => {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    "role lease is not active",
                ));
            }
        }
        self.release_if_unused()
    }

    pub(crate) fn retire_for_device_loss(
        &mut self,
        generation: u64,
    ) -> Result<WindowsD3d11CoordinatorReleaseAction, WindowsD3d11Error> {
        self.validate_running_generation(generation)?;
        self.role_leases.clear();
        self.begin_closing(WindowsD3d11CoordinatorRetireReason::DeviceLost)
    }

    /// Retires a failed generation at most once. A delayed callback from an
    /// already-retired generation is an acknowledgement, not authority to
    /// retire the replacement generation that may now be running.
    pub(crate) fn retire_for_device_loss_once(
        &mut self,
        generation: u64,
    ) -> Result<Option<WindowsD3d11CoordinatorReleaseAction>, WindowsD3d11Error> {
        if generation < self.generation {
            return Ok(None);
        }
        self.retire_for_device_loss(generation).map(Some)
    }

    pub(crate) fn retire_for_shutdown(
        &mut self,
    ) -> Result<Option<WindowsD3d11CoordinatorReleaseAction>, WindowsD3d11Error> {
        match self.phase {
            WindowsD3d11CoordinatorPhase::Idle => Ok(None),
            WindowsD3d11CoordinatorPhase::Running { .. } => {
                self.role_leases.clear();
                self.begin_closing(WindowsD3d11CoordinatorRetireReason::AppShutdown)
                    .map(Some)
            }
            WindowsD3d11CoordinatorPhase::Closing { .. } => Ok(None),
        }
    }

    pub(crate) fn finish_shutdown(
        &mut self,
        retired_generation: u64,
    ) -> Result<(), WindowsD3d11Error> {
        match self.phase {
            WindowsD3d11CoordinatorPhase::Closing {
                retired_generation: expected,
                ..
            } if expected == retired_generation => {
                self.phase = WindowsD3d11CoordinatorPhase::Idle;
                Ok(())
            }
            WindowsD3d11CoordinatorPhase::Closing {
                retired_generation: expected,
                ..
            } => Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                format!(
                    "shutdown completion for generation {retired_generation} does not match retired generation {expected}"
                ),
            )),
            _ => Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "coordinator is not waiting for a media-thread shutdown",
            )),
        }
    }

    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn active_role_count(&self, role: WindowsD3d11MediaRole) -> usize {
        self.role_leases
            .values()
            .filter(|active_role| **active_role == role)
            .count()
    }

    fn begin_closing(
        &mut self,
        reason: WindowsD3d11CoordinatorRetireReason,
    ) -> Result<WindowsD3d11CoordinatorReleaseAction, WindowsD3d11Error> {
        self.holds.clear();
        let retired_generation = self.generation;
        let next_generation = retired_generation.checked_add(1).ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::GenerationExhausted,
                "D3D11 media generation was exhausted",
            )
        })?;
        self.generation = next_generation;
        self.phase = WindowsD3d11CoordinatorPhase::Closing {
            retired_generation,
            reason,
        };
        Ok(WindowsD3d11CoordinatorReleaseAction::DrainAndJoin {
            retired_generation,
            next_generation,
        })
    }

    fn validate_running_generation(&self, generation: u64) -> Result<(), WindowsD3d11Error> {
        match self.phase {
            WindowsD3d11CoordinatorPhase::Running { .. } if generation == self.generation => Ok(()),
            WindowsD3d11CoordinatorPhase::Running { .. }
            | WindowsD3d11CoordinatorPhase::Closing { .. } => Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                format!(
                    "callback generation {generation} does not match current generation {}",
                    self.generation
                ),
            )),
            WindowsD3d11CoordinatorPhase::Idle => Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "D3D11 coordinator has no active media thread",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11MediaPumpMetrics {
    pub(crate) max_message_batch: u32,
    pub(crate) max_media_batch: u32,
    pub(crate) message_lag_p95_micros: u64,
    pub(crate) max_message_lag_micros: u64,
    pub(crate) command_lag_p95_micros: u64,
    pub(crate) max_command_lag_micros: u64,
    pub(crate) stale_release_callbacks: u64,
}

const WINDOWS_D3D11_LATENCY_SAMPLE_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
struct WindowsD3d11LatencySamples {
    values: [u64; WINDOWS_D3D11_LATENCY_SAMPLE_CAPACITY],
    len: usize,
    next: usize,
    max: u64,
}

impl Default for WindowsD3d11LatencySamples {
    fn default() -> Self {
        Self {
            values: [0; WINDOWS_D3D11_LATENCY_SAMPLE_CAPACITY],
            len: 0,
            next: 0,
            max: 0,
        }
    }
}

impl WindowsD3d11LatencySamples {
    fn observe(&mut self, micros: u64) {
        self.values[self.next] = micros;
        self.next = (self.next + 1) % WINDOWS_D3D11_LATENCY_SAMPLE_CAPACITY;
        self.len = self
            .len
            .saturating_add(1)
            .min(WINDOWS_D3D11_LATENCY_SAMPLE_CAPACITY);
        self.max = self.max.max(micros);
    }

    fn p95(&self) -> u64 {
        if self.len == 0 {
            return 0;
        }
        let mut ordered = self.values;
        ordered[..self.len].sort_unstable();
        let rank = self.len.saturating_mul(95).div_ceil(100).saturating_sub(1);
        ordered[rank]
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11MediaRuntimeCounters {
    pub(crate) capture: Option<crate::windows_d3d11_capture::WindowsD3d11CaptureDiagnostics>,
    pub(crate) compositor:
        Option<crate::windows_d3d11_compositor::WindowsD3d11CompositorDiagnostics>,
    pub(crate) encoder_gpu_samples: u64,
    pub(crate) encoder_system_memory_samples: u64,
    pub(crate) encoder_backpressure_events: u64,
    pub(crate) synchronization_timeouts: u64,
    pub(crate) stale_generation_callbacks: u64,
    pub(crate) texture_pool_capacity: u64,
    pub(crate) texture_pool_in_use: u64,
    pub(crate) texture_pool_pressure_events: u64,
    pub(crate) texture_pool: WindowsD3d11TexturePoolDiagnostics,
    /// #1042: where the media thread spends its time, per stage.
    pub(crate) stage_timings:
        Option<crate::windows_d3d11_stage_timing::WindowsD3d11MediaStageTimings>,
    /// #3113: the encoder stages, refusals and peak depth of encoders already
    /// shut down. Only its encoder fields are used.
    retired_encoder_stages: crate::windows_d3d11_stage_timing::WindowsD3d11MediaStageTimings,
}

impl WindowsD3d11MediaRuntimeCounters {
    fn include_encoder_totals(
        &mut self,
        gpu_samples: u64,
        system_memory_samples: u64,
        backpressure_events: u64,
        drain_timeouts: u64,
        flush_timeouts: u64,
        stale_generation_callbacks: u64,
    ) {
        self.encoder_gpu_samples = self.encoder_gpu_samples.saturating_add(gpu_samples);
        self.encoder_system_memory_samples = self
            .encoder_system_memory_samples
            .saturating_add(system_memory_samples);
        self.encoder_backpressure_events = self
            .encoder_backpressure_events
            .saturating_add(backpressure_events);
        self.synchronization_timeouts = self
            .synchronization_timeouts
            .saturating_add(drain_timeouts)
            .saturating_add(flush_timeouts);
        self.stale_generation_callbacks = self
            .stale_generation_callbacks
            .saturating_add(stale_generation_callbacks);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsD3d11DeviceStatus {
    pub(crate) adapter_luid: DxgiAdapterLuid,
    pub(crate) output_index: u32,
    pub(crate) generation: u64,
    pub(crate) feature_level: u32,
    pub(crate) multithread_protected: bool,
    pub(crate) last_signaled_fence: u64,
    pub(crate) completed_fence: u64,
    pub(crate) device_loss_code: Option<i32>,
    pub(crate) capture_authority: Option<WindowsD3d11CaptureAuthorityKind>,
    pub(crate) compositor_ready: bool,
    pub(crate) pump: WindowsD3d11MediaPumpMetrics,
    pub(crate) runtime: WindowsD3d11MediaRuntimeCounters,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CaptureAuthorityKind {
    DesktopDuplication,
    WindowsGraphicsCapture,
}

impl WindowsD3d11CaptureAuthorityKind {
    /// The authority a session records for the capture backend that opened.
    pub(crate) const fn for_backend(
        backend: crate::windows_d3d11_capture::WindowsD3d11CaptureBackend,
    ) -> Self {
        use crate::windows_d3d11_capture::WindowsD3d11CaptureBackend;
        match backend {
            WindowsD3d11CaptureBackend::DesktopDuplication => Self::DesktopDuplication,
            WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor => {
                Self::WindowsGraphicsCapture
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11MediaAuthorityState {
    generation: u64,
    capture: Option<WindowsD3d11CaptureAuthorityKind>,
    compositor_ready: bool,
}

impl WindowsD3d11MediaAuthorityState {
    pub(crate) fn new(generation: u64, compositor_ready: bool) -> Result<Self, WindowsD3d11Error> {
        if generation == 0 {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                "D3D11 media authority generation zero is reserved",
            ));
        }
        Ok(Self {
            generation,
            capture: None,
            compositor_ready,
        })
    }

    pub(crate) fn start_capture(
        &mut self,
        generation: u64,
        capture: WindowsD3d11CaptureAuthorityKind,
    ) -> Result<(), WindowsD3d11Error> {
        self.validate_generation(generation)?;
        if self.capture.is_some() {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::CaptureUnavailable,
                "the media thread already owns an active capture runtime",
            ));
        }
        self.capture = Some(capture);
        Ok(())
    }

    pub(crate) fn require_capture(
        &self,
        generation: u64,
    ) -> Result<WindowsD3d11CaptureAuthorityKind, WindowsD3d11Error> {
        self.validate_generation(generation)?;
        self.capture.ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::CaptureUnavailable,
                "capture acquisition requires a media-thread-owned capture runtime",
            )
        })
    }

    pub(crate) fn stop_capture(&mut self, generation: u64) -> Result<bool, WindowsD3d11Error> {
        self.validate_generation(generation)?;
        Ok(self.capture.take().is_some())
    }

    pub(crate) fn require_compositor(&self, generation: u64) -> Result<(), WindowsD3d11Error> {
        self.validate_generation(generation)?;
        if !self.compositor_ready {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::CompositorUnavailable,
                "D3D11 shader initialization failed for this media generation",
            ));
        }
        Ok(())
    }

    fn validate_generation(&self, generation: u64) -> Result<(), WindowsD3d11Error> {
        if generation != self.generation {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                format!(
                    "media command generation {generation} does not match active generation {}",
                    self.generation
                ),
            ));
        }
        Ok(())
    }
}

/// Where a media thread's Preview frame is read back to (plan 260 D17/R2,
/// #3117).
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewReadBackTarget {
    /// Nothing wants it: no read-back, and the staging textures go.
    Nobody,
    /// The CPU preview ring the Preview shows.
    Ring,
    /// The performance check's rung: staging of its own media thread,
    /// counted and dropped. Never the ring, even while the Preview wants
    /// one: the check must stay invisible (plan 212).
    Private,
}

#[cfg(any(target_os = "windows", test))]
fn preview_read_back_target(private: bool, ring_wanted: bool) -> PreviewReadBackTarget {
    if private {
        PreviewReadBackTarget::Private
    } else if ring_wanted {
        PreviewReadBackTarget::Ring
    } else {
        PreviewReadBackTarget::Nobody
    }
}

/// #3117 review: whether a media thread published to the process-wide CPU
/// preview ring. Only one that did clears the ring when it retires. The
/// check's rung marks its read-back private only once its encoder and
/// display capture have started, so a rung whose startup failed retired a
/// generation that was not yet private and cleared the ring the Studio's
/// Preview reads.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct PreviewRingUse {
    published: bool,
}

#[cfg(any(target_os = "windows", test))]
impl PreviewRingUse {
    fn note_published(&mut self) {
        self.published = true;
    }

    const fn clears_at_retirement(self) -> bool {
        self.published
    }
}

#[cfg(target_os = "windows")]
mod runtime {
    use super::*;
    use crate::windows_capture_owner::{CaptureOwner, CaptureOwnerCompletion};
    use crate::windows_d3d11_capture::{
        WindowsD3d11CaptureDecision, WindowsD3d11CaptureDiagnostics, WindowsD3d11CaptureError,
        WindowsD3d11CaptureFallbackReason, WindowsD3d11CapturePlan,
        WindowsD3d11CaptureSubmissionMetadata, WindowsD3d11DesktopDuplicationCapture,
        WindowsD3d11DesktopDuplicationState, WindowsD3d11OpenedCapture, WindowsD3d11Point,
        WindowsD3d11RuntimeAcquisition, WindowsD3d11WgcMonitorCapture, open_capture_for_plan,
    };
    use crate::windows_d3d11_compositor::{
        WindowsD3d11BgraUpload, WindowsD3d11ComposedFrame, WindowsD3d11Compositor,
        WindowsD3d11CompositorDiagnostics, WindowsD3d11CompositorError,
        WindowsD3d11CompositorErrorCode, WindowsD3d11EncodedOutputRole, WindowsD3d11EncodedTarget,
        WindowsD3d11GpuSource, WindowsD3d11GpuSourceContent, WindowsD3d11GpuTargets,
        WindowsD3d11OutputDimensions, WindowsD3d11ScenePlan, WindowsD3d11UploadPixelOrder,
    };
    use crate::windows_d3d11_encoder_contract::{
        WindowsD3d11EncoderLeaseRelease, WindowsD3d11EncoderRole,
        WindowsD3d11EncoderSubmissionMetadata,
    };
    use crate::windows_d3d11_preview::{
        WindowsD3d11Presenter, WindowsD3d11PresenterStatus, WindowsD3d11PreviewFrameMetadata,
        WindowsD3d11PreviewPlacement,
    };
    use crate::windows_d3d11_preview_handover::{
        HandoverRetireReason, WindowsD3d11PreviewHandover, WindowsD3d11PreviewHandoverGrant,
    };
    use crate::windows_d3d11_stage_timing::{
        WindowsD3d11ComposeBreakdown, WindowsD3d11EncoderStageTimers,
        WindowsD3d11MediaLoopBreakdown, WindowsD3d11MediaStageTimers,
    };
    use crate::windows_d3d11_test_pattern::{
        WindowsD3d11TestPatternMetadata, render_bgra_test_pattern,
    };
    use crate::windows_media_foundation_encoder::{
        MediaFoundationD3d11EncoderDiagnostics, MediaFoundationD3d11EncoderProgress,
        MediaFoundationD3d11H264Encoder, MediaFoundationD3d11SubmissionFailureKind,
        MediaFoundationEncodedFrame, MediaFoundationEncoderConfig,
    };
    use crate::windows_mf_event_watch::wake_unless_polling;
    use std::marker::PhantomData;
    use std::mem;
    use std::rc::Rc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
    use std::sync::mpsc::TrySendError;
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_FENCE_FLAG_NONE, D3D11_SDK_VERSION,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11Device5,
        ID3D11DeviceContext, ID3D11DeviceContext4, ID3D11Fence, ID3D11Multithread, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIAdapter1,
        IDXGIFactory1,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::SystemInformation::GetTickCount64;
    use windows::Win32::System::Threading::SetEvent;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
        PeekMessageW, QS_ALLINPUT, TranslateMessage, WM_QUIT,
    };
    use windows::core::Interface;

    const MEDIA_COMMAND_QUEUE_CAPACITY: usize = 64;
    const MEDIA_RELEASE_QUEUE_CAPACITY: usize = 64;
    const MEDIA_BATCH_LIMIT: usize = 32;
    const MESSAGE_BATCH_LIMIT: usize = 32;
    const MEDIA_WAIT_TIMEOUT_MS: u32 = 16;
    const MEDIA_RESPONSE_TIMEOUT: Duration = Duration::from_secs(2);
    const MAX_CAPTURE_WAIT_MS: u32 = 100;
    const MAX_ENCODER_WAIT_MS: u32 = 10_000;
    const MAX_COMPOSITION_SOURCES: usize = 64;
    const MAX_COMPOSITION_UPLOAD_BYTES: usize = 64 * 1024 * 1024;

    pub(crate) struct WindowsD3d11Device {
        device: ID3D11Device5,
        immediate_context: ID3D11DeviceContext4,
        fence: ID3D11Fence,
        adapter_luid: DxgiAdapterLuid,
        feature_level: D3D_FEATURE_LEVEL,
        multithread_protected: bool,
        device_loss_code: Option<i32>,
        // windows-rs COM wrappers are Send + Sync. This marker deliberately
        // makes the aggregate thread-affine without a manual negative/positive
        // Send or Sync implementation.
        _thread_affinity: PhantomData<Rc<()>>,
    }

    impl WindowsD3d11Device {
        fn capture_owner_factory(&self) -> impl FnOnce() -> Self + Send + 'static {
            let device = self.device.clone();
            let immediate_context = self.immediate_context.clone();
            let fence = self.fence.clone();
            let adapter_luid = self.adapter_luid;
            let feature_level = self.feature_level;
            let multithread_protected = self.multithread_protected;
            move || Self {
                device,
                immediate_context,
                fence,
                adapter_luid,
                feature_level,
                multithread_protected,
                device_loss_code: None,
                _thread_affinity: PhantomData,
            }
        }

        fn create(selection: WindowsDxgiOutputSelection) -> Result<Self, WindowsD3d11Error> {
            let adapter = select_adapter(selection)?;
            let mut base_device: Option<ID3D11Device> = None;
            let mut base_context: Option<ID3D11DeviceContext> = None;
            let mut feature_level = D3D_FEATURE_LEVEL_11_0;
            let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            // SAFETY: all output pointers refer to initialized Options owned by
            // this media thread. The selected adapter stays alive for the call.
            unsafe {
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags,
                    Some(&feature_levels),
                    D3D11_SDK_VERSION,
                    Some(&mut base_device),
                    Some(&mut feature_level),
                    Some(&mut base_context),
                )
            }
            .map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceCreationFailed,
                    format!(
                        "D3D11CreateDevice failed for adapter {}: {error}",
                        selection.adapter_luid
                    ),
                )
            })?;
            let base_device = base_device.ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceCreationFailed,
                    "D3D11CreateDevice returned no device",
                )
            })?;
            let base_context = base_context.ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceCreationFailed,
                    "D3D11CreateDevice returned no immediate context",
                )
            })?;
            let multithread: ID3D11Multithread = base_context.cast().map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceCreationFailed,
                    format!("ID3D11Multithread is unavailable: {error}"),
                )
            })?;
            // SAFETY: the interface and context belong to this media thread.
            unsafe {
                let _ = multithread.SetMultithreadProtected(true);
            }
            let device: ID3D11Device5 = base_device.cast().map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::FenceUnavailable,
                    format!("ID3D11Device5 is unavailable: {error}"),
                )
            })?;
            let immediate_context: ID3D11DeviceContext4 = base_context.cast().map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::FenceUnavailable,
                    format!("ID3D11DeviceContext4 is unavailable: {error}"),
                )
            })?;
            let mut fence: Option<ID3D11Fence> = None;
            // SAFETY: the output Option is valid and remains on this thread.
            unsafe { device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence) }.map_err(
                |error| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::FenceUnavailable,
                        format!("ID3D11Device5::CreateFence failed: {error}"),
                    )
                },
            )?;
            let fence = fence.ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::FenceUnavailable,
                    "ID3D11Device5::CreateFence returned no fence",
                )
            })?;
            Ok(Self {
                device,
                immediate_context,
                fence,
                adapter_luid: selection.adapter_luid,
                feature_level,
                multithread_protected: true,
                device_loss_code: None,
                _thread_affinity: PhantomData,
            })
        }

        /// Plan 193 S3: a media device around a raw device and context a
        /// test made (the hardware adapter, or WARP on CI), so a test can
        /// compose through the real `WindowsD3d11Compositor`.
        #[cfg(test)]
        pub(crate) fn from_raw_for_test(
            device: ID3D11Device5,
            immediate_context: ID3D11DeviceContext4,
        ) -> Result<Self, WindowsD3d11Error> {
            use windows::Win32::Graphics::Dxgi::IDXGIDevice;
            let failed = |what: &str, error: windows::core::Error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceCreationFailed,
                    format!("{what}: {error}"),
                )
            };
            let dxgi_device: IDXGIDevice = device
                .cast()
                .map_err(|error| failed("IDXGIDevice is unavailable", error))?;
            // SAFETY: the adapter and its description are read on the test's
            // thread, which owns the device.
            let description = unsafe {
                dxgi_device
                    .GetAdapter()
                    .map_err(|error| failed("IDXGIDevice::GetAdapter failed", error))?
                    .GetDesc()
                    .map_err(|error| failed("IDXGIAdapter::GetDesc failed", error))?
            };
            let adapter_luid = luid_from_parts(
                description.AdapterLuid.HighPart,
                description.AdapterLuid.LowPart,
            );
            let multithread: ID3D11Multithread = immediate_context
                .cast()
                .map_err(|error| failed("ID3D11Multithread is unavailable", error))?;
            let mut fence: Option<ID3D11Fence> = None;
            // SAFETY: the interface, the output Option and the device belong
            // to this thread.
            let feature_level = unsafe {
                let _ = multithread.SetMultithreadProtected(true);
                device
                    .CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)
                    .map_err(|error| failed("ID3D11Device5::CreateFence failed", error))?;
                device.GetFeatureLevel()
            };
            let fence = fence.ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::FenceUnavailable,
                    "ID3D11Device5::CreateFence returned no fence",
                )
            })?;
            Ok(Self {
                device,
                immediate_context,
                fence,
                adapter_luid,
                feature_level,
                multithread_protected: true,
                device_loss_code: None,
                _thread_affinity: PhantomData,
            })
        }

        pub(crate) const fn adapter_luid(&self) -> DxgiAdapterLuid {
            self.adapter_luid
        }

        pub(crate) const fn feature_level(&self) -> u32 {
            self.feature_level.0 as u32
        }

        pub(crate) const fn multithread_protected(&self) -> bool {
            self.multithread_protected
        }

        pub(crate) fn raw_device(&self) -> &ID3D11Device5 {
            &self.device
        }

        pub(crate) fn immediate_context(&self) -> &ID3D11DeviceContext4 {
            &self.immediate_context
        }

        fn completed_fence(&mut self) -> Result<u64, WindowsD3d11Error> {
            // SAFETY: the fence is owned and queried on this media thread.
            let completed = unsafe { self.fence.GetCompletedValue() };
            if completed == u64::MAX {
                self.record_device_loss();
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceLost,
                    "D3D11 fence reported device removal",
                ));
            }
            Ok(completed)
        }

        /// #1042: how long taking the device's multithread lock waited, so a
        /// compose blocked behind the capture worker or the encoder (which
        /// share this immediate context) is told from a slow GPU call. Enter
        /// and leave at once: the probe never holds the lock itself.
        pub(crate) fn device_lock_wait_micros(&self) -> u64 {
            let Ok(multithread) = self.immediate_context.cast::<ID3D11Multithread>() else {
                return 0;
            };
            let started_at = Instant::now();
            // SAFETY: the context is alive; Enter and Leave are paired on
            // this thread and the lock is recursive.
            unsafe {
                multithread.Enter();
                multithread.Leave();
            }
            u64::try_from(started_at.elapsed().as_micros()).unwrap_or(u64::MAX)
        }

        fn signal(&mut self, value: u64) -> Result<(), WindowsD3d11Error> {
            // SAFETY: the context and fence are confined to this media thread.
            unsafe { self.immediate_context.Signal(&self.fence, value) }.map_err(|error| {
                self.device_loss_code = Some(error.code().0);
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceLost,
                    format!("ID3D11DeviceContext4::Signal failed: {error}"),
                )
            })
        }

        fn record_device_loss(&mut self) {
            // SAFETY: the device is owned and queried on this media thread.
            self.device_loss_code = unsafe { self.device.GetDeviceRemovedReason() }
                .err()
                .map(|error| error.code().0);
        }
    }

    fn select_adapter(
        selection: WindowsDxgiOutputSelection,
    ) -> Result<IDXGIAdapter1, WindowsD3d11Error> {
        // SAFETY: DXGI returns an owned COM interface.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(|error| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::AdapterNotFound,
                format!("CreateDXGIFactory1 failed: {error}"),
            )
        })?;
        let mut adapter_index = 0;
        loop {
            // SAFETY: adapter_index is bounded by DXGI's not-found response.
            let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => {
                    return Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::AdapterNotFound,
                        format!("DXGI adapter {} was not found", selection.adapter_luid),
                    ));
                }
                Err(error) => {
                    return Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::AdapterNotFound,
                        format!("IDXGIFactory1::EnumAdapters1 failed: {error}"),
                    ));
                }
            };
            // SAFETY: the adapter interface is valid for the call.
            let description = unsafe { adapter.GetDesc1() }.map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::AdapterNotFound,
                    format!("IDXGIAdapter1::GetDesc1 failed: {error}"),
                )
            })?;
            let adapter_luid = luid_from_parts(
                description.AdapterLuid.HighPart,
                description.AdapterLuid.LowPart,
            );
            if adapter_luid == selection.adapter_luid {
                if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    return Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::SoftwareAdapter,
                        format!("DXGI adapter {adapter_luid} is software-only"),
                    ));
                }
                if selection.crosses_adapters() {
                    // The monitor hangs on another adapter; the capture finds
                    // it there when it opens.
                    return Ok(adapter);
                }
                // The adapter must still have the output. Which monitor is on
                // it is asked again when the capture opens.
                // SAFETY: output_index came from DXGI for this monitor.
                match unsafe { adapter.EnumOutputs(selection.output_index) } {
                    Ok(_) => return Ok(adapter),
                    Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => {
                        return Err(WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::OutputNotFound,
                            format!(
                                "DXGI output {} was not found on adapter {adapter_luid}",
                                selection.output_index
                            ),
                        ));
                    }
                    Err(error) => {
                        return Err(WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::OutputNotFound,
                            format!("IDXGIAdapter1::EnumOutputs failed: {error}"),
                        ));
                    }
                }
            }
            adapter_index = adapter_index.checked_add(1).ok_or_else(|| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::AdapterNotFound,
                    "DXGI adapter index overflowed",
                )
            })?;
        }
    }

    fn luid_from_parts(high: i32, low: u32) -> DxgiAdapterLuid {
        DxgiAdapterLuid::from_u64((u64::from(high as u32) << 32) | u64::from(low))
    }

    struct WindowsD3d11TexturePoolOwner {
        config: WindowsD3d11TexturePoolConfig,
        state: WindowsD3d11BoundedTexturePool,
        textures: Vec<ID3D11Texture2D>,
    }

    impl WindowsD3d11TexturePoolOwner {
        fn create(
            device: &WindowsD3d11Device,
            generation: u64,
            config: WindowsD3d11TexturePoolConfig,
        ) -> Result<Self, WindowsD3d11Error> {
            let state = WindowsD3d11BoundedTexturePool::new(generation, config)?;
            let mut textures = Vec::with_capacity(config.total_slots());
            for bucket in config.buckets() {
                for _ in 0..bucket.slots {
                    textures.push(create_texture(device, bucket.dimensions, bucket.format)?);
                }
            }
            Ok(Self {
                config,
                state,
                textures,
            })
        }

        fn refresh_completed(
            &mut self,
            device: &mut WindowsD3d11Device,
        ) -> Result<(), WindowsD3d11Error> {
            let completed = device.completed_fence()?;
            self.state.observe_completed_fence(completed)
        }

        fn texture_for_producer(
            &self,
            lease: WindowsD3d11ProducerTextureLease,
        ) -> Result<&ID3D11Texture2D, WindowsD3d11Error> {
            self.textures
                .get(usize::from(lease.slot_id.as_u16()))
                .ok_or_else(|| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::InvalidLease,
                        "producer texture slot has no D3D11 resource",
                    )
                })
        }

        fn texture_for_ticket(
            &self,
            ticket: &WindowsD3d11TextureLeaseTicket,
        ) -> Result<&ID3D11Texture2D, WindowsD3d11Error> {
            let metadata = ticket.metadata();
            let slot_id = self.state.validate_read_ticket(metadata)?;
            self.textures
                .get(usize::from(slot_id.as_u16()))
                .ok_or_else(|| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::InvalidLease,
                        "composition source ticket has no D3D11 resource",
                    )
                })
        }
    }

    fn create_texture(
        device: &WindowsD3d11Device,
        dimensions: WindowsD3d11TextureDimensions,
        format: WindowsD3d11TextureFormat,
    ) -> Result<ID3D11Texture2D, WindowsD3d11Error> {
        let dxgi_format = match format {
            WindowsD3d11TextureFormat::Bgra8Unorm => DXGI_FORMAT_B8G8R8A8_UNORM,
            WindowsD3d11TextureFormat::Nv12 => DXGI_FORMAT_NV12,
        };
        let descriptor = D3D11_TEXTURE2D_DESC {
            Width: dimensions.width,
            Height: dimensions.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: dxgi_format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: descriptor and output Option live through the call. No
        // initial data is supplied for a GPU-owned default-usage texture.
        unsafe {
            device
                .raw_device()
                .CreateTexture2D(&descriptor, None, Some(&mut texture))
        }
        .map_err(|error| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::TextureCreationFailed,
                format!(
                    "creating {} texture {}x{} failed: {error}",
                    format.as_str(),
                    dimensions.width,
                    dimensions.height
                ),
            )
        })?;
        texture.ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::TextureCreationFailed,
                format!("creating {} texture returned no resource", format.as_str()),
            )
        })
    }

    struct ComApartment;

    impl ComApartment {
        fn initialize() -> Result<Self, WindowsD3d11Error> {
            // SAFETY: paired with this same thread's Drop implementation.
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if result.is_err() {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::ComInitializationFailed,
                    format!("CoInitializeEx failed with {result:?}"),
                ));
            }
            Ok(Self)
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            // SAFETY: this balances the successful initialization above.
            unsafe {
                CoUninitialize();
            }
        }
    }

    #[derive(Debug)]
    struct QueuedMediaCommand {
        enqueued_at: Instant,
        command: WindowsD3d11MediaCommand,
    }

    enum WindowsD3d11CaptureRuntime {
        DesktopDuplication {
            plan: WindowsD3d11CapturePlan,
            capture: WindowsD3d11DesktopDuplicationCapture,
            state: WindowsD3d11DesktopDuplicationState,
        },
        WindowsGraphicsCapture {
            plan: WindowsD3d11CapturePlan,
            capture: WindowsD3d11WgcMonitorCapture,
            next_sequence: u64,
        },
    }

    impl WindowsD3d11CaptureRuntime {
        fn kind(&self) -> WindowsD3d11CaptureAuthorityKind {
            match self {
                Self::DesktopDuplication { .. } => {
                    WindowsD3d11CaptureAuthorityKind::DesktopDuplication
                }
                Self::WindowsGraphicsCapture { .. } => {
                    WindowsD3d11CaptureAuthorityKind::WindowsGraphicsCapture
                }
            }
        }

        fn diagnostics(&self) -> WindowsD3d11CaptureDiagnostics {
            match self {
                Self::DesktopDuplication { capture, .. } => capture.diagnostics(),
                Self::WindowsGraphicsCapture { capture, .. } => capture.diagnostics(),
            }
        }

        /// The plan this runtime opened with, which differs from the one the
        /// session asked for when Desktop Duplication fell back to WGC.
        fn plan(&self) -> WindowsD3d11CapturePlan {
            match self {
                Self::DesktopDuplication { plan, .. }
                | Self::WindowsGraphicsCapture { plan, .. } => *plan,
            }
        }
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11EncoderStatus {
        pub(crate) role: WindowsD3d11MediaRole,
        pub(crate) identity: String,
        pub(crate) pending_frame_count: usize,
        pub(crate) retained_texture_leases: usize,
        pub(crate) diagnostics: MediaFoundationD3d11EncoderDiagnostics,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11EncoderProgress {
        pub(crate) role: WindowsD3d11MediaRole,
        pub(crate) encoded_frames: Vec<MediaFoundationEncodedFrame>,
        pub(crate) released_leases: Vec<WindowsD3d11LeaseRelease>,
        pub(crate) status: WindowsD3d11EncoderStatus,
        /// #3116 review: inputs Media Foundation's `ProcessInput` took since
        /// the last progress, not inputs the worker's queue accepted.
        pub(crate) accepted_inputs: u64,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11EncoderSubmissionFailure {
        pub(crate) error: WindowsD3d11Error,
        /// Output and tracked releases collected before the submitted ticket
        /// was rejected. Callers must still packetize these frames.
        pub(crate) progress: Option<Box<WindowsD3d11EncoderProgress>>,
    }

    impl fmt::Display for WindowsD3d11EncoderSubmissionFailure {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.error.fmt(formatter)
        }
    }

    impl std::error::Error for WindowsD3d11EncoderSubmissionFailure {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.error)
        }
    }

    struct WindowsD3d11EncoderRuntime {
        role: WindowsD3d11MediaRole,
        /// Declared before `retained_tickets`: dropping the runtime tears the
        /// MFT down before any ticket it may still reference returns a lease.
        encoder: MediaFoundationD3d11H264Encoder,
        /// A successful ProcessInput moves the ticket here. Only a tracked
        /// sample release reported by the MFT may remove it, or the teardown
        /// of an encoder that has drained.
        retained_tickets: BTreeMap<u64, WindowsD3d11TextureLeaseTicket>,
        /// `ProcessInput` has taken at least one input.
        took_input: bool,
    }

    impl WindowsD3d11EncoderRuntime {
        /// Matches each tracked release the transform reported to the ticket
        /// it retains and drops that ticket, which returns its role lease.
        fn apply_releases(
            &mut self,
            generation: u64,
            releases: Vec<WindowsD3d11EncoderLeaseRelease>,
        ) -> Result<Vec<WindowsD3d11LeaseRelease>, WindowsD3d11Error> {
            let expected_encoder_role = encoder_role(self.role)?;
            let mut released_leases = Vec::with_capacity(releases.len());
            for release in releases {
                if release.generation != generation || release.role != expected_encoder_role {
                    return Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::StaleGeneration,
                        "Media Foundation returned a tracked lease for another generation or role",
                    ));
                }
                let ticket = self
                    .retained_tickets
                    .remove(&release.lease_id)
                    .ok_or_else(|| {
                        WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::InvalidLease,
                            format!(
                                "Media Foundation released unknown retained lease {} for {:?}",
                                release.lease_id, self.role
                            ),
                        )
                    })?;
                let metadata = ticket.metadata();
                if metadata.generation != release.generation
                    || metadata.lease_id.as_u64() != release.lease_id
                    || metadata.role != self.role
                {
                    // Keep the mismatched role lease retained rather than
                    // recycling it into an unrelated generation.
                    self.retained_tickets.insert(release.lease_id, ticket);
                    return Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::InvalidLease,
                        "tracked Media Foundation release did not match its retained texture ticket",
                    ));
                }
                drop(ticket);
                released_leases.push(WindowsD3d11LeaseRelease {
                    generation: release.generation,
                    lease_id: metadata.lease_id,
                    role: self.role,
                });
            }
            Ok(released_leases)
        }
    }

    /// How often an idle encoder worker that Media Foundation does not wake
    /// collects the transform's events and tracked-sample releases.
    /// `thread::sleep` uses a high-resolution timer,
    /// so this holds without raising the system timer resolution.
    const ENCODER_WORKER_POLL_INTERVAL: Duration = Duration::from_millis(1);
    /// The longest a worker that is woken goes without looking. Nothing is
    /// known to need it: commands, events, releases and the stop all wake it.
    const ENCODER_WORKER_WOKEN_WAIT: Duration = Duration::from_millis(100);
    /// How long an accepted input may wait on the worker for the transform's
    /// input credit before it is released unsubmitted and counted dropped.
    const ENCODER_WORKER_CREDIT_WAIT: Duration = Duration::from_millis(250);
    /// #3322: the session's audio starts at the first input's own time, so
    /// that input may not be dropped while the take can still start. The
    /// writer fails a take with no output sooner than this.
    const ENCODER_WORKER_FIRST_CREDIT_WAIT: Duration =
        crate::encoder_bridge::RAW_VIDEO_FIFO_STARTUP_PRIME_TIMEOUT
            .saturating_add(Duration::from_millis(500));
    const ENCODER_WORKER_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
    /// Inputs are already bounded by the in-flight cap; this leaves room for
    /// a drain or shutdown command behind a full cap.
    const ENCODER_WORKER_COMMAND_SLACK: usize = 4;

    /// One accepted encoder input on its way to the worker. The ticket keeps
    /// the NV12 role lease until the transform releases the sample (or the
    /// worker drops the input unsubmitted).
    struct WindowsD3d11EncoderWorkerSubmission {
        ticket: WindowsD3d11TextureLeaseTicket,
        texture: ID3D11Texture2D,
        metadata: WindowsD3d11EncoderSubmissionMetadata,
        accepted_at: Instant,
    }

    enum WindowsD3d11EncoderWorkerCommand {
        Submit(WindowsD3d11EncoderWorkerSubmission),
        Drain {
            timeout_ms: u32,
            reply: SyncSender<Result<WindowsD3d11EncoderProgress, WindowsD3d11Error>>,
        },
        Shutdown {
            timeout_ms: u32,
            reply: SyncSender<Result<WindowsD3d11EncoderShutdown, WindowsD3d11Error>>,
        },
    }

    struct WindowsD3d11EncoderShutdown {
        progress: WindowsD3d11EncoderProgress,
        diagnostics: MediaFoundationD3d11EncoderDiagnostics,
    }

    /// What one encoder worker has produced since the writer last asked, and
    /// what it holds. The media thread, the worker and the writer share it.
    struct WindowsD3d11EncoderWorkerState {
        identity: String,
        diagnostics: MediaFoundationD3d11EncoderDiagnostics,
        encoded_frames: Vec<MediaFoundationEncodedFrame>,
        released_leases: Vec<WindowsD3d11LeaseRelease>,
        /// Accepted by the media thread, not yet submitted or dropped.
        queued: usize,
        /// Submitted inputs the transform still holds.
        retained: usize,
        /// Inputs submitted that have no output yet.
        pending_frames: usize,
        /// Inputs the media thread refused at the in-flight cap.
        capacity_refusals: u64,
        /// Inputs `ProcessInput` took, not yet handed to the writer.
        accepted_inputs: u64,
        /// The first failure; every later call reports it.
        error: Option<WindowsD3d11Error>,
        timers: WindowsD3d11EncoderStageTimers,
    }

    /// #1042: one Media Foundation encoder on a thread of its own. Intel's
    /// Quick Sync MFT in its pipelined mode blocks in `ProcessInput` for up to
    /// tens of milliseconds; on the media thread that delayed composition, the
    /// preview and the other encoder. Here it delays only this encoder's
    /// queue. The media thread still validates each ticket against its pool
    /// and resolves the texture; the worker owns the transform and every
    /// ticket the transform holds, so the lease contract is unchanged.
    struct WindowsD3d11EncoderWorkerShared {
        role: WindowsD3d11MediaRole,
        in_flight_capacity: usize,
        /// Sent through [`Self::send`], which wakes the worker.
        commands: SyncSender<WindowsD3d11EncoderWorkerCommand>,
        /// Signalled for each command, for the stop, and by Media Foundation
        /// when the transform has an event or returns an input.
        wake: Arc<WindowsD3d11WakeEvent>,
        stop: AtomicBool,
        state: Mutex<WindowsD3d11EncoderWorkerState>,
    }

    type WindowsD3d11EncoderRegistry =
        Arc<Mutex<BTreeMap<WindowsD3d11MediaRole, Arc<WindowsD3d11EncoderWorkerShared>>>>;

    /// #3116 review: one worker's count of inputs Media Foundation took, as
    /// the writer holds it. A retiring generation clears the registry (and
    /// recovery stops the old pump) before the writer installs the
    /// replacement, so the writer takes this while the generation is live and
    /// collects the remainder from it then. It holds the worker's shared
    /// state only: the transform and its tickets stay on the worker thread,
    /// which stops on its own flag, not on this.
    pub(crate) struct WindowsD3d11EncoderAcceptedInputs(Arc<WindowsD3d11EncoderWorkerShared>);

    impl WindowsD3d11EncoderAcceptedInputs {
        /// The inputs taken since the writer (or a progress) last asked.
        pub(crate) fn take(&self) -> u64 {
            self.0.take_accepted_inputs()
        }
    }

    impl WindowsD3d11EncoderWorkerShared {
        fn send(
            &self,
            command: WindowsD3d11EncoderWorkerCommand,
        ) -> Result<(), TrySendError<WindowsD3d11EncoderWorkerCommand>> {
            self.commands.try_send(command)?;
            let _ = self.wake.signal();
            Ok(())
        }

        fn request_stop(&self) {
            self.stop.store(true, AtomicOrdering::Release);
            let _ = self.wake.signal();
        }

        /// Until there may be something to do. `woken`: Media Foundation
        /// wakes this thread for the transform's events.
        fn wait_for_work(&self, woken: bool, limit: Duration) {
            if woken {
                self.wake.wait(limit.min(ENCODER_WORKER_WOKEN_WAIT));
            } else {
                thread::sleep(ENCODER_WORKER_POLL_INTERVAL);
            }
        }

        fn lock_state(&self) -> std::sync::MutexGuard<'_, WindowsD3d11EncoderWorkerState> {
            self.state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        fn status_of(&self, state: &WindowsD3d11EncoderWorkerState) -> WindowsD3d11EncoderStatus {
            WindowsD3d11EncoderStatus {
                role: self.role,
                identity: state.identity.clone(),
                pending_frame_count: state.pending_frames.saturating_add(state.queued),
                retained_texture_leases: state.retained,
                diagnostics: state.diagnostics,
            }
        }

        fn status(&self) -> WindowsD3d11EncoderStatus {
            let state = self.lock_state();
            self.status_of(&state)
        }

        /// Hands the writer everything collected since it last asked.
        fn take_progress_locked(
            &self,
            state: &mut WindowsD3d11EncoderWorkerState,
        ) -> WindowsD3d11EncoderProgress {
            WindowsD3d11EncoderProgress {
                role: self.role,
                encoded_frames: mem::take(&mut state.encoded_frames),
                released_leases: mem::take(&mut state.released_leases),
                status: self.status_of(state),
                accepted_inputs: mem::take(&mut state.accepted_inputs),
            }
        }

        /// #3116 review: the inputs Media Foundation took since the writer
        /// last asked. A failed worker's poll answers only its error, so the
        /// writer collects these separately or they are lost from the take.
        fn take_accepted_inputs(&self) -> u64 {
            mem::take(&mut self.lock_state().accepted_inputs)
        }

        /// The writer's poll: never waits on the worker or the media thread.
        fn poll(&self) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11Error> {
            let mut state = self.lock_state();
            if let Some(error) = &state.error {
                return Err(error.clone());
            }
            Ok(self.take_progress_locked(&mut state))
        }
    }

    #[cfg(test)]
    mod encoder_worker_progress_tests {
        use super::*;

        fn worker() -> WindowsD3d11EncoderWorkerShared {
            let (commands, _receiver) = mpsc::sync_channel(1);
            WindowsD3d11EncoderWorkerShared {
                role: WindowsD3d11MediaRole::Record,
                in_flight_capacity: 2,
                commands,
                wake: Arc::new(WindowsD3d11WakeEvent::create().expect("wake event")),
                stop: AtomicBool::new(false),
                state: Mutex::new(WindowsD3d11EncoderWorkerState {
                    identity: String::new(),
                    diagnostics: MediaFoundationD3d11EncoderDiagnostics::default(),
                    encoded_frames: Vec::new(),
                    released_leases: Vec::new(),
                    queued: 0,
                    retained: 0,
                    pending_frames: 0,
                    capacity_refusals: 0,
                    accepted_inputs: 0,
                    error: None,
                    timers: WindowsD3d11EncoderStageTimers::default(),
                }),
            }
        }

        /// #3322 review: audio sample zero is the first input's own time. A
        /// transform slow to issue its first credit must still get that
        /// input; dropping it left all sound late by the gap to the next.
        #[test]
        fn windows_d3d11_encoder_worker_keeps_the_first_input_past_the_usual_credit_wait() {
            let late_credit = ENCODER_WORKER_CREDIT_WAIT + Duration::from_millis(100);
            let sleep = |_| thread::sleep(ENCODER_WORKER_POLL_INTERVAL);
            let accepted_at = Instant::now();
            assert!(wait_for_encoder_credit(
                accepted_at,
                false,
                || accepted_at.elapsed() >= late_credit,
                || false,
                sleep,
            ));

            // A later input still gives up after the usual wait, and the
            // first one as soon as the encoder ends.
            let accepted_at = Instant::now();
            assert!(!wait_for_encoder_credit(
                accepted_at,
                true,
                || false,
                || false,
                sleep,
            ));
            let waited = accepted_at.elapsed();
            assert!(waited >= ENCODER_WORKER_CREDIT_WAIT, "{waited:?}");
            assert!(waited < ENCODER_WORKER_FIRST_CREDIT_WAIT, "{waited:?}");
            assert!(!wait_for_encoder_credit(
                Instant::now(),
                false,
                || false,
                || true,
                sleep,
            ));
        }

        /// #3116 review: Media Foundation takes an input, then the worker
        /// fails before the writer polls again. The poll answers only the
        /// error; the accepted input is still the writer's to collect.
        #[test]
        fn a_failed_worker_still_hands_over_the_inputs_it_took() {
            let worker = worker();
            worker.lock_state().accepted_inputs = 2;
            assert_eq!(worker.poll().expect("healthy").accepted_inputs, 2);

            // One more success, then the failure, before the next poll.
            worker.lock_state().accepted_inputs += 1;
            worker.lock_state().error = Some(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::EncoderUnavailable,
                "ProcessInput failed",
            ));
            assert!(worker.poll().is_err());
            assert_eq!(worker.take_accepted_inputs(), 1);
            assert_eq!(worker.take_accepted_inputs(), 0, "taken once");
        }

        /// #3116 review: Media Foundation takes an input after the writer's
        /// last poll, then the generation retires: its media thread clears
        /// the registry and drops the worker before the writer installs the
        /// replacement. The writer's own hold still collects that input.
        #[test]
        fn windows_d3d11_writer_keeps_a_retired_generations_accepted_inputs() {
            let registry: WindowsD3d11EncoderRegistry = Arc::new(Mutex::new(BTreeMap::new()));
            registry
                .lock()
                .expect("registry")
                .insert(WindowsD3d11MediaRole::Record, Arc::new(worker()));
            let held = WindowsD3d11EncoderAcceptedInputs(Arc::clone(
                registry
                    .lock()
                    .expect("registry")
                    .get(&WindowsD3d11MediaRole::Record)
                    .expect("live worker"),
            ));
            held.0.lock_state().accepted_inputs += 1;
            registry.lock().expect("registry").clear();
            assert_eq!(held.take(), 1, "the retired generation's input");
            assert_eq!(held.take(), 0, "taken once");
        }
    }

    /// A media client whose encoder is a stand-in, for tests that drive the
    /// D3D11 writer without a GPU. `take` answers each submitted picture's
    /// sequence and PTS: `false` refuses it as backpressure. The first access unit
    /// comes out once `held_pictures` later pictures were taken, as a
    /// pipelined hardware encoder does; then they follow in order.
    #[cfg(test)]
    pub(crate) fn fake_encoder_media_client(
        role: WindowsD3d11MediaRole,
        selection: WindowsDxgiOutputSelection,
        generation: u64,
        held_pictures: usize,
        mut take: impl FnMut(u64, i64) -> bool + Send + 'static,
    ) -> WindowsD3d11MediaClient {
        let (worker_commands, worker_receiver) = mpsc::sync_channel(1);
        let worker = Arc::new(WindowsD3d11EncoderWorkerShared {
            role,
            in_flight_capacity: held_pictures.saturating_add(1),
            commands: worker_commands,
            stop: AtomicBool::new(false),
            state: Mutex::new(WindowsD3d11EncoderWorkerState {
                identity: "fake encoder".to_string(),
                diagnostics: MediaFoundationD3d11EncoderDiagnostics {
                    d3d11_aware: true,
                    dxgi_manager_bound: true,
                    ..Default::default()
                },
                encoded_frames: Vec::new(),
                released_leases: Vec::new(),
                queued: 0,
                retained: 0,
                pending_frames: 0,
                capacity_refusals: 0,
                accepted_inputs: 0,
                error: None,
                timers: WindowsD3d11EncoderStageTimers::default(),
            }),
            wake: Arc::new(WindowsD3d11WakeEvent::create().expect("wake event")),
        });
        // Weak: the worker holds the sender these threads wait on.
        let draining = Arc::downgrade(&worker);
        thread::spawn(move || {
            for command in worker_receiver {
                let Some(worker) = draining.upgrade() else {
                    return;
                };
                if let WindowsD3d11EncoderWorkerCommand::Drain { reply, .. } = command {
                    let _ = reply.send(worker.poll());
                }
            }
        });
        let (command_sender, command_receiver) =
            mpsc::sync_channel::<QueuedMediaCommand>(MEDIA_COMMAND_QUEUE_CAPACITY);
        let encoding = Arc::downgrade(&worker);
        thread::spawn(move || {
            let mut held = std::collections::VecDeque::new();
            for queued in command_receiver {
                let Some(worker) = encoding.upgrade() else {
                    return;
                };
                match queued.command {
                    WindowsD3d11MediaCommand::SubmitEncoderTexture {
                        ticket,
                        input_pts_100ns,
                        duration_100ns,
                        reply,
                        ..
                    } => {
                        let sequence = ticket.metadata().sequence;
                        drop(ticket);
                        if !take(sequence, input_pts_100ns) {
                            let _ = reply.send(Err(WindowsD3d11EncoderSubmissionFailure {
                                error: WindowsD3d11Error::new(
                                    WindowsD3d11ErrorCode::EncoderBackpressure,
                                    "the fake encoder has no input credit",
                                ),
                                progress: None,
                            }));
                            continue;
                        }
                        held.push_back(MediaFoundationEncodedFrame {
                            frame_index: sequence,
                            pts_100ns: input_pts_100ns,
                            duration_100ns,
                            bytes: vec![0, 0, 0, 1, 0x65, 0x88],
                        });
                        let mut state = worker.lock_state();
                        state.accepted_inputs += 1;
                        if held.len() > held_pictures {
                            state.encoded_frames.extend(held.pop_front());
                        }
                        state.pending_frames = held.len();
                        drop(state);
                        let _ = reply.send(worker.poll().map_err(|error| {
                            WindowsD3d11EncoderSubmissionFailure {
                                error,
                                progress: None,
                            }
                        }));
                    }
                    WindowsD3d11MediaCommand::ShutdownEncoder { reply, .. } => {
                        let _ = reply.send(worker.poll());
                    }
                    // Dropping the command answers its caller with an error.
                    _ => {}
                }
            }
        });
        let (release_sender, _) = WindowsD3d11TextureLeaseReleaseSender::bounded(1)
            .expect("a one-slot release queue is within its bounds");
        WindowsD3d11MediaClient {
            command_sender,
            release_sender,
            wake_event: Arc::new(WindowsD3d11WakeEvent::create().expect("wake event")),
            selection,
            generation,
            preview_slot: Arc::new(Mutex::new(None)),
            preview_replaced_frames: Arc::default(),
            preview_handover_active: Arc::default(),
            private_preview_read_back: Arc::default(),
            encoders: Arc::new(Mutex::new(BTreeMap::from([(role, worker)]))),
        }
    }

    /// The media thread's handle on one worker. Dropping it stops the worker
    /// and joins it, so the transform and its tickets are gone before the
    /// texture pool and the device drop.
    struct WindowsD3d11EncoderWorker {
        shared: Arc<WindowsD3d11EncoderWorkerShared>,
        join: Option<JoinHandle<()>>,
    }

    impl WindowsD3d11EncoderWorker {
        #[allow(clippy::too_many_arguments)]
        fn spawn(
            generation: u64,
            role: WindowsD3d11MediaRole,
            config: MediaFoundationEncoderConfig,
            in_flight_capacity: usize,
            device: ID3D11Device5,
            adapter_luid: DxgiAdapterLuid,
        ) -> Result<Self, WindowsD3d11Error> {
            let encoder_role = encoder_role(role)?;
            let (command_sender, command_receiver) =
                mpsc::sync_channel(in_flight_capacity.saturating_add(ENCODER_WORKER_COMMAND_SLACK));
            let (startup_sender, startup_receiver) = mpsc::sync_channel(1);
            let wake = Arc::new(WindowsD3d11WakeEvent::create()?);
            let transform_wake = Arc::clone(&wake);
            let shared = Arc::new(WindowsD3d11EncoderWorkerShared {
                role,
                in_flight_capacity,
                commands: command_sender,
                wake,
                stop: AtomicBool::new(false),
                state: Mutex::new(WindowsD3d11EncoderWorkerState {
                    identity: String::new(),
                    diagnostics: MediaFoundationD3d11EncoderDiagnostics::default(),
                    encoded_frames: Vec::new(),
                    released_leases: Vec::new(),
                    queued: 0,
                    retained: 0,
                    pending_frames: 0,
                    capacity_refusals: 0,
                    accepted_inputs: 0,
                    error: None,
                    timers: WindowsD3d11EncoderStageTimers::default(),
                }),
            });
            let worker_shared = Arc::clone(&shared);
            let join = thread::Builder::new()
                .name(format!("videorc-d3d11-encoder-{role:?}-{generation}").to_lowercase())
                .spawn(move || {
                    let created = MediaFoundationD3d11H264Encoder::new_on_encoder_thread(
                        config,
                        &device,
                        adapter_luid.as_u64(),
                        generation,
                        encoder_role,
                        in_flight_capacity,
                        wake_unless_polling(Arc::new(move || {
                            let _ = transform_wake.signal();
                        })),
                    );
                    drop(device);
                    let encoder = match created {
                        Ok(encoder) => encoder,
                        Err(error) => {
                            let _ = startup_sender.send(Err(WindowsD3d11Error::new(
                                WindowsD3d11ErrorCode::EncoderUnavailable,
                                format!(
                                    "creating the {role:?} D3D11 Media Foundation encoder failed: {error}"
                                ),
                            )));
                            return;
                        }
                    };
                    {
                        let mut state = worker_shared.lock_state();
                        state.identity = encoder.identity().to_string();
                        state.diagnostics = encoder.diagnostics();
                    }
                    // A media thread that gave up waiting has dropped the
                    // receiver; the transform then drops here, its owner.
                    if startup_sender.send(Ok(())).is_err() {
                        return;
                    }
                    run_encoder_worker(
                        generation,
                        WindowsD3d11EncoderRuntime {
                            role,
                            encoder,
                            retained_tickets: BTreeMap::new(),
                            took_input: false,
                        },
                        &worker_shared,
                        command_receiver,
                    );
                })
                .map_err(|error| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::EncoderUnavailable,
                        format!("spawning the {role:?} encoder worker failed: {error}"),
                    )
                })?;
            let mut worker = Self {
                shared,
                join: Some(join),
            };
            match startup_receiver.recv_timeout(ENCODER_WORKER_STARTUP_TIMEOUT) {
                Ok(Ok(())) => Ok(worker),
                Ok(Err(error)) => {
                    worker.stop_and_join();
                    Err(error)
                }
                Err(error) => {
                    // The worker still owns a transform it may finish
                    // creating; it sees the stop flag and tears it down.
                    worker.shared.request_stop();
                    worker.join = None;
                    Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::ResponseTimeout,
                        format!("the {role:?} encoder worker did not start in time: {error}"),
                    ))
                }
            }
        }

        fn stop_and_join(&mut self) {
            self.shared.request_stop();
            if let Some(join) = self.join.take()
                && join.join().is_err()
            {
                tracing::warn!(
                    role = ?self.shared.role,
                    "D3D11 encoder worker panicked while stopping"
                );
            }
        }
    }

    impl Drop for WindowsD3d11EncoderWorker {
        fn drop(&mut self) {
            self.stop_and_join();
        }
    }

    fn run_encoder_worker(
        generation: u64,
        mut runtime: WindowsD3d11EncoderRuntime,
        shared: &WindowsD3d11EncoderWorkerShared,
        commands: Receiver<WindowsD3d11EncoderWorkerCommand>,
    ) {
        while !shared.stop.load(AtomicOrdering::Acquire) {
            match commands.try_recv() {
                Ok(WindowsD3d11EncoderWorkerCommand::Submit(submission)) => {
                    worker_submit(generation, &mut runtime, shared, submission);
                }
                Ok(WindowsD3d11EncoderWorkerCommand::Drain { timeout_ms, reply }) => {
                    let _ =
                        reply.try_send(worker_drain(generation, &mut runtime, shared, timeout_ms));
                }
                Ok(WindowsD3d11EncoderWorkerCommand::Shutdown { timeout_ms, reply }) => {
                    let outcome = worker_shutdown(generation, &mut runtime, shared, timeout_ms);
                    let finished = outcome.is_ok();
                    let _ = reply.try_send(outcome);
                    if finished {
                        break;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    worker_poll(generation, &mut runtime, shared);
                    shared.wait_for_work(runtime.encoder.wakes_thread(), ENCODER_WORKER_WOKEN_WAIT);
                }
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        // Inputs still queued return their leases as their tickets drop.
        while let Ok(command) = commands.try_recv() {
            drop(command);
        }
        // Field order: the transform tears down before its retained tickets.
        drop(runtime);
    }

    /// Records a worker failure once; later calls on this encoder report it.
    fn worker_fail(shared: &WindowsD3d11EncoderWorkerShared, error: WindowsD3d11Error) {
        let mut state = shared.lock_state();
        if state.error.is_none() {
            tracing::warn!(role = ?shared.role, %error, "D3D11 encoder worker failed");
            state.error = Some(error);
        }
    }

    /// Publishes what one transform call produced: its output, the leases the
    /// transform released, and the counts the media thread's cap reads.
    /// `ended_input` takes a submitted (or refused) input off the queue in
    /// the same step that counts it retained, so the cap never sees it in
    /// neither.
    fn worker_publish(
        generation: u64,
        runtime: &mut WindowsD3d11EncoderRuntime,
        shared: &WindowsD3d11EncoderWorkerShared,
        progress: MediaFoundationD3d11EncoderProgress,
        ended_input: bool,
    ) {
        let released = runtime.apply_releases(generation, progress.released_leases);
        let mut state = shared.lock_state();
        if ended_input {
            state.queued = state.queued.saturating_sub(1);
        }
        state.encoded_frames.extend(progress.encoded_frames);
        match released {
            Ok(released) => state.released_leases.extend(released),
            Err(error) => {
                if state.error.is_none() {
                    state.error = Some(error);
                }
            }
        }
        state.retained = runtime.retained_tickets.len();
        state.pending_frames = runtime.encoder.pending_frame_count();
        state.diagnostics = runtime.encoder.diagnostics();
        if progress.call_timings.input_releases > 0 {
            state
                .timers
                .observe_input_hold(u64::from(progress.call_timings.input_hold_max_micros));
        }
    }

    fn worker_poll(
        generation: u64,
        runtime: &mut WindowsD3d11EncoderRuntime,
        shared: &WindowsD3d11EncoderWorkerShared,
    ) {
        if shared.lock_state().error.is_some() {
            return;
        }
        let started_at = Instant::now();
        match runtime.encoder.poll() {
            Ok(progress) => {
                let micros = micros_since(started_at);
                let timings = progress.call_timings;
                if !progress.encoded_frames.is_empty() || !progress.released_leases.is_empty() {
                    let process_output_max = (timings.process_output_calls > 0)
                        .then_some(u64::from(timings.process_output_max_micros));
                    shared
                        .lock_state()
                        .timers
                        .observe_poll(micros, process_output_max);
                }
                worker_publish(generation, runtime, shared, progress, false);
            }
            Err(error) => worker_fail(
                shared,
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::EncoderUnavailable,
                    format!(
                        "polling the {:?} Media Foundation encoder failed: {error}",
                        runtime.role
                    ),
                ),
            ),
        }
    }

    /// Ends one accepted input that was never submitted. Dropping its ticket
    /// returns the role lease.
    fn worker_drop_input(
        shared: &WindowsD3d11EncoderWorkerShared,
        submission: WindowsD3d11EncoderWorkerSubmission,
    ) {
        drop(submission);
        let mut state = shared.lock_state();
        state.queued = state.queued.saturating_sub(1);
        state.timers.note_dropped_input();
    }

    /// Polls until the transform issues an input credit. `false` when the
    /// encoder ended, or the input's wait ran out: then it is dropped.
    fn wait_for_encoder_credit(
        accepted_at: Instant,
        took_input: bool,
        mut poll_for_credit: impl FnMut() -> bool,
        ended: impl Fn() -> bool,
        wait_for_work: impl Fn(Duration),
    ) -> bool {
        let wait = if took_input {
            ENCODER_WORKER_CREDIT_WAIT
        } else {
            ENCODER_WORKER_FIRST_CREDIT_WAIT
        };
        let deadline = accepted_at + wait;
        loop {
            if poll_for_credit() {
                return true;
            }
            if ended() || Instant::now() >= deadline {
                return false;
            }
            wait_for_work(deadline.saturating_duration_since(Instant::now()));
        }
    }

    fn worker_submit(
        generation: u64,
        runtime: &mut WindowsD3d11EncoderRuntime,
        shared: &WindowsD3d11EncoderWorkerShared,
        submission: WindowsD3d11EncoderWorkerSubmission,
    ) {
        let role = runtime.role;
        let lease_id = submission.metadata.lease_id;
        if shared.lock_state().error.is_some() {
            worker_drop_input(shared, submission);
            return;
        }
        if runtime.retained_tickets.contains_key(&lease_id) {
            worker_drop_input(shared, submission);
            worker_fail(
                shared,
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    format!("{role:?} encoder already retains texture lease {lease_id}"),
                ),
            );
            return;
        }
        // Wait here, off the media thread, for the transform's input credit.
        // In its pipelined mode it rarely withholds one; in low-latency mode
        // (a live leg) it issues them one at a time.
        let took_input = runtime.took_input;
        // Asked after every poll: a poll is what first asks for an event.
        let woken = std::cell::Cell::new(false);
        let credited = runtime.encoder.has_input_credit()
            || wait_for_encoder_credit(
                submission.accepted_at,
                took_input,
                || {
                    worker_poll(generation, runtime, shared);
                    woken.set(runtime.encoder.wakes_thread());
                    runtime.encoder.has_input_credit()
                },
                || shared.lock_state().error.is_some() || shared.stop.load(AtomicOrdering::Acquire),
                |left| shared.wait_for_work(woken.get(), left),
            );
        if !credited {
            worker_drop_input(shared, submission);
            return;
        }
        let WindowsD3d11EncoderWorkerSubmission {
            ticket,
            texture,
            metadata,
            accepted_at,
        } = submission;
        let queue_wait_micros = micros_since(accepted_at);
        let submit_started_at = Instant::now();
        let submitted = runtime.encoder.try_submit_nv12_texture(&texture, metadata);
        let submit_micros = micros_since(submit_started_at);
        drop(texture);
        let call_timings = match &submitted {
            Ok(progress) => progress.call_timings,
            Err(failure) => failure.progress.call_timings,
        };
        {
            let mut state = shared.lock_state();
            state.timers.observe_queue_wait(queue_wait_micros);
            state.timers.observe_submit(
                submit_micros,
                call_timings.process_input_micros.map(u64::from),
            );
            if call_timings.process_output_calls > 0 {
                state
                    .timers
                    .observe_process_output(u64::from(call_timings.process_output_max_micros));
            }
        }
        match submitted {
            Ok(progress) => {
                runtime.retained_tickets.insert(lease_id, ticket);
                runtime.took_input = true;
                {
                    let mut state = shared.lock_state();
                    state.accepted_inputs = state.accepted_inputs.saturating_add(1);
                }
                worker_publish(generation, runtime, shared, progress, true);
            }
            Err(failure) => {
                let release_matches_ticket = failure.release.generation == generation
                    && failure.release.role == metadata.role
                    && failure.release.lease_id == lease_id;
                let backpressure =
                    failure.kind == MediaFoundationD3d11SubmissionFailureKind::Backpressure;
                let detail = failure.to_string();
                worker_publish(generation, runtime, shared, failure.progress, true);
                // `ticket` was never inserted after a rejected ProcessInput.
                // Its Drop sends the explicit unsubmitted role release.
                drop(ticket);
                if !release_matches_ticket {
                    worker_fail(
                        shared,
                        WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::InvalidLease,
                            "Media Foundation rejected a ticket with a mismatched explicit release",
                        ),
                    );
                } else if backpressure {
                    shared.lock_state().timers.note_dropped_input();
                } else {
                    worker_fail(
                        shared,
                        WindowsD3d11Error::new(WindowsD3d11ErrorCode::EncoderUnavailable, detail),
                    );
                }
            }
        }
    }

    /// Ends the stream: every input queued ahead of the drain was submitted
    /// first. The reply carries the output not yet handed to the writer.
    fn worker_drain(
        generation: u64,
        runtime: &mut WindowsD3d11EncoderRuntime,
        shared: &WindowsD3d11EncoderWorkerShared,
        timeout_ms: u32,
    ) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11Error> {
        if let Some(error) = shared.lock_state().error.clone() {
            return Err(error);
        }
        let drained = runtime
            .encoder
            .drain(Duration::from_millis(u64::from(timeout_ms)))
            .map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::EncoderUnavailable,
                    format!(
                        "draining the {:?} Media Foundation encoder failed: {error}",
                        runtime.role
                    ),
                )
            })?;
        worker_publish(generation, runtime, shared, drained, false);
        let mut state = shared.lock_state();
        if let Some(error) = state.error.clone() {
            return Err(error);
        }
        Ok(shared.take_progress_locked(&mut state))
    }

    /// Flushes and waits for the transform's tracked releases. On success the
    /// worker exits and drops the transform before any ticket it may still
    /// reference; a timeout leaves the encoder and its tickets in place.
    fn worker_shutdown(
        generation: u64,
        runtime: &mut WindowsD3d11EncoderRuntime,
        shared: &WindowsD3d11EncoderWorkerShared,
        timeout_ms: u32,
    ) -> Result<WindowsD3d11EncoderShutdown, WindowsD3d11Error> {
        let role = runtime.role;
        let released = runtime
            .encoder
            .flush(Duration::from_millis(u64::from(timeout_ms)))
            .map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::EncoderUnavailable,
                    format!("flushing the {role:?} Media Foundation encoder failed: {error}"),
                )
            })?;
        let released = runtime.apply_releases(generation, released)?;
        if !runtime.encoder.is_drained() {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::EncoderUnavailable,
                format!(
                    "{role:?} encoder shutdown retained {} callback-owned texture leases",
                    runtime.retained_tickets.len()
                ),
            ));
        }
        // A drained encoder has produced every output, so any ticket still
        // retained is a surface the MFT itself references (NVIDIA keeps its
        // last input). The worker drops the transform before its tickets, so
        // no lease returns while the transform can read it.
        let transform_held = runtime.retained_tickets.len();
        if transform_held > 0 {
            tracing::info!(
                "{role:?} encoder released {transform_held} transform-held texture lease(s) at teardown"
            );
        }
        let diagnostics = runtime.encoder.diagnostics();
        let mut state = shared.lock_state();
        state.released_leases.extend(released);
        state.diagnostics = diagnostics;
        let progress = shared.take_progress_locked(&mut state);
        Ok(WindowsD3d11EncoderShutdown {
            progress,
            diagnostics,
        })
    }

    struct CaptureInput {
        destination: ID3D11Texture2D,
        timeout_ms: u32,
    }
    struct CaptureOutput {
        pointer: Option<(WindowsD3d11CaptureDecision, WindowsD3d11RuntimeAcquisition)>,
        metadata: Option<WindowsD3d11CaptureSubmissionMetadata>,
        diagnostics: WindowsD3d11CaptureDiagnostics,
    }
    // Field drop order keeps native objects and their COM interfaces inside the
    // initialized apartment through actual driver close.
    struct CaptureWorker {
        capture: WindowsD3d11CaptureRuntime,
        device: WindowsD3d11Device,
        _apartment: ComApartment,
    }
    #[derive(Clone, Debug)]
    struct CaptureReply {
        sender: SyncSender<Result<Option<WindowsD3d11RawCaptureSubmission>, WindowsD3d11Error>>,
        publication: Arc<Mutex<()>>,
    }
    impl CaptureReply {
        // The unsent value returns its exact raw lease for bounded retirement;
        // avoid an extra allocation on every successful capture publication.
        #[allow(clippy::result_large_err)]
        fn try_send(
            &self,
            result: Result<Option<WindowsD3d11RawCaptureSubmission>, WindowsD3d11Error>,
        ) -> Result<
            (),
            TrySendError<Result<Option<WindowsD3d11RawCaptureSubmission>, WindowsD3d11Error>>,
        > {
            let _publication = self.publication.lock().unwrap_or_else(|p| p.into_inner());
            self.sender.try_send(result)
        }
    }
    struct PendingCapture {
        producer: WindowsD3d11ProducerTextureLease,
        consumers: Vec<WindowsD3d11MediaRole>,
        reply: CaptureReply,
    }
    struct ManagedCapture {
        plan: WindowsD3d11CapturePlan,
        owner: CaptureOwner<CaptureInput, CaptureOutput, WindowsD3d11Error>,
        diagnostics: WindowsD3d11CaptureDiagnostics,
        /// The plan and diagnostics of the capture that opened on the worker.
        /// The plan can differ from `plan` (Desktop Duplication → WGC).
        opened_diagnostics:
            Arc<Mutex<Option<(WindowsD3d11CapturePlan, WindowsD3d11CaptureDiagnostics)>>>,
        panic_notified: bool,
        starting: Option<SyncSender<Result<WindowsD3d11CaptureSession, WindowsD3d11Error>>>,
        started_at: Instant,
        pending: Option<PendingCapture>,
        stopped: Option<SyncSender<Result<bool, WindowsD3d11Error>>>,
    }

    struct WindowsD3d11MediaRuntimeState {
        contract: WindowsD3d11MediaAuthorityState,
        capture: Option<ManagedCapture>,
        retiring_captures: Vec<ManagedCapture>,
        wake_event: Option<Arc<WindowsD3d11WakeEvent>>,
        compositor: Result<WindowsD3d11Compositor, WindowsD3d11CompositorError>,
        /// Plan 190 S4: created by the first composition with a live
        /// background, released by the first one without.
        live_background: Option<crate::live_background::d3d11::LiveBackgroundD3d11Renderer>,
        /// #1042: each encoder's worker thread. The handle joins its worker
        /// when dropped, so this map must drop before the texture pool.
        encoders: BTreeMap<WindowsD3d11MediaRole, WindowsD3d11EncoderWorker>,
        /// The same workers' shared state, which clients read directly.
        encoder_registry: WindowsD3d11EncoderRegistry,
        presenter: Option<WindowsD3d11Presenter>,
        presenter_last_error: Option<WindowsD3d11Error>,
        /// Plan 260 S0.2b: the preview handed to another process, beside
        /// (or instead of) the presenter. One at a time.
        preview_handover: Option<WindowsD3d11PreviewHandover>,
        preview_handover_tokens: u64,
        /// Shared with the clients: the session composes the preview while
        /// it is set, even with no presenter configured.
        preview_handover_active: Arc<AtomicBool>,
        /// #3117: the performance check's own read-back (shared with the
        /// clients). While on, this generation reads the Preview back into
        /// staging of its own and counts the frames; nothing reaches the
        /// CPU preview ring.
        private_preview_read_back: Arc<WindowsD3d11PrivatePreviewReadBack>,
        /// #3117 review: whether this generation published to the CPU
        /// preview ring, so its retirement clears only a ring it fed.
        preview_ring_use: PreviewRingUse,
        /// Plan 260 D17/R2: the Preview read back for the CPU preview ring
        /// while one wants it (`preview_cpu_readback.rs`).
        cpu_readback: Option<crate::windows_d3d11_cpu_readback::WindowsD3d11CpuReadback>,
        /// The read-back failed this generation (logged once; retried on the
        /// next frame).
        cpu_readback_failed: bool,
        /// Encoder ownership counters survive successful shutdown/removal so
        /// the final authority snapshot includes drain/flush timeout evidence.
        retired_encoder_counters: WindowsD3d11MediaRuntimeCounters,
        /// #1042: per-stage wall time of this media thread.
        stage_timers: WindowsD3d11MediaStageTimers,
    }

    impl WindowsD3d11MediaRuntimeState {
        fn new(
            generation: u64,
            compositor: Result<WindowsD3d11Compositor, WindowsD3d11CompositorError>,
            encoder_registry: WindowsD3d11EncoderRegistry,
        ) -> Result<Self, WindowsD3d11Error> {
            Ok(Self {
                contract: WindowsD3d11MediaAuthorityState::new(generation, compositor.is_ok())?,
                capture: None,
                retiring_captures: Vec::new(),
                wake_event: None,
                compositor,
                live_background: None,
                encoders: BTreeMap::new(),
                encoder_registry,
                presenter: None,
                presenter_last_error: None,
                preview_handover: None,
                preview_handover_tokens: 0,
                preview_handover_active: Arc::new(AtomicBool::new(false)),
                private_preview_read_back: Arc::default(),
                preview_ring_use: PreviewRingUse::default(),
                cpu_readback: None,
                cpu_readback_failed: false,
                retired_encoder_counters: WindowsD3d11MediaRuntimeCounters::default(),
                stage_timers: WindowsD3d11MediaStageTimers::default(),
            })
        }
    }

    /// Which stage a queued command's wall time belongs to (#1042).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum MediaCommandStage {
        Compose,
        /// Handing an input to an encoder worker.
        EncoderSubmit,
        /// Status reads and capture acquisition: steady-state bookkeeping.
        Other,
        /// Opening or closing a capture, encoder or preview. Its seconds-long
        /// device work is expected and is kept out of the busy-loop record.
        Setup,
    }

    impl MediaCommandStage {
        fn of(command: &WindowsD3d11MediaCommand) -> Self {
            match command {
                WindowsD3d11MediaCommand::ComposeScene { .. } => Self::Compose,
                WindowsD3d11MediaCommand::SubmitEncoderTexture { .. } => Self::EncoderSubmit,
                WindowsD3d11MediaCommand::Status { .. }
                | WindowsD3d11MediaCommand::AcquireCapture { .. }
                | WindowsD3d11MediaCommand::PreviewStatus { .. } => Self::Other,
                WindowsD3d11MediaCommand::RenderTestPattern { .. }
                | WindowsD3d11MediaCommand::StartCapture { .. }
                | WindowsD3d11MediaCommand::StopCapture { .. }
                | WindowsD3d11MediaCommand::CreateEncoder { .. }
                | WindowsD3d11MediaCommand::ShutdownEncoder { .. }
                | WindowsD3d11MediaCommand::ConfigurePreview { .. }
                | WindowsD3d11MediaCommand::DestroyPreview { .. }
                | WindowsD3d11MediaCommand::OpenPreviewHandover { .. }
                | WindowsD3d11MediaCommand::ClosePreviewHandover { .. } => Self::Setup,
            }
        }
    }

    fn micros_since(started_at: Instant) -> u64 {
        u64::try_from(started_at.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct WindowsD3d11CaptureSession {
        pub(crate) plan: WindowsD3d11CapturePlan,
        pub(crate) diagnostics: WindowsD3d11CaptureDiagnostics,
    }

    /// The bytes of one CPU upload, shared with the owner that already holds
    /// them instead of copied (plan 191). Overlays, banners and images hand
    /// over their prepared `Arc<Vec<u8>>`; the session pump hands over the
    /// published capture or camera frame itself. An owner's bytes must not
    /// change while it is shared; the compositor only borrows them for the
    /// one upload call.
    #[derive(Clone)]
    pub(crate) struct WindowsD3d11UploadPixels(Arc<dyn AsRef<[u8]> + Send + Sync>);

    impl WindowsD3d11UploadPixels {
        /// Share an owner whose bytes stay unchanged while it lives.
        pub(crate) fn shared(owner: impl AsRef<[u8]> + Send + Sync + 'static) -> Self {
            Self(Arc::new(owner))
        }

        pub(crate) fn as_slice(&self) -> &[u8] {
            AsRef::<[u8]>::as_ref(&*self.0)
        }
    }

    impl From<Arc<Vec<u8>>> for WindowsD3d11UploadPixels {
        fn from(pixels: Arc<Vec<u8>>) -> Self {
            Self(pixels)
        }
    }

    impl fmt::Debug for WindowsD3d11UploadPixels {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("WindowsD3d11UploadPixels")
                .field("len", &self.as_slice().len())
                .finish_non_exhaustive()
        }
    }

    #[derive(Debug, Clone)]
    pub(crate) enum WindowsD3d11CompositionSource {
        TextureLease {
            source_id: u64,
            ticket: WindowsD3d11TextureLeaseTicket,
        },
        BgraUpload {
            source_id: u64,
            pixels: WindowsD3d11UploadPixels,
            dimensions: WindowsD3d11OutputDimensions,
            row_pitch: u32,
            pixel_order: WindowsD3d11UploadPixelOrder,
            content_revision: u64,
            immutable: bool,
        },
        /// Plan 190 S4: the live background, rendered on the media thread
        /// just before the compose into a frame of the layer's declared size
        /// (`sizes::internal_size` Full for `output`).
        LiveBackground {
            source_id: u64,
            input: Box<crate::live_background::LiveBackgroundFrameInput>,
            /// The primary leg's output size.
            output: (u32, u32),
            /// The prepared poster the still draws, when there is one.
            poster: Option<crate::compositor::WindowsSceneImage>,
        },
    }

    impl WindowsD3d11CompositionSource {
        fn source_id(&self) -> u64 {
            match self {
                Self::TextureLease { source_id, .. }
                | Self::BgraUpload { source_id, .. }
                | Self::LiveBackground { source_id, .. } => *source_id,
            }
        }
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) struct WindowsD3d11CompositionConsumers {
        pub(crate) preview: Vec<WindowsD3d11MediaRole>,
        pub(crate) primary: Vec<WindowsD3d11MediaRole>,
        pub(crate) auxiliary: Vec<WindowsD3d11MediaRole>,
    }

    impl WindowsD3d11CompositionConsumers {
        fn for_output(&self, role: WindowsD3d11EncodedOutputRole) -> &Vec<WindowsD3d11MediaRole> {
            match role {
                WindowsD3d11EncodedOutputRole::Primary => &self.primary,
                WindowsD3d11EncodedOutputRole::Auxiliary => &self.auxiliary,
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum WindowsD3d11ComposedTextureKind {
        CapturedBgra,
        PreviewBgra,
        PrimaryNv12,
        AuxiliaryNv12,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11TicketedTexture {
        pub(crate) kind: WindowsD3d11ComposedTextureKind,
        pub(crate) lease: WindowsD3d11PublishedTextureLease,
        pub(crate) width: u32,
        pub(crate) height: u32,
        pub(crate) sequence: u64,
        pub(crate) tickets: Vec<WindowsD3d11TextureLeaseTicket>,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11CaptureFrameSubmission {
        pub(crate) metadata: WindowsD3d11CaptureSubmissionMetadata,
        pub(crate) texture: WindowsD3d11TicketedTexture,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11CompositionSubmission {
        pub(crate) frame: WindowsD3d11ComposedFrame,
        pub(crate) diagnostics: WindowsD3d11CompositorDiagnostics,
        pub(crate) textures: Vec<WindowsD3d11TicketedTexture>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct WindowsD3d11PreviewOffer {
        pub(crate) sequence: u64,
        pub(crate) replaced_sequence: Option<u64>,
    }

    #[derive(Debug)]
    struct WindowsD3d11QueuedPreviewFrame {
        ticket: WindowsD3d11TextureLeaseTicket,
        preview_generation: u64,
        source_live: bool,
        /// The committed scene revision the frame was composed from.
        scene_revision: Option<u64>,
        /// Starts the presenter's handoff-to-present latency sample.
        offered_at: Instant,
    }

    #[derive(Debug)]
    struct WindowsD3d11RawCaptureSubmission {
        metadata: WindowsD3d11CaptureSubmissionMetadata,
        lease: WindowsD3d11PublishedTextureLease,
        dimensions: WindowsD3d11TextureDimensions,
    }

    #[derive(Debug)]
    struct WindowsD3d11RawComposedTexture {
        kind: WindowsD3d11ComposedTextureKind,
        lease: WindowsD3d11PublishedTextureLease,
        dimensions: WindowsD3d11OutputDimensions,
    }

    #[derive(Debug)]
    struct WindowsD3d11RawCompositionSubmission {
        frame: WindowsD3d11ComposedFrame,
        diagnostics: WindowsD3d11CompositorDiagnostics,
        textures: Vec<WindowsD3d11RawComposedTexture>,
    }

    #[derive(Debug)]
    enum WindowsD3d11MediaCommand {
        Status {
            reply: SyncSender<Result<WindowsD3d11DeviceStatus, WindowsD3d11Error>>,
        },
        RenderTestPattern {
            sequence: u64,
            consumers: Vec<WindowsD3d11MediaRole>,
            reply: SyncSender<Result<WindowsD3d11TestPatternSubmission, WindowsD3d11Error>>,
        },
        StartCapture {
            plan: WindowsD3d11CapturePlan,
            reply: SyncSender<Result<WindowsD3d11CaptureSession, WindowsD3d11Error>>,
        },
        AcquireCapture {
            timeout_ms: u32,
            consumers: Vec<WindowsD3d11MediaRole>,
            reply: CaptureReply,
        },
        StopCapture {
            reply: SyncSender<Result<bool, WindowsD3d11Error>>,
        },
        ComposeScene {
            plan: WindowsD3d11ScenePlan,
            sources: Vec<WindowsD3d11CompositionSource>,
            consumers: WindowsD3d11CompositionConsumers,
            reply: SyncSender<Result<WindowsD3d11RawCompositionSubmission, WindowsD3d11Error>>,
        },
        CreateEncoder {
            role: WindowsD3d11MediaRole,
            config: MediaFoundationEncoderConfig,
            in_flight_capacity: usize,
            reply: SyncSender<Result<WindowsD3d11EncoderStatus, WindowsD3d11Error>>,
        },
        SubmitEncoderTexture {
            ticket: WindowsD3d11TextureLeaseTicket,
            input_pts_100ns: i64,
            duration_100ns: i64,
            submitted_at_micros: u64,
            reply: SyncSender<
                Result<WindowsD3d11EncoderProgress, WindowsD3d11EncoderSubmissionFailure>,
            >,
        },
        ShutdownEncoder {
            role: WindowsD3d11MediaRole,
            timeout_ms: u32,
            reply: SyncSender<Result<WindowsD3d11EncoderProgress, WindowsD3d11Error>>,
        },
        ConfigurePreview {
            placement: WindowsD3d11PreviewPlacement,
            reply: SyncSender<Result<WindowsD3d11PresenterStatus, WindowsD3d11Error>>,
        },
        PreviewStatus {
            reply: SyncSender<Result<WindowsD3d11PresenterStatus, WindowsD3d11Error>>,
        },
        DestroyPreview {
            reply: SyncSender<Result<bool, WindowsD3d11Error>>,
        },
        OpenPreviewHandover {
            route: crate::protocol::PreviewHandoverRoute,
            consumer_pid: u32,
            reply: SyncSender<Result<WindowsD3d11PreviewHandoverGrant, WindowsD3d11Error>>,
        },
        /// Closes the hand-over only if it is still the one `token` names.
        ClosePreviewHandover { token: u64 },
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct WindowsD3d11TestPatternSubmission {
        pub(crate) texture: WindowsD3d11PublishedTextureLease,
        pub(crate) metadata: WindowsD3d11TestPatternMetadata,
    }

    /// #3117: see `WindowsD3d11MediaClient::keep_preview_read_back_private`.
    #[derive(Debug, Default)]
    pub(crate) struct WindowsD3d11PrivatePreviewReadBack {
        enabled: AtomicBool,
        frames: AtomicU64,
    }

    impl WindowsD3d11PrivatePreviewReadBack {
        fn enabled(&self) -> bool {
            self.enabled.load(AtomicOrdering::Acquire)
        }
    }

    #[derive(Clone)]
    pub(crate) struct WindowsD3d11MediaClient {
        command_sender: SyncSender<QueuedMediaCommand>,
        release_sender: WindowsD3d11TextureLeaseReleaseSender,
        wake_event: Arc<WindowsD3d11WakeEvent>,
        selection: WindowsDxgiOutputSelection,
        generation: u64,
        preview_slot: Arc<Mutex<Option<WindowsD3d11QueuedPreviewFrame>>>,
        preview_replaced_frames: Arc<AtomicU64>,
        preview_handover_active: Arc<AtomicBool>,
        private_preview_read_back: Arc<WindowsD3d11PrivatePreviewReadBack>,
        /// #1042: the live encoder workers. Polls, status reads and drains go
        /// straight to them; only submissions pass through the media thread,
        /// which owns the texture pool the tickets are checked against.
        encoders: WindowsD3d11EncoderRegistry,
    }

    /// One bounded capture request. Polling never waits on the native driver;
    /// dropping it returns any already queued lease, while a later actor reply
    /// observes disconnection and releases its own roles.
    pub(crate) struct WindowsD3d11CapturePoll {
        publication: Arc<Mutex<()>>,
        response:
            Option<Receiver<Result<Option<WindowsD3d11RawCaptureSubmission>, WindowsD3d11Error>>>,
        client: WindowsD3d11MediaClient,
    }
    impl WindowsD3d11CapturePoll {
        pub(crate) fn poll(
            &mut self,
        ) -> Option<Result<Option<WindowsD3d11CaptureFrameSubmission>, WindowsD3d11Error>> {
            let response = self.response.as_ref()?;
            let result = match response.try_recv() {
                Ok(result) => result.and_then(|frame| self.client.ticket_capture(frame)),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(capture_unavailable("Capture response channel closed"))
                }
            };
            self.response = None;
            Some(result)
        }
    }
    impl Drop for WindowsD3d11CapturePoll {
        fn drop(&mut self) {
            let _publication = self.publication.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(response) = self.response.take() {
                // Hold the same fence as the publisher through receiver drop;
                // no successful late send can fall between drain and disconnect.
                for frame in response.try_iter().flatten() {
                    drop(self.client.ticket_capture(frame));
                }
            }
        }
    }

    impl fmt::Debug for WindowsD3d11MediaClient {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("WindowsD3d11MediaClient")
                .field("selection", &self.selection)
                .field("generation", &self.generation)
                .finish_non_exhaustive()
        }
    }

    impl WindowsD3d11MediaClient {
        pub(crate) fn status(&self) -> Result<WindowsD3d11DeviceStatus, WindowsD3d11Error> {
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::Status { reply })?;
            receive_response(response)
        }

        pub(crate) fn render_test_pattern(
            &self,
            sequence: u64,
            consumers: Vec<WindowsD3d11MediaRole>,
        ) -> Result<WindowsD3d11TestPatternSubmission, WindowsD3d11Error> {
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::RenderTestPattern {
                sequence,
                consumers,
                reply,
            })?;
            receive_response(response)
        }

        pub(crate) const fn adapter_luid(&self) -> DxgiAdapterLuid {
            self.selection.adapter_luid
        }

        pub(crate) fn start_capture(
            &self,
            plan: WindowsD3d11CapturePlan,
        ) -> Result<WindowsD3d11CaptureSession, WindowsD3d11Error> {
            if plan.generation != self.generation
                || plan.selection.adapter_luid != self.selection.adapter_luid
                || plan.selection.output_index != self.selection.output_index
            {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::StaleGeneration,
                    "capture plan does not match this media-thread generation and output",
                ));
            }
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::StartCapture { plan, reply })?;
            receive_response(response)
        }

        pub(crate) fn begin_capture_poll(
            &self,
            timeout_ms: u32,
            consumers: Vec<WindowsD3d11MediaRole>,
        ) -> Result<WindowsD3d11CapturePoll, WindowsD3d11Error> {
            if timeout_ms > MAX_CAPTURE_WAIT_MS {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::UnsupportedCapability,
                    format!(
                        "capture wait {timeout_ms}ms exceeds the bounded media-thread limit of {MAX_CAPTURE_WAIT_MS}ms"
                    ),
                ));
            }
            validate_consumer_roles("captured BGRA", &consumers, false)?;
            let (sender, response) = mpsc::sync_channel(1);
            let publication = Arc::new(Mutex::new(()));
            let reply = CaptureReply {
                sender,
                publication: publication.clone(),
            };
            self.enqueue(WindowsD3d11MediaCommand::AcquireCapture {
                timeout_ms,
                consumers,
                reply,
            })?;
            Ok(WindowsD3d11CapturePoll {
                publication,
                response: Some(response),
                client: self.clone(),
            })
        }

        pub(crate) fn acquire_capture(
            &self,
            timeout_ms: u32,
            consumers: Vec<WindowsD3d11MediaRole>,
        ) -> Result<Option<WindowsD3d11CaptureFrameSubmission>, WindowsD3d11Error> {
            let mut pending = self.begin_capture_poll(timeout_ms, consumers)?;
            match pending
                .response
                .as_ref()
                .expect("new capture response")
                .recv_timeout(MEDIA_RESPONSE_TIMEOUT)
            {
                Ok(result) => {
                    pending.response = None;
                    self.ticket_capture(result?)
                }
                Err(error) => Err(capture_unavailable(&format!(
                    "Capture response did not complete: {error}"
                ))),
            }
        }

        fn ticket_capture(
            &self,
            submission: Option<WindowsD3d11RawCaptureSubmission>,
        ) -> Result<Option<WindowsD3d11CaptureFrameSubmission>, WindowsD3d11Error> {
            submission
                .map(|submission| {
                    Ok(WindowsD3d11CaptureFrameSubmission {
                        metadata: submission.metadata,
                        texture: self.ticketed_texture(
                            WindowsD3d11ComposedTextureKind::CapturedBgra,
                            submission.lease,
                            submission.dimensions.width,
                            submission.dimensions.height,
                            submission.metadata.sequence,
                        )?,
                    })
                })
                .transpose()
        }

        pub(crate) fn begin_stop_capture(
            &self,
        ) -> Result<mpsc::Receiver<Result<bool, WindowsD3d11Error>>, WindowsD3d11Error> {
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::StopCapture { reply })?;
            Ok(response)
        }

        pub(crate) fn stop_capture(&self) -> Result<bool, WindowsD3d11Error> {
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::StopCapture { reply })?;
            receive_response(response)
        }

        pub(crate) fn compose_scene(
            &self,
            plan: WindowsD3d11ScenePlan,
            sources: Vec<WindowsD3d11CompositionSource>,
            consumers: WindowsD3d11CompositionConsumers,
        ) -> Result<WindowsD3d11CompositionSubmission, WindowsD3d11Error> {
            validate_composition_command(self, &plan, &sources, &consumers)?;
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::ComposeScene {
                plan,
                sources,
                consumers,
                reply,
            })?;
            let raw = receive_response(response)?;
            let mut textures = Vec::with_capacity(raw.textures.len());
            for texture in raw.textures {
                textures.push(self.ticketed_texture(
                    texture.kind,
                    texture.lease,
                    texture.dimensions.width,
                    texture.dimensions.height,
                    raw.frame.sequence,
                )?);
            }
            Ok(WindowsD3d11CompositionSubmission {
                frame: raw.frame,
                diagnostics: raw.diagnostics,
                textures,
            })
        }

        pub(crate) fn create_encoder(
            &self,
            role: WindowsD3d11MediaRole,
            config: MediaFoundationEncoderConfig,
            in_flight_capacity: usize,
        ) -> Result<WindowsD3d11EncoderStatus, WindowsD3d11Error> {
            validate_encoder_role(role)?;
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::CreateEncoder {
                role,
                config,
                in_flight_capacity,
                reply,
            })?;
            receive_response(response)
        }

        fn encoder_worker(
            &self,
            role: WindowsD3d11MediaRole,
        ) -> Result<Arc<WindowsD3d11EncoderWorkerShared>, WindowsD3d11Error> {
            validate_encoder_role(role)?;
            self.encoders
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&role)
                .cloned()
                .ok_or_else(|| encoder_missing(role))
        }

        pub(crate) fn encoder_status(
            &self,
            role: WindowsD3d11MediaRole,
        ) -> Result<WindowsD3d11EncoderStatus, WindowsD3d11Error> {
            Ok(self.encoder_worker(role)?.status())
        }

        /// Transfers one role-bound NV12 ticket to the media authority. On
        /// success the caller no longer owns recycling authority: the media
        /// thread checks the ticket against its pool and hands it to the
        /// role's encoder worker, which retains it until IMFTrackedSample
        /// reports the scalar lease release. Success means accepted, not yet
        /// encoded; a worker failure surfaces on the next poll or submit.
        pub(crate) fn submit_encoder_texture(
            &self,
            ticket: WindowsD3d11TextureLeaseTicket,
            input_pts_100ns: i64,
            duration_100ns: i64,
            submitted_at_micros: u64,
        ) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11EncoderSubmissionFailure> {
            let metadata = ticket.metadata();
            if let Err(error) = validate_encoder_ticket(self, metadata) {
                return Err(WindowsD3d11EncoderSubmissionFailure {
                    error,
                    progress: None,
                });
            }
            if input_pts_100ns < 0 || duration_100ns <= 0 {
                return Err(WindowsD3d11EncoderSubmissionFailure {
                    error: WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::InvalidLease,
                        "encoder submission requires non-negative PTS and positive duration",
                    ),
                    progress: None,
                });
            }
            let (reply, response) = mpsc::sync_channel(1);
            if let Err(error) = self.enqueue(WindowsD3d11MediaCommand::SubmitEncoderTexture {
                ticket,
                input_pts_100ns,
                duration_100ns,
                submitted_at_micros,
                reply,
            }) {
                return Err(WindowsD3d11EncoderSubmissionFailure {
                    error,
                    progress: None,
                });
            }
            receive_encoder_submission(response)
        }

        /// The output and releases the role's worker collected since the last
        /// call. Reads shared state only: it never waits on the media thread
        /// or on a transform call in progress.
        pub(crate) fn poll_encoder(
            &self,
            role: WindowsD3d11MediaRole,
        ) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11Error> {
            self.encoder_worker(role)?.poll()
        }

        /// #3116 review: the writer's hold on the role's worker for the
        /// inputs it accepted, collected also after the worker failed and
        /// after its generation retired (which clears this registry). Reads
        /// shared state only, like [`Self::poll_encoder`].
        pub(crate) fn encoder_accepted_inputs(
            &self,
            role: WindowsD3d11MediaRole,
        ) -> Result<WindowsD3d11EncoderAcceptedInputs, WindowsD3d11Error> {
            Ok(WindowsD3d11EncoderAcceptedInputs(
                self.encoder_worker(role)?,
            ))
        }

        /// Submits every input already accepted, then drains the transform.
        /// The writer receives every submit's answer before it drains, so
        /// those inputs are already in the worker's queue.
        pub(crate) fn drain_encoder(
            &self,
            role: WindowsD3d11MediaRole,
            timeout_ms: u32,
        ) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11Error> {
            validate_encoder_wait(role, timeout_ms)?;
            let worker = self.encoder_worker(role)?;
            let (reply, response) = mpsc::sync_channel(1);
            worker
                .send(WindowsD3d11EncoderWorkerCommand::Drain { timeout_ms, reply })
                .map_err(|error| encoder_worker_send_error(role, &error))?;
            receive_response_with_timeout(response, encoder_response_timeout(timeout_ms))
        }

        /// Flushes, waits for tracked releases, and removes one encoder role.
        /// A timeout leaves the encoder and all retained tickets in place.
        pub(crate) fn shutdown_encoder(
            &self,
            role: WindowsD3d11MediaRole,
            timeout_ms: u32,
        ) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11Error> {
            validate_encoder_wait(role, timeout_ms)?;
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::ShutdownEncoder {
                role,
                timeout_ms,
                reply,
            })?;
            receive_response_with_timeout(response, encoder_response_timeout(timeout_ms))
        }

        pub(crate) fn configure_preview(
            &self,
            placement: WindowsD3d11PreviewPlacement,
        ) -> Result<WindowsD3d11PresenterStatus, WindowsD3d11Error> {
            // Validation belongs to the media thread so every rejected
            // reconfiguration can atomically retire a previously healthy
            // presenter and make PreviewStatus report the new error.
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::ConfigurePreview { placement, reply })?;
            receive_response(response)
        }

        pub(crate) fn preview_status(
            &self,
        ) -> Result<WindowsD3d11PresenterStatus, WindowsD3d11Error> {
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::PreviewStatus { reply })?;
            receive_response(response)
        }

        /// Capacity-one latest-wins preview ingress. Replacing a pending frame
        /// drops its role ticket immediately; capture and encoder commands are
        /// never blocked behind stale preview work.
        pub(crate) fn offer_preview(
            &self,
            ticket: WindowsD3d11TextureLeaseTicket,
            preview_generation: u64,
            source_live: bool,
            scene_revision: Option<u64>,
        ) -> Result<WindowsD3d11PreviewOffer, WindowsD3d11Error> {
            let metadata = ticket.metadata();
            if metadata.generation != self.generation
                || metadata.synchronization.generation != self.generation
                || metadata.adapter_luid != self.selection.adapter_luid
                || metadata.role != WindowsD3d11MediaRole::Preview
                || metadata.format != WindowsD3d11TextureFormat::Bgra8Unorm
                || (preview_generation == 0
                    && !self.preview_handover_active()
                    && super::preview_read_back_target(
                        self.private_preview_read_back.enabled(),
                        crate::preview_cpu_readback::readback().wanted(),
                    ) == super::PreviewReadBackTarget::Nobody)
            {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    "preview offer requires a same-authority, role-bound BGRA ticket",
                ));
            }
            let sequence = metadata.sequence;
            let replaced = {
                let mut slot = self.preview_slot.lock().map_err(|_| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::CommandChannelClosed,
                        "latest-wins preview slot lock was poisoned",
                    )
                })?;
                slot.replace(WindowsD3d11QueuedPreviewFrame {
                    ticket,
                    preview_generation,
                    source_live,
                    scene_revision,
                    offered_at: Instant::now(),
                })
            };
            let replaced_sequence = replaced
                .as_ref()
                .map(|frame| frame.ticket.metadata().sequence);
            if replaced.is_some() {
                self.preview_replaced_frames.fetch_add(1, Ordering::Relaxed);
            }
            drop(replaced);
            self.wake()?;
            Ok(WindowsD3d11PreviewOffer {
                sequence,
                replaced_sequence,
            })
        }

        pub(crate) fn destroy_preview(&self) -> Result<bool, WindowsD3d11Error> {
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::DestroyPreview { reply })?;
            receive_response(response)
        }

        /// Plan 260 S0.2b: hands the preview to `consumer_pid` by `route`.
        pub(crate) fn open_preview_handover(
            &self,
            route: crate::protocol::PreviewHandoverRoute,
            consumer_pid: u32,
        ) -> Result<WindowsD3d11PreviewHandoverGrant, WindowsD3d11Error> {
            let (reply, response) = mpsc::sync_channel(1);
            self.enqueue(WindowsD3d11MediaCommand::OpenPreviewHandover {
                route,
                consumer_pid,
                reply,
            })?;
            receive_response(response)
        }

        /// Queued without waiting: a closing connection never blocks on the
        /// media thread. A full or closed queue means the generation is going
        /// away, and its hand-over with it.
        pub(crate) fn close_preview_handover(&self, token: u64) {
            let _ = self.enqueue(WindowsD3d11MediaCommand::ClosePreviewHandover { token });
            let _ = self.wake();
        }

        /// Whether a process holds the preview hand-over (the session then
        /// composes the preview with no presenter configured).
        pub(crate) fn preview_handover_active(&self) -> bool {
            self.preview_handover_active.load(Ordering::Acquire)
        }

        /// #3117: the performance check's rung reads this generation's
        /// Preview back as a take's CPU preview ring would, into staging of
        /// its own; the frames are counted and dropped. One-way: the rung's
        /// media thread retires with the rung.
        pub(crate) fn keep_preview_read_back_private(&self) {
            self.private_preview_read_back
                .enabled
                .store(true, Ordering::Release);
        }

        /// Frames the private read-back mapped (see
        /// `keep_preview_read_back_private`).
        pub(crate) fn private_preview_read_back_frames(&self) -> u64 {
            self.private_preview_read_back
                .frames
                .load(Ordering::Acquire)
        }

        pub(crate) fn texture_ticket(
            &self,
            submission: &WindowsD3d11TestPatternSubmission,
            role: WindowsD3d11MediaRole,
        ) -> Result<WindowsD3d11TextureLeaseTicket, WindowsD3d11Error> {
            if submission.texture.generation != self.generation
                || !submission.texture.consumers.contains(&role)
            {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    "test-pattern submission does not grant the requested role in this generation",
                ));
            }
            let dimensions = submission.metadata.dimensions();
            WindowsD3d11TextureLeaseTicket::new(
                WindowsD3d11TextureLeaseMetadata {
                    generation: submission.texture.generation,
                    lease_id: submission.texture.lease_id,
                    adapter_luid: self.selection.adapter_luid,
                    width: dimensions.width,
                    height: dimensions.height,
                    format: submission.texture.format,
                    sequence: submission.metadata.sequence,
                    synchronization: submission.texture.synchronization,
                    role,
                },
                self.release_sender.clone(),
            )
        }

        pub(crate) fn release_sender(&self) -> WindowsD3d11TextureLeaseReleaseSender {
            self.release_sender.clone()
        }

        /// Whether any role still has an encoder on this thread. A thread
        /// kept across a hand-over (#1330) is reused only when its previous
        /// session shut every encoder down.
        pub(crate) fn owns_encoders(&self) -> bool {
            !self
                .encoders
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_empty()
        }

        fn ticketed_texture(
            &self,
            kind: WindowsD3d11ComposedTextureKind,
            lease: WindowsD3d11PublishedTextureLease,
            width: u32,
            height: u32,
            sequence: u64,
        ) -> Result<WindowsD3d11TicketedTexture, WindowsD3d11Error> {
            if lease.generation != self.generation
                || lease.synchronization.generation != self.generation
                || lease.synchronization.fence_value == 0
                || width == 0
                || height == 0
            {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    "media-thread response returned invalid ticket metadata",
                ));
            }
            let mut tickets = Vec::with_capacity(lease.consumers.len());
            for role in &lease.consumers {
                tickets.push(WindowsD3d11TextureLeaseTicket::new(
                    WindowsD3d11TextureLeaseMetadata {
                        generation: lease.generation,
                        lease_id: lease.lease_id,
                        adapter_luid: self.selection.adapter_luid,
                        width,
                        height,
                        format: lease.format,
                        sequence,
                        synchronization: lease.synchronization,
                        role: *role,
                    },
                    self.release_sender.clone(),
                )?);
            }
            Ok(WindowsD3d11TicketedTexture {
                kind,
                lease,
                width,
                height,
                sequence,
                tickets,
            })
        }

        fn enqueue(&self, command: WindowsD3d11MediaCommand) -> Result<(), WindowsD3d11Error> {
            self.command_sender
                .try_send(QueuedMediaCommand {
                    enqueued_at: Instant::now(),
                    command,
                })
                .map_err(|error| match error {
                    TrySendError::Full(_) => WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::CommandQueueFull,
                        "bounded D3D11 media command queue is full",
                    ),
                    TrySendError::Disconnected(_) => WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::CommandChannelClosed,
                        "D3D11 media command queue is closed",
                    ),
                })?;
            self.wake()
        }

        fn wake(&self) -> Result<(), WindowsD3d11Error> {
            self.wake_event.signal()
        }
    }

    fn validate_consumer_roles(
        label: &str,
        consumers: &[WindowsD3d11MediaRole],
        allow_empty: bool,
    ) -> Result<(), WindowsD3d11Error> {
        if consumers.is_empty() && !allow_empty {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                format!("{label} requires at least one consumer role"),
            ));
        }
        let unique = consumers.iter().copied().collect::<BTreeSet<_>>();
        if unique.len() != consumers.len() {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                format!("{label} contains a duplicate consumer role"),
            ));
        }
        Ok(())
    }

    fn encoder_role(
        role: WindowsD3d11MediaRole,
    ) -> Result<WindowsD3d11EncoderRole, WindowsD3d11Error> {
        match role {
            WindowsD3d11MediaRole::Record => Ok(WindowsD3d11EncoderRole::Record),
            WindowsD3d11MediaRole::Stream => Ok(WindowsD3d11EncoderRole::Stream),
            WindowsD3d11MediaRole::Compositor | WindowsD3d11MediaRole::Preview => {
                Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::UnsupportedCapability,
                    format!("{role:?} is not a Media Foundation encoder role"),
                ))
            }
        }
    }

    fn validate_encoder_role(role: WindowsD3d11MediaRole) -> Result<(), WindowsD3d11Error> {
        encoder_role(role).map(|_| ())
    }

    fn validate_encoder_ticket(
        client: &WindowsD3d11MediaClient,
        metadata: WindowsD3d11TextureLeaseMetadata,
    ) -> Result<(), WindowsD3d11Error> {
        validate_encoder_role(metadata.role)?;
        if metadata.generation != client.generation
            || metadata.synchronization.generation != client.generation
            || metadata.adapter_luid != client.selection.adapter_luid
        {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                "encoder ticket does not belong to this media-thread generation and adapter",
            ));
        }
        if metadata.format != WindowsD3d11TextureFormat::Nv12 {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "Media Foundation GPU submission requires a role-bound NV12 ticket",
            ));
        }
        Ok(())
    }

    fn validate_encoder_wait(
        role: WindowsD3d11MediaRole,
        timeout_ms: u32,
    ) -> Result<(), WindowsD3d11Error> {
        validate_encoder_role(role)?;
        if timeout_ms == 0 || timeout_ms > MAX_ENCODER_WAIT_MS {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::UnsupportedCapability,
                format!(
                    "encoder wait must be between 1ms and {MAX_ENCODER_WAIT_MS}ms, got {timeout_ms}ms"
                ),
            ));
        }
        Ok(())
    }

    fn encoder_response_timeout(timeout_ms: u32) -> Duration {
        MEDIA_RESPONSE_TIMEOUT + Duration::from_millis(u64::from(timeout_ms))
    }

    fn validate_composition_command(
        client: &WindowsD3d11MediaClient,
        plan: &WindowsD3d11ScenePlan,
        sources: &[WindowsD3d11CompositionSource],
        consumers: &WindowsD3d11CompositionConsumers,
    ) -> Result<(), WindowsD3d11Error> {
        if plan.generation != client.generation
            || plan.adapter_luid != client.selection.adapter_luid
        {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::StaleGeneration,
                "composition plan does not match this media-thread authority",
            ));
        }
        if sources.len() > MAX_COMPOSITION_SOURCES {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::UnsupportedCapability,
                format!(
                    "composition has {} sources; bounded command limit is {MAX_COMPOSITION_SOURCES}",
                    sources.len()
                ),
            ));
        }
        let mut source_ids = BTreeSet::new();
        let mut upload_bytes = 0usize;
        for source in sources {
            if !source_ids.insert(source.source_id()) {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidLease,
                    format!("composition source ID {} appears twice", source.source_id()),
                ));
            }
            match source {
                WindowsD3d11CompositionSource::TextureLease { ticket, .. } => {
                    let metadata = ticket.metadata();
                    if metadata.generation != client.generation
                        || metadata.adapter_luid != client.selection.adapter_luid
                        || metadata.role != WindowsD3d11MediaRole::Compositor
                        || metadata.format != WindowsD3d11TextureFormat::Bgra8Unorm
                    {
                        return Err(WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::InvalidLease,
                            "GPU composition source requires a same-generation BGRA ticket held by the Compositor role",
                        ));
                    }
                }
                WindowsD3d11CompositionSource::BgraUpload { pixels, .. } => {
                    let pixel_bytes = pixels.as_slice().len();
                    upload_bytes = upload_bytes.checked_add(pixel_bytes).ok_or_else(|| {
                        WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::UnsupportedCapability,
                            "composition upload byte count overflowed",
                        )
                    })?;
                }
                WindowsD3d11CompositionSource::LiveBackground { output, poster, .. } => {
                    if output.0 == 0 || output.1 == 0 {
                        return Err(WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::UnsupportedCapability,
                            "live background output has no size",
                        ));
                    }
                    let poster_bytes = poster.as_ref().map_or(0, |poster| poster.pixels.len());
                    upload_bytes = upload_bytes.checked_add(poster_bytes).ok_or_else(|| {
                        WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::UnsupportedCapability,
                            "composition upload byte count overflowed",
                        )
                    })?;
                }
            }
        }
        if upload_bytes > MAX_COMPOSITION_UPLOAD_BYTES {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::UnsupportedCapability,
                format!(
                    "composition uploads total {upload_bytes} bytes; bounded command limit is {MAX_COMPOSITION_UPLOAD_BYTES}"
                ),
            ));
        }
        validate_consumer_roles("BGRA preview", &consumers.preview, true)?;
        for output in &plan.encoded_outputs {
            validate_consumer_roles(
                match output.role {
                    WindowsD3d11EncodedOutputRole::Primary => "primary NV12",
                    WindowsD3d11EncodedOutputRole::Auxiliary => "auxiliary NV12",
                },
                consumers.for_output(output.role),
                false,
            )?;
        }
        if (!plan
            .encoded_outputs
            .iter()
            .any(|output| output.role == WindowsD3d11EncodedOutputRole::Primary)
            && !consumers.primary.is_empty())
            || (!plan
                .encoded_outputs
                .iter()
                .any(|output| output.role == WindowsD3d11EncodedOutputRole::Auxiliary)
                && !consumers.auxiliary.is_empty())
        {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "consumer roles were supplied for an encoded output absent from the scene plan",
            ));
        }
        if consumers.preview.is_empty() && plan.encoded_outputs.is_empty() {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "composition must export preview or at least one encoded output",
            ));
        }
        Ok(())
    }

    fn receive_response<T>(
        response: Receiver<Result<T, WindowsD3d11Error>>,
    ) -> Result<T, WindowsD3d11Error> {
        receive_response_with_timeout(response, MEDIA_RESPONSE_TIMEOUT)
    }

    fn receive_response_with_timeout<T>(
        response: Receiver<Result<T, WindowsD3d11Error>>,
        timeout: Duration,
    ) -> Result<T, WindowsD3d11Error> {
        response.recv_timeout(timeout).map_err(|error| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::ResponseTimeout,
                format!("D3D11 media response was not received: {error}"),
            )
        })?
    }

    fn receive_encoder_submission(
        response: Receiver<
            Result<WindowsD3d11EncoderProgress, WindowsD3d11EncoderSubmissionFailure>,
        >,
    ) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11EncoderSubmissionFailure> {
        response
            .recv_timeout(MEDIA_RESPONSE_TIMEOUT)
            .map_err(|error| WindowsD3d11EncoderSubmissionFailure {
                error: WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::ResponseTimeout,
                    format!("D3D11 encoder submission response was not received: {error}"),
                ),
                progress: None,
            })?
    }

    pub(crate) struct WindowsD3d11MediaThread {
        client: WindowsD3d11MediaClient,
        shutdown_requested: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    }

    impl fmt::Debug for WindowsD3d11MediaThread {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("WindowsD3d11MediaThread")
                .field("client", &self.client)
                .field("joinable", &self.join.is_some())
                .finish()
        }
    }

    impl WindowsD3d11MediaThread {
        pub(crate) fn spawn(
            selection: WindowsDxgiOutputSelection,
            generation: u64,
            pool_config: WindowsD3d11TexturePoolConfig,
        ) -> Result<Self, WindowsD3d11Error> {
            if generation == 0 {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::StaleGeneration,
                    "D3D11 media-thread generation zero is reserved",
                ));
            }
            let (command_sender, command_receiver) =
                mpsc::sync_channel(MEDIA_COMMAND_QUEUE_CAPACITY);
            let (release_sender, release_receiver) =
                WindowsD3d11TextureLeaseReleaseSender::bounded(MEDIA_RELEASE_QUEUE_CAPACITY)?;
            let (startup_sender, startup_receiver) = mpsc::sync_channel(1);
            let cancel_startup = Arc::new(AtomicBool::new(false));
            let thread_cancel = cancel_startup.clone();
            let preview_slot: Arc<Mutex<Option<WindowsD3d11QueuedPreviewFrame>>> =
                Arc::new(Mutex::new(None));
            let thread_preview_slot = Arc::clone(&preview_slot);
            let preview_replaced_frames = Arc::new(AtomicU64::new(0));
            let thread_preview_replaced_frames = Arc::clone(&preview_replaced_frames);
            let preview_handover_active = Arc::new(AtomicBool::new(false));
            let thread_preview_handover_active = Arc::clone(&preview_handover_active);
            let private_preview_read_back: Arc<WindowsD3d11PrivatePreviewReadBack> = Arc::default();
            let thread_private_preview_read_back = Arc::clone(&private_preview_read_back);
            let encoders: WindowsD3d11EncoderRegistry = Arc::new(Mutex::new(BTreeMap::new()));
            let thread_encoders = Arc::clone(&encoders);
            let join = thread::Builder::new()
                .name(format!("videorc-d3d11-media-{generation}"))
                .spawn(move || {
                    run_media_thread(
                        selection,
                        generation,
                        pool_config,
                        command_receiver,
                        release_receiver,
                        thread_preview_slot,
                        thread_preview_replaced_frames,
                        thread_preview_handover_active,
                        thread_private_preview_read_back,
                        thread_encoders,
                        startup_sender,
                        thread_cancel,
                    );
                })
                .map_err(|error| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::DeviceCreationFailed,
                        format!("spawning D3D11 media thread failed: {error}"),
                    )
                })?;
            let startup = match startup_receiver.recv_timeout(Duration::from_secs(10)) {
                Ok(startup) => startup?,
                Err(error) => {
                    cancel_startup.store(true, AtomicOrdering::Release);
                    return Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::ResponseTimeout,
                        format!("D3D11 media thread did not initialize in time: {error}"),
                    ));
                }
            };
            let release_sender = release_sender.with_wake_event(Arc::clone(&startup.wake_event));
            Ok(Self {
                client: WindowsD3d11MediaClient {
                    command_sender,
                    release_sender,
                    wake_event: startup.wake_event,
                    selection,
                    generation,
                    preview_slot,
                    preview_replaced_frames,
                    preview_handover_active,
                    private_preview_read_back,
                    encoders,
                },
                shutdown_requested: cancel_startup,
                join: Some(join),
            })
        }

        pub(crate) fn client(&self) -> WindowsD3d11MediaClient {
            self.client.clone()
        }

        pub(crate) fn shutdown(mut self) -> Result<(), WindowsD3d11Error> {
            self.shutdown_inner()
        }

        fn shutdown_inner(&mut self) -> Result<(), WindowsD3d11Error> {
            self.shutdown_requested.store(true, AtomicOrdering::Release);
            let signal_result = self.client.wake();
            if let Some(join) = self.join.take() {
                join.join().map_err(|_| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::DeviceLost,
                        "D3D11 media thread panicked during shutdown",
                    )
                })?;
            }
            signal_result
        }
    }

    impl Drop for WindowsD3d11MediaThread {
        fn drop(&mut self) {
            let _ = self.shutdown_inner();
        }
    }

    #[derive(Clone)]
    struct MediaThreadStartup {
        wake_event: Arc<WindowsD3d11WakeEvent>,
    }

    #[allow(clippy::too_many_arguments)]
    fn run_media_thread(
        selection: WindowsDxgiOutputSelection,
        generation: u64,
        pool_config: WindowsD3d11TexturePoolConfig,
        command_receiver: Receiver<QueuedMediaCommand>,
        release_receiver: Receiver<WindowsD3d11LeaseRelease>,
        preview_slot: Arc<Mutex<Option<WindowsD3d11QueuedPreviewFrame>>>,
        preview_replaced_frames: Arc<AtomicU64>,
        preview_handover_active: Arc<AtomicBool>,
        private_preview_read_back: Arc<WindowsD3d11PrivatePreviewReadBack>,
        encoder_registry: WindowsD3d11EncoderRegistry,
        startup_sender: SyncSender<Result<MediaThreadStartup, WindowsD3d11Error>>,
        cancel_startup: Arc<AtomicBool>,
    ) {
        let setup = (|| {
            let apartment = ComApartment::initialize()?;
            let event = Arc::new(WindowsD3d11WakeEvent::create()?);
            let device = WindowsD3d11Device::create(selection)?;
            let texture_pool =
                WindowsD3d11TexturePoolOwner::create(&device, generation, pool_config)?;
            let compositor = WindowsD3d11Compositor::new(&device, generation);
            let mut media_runtime =
                WindowsD3d11MediaRuntimeState::new(generation, compositor, encoder_registry)?;
            media_runtime.wake_event = Some(event.clone());
            media_runtime.preview_handover_active = Arc::clone(&preview_handover_active);
            media_runtime.private_preview_read_back = Arc::clone(&private_preview_read_back);
            Ok::<_, WindowsD3d11Error>((apartment, event, device, texture_pool, media_runtime))
        })();
        let Ok((apartment, event, mut device, mut texture_pool, mut media_runtime)) = setup else {
            let _ = startup_sender.send(setup.map(|_| unreachable!()));
            return;
        };
        let _apartment = apartment;
        if startup_sender
            .send(Ok(MediaThreadStartup {
                wake_event: Arc::clone(&event),
            }))
            .is_err()
            || cancel_startup.load(AtomicOrdering::Acquire)
        {
            return;
        }
        let mut metrics = WindowsD3d11MediaPumpMetrics::default();
        let mut message_lag_samples = WindowsD3d11LatencySamples::default();
        let mut command_lag_samples = WindowsD3d11LatencySamples::default();
        let mut shutdown = false;
        while !shutdown && !cancel_startup.load(AtomicOrdering::Acquire) {
            let handles = [event.0];
            // SAFETY: the event is alive for the duration of the wait. This
            // call also creates/serves this thread's Win32 message queue.
            unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    MEDIA_WAIT_TIMEOUT_MS,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }

            if cancel_startup.load(AtomicOrdering::Acquire) {
                break;
            }
            let iteration_started_at = Instant::now();
            let mut breakdown = WindowsD3d11MediaLoopBreakdown::default();
            poll_capture_owners(
                generation,
                &mut device,
                &mut texture_pool,
                &mut media_runtime,
            );
            breakdown.capture_poll_micros = micros_since(iteration_started_at);
            let message_count = drain_window_messages(&mut shutdown, &mut message_lag_samples);
            metrics.max_message_batch = metrics
                .max_message_batch
                .max(u32::try_from(message_count).unwrap_or(u32::MAX));
            metrics.max_message_lag_micros = message_lag_samples.max;

            let mut media_count = 0;
            while media_count < MEDIA_BATCH_LIMIT {
                match release_receiver.try_recv() {
                    Ok(release) => {
                        if texture_pool.state.release_role(release).is_err() {
                            metrics.stale_release_callbacks =
                                metrics.stale_release_callbacks.saturating_add(1);
                        }
                        media_count += 1;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
            while media_count < MEDIA_BATCH_LIMIT && !shutdown {
                match command_receiver.try_recv() {
                    Ok(queued) => {
                        let command_lag_micros = queued
                            .enqueued_at
                            .elapsed()
                            .as_micros()
                            .min(u128::from(u64::MAX))
                            as u64;
                        command_lag_samples.observe(command_lag_micros);
                        metrics.max_command_lag_micros = command_lag_samples.max;
                        // Each sorts its samples, and only a status shows them.
                        if matches!(queued.command, WindowsD3d11MediaCommand::Status { .. }) {
                            metrics.message_lag_p95_micros = message_lag_samples.p95();
                            metrics.command_lag_p95_micros = command_lag_samples.p95();
                        }
                        let stage = MediaCommandStage::of(&queued.command);
                        let command_started_at = Instant::now();
                        shutdown = handle_command(
                            queued.command,
                            selection,
                            generation,
                            &mut device,
                            &mut texture_pool,
                            &mut media_runtime,
                            metrics,
                        );
                        let command_micros = micros_since(command_started_at);
                        let slot = match stage {
                            MediaCommandStage::Compose => &mut breakdown.compose_micros,
                            MediaCommandStage::EncoderSubmit => {
                                &mut breakdown.encoder_submit_micros
                            }
                            MediaCommandStage::Other => &mut breakdown.other_command_micros,
                            MediaCommandStage::Setup => {
                                breakdown.ran_setup = true;
                                &mut breakdown.other_command_micros
                            }
                        };
                        *slot = slot.saturating_add(command_micros);
                        breakdown.commands = breakdown.commands.saturating_add(1);
                        media_count += 1;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        shutdown = true;
                    }
                }
            }
            if media_count < MEDIA_BATCH_LIMIT && !shutdown {
                let preview_frame = match preview_slot.lock() {
                    Ok(mut slot) => slot.take(),
                    Err(_) => {
                        media_runtime.presenter = None;
                        media_runtime.presenter_last_error = Some(WindowsD3d11Error::new(
                            WindowsD3d11ErrorCode::CommandChannelClosed,
                            "latest-wins preview slot lock was poisoned",
                        ));
                        None
                    }
                };
                let replaced = preview_replaced_frames.swap(0, AtomicOrdering::AcqRel);
                if let Some(presenter) = media_runtime.presenter.as_mut() {
                    presenter.note_latest_wins_drops(replaced);
                }
                if let Some(frame) = preview_frame {
                    let present_started_at = Instant::now();
                    hand_over_preview_frame(
                        generation,
                        &frame,
                        &device,
                        &texture_pool,
                        &mut media_runtime,
                    );
                    read_back_preview_frame(generation, &frame, &device, &mut media_runtime);
                    // Generation 0 is a frame composed for the hand-over
                    // or the read-back alone (no presenter configured).
                    if frame.preview_generation != 0 {
                        let presented = present_preview_frame(
                            generation,
                            frame,
                            &device,
                            &texture_pool,
                            &mut media_runtime,
                        );
                        if let Err(error) = presented {
                            // Any failure before or during Present invalidates the
                            // last canonical-ready status. Keeping the presenter
                            // here would make PreviewStatus return stale success
                            // and prevent the monitor from recreating resources.
                            media_runtime.presenter = None;
                            media_runtime.presenter_last_error = Some(error);
                        } else {
                            media_runtime.presenter_last_error = None;
                        }
                    }
                    breakdown.preview_present_micros = micros_since(present_started_at);
                    media_runtime
                        .stage_timers
                        .observe_preview_present(breakdown.preview_present_micros);
                    media_count += 1;
                }
            }
            // The Preview's ring closed: its staging textures go now, not
            // with a next Preview frame, which a session with no presenter
            // or hand-over stops composing once nothing wants the read-back.
            if media_runtime.cpu_readback.is_some()
                && preview_read_back_target(
                    media_runtime.private_preview_read_back.enabled(),
                    crate::preview_cpu_readback::readback().wanted(),
                ) == PreviewReadBackTarget::Nobody
            {
                media_runtime.cpu_readback = None;
            }
            breakdown.total_micros = micros_since(iteration_started_at);
            // An idle wake-up (no command, no present, a capture poll that
            // found nothing) is not a busy-loop sample.
            if media_count > 0 || breakdown.capture_poll_micros >= 100 {
                media_runtime.stage_timers.observe_loop(breakdown);
            }
            metrics.max_media_batch = metrics
                .max_media_batch
                .max(u32::try_from(media_count).unwrap_or(u32::MAX));
            if media_count == MEDIA_BATCH_LIMIT {
                // SAFETY: re-signal the owned event so a bounded batch cannot
                // strand remaining work behind a reset auto-reset event.
                let _ = unsafe { SetEvent(event.0) };
            }
        }
        // Clients still holding this generation now see its encoders as
        // gone; dropping the handles then stops and joins every worker, so
        // each transform and its tickets are gone before the pool and device.
        media_runtime
            .encoder_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        if let Some(handover) = media_runtime.preview_handover.as_mut() {
            handover.retire_on_drop(HandoverRetireReason::MediaEnded);
        }
        media_runtime
            .preview_handover_active
            .store(false, AtomicOrdering::Release);
        // This generation's last read-back frame is not the program any more:
        // the CPU preview ring goes back to the compositor's frames. A
        // generation that never published there leaves it alone (#3117).
        if media_runtime.preview_ring_use.clears_at_retirement() {
            crate::preview_cpu_readback::readback().clear();
        }
        drop(media_runtime);
        drop(texture_pool);
        drop(device);
        drop(event);
        mem::drop(_apartment);
    }

    fn validate_preview_frame(
        generation: u64,
        frame: &WindowsD3d11QueuedPreviewFrame,
        device: &WindowsD3d11Device,
    ) -> Result<(), WindowsD3d11Error> {
        let metadata = frame.ticket.metadata();
        if metadata.generation != generation
            || metadata.synchronization.generation != generation
            || metadata.adapter_luid != device.adapter_luid()
            || metadata.role != WindowsD3d11MediaRole::Preview
            || metadata.format != WindowsD3d11TextureFormat::Bgra8Unorm
        {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "latest-wins preview slot contained a stale or non-BGRA role ticket",
            ));
        }
        Ok(())
    }

    /// Plan 260 S0.2b: publishes the frame to the process holding the
    /// hand-over, if any. A failure retires the hand-over alone (its header
    /// says so); the presenter and the session carry on.
    fn hand_over_preview_frame(
        generation: u64,
        frame: &WindowsD3d11QueuedPreviewFrame,
        device: &WindowsD3d11Device,
        texture_pool: &WindowsD3d11TexturePoolOwner,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) {
        let Some(handover) = media_runtime.preview_handover.as_mut() else {
            return;
        };
        let metadata = frame.ticket.metadata();
        let published = validate_preview_frame(generation, frame, device)
            .and_then(|()| texture_pool.texture_for_ticket(&frame.ticket))
            .and_then(|texture| {
                handover.publish(
                    device.raw_device(),
                    device.immediate_context(),
                    texture,
                    metadata.sequence,
                    frame.scene_revision,
                    metadata.width,
                    metadata.height,
                )
            });
        if let Err(error) = published {
            tracing::warn!("preview hand-over retired after a failed publish: {error}");
            handover.retire_on_drop(HandoverRetireReason::Failed);
            media_runtime.preview_handover = None;
            media_runtime
                .preview_handover_active
                .store(false, AtomicOrdering::Release);
        }
    }

    /// Plan 260 D17/R2: copies a composed Preview frame for the CPU preview
    /// ring while one wants it (`preview_cpu_readback.rs`). Runs within the
    /// frame's compose, ahead of its fence signal: the hand-over to the GPU
    /// the compose makes anyway carries the copy, which has no flush of its
    /// own (#3113: on a GPU with a full queue that flush held the media
    /// thread, and with it the frames being recorded, 50 to 60 ms at p95).
    /// `read_back_preview_frame` maps the copy once the frame is offered. A
    /// failure drops the staging textures (logged once per generation) and
    /// the next frame tries again; the compose and the session carry on.
    fn copy_preview_frame_for_read_back(
        lease: WindowsD3d11TextureLeaseId,
        program: (u32, u32),
        producer: WindowsD3d11ProducerTextureLease,
        device: &WindowsD3d11Device,
        texture_pool: &WindowsD3d11TexturePoolOwner,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) {
        use crate::windows_d3d11_cpu_readback::{WindowsD3d11CpuReadback, bgra_size};
        let target = super::preview_read_back_target(
            media_runtime.private_preview_read_back.enabled(),
            crate::preview_cpu_readback::readback().wanted(),
        );
        if target == super::PreviewReadBackTarget::Nobody {
            media_runtime.cpu_readback = None;
            return;
        }
        let failed = |operation: &str, error: windows::core::Error| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::CompositorUnavailable,
                format!("CPU preview read-back: {operation} failed: {error}"),
            )
        };
        let copied = texture_pool
            .texture_for_producer(producer)
            .and_then(|texture| {
                let (width, height) = bgra_size(texture).ok_or_else(|| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::InvalidLease,
                        "CPU preview read-back: the Preview texture is not single-sample BGRA",
                    )
                })?;
                if !media_runtime
                    .cpu_readback
                    .as_ref()
                    .is_some_and(|staging| staging.fits(width, height, program.0, program.1))
                {
                    media_runtime.cpu_readback = Some(
                        WindowsD3d11CpuReadback::create(
                            device.raw_device(),
                            texture,
                            program.0,
                            program.1,
                        )
                        .map_err(|error| failed("staging CreateTexture2D", error))?,
                    );
                }
                let staging = media_runtime
                    .cpu_readback
                    .as_mut()
                    .expect("the staging textures exist");
                let copied = staging
                    .copy(
                        device.immediate_context(),
                        texture,
                        lease.as_u64(),
                        program,
                        Instant::now(),
                    )
                    .map_err(|error| failed("copy", error));
                media_runtime
                    .stage_timers
                    .observe_preview_readback_copy(staging.last_copy_step());
                copied
            });
        if let Err(error) = copied {
            if !media_runtime.cpu_readback_failed {
                media_runtime.cpu_readback_failed = true;
                tracing::warn!("{error}");
            }
            media_runtime.cpu_readback = None;
        }
    }

    /// Plan 260 D17/R2: as a Preview frame is offered, reads back the newest
    /// earlier copy the GPU has finished for the CPU preview ring
    /// (`copy_preview_frame_for_read_back` made the copies); never waits on
    /// the GPU. A failure drops the staging textures (logged once per
    /// generation) and the next compose makes them again; the presenter and
    /// the session carry on.
    fn read_back_preview_frame(
        generation: u64,
        frame: &WindowsD3d11QueuedPreviewFrame,
        device: &WindowsD3d11Device,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) {
        use crate::windows_d3d11_cpu_readback::FrameMetadata;
        let readback = crate::preview_cpu_readback::readback();
        // #3117: the check's rung reads back into its own staging and only
        // counts the frames; nothing reaches the CPU preview ring.
        let target = super::preview_read_back_target(
            media_runtime.private_preview_read_back.enabled(),
            readback.wanted(),
        );
        if target == super::PreviewReadBackTarget::Nobody {
            media_runtime.cpu_readback = None;
            return;
        }
        // No copy has been made yet: the next compose makes the first.
        let Some(staging) = media_runtime.cpu_readback.as_mut() else {
            return;
        };
        let started_at = Instant::now();
        let metadata = frame.ticket.metadata();
        let stepped = validate_preview_frame(generation, frame, device).and_then(|()| {
            staging
                .step(
                    device.immediate_context(),
                    FrameMetadata {
                        lease: metadata.lease_id.as_u64(),
                        sequence: metadata.sequence,
                        scene_revision: frame.scene_revision,
                        source_live: frame.source_live,
                        captured_at: frame.offered_at,
                    },
                )
                .map_err(|error| {
                    WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::CompositorUnavailable,
                        format!("CPU preview read-back: Map failed: {error}"),
                    )
                })
        });
        // #3113: the read-back's share of `preview_present`, and its maps.
        if stepped.is_ok() {
            let step = staging.last_step();
            media_runtime
                .stage_timers
                .observe_preview_readback(micros_since(started_at), step);
        }
        match stepped {
            Ok(Some(_)) if target == super::PreviewReadBackTarget::Private => {
                media_runtime
                    .private_preview_read_back
                    .frames
                    .fetch_add(1, AtomicOrdering::AcqRel);
            }
            Ok(Some(read_back)) => {
                media_runtime.preview_ring_use.note_published();
                readback.publish(read_back);
            }
            Ok(None) => {}
            Err(error) => {
                if !media_runtime.cpu_readback_failed {
                    media_runtime.cpu_readback_failed = true;
                    tracing::warn!("{error}");
                }
                media_runtime.cpu_readback = None;
            }
        }
    }

    fn present_preview_frame(
        generation: u64,
        frame: WindowsD3d11QueuedPreviewFrame,
        device: &WindowsD3d11Device,
        texture_pool: &WindowsD3d11TexturePoolOwner,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) -> Result<WindowsD3d11PresenterStatus, WindowsD3d11Error> {
        validate_preview_frame(generation, &frame, device)?;
        let metadata = frame.ticket.metadata();
        let texture = texture_pool.texture_for_ticket(&frame.ticket)?;
        let presenter = media_runtime.presenter.as_mut().ok_or_else(|| {
            WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::CompositorUnavailable,
                "backend D3D11 presenter is not configured",
            )
        })?;
        presenter.present(
            device,
            texture,
            WindowsD3d11PreviewFrameMetadata {
                media_generation: generation,
                preview_generation: frame.preview_generation,
                adapter_luid: metadata.adapter_luid,
                sequence: metadata.sequence,
                source_live: frame.source_live,
                scene_revision: frame.scene_revision,
            },
            frame.offered_at,
            metadata.width,
            metadata.height,
        )
    }

    fn drain_window_messages(
        shutdown: &mut bool,
        lag_samples: &mut WindowsD3d11LatencySamples,
    ) -> usize {
        let mut count = 0;
        while count < MESSAGE_BATCH_LIMIT {
            let mut message = MSG::default();
            // SAFETY: message points to initialized storage and no HWND filter
            // is used, so presenter/input/thread messages all remain serviced.
            if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                break;
            }
            // MSG.time and GetTickCount64 share the system-uptime millisecond
            // clock. Truncating the current tick to u32 and wrapping the
            // subtraction preserves the documented 49-day wrap behavior.
            let now_ms = unsafe { GetTickCount64() } as u32;
            let queued_ms = if message.time == 0 {
                0
            } else {
                now_ms.wrapping_sub(message.time)
            };
            lag_samples.observe(u64::from(queued_ms).saturating_mul(1_000));
            if message.message == WM_QUIT {
                *shutdown = true;
            } else {
                // SAFETY: message was returned by PeekMessageW on this thread.
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            count += 1;
        }
        count
    }

    fn media_runtime_counters(
        texture_pool: &WindowsD3d11TexturePoolOwner,
        media_runtime: &WindowsD3d11MediaRuntimeState,
        pump: WindowsD3d11MediaPumpMetrics,
    ) -> WindowsD3d11MediaRuntimeCounters {
        let mut counters = media_runtime.retired_encoder_counters;
        counters.capture = media_runtime
            .capture
            .as_ref()
            .map(|capture| capture.diagnostics);
        counters.compositor = media_runtime
            .compositor
            .as_ref()
            .ok()
            .map(WindowsD3d11Compositor::diagnostics);
        counters.stale_generation_callbacks = counters
            .stale_generation_callbacks
            .saturating_add(pump.stale_release_callbacks);
        counters.texture_pool_capacity = texture_pool.state.capacity() as u64;
        counters.texture_pool_in_use = texture_pool.state.in_use() as u64;
        counters.texture_pool_pressure_events = texture_pool.state.pressure_events();
        counters.texture_pool = texture_pool.state.diagnostics();
        let mut stage_timings = media_runtime.stage_timers.summary(
            media_runtime
                .compositor
                .as_ref()
                .ok()
                .and_then(WindowsD3d11Compositor::gpu_timings),
        );
        stage_timings.include_retired_encoders(&counters.retired_encoder_stages);
        for worker in media_runtime.encoders.values() {
            let state = worker.shared.lock_state();
            let diagnostics = state.diagnostics;
            let ownership = diagnostics.ownership;
            stage_timings.include_encoder(state.timers.summary());
            // The worker's own refusals plus the media thread's, which
            // count inputs queued for the worker against the same cap.
            stage_timings.include_encoder_refusals(
                ownership.credit_refusals,
                ownership
                    .capacity_refusals
                    .saturating_add(state.capacity_refusals),
                ownership.max_in_flight,
            );
            drop(state);
            counters.include_encoder_totals(
                diagnostics.ownership.gpu_nv12_samples_submitted,
                diagnostics.ownership.system_memory_i420_samples_submitted,
                diagnostics.ownership.backpressure_events,
                diagnostics.ownership.drain_timeouts,
                diagnostics.ownership.flush_timeouts,
                diagnostics.ownership.stale_release_callbacks,
            );
        }
        counters.stage_timings = Some(stage_timings);
        counters
    }

    fn handle_command(
        command: WindowsD3d11MediaCommand,
        selection: WindowsDxgiOutputSelection,
        generation: u64,
        device: &mut WindowsD3d11Device,
        texture_pool: &mut WindowsD3d11TexturePoolOwner,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
        metrics: WindowsD3d11MediaPumpMetrics,
    ) -> bool {
        match command {
            WindowsD3d11MediaCommand::Status { reply } => {
                let response =
                    texture_pool
                        .refresh_completed(device)
                        .map(|()| WindowsD3d11DeviceStatus {
                            adapter_luid: device.adapter_luid(),
                            output_index: selection.output_index,
                            generation,
                            feature_level: device.feature_level(),
                            multithread_protected: device.multithread_protected(),
                            last_signaled_fence: texture_pool.state.last_signaled_fence(),
                            completed_fence: texture_pool.state.completed_fence(),
                            device_loss_code: device.device_loss_code,
                            capture_authority: media_runtime.contract.capture,
                            compositor_ready: media_runtime.compositor.is_ok(),
                            pump: metrics,
                            runtime: media_runtime_counters(texture_pool, media_runtime, metrics),
                        });
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::RenderTestPattern {
                sequence,
                consumers,
                reply,
            } => {
                let response =
                    render_test_pattern_submission(sequence, consumers, device, texture_pool);
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::StartCapture { plan, reply } => {
                if let Err(error) =
                    start_capture_runtime(plan, reply.clone(), device, media_runtime)
                {
                    let _ = reply.try_send(Err(error));
                }
                false
            }
            WindowsD3d11MediaCommand::AcquireCapture {
                timeout_ms,
                consumers,
                reply,
            } => {
                if let Err(error) = begin_capture_submission(
                    generation,
                    timeout_ms,
                    consumers,
                    reply.clone(),
                    device,
                    texture_pool,
                    media_runtime,
                ) {
                    let _ = reply.try_send(Err(error));
                }
                false
            }
            WindowsD3d11MediaCommand::StopCapture { reply } => {
                match media_runtime.contract.stop_capture(generation) {
                    Ok(_) => {
                        if let Some(mut capture) = media_runtime.capture.take() {
                            capture.owner.stop();
                            capture.stopped = Some(reply);
                            media_runtime.retiring_captures.push(capture);
                        } else {
                            let _ = reply.try_send(Ok(false));
                        }
                    }
                    Err(error) => {
                        let _ = reply.try_send(Err(error));
                    }
                }
                false
            }
            WindowsD3d11MediaCommand::ComposeScene {
                plan,
                sources,
                consumers,
                reply,
            } => {
                let response = compose_scene_submission(
                    generation,
                    &plan,
                    &sources,
                    &consumers,
                    device,
                    texture_pool,
                    media_runtime,
                );
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::CreateEncoder {
                role,
                config,
                in_flight_capacity,
                reply,
            } => {
                let response = create_encoder_runtime(
                    generation,
                    role,
                    config,
                    in_flight_capacity,
                    device,
                    texture_pool,
                    media_runtime,
                );
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::SubmitEncoderTexture {
                ticket,
                input_pts_100ns,
                duration_100ns,
                submitted_at_micros,
                reply,
            } => {
                let response = submit_encoder_texture_runtime(
                    generation,
                    ticket,
                    input_pts_100ns,
                    duration_100ns,
                    submitted_at_micros,
                    texture_pool,
                    media_runtime,
                );
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::ShutdownEncoder {
                role,
                timeout_ms,
                reply,
            } => {
                let response = shutdown_encoder_runtime(role, timeout_ms, media_runtime);
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::ConfigurePreview { placement, reply } => {
                let response =
                    configure_preview_runtime(generation, placement, device, media_runtime);
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::PreviewStatus { reply } => {
                // A configure/pre-Present failure is authoritative until the
                // failed presenter has been retired. Never prefer an older
                // canonical-ready presenter over its later error.
                let response = match windows_d3d11_preview_status_authority(
                    media_runtime.presenter_last_error.is_some(),
                    media_runtime.presenter.is_some(),
                ) {
                    WindowsD3d11PreviewStatusAuthority::Error => Err(media_runtime
                        .presenter_last_error
                        .clone()
                        .expect("error authority requires a presenter error")),
                    WindowsD3d11PreviewStatusAuthority::Presenter => Ok(media_runtime
                        .presenter
                        .as_ref()
                        .expect("presenter authority requires a presenter")
                        .status()),
                    WindowsD3d11PreviewStatusAuthority::Missing => Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::CompositorUnavailable,
                        "backend D3D11 presenter is not configured",
                    )),
                };
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::OpenPreviewHandover {
                route,
                consumer_pid,
                reply,
            } => {
                let response = if media_runtime.preview_handover.is_some() {
                    Err(WindowsD3d11Error::new(
                        WindowsD3d11ErrorCode::CompositorUnavailable,
                        "windows-d3d11-preview-handover-busy: another lease holds the preview hand-over",
                    ))
                } else {
                    media_runtime.preview_handover_tokens += 1;
                    WindowsD3d11PreviewHandover::open(
                        media_runtime.preview_handover_tokens,
                        route,
                        consumer_pid,
                        generation,
                        device.adapter_luid(),
                    )
                    .map(|(handover, grant)| {
                        media_runtime.preview_handover = Some(handover);
                        media_runtime
                            .preview_handover_active
                            .store(true, AtomicOrdering::Release);
                        grant
                    })
                };
                let _ = reply.try_send(response);
                false
            }
            WindowsD3d11MediaCommand::ClosePreviewHandover { token } => {
                if media_runtime
                    .preview_handover
                    .as_ref()
                    .is_some_and(|handover| handover.token() == token)
                {
                    media_runtime.preview_handover = None;
                    media_runtime
                        .preview_handover_active
                        .store(false, AtomicOrdering::Release);
                }
                false
            }
            WindowsD3d11MediaCommand::DestroyPreview { reply } => {
                let destroyed = media_runtime.presenter.take().is_some();
                media_runtime.presenter_last_error = Some(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::CompositorUnavailable,
                    "windows-d3d11-preview-destroyed",
                ));
                let _ = reply.try_send(Ok(destroyed));
                false
            }
        }
    }

    fn configure_preview_runtime(
        generation: u64,
        placement: WindowsD3d11PreviewPlacement,
        device: &WindowsD3d11Device,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) -> Result<WindowsD3d11PresenterStatus, WindowsD3d11Error> {
        let response = (|| {
            if placement.media_generation != generation
                || placement.adapter_luid != device.adapter_luid()
            {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::StaleGeneration,
                    "preview placement does not match the active media authority",
                ));
            }
            let recreate = media_runtime.presenter.as_ref().is_some_and(|presenter| {
                presenter.target_window_handle() != placement.target_window_handle
            });
            if recreate {
                media_runtime.presenter = None;
            }
            if let Some(presenter) = media_runtime.presenter.as_mut() {
                presenter.configure(device, placement)
            } else {
                WindowsD3d11Presenter::create(device, generation, placement).map(|presenter| {
                    let status = presenter.status();
                    media_runtime.presenter = Some(presenter);
                    status
                })
            }
        })();
        match response {
            Ok(status) => {
                media_runtime.presenter_last_error = None;
                Ok(status)
            }
            Err(error) => {
                // configure() can fail after mutating Win32/DirectComposition
                // resources. Retire the whole presenter so PreviewStatus
                // cannot expose its previous canonical-ready snapshot.
                media_runtime.presenter = None;
                media_runtime.presenter_last_error = Some(error.clone());
                Err(error)
            }
        }
    }

    fn create_encoder_runtime(
        generation: u64,
        role: WindowsD3d11MediaRole,
        config: MediaFoundationEncoderConfig,
        in_flight_capacity: usize,
        device: &WindowsD3d11Device,
        texture_pool: &WindowsD3d11TexturePoolOwner,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) -> Result<WindowsD3d11EncoderStatus, WindowsD3d11Error> {
        encoder_role(role)?;
        if media_runtime.encoders.contains_key(&role) {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::EncoderUnavailable,
                format!("the media thread already owns a {role:?} encoder"),
            ));
        }
        let dimensions = WindowsD3d11Nv12TextureDescriptor::new(config.width, config.height)
            .map_err(|error| {
                WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                    format!("{role:?} encoder profile is invalid: {error}"),
                )
            })?
            .dimensions();
        let pool_capacity = texture_pool
            .config
            .slot_capacity(WindowsD3d11TextureFormat::Nv12, dimensions);
        if pool_capacity == 0 {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                format!(
                    "{role:?} encoder {}x{} has no dimension-keyed NV12 texture bucket",
                    config.width, config.height
                ),
            ));
        }
        if in_flight_capacity == 0 || in_flight_capacity > pool_capacity {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::UnsupportedCapability,
                format!(
                    "{role:?} encoder in-flight capacity must be between 1 and its {}x{} NV12 bucket size {pool_capacity}, got {in_flight_capacity}",
                    dimensions.width, dimensions.height
                ),
            ));
        }
        // The transform is created on, used on and dropped on its worker.
        let worker = WindowsD3d11EncoderWorker::spawn(
            generation,
            role,
            config,
            in_flight_capacity,
            device.raw_device().clone(),
            device.adapter_luid(),
        )?;
        let status = worker.shared.status();
        media_runtime
            .encoder_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(role, Arc::clone(&worker.shared));
        media_runtime.encoders.insert(role, worker);
        Ok(status)
    }

    /// Checks one encoder input against the pool and hands it to the role's
    /// worker without waiting for the transform (#1042). Inputs queued for
    /// the worker count against the encoder's in-flight cap together with
    /// the inputs the transform holds, so the NV12 bucket math is unchanged.
    #[allow(clippy::too_many_arguments)]
    fn submit_encoder_texture_runtime(
        generation: u64,
        ticket: WindowsD3d11TextureLeaseTicket,
        input_pts_100ns: i64,
        duration_100ns: i64,
        submitted_at_micros: u64,
        texture_pool: &WindowsD3d11TexturePoolOwner,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11EncoderSubmissionFailure> {
        let accepted_at = Instant::now();
        let ticket_metadata = ticket.metadata();
        let role = ticket_metadata.role;
        let encoder_role = encoder_role(role).map_err(encoder_submission_error)?;
        if ticket_metadata.generation != generation
            || ticket_metadata.synchronization.generation != generation
            || ticket_metadata.format != WindowsD3d11TextureFormat::Nv12
        {
            return Err(encoder_submission_error(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::InvalidLease,
                "encoder command received a stale or non-NV12 texture ticket",
            )));
        }
        let texture = texture_pool
            .texture_for_ticket(&ticket)
            .map_err(encoder_submission_error)?
            .clone();
        let worker = media_runtime
            .encoders
            .get(&role)
            .ok_or_else(|| encoder_submission_error(encoder_missing(role)))?;
        let shared = &worker.shared;
        let lease_id = ticket_metadata.lease_id.as_u64();
        let metadata = WindowsD3d11EncoderSubmissionMetadata {
            generation,
            role: encoder_role,
            lease_id,
            input_pts_100ns,
            duration_100ns,
            submitted_at_micros,
        };
        let mut state = shared.lock_state();
        if let Some(error) = state.error.clone() {
            let progress = shared.take_progress_locked(&mut state);
            return Err(WindowsD3d11EncoderSubmissionFailure {
                error,
                progress: Some(Box::new(progress)),
            });
        }
        let outstanding = state.queued.saturating_add(state.retained);
        if !encoder_worker_accepts(outstanding, shared.in_flight_capacity) {
            state.capacity_refusals = state.capacity_refusals.saturating_add(1);
            let progress = shared.take_progress_locked(&mut state);
            // `ticket` drops here unsubmitted and returns its role lease.
            return Err(WindowsD3d11EncoderSubmissionFailure {
                error: WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::EncoderBackpressure,
                    format!(
                        "{role:?} encoder has {outstanding} of its {} inputs queued or in flight",
                        shared.in_flight_capacity
                    ),
                ),
                progress: Some(Box::new(progress)),
            });
        }
        state.queued = state.queued.saturating_add(1);
        drop(state);
        let sent = shared.send(WindowsD3d11EncoderWorkerCommand::Submit(
            WindowsD3d11EncoderWorkerSubmission {
                ticket,
                texture,
                metadata,
                accepted_at,
            },
        ));
        let mut state = shared.lock_state();
        if let Err(error) = sent {
            state.queued = state.queued.saturating_sub(1);
            let progress = shared.take_progress_locked(&mut state);
            drop(state);
            // The unsent command, and its ticket, drop with `error`.
            return Err(WindowsD3d11EncoderSubmissionFailure {
                error: encoder_worker_send_error(role, &error),
                progress: Some(Box::new(progress)),
            });
        }
        Ok(shared.take_progress_locked(&mut state))
    }

    /// Whether one more input fits the encoder's in-flight cap, counting the
    /// inputs queued for its worker and those the transform holds.
    const fn encoder_worker_accepts(outstanding: usize, capacity: usize) -> bool {
        outstanding < capacity
    }

    fn encoder_worker_send_error<T>(
        role: WindowsD3d11MediaRole,
        error: &TrySendError<T>,
    ) -> WindowsD3d11Error {
        match error {
            TrySendError::Full(_) => WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::EncoderBackpressure,
                format!("the {role:?} encoder worker's queue is full"),
            ),
            TrySendError::Disconnected(_) => WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::EncoderUnavailable,
                format!("the {role:?} encoder worker has stopped"),
            ),
        }
    }

    /// Flushes, waits for tracked releases, and removes one encoder role.
    /// A failure or timeout leaves the worker, its encoder and all retained
    /// tickets in place.
    fn shutdown_encoder_runtime(
        role: WindowsD3d11MediaRole,
        timeout_ms: u32,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) -> Result<WindowsD3d11EncoderProgress, WindowsD3d11Error> {
        validate_encoder_wait(role, timeout_ms)?;
        let worker = media_runtime
            .encoders
            .get(&role)
            .ok_or_else(|| encoder_missing(role))?;
        let (reply, response) = mpsc::sync_channel(1);
        worker
            .shared
            .send(WindowsD3d11EncoderWorkerCommand::Shutdown { timeout_ms, reply })
            .map_err(|error| encoder_worker_send_error(role, &error))?;
        let shutdown =
            receive_response_with_timeout(response, encoder_response_timeout(timeout_ms))?;
        let diagnostics = shutdown.diagnostics;
        // #3113: keep this encoder's stages and refusals for the snapshot
        // taken after Stop; the worker's own state goes with its handle.
        let (worker_timings, media_thread_capacity_refusals) = {
            let state = worker.shared.lock_state();
            (state.timers.summary(), state.capacity_refusals)
        };
        let retired_stages = &mut media_runtime
            .retired_encoder_counters
            .retired_encoder_stages;
        retired_stages.include_encoder(worker_timings);
        retired_stages.include_encoder_refusals(
            diagnostics.ownership.credit_refusals,
            diagnostics
                .ownership
                .capacity_refusals
                .saturating_add(media_thread_capacity_refusals),
            diagnostics.ownership.max_in_flight,
        );
        media_runtime
            .encoder_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&role);
        // The worker has left its loop; dropping the handle joins it once
        // the transform, then its tickets, have dropped on that thread.
        drop(media_runtime.encoders.remove(&role));
        media_runtime
            .retired_encoder_counters
            .include_encoder_totals(
                diagnostics.ownership.gpu_nv12_samples_submitted,
                diagnostics.ownership.system_memory_i420_samples_submitted,
                diagnostics.ownership.backpressure_events,
                diagnostics.ownership.drain_timeouts,
                diagnostics.ownership.flush_timeouts,
                diagnostics.ownership.stale_release_callbacks,
            );
        Ok(shutdown.progress)
    }

    fn encoder_missing(role: WindowsD3d11MediaRole) -> WindowsD3d11Error {
        WindowsD3d11Error::new(
            WindowsD3d11ErrorCode::EncoderUnavailable,
            format!("the media thread does not own a {role:?} encoder"),
        )
    }

    fn encoder_submission_error(error: WindowsD3d11Error) -> WindowsD3d11EncoderSubmissionFailure {
        WindowsD3d11EncoderSubmissionFailure {
            error,
            progress: None,
        }
    }

    fn start_capture_runtime(
        plan: WindowsD3d11CapturePlan,
        reply: SyncSender<Result<WindowsD3d11CaptureSession, WindowsD3d11Error>>,
        device: &WindowsD3d11Device,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) -> Result<(), WindowsD3d11Error> {
        if media_runtime.capture.is_some() {
            return Err(capture_unavailable(
                "A capture owner is already opening or active",
            ));
        }
        static NEXT_CAPTURE_OWNER: AtomicU64 = AtomicU64::new(1);
        let owner_generation = NEXT_CAPTURE_OWNER.fetch_add(1, AtomicOrdering::AcqRel);
        let factory = device.capture_owner_factory();
        let wake = media_runtime
            .wake_event
            .clone()
            .ok_or_else(|| capture_unavailable("Media wake event is unavailable"))?;
        let opened_diagnostics = Arc::new(Mutex::new(None));
        let worker_diagnostics = opened_diagnostics.clone();
        let owner = CaptureOwner::start_with_wake(
            owner_generation,
            crate::windows_capture_owner::platform_pool(),
            move || {
                let apartment = ComApartment::initialize()?;
                let device = factory();
                // Issue #906: on a hybrid-graphics laptop the panel is
                // enumerated under the GPU the session runs on, most likely
                // while another GPU drives it, and DuplicateOutput refuses.
                // The opener then reads the same monitor through Windows
                // Graphics Capture on the same device, so the compositor and
                // encoder keep their adapter.
                let (opened_plan, opened) = open_capture_for_plan(
                    plan,
                    |plan| WindowsD3d11DesktopDuplicationCapture::create(&device, plan),
                    |plan| WindowsD3d11WgcMonitorCapture::create(&device, plan),
                )
                .map_err(map_capture_error)?;
                let capture = match opened {
                    WindowsD3d11OpenedCapture::DesktopDuplication(capture) => {
                        WindowsD3d11CaptureRuntime::DesktopDuplication {
                            plan: opened_plan,
                            capture,
                            state: WindowsD3d11DesktopDuplicationState::new(
                                opened_plan.generation,
                                opened_plan.cursor_requested,
                            )
                            .map_err(map_capture_error)?,
                        }
                    }
                    WindowsD3d11OpenedCapture::WindowsGraphicsCapture(capture) => {
                        WindowsD3d11CaptureRuntime::WindowsGraphicsCapture {
                            plan: opened_plan,
                            capture,
                            next_sequence: 1,
                        }
                    }
                };

                // The plan that actually opened, so the owner reports the
                // backend that runs rather than the one it asked for.
                *worker_diagnostics.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some((capture.plan(), capture.diagnostics()));
                Ok(CaptureWorker {
                    capture,
                    device,
                    _apartment: apartment,
                })
            },
            acquire_owned_capture,
            move || {
                let _ = wake.signal();
            },
        )
        .map_err(|reason| capture_unavailable(&reason))?;
        media_runtime.capture = Some(ManagedCapture {
            plan,
            owner,
            diagnostics: WindowsD3d11CaptureDiagnostics::default(),
            opened_diagnostics,
            panic_notified: false,
            starting: Some(reply),
            started_at: Instant::now(),
            pending: None,
            stopped: None,
        });
        Ok(())
    }

    fn capture_unavailable(reason: &str) -> WindowsD3d11Error {
        WindowsD3d11Error::new(WindowsD3d11ErrorCode::CaptureUnavailable, reason)
    }

    fn begin_capture_submission(
        generation: u64,
        timeout_ms: u32,
        consumers: Vec<WindowsD3d11MediaRole>,
        reply: CaptureReply,
        device: &mut WindowsD3d11Device,
        texture_pool: &mut WindowsD3d11TexturePoolOwner,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) -> Result<(), WindowsD3d11Error> {
        media_runtime.contract.require_capture(generation)?;
        if timeout_ms > MAX_CAPTURE_WAIT_MS {
            return Err(capture_unavailable(
                "Capture command exceeded its bounded wait contract",
            ));
        }
        validate_consumer_roles("captured BGRA", &consumers, false)?;
        let capture = media_runtime
            .capture
            .as_mut()
            .ok_or_else(|| capture_unavailable("No capture owner"))?;
        if capture.pending.is_some() {
            return Err(capture_unavailable(
                "A capture acquisition is already in flight",
            ));
        }
        texture_pool.refresh_completed(device)?;
        let producer = texture_pool.state.acquire_for_write_dimensions(
            WindowsD3d11TextureFormat::Bgra8Unorm,
            texture_pool.config.capture_bgra_dimensions(),
        )?;
        let destination = match texture_pool.texture_for_producer(producer) {
            Ok(texture) => texture.clone(),
            Err(error) => {
                let _ = texture_pool.state.cancel_write(producer);
                return Err(error);
            }
        };
        if capture
            .owner
            .begin_acquire(CaptureInput {
                destination,
                timeout_ms,
            })
            .is_err()
        {
            texture_pool.state.cancel_write(producer)?;
            return Err(capture_unavailable(
                "Capture owner did not admit acquisition",
            ));
        }
        capture.pending = Some(PendingCapture {
            producer,
            consumers,
            reply,
        });
        Ok(())
    }

    /// An acquired destination may already contain queued GPU writes even when
    /// no frame was published, or cancellation won. Keep it behind a real fence;
    /// a native close receipt alone never makes this texture reusable.
    fn retire_capture_destination(
        producer: WindowsD3d11ProducerTextureLease,
        device: &mut WindowsD3d11Device,
        pool: &mut WindowsD3d11TexturePoolOwner,
    ) -> Result<(), WindowsD3d11Error> {
        pool.state
            .retire_written_destination(producer, |fence| device.signal(fence))
    }

    fn complete_capture_submission(
        capture: &mut ManagedCapture,
        result: Result<CaptureOutput, WindowsD3d11Error>,
        retired: bool,
        compositor: &mut Result<WindowsD3d11Compositor, WindowsD3d11CompositorError>,
        device: &mut WindowsD3d11Device,
        pool: &mut WindowsD3d11TexturePoolOwner,
    ) {
        let Some(pending) = capture.pending.take() else {
            return;
        };
        let response = (|| {
            let output = match result {
                Ok(output) => output,
                Err(error) => {
                    retire_capture_destination(pending.producer, device, pool)?;
                    return Err(error);
                }
            };
            capture.diagnostics = output.diagnostics;
            let Some(metadata) = output.metadata.filter(|_| !retired) else {
                retire_capture_destination(pending.producer, device, pool)?;
                return if retired {
                    Err(capture_unavailable("Capture generation retired"))
                } else {
                    Ok(None)
                };
            };
            if let Some((decision, acquisition)) = output.pointer {
                let destination = pool.texture_for_producer(pending.producer)?;
                if decision.passes_the_pointer_compositor() {
                    let compositor = compositor
                        .as_mut()
                        .map_err(|error| map_compositor_error(error.clone()))?;
                    compositor
                        .composite_duplication_pointer(
                            device,
                            destination,
                            acquisition.copied_before_release,
                            decision.use_cached_uncomposited_desktop,
                            acquisition.observation.pointer.visible,
                            WindowsD3d11Point {
                                x: acquisition.observation.pointer.x,
                                y: acquisition.observation.pointer.y,
                            },
                            acquisition.rotation,
                            acquisition.observation.pointer.shape_revision,
                            acquisition.pointer_shape.as_deref(),
                        )
                        .map_err(map_compositor_error)?;
                }
            }
            let lease = pool.state.publish(pending.producer, pending.consumers)?;
            device.signal(lease.synchronization.fence_value)?;
            Ok(Some(WindowsD3d11RawCaptureSubmission {
                metadata,
                lease,
                dimensions: pending.producer.dimensions,
            }))
        })();
        let response = response.map_err(|error| {
            // Includes missing destination, compositor and pointer shader errors.
            // A published-but-unsignaled lease remains quarantined; Signal
            // recorded the actual device-loss HRESULT and held consumer roles.
            pool.state
                .retire_failed_capture_write(pending.producer, error, |fence| device.signal(fence))
        });
        // A timed-out caller cannot leak roles for a late acquired texture.
        if let Err(
            TrySendError::Disconnected(Ok(Some(frame))) | TrySendError::Full(Ok(Some(frame))),
        ) = pending.reply.try_send(response)
        {
            for role in frame.lease.consumers {
                let _ = pool.state.release_role(WindowsD3d11LeaseRelease {
                    generation: frame.lease.generation,
                    lease_id: frame.lease.lease_id,
                    role,
                });
            }
        }
    }

    fn poll_capture_owners(
        generation: u64,
        device: &mut WindowsD3d11Device,
        pool: &mut WindowsD3d11TexturePoolOwner,
        runtime: &mut WindowsD3d11MediaRuntimeState,
    ) {
        let mut retire = false;
        if let Some(capture) = runtime.capture.as_mut() {
            if let Some(opened) = capture.owner.take_open_result() {
                if let Some((plan, diagnostics)) = capture
                    .opened_diagnostics
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .take()
                {
                    capture.plan = plan;
                    capture.diagnostics = diagnostics;
                }
                let response = opened.and_then(|()| {
                    let kind = WindowsD3d11CaptureAuthorityKind::for_backend(capture.plan.backend);
                    runtime.contract.start_capture(generation, kind)?;
                    Ok(WindowsD3d11CaptureSession {
                        plan: capture.plan,
                        diagnostics: capture.diagnostics,
                    })
                });
                retire = response.is_err();
                if let Some(reply) = capture.starting.take() {
                    retire |= reply.try_send(response).is_err();
                }
            } else if capture.starting.is_some()
                && capture.started_at.elapsed() >= Duration::from_secs(5)
            {
                if let Some(reply) = capture.starting.take() {
                    let _ = reply.try_send(Err(capture_unavailable(
                        "Capture opening timed out; owner remains quarantined until close",
                    )));
                }
                retire = true;
            }
            if let Some(result) = capture.owner.take_acquired() {
                complete_capture_submission(
                    capture,
                    result,
                    false,
                    &mut runtime.compositor,
                    device,
                    pool,
                );
            }
            retire |= capture.owner.completion() != CaptureOwnerCompletion::Running;
        }
        if retire && let Some(capture) = runtime.capture.take() {
            capture.owner.stop();
            let _ = runtime.contract.stop_capture(generation);
            runtime.retiring_captures.push(capture);
        }
        runtime.retiring_captures.retain_mut(|capture| {
            if let Some(result) = capture.owner.take_acquired() {
                complete_capture_submission(
                    capture,
                    result,
                    true,
                    &mut runtime.compositor,
                    device,
                    pool,
                );
            }
            match capture.owner.completion() {
                CaptureOwnerCompletion::Running => true,
                CaptureOwnerCompletion::Panicked => {
                    if let Some(reply) = capture.starting.take() {
                        let _ = reply.try_send(Err(capture_unavailable(
                            "Capture owner panicked while opening",
                        )));
                    }
                    if !capture.panic_notified
                        && let Some(pending) = capture.pending.as_ref()
                    {
                        let _ = pending.reply.try_send(Err(capture_unavailable(
                            "Capture owner panicked during acquisition",
                        )));
                    }
                    capture.panic_notified = true;
                    // A panic cannot prove that the destination is no longer
                    // being written. Keep its lease and platform permit charged.
                    if let Some(reply) = capture.stopped.take() {
                        let _ = reply.try_send(Err(capture_unavailable(
                            "Capture owner panicked; destination remains quarantined",
                        )));
                    }
                    true
                }
                CaptureOwnerCompletion::Closed => {
                    // Stop may win before the owner dequeues its destination.
                    // Conservatively fence it even when no result was produced.
                    if capture.pending.is_some() {
                        complete_capture_submission(
                            capture,
                            Err(capture_unavailable(
                                "Capture stopped before acquisition completed",
                            )),
                            true,
                            &mut runtime.compositor,
                            device,
                            pool,
                        );
                    }
                    if let Some(reply) = capture.starting.take() {
                        let _ = reply
                            .try_send(Err(capture_unavailable("Capture stopped while opening")));
                    }
                    if let Some(reply) = capture.stopped.take() {
                        let _ = reply.try_send(Ok(true));
                    }
                    false
                }
            }
        });
    }

    fn acquire_owned_capture(
        worker: &mut CaptureWorker,
        input: CaptureInput,
    ) -> Result<CaptureOutput, WindowsD3d11Error> {
        let device = &mut worker.device;
        let destination = &input.destination;
        let timeout_ms = input.timeout_ms;
        let mut pointer = None;
        let metadata =
            (|| -> Result<Option<WindowsD3d11CaptureSubmissionMetadata>, WindowsD3d11Error> {
                match &mut worker.capture {
                    WindowsD3d11CaptureRuntime::DesktopDuplication {
                        plan,
                        capture,
                        state,
                    } => {
                        let acquisition = capture
                            .acquire_into(device, destination, timeout_ms)
                            .map_err(map_capture_error)?;
                        let Some(acquisition) = acquisition else {
                            return Ok(None);
                        };
                        let decision = state
                            .observe(acquisition.observation)
                            .map_err(map_capture_error)?;
                        if !decision.publish {
                            capture.record_decision(decision);
                            return Ok(None);
                        }
                        capture.record_decision(decision);
                        let metadata = WindowsD3d11CaptureSubmissionMetadata::desktop_duplication(
                            *plan,
                            decision,
                            acquisition.observation,
                            acquisition.rotation,
                        );
                        pointer = Some((decision, acquisition));
                        Ok(metadata)
                    }
                    WindowsD3d11CaptureRuntime::WindowsGraphicsCapture {
                        plan,
                        capture,
                        next_sequence,
                    } => {
                        let timestamp = capture
                            .copy_latest_into(device, destination, timeout_ms)
                            .map_err(map_capture_error)?;
                        let Some(timestamp) = timestamp else {
                            return Ok(None);
                        };
                        let sequence = *next_sequence;
                        *next_sequence = next_sequence.checked_add(1).ok_or_else(|| {
                            WindowsD3d11Error::new(
                                WindowsD3d11ErrorCode::CaptureUnavailable,
                                "WGC capture sequence was exhausted",
                            )
                        })?;
                        Ok(Some(
                            WindowsD3d11CaptureSubmissionMetadata::windows_graphics_capture(
                                *plan,
                                sequence,
                                timestamp,
                                capture.rotation(),
                            )
                            .map_err(map_capture_error)?,
                        ))
                    }
                }
            })()?;
        Ok(CaptureOutput {
            pointer,
            metadata,
            diagnostics: worker.capture.diagnostics(),
        })
    }

    fn compose_scene_submission(
        generation: u64,
        plan: &WindowsD3d11ScenePlan,
        sources: &[WindowsD3d11CompositionSource],
        consumers: &WindowsD3d11CompositionConsumers,
        device: &mut WindowsD3d11Device,
        texture_pool: &mut WindowsD3d11TexturePoolOwner,
        media_runtime: &mut WindowsD3d11MediaRuntimeState,
    ) -> Result<WindowsD3d11RawCompositionSubmission, WindowsD3d11Error> {
        media_runtime.contract.require_compositor(generation)?;
        let preview_requested = !consumers.preview.is_empty();
        let preview_dimensions = texture_pool.config.preview_bgra_dimensions();
        if preview_requested
            && (plan.canvas_dimensions.width != preview_dimensions.width
                || plan.canvas_dimensions.height != preview_dimensions.height)
        {
            return Err(WindowsD3d11Error::new(
                WindowsD3d11ErrorCode::UnsupportedCapability,
                format!(
                    "scene canvas {}x{} does not match the preview BGRA bucket {}x{}",
                    plan.canvas_dimensions.width,
                    plan.canvas_dimensions.height,
                    preview_dimensions.width,
                    preview_dimensions.height
                ),
            ));
        }
        for output in &plan.encoded_outputs {
            let dimensions = WindowsD3d11TextureDimensions {
                width: output.dimensions.width,
                height: output.dimensions.height,
            };
            if texture_pool
                .config
                .slot_capacity(WindowsD3d11TextureFormat::Nv12, dimensions)
                == 0
            {
                return Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::InvalidTextureDescriptor,
                    format!(
                        "{} NV12 output {}x{} has no dimension-keyed texture bucket",
                        match output.role {
                            WindowsD3d11EncodedOutputRole::Primary => "primary",
                            WindowsD3d11EncodedOutputRole::Auxiliary => "auxiliary",
                        },
                        output.dimensions.width,
                        output.dimensions.height
                    ),
                ));
            }
        }

        let compose_started_at = Instant::now();
        let mut breakdown = WindowsD3d11ComposeBreakdown::default();
        texture_pool.refresh_completed(device)?;
        breakdown.fence_refresh_micros = micros_since(compose_started_at);
        let preview_producer = preview_requested
            .then(|| {
                texture_pool.state.acquire_for_write_dimensions(
                    WindowsD3d11TextureFormat::Bgra8Unorm,
                    preview_dimensions,
                )
            })
            .transpose()?;
        let mut encoded_producers = Vec::with_capacity(plan.encoded_outputs.len());
        for output in &plan.encoded_outputs {
            match texture_pool.state.acquire_for_write_dimensions(
                WindowsD3d11TextureFormat::Nv12,
                WindowsD3d11TextureDimensions {
                    width: output.dimensions.width,
                    height: output.dimensions.height,
                },
            ) {
                Ok(producer) => encoded_producers.push((*output, producer)),
                Err(error) => {
                    if let Some(preview_producer) = preview_producer {
                        let _ = texture_pool.state.cancel_write(preview_producer);
                    }
                    cancel_producers(texture_pool, &encoded_producers);
                    return Err(error);
                }
            }
        }

        // Plan 190 S4: the live frame renders on this context before the
        // compose samples it. A frame D3D11 refused leaves the background out
        // of this composition instead of failing it.
        let live_source = sources.iter().find_map(|source| match source {
            WindowsD3d11CompositionSource::LiveBackground {
                source_id,
                input,
                output,
                poster,
            } => Some((*source_id, input, *output, poster)),
            _ => None,
        });
        let live_frame = match live_source {
            Some((source_id, input, output, poster)) => {
                let renderer = media_runtime.live_background.get_or_insert_with(|| {
                    crate::live_background::d3d11::LiveBackgroundD3d11Renderer::new(
                        device.raw_device().clone(),
                        device.immediate_context().clone(),
                        Arc::clone(&input.board),
                    )
                });
                let poster =
                    poster
                        .as_ref()
                        .map(|poster| crate::live_background::d3d11::PosterPixels {
                            bgra: &poster.pixels,
                            width: poster.width,
                            height: poster.height,
                            revision: poster.revision,
                        });
                renderer
                    .render(
                        input,
                        output,
                        poster,
                        crate::live_background::preflight_still_reason(),
                    )
                    .map(|texture| (source_id, texture))
            }
            None => {
                if let Some(mut renderer) = media_runtime.live_background.take() {
                    renderer.release();
                }
                None
            }
        };
        let without_live;
        let plan = match live_source {
            Some((source_id, ..)) if live_frame.is_none() => {
                without_live = WindowsD3d11ScenePlan {
                    layers: plan
                        .layers
                        .iter()
                        .filter(|layer| layer.source_id != source_id)
                        .copied()
                        .collect(),
                    ..plan.clone()
                };
                &without_live
            }
            _ => plan,
        };

        breakdown.device_lock_wait_micros = device.device_lock_wait_micros();
        let composition = (|| {
            let mut gpu_sources = Vec::with_capacity(sources.len());
            for source in sources {
                match source {
                    WindowsD3d11CompositionSource::TextureLease { source_id, ticket } => {
                        gpu_sources.push(WindowsD3d11GpuSource {
                            source_id: *source_id,
                            content: WindowsD3d11GpuSourceContent::Texture(
                                texture_pool.texture_for_ticket(ticket)?,
                            ),
                        });
                    }
                    WindowsD3d11CompositionSource::BgraUpload {
                        source_id,
                        pixels,
                        dimensions,
                        row_pitch,
                        pixel_order,
                        content_revision,
                        immutable,
                    } => {
                        gpu_sources.push(WindowsD3d11GpuSource {
                            source_id: *source_id,
                            content: WindowsD3d11GpuSourceContent::Upload(WindowsD3d11BgraUpload {
                                pixels: pixels.as_slice(),
                                dimensions: *dimensions,
                                row_pitch: *row_pitch,
                                pixel_order: *pixel_order,
                                content_revision: *content_revision,
                                immutable: *immutable,
                            }),
                        });
                    }
                    WindowsD3d11CompositionSource::LiveBackground { .. } => {
                        if let Some((source_id, texture)) = live_frame.as_ref() {
                            gpu_sources.push(WindowsD3d11GpuSource {
                                source_id: *source_id,
                                content: WindowsD3d11GpuSourceContent::Texture(texture),
                            });
                        }
                    }
                }
            }
            let preview_texture = preview_producer
                .map(|producer| texture_pool.texture_for_producer(producer))
                .transpose()?;
            let mut encoded_targets = Vec::with_capacity(encoded_producers.len());
            for (output, producer) in &encoded_producers {
                encoded_targets.push(WindowsD3d11EncodedTarget {
                    role: output.role,
                    texture: texture_pool.texture_for_producer(*producer)?,
                });
            }
            let compositor = media_runtime
                .compositor
                .as_mut()
                .map_err(|error| map_compositor_error(error.clone()))?;
            let frame = compositor
                .compose(
                    device,
                    plan,
                    &gpu_sources,
                    WindowsD3d11GpuTargets {
                        preview_bgra: preview_texture,
                        encoded_nv12: &encoded_targets,
                    },
                )
                .map_err(map_compositor_error)?;
            Ok::<_, WindowsD3d11Error>((frame, compositor.diagnostics()))
        })();
        let (frame, diagnostics) = match composition {
            Ok(value) => value,
            Err(error) => {
                if let Some(preview_producer) = preview_producer {
                    let _ = texture_pool.state.cancel_write(preview_producer);
                }
                cancel_producers(texture_pool, &encoded_producers);
                return Err(error);
            }
        };

        let mut batch =
            Vec::with_capacity(usize::from(preview_requested) + encoded_producers.len());
        if let Some(preview_producer) = preview_producer {
            batch.push((preview_producer, consumers.preview.clone()));
        }
        for (output, producer) in &encoded_producers {
            batch.push((*producer, consumers.for_output(output.role).clone()));
        }
        let published = match texture_pool.state.publish_batch(batch) {
            Ok(published) => published,
            Err(error) => {
                if let Some(preview_producer) = preview_producer {
                    let _ = texture_pool.state.cancel_write(preview_producer);
                }
                cancel_producers(texture_pool, &encoded_producers);
                return Err(error);
            }
        };
        let last_fence = published
            .last()
            .expect("composition always publishes at least one target")
            .synchronization
            .fence_value;
        // #3113: the CPU preview ring's copy of this frame joins the compose's
        // own commands, so the signal below hands both to the GPU at once.
        if let (true, Some(producer), Some(lease)) =
            (preview_requested, preview_producer, published.first())
        {
            copy_preview_frame_for_read_back(
                lease.lease_id,
                (plan.canvas_dimensions.width, plan.canvas_dimensions.height),
                producer,
                device,
                texture_pool,
                media_runtime,
            );
        }
        let signal_started_at = Instant::now();
        device.signal(last_fence)?;
        breakdown.fence_signal_micros = micros_since(signal_started_at);
        let cpu = frame.cpu_timings;
        breakdown.camera_upload_micros = cpu.camera_upload_micros.unwrap_or(0);
        breakdown.image_upload_micros = cpu.image_upload_micros;
        breakdown.preview_pass_micros = cpu.preview_pass_micros.unwrap_or(0);
        breakdown.encoded_pass_micros = cpu.encoded_pass_micros;
        breakdown.nv12_pass_micros = cpu.nv12_pass_micros;
        breakdown.total_micros = micros_since(compose_started_at);
        media_runtime.stage_timers.observe_compose(breakdown, cpu);

        let mut textures = Vec::with_capacity(published.len());
        let encoded_offset = usize::from(preview_requested);
        for (index, lease) in published.into_iter().enumerate() {
            if preview_requested && index == 0 {
                textures.push(WindowsD3d11RawComposedTexture {
                    kind: WindowsD3d11ComposedTextureKind::PreviewBgra,
                    lease,
                    dimensions: plan.canvas_dimensions,
                });
                continue;
            }
            let output = plan.encoded_outputs[index - encoded_offset];
            textures.push(WindowsD3d11RawComposedTexture {
                kind: match output.role {
                    WindowsD3d11EncodedOutputRole::Primary => {
                        WindowsD3d11ComposedTextureKind::PrimaryNv12
                    }
                    WindowsD3d11EncodedOutputRole::Auxiliary => {
                        WindowsD3d11ComposedTextureKind::AuxiliaryNv12
                    }
                },
                lease,
                dimensions: output.dimensions,
            });
        }
        Ok(WindowsD3d11RawCompositionSubmission {
            frame,
            diagnostics,
            textures,
        })
    }

    fn cancel_producers(
        texture_pool: &mut WindowsD3d11TexturePoolOwner,
        producers: &[(
            crate::windows_d3d11_compositor::WindowsD3d11EncodedOutputPlan,
            WindowsD3d11ProducerTextureLease,
        )],
    ) {
        for (_, producer) in producers {
            let _ = texture_pool.state.cancel_write(*producer);
        }
    }

    fn map_capture_error(error: WindowsD3d11CaptureError) -> WindowsD3d11Error {
        WindowsD3d11Error::new(
            if error.reason == WindowsD3d11CaptureFallbackReason::DeviceLost {
                WindowsD3d11ErrorCode::DeviceLost
            } else {
                WindowsD3d11ErrorCode::CaptureUnavailable
            },
            error.to_string(),
        )
    }

    fn map_compositor_error(error: WindowsD3d11CompositorError) -> WindowsD3d11Error {
        WindowsD3d11Error::new(
            if error.code == WindowsD3d11CompositorErrorCode::DeviceLost {
                WindowsD3d11ErrorCode::DeviceLost
            } else {
                WindowsD3d11ErrorCode::CompositorUnavailable
            },
            error.to_string(),
        )
    }

    fn render_test_pattern_submission(
        sequence: u64,
        consumers: Vec<WindowsD3d11MediaRole>,
        device: &mut WindowsD3d11Device,
        texture_pool: &mut WindowsD3d11TexturePoolOwner,
    ) -> Result<WindowsD3d11TestPatternSubmission, WindowsD3d11Error> {
        texture_pool.refresh_completed(device)?;
        let dimensions = texture_pool.config.capture_bgra_dimensions();
        let producer = texture_pool
            .state
            .acquire_for_write_dimensions(WindowsD3d11TextureFormat::Bgra8Unorm, dimensions)?;
        let metadata = (|| {
            let destination = texture_pool.texture_for_producer(producer)?;
            render_bgra_test_pattern(device, destination, texture_pool.config.bgra, sequence)
        })();
        let metadata = match metadata {
            Ok(metadata) => metadata,
            Err(error) => {
                let _ = texture_pool.state.cancel_write(producer);
                return Err(error);
            }
        };
        let published = match texture_pool.state.publish(producer, consumers) {
            Ok(published) => published,
            Err(error) => {
                let _ = texture_pool.state.cancel_write(producer);
                return Err(error);
            }
        };
        device.signal(published.synchronization.fence_value)?;
        Ok(WindowsD3d11TestPatternSubmission {
            texture: published,
            metadata,
        })
    }

    /// A media device on the hardware adapter, else on WARP (Windows CI
    /// runners have no GPU).
    #[cfg(test)]
    pub(crate) fn media_device_for_test() -> Option<WindowsD3d11Device> {
        use windows::Win32::Graphics::Direct3D::{
            D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
        };
        let create = |driver: D3D_DRIVER_TYPE| {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            // SAFETY: the outputs live for the call.
            unsafe {
                D3D11CreateDevice(
                    None::<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&[D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .ok()?;
            WindowsD3d11Device::from_raw_for_test(device?.cast().ok()?, context?.cast().ok()?).ok()
        };
        create(D3D_DRIVER_TYPE_HARDWARE).or_else(|| create(D3D_DRIVER_TYPE_WARP))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::windows_d3d11_capture::{
            WindowsD3d11OutputRotation, WindowsD3d11PointerShapeDescriptor,
            WindowsD3d11PointerShapeKind, WindowsD3d11PointerShapeUpdate,
        };
        use crate::windows_d3d11_compositor::{
            WindowsD3d11CanvasOrientation, WindowsD3d11Crop, WindowsD3d11LayerEffects,
            WindowsD3d11NormalizedTransform, WindowsD3d11SceneFit, WindowsD3d11SceneLayerInput,
            WindowsD3d11SceneMask, WindowsD3d11SceneOutputTargets, WindowsD3d11ScenePlanRequest,
            WindowsD3d11SceneSourceKind, build_windows_d3d11_scene_plan,
        };
        use crate::windows_d3d11_cpu_readback::FrameMetadata;

        const CANVAS: (u32, u32) = (64, 36);

        /// The colour frame `number` is filled with, as BGRA.
        fn colour(number: u64) -> [u8; 4] {
            let step = u8::try_from(number * 20).unwrap();
            [step, 255 - step, 40, 255]
        }

        /// A scene of one full-canvas layer, with no encoded output.
        fn plan(device: &WindowsD3d11Device, sequence: u64) -> WindowsD3d11ScenePlan {
            let canvas = WindowsD3d11OutputDimensions::new(CANVAS.0, CANVAS.1).unwrap();
            build_windows_d3d11_scene_plan(WindowsD3d11ScenePlanRequest {
                adapter_luid: device.adapter_luid(),
                generation: 1,
                sequence,
                orientation: WindowsD3d11CanvasOrientation::Horizontal,
                canvas_dimensions: canvas,
                layers: vec![WindowsD3d11SceneLayerInput {
                    source_id: 1,
                    source_kind: WindowsD3d11SceneSourceKind::Display,
                    source_dimensions: canvas,
                    transform: WindowsD3d11NormalizedTransform::full_canvas(),
                    crop: WindowsD3d11Crop::none(),
                    fit: WindowsD3d11SceneFit::Cover,
                    pan: [0.0; 2],
                    mirror_x: false,
                    mask: WindowsD3d11SceneMask::None,
                    effects: WindowsD3d11LayerEffects::default(),
                    z_index: 0,
                    output_targets: WindowsD3d11SceneOutputTargets::ALL,
                }],
                encoded_outputs: Vec::new(),
            })
            .unwrap()
        }

        /// #3417: the pointer Desktop Duplication hands over beside the
        /// desktop, drawn on a real device and read back pixel by pixel.
        #[test]
        fn duplication_pointer_is_drawn_at_its_corner_and_never_fails_the_capture() {
            const POINTER: (u32, u32) = (8, 6);
            const RED: [u8; 4] = [0, 0, 255, 255];
            let Some(device) = media_device_for_test() else {
                eprintln!("skipping: this machine makes no D3D11 media device");
                return;
            };
            let mut compositor = match WindowsD3d11Compositor::new(&device, 1) {
                Ok(compositor) => compositor,
                Err(error) => panic!("no scene compositor on a D3D11 device: {}", error.detail),
            };
            let descriptor = WindowsD3d11PointerShapeDescriptor {
                kind: WindowsD3d11PointerShapeKind::Color,
                width: POINTER.0,
                height: POINTER.1,
                pitch: POINTER.0 * 4,
                // In the middle of the shape, as a text cursor's.
                hotspot_x: 4,
                hotspot_y: 3,
            };
            let bytes = RED.repeat((POINTER.0 * POINTER.1) as usize);
            let shape = WindowsD3d11PointerShapeUpdate {
                blend: descriptor.validate(bytes.len()).unwrap(),
                descriptor,
                bytes,
            };
            let desc = D3D11_TEXTURE2D_DESC {
                Width: CANVAS.0,
                Height: CANVAS.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let mut texture = None;
            // SAFETY: the description and the output live for the call.
            unsafe {
                device
                    .raw_device()
                    .CreateTexture2D(&desc, None, Some(&mut texture))
            }
            .unwrap();
            let texture = texture.unwrap();

            // `desktop`: the captured desktop's colour number, or `None` for a
            // pointer-only frame, whose destination holds stale pixels.
            let mut clean = 0;
            let mut frame = |desktop: Option<u64>,
                             visible: bool,
                             (x, y): (i32, i32),
                             revision: u64,
                             shape: Option<&WindowsD3d11PointerShapeUpdate>,
                             drawn: bool| {
                let filled = colour(desktop.unwrap_or(12)).repeat((CANVAS.0 * CANVAS.1) as usize);
                // SAFETY: `filled` holds the whole texture at this pitch.
                unsafe {
                    device.immediate_context().UpdateSubresource(
                        &texture,
                        0,
                        None,
                        filled.as_ptr().cast(),
                        CANVAS.0 * 4,
                        0,
                    );
                }
                clean = desktop.unwrap_or(clean);
                let answer = compositor
                    .composite_duplication_pointer(
                        &device,
                        &texture,
                        desktop.is_some(),
                        desktop.is_none(),
                        visible,
                        WindowsD3d11Point { x, y },
                        WindowsD3d11OutputRotation::Identity,
                        revision,
                        shape,
                    )
                    .expect("a pointer never fails the capture");
                assert_eq!(answer, drawn, "pointer at {x},{y}, revision {revision}");
                let read = compositor
                    .readback_bgra_for_parity_test(&device, &texture)
                    .unwrap();
                for (index, pixel) in read.bgra.chunks_exact(4).enumerate() {
                    let at = (
                        index as i32 % CANVAS.0 as i32,
                        index as i32 / CANVAS.0 as i32,
                    );
                    let inside = drawn
                        && (x..x + POINTER.0 as i32).contains(&at.0)
                        && (y..y + POINTER.1 as i32).contains(&at.1);
                    let expected = if inside { RED } else { colour(clean) };
                    assert_eq!(pixel, expected, "pixel {at:?}, pointer at {x},{y}");
                }
            };

            // Visible, but its shape never came: the desktop is recorded.
            frame(Some(1), true, (10, 12), 0, None, false);
            // The corner is where Windows says, whatever the hot spot.
            frame(Some(2), true, (10, 12), 7, Some(&shape), true);
            // The next desktop frames keep it.
            frame(Some(3), true, (10, 12), 7, Some(&shape), true);
            // Only the pointer moved: nothing is left behind.
            frame(None, true, (30, 20), 7, Some(&shape), true);
            // Over each edge: clipped.
            frame(None, true, (-3, -2), 7, Some(&shape), true);
            frame(None, true, (60, 33), 7, Some(&shape), true);
            // Just outside.
            frame(None, true, (-8, 5), 7, Some(&shape), false);
            frame(None, true, (64, 5), 7, Some(&shape), false);
            // Hidden.
            frame(None, false, (10, 12), 7, Some(&shape), false);
            // The desktop changes while it is hidden. It comes back on that one.
            frame(Some(6), false, (10, 12), 7, Some(&shape), false);
            frame(None, true, (10, 12), 7, Some(&shape), true);
            // A new capture's shape is not here yet: the old one is not used.
            frame(Some(4), true, (10, 12), 8, None, false);
            frame(Some(5), true, (10, 12), 8, Some(&shape), true);
        }

        /// #3113: the Preview's read-back copy has no flush of its own. It is
        /// made within `compose_scene_submission`, ahead of that compose's
        /// fence signal, and the signal is what hands it to the GPU. So once
        /// a compose's fence has completed, the GPU has finished its copy
        /// too, and mapping it waits on no GPU work.
        ///
        /// Each frame is judged before anything else is handed to the GPU
        /// (review of #3136): the offers that map it are frames with no copy
        /// of their own, as most are (copies are paced), not another compose.
        /// Another compose's signal would hand over a copy this one made
        /// after its own signal, and the map could then pass by luck.
        ///
        /// Two back-to-back tries are allowed, with nothing between them. A
        /// driver may answer the first "still drawing" for finished work,
        /// because it learns what finished only at a flush or a refused map:
        /// measured on a GTX 1650 SUPER, the map came at the second try in
        /// 36 of 36 frames, also 35 ms after the fence; on WARP at the first
        /// in 24 of 24. In a session the next offer follows the next
        /// compose's signal, which is such a flush. A copy made after the
        /// signal needs the GPU instead: 30 to 950 tries in 30 of 30 frames.
        #[test]
        fn a_composes_fence_signal_hands_the_previews_read_back_copy_to_the_gpu() {
            let Some(mut device) = media_device_for_test() else {
                eprintln!("skipping: no D3D11 media device in this environment");
                return;
            };
            let config = WindowsD3d11TexturePoolConfig::new(
                WindowsD3d11BgraTextureDescriptor::new(CANVAS.0, CANVAS.1).unwrap(),
                4,
                WindowsD3d11Nv12TextureDescriptor::new(CANVAS.0, CANVAS.1).unwrap(),
                1,
            )
            .unwrap();
            let mut texture_pool = match WindowsD3d11TexturePoolOwner::create(&device, 1, config) {
                Ok(pool) => pool,
                Err(error) => {
                    eprintln!("skipping: this adapter makes no texture pool: {error:?}");
                    return;
                }
            };
            let compositor = WindowsD3d11Compositor::new(&device, 1);
            if let Err(error) = &compositor {
                eprintln!(
                    "skipping: this adapter makes no scene compositor: {}",
                    error.detail
                );
                return;
            }
            let mut media_runtime = WindowsD3d11MediaRuntimeState::new(
                1,
                compositor,
                Arc::new(Mutex::new(BTreeMap::new())),
            )
            .unwrap();
            // A ring wants the Preview read back for as long as this is held.
            let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
            let _demand = crate::preview_cpu_readback::readback().hold(Arc::downgrade(&waker));
            let consumers = WindowsD3d11CompositionConsumers {
                preview: vec![WindowsD3d11MediaRole::Preview],
                primary: Vec::new(),
                auxiliary: Vec::new(),
            };
            let canvas = WindowsD3d11OutputDimensions::new(CANVAS.0, CANVAS.1).unwrap();
            let pixels = usize::try_from(CANVAS.0 * CANVAS.1).unwrap();
            for number in 1..=6_u64 {
                if number > 1 {
                    // A copy is due again.
                    thread::sleep(crate::preview_cpu_readback::READBACK_INTERVAL);
                }
                let sources = [WindowsD3d11CompositionSource::BgraUpload {
                    source_id: 1,
                    pixels: WindowsD3d11UploadPixels::shared(colour(number).repeat(pixels)),
                    dimensions: canvas,
                    row_pitch: CANVAS.0 * 4,
                    pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
                    content_revision: number,
                    immutable: true,
                }];
                let submission = compose_scene_submission(
                    1,
                    &plan(&device, number),
                    &sources,
                    &consumers,
                    &mut device,
                    &mut texture_pool,
                    &mut media_runtime,
                )
                .unwrap_or_else(|error| panic!("compose {number}: {error:?}"));
                let lease = submission.textures[0].lease.clone();
                let fence = lease.synchronization.fence_value;
                let offered = |lease: u64, sequence: u64| FrameMetadata {
                    lease,
                    sequence,
                    scene_revision: Some(sequence),
                    source_live: true,
                    captured_at: Instant::now(),
                };
                let staging = media_runtime
                    .cpu_readback
                    .as_mut()
                    .expect("the compose made the read-back's staging textures");
                assert!(
                    staging.last_copy_step().submit_micros.is_some(),
                    "compose {number} copied its Preview frame"
                );
                // The frame is offered to the Preview: its copy takes its
                // details. Every earlier copy was mapped already, and a
                // frame's own copy is never tried at its own offer.
                let own_offer = staging
                    .step(
                        device.immediate_context(),
                        offered(lease.lease_id.as_u64(), number),
                    )
                    .unwrap();
                assert!(
                    own_offer.is_none(),
                    "frame {number}'s own offer maps nothing"
                );
                assert_eq!(staging.last_step().map_micros, None);

                // This compose's fence completes: the GPU has run every
                // command handed over up to its signal. Nothing is drawn,
                // copied or signalled between here and the map below.
                let deadline = Instant::now() + Duration::from_secs(10);
                while device.completed_fence().unwrap() < fence {
                    assert!(Instant::now() < deadline, "fence {fence} never completed");
                    thread::sleep(Duration::from_millis(1));
                }

                // Later frames are offered. They have no copy of their own,
                // so each offer only maps what is finished.
                let staging = media_runtime.cpu_readback.as_mut().unwrap();
                let mut read_back = None;
                for later in 1..=2 {
                    read_back = staging
                        .step(
                            device.immediate_context(),
                            offered(lease.lease_id.as_u64() + later, number + 100 + later),
                        )
                        .unwrap();
                    if read_back.is_some() {
                        break;
                    }
                }
                let frame = read_back.unwrap_or_else(|| {
                    panic!(
                        "frame {number}'s copy was still drawing at two back-to-back tries after its fence completed"
                    )
                });
                assert_eq!(frame.sequence, number);
                assert_eq!((frame.width, frame.height), CANVAS);
                assert!(
                    frame
                        .bgra
                        .chunks_exact(4)
                        .all(|pixel| pixel == colour(number)),
                    "frame {number} holds its own picture"
                );
                texture_pool
                    .state
                    .release_role(WindowsD3d11LeaseRelease {
                        generation: 1,
                        lease_id: lease.lease_id,
                        role: WindowsD3d11MediaRole::Preview,
                    })
                    .unwrap();
            }
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
pub(crate) use runtime::fake_encoder_media_client;
#[cfg(target_os = "windows")]
#[allow(unused_imports)]
pub(crate) use runtime::{
    WindowsD3d11CaptureFrameSubmission, WindowsD3d11CapturePoll, WindowsD3d11CaptureSession,
    WindowsD3d11ComposedTextureKind, WindowsD3d11CompositionConsumers,
    WindowsD3d11CompositionSource, WindowsD3d11CompositionSubmission, WindowsD3d11Device,
    WindowsD3d11EncoderProgress, WindowsD3d11EncoderStatus, WindowsD3d11EncoderSubmissionFailure,
    WindowsD3d11MediaClient, WindowsD3d11MediaThread, WindowsD3d11PreviewOffer,
    WindowsD3d11TestPatternSubmission, WindowsD3d11TicketedTexture, WindowsD3d11UploadPixels,
};

#[cfg(all(target_os = "windows", test))]
pub(crate) use runtime::media_device_for_test;

#[cfg(test)]
mod tests {
    use super::*;

    fn pool_config(bgra_slots: usize, nv12_slots: usize) -> WindowsD3d11TexturePoolConfig {
        WindowsD3d11TexturePoolConfig::new(
            WindowsD3d11BgraTextureDescriptor::new(1920, 1080).unwrap(),
            bgra_slots,
            WindowsD3d11Nv12TextureDescriptor::new(1920, 1080).unwrap(),
            nv12_slots,
        )
        .unwrap()
    }

    #[test]
    fn cancelled_capture_and_pointer_failure_wait_for_gpu_completion_before_reuse() {
        for pointer_failed in [false, true] {
            let mut pool = WindowsD3d11BoundedTexturePool::new(71, pool_config(1, 1)).unwrap();
            let producer = pool
                .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
                .unwrap();
            let mut submitted_fence = None;
            if pointer_failed {
                let injected = WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::CompositorUnavailable,
                    "injected pointer shader failure after capture copy",
                );
                let error = pool.retire_failed_capture_write(producer, injected, |fence| {
                    submitted_fence = Some(fence);
                    Ok(())
                });
                assert_eq!(error.code, WindowsD3d11ErrorCode::CompositorUnavailable);
            } else {
                pool.retire_written_destination(producer, |fence| {
                    submitted_fence = Some(fence);
                    Ok(())
                })
                .unwrap();
            }
            let fence =
                submitted_fence.expect("GPU fence submitted even after native close/cancel");
            assert!(!pool.still_writing(producer));
            assert!(
                pool.acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
                    .is_err(),
                "CPU owner completion is not GPU completion"
            );
            pool.observe_completed_fence(fence).unwrap();
            let next = pool
                .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
                .unwrap();
            assert_eq!(next.slot_id, producer.slot_id);
            assert_ne!(next.lease_id, producer.lease_id);
        }
    }

    #[test]
    fn failed_capture_retirement_signal_quarantines_the_published_slot() {
        let mut pool = WindowsD3d11BoundedTexturePool::new(72, pool_config(1, 1)).unwrap();
        let producer = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();
        let error = pool
            .retire_written_destination(producer, |_| {
                Err(WindowsD3d11Error::new(
                    WindowsD3d11ErrorCode::DeviceLost,
                    "injected Signal failure",
                ))
            })
            .unwrap_err();
        assert_eq!(error.code, WindowsD3d11ErrorCode::DeviceLost);
        assert!(!pool.still_writing(producer));
        pool.observe_completed_fence(pool.last_signaled_fence())
            .unwrap();
        assert!(
            pool.acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
                .is_err(),
            "an unacknowledged signal keeps its internal role held"
        );
    }

    #[test]
    fn retired_encoder_counters_preserve_final_drain_and_flush_timeouts() {
        let mut counters = WindowsD3d11MediaRuntimeCounters::default();
        counters.include_encoder_totals(10, 0, 2, 1, 0, 3);
        counters.include_encoder_totals(20, 0, 4, 0, 2, 5);

        assert_eq!(counters.encoder_gpu_samples, 30);
        assert_eq!(counters.encoder_system_memory_samples, 0);
        assert_eq!(counters.encoder_backpressure_events, 6);
        assert_eq!(counters.synchronization_timeouts, 3);
        assert_eq!(counters.stale_generation_callbacks, 8);
    }

    #[test]
    fn preview_status_error_invalidates_an_older_presenter_snapshot() {
        assert_eq!(
            windows_d3d11_preview_status_authority(true, true),
            WindowsD3d11PreviewStatusAuthority::Error
        );
        assert_eq!(
            windows_d3d11_preview_status_authority(false, true),
            WindowsD3d11PreviewStatusAuthority::Presenter
        );
        assert_eq!(
            windows_d3d11_preview_status_authority(false, false),
            WindowsD3d11PreviewStatusAuthority::Missing
        );
    }

    #[test]
    fn a_private_read_back_never_feeds_the_preview_ring() {
        use super::{PreviewReadBackTarget, preview_read_back_target};
        assert_eq!(
            preview_read_back_target(false, false),
            PreviewReadBackTarget::Nobody
        );
        assert_eq!(
            preview_read_back_target(false, true),
            PreviewReadBackTarget::Ring
        );
        // #3117: the check's rung reads back while the Preview's ring is
        // open, and its frames still never reach it.
        assert_eq!(
            preview_read_back_target(true, true),
            PreviewReadBackTarget::Private
        );
        assert_eq!(
            preview_read_back_target(true, false),
            PreviewReadBackTarget::Private
        );
    }

    /// #3117 review: the check's rung acquires its own media thread, then
    /// its display capture fails to start, so its generation retires before
    /// it was marked private. It never published to the CPU preview ring,
    /// so it must not clear the frames the Studio's Preview reads there. A
    /// generation that fed the ring clears it as before.
    #[test]
    fn a_generation_clears_the_preview_ring_only_if_it_fed_it() {
        use super::PreviewRingUse;
        let failed_rung_startup = PreviewRingUse::default();
        assert!(!failed_rung_startup.clears_at_retirement());
        let mut studio = PreviewRingUse::default();
        studio.note_published();
        assert!(studio.clears_at_retirement());
    }

    #[test]
    fn windows_d3d11_latency_samples_are_bounded_and_report_p95_and_max() {
        let mut samples = WindowsD3d11LatencySamples::default();
        for value in 1..=100_u64 {
            samples.observe(value);
        }
        assert_eq!(samples.p95(), 95);
        assert_eq!(samples.max, 100);

        for value in 101..=400_u64 {
            samples.observe(value);
        }
        assert_eq!(samples.len, WINDOWS_D3D11_LATENCY_SAMPLE_CAPACITY);
        assert!(samples.p95() >= 380);
        assert_eq!(samples.max, 400);
    }

    #[test]
    fn a_screen_id_that_names_no_monitor_is_refused() {
        for screen_id in [
            "screen:dxgi:1:0",
            "screen:dxgi:89abcdef01234567:+1",
            "screen:dxgi:89abcdef01234567:4294967296",
            "screen:gdigrab:desktop",
        ] {
            let error = WindowsDxgiOutputSelection::resolve(screen_id).unwrap_err();
            assert_eq!(error.code, WindowsD3d11ErrorCode::InvalidScreenId);
        }
        let error = WindowsDxgiOutputSelection::resolve(
            "screen:dxgi:monitor:00112233445566778899aabbccddeeff",
        )
        .unwrap_err();
        assert_eq!(error.code, WindowsD3d11ErrorCode::OutputNotFound);
    }

    #[test]
    fn windows_d3d11_texture_descriptor_validates_format_and_dimensions() {
        assert!(WindowsD3d11BgraTextureDescriptor::new(1, 1).is_ok());
        assert!(WindowsD3d11Nv12TextureDescriptor::new(1920, 1080).is_ok());
        assert!(WindowsD3d11Nv12TextureDescriptor::new(1919, 1080).is_err());
        assert!(WindowsD3d11Nv12TextureDescriptor::new(1920, 1079).is_err());
        assert!(
            WindowsD3d11BgraTextureDescriptor::new(D3D11_MAX_TEXTURE_DIMENSION + 1, 1).is_err()
        );
        assert!(WindowsD3d11BgraTextureDescriptor::new(0, 1080).is_err());
        assert!(
            WindowsD3d11TexturePoolConfig::new(
                WindowsD3d11BgraTextureDescriptor::new(1920, 1080).unwrap(),
                D3D11_MAX_TEXTURES_PER_FORMAT + 1,
                WindowsD3d11Nv12TextureDescriptor::new(1920, 1080).unwrap(),
                1,
            )
            .is_err()
        );
        // NV12 has its own, deeper ceiling (#1042): a Record queue sized in
        // time fits, one more does not, and BGRA keeps the shallow one.
        let bgra = WindowsD3d11BgraTextureDescriptor::new(1920, 1080).unwrap();
        let nv12 = WindowsD3d11Nv12TextureDescriptor::new(1920, 1080).unwrap();
        assert!(WindowsD3d11TexturePoolConfig::new(bgra, 5, nv12, D3D11_MAX_NV12_TEXTURES).is_ok());
        assert!(
            WindowsD3d11TexturePoolConfig::new(bgra, 5, nv12, D3D11_MAX_NV12_TEXTURES + 1).is_err()
        );
        assert!(
            WindowsD3d11TexturePoolConfig::dimension_keyed(
                bgra,
                5,
                bgra,
                3,
                nv12,
                13,
                Some((nv12, 3))
            )
            .is_ok()
        );
        assert!(
            WindowsD3d11TexturePoolConfig::dimension_keyed(
                bgra,
                5,
                bgra,
                3,
                nv12,
                14,
                Some((nv12, 3))
            )
            .is_err()
        );
        assert!(
            WindowsD3d11TexturePoolConfig::dimension_keyed(bgra, 5, bgra, 4, nv12, 14, None)
                .is_err()
        );
    }

    #[test]
    fn windows_d3d11_media_authority_orders_capture_and_compositor_commands() {
        let mut authority = WindowsD3d11MediaAuthorityState::new(7, true).unwrap();
        assert_eq!(
            authority.require_capture(7).unwrap_err().code,
            WindowsD3d11ErrorCode::CaptureUnavailable
        );
        authority
            .start_capture(7, WindowsD3d11CaptureAuthorityKind::DesktopDuplication)
            .unwrap();
        assert_eq!(
            authority.require_capture(7).unwrap(),
            WindowsD3d11CaptureAuthorityKind::DesktopDuplication
        );
        assert_eq!(
            authority
                .start_capture(7, WindowsD3d11CaptureAuthorityKind::WindowsGraphicsCapture,)
                .unwrap_err()
                .code,
            WindowsD3d11ErrorCode::CaptureUnavailable
        );
        authority.require_compositor(7).unwrap();
        assert!(authority.stop_capture(7).unwrap());
        assert!(!authority.stop_capture(7).unwrap());
        assert_eq!(
            authority.require_compositor(8).unwrap_err().code,
            WindowsD3d11ErrorCode::StaleGeneration
        );
    }

    #[test]
    fn windows_d3d11_media_authority_preserves_capture_when_compositor_is_unavailable() {
        let mut authority = WindowsD3d11MediaAuthorityState::new(11, false).unwrap();
        authority
            .start_capture(11, WindowsD3d11CaptureAuthorityKind::WindowsGraphicsCapture)
            .unwrap();
        assert_eq!(
            authority.require_compositor(11).unwrap_err().code,
            WindowsD3d11ErrorCode::CompositorUnavailable
        );
        assert_eq!(
            authority.require_capture(11).unwrap(),
            WindowsD3d11CaptureAuthorityKind::WindowsGraphicsCapture
        );
    }

    #[test]
    fn windows_d3d11_pool_batch_publication_is_atomic() {
        let mut pool = WindowsD3d11BoundedTexturePool::new(13, pool_config(1, 1)).unwrap();
        let bgra = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();
        let nv12 = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Nv12)
            .unwrap();
        assert_eq!(
            pool.publish_batch(vec![
                (bgra, vec![WindowsD3d11MediaRole::Preview]),
                (nv12, Vec::new()),
            ])
            .unwrap_err()
            .code,
            WindowsD3d11ErrorCode::InvalidLease
        );
        pool.cancel_write(bgra).unwrap();
        pool.cancel_write(nv12).unwrap();

        let replacement = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();
        let published = pool
            .publish(replacement, [WindowsD3d11MediaRole::Preview])
            .unwrap();
        assert_eq!(
            published.synchronization.fence_value, 1,
            "a failed batch must not consume fence values or partially publish"
        );
    }

    #[test]
    fn windows_d3d11_compositor_source_requires_live_role_bound_ticket() {
        let mut pool = WindowsD3d11BoundedTexturePool::new(17, pool_config(1, 1)).unwrap();
        let producer = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();
        let published = pool
            .publish(
                producer,
                [
                    WindowsD3d11MediaRole::Compositor,
                    WindowsD3d11MediaRole::Preview,
                ],
            )
            .unwrap();
        let metadata = WindowsD3d11TextureLeaseMetadata {
            generation: 17,
            lease_id: published.lease_id,
            adapter_luid: DxgiAdapterLuid::from_u64(99),
            width: 1920,
            height: 1080,
            format: WindowsD3d11TextureFormat::Bgra8Unorm,
            sequence: 3,
            synchronization: published.synchronization,
            role: WindowsD3d11MediaRole::Compositor,
        };
        assert_eq!(
            pool.validate_read_ticket(metadata).unwrap(),
            producer.slot_id
        );

        let wrong_role = WindowsD3d11TextureLeaseMetadata {
            role: WindowsD3d11MediaRole::Record,
            ..metadata
        };
        assert_eq!(
            pool.validate_read_ticket(wrong_role).unwrap_err().code,
            WindowsD3d11ErrorCode::RoleNotHeld
        );
        assert!(
            !pool
                .release_role(WindowsD3d11LeaseRelease {
                    generation: 17,
                    lease_id: published.lease_id,
                    role: WindowsD3d11MediaRole::Compositor,
                })
                .unwrap()
        );
        assert_eq!(
            pool.validate_read_ticket(metadata).unwrap_err().code,
            WindowsD3d11ErrorCode::RoleNotHeld
        );
    }

    #[test]
    fn windows_d3d11_pool_reserves_capture_preview_and_encoded_targets() {
        let mut pool = WindowsD3d11BoundedTexturePool::new(19, pool_config(2, 2)).unwrap();
        let capture = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();
        let preview = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();
        let primary = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Nv12)
            .unwrap();
        let auxiliary = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Nv12)
            .unwrap();
        assert_eq!(
            pool.acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
                .unwrap_err()
                .code,
            WindowsD3d11ErrorCode::TexturePoolExhausted
        );
        assert_eq!(
            pool.acquire_for_write(WindowsD3d11TextureFormat::Nv12)
                .unwrap_err()
                .code,
            WindowsD3d11ErrorCode::TexturePoolExhausted
        );
        for producer in [capture, preview, primary, auxiliary] {
            pool.cancel_write(producer).unwrap();
        }
    }

    #[test]
    fn windows_d3d11_pool_never_reuses_an_active_lease() {
        let mut pool = WindowsD3d11BoundedTexturePool::new(7, pool_config(1, 1)).unwrap();
        let producer = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();
        let published = pool
            .publish(
                producer,
                [
                    WindowsD3d11MediaRole::Preview,
                    WindowsD3d11MediaRole::Stream,
                ],
            )
            .unwrap();
        assert_eq!(published.synchronization.fence_value, 1);
        assert!(
            pool.acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
                .is_err()
        );
        assert!(
            !pool
                .release_role(WindowsD3d11LeaseRelease {
                    generation: 7,
                    lease_id: published.lease_id,
                    role: WindowsD3d11MediaRole::Preview,
                })
                .unwrap()
        );
        assert!(
            pool.acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
                .is_err()
        );
        assert!(
            pool.release_role(WindowsD3d11LeaseRelease {
                generation: 7,
                lease_id: published.lease_id,
                role: WindowsD3d11MediaRole::Stream,
            })
            .unwrap()
        );
        assert!(
            pool.acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
                .is_err(),
            "role release alone cannot bypass the producer fence"
        );
        pool.observe_completed_fence(1).unwrap();
        let reused = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();
        assert_eq!(reused.slot_id, producer.slot_id);
        assert_ne!(reused.lease_id, producer.lease_id);
    }

    #[test]
    fn pool_rejects_duplicate_roles_stale_generations_and_fence_regressions() {
        let mut pool = WindowsD3d11BoundedTexturePool::new(3, pool_config(1, 1)).unwrap();
        let producer = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Nv12)
            .unwrap();
        let duplicate = pool
            .publish(
                producer,
                [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Record],
            )
            .unwrap_err();
        assert_eq!(duplicate.code, WindowsD3d11ErrorCode::InvalidLease);
        pool.cancel_write(producer).unwrap();
        let producer = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Nv12)
            .unwrap();
        let published = pool
            .publish(producer, [WindowsD3d11MediaRole::Record])
            .unwrap();
        pool.observe_completed_fence(1).unwrap();
        assert_eq!(
            pool.observe_completed_fence(0).unwrap_err().code,
            WindowsD3d11ErrorCode::FenceTimelineViolation
        );
        assert_eq!(
            pool.release_role(WindowsD3d11LeaseRelease {
                generation: 2,
                lease_id: published.lease_id,
                role: WindowsD3d11MediaRole::Record,
            })
            .unwrap_err()
            .code,
            WindowsD3d11ErrorCode::StaleGeneration
        );
    }

    #[test]
    fn preview_release_cannot_stop_active_stream_role() {
        let adapter = DxgiAdapterLuid::from_u64(42);
        let mut coordinator = WindowsD3d11MediaCoordinatorState::new(9).unwrap();
        let (preview, first_action) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Preview)
            .unwrap();
        let (stream, second_action) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Stream)
            .unwrap();
        assert_eq!(
            first_action,
            WindowsD3d11CoordinatorAcquireAction::StartMediaThread
        );
        assert_eq!(
            second_action,
            WindowsD3d11CoordinatorAcquireAction::ReuseMediaThread
        );
        assert_eq!(
            coordinator.release(preview).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::KeepMediaThread
        );
        assert_eq!(
            coordinator.active_role_count(WindowsD3d11MediaRole::Stream),
            1
        );
        assert!(matches!(
            coordinator.release(stream).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::DrainAndJoin {
                retired_generation: 9,
                next_generation: 10
            }
        ));
    }

    #[test]
    fn windows_d3d11_coordinator_rejects_cross_adapter_reuse() {
        let first_adapter = DxgiAdapterLuid::from_u64(1);
        let second_adapter = DxgiAdapterLuid::from_u64(2);
        let mut coordinator = WindowsD3d11MediaCoordinatorState::new(4).unwrap();
        let (lease, _) = coordinator
            .acquire(first_adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        assert_eq!(
            coordinator
                .acquire(second_adapter, WindowsD3d11MediaRole::Preview)
                .unwrap_err()
                .code,
            WindowsD3d11ErrorCode::AdapterMismatch
        );
        let reset = coordinator.retire_for_device_loss(4).unwrap();
        assert_eq!(
            reset,
            WindowsD3d11CoordinatorReleaseAction::DrainAndJoin {
                retired_generation: 4,
                next_generation: 5
            }
        );
        assert_eq!(
            coordinator.release(lease).unwrap_err().code,
            WindowsD3d11ErrorCode::StaleGeneration
        );
        assert_eq!(
            coordinator
                .acquire(first_adapter, WindowsD3d11MediaRole::Record)
                .unwrap_err()
                .code,
            WindowsD3d11ErrorCode::GenerationClosing
        );
        coordinator.finish_shutdown(4).unwrap();
        assert!(coordinator.finish_shutdown(4).is_err());
        let (replacement, action) = coordinator
            .acquire(first_adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        assert_eq!(replacement.generation, 5);
        assert_eq!(
            action,
            WindowsD3d11CoordinatorAcquireAction::StartMediaThread
        );
    }

    #[test]
    fn a_hold_keeps_the_media_thread_across_a_session_hand_over() {
        // #1330: Clips releases its role while a Record start holds the
        // thread, and the Record's acquire reuses the same generation.
        let adapter = DxgiAdapterLuid::from_u64(3);
        let mut coordinator = WindowsD3d11MediaCoordinatorState::new(6).unwrap();
        assert_eq!(coordinator.hold().unwrap(), None, "no thread runs yet");
        let (clips, _) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        let hold = coordinator.hold().unwrap().expect("a running thread");
        assert!(!coordinator.only_held());
        assert_eq!(
            coordinator.release(clips).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::KeepMediaThread
        );
        assert!(coordinator.only_held());
        let (record, action) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        assert_eq!(
            action,
            WindowsD3d11CoordinatorAcquireAction::ReuseMediaThread
        );
        assert_eq!(record.generation, 6);
        assert_eq!(
            coordinator.release_hold(hold).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::KeepMediaThread,
            "the Record's role keeps the thread"
        );
        assert_eq!(
            coordinator.release(record).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::DrainAndJoin {
                retired_generation: 6,
                next_generation: 7
            }
        );
    }

    #[test]
    fn the_last_hold_retires_an_unused_thread_and_stale_holds_are_no_ops() {
        let adapter = DxgiAdapterLuid::from_u64(3);
        let mut coordinator = WindowsD3d11MediaCoordinatorState::new(6).unwrap();
        let (clips, _) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        let hold = coordinator.hold().unwrap().unwrap();
        coordinator.release(clips).unwrap();
        // A Record that took the CPU path never acquires: the hold's end
        // retires the thread, as the Clips release would have.
        assert_eq!(
            coordinator.release_hold(hold).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::DrainAndJoin {
                retired_generation: 6,
                next_generation: 7
            }
        );
        assert_eq!(
            coordinator.release_hold(hold).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::KeepMediaThread
        );
        coordinator.finish_shutdown(6).unwrap();

        // Device loss under a hold retires the thread; the hold's later end
        // never touches the replacement generation.
        let (lease, _) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        let hold = coordinator.hold().unwrap().unwrap();
        coordinator.retire_for_device_loss(7).unwrap();
        coordinator.finish_shutdown(7).unwrap();
        let (replacement, action) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        assert_eq!(
            action,
            WindowsD3d11CoordinatorAcquireAction::StartMediaThread
        );
        assert_eq!(
            coordinator.release_hold(hold).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::KeepMediaThread
        );
        assert!(coordinator.release(lease).is_err());
        assert_eq!(replacement.generation, 8);
        assert_eq!(
            coordinator.active_role_count(WindowsD3d11MediaRole::Record),
            1
        );
    }

    #[test]
    fn retire_held_closes_only_a_thread_that_holds_alone_keep() {
        let adapter = DxgiAdapterLuid::from_u64(3);
        let mut coordinator = WindowsD3d11MediaCoordinatorState::new(6).unwrap();
        let (clips, _) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        let hold = coordinator.hold().unwrap().unwrap();
        assert_eq!(
            coordinator.retire_held().unwrap(),
            None,
            "a role still uses it"
        );
        coordinator.release(clips).unwrap();
        assert_eq!(
            coordinator.retire_held().unwrap(),
            Some(WindowsD3d11CoordinatorReleaseAction::DrainAndJoin {
                retired_generation: 6,
                next_generation: 7
            })
        );
        coordinator.finish_shutdown(6).unwrap();
        assert_eq!(
            coordinator.release_hold(hold).unwrap(),
            WindowsD3d11CoordinatorReleaseAction::KeepMediaThread
        );
        let (_, action) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        assert_eq!(
            action,
            WindowsD3d11CoordinatorAcquireAction::StartMediaThread
        );
    }

    #[test]
    fn device_loss_retires_each_generation_once_without_touching_replacement() {
        let adapter = DxgiAdapterLuid::from_u64(11);
        let mut coordinator = WindowsD3d11MediaCoordinatorState::new(4).unwrap();
        coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();

        assert!(matches!(
            coordinator.retire_for_device_loss_once(4).unwrap(),
            Some(WindowsD3d11CoordinatorReleaseAction::DrainAndJoin {
                retired_generation: 4,
                next_generation: 5,
            })
        ));
        assert_eq!(coordinator.retire_for_device_loss_once(4).unwrap(), None);
        coordinator.finish_shutdown(4).unwrap();
        assert_eq!(coordinator.retire_for_device_loss_once(4).unwrap(), None);

        let (replacement, action) = coordinator
            .acquire(adapter, WindowsD3d11MediaRole::Record)
            .unwrap();
        assert_eq!(replacement.generation, 5);
        assert_eq!(
            action,
            WindowsD3d11CoordinatorAcquireAction::StartMediaThread
        );
        assert_eq!(coordinator.retire_for_device_loss_once(4).unwrap(), None);
        assert_eq!(
            coordinator.active_role_count(WindowsD3d11MediaRole::Record),
            1
        );
    }

    #[test]
    fn cloned_export_ticket_releases_role_exactly_once_on_last_drop() {
        let (release_sender, release_receiver) =
            WindowsD3d11TextureLeaseReleaseSender::bounded(1).unwrap();
        let metadata = WindowsD3d11TextureLeaseMetadata {
            generation: 2,
            lease_id: WindowsD3d11TextureLeaseId::from_u64(8),
            adapter_luid: DxgiAdapterLuid::from_u64(3),
            width: 1920,
            height: 1080,
            format: WindowsD3d11TextureFormat::Nv12,
            sequence: 17,
            synchronization: WindowsD3d11SynchronizationToken {
                generation: 2,
                fence_value: 9,
            },
            role: WindowsD3d11MediaRole::Stream,
        };
        let ticket = WindowsD3d11TextureLeaseTicket::new(metadata, release_sender.clone()).unwrap();
        let clone = ticket.clone();
        drop(ticket);
        assert!(matches!(
            release_receiver.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        drop(clone);
        assert_eq!(
            release_receiver.recv().unwrap(),
            WindowsD3d11LeaseRelease {
                generation: 2,
                lease_id: WindowsD3d11TextureLeaseId::from_u64(8),
                role: WindowsD3d11MediaRole::Stream,
            }
        );
        assert_eq!(release_sender.failed_release_count(), 0);
    }

    #[test]
    fn full_drop_queue_fails_closed_without_blocking_or_recycling() {
        let (release_sender, release_receiver) =
            WindowsD3d11TextureLeaseReleaseSender::bounded(1).unwrap();
        release_sender.try_release(WindowsD3d11LeaseRelease {
            generation: 1,
            lease_id: WindowsD3d11TextureLeaseId::from_u64(1),
            role: WindowsD3d11MediaRole::Preview,
        });
        let ticket = WindowsD3d11TextureLeaseTicket::new(
            WindowsD3d11TextureLeaseMetadata {
                generation: 1,
                lease_id: WindowsD3d11TextureLeaseId::from_u64(2),
                adapter_luid: DxgiAdapterLuid::from_u64(3),
                width: 1280,
                height: 720,
                format: WindowsD3d11TextureFormat::Bgra8Unorm,
                sequence: 1,
                synchronization: WindowsD3d11SynchronizationToken {
                    generation: 1,
                    fence_value: 1,
                },
                role: WindowsD3d11MediaRole::Preview,
            },
            release_sender.clone(),
        )
        .unwrap();
        drop(ticket);
        assert_eq!(release_sender.failed_release_count(), 1);
        assert_eq!(
            release_receiver.recv().unwrap().lease_id,
            WindowsD3d11TextureLeaseId::from_u64(1)
        );
    }

    #[test]
    fn exhaustion_names_the_bucket_holders_and_role_holds() {
        let mut pool = WindowsD3d11BoundedTexturePool::new(9, pool_config(1, 2)).unwrap();
        // NV12: one slot still held by Record, one released but behind its fence.
        let held = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Nv12)
            .unwrap();
        let held = pool.publish(held, [WindowsD3d11MediaRole::Record]).unwrap();
        let fenced = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Nv12)
            .unwrap();
        let fenced = pool
            .publish(
                fenced,
                [
                    WindowsD3d11MediaRole::Preview,
                    WindowsD3d11MediaRole::Record,
                ],
            )
            .unwrap();
        for role in [
            WindowsD3d11MediaRole::Preview,
            WindowsD3d11MediaRole::Record,
        ] {
            pool.release_role(WindowsD3d11LeaseRelease {
                generation: 9,
                lease_id: fenced.lease_id,
                role,
            })
            .unwrap();
        }
        // BGRA: its only slot is mid-write.
        let _writing = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap();

        let nv12 = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Nv12)
            .unwrap_err();
        assert_eq!(nv12.code, WindowsD3d11ErrorCode::TexturePoolExhausted);
        let bgra = pool
            .acquire_for_write(WindowsD3d11TextureFormat::Bgra8Unorm)
            .unwrap_err();
        assert_eq!(bgra.code, WindowsD3d11ErrorCode::TexturePoolExhausted);

        let diagnostics = pool.diagnostics();
        assert_eq!(pool.pressure_events(), 2);
        assert_eq!(diagnostics.nv12_exhaustions, 1);
        assert_eq!(diagnostics.bgra_exhaustions, 1);
        assert_eq!(
            diagnostics.holders,
            WindowsD3d11TexturePoolHolders {
                writing: 1,
                record: 1,
                awaiting_fence: 1,
                ..WindowsD3d11TexturePoolHolders::default()
            }
        );
        assert_eq!(diagnostics.record_hold.releases, 1);
        assert_eq!(diagnostics.preview_hold.releases, 1);
        assert_eq!(diagnostics.compositor_hold.releases, 0);
        assert_eq!(diagnostics.compositor_hold.mean_micros(), None);
        assert!(
            diagnostics.record_hold.max_micros >= diagnostics.record_hold.mean_micros().unwrap()
        );

        // Releasing the held slot is timed too.
        pool.release_role(WindowsD3d11LeaseRelease {
            generation: 9,
            lease_id: held.lease_id,
            role: WindowsD3d11MediaRole::Record,
        })
        .unwrap();
        assert_eq!(pool.diagnostics().record_hold.releases, 2);
    }
}
