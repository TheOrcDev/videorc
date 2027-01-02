//! Hardware-only Windows Media Foundation H.264 encoder used by the recording
//! bridge. All COM, D3D11, and Media Foundation objects stay on the creating
//! MTA thread. The legacy compositor path submits I420 bytes; the direct
//! Windows capture path submits retained D3D11 textures without a CPU readback.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use windows::Win32::Foundation::{E_NOTIMPL, HMODULE, RECT, VARIANT_BOOL};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VIDEO_ENCODER,
    D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_WRITE, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
    D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CAPS,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ALPHA_STREAM,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device, ID3D11Device5,
    ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext1,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice,
    IDXGIFactory1,
};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonLowLatency, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncCommonRealTime,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, ICodecAPI, IMF2DBuffer2, IMFActivate, IMFAsyncCallback,
    IMFAsyncCallback_Impl, IMFAsyncResult, IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer,
    IMFMediaEventGenerator, IMFSample, IMFShutdown, IMFTrackedSample, IMFTransform,
    METransformDrainComplete, METransformHaveOutput, METransformNeedInput,
    MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_STREAM_CHANGE, MF_E_UNSUPPORTED_D3D_TYPE,
    MF_EVENT_FLAG_NO_WAIT, MF_LOW_LATENCY, MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AVG_BITRATE,
    MF_MT_FIXED_SIZE_SAMPLES, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MAX_KEYFRAME_SPACING, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
    MF_MT_YUV_MATRIX, MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION,
    MF2DBuffer_LockFlags_Write, MFCreate2DMediaBuffer, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFCreateTrackedSample, MFMediaType_Video, MFNominalRange_16_235,
    MFSTARTUP_FULL, MFShutdown, MFStartup, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID,
    MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_H264,
    MFVideoFormat_I420, MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
    MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, eAVEncCommonRateControlMode_CBR,
    eAVEncH264VProfile_High,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Variant::{
    VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_UI4,
};
use windows::core::{ComObject, GUID, IUnknown, Interface, Ref};

use crate::capture_resize::{RetiringSlots, fitted_source_rect};
use crate::diagnostics::RECORDING_FRAME_ACCOUNTING;
use crate::frame_store::RetainedD3D11Texture;
use crate::key_frame_limit::KeyFrameLimit;
use crate::windows_d3d11_encoder_contract::{
    MediaFoundationInputTopology, WindowsD3d11EncoderContractErrorCode,
    WindowsD3d11EncoderDiagnostics, WindowsD3d11EncoderLeaseRelease,
    WindowsD3d11EncoderOwnershipState, WindowsD3d11EncoderReleaseCallback,
    WindowsD3d11EncoderReleaseDisposition, WindowsD3d11EncoderRole,
    WindowsD3d11EncoderSubmissionMetadata, WindowsD3d11EncoderWaitStatus,
};
use crate::windows_mf_event_watch::{EncoderWake, EventWatch};

const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(1);
/// What [`MediaFoundationH264Encoder::drain_within`] got back (#1074).
#[derive(Debug)]
pub struct MediaFoundationDrain {
    pub frames: Vec<MediaFoundationEncodedFrame>,
    /// The encoder signalled `METransformDrainComplete` before the deadline.
    pub complete: bool,
    /// Frames submitted to the encoder that it never returned.
    pub abandoned_frames: usize,
}

impl MediaFoundationDrain {
    pub fn is_complete(&self) -> bool {
        self.complete && self.abandoned_frames == 0
    }
}

/// Whether a drain (D3D11 or CPU input) keeps waiting for owed frames before
/// it sends `COMMAND_DRAIN` (#1527).
fn pre_drain_wait_continues(owed_frames: usize, waited: Duration) -> bool {
    owed_frames > 0 && waited < PRE_DRAIN_OUTPUT_WAIT
}

/// [`pre_drain_wait_continues`] inside the drain's own deadline: the CPU
/// drain's wait for owed frames is part of its timeout, never added to it.
fn pre_drain_wait_within(
    owed_frames: usize,
    waited: Duration,
    now: Instant,
    deadline: Instant,
) -> bool {
    now < deadline && pre_drain_wait_continues(owed_frames, waited)
}

const EVENT_TIMEOUT: Duration = Duration::from_secs(3);
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// #1527: how long a drain first waits for the frames the transform already
/// accepted. A `COMMAND_DRAIN` sent while the NVIDIA H.264 MFT is still
/// encoding a frame blocks inside the transform for its own ~5 s (GTX 1650
/// SUPER: 2 of 11 such D3D11 drains, 0 of 49 with nothing owed), and the Stop
/// or the Clips → Record hand-over waits with it. The owed frame comes out
/// within 5 ms (18 of 18), so the bound only matters for a stuck encoder. The
/// CPU-input path blocks the same way (1 of 7 drains, 5007 ms), and there the
/// block outlasts FFmpeg's graceful stop, so the take ends as recovery media.
const PRE_DRAIN_OUTPUT_WAIT: Duration = Duration::from_millis(100);
/// Drain messages slower than this are logged, so a field log names the stall.
const SLOW_DRAIN_MESSAGES: Duration = Duration::from_millis(500);
const D3D11_INPUT_SURFACE_COUNT: usize = 4;
const TRACKED_SAMPLE_CALLBACK_QUEUE_MULTIPLIER: usize = 4;
const TRACKED_SAMPLE_GENERATION_KEY: GUID = GUID::from_u128(0xc243c261_ba33_46fd_b45f_3b03013c26d1);
const TRACKED_SAMPLE_ROLE_KEY: GUID = GUID::from_u128(0x1d73f584_e106_457a_b3f6_b237f8770db4);
const TRACKED_SAMPLE_LEASE_KEY: GUID = GUID::from_u128(0x066587c6_6714_4d93_882e_87c573b2ae63);

#[windows::core::implement(IMFAsyncCallback)]
struct TrackedSampleReleaseCallback {
    sender: SyncSender<WindowsD3d11EncoderReleaseCallback>,
    decode_failures: Arc<AtomicU64>,
    queue_failures: Arc<AtomicU64>,
    /// Wakes the encoder's thread to hand the lease on.
    wake: Option<EncoderWake>,
}

#[allow(non_snake_case)]
impl IMFAsyncCallback_Impl for TrackedSampleReleaseCallback_Impl {
    fn GetParameters(&self, _flags: *mut u32, _queue: *mut u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        let decoded = (|| {
            let result = result.as_ref()?;
            let state = unsafe { result.GetState().ok()? };
            let attributes: IMFAttributes = state.cast().ok()?;
            let generation = unsafe { attributes.GetUINT64(&TRACKED_SAMPLE_GENERATION_KEY).ok()? };
            let role_value = unsafe { attributes.GetUINT64(&TRACKED_SAMPLE_ROLE_KEY).ok()? };
            let role = match role_value {
                1 => WindowsD3d11EncoderRole::Record,
                2 => WindowsD3d11EncoderRole::Stream,
                _ => return None,
            };
            let lease_id = unsafe { attributes.GetUINT64(&TRACKED_SAMPLE_LEASE_KEY).ok()? };
            Some(WindowsD3d11EncoderReleaseCallback {
                generation,
                role,
                lease_id,
            })
        })();
        let Some(callback) = decoded else {
            self.decode_failures.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        };
        match self.sender.try_send(callback) {
            Ok(()) => {
                if let Some(wake) = &self.wake {
                    wake();
                }
            }
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.queue_failures.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaFoundationInputSubtype {
    I420,
    Nv12,
}

impl MediaFoundationInputSubtype {
    pub const fn label(self) -> &'static str {
        match self {
            Self::I420 => "I420",
            Self::Nv12 => "NV12",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MediaFoundationEncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub low_latency: bool,
    /// How CPU frames reach the MFT; ignored when a source texture is given.
    pub input_topology: MediaFoundationInputTopology,
}

impl MediaFoundationEncoderConfig {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.width > 0
                && self.height > 0
                && self.width.is_multiple_of(2)
                && self.height.is_multiple_of(2),
            "Media Foundation H.264 requires non-zero even dimensions, got {}x{}",
            self.width,
            self.height
        );
        ensure!(self.fps > 0, "Media Foundation H.264 FPS must be positive");
        ensure!(
            self.bitrate_kbps > 0,
            "Media Foundation H.264 bitrate must be positive"
        );
        Ok(())
    }

    pub fn profile_label(&self) -> String {
        let topology = match self.input_topology {
            MediaFoundationInputTopology::Auto => "",
            MediaFoundationInputTopology::SystemMemory => " system-memory",
        };
        format!(
            "{}x{}@{} {}kbps{topology}",
            self.width, self.height, self.fps, self.bitrate_kbps
        )
    }

    fn i420_len(&self) -> Result<usize> {
        let pixels = u64::from(self.width)
            .checked_mul(u64::from(self.height))
            .context("Media Foundation I420 frame size overflowed")?;
        usize::try_from(pixels + pixels / 2)
            .context("Media Foundation I420 frame size does not fit memory")
    }
}

#[derive(Debug, Clone)]
pub struct MediaFoundationEncodedFrame {
    #[allow(dead_code)] // part of the encoded-frame record; callers read pts and bytes
    pub frame_index: u64,
    pub pts_100ns: i64,
    #[allow(dead_code)] // part of the encoded-frame record; callers read pts and bytes
    pub duration_100ns: i64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct MediaFoundationProbe {
    pub encoder_identity: String,
    pub input_subtype: MediaFoundationInputSubtype,
    pub frames: Vec<MediaFoundationEncodedFrame>,
    // Bitrate the probe actually validated. On Intel iGPU MFTs that reject the
    // requested bitrate with E_UNEXPECTED, this is the fallback bitrate the
    // ladder settled on; sessions must encode at THIS bitrate or the same MFT
    // will reject the config mid-session where there is no clean retry.
    pub effective_bitrate_kbps: u32,
    /// Input topology the probe validated (plan 065, B2); the session encoder
    /// must be built with the same one for the same reason as the bitrate.
    pub input_topology: MediaFoundationInputTopology,
    /// A better topology was only too slow to answer, so this pass is worth
    /// asking again about.
    pub passed_after_slow_topology: bool,
}

pub struct MediaFoundationH264Encoder {
    config: MediaFoundationEncoderConfig,
    activation: ManuallyDrop<IMFActivate>,
    transform: ManuallyDrop<IMFTransform>,
    events: ManuallyDrop<IMFMediaEventGenerator>,
    identity: String,
    input_subtype: MediaFoundationInputSubtype,
    sequence_header: Vec<u8>,
    submitted_pts: VecDeque<i64>,
    key_frames: KeyFrameLimit,
    submitted_surface_slots: VecDeque<Option<SubmittedSurfaceSlot>>,
    d3d11_input: Option<D3D11SurfaceInput>,
    d3d11_cpu_upload: Option<D3D11CpuUploadInput>,
    last_output_pts: Option<i64>,
    input_credits: usize,
    saw_first_idr: bool,
    /// Bounded wait for `METransformNeedInput` once the MFT has granted its
    /// first credit. The bridge writer caps this at two frame intervals so a
    /// stalled MFT skips one frame (counted) instead of freezing the CFR
    /// schedule for the full [`EVENT_TIMEOUT`]; every other caller keeps the
    /// 3 s hard failure.
    input_credit_timeout: Duration,
    /// Cold start always gets the full [`EVENT_TIMEOUT`]; the cap applies only
    /// after the MFT has proven it issues credits at all.
    saw_first_input_credit: bool,
    /// True for the session's recording leg: submissions and input-credit
    /// waits feed [`RECORDING_FRAME_ACCOUNTING`].
    accounts_session_frames: bool,
    input_credit_timeouts: u64,
    /// #1075: once the user pressed Stop, no credit or surface wait may run
    /// past this instant; a frame that would have to wait longer is skipped.
    wait_deadline: Option<Instant>,
    /// Consecutive `MF_E_TRANSFORM_STREAM_CHANGE` answers since the last frame.
    stream_changes: StreamChangeBudget,
    /// Start-step stamps for the bridge's start timeline (#1267), handed out
    /// by [`Self::take_startup_steps`].
    startup_steps: MediaFoundationStartupSteps,
    drained: bool,
    mf_started: bool,
    com_started: bool,
}

/// An unused [`MediaFoundationH264Encoder`] between two threads: built and
/// configured on one, adopted by another with
/// [`MediaFoundationThreadHandoff::adopt_on_current_thread`].
pub struct MediaFoundationThreadHandoff {
    encoder: MediaFoundationH264Encoder,
}

// SAFETY: the encoder's `!Send` marker guards its per-thread COM reference,
// which `into_thread_handoff` already returned. What travels are free-threaded
// MTA objects (the async MFT, its activation and event generator; the process
// holds the MTA for its lifetime, see windows_com_lifetime.rs) and D3D11
// objects, none of them in use: an encoder that took a frame is refused the
// hand-off, and only one thread holds the wrapper. `RetiredTransform` moves
// the same objects to the reaper thread on the same argument.
unsafe impl Send for MediaFoundationThreadHandoff {}

impl MediaFoundationThreadHandoff {
    /// Joins the MTA on the calling thread and gives it the encoder, whose
    /// drop then leaves the MTA here. Refused (and the encoder dropped,
    /// balanced) when its upload device was removed while it waited.
    pub fn adopt_on_current_thread(self) -> Result<MediaFoundationH264Encoder> {
        let mut encoder = self.encoder;
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_err() {
            // The encoder holds no COM reference of this thread; dropping it
            // here releases its interfaces and its MFStartup reference only.
            bail!(
                "standby encoder adoption could not join the MTA: HRESULT=0x{:08X}",
                hr.0 as u32
            );
        }
        encoder.com_started = true;
        ensure!(
            !encoder.input_device_removed(),
            "standby encoder's D3D11 upload device was removed while it waited"
        );
        // Its construction stamps are from the idle period, not this start.
        encoder.startup_steps.steps.clear();
        Ok(encoder)
    }
}

/// Steps of an encoder's start that the bridge folds into the session's start
/// timeline (#1267). Telemetry only: stamping never changes behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaFoundationStartupStep {
    /// COM and `MFStartup` are up on the encoder thread.
    RuntimeStarted,
    /// `MFTEnumEx` returned the hardware H.264 activations.
    Enumerated,
    /// `ActivateObject` created the MFT that this encoder kept.
    Activated,
    /// The D3D11 input device and surfaces exist (absent for system memory).
    InputSetup,
    /// Output and input types, codec settings and begin-streaming are done.
    Configured,
    /// The first `ProcessInput` was accepted.
    FirstInput,
    /// The MFT asked for its output type again before its first frame.
    OutputRenegotiated,
    /// `ProcessOutput` returned the first access unit.
    FirstOutput,
}

/// Construction steps keep the LAST stamp (a rejected activation is retried
/// on the next one, so the kept MFT's time is what counts); the per-frame
/// steps keep the first, and stop once the first access unit is out so the
/// steady state pays one branch per frame.
#[derive(Debug, Default)]
struct MediaFoundationStartupSteps {
    steps: Vec<(MediaFoundationStartupStep, Instant)>,
    closed: bool,
}

impl MediaFoundationStartupSteps {
    fn restamp(&mut self, step: MediaFoundationStartupStep) {
        self.steps.retain(|(existing, _)| *existing != step);
        self.steps.push((step, Instant::now()));
    }

    fn stamp_once(&mut self, step: MediaFoundationStartupStep) {
        if self.closed || self.steps.iter().any(|(existing, _)| *existing == step) {
            return;
        }
        self.steps.push((step, Instant::now()));
        self.closed = step == MediaFoundationStartupStep::FirstOutput;
    }

    fn take(&mut self) -> Vec<(MediaFoundationStartupStep, Instant)> {
        std::mem::take(&mut self.steps)
    }
}

struct D3D11SurfaceSlot {
    texture: ID3D11Texture2D,
    output_view: ID3D11VideoProcessorOutputView,
}

#[derive(Clone, Copy)]
enum SubmittedSurfaceSlot {
    Direct(usize),
    CpuUpload(usize),
}

/// How a CPU frame reaches an encoder surface, which the CPU cannot write.
enum Nv12Upload {
    /// A CPU-writable copy of the surface: the frame is written straight into
    /// it and the GPU copies it over.
    Mapped(ID3D11Texture2D),
    /// For a driver that refuses the above: the frame is written into memory
    /// and the driver copies it once more, on this thread.
    Memory(Vec<u8>),
}

struct D3D11CpuUploadSlot {
    texture: ID3D11Texture2D,
    upload: Nv12Upload,
    in_use: bool,
}

struct D3D11CpuUploadInput {
    immediate_context: ID3D11DeviceContext,
    device_manager: IMFDXGIDeviceManager,
    width: u32,
    height: u32,
    surfaces: Vec<D3D11CpuUploadSlot>,
    actual_video_support: bool,
    actual_multithread_protected: bool,
}

struct D3D11SurfaceInput {
    device: ID3D11Device,
    immediate_context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    device_manager: IMFDXGIDeviceManager,
    processor_enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    fps: u32,
    /// B9: a source resize mid-take swaps in surfaces for the new processor
    /// while the ones still encoding finish under their own index.
    surfaces: RetiringSlots<D3D11SurfaceSlot>,
    camera_overlay: Option<D3D11CameraOverlayTexture>,
}

struct D3D11CameraOverlayTexture {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
    sequence: u64,
}

pub struct D3D11BgraOverlay<'a> {
    pub bytes: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub sequence: u64,
    pub destination: crate::scene_geometry::PixelRect,
}

#[derive(Clone, Copy)]
struct D3D11ProcessorConfig {
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    fps: u32,
}

#[derive(Debug, Default)]
pub(crate) struct MediaFoundationD3d11EncoderProgress {
    pub(crate) encoded_frames: Vec<MediaFoundationEncodedFrame>,
    pub(crate) released_leases: Vec<WindowsD3d11EncoderLeaseRelease>,
    /// #1042: what this call spent inside the transform, so the media thread
    /// can tell a blocking `ProcessInput`/`ProcessOutput` from its own work.
    pub(crate) call_timings: MediaFoundationD3d11CallTimings,
}

/// Wall time inside the transform's own calls during one encoder call
/// (#1042). `None`/zero when the call made no such transform call.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
///
/// Compact on purpose: it rides in every submission failure, which must stay
/// small (`clippy::result_large_err`). Microseconds saturate at about 71 min.
pub(crate) struct MediaFoundationD3d11CallTimings {
    pub(crate) process_input_micros: Option<u32>,
    pub(crate) process_output_max_micros: u32,
    /// The longest the transform held one of the inputs it released during
    /// this call (successful `ProcessInput` to its tracked-sample release).
    pub(crate) input_hold_max_micros: u32,
    pub(crate) process_output_calls: u16,
    pub(crate) input_releases: u16,
}

impl MediaFoundationD3d11CallTimings {
    fn observe_process_output(&mut self, micros: u32) {
        self.process_output_calls = self.process_output_calls.saturating_add(1);
        self.process_output_max_micros = self.process_output_max_micros.max(micros);
    }
}

fn elapsed_micros(started_at: Instant) -> u32 {
    u32::try_from(started_at.elapsed().as_micros()).unwrap_or(u32::MAX)
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MediaFoundationD3d11EncoderDiagnostics {
    pub(crate) adapter_luid: u64,
    pub(crate) d3d11_aware: bool,
    pub(crate) dxgi_manager_bound: bool,
    #[allow(dead_code)] // snapshotted with the rest; no status surface reports it yet
    pub(crate) callback_decode_failures: u64,
    #[allow(dead_code)] // snapshotted with the rest; no status surface reports it yet
    pub(crate) callback_queue_failures: u64,
    pub(crate) ownership: WindowsD3d11EncoderDiagnostics,
}

#[derive(Debug)]
pub(crate) struct MediaFoundationD3d11SubmissionFailure {
    pub(crate) release: WindowsD3d11EncoderLeaseRelease,
    pub(crate) progress: MediaFoundationD3d11EncoderProgress,
    pub(crate) kind: MediaFoundationD3d11SubmissionFailureKind,
    error: anyhow::Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaFoundationD3d11SubmissionFailureKind {
    Backpressure,
    Rejected,
}

impl MediaFoundationD3d11SubmissionFailure {
    fn new(
        metadata: WindowsD3d11EncoderSubmissionMetadata,
        progress: MediaFoundationD3d11EncoderProgress,
        error: anyhow::Error,
    ) -> Self {
        Self {
            release: lease_release(metadata),
            progress,
            kind: MediaFoundationD3d11SubmissionFailureKind::Rejected,
            error,
        }
    }

    fn from_contract(
        metadata: WindowsD3d11EncoderSubmissionMetadata,
        progress: MediaFoundationD3d11EncoderProgress,
        error: crate::windows_d3d11_encoder_contract::WindowsD3d11EncoderContractError,
    ) -> Self {
        let kind = if matches!(
            error.code,
            WindowsD3d11EncoderContractErrorCode::NoInputCredit
                | WindowsD3d11EncoderContractErrorCode::Backpressure
        ) {
            MediaFoundationD3d11SubmissionFailureKind::Backpressure
        } else {
            MediaFoundationD3d11SubmissionFailureKind::Rejected
        };
        Self {
            release: lease_release(metadata),
            progress,
            kind,
            error: anyhow!("Media Foundation D3D11 submission reservation: {error}"),
        }
    }

    fn with_release(
        release: WindowsD3d11EncoderLeaseRelease,
        progress: MediaFoundationD3d11EncoderProgress,
        error: anyhow::Error,
    ) -> Self {
        Self {
            release,
            progress,
            kind: MediaFoundationD3d11SubmissionFailureKind::Rejected,
            error,
        }
    }
}

impl fmt::Display for MediaFoundationD3d11SubmissionFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.error)
    }
}

impl std::error::Error for MediaFoundationD3d11SubmissionFailure {}

/// Dedicated NV12 DXGI-surface encoder. This is intentionally separate from
/// `MediaFoundationH264Encoder`: a surface lease can never enter the I420 byte
/// API, and successful `ProcessInput` transfers recycling authority solely to
/// the tracked-sample release callback.
#[allow(dead_code)]
pub(crate) struct MediaFoundationD3d11H264Encoder {
    config: MediaFoundationEncoderConfig,
    activation: ManuallyDrop<IMFActivate>,
    transform: ManuallyDrop<IMFTransform>,
    events: ManuallyDrop<IMFMediaEventGenerator>,
    event_watch: ManuallyDrop<EventWatch>,
    device_manager: ManuallyDrop<IMFDXGIDeviceManager>,
    authority_device: ManuallyDrop<IUnknown>,
    release_callback: ManuallyDrop<IMFAsyncCallback>,
    release_receiver: Receiver<WindowsD3d11EncoderReleaseCallback>,
    callback_decode_failures: Arc<AtomicU64>,
    callback_queue_failures: Arc<AtomicU64>,
    identity: String,
    adapter_luid: u64,
    ownership: WindowsD3d11EncoderOwnershipState,
    sequence_header: Vec<u8>,
    submitted_pts: VecDeque<i64>,
    key_frames: KeyFrameLimit,
    /// #1042: when each in-flight lease's `ProcessInput` succeeded.
    input_submitted_at: BTreeMap<u64, Instant>,
    last_output_pts: Option<i64>,
    started_at: Instant,
    /// Consecutive `MF_E_TRANSFORM_STREAM_CHANGE` answers since the last frame.
    stream_changes: StreamChangeBudget,
    drained: bool,
    mf_started: bool,
    com_started: bool,
    _thread_affinity: PhantomData<Rc<()>>,
}

impl MediaFoundationH264Encoder {
    /// Creates and configures the highest-merit hardware H.264 MFT. Call this
    /// only from the dedicated encoder thread that will own the session.
    pub fn new(config: MediaFoundationEncoderConfig) -> Result<Self> {
        Self::new_with_optional_d3d11_texture(config, None, None)
    }

    /// Creates a hardware H.264 MFT configured to accept NV12 surfaces owned by
    /// the D3D11 device that produced `source_texture`.
    pub fn new_with_d3d11_texture(
        config: MediaFoundationEncoderConfig,
        source_texture: &RetainedD3D11Texture,
    ) -> Result<Self> {
        Self::new_with_optional_d3d11_texture(config, Some(source_texture), None)
    }

    fn new_with_optional_d3d11_texture(
        config: MediaFoundationEncoderConfig,
        source_texture: Option<&RetainedD3D11Texture>,
        diagnostic: Option<&crate::windows_mf_probe::ProbeAttempt>,
    ) -> Result<Self> {
        config.validate()?;
        let profile = config.profile_label();
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.is_err() {
                return Err(stage_error(
                    "com-initialize",
                    hr,
                    "<not-enumerated>",
                    None,
                    &profile,
                ));
            }
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(stage_windows_error(
                    "mf-startup",
                    &error,
                    "<not-enumerated>",
                    None,
                    &profile,
                ));
            }
        }
        let runtime_started_at = Instant::now();

        let mut result =
            Self::create_after_startup(config.clone(), source_texture, true, true, diagnostic);
        match result.as_mut() {
            Ok(encoder) => encoder.startup_steps.steps.insert(
                0,
                (
                    MediaFoundationStartupStep::RuntimeStarted,
                    runtime_started_at,
                ),
            ),
            Err(_) => unsafe {
                let _ = MFShutdown();
                CoUninitialize();
            },
        }
        result
    }

    fn create_after_startup(
        config: MediaFoundationEncoderConfig,
        source_texture: Option<&RetainedD3D11Texture>,
        com_started: bool,
        mf_started: bool,
        diagnostic: Option<&crate::windows_mf_probe::ProbeAttempt>,
    ) -> Result<Self> {
        let activate = || {
            Self::activate_after_startup(
                config.clone(),
                source_texture,
                com_started,
                mf_started,
                diagnostic,
            )
        };
        activate().or_else(|error| {
            if retry_after_encoder_session_exhaustion(&error.to_string(), &config.profile_label()) {
                activate()
            } else {
                Err(error)
            }
        })
    }

    fn activate_after_startup(
        config: MediaFoundationEncoderConfig,
        source_texture: Option<&RetainedD3D11Texture>,
        com_started: bool,
        mf_started: bool,
        diagnostic: Option<&crate::windows_mf_probe::ProbeAttempt>,
    ) -> Result<Self> {
        let profile = config.profile_label();
        let activations = enumerate_hardware_h264_activations(&profile)?;
        let mut startup_steps = MediaFoundationStartupSteps::default();
        startup_steps.restamp(MediaFoundationStartupStep::Enumerated);
        let mut failures = Vec::new();
        for (activation_index, activation) in activations.into_iter().enumerate() {
            if diagnostic.is_some_and(|attempt| {
                attempt
                    .encoder
                    .as_ref()
                    .is_none_or(|encoder| encoder.index != activation_index)
            }) {
                continue;
            }
            let identity = activation_name(&activation)
                .unwrap_or_else(|_| "<unnamed hardware H.264 MFT>".to_string());
            if let Some(expected) = diagnostic.and_then(|attempt| attempt.encoder.as_ref()) {
                ensure!(
                    identity == expected.name,
                    "Diagnostic encoder inventory changed before activation"
                );
            }
            let adapter_luid = activation_adapter_luid(&activation).map_err(|error| {
                anyhow!(
                    "Media Foundation probe stage=activation-adapter encoder={identity:?} input=<unset> profile={profile}: {error}"
                )
            })?;
            if let Some(expected) = diagnostic.and_then(|attempt| attempt.encoder.as_ref()) {
                ensure!(
                    adapter_luid.map(|luid| format!("{luid:016x}")) == expected.adapter_luid,
                    "Diagnostic encoder adapter changed before activation"
                );
            }
            match unsafe { activation.ActivateObject::<IMFTransform>() } {
                Ok(transform) => {
                    startup_steps.restamp(MediaFoundationStartupStep::Activated);
                    match Self::configure_transform(
                        config.clone(),
                        activation,
                        transform,
                        identity.clone(),
                        adapter_luid,
                        source_texture,
                        com_started,
                        mf_started,
                        diagnostic,
                        &mut startup_steps,
                    ) {
                        Ok(encoder) => return Ok(encoder),
                        Err(error) => failures.push(error.to_string()),
                    }
                }
                Err(error) => failures.push(
                    stage_windows_error("activate", &error, &identity, None, &profile).to_string(),
                ),
            }
        }
        bail!(
            "Media Foundation hardware H.264 probe rejected every activation for {profile}: {}",
            failures.join(" | ")
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn configure_transform(
        config: MediaFoundationEncoderConfig,
        activation: IMFActivate,
        transform: IMFTransform,
        identity: String,
        adapter_luid: Option<u64>,
        source_texture: Option<&RetainedD3D11Texture>,
        com_started: bool,
        mf_started: bool,
        diagnostic: Option<&crate::windows_mf_probe::ProbeAttempt>,
        startup_steps: &mut MediaFoundationStartupSteps,
    ) -> Result<Self> {
        let profile = config.profile_label();
        let attributes = unsafe {
            transform.GetAttributes().map_err(|error| {
                stage_windows_error(
                    "get-transform-attributes",
                    &error,
                    &identity,
                    None,
                    &profile,
                )
            })?
        };
        let asynchronous = unsafe { attributes.GetUINT32(&MF_TRANSFORM_ASYNC) }.unwrap_or(0);
        ensure!(
            asynchronous != 0,
            "Media Foundation probe stage=async-contract encoder={identity:?} input=<unset> profile={profile}: hardware activation did not advertise an asynchronous MFT"
        );
        let d3d11_aware = unsafe { attributes.GetUINT32(&MF_SA_D3D11_AWARE) }.unwrap_or(0);
        if source_texture.is_some() {
            ensure!(
                d3d11_aware != 0,
                "Media Foundation probe stage=d3d11-awareness encoder={identity:?} input=NV12-D3D11 profile={profile}: hardware activation did not advertise MF_SA_D3D11_AWARE"
            );
        }
        unsafe {
            attributes
                .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                .map_err(|error| {
                    stage_windows_error("async-unlock", &error, &identity, None, &profile)
                })?;
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, u32::from(config.low_latency));
        }

        let d3d11_input = source_texture
            .map(|source_texture| {
                D3D11SurfaceInput::new(&config, source_texture).map_err(|error| {
                    anyhow!(
                        "Media Foundation probe stage=d3d11-input-setup encoder={identity:?} input=NV12-D3D11 profile={profile}: {error}"
                    )
                })
            })
            .transpose()?;
        let d3d11_cpu_upload = if source_texture.is_none()
            && d3d11_aware != 0
            && config.input_topology == MediaFoundationInputTopology::Auto
        {
            Some(
                D3D11CpuUploadInput::new(&config, adapter_luid, diagnostic.map(|attempt| &attempt.case)).map_err(|error| {
                anyhow!(
                    "Media Foundation probe stage=d3d11-cpu-upload-setup encoder={identity:?} input=NV12-D3D11 profile={profile}: {error}"
                )
                })?,
            )
        } else {
            None
        };
        if d3d11_input.is_some() || d3d11_cpu_upload.is_some() {
            startup_steps.restamp(MediaFoundationStartupStep::InputSetup);
        }
        if let Some(attempt) = diagnostic {
            ensure!(
                d3d11_cpu_upload.is_some() == attempt.case.d3d11_upload,
                "Diagnostic topology unavailable; implicit topology fallback refused"
            );
        }
        let device_manager = d3d11_input
            .as_ref()
            .map(|input| &input.device_manager)
            .or_else(|| d3d11_cpu_upload.as_ref().map(|input| &input.device_manager));
        if let Some(device_manager) = device_manager {
            let manager: IUnknown = device_manager.cast().map_err(|error| {
                stage_windows_error(
                    "d3d-manager-interface",
                    &error,
                    &identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                    &profile,
                )
            })?;
            unsafe {
                transform
                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                    .map_err(|error| {
                        stage_windows_error(
                            "set-d3d-manager",
                            &error,
                            &identity,
                            Some(MediaFoundationInputSubtype::Nv12),
                            &profile,
                        )
                    })?;
            }
        }

        let output_type = create_video_type(
            &config,
            MFVideoFormat_H264,
            Some(eAVEncH264VProfile_High.0 as u32),
        )
        .map_err(|error| anyhow!("Media Foundation output type for {profile}: {error}"))?;
        unsafe {
            transform
                .SetOutputType(0, &output_type, 0)
                .map_err(|error| {
                    stage_windows_error("set-output-type", &error, &identity, None, &profile)
                })?;
        }

        let mut selected = None;
        let mut input_failures = Vec::new();
        let input_candidates: &[(MediaFoundationInputSubtype, windows::core::GUID)] =
            if diagnostic.is_some_and(|attempt| attempt.case.subtype == "I420") {
                &[(MediaFoundationInputSubtype::I420, MFVideoFormat_I420)]
            } else if diagnostic.is_some() || d3d11_input.is_some() {
                &[(MediaFoundationInputSubtype::Nv12, MFVideoFormat_NV12)]
            } else {
                &[
                    (MediaFoundationInputSubtype::I420, MFVideoFormat_I420),
                    (MediaFoundationInputSubtype::Nv12, MFVideoFormat_NV12),
                ]
            };
        for &(subtype, guid) in input_candidates {
            let input_type = create_video_type(&config, guid, None)?;
            match unsafe { transform.SetInputType(0, &input_type, 0) } {
                Ok(()) => {
                    selected = Some(subtype);
                    break;
                }
                Err(error) => input_failures.push(format!(
                    "{} HRESULT=0x{:08X}",
                    subtype.label(),
                    error.code().0 as u32
                )),
            }
        }
        let input_subtype = selected.with_context(|| {
            format!(
                "Media Foundation probe stage=set-input-type encoder={identity:?} input=I420/NV12 profile={profile}: {}",
                input_failures.join(", ")
            )
        })?;
        configure_codec_api(&transform, &config, &identity, input_subtype)?;
        let events: IMFMediaEventGenerator = transform.cast().map_err(|error| {
            stage_windows_error(
                "event-generator",
                &error,
                &identity,
                Some(input_subtype),
                &profile,
            )
        })?;
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "begin-streaming",
                        &error,
                        &identity,
                        Some(input_subtype),
                        &profile,
                    )
                })?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "start-stream",
                        &error,
                        &identity,
                        Some(input_subtype),
                        &profile,
                    )
                })?;
        }
        let sequence_header = media_type_sequence_header(&output_type).unwrap_or_default();
        let key_frames = KeyFrameLimit::new(key_frame_every_frames(&config));
        startup_steps.restamp(MediaFoundationStartupStep::Configured);
        Ok(Self {
            config,
            activation: ManuallyDrop::new(activation),
            transform: ManuallyDrop::new(transform),
            events: ManuallyDrop::new(events),
            identity,
            input_subtype,
            sequence_header,
            submitted_pts: VecDeque::new(),
            key_frames,
            submitted_surface_slots: VecDeque::new(),
            d3d11_input,
            d3d11_cpu_upload,
            last_output_pts: None,
            input_credits: 0,
            saw_first_idr: false,
            input_credit_timeout: EVENT_TIMEOUT,
            saw_first_input_credit: false,
            accounts_session_frames: false,
            input_credit_timeouts: 0,
            wait_deadline: None,
            stream_changes: StreamChangeBudget::default(),
            startup_steps: std::mem::take(startup_steps),
            drained: false,
            mf_started,
            com_started,
        })
    }

    /// Bridge writer thread posture: cap steady-state input-credit waits at
    /// `input_credit_timeout` (skip-and-count instead of a 3 s stall) and,
    /// for the recording leg, feed the session frame accounting.
    pub fn configure_for_bridge_writer(
        &mut self,
        input_credit_timeout: Duration,
        accounts_session_frames: bool,
    ) {
        self.input_credit_timeout = input_credit_timeout.min(EVENT_TIMEOUT);
        self.accounts_session_frames = accounts_session_frames;
    }

    /// #1075: the writer keeps encoding the ticks it owes after the user's
    /// Stop, but NVIDIA's MFT often stalls right at Stop, and a 3 s credit or
    /// surface wait then outlasts Stop's TERM fallback. From now on every wait
    /// ends by `deadline` and a frame that cannot get its credit or surface by
    /// then is skipped, never failed.
    pub fn bound_waits_until(&mut self, deadline: Instant) {
        self.wait_deadline = Some(deadline);
    }

    fn bounded_wait(&self, timeout: Duration) -> Duration {
        bounded_wait_timeout(self.wait_deadline, timeout, Instant::now())
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    pub const fn input_subtype(&self) -> MediaFoundationInputSubtype {
        self.input_subtype
    }

    pub fn pending_frame_count(&self) -> usize {
        self.submitted_pts.len()
    }

    /// Frames `encode_frame` returned `Ok` for without submitting, because
    /// the MFT granted no input credit in time. A caller that must know its
    /// frame went in (the ISO Stop drain, #1631) compares this across the call.
    pub const fn input_credit_timeouts(&self) -> u64 {
        self.input_credit_timeouts
    }

    pub fn encode_frame(
        &mut self,
        i420: &[u8],
        frame_index: u64,
    ) -> Result<Vec<MediaFoundationEncodedFrame>> {
        ensure!(
            !self.drained,
            "Media Foundation encoder {} was already drained",
            self.identity
        );
        ensure!(
            i420.len() == self.config.i420_len()?,
            "Media Foundation encoder {} expected {} I420 bytes, got {}",
            self.identity,
            self.config.i420_len()?,
            i420.len()
        );
        let (mut output, credit) = self.acquire_input_credit_for_frame()?;
        if !credit {
            return Ok(output);
        }
        let use_d3d11_cpu_upload = self.input_subtype == MediaFoundationInputSubtype::Nv12
            && self.d3d11_cpu_upload.is_some();
        if use_d3d11_cpu_upload {
            let (surface_output, surface) =
                self.wait_for_d3d11_cpu_upload_surface(self.bounded_wait(EVENT_TIMEOUT))?;
            output.extend(surface_output);
            if !surface {
                return Ok(output);
            }
        }
        let pts = scheduled_time_100ns(frame_index, self.config.fps)?;
        let duration = scheduled_duration_100ns(frame_index, self.config.fps)?;
        let (sample, submitted_surface_slot) = if use_d3d11_cpu_upload {
            let (sample, surface_slot) = self
                .d3d11_cpu_upload
                .as_mut()
                .context("D3D11 CPU upload input disappeared while encoding")?
                .create_sample(i420, pts, duration)
                .map_err(|error| {
                    anyhow!(
                        "Media Foundation probe stage=create-d3d11-cpu-upload-sample encoder={:?} input=NV12-D3D11 profile={}: {error}",
                        self.identity,
                        self.config.profile_label()
                    )
                })?;
            (sample, Some(SubmittedSurfaceSlot::CpuUpload(surface_slot)))
        } else {
            (
                create_input_sample(
                    i420,
                    self.input_subtype,
                    self.config.width,
                    self.config.height,
                    pts,
                    duration,
                )
                .map_err(|error| {
                    anyhow!(
                        "Media Foundation probe stage=create-input-sample encoder={:?} input={} profile={}: {error}",
                        self.identity,
                        self.input_subtype.label(),
                        self.config.profile_label()
                    )
                })?,
                None,
            )
        };
        let key_frame = key_frame_if_due(&self.transform, &self.key_frames, pts, &self.identity);
        if let Err(error) = unsafe { self.transform.ProcessInput(0, &sample, 0) } {
            if let Some(SubmittedSurfaceSlot::CpuUpload(surface_slot)) = submitted_surface_slot
                && let Some(d3d11_cpu_upload) = self.d3d11_cpu_upload.as_mut()
            {
                d3d11_cpu_upload.release_surface(surface_slot);
            }
            return Err(stage_windows_error(
                "process-input",
                &error,
                &self.identity,
                Some(self.input_subtype),
                &self.config.profile_label(),
            ));
        }
        self.submitted_pts.push_back(pts);
        self.key_frames.submitted(pts, key_frame);
        self.submitted_surface_slots
            .push_back(submitted_surface_slot);
        self.input_credits = self.input_credits.saturating_sub(1);
        self.record_submitted_frame();
        output.extend(self.collect_available_events()?);
        Ok(output)
    }

    pub fn encode_d3d11_texture_with_overlay(
        &mut self,
        source_texture: &RetainedD3D11Texture,
        overlay: Option<&D3D11BgraOverlay<'_>>,
        frame_index: u64,
    ) -> Result<Vec<MediaFoundationEncodedFrame>> {
        ensure!(
            !self.drained,
            "Media Foundation encoder {} was already drained",
            self.identity
        );
        ensure!(
            self.d3d11_input.is_some(),
            "Media Foundation encoder {} was not configured for D3D11 texture input",
            self.identity
        );
        let (mut output, credit) = self.acquire_input_credit_for_frame()?;
        if !credit {
            return Ok(output);
        }
        let (surface_output, surface) =
            self.wait_for_d3d11_surface(self.bounded_wait(EVENT_TIMEOUT))?;
        output.extend(surface_output);
        if !surface {
            return Ok(output);
        }
        let pts = scheduled_time_100ns(frame_index, self.config.fps)?;
        let duration = scheduled_duration_100ns(frame_index, self.config.fps)?;
        let (sample, surface_slot) = self
            .d3d11_input
            .as_mut()
            .context("D3D11 input disappeared while encoding")?
            .create_sample(source_texture, overlay, pts, duration)
            .map_err(|error| {
                anyhow!(
                    "Media Foundation probe stage=create-d3d11-input-sample encoder={:?} input=NV12-D3D11 profile={}: {error}",
                    self.identity,
                    self.config.profile_label()
                )
            })?;
        let key_frame = key_frame_if_due(&self.transform, &self.key_frames, pts, &self.identity);
        let process_result = unsafe { self.transform.ProcessInput(0, &sample, 0) };
        if let Err(error) = process_result {
            if let Some(d3d11_input) = self.d3d11_input.as_mut() {
                d3d11_input.release_surface(surface_slot);
            }
            return Err(stage_windows_error(
                "process-d3d11-input",
                &error,
                &self.identity,
                Some(MediaFoundationInputSubtype::Nv12),
                &self.config.profile_label(),
            ));
        }
        self.submitted_pts.push_back(pts);
        self.key_frames.submitted(pts, key_frame);
        self.submitted_surface_slots
            .push_back(Some(SubmittedSurfaceSlot::Direct(surface_slot)));
        self.input_credits = self.input_credits.saturating_sub(1);
        self.record_submitted_frame();
        output.extend(self.collect_available_events()?);
        Ok(output)
    }

    /// Answers whatever events the MFT has queued without submitting a frame.
    /// The bridge calls this between ticks until its first access unit is out
    /// (#1267), so the first output is not held for the next frame tick.
    pub fn poll_output(&mut self) -> Result<Vec<MediaFoundationEncodedFrame>> {
        ensure!(
            !self.drained,
            "Media Foundation encoder {} was already drained",
            self.identity
        );
        self.collect_available_events()
    }

    /// Hands the start-step stamps gathered so far to the bridge (#1267):
    /// construction steps after `new`, the first input/output steps once the
    /// first access unit is out.
    pub fn take_startup_steps(&mut self) -> Vec<(MediaFoundationStartupStep, Instant)> {
        self.startup_steps.take()
    }

    /// Releases this thread's COM reference and wraps the encoder so another
    /// thread can adopt it (the standby encoder, see `windows_mf_standby`).
    ///
    /// Only an encoder that never took a frame may move: its MFT has begun
    /// streaming but holds no input, output or surface in flight. The
    /// encoder's `MFStartup` reference travels with it (Media Foundation
    /// counts per process), and its COM reference is returned here, on the
    /// thread that took it; the adopting thread takes its own. Neither can
    /// tear the apartment down: `windows_com_lifetime` holds the MTA and one
    /// `MFStartup` reference for the whole process.
    // The refused encoder comes back by value so the caller keeps using it.
    #[allow(clippy::result_large_err)]
    pub fn into_thread_handoff(
        mut self,
    ) -> std::result::Result<MediaFoundationThreadHandoff, Self> {
        if self.drained
            || !self.submitted_pts.is_empty()
            || self.last_output_pts.is_some()
            || self.input_credits > 0
        {
            return Err(self);
        }
        if self.com_started {
            unsafe { CoUninitialize() };
            self.com_started = false;
        }
        Ok(MediaFoundationThreadHandoff { encoder: self })
    }

    /// True when the D3D11 device this encoder uploads through was removed
    /// (driver reset, TDR, adapter change) since it was built.
    fn input_device_removed(&self) -> bool {
        let context = self
            .d3d11_cpu_upload
            .as_ref()
            .map(|input| &input.immediate_context)
            .or_else(|| {
                self.d3d11_input
                    .as_ref()
                    .map(|input| &input.immediate_context)
            });
        let Some(context) = context else {
            return false;
        };
        unsafe {
            context
                .GetDevice()
                .is_ok_and(|device| device.GetDeviceRemovedReason().is_err())
        }
    }

    fn record_submitted_frame(&mut self) {
        self.startup_steps
            .stamp_once(MediaFoundationStartupStep::FirstInput);
        if self.accounts_session_frames {
            RECORDING_FRAME_ACCOUNTING.record_mf_submitted_frame();
        }
    }

    /// Per-frame input credit with the writer posture applied: cold start and
    /// unconfigured callers wait the full [`EVENT_TIMEOUT`] and fail hard;
    /// a configured writer waits at most `input_credit_timeout` in steady
    /// state and returns `(output, false)` so the caller skips the frame.
    /// Output collected while waiting is always returned.
    fn acquire_input_credit_for_frame(
        &mut self,
    ) -> Result<(Vec<MediaFoundationEncodedFrame>, bool)> {
        let timeout = self.bounded_wait(if self.saw_first_input_credit {
            self.input_credit_timeout
        } else {
            EVENT_TIMEOUT
        });
        let wait_started_at = Instant::now();
        let (output, credit) = self.poll_input_credit(timeout)?;
        if self.accounts_session_frames {
            RECORDING_FRAME_ACCOUNTING.record_mf_input_credit_wait(wait_started_at.elapsed());
        }
        if credit {
            self.saw_first_input_credit = true;
            return Ok((output, true));
        }
        if timeout >= EVENT_TIMEOUT {
            return Err(self.input_credit_timeout_error(timeout));
        }
        self.input_credit_timeouts = self.input_credit_timeouts.saturating_add(1);
        if self.accounts_session_frames {
            RECORDING_FRAME_ACCOUNTING.record_mf_input_credit_timeout();
        }
        if self.input_credit_timeouts == 1 || self.input_credit_timeouts.is_multiple_of(300) {
            tracing::warn!(
                "Media Foundation encoder {} granted no input credit within {}ms; skipping the frame ({} skipped so far)",
                self.identity,
                timeout.as_millis(),
                self.input_credit_timeouts
            );
        }
        Ok((output, false))
    }

    fn input_credit_timeout_error(&self, timeout: Duration) -> anyhow::Error {
        anyhow!(
            "Media Foundation probe stage=need-input encoder={:?} input={} profile={}: no input credit within {}ms",
            self.identity,
            self.input_subtype.label(),
            self.config.profile_label(),
            timeout.as_millis()
        )
    }

    pub fn drain(&mut self, timeout: Duration) -> Result<Vec<MediaFoundationEncodedFrame>> {
        let drain = self.drain_within(timeout)?;
        // `stage=drain` means "too slow" and is asked again
        // (`windows_mf_rejections::is_slow_answer`); an encoder that finished
        // its drain and still lost frames is broken and has its own stage.
        ensure!(
            drain.complete,
            "Media Foundation probe stage=drain encoder={:?} input={} profile={}: bounded drain did not complete in {}ms (pending timestamps={})",
            self.identity,
            self.input_subtype.label(),
            self.config.profile_label(),
            timeout.as_millis(),
            drain.abandoned_frames
        );
        ensure!(
            drain.is_complete(),
            "Media Foundation probe stage=drain-lost-frames encoder={:?} input={} profile={}: the drain completed without {} submitted frame(s)",
            self.identity,
            self.input_subtype.label(),
            self.config.profile_label(),
            drain.abandoned_frames
        );
        Ok(drain.frames)
    }

    /// #1074: a drain bounded by `timeout` that reports what it got instead of
    /// failing. An async hardware MFT (NVIDIA's) can hold its last frame and
    /// never signal `METransformDrainComplete`; the caller then decides
    /// whether the frames it never returned are a failure. An incomplete
    /// drain leaves the encoder undrained, so `Drop` flushes them away.
    pub fn drain_within(&mut self, timeout: Duration) -> Result<MediaFoundationDrain> {
        self.drain_within_until(timeout, |_, deadline| deadline)
    }

    /// [`Self::drain_within`], but `deadline_now(now, deadline)` runs on every
    /// poll and may pull the deadline in while the drain waits (#1074: a Stop
    /// that arrives mid-drain).
    pub fn drain_within_until(
        &mut self,
        timeout: Duration,
        mut deadline_now: impl FnMut(Instant, Instant) -> Instant,
    ) -> Result<MediaFoundationDrain> {
        if self.drained {
            return Ok(MediaFoundationDrain {
                frames: Vec::new(),
                complete: true,
                abandoned_frames: 0,
            });
        }
        // #1527: hand back every frame the transform already accepted before
        // asking it to drain. A COMMAND_DRAIN sent while the NVIDIA MFT is
        // still encoding a frame can block inside the transform for ~5 s,
        // where no deadline below can reach it. The wait counts against the
        // caller's timeout and follows `deadline_now`, like the drain after
        // it: a Stop's drain budget is never stretched by it.
        let mut output = self.collect_available_events()?;
        let owed_wait_started_at = Instant::now();
        let mut deadline = owed_wait_started_at + timeout;
        loop {
            let now = Instant::now();
            deadline = deadline_now(now, deadline);
            if !pre_drain_wait_within(
                self.submitted_pts.len(),
                now.saturating_duration_since(owed_wait_started_at),
                now,
                deadline,
            ) {
                break;
            }
            thread::sleep(EVENT_POLL_INTERVAL);
            output.extend(self.collect_available_events()?);
        }
        let waited_for_owed = owed_wait_started_at.elapsed();
        let owed_at_drain = self.submitted_pts.len();
        let drain_messages_started_at = Instant::now();
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "end-of-stream",
                        &error,
                        &self.identity,
                        Some(self.input_subtype),
                        &self.config.profile_label(),
                    )
                })?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "drain-command",
                        &error,
                        &self.identity,
                        Some(self.input_subtype),
                        &self.config.profile_label(),
                    )
                })?;
        }
        let drain_messages_took = drain_messages_started_at.elapsed();
        if drain_messages_took >= SLOW_DRAIN_MESSAGES {
            tracing::warn!(
                encoder = %self.identity,
                input = self.input_subtype.label(),
                took_ms = drain_messages_took.as_millis() as u64,
                owed_frames = owed_at_drain,
                waited_for_owed_ms = waited_for_owed.as_millis() as u64,
                "The Media Foundation encoder blocked on its drain request (#1527)"
            );
        }
        let mut drain_complete = false;
        loop {
            let now = Instant::now();
            deadline = deadline_now(now, deadline);
            if now >= deadline {
                break;
            }
            match self.next_event()? {
                Some(event_type) if event_type == METransformHaveOutput.0 as u32 => {
                    output.extend(self.process_one_output()?);
                }
                Some(event_type) if event_type == METransformDrainComplete.0 as u32 => {
                    drain_complete = true;
                    break;
                }
                Some(_) => {}
                None => thread::sleep(EVENT_POLL_INTERVAL),
            }
        }
        let drain = MediaFoundationDrain {
            frames: output,
            complete: drain_complete,
            abandoned_frames: self.submitted_pts.len(),
        };
        if drain.is_complete() {
            self.drained = true;
        }
        Ok(drain)
    }

    /// Bounded wait for an input credit that never fails on timeout: returns
    /// the output drained meanwhile and whether a credit is now held.
    fn poll_input_credit(
        &mut self,
        timeout: Duration,
    ) -> Result<(Vec<MediaFoundationEncodedFrame>, bool)> {
        if self.input_credits > 0 {
            return Ok((Vec::new(), true));
        }
        let deadline = Instant::now() + timeout;
        let mut output = Vec::new();
        while Instant::now() < deadline {
            match self.next_event()? {
                Some(event_type) if event_type == METransformNeedInput.0 as u32 => {
                    self.input_credits = self.input_credits.saturating_add(1);
                    return Ok((output, true));
                }
                Some(event_type) if event_type == METransformHaveOutput.0 as u32 => {
                    output.extend(self.process_one_output()?);
                }
                Some(_) => {}
                None => thread::sleep(EVENT_POLL_INTERVAL),
            }
        }
        Ok((output, false))
    }

    fn wait_for_d3d11_surface(
        &mut self,
        timeout: Duration,
    ) -> Result<(Vec<MediaFoundationEncodedFrame>, bool)> {
        if self
            .d3d11_input
            .as_ref()
            .is_some_and(D3D11SurfaceInput::has_available_surface)
        {
            return Ok((Vec::new(), true));
        }
        let deadline = Instant::now() + timeout;
        let mut output = Vec::new();
        while Instant::now() < deadline {
            match self.next_event()? {
                Some(event_type) if event_type == METransformHaveOutput.0 as u32 => {
                    output.extend(self.process_one_output()?);
                    if self
                        .d3d11_input
                        .as_ref()
                        .is_some_and(D3D11SurfaceInput::has_available_surface)
                    {
                        return Ok((output, true));
                    }
                }
                Some(event_type) if event_type == METransformNeedInput.0 as u32 => {
                    self.input_credits = self.input_credits.saturating_add(1);
                }
                Some(_) => {}
                None => thread::sleep(EVENT_POLL_INTERVAL),
            }
        }
        if self.wait_deadline.is_some() {
            // #1075: after Stop, skip the frame rather than fail the take.
            return Ok((output, false));
        }
        bail!(
            "Media Foundation probe stage=d3d11-surface-pool encoder={:?} input=NV12-D3D11 profile={}: no reusable surface within {}ms",
            self.identity,
            self.config.profile_label(),
            timeout.as_millis()
        )
    }

    fn wait_for_d3d11_cpu_upload_surface(
        &mut self,
        timeout: Duration,
    ) -> Result<(Vec<MediaFoundationEncodedFrame>, bool)> {
        if self
            .d3d11_cpu_upload
            .as_ref()
            .is_some_and(D3D11CpuUploadInput::has_available_surface)
        {
            return Ok((Vec::new(), true));
        }
        let deadline = Instant::now() + timeout;
        let mut output = Vec::new();
        while Instant::now() < deadline {
            match self.next_event()? {
                Some(event_type) if event_type == METransformHaveOutput.0 as u32 => {
                    output.extend(self.process_one_output()?);
                    if self
                        .d3d11_cpu_upload
                        .as_ref()
                        .is_some_and(D3D11CpuUploadInput::has_available_surface)
                    {
                        return Ok((output, true));
                    }
                }
                Some(event_type) if event_type == METransformNeedInput.0 as u32 => {
                    self.input_credits = self.input_credits.saturating_add(1);
                }
                Some(_) => {}
                None => thread::sleep(EVENT_POLL_INTERVAL),
            }
        }
        if self.wait_deadline.is_some() {
            // #1075: after Stop, skip the frame rather than fail the take.
            return Ok((output, false));
        }
        bail!(
            "Media Foundation probe stage=d3d11-cpu-upload-surface-pool encoder={:?} input=NV12-D3D11 profile={}: no reusable surface within {}ms",
            self.identity,
            self.config.profile_label(),
            timeout.as_millis()
        )
    }

    fn collect_available_events(&mut self) -> Result<Vec<MediaFoundationEncodedFrame>> {
        let mut output = Vec::new();
        while let Some(event_type) = self.next_event()? {
            if event_type == METransformHaveOutput.0 as u32 {
                output.extend(self.process_one_output()?);
            } else if event_type == METransformNeedInput.0 as u32 {
                self.input_credits = self.input_credits.saturating_add(1);
            }
        }
        Ok(output)
    }

    fn next_event(&self) -> Result<Option<u32>> {
        let event = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(event) => event,
            Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(None),
            Err(error) => {
                return Err(stage_windows_error(
                    "get-event",
                    &error,
                    &self.identity,
                    Some(self.input_subtype),
                    &self.config.profile_label(),
                ));
            }
        };
        let status = unsafe { event.GetStatus() }.map_err(|error| {
            stage_windows_error(
                "event-status",
                &error,
                &self.identity,
                Some(self.input_subtype),
                &self.config.profile_label(),
            )
        })?;
        if status.is_err() {
            return Err(stage_error(
                "event-status",
                status,
                &self.identity,
                Some(self.input_subtype),
                &self.config.profile_label(),
            ));
        }
        unsafe { event.GetType() }
            .map_err(|error| {
                stage_windows_error(
                    "event-type",
                    &error,
                    &self.identity,
                    Some(self.input_subtype),
                    &self.config.profile_label(),
                )
            })
            .map(Some)
    }

    /// Answers one `METransformHaveOutput`. `Ok(None)` means the MFT reported
    /// a stream change instead of a frame: the output type was renegotiated
    /// and the caller must go back to the event loop. An async MFT allows
    /// `ProcessOutput` only against a pending HaveOutput, so calling it again
    /// straight after renegotiating returns E_UNEXPECTED (UHD 620 field log:
    /// every Quick Sync probe failed exactly that way).
    fn process_one_output(&mut self) -> Result<Option<MediaFoundationEncodedFrame>> {
        let profile_label = self.config.profile_label();
        let stream_info = unsafe { self.transform.GetOutputStreamInfo(0) }.map_err(|error| {
            stage_windows_error(
                "output-stream-info",
                &error,
                &self.identity,
                Some(self.input_subtype),
                &profile_label,
            )
        })?;
        let transform_provides_sample = stream_info.dwFlags
            & ((MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                as u32)
            != 0;
        let supplied_sample = if transform_provides_sample {
            None
        } else {
            let sample = unsafe { MFCreateSample() }?;
            let buffer = unsafe { MFCreateMemoryBuffer(stream_info.cbSize.max(1)) }?;
            unsafe { sample.AddBuffer(&buffer) }?;
            Some(sample)
        };
        let mut output_buffer = MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(supplied_sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        };
        let mut status = 0_u32;
        let process_result = unsafe {
            self.transform
                .ProcessOutput(0, std::slice::from_mut(&mut output_buffer), &mut status)
        };
        let sample = unsafe { ManuallyDrop::take(&mut output_buffer.pSample) };
        let _events = unsafe { ManuallyDrop::take(&mut output_buffer.pEvents) };
        match process_result {
            Ok(()) => self.stream_changes.output_produced(),
            Err(error)
                if is_mf_stream_change(error.code())
                    && self.stream_changes.allows_renegotiation() =>
            {
                let attempt = self.stream_changes.renegotiated();
                self.startup_steps
                    .stamp_once(MediaFoundationStartupStep::OutputRenegotiated);
                tracing::info!(
                    "Media Foundation encoder {:?} requested output-type renegotiation (attempt {}/{}); re-selecting output type and waiting for the next HaveOutput",
                    self.identity,
                    attempt,
                    MFT_STREAM_CHANGE_MAX_RENEGOTIATIONS
                );
                renegotiate_mft_output_type(
                    &self.transform,
                    &self.config,
                    &self.identity,
                    Some(self.input_subtype),
                )?;
                // The renegotiated type carries the authoritative SPS/PPS.
                self.sequence_header.clear();
                return Ok(None);
            }
            Err(error) => {
                return Err(stage_windows_error(
                    "process-output",
                    &error,
                    &self.identity,
                    Some(self.input_subtype),
                    &profile_label,
                ));
            }
        }
        let sample = sample.context("Media Foundation HaveOutput event returned no sample")?;
        let pts = unsafe { sample.GetSampleTime() }.map_err(|error| {
            stage_windows_error(
                "output-timestamp",
                &error,
                &self.identity,
                Some(self.input_subtype),
                &self.config.profile_label(),
            )
        })?;
        let expected_pts = self.submitted_pts.pop_front().with_context(|| {
            format!(
                "Media Foundation encoder {:?} produced output without a submitted timestamp",
                self.identity
            )
        })?;
        let submitted_surface_slot =
            self.submitted_surface_slots.pop_front().with_context(|| {
                format!(
                    "Media Foundation encoder {:?} lost its submitted-surface bookkeeping",
                    self.identity
                )
            })?;
        if let Some(submitted_surface_slot) = submitted_surface_slot {
            match submitted_surface_slot {
                SubmittedSurfaceSlot::Direct(surface_slot) => {
                    if let Some(d3d11_input) = self.d3d11_input.as_mut() {
                        d3d11_input.release_surface(surface_slot);
                    }
                }
                SubmittedSurfaceSlot::CpuUpload(surface_slot) => {
                    if let Some(d3d11_cpu_upload) = self.d3d11_cpu_upload.as_mut() {
                        d3d11_cpu_upload.release_surface(surface_slot);
                    }
                }
            }
        }
        ensure!(
            pts == expected_pts,
            "Media Foundation probe stage=timestamp-order encoder={:?} input={} profile={}: expected PTS {}, got {} (reordered/B-frame-dependent output)",
            self.identity,
            self.input_subtype.label(),
            self.config.profile_label(),
            expected_pts,
            pts
        );
        if let Some(last) = self.last_output_pts {
            ensure!(
                pts > last,
                "Media Foundation probe stage=timestamp-regression encoder={:?} input={} profile={}: output PTS {} followed {}",
                self.identity,
                self.input_subtype.label(),
                self.config.profile_label(),
                pts,
                last
            );
        }
        self.last_output_pts = Some(pts);
        self.startup_steps
            .stamp_once(MediaFoundationStartupStep::FirstOutput);
        let duration = unsafe { sample.GetSampleDuration() }
            .unwrap_or_else(|_| scheduled_duration_100ns(0, self.config.fps).unwrap_or(1));
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }?;
        let encoded = copy_media_buffer(&buffer)?;
        let mut bytes = normalize_annex_b(encoded)?;
        if self.sequence_header.is_empty()
            && let Ok(output_type) = unsafe { self.transform.GetOutputCurrentType(0) }
        {
            self.sequence_header = media_type_sequence_header(&output_type).unwrap_or_default();
        }
        let contains_idr = annex_b_contains_nal_type(&bytes, 5);
        if contains_idr && !annex_b_has_parameter_sets(&bytes) {
            ensure!(
                annex_b_has_parameter_sets(&self.sequence_header),
                "Media Foundation probe stage=sequence-header encoder={:?} input={} profile={}: IDR had no SPS/PPS and MF_MT_MPEG_SEQUENCE_HEADER was unusable",
                self.identity,
                self.input_subtype.label(),
                self.config.profile_label()
            );
            let mut with_header = Vec::with_capacity(self.sequence_header.len() + bytes.len());
            with_header.extend_from_slice(&self.sequence_header);
            with_header.extend_from_slice(&bytes);
            bytes = with_header;
        }
        if contains_idr {
            self.key_frames.key_frame_out(pts, self.submitted_pts.len());
            self.saw_first_idr = true;
        }
        let frame_index = frame_index_from_100ns(pts, self.config.fps)?;
        Ok(Some(MediaFoundationEncodedFrame {
            frame_index,
            pts_100ns: pts,
            duration_100ns: duration,
            bytes,
        }))
    }
}

/// Creation flags for the device that uploads CPU frames into the encoder's
/// NV12 surfaces. They match the capture device (`windows_d3d11_device.rs`):
/// an Intel Quick Sync MFT on Iris Xe rejected 1080p30 at every bitrate with
/// E_UNEXPECTED at process-output while this device lacked VIDEO_SUPPORT and
/// multithread protection (plan 065, B1).
const CPU_UPLOAD_DEVICE_FLAGS: D3D11_CREATE_DEVICE_FLAG = D3D11_CREATE_DEVICE_FLAG(
    D3D11_CREATE_DEVICE_BGRA_SUPPORT.0 | D3D11_CREATE_DEVICE_VIDEO_SUPPORT.0,
);

impl Nv12Upload {
    fn new(device: &ID3D11Device, width: u32, height: u32) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        // SAFETY: the descriptor and output live for the call.
        let created = unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) };
        match (created, staging) {
            (Ok(()), Some(staging)) => Ok(Self::Mapped(staging)),
            (created, _) => {
                tracing::warn!(
                    error = ?created.err(),
                    "The encoder's CPU-writable NV12 texture was refused; frames go through memory"
                );
                Self::memory(width, height)
            }
        }
    }

    fn memory(width: u32, height: u32) -> Result<Self> {
        let luma = usize::try_from(u64::from(width) * u64::from(height))?;
        Ok(Self::Memory(vec![0; luma + luma / 2]))
    }

    /// Puts `i420` into `texture`, which the GPU must be done with: mapping
    /// waits for the last copy out of the staging texture.
    fn write(
        &mut self,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        i420: &[u8],
        width: u32,
        height: u32,
    ) -> Result<()> {
        if let Self::Mapped(staging) = self {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: the staging texture belongs to this context's device
            // and the output lives for the call.
            match unsafe { context.Map(&*staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped)) } {
                Ok(()) => {
                    let pitch = mapped.RowPitch as usize;
                    let rows = height as usize + height as usize / 2;
                    // SAFETY: a mapped NV12 texture is `height` luma rows then
                    // `height / 2` chroma rows at one pitch, writable and ours
                    // until Unmap.
                    let target = unsafe {
                        std::slice::from_raw_parts_mut(mapped.pData.cast::<u8>(), pitch * rows)
                    };
                    let written = i420_to_nv12_strided(i420, width, height, pitch, target);
                    // SAFETY: `target` is not used after this; both textures
                    // have the same size and format.
                    unsafe {
                        context.Unmap(&*staging, 0);
                        if written.is_ok() {
                            context.CopyResource(texture, &*staging);
                        }
                    }
                    return written;
                }
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "The encoder's NV12 texture could not be mapped; frames go through memory"
                    );
                    *self = Self::memory(width, height)?;
                }
            }
        }
        let Self::Memory(bytes) = self else {
            unreachable!("a refused map leaves the memory path");
        };
        i420_to_nv12_strided(i420, width, height, width as usize, bytes)?;
        // SAFETY: `bytes` holds the whole NV12 frame at a pitch of `width`.
        unsafe { context.UpdateSubresource(texture, 0, None, bytes.as_ptr().cast(), width, 0) };
        Ok(())
    }
}

impl D3D11CpuUploadInput {
    fn new(
        config: &MediaFoundationEncoderConfig,
        adapter_luid: Option<u64>,
        diagnostic: Option<&crate::windows_mf_probe::ProbeCase>,
    ) -> Result<Self> {
        let adapter = adapter_luid.map(dxgi_adapter_for_luid).transpose()?;
        let adapter: Option<IDXGIAdapter> = adapter
            .as_ref()
            .map(|adapter| adapter.cast().context("cast selected DXGI adapter"))
            .transpose()?;
        let driver_type = if adapter.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            D3D_DRIVER_TYPE_HARDWARE
        };
        let mut device = None;
        let mut immediate_context = None;
        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        unsafe {
            D3D11CreateDevice(
                adapter.as_ref(),
                driver_type,
                HMODULE::default(),
                diagnostic.map_or(CPU_UPLOAD_DEVICE_FLAGS, |case| {
                    D3D11_CREATE_DEVICE_FLAG(
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT.0
                            | if case.video_support {
                                D3D11_CREATE_DEVICE_VIDEO_SUPPORT.0
                            } else {
                                0
                            },
                    )
                }),
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut immediate_context),
            )
        }
        .context("create video-capable D3D11 device for reusable CPU frame uploads")?;
        let device = device.context("D3D11CreateDevice returned no CPU upload device")?;
        let immediate_context = immediate_context
            .context("D3D11CreateDevice returned no CPU upload immediate context")?;
        // The asynchronous MFT reads these surfaces on its own worker thread
        // while this thread's immediate context uploads the next frame.
        let multithread: ID3D11Multithread = immediate_context
            .cast()
            .context("the CPU upload D3D11 context has no ID3D11Multithread")?;
        unsafe {
            let _ = multithread
                .SetMultithreadProtected(diagnostic.is_none_or(|case| case.multithread_protected));
        }

        let mut reset_token = 0_u32;
        let mut device_manager = None;
        unsafe {
            MFCreateDXGIDeviceManager(&mut reset_token, &mut device_manager)
                .context("create MF DXGI device manager for CPU uploads")?;
        }
        let device_manager =
            device_manager.context("MFCreateDXGIDeviceManager returned no CPU upload manager")?;
        let device_unknown: IUnknown = device.cast().context("cast CPU upload D3D11 device")?;
        unsafe {
            device_manager
                .ResetDevice(&device_unknown, reset_token)
                .context("bind CPU upload D3D11 device to MF DXGI device manager")?;
        }

        let texture_desc = D3D11_TEXTURE2D_DESC {
            Width: config.width,
            Height: config.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET
                | D3D11_BIND_SHADER_RESOURCE
                | D3D11_BIND_VIDEO_ENCODER)
                .0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut surfaces = Vec::with_capacity(D3D11_INPUT_SURFACE_COUNT);
        for _ in 0..D3D11_INPUT_SURFACE_COUNT {
            let mut texture = None;
            unsafe {
                device
                    .CreateTexture2D(&texture_desc, None, Some(&mut texture))
                    .context("create reusable D3D11 NV12 CPU-upload encoder texture")?;
            }
            surfaces.push(D3D11CpuUploadSlot {
                texture: texture.context("CreateTexture2D returned no CPU-upload texture")?,
                upload: Nv12Upload::new(&device, config.width, config.height)?,
                in_use: false,
            });
        }
        Ok(Self {
            immediate_context,
            device_manager,
            width: config.width,
            height: config.height,
            surfaces,
            actual_video_support: unsafe { device.GetCreationFlags() }
                & D3D11_CREATE_DEVICE_VIDEO_SUPPORT.0
                != 0,
            actual_multithread_protected: unsafe { multithread.GetMultithreadProtected() }
                .as_bool(),
        })
    }

    fn has_available_surface(&self) -> bool {
        self.surfaces.iter().any(|surface| !surface.in_use)
    }

    fn create_sample(
        &mut self,
        i420: &[u8],
        pts: i64,
        duration: i64,
    ) -> Result<(IMFSample, usize)> {
        let surface_slot = self
            .surfaces
            .iter()
            .position(|surface| !surface.in_use)
            .context("D3D11 CPU-upload encoder surface pool was exhausted")?;
        let surface = &mut self.surfaces[surface_slot];
        surface.upload.write(
            &self.immediate_context,
            &surface.texture,
            i420,
            self.width,
            self.height,
        )?;

        let surface_unknown: IUnknown = surface
            .texture
            .cast()
            .context("cast CPU-upload NV12 texture to IUnknown")?;
        let buffer =
            unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &surface_unknown, 0, false) }
                .context("wrap CPU-upload NV12 texture in Media Foundation buffer")?;
        let sample = unsafe { MFCreateSample() }.context("create CPU-upload D3D11 sample")?;
        unsafe {
            sample
                .AddBuffer(&buffer)
                .context("attach CPU-upload DXGI surface buffer to sample")?;
            sample
                .SetSampleTime(pts)
                .context("set CPU-upload sample PTS")?;
            sample
                .SetSampleDuration(duration)
                .context("set CPU-upload sample duration")?;
        }
        surface.in_use = true;
        Ok((sample, surface_slot))
    }

    fn release_surface(&mut self, surface_slot: usize) {
        if let Some(surface) = self.surfaces.get_mut(surface_slot) {
            surface.in_use = false;
        }
    }
}

fn dxgi_adapter_for_luid(target_luid: u64) -> Result<IDXGIAdapter1> {
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.context("create DXGI factory for encoder adapter")?;
    let mut adapter_index = 0_u32;
    loop {
        let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(error).context("enumerate DXGI encoder adapters"),
        };
        let descriptor = unsafe { adapter.GetDesc1() }.context("describe DXGI encoder adapter")?;
        let luid = (u64::from(descriptor.AdapterLuid.HighPart as u32) << 32)
            | u64::from(descriptor.AdapterLuid.LowPart);
        if luid == target_luid {
            return Ok(adapter);
        }
        adapter_index = adapter_index.saturating_add(1);
    }
    bail!("MFT adapter LUID {target_luid:016x} was not available through DXGI")
}

impl D3D11SurfaceInput {
    fn new(
        config: &MediaFoundationEncoderConfig,
        source_texture: &RetainedD3D11Texture,
    ) -> Result<Self> {
        let mut source_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            source_texture.texture().GetDesc(&mut source_desc);
        }
        ensure!(
            source_desc.Width > 0 && source_desc.Height > 0,
            "captured D3D11 texture had invalid dimensions {}x{}",
            source_desc.Width,
            source_desc.Height
        );
        ensure!(
            source_desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM,
            "captured D3D11 texture format {:?} was not BGRA8",
            source_desc.Format
        );
        let device =
            unsafe { source_texture.texture().GetDevice() }.context("get D3D11 capture device")?;
        let video_device: ID3D11VideoDevice = device.cast().context("query ID3D11VideoDevice")?;
        let immediate_context =
            unsafe { device.GetImmediateContext() }.context("get D3D11 immediate context")?;
        let video_context: ID3D11VideoContext1 = immediate_context
            .cast()
            .context("query ID3D11VideoContext1")?;

        let mut reset_token = 0_u32;
        let mut device_manager = None;
        unsafe {
            MFCreateDXGIDeviceManager(&mut reset_token, &mut device_manager)
                .context("create MF DXGI device manager")?;
        }
        let device_manager =
            device_manager.context("MFCreateDXGIDeviceManager returned no manager")?;
        let device_unknown: IUnknown = device.cast().context("cast D3D11 device to IUnknown")?;
        unsafe {
            device_manager
                .ResetDevice(&device_unknown, reset_token)
                .context("bind D3D11 device to MF DXGI device manager")?;
        }

        let (processor_enumerator, processor, surfaces) = Self::create_processor_resources(
            &device,
            &video_device,
            &video_context,
            D3D11ProcessorConfig {
                source_width: source_desc.Width,
                source_height: source_desc.Height,
                output_width: config.width,
                output_height: config.height,
                fps: config.fps,
            },
        )?;
        Ok(Self {
            device,
            immediate_context,
            video_device,
            video_context,
            device_manager,
            processor_enumerator,
            processor,
            source_width: source_desc.Width,
            source_height: source_desc.Height,
            output_width: config.width,
            output_height: config.height,
            fps: config.fps,
            surfaces: RetiringSlots::new(surfaces),
            camera_overlay: None,
        })
    }

    fn create_processor_resources(
        device: &ID3D11Device,
        video_device: &ID3D11VideoDevice,
        video_context: &ID3D11VideoContext1,
        config: D3D11ProcessorConfig,
    ) -> Result<(
        ID3D11VideoProcessorEnumerator,
        ID3D11VideoProcessor,
        Vec<D3D11SurfaceSlot>,
    )> {
        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: config.fps,
                Denominator: 1,
            },
            InputWidth: config.source_width,
            InputHeight: config.source_height,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: config.fps,
                Denominator: 1,
            },
            OutputWidth: config.output_width,
            OutputHeight: config.output_height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let processor_enumerator =
            unsafe { video_device.CreateVideoProcessorEnumerator(&content_desc) }
                .context("create D3D11 video processor enumerator")?;
        let processor = unsafe { video_device.CreateVideoProcessor(&processor_enumerator, 0) }
            .context("create D3D11 video processor")?;
        unsafe {
            video_context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            video_context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            // The bars around a source fitted to a different shape (B9).
            video_context.VideoProcessorSetOutputBackgroundColor(
                &processor,
                false,
                &D3D11_VIDEO_COLOR {
                    Anonymous: D3D11_VIDEO_COLOR_0 {
                        RGBA: D3D11_VIDEO_COLOR_RGBA {
                            R: 0.0,
                            G: 0.0,
                            B: 0.0,
                            A: 1.0,
                        },
                    },
                },
            );
        }

        let texture_desc = D3D11_TEXTURE2D_DESC {
            Width: config.output_width,
            Height: config.output_height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET
                | D3D11_BIND_SHADER_RESOURCE
                | D3D11_BIND_VIDEO_ENCODER)
                .0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let output_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut surfaces = Vec::with_capacity(D3D11_INPUT_SURFACE_COUNT);
        for _ in 0..D3D11_INPUT_SURFACE_COUNT {
            let mut texture = None;
            unsafe {
                device
                    .CreateTexture2D(&texture_desc, None, Some(&mut texture))
                    .context("create reusable D3D11 NV12 encoder texture")?;
            }
            let texture = texture.context("CreateTexture2D returned no NV12 texture")?;
            let mut output_view = None;
            unsafe {
                video_device
                    .CreateVideoProcessorOutputView(
                        &texture,
                        &processor_enumerator,
                        &output_view_desc,
                        Some(&mut output_view),
                    )
                    .context("create D3D11 NV12 processor output view")?;
            }
            surfaces.push(D3D11SurfaceSlot {
                texture,
                output_view: output_view
                    .context("CreateVideoProcessorOutputView returned no view")?,
            });
        }
        Ok((processor_enumerator, processor, surfaces))
    }

    fn has_available_surface(&self) -> bool {
        self.surfaces.has_free_slot()
    }

    fn create_sample(
        &mut self,
        source_texture: &RetainedD3D11Texture,
        overlay: Option<&D3D11BgraOverlay<'_>>,
        pts: i64,
        duration: i64,
    ) -> Result<(IMFSample, usize)> {
        let source_device = unsafe { source_texture.texture().GetDevice() }
            .context("get submitted texture device")?;
        ensure!(
            source_device.as_raw() == self.device.as_raw(),
            "submitted D3D11 texture came from a different device"
        );
        let mut source_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            source_texture.texture().GetDesc(&mut source_desc);
        }
        ensure!(
            source_desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM,
            "submitted D3D11 texture format {:?} was not BGRA8",
            source_desc.Format
        );
        if source_desc.Width != self.source_width || source_desc.Height != self.source_height {
            // B9: the captured display changed size mid-take. The surfaces
            // still encoding keep their slots until the encoder returns them;
            // the take goes on with surfaces for the new processor.
            let (processor_enumerator, processor, surfaces) = Self::create_processor_resources(
                &self.device,
                &self.video_device,
                &self.video_context,
                D3D11ProcessorConfig {
                    source_width: source_desc.Width,
                    source_height: source_desc.Height,
                    output_width: self.output_width,
                    output_height: self.output_height,
                    fps: self.fps,
                },
            )?;
            self.processor_enumerator = processor_enumerator;
            self.processor = processor;
            self.surfaces.replace_all(surfaces);
            self.source_width = source_desc.Width;
            self.source_height = source_desc.Height;
            self.camera_overlay = None;
        }
        let surface_slot = self
            .surfaces
            .free_slot()
            .context("D3D11 encoder surface pool was exhausted")?;
        let input_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input_view = None;
        unsafe {
            self.video_device
                .CreateVideoProcessorInputView(
                    source_texture.texture(),
                    &self.processor_enumerator,
                    &input_view_desc,
                    Some(&mut input_view),
                )
                .context("create D3D11 capture processor input view")?;
        }
        let input_view =
            input_view.context("CreateVideoProcessorInputView returned no input view")?;
        let surface = self
            .surfaces
            .get(surface_slot)
            .context("D3D11 encoder surface disappeared")?;
        let output_view = surface.output_view.clone();
        let surface_texture = surface.texture.clone();
        // A source of the output's shape fills it, as before; one a resize
        // reshaped is fitted inside it rather than stretched (B9).
        let fitted = fitted_source_rect(
            source_desc.Width,
            source_desc.Height,
            self.output_width,
            self.output_height,
        );
        let screen_destination = pixel_rect_to_win32(fitted)?;
        unsafe {
            self.video_context.VideoProcessorSetStreamDestRect(
                &self.processor,
                0,
                true,
                Some(&screen_destination),
            );
        }
        let screen_stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(input_view)),
            ..Default::default()
        };
        let mut streams = vec![screen_stream];
        if let Some(overlay) = overlay {
            let overlay_texture = self.prepare_camera_overlay(overlay)?;
            let mut overlay_input_view = None;
            unsafe {
                self.video_device
                    .CreateVideoProcessorInputView(
                        &overlay_texture,
                        &self.processor_enumerator,
                        &input_view_desc,
                        Some(&mut overlay_input_view),
                    )
                    .context("create D3D11 camera overlay processor input view")?;
            }
            let overlay_input_view = overlay_input_view
                .context("CreateVideoProcessorInputView returned no camera overlay view")?;
            let source_rect = RECT {
                left: 0,
                top: 0,
                right: i32::try_from(overlay.width).context("camera overlay width overflowed")?,
                bottom: i32::try_from(overlay.height)
                    .context("camera overlay height overflowed")?,
            };
            let destination_rect = pixel_rect_to_win32(overlay.destination)?;
            unsafe {
                self.video_context.VideoProcessorSetStreamColorSpace1(
                    &self.processor,
                    1,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
                self.video_context.VideoProcessorSetStreamSourceRect(
                    &self.processor,
                    1,
                    true,
                    Some(&source_rect),
                );
                self.video_context.VideoProcessorSetStreamDestRect(
                    &self.processor,
                    1,
                    true,
                    Some(&destination_rect),
                );
                self.video_context
                    .VideoProcessorSetStreamAlpha(&self.processor, 1, true, 1.0);
            }
            streams.push(D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(overlay_input_view)),
                ..Default::default()
            });
        }
        let blit_result = unsafe {
            self.video_context
                .VideoProcessorBlt(&self.processor, &output_view, 0, &streams)
        };
        for stream in &mut streams {
            let retained_input_view = unsafe { ManuallyDrop::take(&mut stream.pInputSurface) };
            drop(retained_input_view);
        }
        blit_result.context("compose captured BGRA textures into NV12")?;

        let surface_unknown: IUnknown = surface_texture
            .cast()
            .context("cast NV12 texture to IUnknown")?;
        let buffer =
            unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &surface_unknown, 0, false) }
                .context("wrap NV12 texture in Media Foundation buffer")?;
        let sample = unsafe { MFCreateSample() }.context("create D3D11 input sample")?;
        unsafe {
            sample
                .AddBuffer(&buffer)
                .context("attach DXGI surface buffer to sample")?;
            sample.SetSampleTime(pts).context("set D3D11 sample PTS")?;
            sample
                .SetSampleDuration(duration)
                .context("set D3D11 sample duration")?;
        }
        self.surfaces.mark_in_use(surface_slot);
        Ok((sample, surface_slot))
    }

    fn prepare_camera_overlay(
        &mut self,
        overlay: &D3D11BgraOverlay<'_>,
    ) -> Result<ID3D11Texture2D> {
        ensure!(
            overlay.width > 0 && overlay.height > 0,
            "camera overlay had invalid dimensions {}x{}",
            overlay.width,
            overlay.height
        );
        let expected_len = usize::try_from(overlay.width)
            .ok()
            .and_then(|width| {
                usize::try_from(overlay.height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .and_then(|pixels| pixels.checked_mul(4))
            .context("camera overlay byte length overflowed")?;
        ensure!(
            overlay.bytes.len() >= expected_len,
            "camera overlay buffer was {} bytes; expected at least {expected_len}",
            overlay.bytes.len()
        );
        ensure!(
            overlay
                .destination
                .x
                .saturating_add(overlay.destination.width)
                <= self.output_width
                && overlay
                    .destination
                    .y
                    .saturating_add(overlay.destination.height)
                    <= self.output_height,
            "camera overlay destination {:?} exceeded {}x{} output",
            overlay.destination,
            self.output_width,
            self.output_height
        );

        let recreate = self
            .camera_overlay
            .as_ref()
            .is_none_or(|cached| cached.width != overlay.width || cached.height != overlay.height);
        if recreate {
            let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
            unsafe {
                self.processor_enumerator
                    .GetVideoProcessorCaps(&mut caps)
                    .context("query D3D11 video processor capabilities")?;
            }
            ensure!(
                caps.MaxInputStreams >= 2,
                "D3D11 video processor supports {} input stream(s); screen+camera needs 2",
                caps.MaxInputStreams
            );
            ensure!(
                caps.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ALPHA_STREAM.0 as u32 != 0,
                "D3D11 video processor does not support per-stream alpha"
            );
            let texture_desc = D3D11_TEXTURE2D_DESC {
                Width: overlay.width,
                Height: overlay.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                // Video-processor input views accept DEFAULT textures with
                // no bind flags. A shader-resource-only texture is not a
                // valid video-processor input on the NVIDIA driver.
                BindFlags: 0,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture = None;
            unsafe {
                self.device
                    .CreateTexture2D(&texture_desc, None, Some(&mut texture))
                    .context("create reusable D3D11 camera overlay texture")?;
            }
            self.camera_overlay = Some(D3D11CameraOverlayTexture {
                texture: texture.context("CreateTexture2D returned no camera overlay texture")?,
                width: overlay.width,
                height: overlay.height,
                sequence: u64::MAX,
            });
        }
        let cached = self
            .camera_overlay
            .as_mut()
            .context("camera overlay texture disappeared")?;
        if cached.sequence != overlay.sequence {
            let row_pitch = overlay
                .width
                .checked_mul(4)
                .context("camera overlay row pitch overflowed")?;
            unsafe {
                self.immediate_context.UpdateSubresource(
                    &cached.texture,
                    0,
                    None,
                    overlay.bytes.as_ptr().cast(),
                    row_pitch,
                    0,
                );
            }
            cached.sequence = overlay.sequence;
        }
        Ok(cached.texture.clone())
    }

    fn release_surface(&mut self, surface_slot: usize) {
        self.surfaces.release(surface_slot);
    }
}

fn pixel_rect_to_win32(rect: crate::scene_geometry::PixelRect) -> Result<RECT> {
    let right = rect
        .x
        .checked_add(rect.width)
        .context("camera overlay right edge overflowed")?;
    let bottom = rect
        .y
        .checked_add(rect.height)
        .context("camera overlay bottom edge overflowed")?;
    Ok(RECT {
        left: i32::try_from(rect.x).context("camera overlay x overflowed")?,
        top: i32::try_from(rect.y).context("camera overlay y overflowed")?,
        right: i32::try_from(right).context("camera overlay right edge overflowed i32")?,
        bottom: i32::try_from(bottom).context("camera overlay bottom edge overflowed i32")?,
    })
}

#[allow(dead_code)]
impl MediaFoundationD3d11H264Encoder {
    /// Creates an NV12-only hardware encoder on the thread that will own it:
    /// the D3D11 media authority's encoder worker (#1042). `authority`, the
    /// media authority's multithread-protected device, is also installed into
    /// the MFT's DXGI device manager, so an encoder cannot silently use a
    /// second D3D11 device. COM and `MFStartup` are joined on this thread and
    /// left again when the encoder drops, so it must also drop on this thread.
    /// `wake` is called when [`Self::poll`] may have something to collect; with
    /// none, or when [`Self::wakes_thread`] says no, the thread keeps asking.
    pub(crate) fn new_on_encoder_thread(
        config: MediaFoundationEncoderConfig,
        authority: &ID3D11Device5,
        adapter_luid: u64,
        generation: u64,
        role: WindowsD3d11EncoderRole,
        in_flight_capacity: usize,
        wake: Option<EncoderWake>,
    ) -> Result<Self> {
        config.validate()?;
        // Validate the pure ownership contract before initializing COM/MF.
        WindowsD3d11EncoderOwnershipState::new(generation, role, in_flight_capacity)?;
        let authority_device: IUnknown = authority
            .cast()
            .context("D3D11 authority device did not expose IUnknown")?;
        let profile = config.profile_label();
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.is_err() {
                return Err(stage_error(
                    "d3d11-com-initialize",
                    hr,
                    "<not-enumerated>",
                    Some(MediaFoundationInputSubtype::Nv12),
                    &profile,
                ));
            }
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(stage_windows_error(
                    "d3d11-mf-startup",
                    &error,
                    "<not-enumerated>",
                    Some(MediaFoundationInputSubtype::Nv12),
                    &profile,
                ));
            }
        }

        let result = Self::create_after_startup(
            config.clone(),
            authority_device,
            adapter_luid,
            generation,
            role,
            in_flight_capacity,
            wake,
            true,
            true,
        );
        if result.is_err() {
            unsafe {
                let _ = MFShutdown();
                CoUninitialize();
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn create_after_startup(
        config: MediaFoundationEncoderConfig,
        authority_device: IUnknown,
        adapter_luid: u64,
        generation: u64,
        role: WindowsD3d11EncoderRole,
        in_flight_capacity: usize,
        wake: Option<EncoderWake>,
        com_started: bool,
        mf_started: bool,
    ) -> Result<Self> {
        let activate = || {
            Self::activate_after_startup(
                config.clone(),
                authority_device.clone(),
                adapter_luid,
                generation,
                role,
                in_flight_capacity,
                wake.clone(),
                com_started,
                mf_started,
            )
        };
        activate().or_else(|error| {
            if retry_after_encoder_session_exhaustion(&error.to_string(), &config.profile_label()) {
                activate()
            } else {
                Err(error)
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn activate_after_startup(
        config: MediaFoundationEncoderConfig,
        authority_device: IUnknown,
        adapter_luid: u64,
        generation: u64,
        role: WindowsD3d11EncoderRole,
        in_flight_capacity: usize,
        wake: Option<EncoderWake>,
        com_started: bool,
        mf_started: bool,
    ) -> Result<Self> {
        let profile = config.profile_label();
        let activations = enumerate_hardware_h264_activations(&profile)?;
        let mut failures = Vec::new();
        for activation in activations {
            let identity = activation_name(&activation)
                .unwrap_or_else(|_| "<unnamed hardware H.264 MFT>".to_string());
            match unsafe { activation.ActivateObject::<IMFTransform>() } {
                Ok(transform) => match Self::configure_transform(
                    config.clone(),
                    activation,
                    transform,
                    identity.clone(),
                    authority_device.clone(),
                    adapter_luid,
                    generation,
                    role,
                    in_flight_capacity,
                    wake.clone(),
                    com_started,
                    mf_started,
                ) {
                    Ok(encoder) => return Ok(encoder),
                    Err(error) => failures.push(error.to_string()),
                },
                Err(error) => failures.push(
                    stage_windows_error(
                        "d3d11-activate",
                        &error,
                        &identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &profile,
                    )
                    .to_string(),
                ),
            }
        }
        bail!(
            "Media Foundation NV12 DXGI-surface probe rejected every hardware activation for {profile}: {}",
            failures.join(" | ")
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn configure_transform(
        config: MediaFoundationEncoderConfig,
        activation: IMFActivate,
        transform: IMFTransform,
        identity: String,
        authority_device: IUnknown,
        adapter_luid: u64,
        generation: u64,
        role: WindowsD3d11EncoderRole,
        in_flight_capacity: usize,
        wake: Option<EncoderWake>,
        com_started: bool,
        mf_started: bool,
    ) -> Result<Self> {
        let profile = config.profile_label();
        let attributes = unsafe {
            transform.GetAttributes().map_err(|error| {
                stage_windows_error(
                    "d3d11-get-transform-attributes",
                    &error,
                    &identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                    &profile,
                )
            })?
        };
        ensure!(
            unsafe { attributes.GetUINT32(&MF_TRANSFORM_ASYNC) }.unwrap_or(0) != 0,
            "Media Foundation probe stage=d3d11-async-contract encoder={identity:?} input=NV12 profile={profile}: hardware activation did not advertise an asynchronous MFT"
        );
        ensure!(
            unsafe { attributes.GetUINT32(&MF_SA_D3D11_AWARE) }.unwrap_or(0) != 0,
            "Media Foundation probe stage=d3d11-aware encoder={identity:?} input=NV12 profile={profile}: activation is not D3D11-aware"
        );
        unsafe {
            attributes
                .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-async-unlock",
                        &error,
                        &identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &profile,
                    )
                })?;
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, u32::from(config.low_latency));
        }

        let mut reset_token = 0_u32;
        let mut device_manager = None;
        unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut device_manager) }.map_err(
            |error| {
                stage_windows_error(
                    "d3d11-create-device-manager",
                    &error,
                    &identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                    &profile,
                )
            },
        )?;
        let device_manager =
            device_manager.context("MFCreateDXGIDeviceManager returned no manager")?;
        unsafe {
            device_manager
                .ResetDevice(&authority_device, reset_token)
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-reset-device-manager",
                        &error,
                        &identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &profile,
                    )
                })?;
            transform
                .ProcessMessage(
                    MFT_MESSAGE_SET_D3D_MANAGER,
                    Interface::as_raw(&device_manager) as usize,
                )
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-bind-device-manager",
                        &error,
                        &identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &profile,
                    )
                })?;
        }

        let output_type = create_video_type(
            &config,
            MFVideoFormat_H264,
            Some(eAVEncH264VProfile_High.0 as u32),
        )
        .map_err(|error| anyhow!("Media Foundation output type for {profile}: {error}"))?;
        unsafe {
            transform
                .SetOutputType(0, &output_type, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-set-output-type",
                        &error,
                        &identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &profile,
                    )
                })?;
        }
        let input_type = create_video_type(&config, MFVideoFormat_NV12, None)?;
        unsafe {
            transform.SetInputType(0, &input_type, 0).map_err(|error| {
                stage_windows_error(
                    "d3d11-set-nv12-input-type",
                    &error,
                    &identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                    &profile,
                )
            })?;
        }
        configure_codec_api(
            &transform,
            &config,
            &identity,
            MediaFoundationInputSubtype::Nv12,
        )?;
        let events: IMFMediaEventGenerator = transform.cast().map_err(|error| {
            stage_windows_error(
                "d3d11-event-generator",
                &error,
                &identity,
                Some(MediaFoundationInputSubtype::Nv12),
                &profile,
            )
        })?;
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-begin-streaming",
                        &error,
                        &identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &profile,
                    )
                })?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-start-stream",
                        &error,
                        &identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &profile,
                    )
                })?;
        }

        let callback_capacity = in_flight_capacity
            .saturating_mul(TRACKED_SAMPLE_CALLBACK_QUEUE_MULTIPLIER)
            .max(1);
        let (release_sender, release_receiver) = sync_channel(callback_capacity);
        let callback_decode_failures = Arc::new(AtomicU64::new(0));
        let callback_queue_failures = Arc::new(AtomicU64::new(0));
        let release_callback: IMFAsyncCallback = ComObject::new(TrackedSampleReleaseCallback {
            sender: release_sender,
            decode_failures: Arc::clone(&callback_decode_failures),
            queue_failures: Arc::clone(&callback_queue_failures),
            wake: wake.clone(),
        })
        .into_interface();
        let sequence_header = media_type_sequence_header(&output_type).unwrap_or_default();
        let key_frames = KeyFrameLimit::new(key_frame_every_frames(&config));
        Ok(Self {
            config,
            activation: ManuallyDrop::new(activation),
            transform: ManuallyDrop::new(transform),
            events: ManuallyDrop::new(events),
            event_watch: ManuallyDrop::new(EventWatch::new(wake)),
            device_manager: ManuallyDrop::new(device_manager),
            authority_device: ManuallyDrop::new(authority_device),
            release_callback: ManuallyDrop::new(release_callback),
            release_receiver,
            callback_decode_failures,
            callback_queue_failures,
            identity,
            adapter_luid,
            ownership: WindowsD3d11EncoderOwnershipState::new(
                generation,
                role,
                in_flight_capacity,
            )?,
            sequence_header,
            submitted_pts: VecDeque::new(),
            key_frames,
            input_submitted_at: BTreeMap::new(),
            last_output_pts: None,
            started_at: Instant::now(),
            stream_changes: StreamChangeBudget::default(),
            drained: false,
            mf_started,
            com_started,
            _thread_affinity: PhantomData,
        })
    }

    pub(crate) fn identity(&self) -> &str {
        &self.identity
    }

    pub(crate) fn diagnostics(&self) -> MediaFoundationD3d11EncoderDiagnostics {
        MediaFoundationD3d11EncoderDiagnostics {
            adapter_luid: self.adapter_luid,
            d3d11_aware: true,
            dxgi_manager_bound: true,
            callback_decode_failures: self.callback_decode_failures.load(Ordering::Relaxed),
            callback_queue_failures: self.callback_queue_failures.load(Ordering::Relaxed),
            ownership: self.ownership.diagnostics(),
        }
    }

    pub(crate) fn pending_frame_count(&self) -> usize {
        self.submitted_pts.len()
    }

    /// Whether `wake` is called for the transform's next event.
    pub(crate) fn wakes_thread(&self) -> bool {
        self.event_watch.wakes_owner()
    }

    /// The transform has issued an input credit not yet spent. The encoder
    /// worker checks this before it submits, so waiting for a credit is not
    /// counted as a refusal (#1042).
    pub(crate) const fn has_input_credit(&self) -> bool {
        self.ownership.has_input_credit()
    }

    /// Submits one texture-backed NV12 sample. Every rejection includes the
    /// explicit unsubmitted lease release. Once `ProcessInput` succeeds, this
    /// method drops every application-held sample/interface reference; only the
    /// IMFTrackedSample allocator callback may return that lease.
    pub(crate) fn submit_nv12_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        metadata: WindowsD3d11EncoderSubmissionMetadata,
    ) -> std::result::Result<
        MediaFoundationD3d11EncoderProgress,
        MediaFoundationD3d11SubmissionFailure,
    > {
        self.submit_nv12_texture_with_credit_policy(texture, metadata, true)
    }

    /// Reactor-safe variant of [`Self::submit_nv12_texture`]. This collects
    /// already-queued MFT events but never waits for a future NeedInput event.
    /// A missing credit is returned as an explicit unsubmitted lease so the
    /// single D3D11 media thread cannot stall capture, composition, preview, or
    /// the other encoder role.
    pub(crate) fn try_submit_nv12_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        metadata: WindowsD3d11EncoderSubmissionMetadata,
    ) -> std::result::Result<
        MediaFoundationD3d11EncoderProgress,
        MediaFoundationD3d11SubmissionFailure,
    > {
        self.submit_nv12_texture_with_credit_policy(texture, metadata, false)
    }

    fn submit_nv12_texture_with_credit_policy(
        &mut self,
        texture: &ID3D11Texture2D,
        metadata: WindowsD3d11EncoderSubmissionMetadata,
        wait_for_future_credit: bool,
    ) -> std::result::Result<
        MediaFoundationD3d11EncoderProgress,
        MediaFoundationD3d11SubmissionFailure,
    > {
        let mut progress = MediaFoundationD3d11EncoderProgress::default();
        if self.drained {
            return Err(MediaFoundationD3d11SubmissionFailure::new(
                metadata,
                progress,
                anyhow!(
                    "Media Foundation NV12 DXGI encoder {:?} was already drained",
                    self.identity
                ),
            ));
        }
        if let Err(error) = self.validate_nv12_surface(texture) {
            return Err(MediaFoundationD3d11SubmissionFailure::new(
                metadata, progress, error,
            ));
        }
        let credit_result = if wait_for_future_credit {
            self.wait_for_input_credit(EVENT_TIMEOUT, &mut progress)
        } else {
            self.drain_release_callbacks(&mut progress);
            self.collect_available_events(&mut progress)
        };
        if let Err(error) = credit_result {
            return Err(MediaFoundationD3d11SubmissionFailure::new(
                metadata, progress, error,
            ));
        }
        if let Err(error) = self.ownership.reserve_submission(metadata) {
            return Err(MediaFoundationD3d11SubmissionFailure::from_contract(
                metadata, progress, error,
            ));
        }
        let (tracked_sample, sample) = match self.create_tracked_input_sample(texture, metadata) {
            Ok(sample) => sample,
            Err(error) => {
                let release = self
                    .ownership
                    .fail_process_input(metadata.lease_id)
                    .unwrap_or_else(|_| lease_release(metadata));
                return Err(MediaFoundationD3d11SubmissionFailure::with_release(
                    release, progress, error,
                ));
            }
        };
        let key_frame = key_frame_if_due(
            &self.transform,
            &self.key_frames,
            metadata.input_pts_100ns,
            &self.identity,
        );
        let process_input_started_at = Instant::now();
        let process_result = unsafe { self.transform.ProcessInput(0, &sample, 0) };
        progress.call_timings.process_input_micros = Some(elapsed_micros(process_input_started_at));
        if let Err(error) = process_result {
            let release = self
                .ownership
                .fail_process_input(metadata.lease_id)
                .unwrap_or_else(|_| lease_release(metadata));
            // The callback may run after these final application references are
            // dropped. The reservation has already been removed, so that late
            // callback is counted/ignored and cannot double-return the lease.
            drop(sample);
            drop(tracked_sample);
            self.drain_release_callbacks(&mut progress);
            return Err(MediaFoundationD3d11SubmissionFailure::with_release(
                release,
                progress,
                stage_windows_error(
                    "d3d11-process-input",
                    &error,
                    &self.identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                    &self.config.profile_label(),
                ),
            ));
        }
        self.ownership
            .commit_process_input(metadata.lease_id)
            .expect("successful ProcessInput must have one reserved lease");
        self.input_submitted_at
            .insert(metadata.lease_id, process_input_started_at);
        self.submitted_pts.push_back(metadata.input_pts_100ns);
        self.key_frames
            .submitted(metadata.input_pts_100ns, key_frame);
        // This is the ownership transfer point. No sample, buffer, attributes,
        // texture, or tracked-sample COM reference remains in application code.
        drop(sample);
        drop(tracked_sample);
        self.drain_release_callbacks(&mut progress);
        Ok(progress)
    }

    pub(crate) const fn is_drained(&self) -> bool {
        self.drained
    }

    pub(crate) fn poll(&mut self) -> Result<MediaFoundationD3d11EncoderProgress> {
        let mut progress = MediaFoundationD3d11EncoderProgress::default();
        self.drain_release_callbacks(&mut progress);
        if !self.drained {
            self.collect_available_events(&mut progress)?;
        }
        self.drain_release_callbacks(&mut progress);
        Ok(progress)
    }

    pub(crate) fn drain(
        &mut self,
        timeout: Duration,
    ) -> Result<MediaFoundationD3d11EncoderProgress> {
        if self.drained {
            let mut progress = MediaFoundationD3d11EncoderProgress::default();
            self.drain_release_callbacks(&mut progress);
            return Ok(progress);
        }
        // #1527: hand back every frame the transform already accepted before
        // asking it to drain. A COMMAND_DRAIN sent while the NVIDIA MFT is
        // still encoding a frame can block inside the transform for ~5 s.
        let mut progress = MediaFoundationD3d11EncoderProgress::default();
        self.collect_available_events(&mut progress)?;
        let owed_wait_started_at = Instant::now();
        while pre_drain_wait_continues(self.submitted_pts.len(), owed_wait_started_at.elapsed()) {
            thread::sleep(EVENT_POLL_INTERVAL);
            self.collect_available_events(&mut progress)?;
        }
        let waited_for_owed = owed_wait_started_at.elapsed();
        let owed_at_drain = self.submitted_pts.len();
        let now_micros = self.now_micros();
        self.ownership
            .begin_drain(now_micros, duration_micros(timeout))?;
        let drain_messages_started_at = Instant::now();
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-end-of-stream",
                        &error,
                        &self.identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &self.config.profile_label(),
                    )
                })?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-drain-command",
                        &error,
                        &self.identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &self.config.profile_label(),
                    )
                })?;
        }
        let drain_messages_took = drain_messages_started_at.elapsed();
        if drain_messages_took >= SLOW_DRAIN_MESSAGES {
            tracing::warn!(
                encoder = %self.identity,
                took_ms = drain_messages_took.as_millis() as u64,
                owed_frames = owed_at_drain,
                waited_for_owed_ms = waited_for_owed.as_millis() as u64,
                "The Media Foundation encoder blocked on its drain request (#1527)"
            );
        }

        loop {
            self.drain_release_callbacks(&mut progress);
            while let Some(event_type) = self.next_event()? {
                if event_type == METransformHaveOutput.0 as u32 {
                    progress.encoded_frames.extend(self.process_one_output()?);
                } else if event_type == METransformDrainComplete.0 as u32 {
                    self.ownership.note_transform_drain_complete()?;
                }
            }
            self.drain_release_callbacks(&mut progress);
            // Once the transform has drained and every submitted frame has its
            // output, nothing more can come out. A surface it still references
            // (NVIDIA keeps its last input) returns at teardown, where the
            // runtime drops the encoder before that lease's ticket.
            if self.ownership.transform_drain_completed() && self.submitted_pts.is_empty() {
                let retained = self.ownership.close_drain_with_transform_retained()?;
                if retained > 0 {
                    tracing::info!(
                        "{} still references {retained} input surface(s) after its drain; they return when the encoder is torn down",
                        self.identity
                    );
                }
                self.drained = true;
                return Ok(progress);
            }
            match self.ownership.drain_status(self.now_micros())? {
                WindowsD3d11EncoderWaitStatus::Complete => {
                    ensure!(
                        self.submitted_pts.is_empty(),
                        "Media Foundation probe stage=d3d11-drain encoder={:?} input=NV12 profile={}: transform completed with {} pending output timestamps",
                        self.identity,
                        self.config.profile_label(),
                        self.submitted_pts.len()
                    );
                    self.drained = true;
                    return Ok(progress);
                }
                WindowsD3d11EncoderWaitStatus::Pending { .. } => {
                    thread::sleep(EVENT_POLL_INTERVAL);
                }
            }
        }
    }

    /// Flushes the MFT and then waits only for tracked-sample callbacks. A
    /// timeout never force-recycles a lease retained by the transform.
    pub(crate) fn flush(
        &mut self,
        timeout: Duration,
    ) -> Result<Vec<WindowsD3d11EncoderLeaseRelease>> {
        let mut progress = MediaFoundationD3d11EncoderProgress::default();
        if self.drained {
            self.drain_release_callbacks(&mut progress);
            return Ok(progress.released_leases);
        }
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)
                .map_err(|error| {
                    stage_windows_error(
                        "d3d11-flush-command",
                        &error,
                        &self.identity,
                        Some(MediaFoundationInputSubtype::Nv12),
                        &self.config.profile_label(),
                    )
                })?;
        }
        self.ownership
            .begin_flush(self.now_micros(), duration_micros(timeout))?;
        loop {
            self.drain_release_callbacks(&mut progress);
            match self.ownership.flush_status(self.now_micros())? {
                WindowsD3d11EncoderWaitStatus::Complete => {
                    self.submitted_pts.clear();
                    self.drained = true;
                    return Ok(progress.released_leases);
                }
                WindowsD3d11EncoderWaitStatus::Pending { .. } => {
                    thread::sleep(EVENT_POLL_INTERVAL);
                }
            }
        }
    }

    fn validate_nv12_surface(&self, texture: &ID3D11Texture2D) -> Result<()> {
        let mut descriptor = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut descriptor) };
        validate_nv12_surface_descriptor(&self.config, &descriptor)?;
        let texture_device: ID3D11Device = unsafe { texture.GetDevice() }
            .context("NV12 encoder surface did not expose its D3D11 device")?;
        let texture_identity: IUnknown = texture_device
            .cast()
            .context("NV12 encoder surface device did not expose IUnknown")?;
        ensure!(
            Interface::as_raw(&texture_identity) == Interface::as_raw(&*self.authority_device),
            "Media Foundation probe stage=d3d11-device-identity encoder={:?} input=NV12 profile={}: surface belongs to a different D3D11 device",
            self.identity,
            self.config.profile_label()
        );
        Ok(())
    }

    fn create_tracked_input_sample(
        &self,
        texture: &ID3D11Texture2D,
        metadata: WindowsD3d11EncoderSubmissionMetadata,
    ) -> Result<(IMFTrackedSample, IMFSample)> {
        let buffer = unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false) }
            .context("MFCreateDXGISurfaceBuffer rejected the NV12 texture")?;
        let tracked_sample =
            unsafe { MFCreateTrackedSample() }.context("MFCreateTrackedSample failed")?;
        let sample: IMFSample = tracked_sample
            .cast()
            .context("IMFTrackedSample did not expose IMFSample")?;
        unsafe {
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(metadata.input_pts_100ns)?;
            sample.SetSampleDuration(metadata.duration_100ns)?;
        }
        let mut state = None;
        unsafe { MFCreateAttributes(&mut state, 3) }
            .context("tracked-sample state attribute creation failed")?;
        let state = state.context("MFCreateAttributes returned no tracked-sample state")?;
        unsafe {
            state.SetUINT64(&TRACKED_SAMPLE_GENERATION_KEY, metadata.generation)?;
            state.SetUINT64(&TRACKED_SAMPLE_ROLE_KEY, encoder_role_value(metadata.role))?;
            state.SetUINT64(&TRACKED_SAMPLE_LEASE_KEY, metadata.lease_id)?;
        }
        let state_unknown: IUnknown = state
            .cast()
            .context("tracked-sample attributes did not expose IUnknown")?;
        unsafe {
            tracked_sample.SetAllocator(&*self.release_callback, &state_unknown)?;
        }
        drop(state_unknown);
        drop(state);
        drop(buffer);
        Ok((tracked_sample, sample))
    }

    fn wait_for_input_credit(
        &mut self,
        timeout: Duration,
        progress: &mut MediaFoundationD3d11EncoderProgress,
    ) -> Result<()> {
        if self.ownership.has_input_credit() {
            return Ok(());
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            self.drain_release_callbacks(progress);
            match self.next_event()? {
                Some(event_type) if event_type == METransformNeedInput.0 as u32 => {
                    self.ownership.note_input_credit()?;
                    return Ok(());
                }
                Some(event_type) if event_type == METransformHaveOutput.0 as u32 => {
                    progress.encoded_frames.extend(self.process_one_output()?);
                }
                Some(_) => {}
                None => thread::sleep(EVENT_POLL_INTERVAL),
            }
        }
        bail!(
            "Media Foundation probe stage=d3d11-need-input encoder={:?} input=NV12 profile={}: no input credit within {}ms",
            self.identity,
            self.config.profile_label(),
            timeout.as_millis()
        )
    }

    fn collect_available_events(
        &mut self,
        progress: &mut MediaFoundationD3d11EncoderProgress,
    ) -> Result<()> {
        while let Some(event_type) = self.next_event()? {
            if event_type == METransformHaveOutput.0 as u32 {
                let started_at = Instant::now();
                let output = self.process_one_output();
                progress
                    .call_timings
                    .observe_process_output(elapsed_micros(started_at));
                progress.encoded_frames.extend(output?);
            } else if event_type == METransformNeedInput.0 as u32 {
                self.ownership.note_input_credit()?;
            }
        }
        Ok(())
    }

    fn next_event(&mut self) -> Result<Option<u32>> {
        let event = match self.event_watch.next(&self.events) {
            Ok(Some(event)) => event,
            Ok(None) => return Ok(None),
            Err(error) => {
                return Err(stage_windows_error(
                    "d3d11-get-event",
                    &error,
                    &self.identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                    &self.config.profile_label(),
                ));
            }
        };
        let status = unsafe { event.GetStatus() }.map_err(|error| {
            stage_windows_error(
                "d3d11-event-status",
                &error,
                &self.identity,
                Some(MediaFoundationInputSubtype::Nv12),
                &self.config.profile_label(),
            )
        })?;
        if status.is_err() {
            return Err(stage_error(
                "d3d11-event-status",
                status,
                &self.identity,
                Some(MediaFoundationInputSubtype::Nv12),
                &self.config.profile_label(),
            ));
        }
        unsafe { event.GetType() }
            .map_err(|error| {
                stage_windows_error(
                    "d3d11-event-type",
                    &error,
                    &self.identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                    &self.config.profile_label(),
                )
            })
            .map(Some)
    }

    /// See [`MediaFoundationH264Encoder::process_one_output`]: `Ok(None)` is a
    /// handled stream change that waits for the next HaveOutput event.
    fn process_one_output(&mut self) -> Result<Option<MediaFoundationEncodedFrame>> {
        let profile_label = self.config.profile_label();
        let stream_info = unsafe { self.transform.GetOutputStreamInfo(0) }.map_err(|error| {
            stage_windows_error(
                "d3d11-output-stream-info",
                &error,
                &self.identity,
                Some(MediaFoundationInputSubtype::Nv12),
                &profile_label,
            )
        })?;
        let transform_provides_sample = stream_info.dwFlags
            & ((MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                as u32)
            != 0;
        let supplied_sample = if transform_provides_sample {
            None
        } else {
            let sample = unsafe { MFCreateSample() }?;
            let buffer = unsafe { MFCreateMemoryBuffer(stream_info.cbSize.max(1)) }?;
            unsafe { sample.AddBuffer(&buffer) }?;
            Some(sample)
        };
        let mut output_buffer = MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(supplied_sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        };
        let mut status = 0_u32;
        let process_result = unsafe {
            self.transform
                .ProcessOutput(0, std::slice::from_mut(&mut output_buffer), &mut status)
        };
        let sample = unsafe { ManuallyDrop::take(&mut output_buffer.pSample) };
        let _events = unsafe { ManuallyDrop::take(&mut output_buffer.pEvents) };
        match process_result {
            Ok(()) => self.stream_changes.output_produced(),
            Err(error)
                if is_mf_stream_change(error.code())
                    && self.stream_changes.allows_renegotiation() =>
            {
                let attempt = self.stream_changes.renegotiated();
                tracing::info!(
                    "Media Foundation D3D11 encoder {:?} requested output-type renegotiation (attempt {}/{}); re-selecting output type and waiting for the next HaveOutput",
                    self.identity,
                    attempt,
                    MFT_STREAM_CHANGE_MAX_RENEGOTIATIONS
                );
                renegotiate_mft_output_type(
                    &self.transform,
                    &self.config,
                    &self.identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                )?;
                self.sequence_header.clear();
                return Ok(None);
            }
            Err(error) => {
                return Err(stage_windows_error(
                    "d3d11-process-output",
                    &error,
                    &self.identity,
                    Some(MediaFoundationInputSubtype::Nv12),
                    &profile_label,
                ));
            }
        }
        let sample = sample.context("Media Foundation HaveOutput event returned no sample")?;
        let pts = unsafe { sample.GetSampleTime() }.map_err(|error| {
            stage_windows_error(
                "d3d11-output-timestamp",
                &error,
                &self.identity,
                Some(MediaFoundationInputSubtype::Nv12),
                &self.config.profile_label(),
            )
        })?;
        let expected_pts = self.submitted_pts.pop_front().with_context(|| {
            format!(
                "Media Foundation D3D11 encoder {:?} produced output without a submitted timestamp",
                self.identity
            )
        })?;
        ensure!(
            pts == expected_pts,
            "Media Foundation probe stage=d3d11-timestamp-order encoder={:?} input=NV12 profile={}: expected PTS {}, got {}",
            self.identity,
            self.config.profile_label(),
            expected_pts,
            pts
        );
        if let Some(last) = self.last_output_pts {
            ensure!(
                pts > last,
                "Media Foundation probe stage=d3d11-timestamp-regression encoder={:?} input=NV12 profile={}: output PTS {} followed {}",
                self.identity,
                self.config.profile_label(),
                pts,
                last
            );
        }
        self.last_output_pts = Some(pts);
        let _ = self.ownership.note_output(pts);
        let duration = unsafe { sample.GetSampleDuration() }
            .unwrap_or_else(|_| scheduled_duration_100ns(0, self.config.fps).unwrap_or(1));
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }?;
        let encoded = copy_media_buffer(&buffer)?;
        let mut bytes = normalize_annex_b(encoded)?;
        if self.sequence_header.is_empty()
            && let Ok(output_type) = unsafe { self.transform.GetOutputCurrentType(0) }
        {
            self.sequence_header = media_type_sequence_header(&output_type).unwrap_or_default();
        }
        let contains_idr = annex_b_contains_nal_type(&bytes, 5);
        if contains_idr && !annex_b_has_parameter_sets(&bytes) {
            ensure!(
                annex_b_has_parameter_sets(&self.sequence_header),
                "Media Foundation probe stage=d3d11-sequence-header encoder={:?} input=NV12 profile={}: IDR had no SPS/PPS and MF_MT_MPEG_SEQUENCE_HEADER was unusable",
                self.identity,
                self.config.profile_label()
            );
            let mut with_header = Vec::with_capacity(self.sequence_header.len() + bytes.len());
            with_header.extend_from_slice(&self.sequence_header);
            with_header.extend_from_slice(&bytes);
            bytes = with_header;
        }
        if contains_idr {
            self.key_frames.key_frame_out(pts, self.submitted_pts.len());
        }
        let frame_index = frame_index_from_100ns(pts, self.config.fps)?;
        Ok(Some(MediaFoundationEncodedFrame {
            frame_index,
            pts_100ns: pts,
            duration_100ns: duration,
            bytes,
        }))
    }

    fn drain_release_callbacks(&mut self, progress: &mut MediaFoundationD3d11EncoderProgress) {
        while let Ok(callback) = self.release_receiver.try_recv() {
            if let WindowsD3d11EncoderReleaseDisposition::Released(release) =
                self.ownership.release_callback(callback)
            {
                if let Some(submitted_at) = self.input_submitted_at.remove(&release.lease_id) {
                    let timings = &mut progress.call_timings;
                    timings.input_releases = timings.input_releases.saturating_add(1);
                    timings.input_hold_max_micros = timings
                        .input_hold_max_micros
                        .max(elapsed_micros(submitted_at));
                }
                progress.released_leases.push(release);
            }
        }
    }

    fn now_micros(&self) -> u64 {
        u64::try_from(self.started_at.elapsed().as_micros()).unwrap_or(u64::MAX)
    }
}

fn encoder_role_value(role: WindowsD3d11EncoderRole) -> u64 {
    match role {
        WindowsD3d11EncoderRole::Record => 1,
        WindowsD3d11EncoderRole::Stream => 2,
    }
}

fn lease_release(
    metadata: WindowsD3d11EncoderSubmissionMetadata,
) -> WindowsD3d11EncoderLeaseRelease {
    WindowsD3d11EncoderLeaseRelease {
        generation: metadata.generation,
        role: metadata.role,
        lease_id: metadata.lease_id,
    }
}

fn duration_micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

fn validate_nv12_surface_descriptor(
    config: &MediaFoundationEncoderConfig,
    descriptor: &D3D11_TEXTURE2D_DESC,
) -> Result<()> {
    ensure!(
        descriptor.Format == DXGI_FORMAT_NV12,
        "Media Foundation D3D11 input requires DXGI_FORMAT_NV12, got {:?}",
        descriptor.Format
    );
    ensure!(
        descriptor.Width == config.width && descriptor.Height == config.height,
        "Media Foundation D3D11 input expected {}x{}, got {}x{}",
        config.width,
        config.height,
        descriptor.Width,
        descriptor.Height
    );
    ensure!(
        descriptor.ArraySize == 1 && descriptor.MipLevels == 1 && descriptor.SampleDesc.Count == 1,
        "Media Foundation D3D11 input requires one non-multisampled 2D subresource (array={}, mips={}, samples={})",
        descriptor.ArraySize,
        descriptor.MipLevels,
        descriptor.SampleDesc.Count
    );
    Ok(())
}

/// The encoder makes a key frame every this many frames: two seconds of them.
fn key_frame_every_frames(config: &MediaFoundationEncoderConfig) -> u32 {
    config.fps.saturating_mul(2)
}

/// Asks for the next input to become a key frame when a stall left the last one
/// two seconds behind. An encoder that cannot do it goes on by its own count.
fn key_frame_if_due(
    transform: &IMFTransform,
    key_frames: &KeyFrameLimit,
    pts: i64,
    identity: &str,
) -> bool {
    if !key_frames.is_due(pts) {
        return false;
    }
    let asked = transform.cast::<ICodecAPI>().and_then(|codec_api| unsafe {
        codec_api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &variant_u32(1))
    });
    if let Err(error) = &asked {
        tracing::debug!(
            "Media Foundation encoder {identity:?} takes no key frame request after a stall: {error}"
        );
    }
    asked.is_ok()
}

/// What this encoder made of the key frames it was asked for, once at its end:
/// no test machine has a real one.
fn log_key_frame_requests(key_frames: &KeyFrameLimit, identity: &str) {
    if key_frames.asked() > 0 {
        tracing::info!(
            asked = key_frames.asked(),
            answered = key_frames.answered(),
            count_went_on = key_frames.count_went_on(),
            "Media Foundation encoder {identity:?} was asked for a key frame after a stall."
        );
    }
}

fn configure_codec_api(
    transform: &IMFTransform,
    config: &MediaFoundationEncoderConfig,
    identity: &str,
    input_subtype: MediaFoundationInputSubtype,
) -> Result<()> {
    let codec_api: ICodecAPI = transform.cast().map_err(|error| {
        stage_windows_error(
            "codec-api",
            &error,
            identity,
            Some(input_subtype),
            &config.profile_label(),
        )
    })?;
    let profile = config.profile_label();
    let settings = [
        (
            &CODECAPI_AVEncCommonRealTime,
            variant_bool(true),
            "real-time",
        ),
        (
            &CODECAPI_AVEncCommonLowLatency,
            variant_bool(config.low_latency),
            "low-latency",
        ),
        (
            &CODECAPI_AVEncMPVDefaultBPictureCount,
            variant_u32(0),
            "b-frame-count",
        ),
        (
            &CODECAPI_AVEncMPVGOPSize,
            variant_u32(key_frame_every_frames(config)),
            "gop-size",
        ),
        (
            &CODECAPI_AVEncCommonRateControlMode,
            variant_u32(eAVEncCommonRateControlMode_CBR.0 as u32),
            "rate-control",
        ),
        (
            &CODECAPI_AVEncCommonMeanBitRate,
            variant_u32(config.bitrate_kbps.saturating_mul(1_000)),
            "mean-bitrate",
        ),
    ];
    for (key, value, label) in settings {
        if unsafe { codec_api.IsSupported(key) }.is_ok() {
            unsafe { codec_api.SetValue(key, &value) }.map_err(|error| {
                stage_windows_error(
                    &format!("codec-api-{label}"),
                    &error,
                    identity,
                    Some(input_subtype),
                    &profile,
                )
            })?;
        }
    }
    Ok(())
}

fn variant_bool(value: bool) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BOOL,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 {
                    boolVal: VARIANT_BOOL::from(value),
                },
            }),
        },
    }
}

fn variant_u32(value: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { ulVal: value },
            }),
        },
    }
}

/// Microsoft's teardown contract for asynchronous MFTs ("Asynchronous MFTs" →
/// shutting down): stop streaming, then `IMFShutdown::Shutdown` on the MFT
/// itself so it shuts down its event queue and stops its internal work-queue
/// items BEFORE the last reference is released.
///
/// Without the explicit Shutdown, the NVIDIA H.264 MFT keeps an internal
/// RTWorkQ work item in flight after release: minidump 2026-10-23 (0.9.147)
/// shows `nvEncMFTH264x.dll` → `RTWorkQ.dll` → `mfplat.dll` writing through a
/// null pointer ~0.8 s after a cancelled recording's encoder was dropped.
/// A session cancelled before draining also gets a flush, so no queued input
/// survives into Shutdown. Every call is best-effort; errors are ignored
/// because the encoder is going away regardless.
unsafe fn shutdown_async_transform(transform: &IMFTransform, drained: bool) {
    unsafe {
        stop_async_transform_streaming(transform, drained);
        if let Ok(shutdown) = transform.cast::<IMFShutdown>() {
            let _ = shutdown.Shutdown();
        }
    }
}

unsafe fn stop_async_transform_streaming(transform: &IMFTransform, drained: bool) {
    unsafe {
        if !drained {
            let _ = transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
        let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
        let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
    }
}

/// How long a stopped hardware MFT stays fully alive before its final
/// Shutdown/ShutdownObject/Release. Session-stop teardown of the NVIDIA async
/// H.264 MFT crashed 0.7-3.5 s later on the MFT's own RTWorkQ work item
/// (`nvEncMFTH264x.dll` -> `RTWorkQ.dll` -> `mfplat.dll`, null+0x24 write;
/// minidumps 2026-10-23, 0.9.147), even with the documented IMFShutdown
/// sequence. Streaming is stopped immediately; only the destruction waits,
/// so a straggling driver work item runs against a live object.
const RETIRED_TRANSFORM_GRACE: Duration = Duration::from_secs(15);

/// Each retired MFT keeps its NVENC session open for the whole grace, and a
/// consumer NVIDIA driver caps concurrent sessions (12 on the GTX 1650 SUPER
/// dev box, driver 617), so back-to-back takes plus the replay ring exhaust
/// it. When a new activation is refused for that reason, retired MFTs older
/// than this are destroyed early: past every observed straggler (0.7-3.5 s).
const RETIRED_TRANSFORM_PRESSURE_MIN_AGE: Duration = Duration::from_secs(5);

struct RetiredTransform {
    retired_at: Instant,
    activation: IMFActivate,
    events: IMFMediaEventGenerator,
    transform: IMFTransform,
    d3d11_input: Option<D3D11SurfaceInput>,
    d3d11_cpu_upload: Option<D3D11CpuUploadInput>,
}

// SAFETY: async MFTs, their activation and event generator are free-threaded
// MTA objects (the process holds the MTA for its lifetime, see
// windows_com_lifetime.rs), and D3D11 objects are free-threaded for
// AddRef/Release. The reaper only shuts down and releases them.
unsafe impl Send for RetiredTransform {}

impl RetiredTransform {
    fn destroy(self) {
        unsafe {
            if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
            let _ = self.activation.ShutdownObject();
        }
        drop(self.events);
        drop(self.transform);
        drop(self.activation);
        drop(self.d3d11_input);
        drop(self.d3d11_cpu_upload);
    }
}

/// Retired MFTs in retirement order (every item gets the same grace).
struct RetiredTransformQueue {
    items: std::sync::Mutex<VecDeque<RetiredTransform>>,
    changed: std::sync::Condvar,
}

fn retired_transform_queue() -> Option<&'static RetiredTransformQueue> {
    static QUEUE: std::sync::OnceLock<Option<RetiredTransformQueue>> = std::sync::OnceLock::new();
    QUEUE
        .get_or_init(|| {
            std::thread::Builder::new()
                .name("videorc-mft-reaper".to_string())
                .spawn(|| {
                    if let Some(queue) = retired_transform_queue() {
                        reap_retired_transforms(queue);
                    }
                })
                .ok()
                .map(|_| RetiredTransformQueue {
                    items: std::sync::Mutex::new(VecDeque::new()),
                    changed: std::sync::Condvar::new(),
                })
        })
        .as_ref()
}

fn reap_retired_transforms(queue: &RetiredTransformQueue) {
    let mut items = queue
        .items
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        let release_at = items
            .front()
            .map(|retired| retired.retired_at + RETIRED_TRANSFORM_GRACE);
        match release_at {
            Some(release_at) if release_at <= Instant::now() => {
                if let Some(retired) = items.pop_front() {
                    drop(items);
                    retired.destroy();
                    items = queue
                        .items
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            }
            Some(release_at) => {
                let wait = release_at.saturating_duration_since(Instant::now());
                items = queue
                    .changed
                    .wait_timeout(items, wait)
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .0;
            }
            None => {
                items = queue
                    .changed
                    .wait(items)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }
}

fn retire_transform(retired: RetiredTransform) {
    match retired_transform_queue() {
        Some(queue) => {
            queue
                .items
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push_back(retired);
            queue.changed.notify_all();
        }
        // No reaper thread: fall back to immediate destruction.
        None => retired.destroy(),
    }
}

/// Destroys, on the calling thread, every retired MFT retired at least
/// `RETIRED_TRANSFORM_PRESSURE_MIN_AGE` ago, so their encoder sessions are
/// free for a new activation. Returns how many were destroyed.
fn reap_retired_transforms_under_pressure() -> usize {
    let Some(queue) = retired_transform_queue() else {
        return 0;
    };
    let now = Instant::now();
    let reaped = {
        let mut items = queue
            .items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut reaped = Vec::new();
        while items.front().is_some_and(|retired| {
            now.saturating_duration_since(retired.retired_at) >= RETIRED_TRANSFORM_PRESSURE_MIN_AGE
        }) {
            reaped.extend(items.pop_front());
        }
        reaped
    };
    let count = reaped.len();
    for retired in reaped {
        retired.destroy();
    }
    queue.changed.notify_all();
    count
}

/// When every activation was refused because the GPU had no free encoder
/// session, frees the sessions retired MFTs still hold and says whether a
/// retry can succeed.
fn retry_after_encoder_session_exhaustion(failure: &str, profile: &str) -> bool {
    if !crate::windows_mf_rejections::is_encoder_session_exhaustion(failure) {
        return false;
    }
    let reaped = reap_retired_transforms_under_pressure();
    tracing::warn!(
        "Media Foundation hardware H.264 activation for {profile} found no free GPU encoder session; released {reaped} retired encoder(s) early{}",
        if reaped == 0 { "" } else { " and retrying" }
    );
    reaped > 0
}

impl Drop for MediaFoundationH264Encoder {
    fn drop(&mut self) {
        log_key_frame_requests(&self.key_frames, &self.identity);
        unsafe {
            stop_async_transform_streaming(&self.transform, self.drained);
            retire_transform(RetiredTransform {
                retired_at: Instant::now(),
                activation: ManuallyDrop::take(&mut self.activation),
                events: ManuallyDrop::take(&mut self.events),
                transform: ManuallyDrop::take(&mut self.transform),
                d3d11_input: self.d3d11_input.take(),
                d3d11_cpu_upload: self.d3d11_cpu_upload.take(),
            });
            if self.mf_started {
                let _ = MFShutdown();
                self.mf_started = false;
            }
            if self.com_started {
                CoUninitialize();
                self.com_started = false;
            }
        }
    }
}

impl Drop for MediaFoundationD3d11H264Encoder {
    fn drop(&mut self) {
        log_key_frame_requests(&self.key_frames, &self.identity);
        unsafe {
            shutdown_async_transform(&self.transform, self.drained);
            // It may hold an event nobody read, and Media Foundation and COM
            // must still be up when that is released.
            ManuallyDrop::drop(&mut self.event_watch);
            let activation = ManuallyDrop::take(&mut self.activation);
            let events = ManuallyDrop::take(&mut self.events);
            let transform = ManuallyDrop::take(&mut self.transform);
            let device_manager = ManuallyDrop::take(&mut self.device_manager);
            let authority_device = ManuallyDrop::take(&mut self.authority_device);
            let release_callback = ManuallyDrop::take(&mut self.release_callback);
            let _ = activation.ShutdownObject();
            drop(events);
            drop(transform);

            // Transform teardown can synchronously release its final tracked
            // samples. Apply those scalar callbacks before dropping the
            // callback object; never synthesize releases for anything retained.
            let mut progress = MediaFoundationD3d11EncoderProgress::default();
            self.drain_release_callbacks(&mut progress);

            drop(activation);
            drop(device_manager);
            drop(authority_device);
            drop(release_callback);
            if self.mf_started {
                let _ = MFShutdown();
                self.mf_started = false;
            }
            if self.com_started {
                CoUninitialize();
                self.com_started = false;
            }
        }
    }
}

/// Diagnostic inventory only; no activation or cache/selection side effects.
pub fn diagnostic_inventory() -> Result<Vec<crate::windows_mf_probe::EncoderIdentity>> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
        unsafe {
            CoUninitialize();
        }
        return Err(error.into());
    }
    let result = (|| {
        let activations =
            enumerate_hardware_h264_activations_allow_empty("diagnostic inventory", true)?;
        ensure!(
            activations.len() <= 8,
            "MF diagnostic inventory exceeds eight encoder limit"
        );
        activations
            .iter()
            .enumerate()
            .map(|(index, activation)| {
                let luid = activation_adapter_luid(activation)?;
                let adapter = luid.and_then(|luid| dxgi_adapter_for_luid(luid).ok());
                let description = adapter
                    .as_ref()
                    .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok())
                    .map(|desc| {
                        String::from_utf16_lossy(&desc.Description)
                            .trim_end_matches('\0')
                            .to_string()
                    });
                let driver_version = adapter
                    .as_ref()
                    .and_then(|adapter| {
                        unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.ok()
                    })
                    .map(|version| {
                        format!(
                            "{}.{}.{}.{}",
                            (version >> 48) & 0xffff,
                            (version >> 32) & 0xffff,
                            (version >> 16) & 0xffff,
                            version & 0xffff
                        )
                    });
                Ok(crate::windows_mf_probe::EncoderIdentity {
                    index,
                    name: activation_name(activation)?,
                    adapter_luid: luid.map(|luid| format!("{luid:016x}")),
                    adapter_description: description,
                    driver_version,
                })
            })
            .collect::<Result<Vec<_>>>()
    })();
    unsafe {
        let _ = MFShutdown();
        CoUninitialize();
    }
    result
}

/// Exact one-activation, one-subtype experiment. Shipping constructors pass no
/// diagnostic override and keep their existing selection behavior.
pub fn diagnostic_attempt(
    mut attempt: crate::windows_mf_probe::ProbeAttempt,
) -> crate::windows_mf_probe::ProbeAttempt {
    let measured = (|| -> Result<()> {
        let case = &attempt.case;
        let config = MediaFoundationEncoderConfig {
            width: case.width,
            height: case.height,
            fps: case.fps,
            bitrate_kbps: case.bitrate_kbps,
            low_latency: true,
            input_topology: if case.d3d11_upload {
                MediaFoundationInputTopology::Auto
            } else {
                MediaFoundationInputTopology::SystemMemory
            },
        };
        let mut encoder = MediaFoundationH264Encoder::new_with_optional_d3d11_texture(
            config.clone(),
            None,
            Some(&attempt),
        )?;
        attempt.actual_subtype = Some(encoder.input_subtype().label().into());
        attempt.actual_d3d11_upload = Some(encoder.d3d11_cpu_upload.is_some());
        attempt.actual_video_support = encoder
            .d3d11_cpu_upload
            .as_ref()
            .map(|input| input.actual_video_support);
        attempt.actual_multithread_protected = encoder
            .d3d11_cpu_upload
            .as_ref()
            .map(|input| input.actual_multithread_protected);
        ensure!(
            attempt.actual_subtype.as_deref() == Some(case.subtype.as_str()),
            "Diagnostic input subtype changed"
        );
        if case.d3d11_upload {
            ensure!(
                attempt.actual_video_support == Some(case.video_support)
                    && attempt.actual_multithread_protected == Some(case.multithread_protected),
                "Diagnostic device flags did not match requested flags"
            );
        }
        let frame_len = config.i420_len()?;
        let y_len = config.width as usize * config.height as usize;
        let mut frames = Vec::new();
        for index in 0..6 {
            let mut frame = vec![128; frame_len];
            frame[..y_len].fill(16 + index as u8);
            frames.extend(encoder.encode_frame(&frame, index)?);
        }
        frames.extend(encoder.drain(DRAIN_TIMEOUT)?);
        attempt.encoded_frames = frames.len() as u64;
        attempt.idr = frames
            .iter()
            .any(|frame| annex_b_contains_nal_type(&frame.bytes, 5));
        ensure!(
            attempt.idr && !frames.is_empty(),
            "stage=probe-output no IDR output"
        );
        Ok(())
    })();
    match measured {
        Ok(()) => {
            attempt.state = "encoded-idr".into();
            attempt.stage = "complete".into();
        }
        Err(error) => {
            let reason = format!("{error:#}");
            attempt.state = "rejected".into();
            attempt.stage = reason
                .split("stage=")
                .nth(1)
                .and_then(|tail| tail.split_whitespace().next())
                .unwrap_or("unknown")
                .to_string();
            attempt.hresult = reason
                .split("HRESULT=")
                .nth(1)
                .and_then(|tail| tail.split_whitespace().next())
                .map(str::to_owned);
            attempt.reason = Some(reason.chars().take(2048).collect());
        }
    }
    attempt
}

/// Probes the hardware H.264 MFT for `config`, walking the input topology
/// ladder (plan 065, B2) and, inside each topology, the Intel bitrate ladder.
/// The first combination that produces an IDR wins; its topology and bitrate
/// are what the session must encode with. `stop` ends it at the next frame:
/// a background check gives way to a session that starts.
pub fn probe_hardware_encoder(
    config: MediaFoundationEncoderConfig,
    stop: &AtomicBool,
) -> Result<MediaFoundationProbe> {
    let mut failures: Vec<(MediaFoundationInputTopology, anyhow::Error)> = Vec::new();
    for topology in MediaFoundationInputTopology::LADDER {
        let candidate = MediaFoundationEncoderConfig {
            input_topology: topology,
            ..config.clone()
        };
        match probe_hardware_encoder_bitrates(candidate, stop) {
            Ok(mut probe) => {
                probe.passed_after_slow_topology = failures.iter().any(|(_, error)| {
                    crate::windows_mf_rejections::is_slow_answer(&format!("{error:#}"))
                });
                if let Some((_, first)) = failures.first() {
                    tracing::warn!(
                        "Media Foundation hardware probe passed with {} input after {} input failed: {first:#}",
                        topology.label(),
                        failures
                            .iter()
                            .map(|(failed, _)| failed.label())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
                return Ok(probe);
            }
            Err(error) => failures.push((topology, error)),
        }
    }
    let attempts = failures
        .into_iter()
        .map(|(topology, error)| (topology, format!("{error:#}")))
        .collect::<Vec<_>>();
    Err(anyhow!(
        crate::windows_d3d11_encoder_contract::compact_media_foundation_probe_failures(
            (config.width, config.height, config.fps, config.bitrate_kbps),
            &attempts
        )
    ))
}

fn probe_hardware_encoder_bitrates(
    config: MediaFoundationEncoderConfig,
    stop: &AtomicBool,
) -> Result<MediaFoundationProbe> {
    // Iris Xe iGPUs can E_UNEXPECTED at 1080p30 / 6000 CBR (see support bundle
    // 20260826-190155Z). Retry the probe with the AI-recommended fallback
    // bitrates before we abandon hardware for CPU encoding.
    let fallback_bitrates = probe_fallback_bitrates(config.bitrate_kbps);
    let mut last_error: Option<anyhow::Error> = None;
    for &bitrate in &fallback_bitrates {
        let candidate = MediaFoundationEncoderConfig {
            bitrate_kbps: bitrate,
            ..config.clone()
        };
        match try_probe_once(candidate, stop) {
            Ok(probe) => {
                if bitrate != config.bitrate_kbps {
                    tracing::warn!(
                        "Media Foundation hardware probe succeeded on Intel fallback bitrate {bitrate} kbps (original {} kbps rejected with E_UNEXPECTED); recording will use {bitrate} kbps for hardware",
                        config.bitrate_kbps
                    );
                }
                return Ok(probe);
            }
            Err(error) => {
                let is_e_unexpected = error.to_string().contains("HRESULT=0x8000FFFF");
                if !is_e_unexpected || bitrate == *fallback_bitrates.last().unwrap() {
                    // Either not the Intel E_UNEXPECTED case, or we've exhausted
                    // the ladder — bubble the original (or last) error up so
                    // recording.rs can fall back to software with an annotated
                    // reason.
                    if bitrate != config.bitrate_kbps {
                        tracing::warn!(
                            "Media Foundation hardware probe fallback at {bitrate} kbps also failed: {error:#}"
                        );
                    }
                    last_error = Some(error);
                    if !is_e_unexpected {
                        break;
                    }
                } else {
                    tracing::warn!(
                        "Media Foundation hardware probe at {} kbps failed with E_UNEXPECTED, retrying at {next} kbps: {error:#}",
                        bitrate,
                        next = fallback_bitrates[fallback_bitrates
                            .iter()
                            .position(|&b| b == bitrate)
                            .unwrap()
                            + 1]
                    );
                    last_error = Some(error);
                }
            }
        }
    }
    Err(last_error.unwrap())
}

fn probe_fallback_bitrates(requested: u32) -> Vec<u32> {
    // Fix 2 from the Intel report: CBR allocations at 6000 can be rejected
    // by Iris Xe MFTs. Walk down through the recommended fallbacks.
    let mut candidates = vec![requested];
    if requested >= 6000 {
        for &alt in &[5500_u32, 5000_u32] {
            if !candidates.contains(&alt) {
                candidates.push(alt);
            }
        }
    } else if requested > 5000 && !candidates.contains(&5000) {
        candidates.push(5000);
    }
    candidates
}

fn try_probe_once(
    config: MediaFoundationEncoderConfig,
    stop: &AtomicBool,
) -> Result<MediaFoundationProbe> {
    let go_on = || {
        ensure!(
            !stop.load(Ordering::Acquire),
            "the encoder check was stopped"
        );
        Ok(())
    };
    go_on()?;
    let frame_len = config.i420_len()?;
    let mut encoder = MediaFoundationH264Encoder::new(config.clone())?;
    let identity = encoder.identity().to_string();
    let input_subtype = encoder.input_subtype();
    let mut frames = Vec::new();
    for frame_index in 0..config.fps.clamp(3, 6) as u64 {
        go_on()?;
        let mut i420 = vec![0x10; frame_len];
        let y_len = usize::try_from(u64::from(config.width) * u64::from(config.height))?;
        i420[..y_len].fill(16_u8.saturating_add(frame_index as u8));
        i420[y_len..].fill(128);
        frames.extend(encoder.encode_frame(&i420, frame_index)?);
    }
    go_on()?;
    frames.extend(encoder.drain(DRAIN_TIMEOUT)?);
    ensure!(
        !frames.is_empty(),
        "Media Foundation hardware probe produced no H.264 output for {}",
        config.profile_label()
    );
    ensure!(
        frames
            .iter()
            .any(|frame| annex_b_contains_nal_type(&frame.bytes, 5)),
        "Media Foundation hardware probe produced no IDR for {}",
        config.profile_label()
    );
    Ok(MediaFoundationProbe {
        encoder_identity: identity,
        input_subtype,
        frames,
        effective_bitrate_kbps: config.bitrate_kbps,
        input_topology: config.input_topology,
        passed_after_slow_topology: false,
    })
}

fn enumerate_hardware_h264_activations(profile: &str) -> Result<Vec<IMFActivate>> {
    enumerate_hardware_h264_activations_allow_empty(profile, false)
}

fn enumerate_hardware_h264_activations_allow_empty(
    profile: &str,
    allow_empty: bool,
) -> Result<Vec<IMFActivate>> {
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let flags = MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);
    let mut raw: *mut Option<IMFActivate> = ptr::null_mut();
    let mut count = 0_u32;
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            None,
            Some(&output),
            &mut raw,
            &mut count,
        )
        .map_err(|error| stage_windows_error("enumerate", &error, "<none>", None, profile))?;
    }
    if count == 0 && allow_empty {
        unsafe {
            CoTaskMemFree(Some(raw.cast()));
        }
        return Ok(Vec::new());
    }
    ensure!(
        count > 0 && !raw.is_null(),
        "Media Foundation probe stage=enumerate encoder=<none> input=<unset> profile={profile}: no hardware H.264 MFT was available"
    );
    let mut activations = Vec::with_capacity(count as usize);
    unsafe {
        for slot in std::slice::from_raw_parts_mut(raw, count as usize) {
            if let Some(activation) = slot.take() {
                activations.push(activation);
            }
        }
        CoTaskMemFree(Some(raw.cast()));
    }
    Ok(activations)
}

fn activation_name(activation: &IMFActivate) -> Result<String> {
    let length = unsafe { activation.GetStringLength(&MFT_FRIENDLY_NAME_Attribute) }?;
    let mut value = vec![0_u16; length.saturating_add(1) as usize];
    unsafe { activation.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut value, None) }?;
    let end = value
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(value.len());
    Ok(String::from_utf16_lossy(&value[..end]))
}

fn activation_adapter_luid(activation: &IMFActivate) -> Result<Option<u64>> {
    let size = match unsafe { activation.GetBlobSize(&MFT_ENUM_ADAPTER_LUID) } {
        Ok(size) => size,
        Err(_) => return Ok(None),
    };
    ensure!(
        size == 8,
        "MFT_ENUM_ADAPTER_LUID contained {size} bytes instead of 8"
    );
    let mut bytes = [0_u8; 8];
    unsafe {
        activation.GetBlob(&MFT_ENUM_ADAPTER_LUID, &mut bytes, None)?;
    }
    Ok(Some(u64::from_ne_bytes(bytes)))
}

fn create_video_type(
    config: &MediaFoundationEncoderConfig,
    subtype: windows::core::GUID,
    profile: Option<u32>,
) -> Result<windows::Win32::Media::MediaFoundation::IMFMediaType> {
    let media_type = unsafe { MFCreateMediaType() }?;
    unsafe {
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        media_type.SetUINT64(
            &MF_MT_FRAME_SIZE,
            (u64::from(config.width) << 32) | u64::from(config.height),
        )?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(config.fps) << 32) | 1)?;
        media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        media_type.SetUINT32(
            &MF_MT_AVG_BITRATE,
            config.bitrate_kbps.saturating_mul(1_000),
        )?;
        media_type.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 0)?;
        media_type.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, u32::from(profile.is_none()))?;
        if let Some(profile) = profile {
            media_type.SetUINT32(&MF_MT_MPEG2_PROFILE, profile)?;
            media_type.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, key_frame_every_frames(config))?;
        }
    }
    Ok(media_type)
}

fn create_input_sample(
    i420: &[u8],
    input_subtype: MediaFoundationInputSubtype,
    width: u32,
    height: u32,
    pts: i64,
    duration: i64,
) -> Result<IMFSample> {
    let buffer = match input_subtype {
        MediaFoundationInputSubtype::I420 => create_i420_input_buffer(i420)?,
        MediaFoundationInputSubtype::Nv12 => create_nv12_input_buffer(i420, width, height)?,
    };
    let sample = unsafe { MFCreateSample() }?;
    unsafe {
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(pts)?;
        sample.SetSampleDuration(duration)?;
    }
    Ok(sample)
}

fn create_i420_input_buffer(i420: &[u8]) -> Result<IMFMediaBuffer> {
    let len = u32::try_from(i420.len()).context("Media Foundation input frame exceeded u32")?;
    let buffer = unsafe { MFCreateMemoryBuffer(len) }?;
    let mut target = ptr::null_mut();
    let mut max_len = 0_u32;
    unsafe {
        buffer.Lock(&mut target, Some(&mut max_len), None)?;
        if max_len < len {
            let _ = buffer.Unlock();
            bail!("Media Foundation input buffer was smaller than requested");
        }
        std::slice::from_raw_parts_mut(target, i420.len()).copy_from_slice(i420);
        buffer.Unlock()?;
        buffer.SetCurrentLength(len)?;
    }
    Ok(buffer)
}

fn create_nv12_input_buffer(i420: &[u8], width: u32, height: u32) -> Result<IMFMediaBuffer> {
    ensure!(
        width.is_multiple_of(2) && height.is_multiple_of(2),
        "NV12 input requires even dimensions"
    );
    let buffer = unsafe { MFCreate2DMediaBuffer(width, height, MFVideoFormat_NV12.data1, false) }?;
    let buffer_2d: IMF2DBuffer2 = buffer.cast()?;
    let mut scanline = ptr::null_mut();
    let mut pitch = 0_i32;
    let mut buffer_start = ptr::null_mut();
    let mut buffer_len = 0_u32;
    unsafe {
        buffer_2d.Lock2DSize(
            MF2DBuffer_LockFlags_Write,
            &mut scanline,
            &mut pitch,
            &mut buffer_start,
            &mut buffer_len,
        )?;
        let write_result = (|| {
            ensure!(
                pitch > 0,
                "NV12 input buffer returned non-positive pitch {pitch}"
            );
            ensure!(
                scanline == buffer_start,
                "NV12 input buffer returned an unexpected top-row offset"
            );
            let pitch = usize::try_from(pitch)?;
            let height = usize::try_from(height)?;
            let required_len = pitch
                .checked_mul(height + height / 2)
                .context("NV12 strided input buffer size overflowed")?;
            ensure!(
                required_len <= buffer_len as usize,
                "NV12 input buffer length {buffer_len} was smaller than required {required_len}"
            );
            let target = std::slice::from_raw_parts_mut(buffer_start, required_len);
            i420_to_nv12_strided(i420, width, height as u32, pitch, target)
        })();
        if let Err(error) = write_result {
            let _ = buffer_2d.Unlock2D();
            return Err(error);
        }
        buffer_2d.Unlock2D()?;
        buffer.SetCurrentLength(buffer_2d.GetContiguousLength()?)?;
    }
    Ok(buffer)
}

fn copy_media_buffer(buffer: &IMFMediaBuffer) -> Result<Vec<u8>> {
    let len = unsafe { buffer.GetCurrentLength() }?;
    let mut source = ptr::null_mut();
    unsafe {
        buffer.Lock(&mut source, None, None)?;
        let bytes = std::slice::from_raw_parts(source, len as usize).to_vec();
        buffer.Unlock()?;
        Ok(bytes)
    }
}

fn media_type_sequence_header(
    media_type: &windows::Win32::Media::MediaFoundation::IMFMediaType,
) -> Result<Vec<u8>> {
    let size = unsafe { media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) }?;
    let mut header = vec![0; size as usize];
    unsafe { media_type.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None) }?;
    normalize_annex_b(header)
}

fn scheduled_time_100ns(frame_index: u64, fps: u32) -> Result<i64> {
    ensure!(fps > 0, "scheduled Media Foundation FPS must be positive");
    let value = u128::from(frame_index)
        .checked_mul(10_000_000)
        .context("Media Foundation timestamp overflowed")?
        / u128::from(fps);
    i64::try_from(value).context("Media Foundation timestamp exceeded i64")
}

fn scheduled_duration_100ns(frame_index: u64, fps: u32) -> Result<i64> {
    Ok(scheduled_time_100ns(frame_index.saturating_add(1), fps)?
        - scheduled_time_100ns(frame_index, fps)?)
}

fn frame_index_from_100ns(pts: i64, fps: u32) -> Result<u64> {
    ensure!(pts >= 0, "Media Foundation output PTS was negative");
    let value = u128::try_from(pts)?
        .checked_mul(u128::from(fps))
        .context("Media Foundation frame-index conversion overflowed")?
        / 10_000_000;
    u64::try_from(value).context("Media Foundation frame index exceeded u64")
}

/// A wait of `timeout` that may not run past `deadline` (#1075).
fn bounded_wait_timeout(deadline: Option<Instant>, timeout: Duration, now: Instant) -> Duration {
    deadline.map_or(timeout, |deadline| {
        timeout.min(deadline.saturating_duration_since(now))
    })
}

fn i420_to_nv12_strided(
    i420: &[u8],
    width: u32,
    height: u32,
    pitch: usize,
    output: &mut [u8],
) -> Result<()> {
    ensure!(
        width.is_multiple_of(2) && height.is_multiple_of(2),
        "NV12 conversion requires even dimensions"
    );
    let y_len = usize::try_from(u64::from(width) * u64::from(height))?;
    let chroma_len = y_len / 4;
    ensure!(
        i420.len() == y_len + chroma_len * 2,
        "I420/NV12 conversion input length mismatch"
    );
    let width = usize::try_from(width)?;
    let height = usize::try_from(height)?;
    ensure!(
        pitch >= width,
        "I420/NV12 conversion pitch {pitch} was smaller than width {width}"
    );
    let output_len = pitch
        .checked_mul(height + height / 2)
        .context("I420/NV12 conversion output size overflowed")?;
    ensure!(
        output.len() == output_len,
        "I420/NV12 conversion output length mismatch"
    );
    let (luma_target, chroma_target) = output.split_at_mut(pitch * height);
    for (target, source) in luma_target
        .chunks_exact_mut(pitch)
        .zip(i420[..y_len].chunks_exact(width))
    {
        target[..width].copy_from_slice(source);
    }
    let u = &i420[y_len..y_len + chroma_len];
    let v = &i420[y_len + chroma_len..];
    let chroma_width = width / 2;
    // Row slices zipped pairwise, so the interleave has no per-byte bounds
    // checks (#1631: every separate source file runs it once a frame).
    for ((target, u_row), v_row) in chroma_target
        .chunks_exact_mut(pitch)
        .zip(u.chunks_exact(chroma_width))
        .zip(v.chunks_exact(chroma_width))
    {
        for ((pair, u_value), v_value) in target[..width].chunks_exact_mut(2).zip(u_row).zip(v_row)
        {
            pair[0] = *u_value;
            pair[1] = *v_value;
        }
    }
    Ok(())
}

fn normalize_annex_b(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if bytes.starts_with(&[0, 0, 1]) || bytes.starts_with(&[0, 0, 0, 1]) {
        return Ok(bytes);
    }
    let mut input = bytes.as_slice();
    let mut output = Vec::with_capacity(bytes.len().saturating_add(16));
    while !input.is_empty() {
        ensure!(
            input.len() >= 4,
            "truncated length-prefixed H.264 access unit"
        );
        let len = u32::from_be_bytes(input[..4].try_into().unwrap()) as usize;
        input = &input[4..];
        ensure!(
            len > 0 && input.len() >= len,
            "invalid length-prefixed H.264 NAL size {len}"
        );
        output.extend_from_slice(&[0, 0, 0, 1]);
        output.extend_from_slice(&input[..len]);
        input = &input[len..];
    }
    ensure!(!output.is_empty(), "empty H.264 access unit");
    Ok(output)
}

fn annex_b_nal_types(bytes: &[u8]) -> Vec<u8> {
    let mut types = Vec::new();
    let mut index = 0;
    while index + 3 < bytes.len() {
        let start_len = if bytes[index..].starts_with(&[0, 0, 0, 1]) {
            4
        } else if bytes[index..].starts_with(&[0, 0, 1]) {
            3
        } else {
            index += 1;
            continue;
        };
        let header = index + start_len;
        if header < bytes.len() {
            types.push(bytes[header] & 0x1f);
        }
        index = header.saturating_add(1);
    }
    types
}

fn annex_b_contains_nal_type(bytes: &[u8], nal_type: u8) -> bool {
    annex_b_nal_types(bytes).contains(&nal_type)
}

fn annex_b_has_parameter_sets(bytes: &[u8]) -> bool {
    let types = annex_b_nal_types(bytes);
    types.contains(&7) && types.contains(&8)
}

fn stage_windows_error(
    stage: &str,
    error: &windows::core::Error,
    identity: &str,
    subtype: Option<MediaFoundationInputSubtype>,
    profile: &str,
) -> anyhow::Error {
    stage_error(stage, error.code(), identity, subtype, profile)
}

fn stage_error(
    stage: &str,
    hresult: windows::core::HRESULT,
    identity: &str,
    subtype: Option<MediaFoundationInputSubtype>,
    profile: &str,
) -> anyhow::Error {
    anyhow!(
        "Media Foundation probe stage={stage} HRESULT=0x{:08X}{} encoder={identity:?} input={} profile={profile}",
        hresult.0 as u32,
        mf_hresult_annotation(hresult)
            .map(|annotation| format!(" ({annotation})"))
            .unwrap_or_default(),
        subtype.map_or("<unset>", MediaFoundationInputSubtype::label)
    )
}

/// Intel iGPU MFTs report `MF_E_TRANSFORM_STREAM_CHANGE` on their first
/// `ProcessOutput` calls while they settle the negotiated output type; NVIDIA
/// MFTs never do. The condition means "renegotiate and retry", not failure —
/// treating it as fatal is why Iris Xe machines fell back to CPU encoding.
fn is_mf_stream_change(hresult: windows::core::HRESULT) -> bool {
    hresult == MF_E_TRANSFORM_STREAM_CHANGE
}

/// Bounded number of consecutive output-type renegotiations without an
/// output frame in between.
const MFT_STREAM_CHANGE_MAX_RENEGOTIATIONS: u32 = 2;

/// Consecutive `MF_E_TRANSFORM_STREAM_CHANGE` answers since the last frame,
/// shared by both encoders so the cap is one tested rule.
#[derive(Debug, Default)]
struct StreamChangeBudget {
    consecutive: u32,
}

impl StreamChangeBudget {
    fn allows_renegotiation(&self) -> bool {
        self.consecutive < MFT_STREAM_CHANGE_MAX_RENEGOTIATIONS
    }

    /// Records one renegotiation and returns its 1-based attempt number.
    fn renegotiated(&mut self) -> u32 {
        self.consecutive += 1;
        self.consecutive
    }

    fn output_produced(&mut self) {
        self.consecutive = 0;
    }
}

/// Human-facing annotations for the Media Foundation HRESULTs an operator can
/// act on. Unknown codes return `None` so logs stay free of guesses.
fn mf_hresult_annotation(hresult: windows::core::HRESULT) -> Option<&'static str> {
    if is_mf_stream_change(hresult) {
        Some(
            "encoder requested output-type renegotiation (MF_E_TRANSFORM_STREAM_CHANGE; common on Intel iGPU MFTs)",
        )
    } else if hresult == MF_E_UNSUPPORTED_D3D_TYPE {
        Some(
            "the encoder refused a new session (MF_E_UNSUPPORTED_D3D_TYPE; NVIDIA reports this when every GPU encoder session is in use)",
        )
    } else if hresult.0 as u32 == 0x8000FFFF {
        Some(
            "unexpected encoder failure (E_UNEXPECTED; the driver did not report a specific cause)",
        )
    } else {
        None
    }
}

/// Answers a `MF_E_TRANSFORM_STREAM_CHANGE` report by re-selecting the
/// encoder's own available output type, falling back to the configured type
/// when the MFT refuses to advertise one.
#[allow(clippy::too_many_arguments)]
fn renegotiate_mft_output_type(
    transform: &IMFTransform,
    config: &MediaFoundationEncoderConfig,
    identity: &str,
    subtype: Option<MediaFoundationInputSubtype>,
) -> Result<()> {
    let profile = config.profile_label();
    let advertised = unsafe { transform.GetOutputAvailableType(0, 0) };
    match advertised {
        Ok(media_type) => unsafe { transform.SetOutputType(0, &media_type, 0) }.map_err(|error| {
            stage_windows_error(
                "renegotiate-set-output-type",
                &error,
                identity,
                subtype,
                &profile,
            )
        }),
        Err(_) => {
            let output_type = create_video_type(
                config,
                MFVideoFormat_H264,
                Some(eAVEncH264VProfile_High.0 as u32),
            )
            .map_err(|error| anyhow!("Media Foundation output type for {profile}: {error}"))?;
            unsafe { transform.SetOutputType(0, &output_type, 0) }.map_err(|error| {
                stage_windows_error(
                    "renegotiate-configured-output-type",
                    &error,
                    identity,
                    subtype,
                    &profile,
                )
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_steps_keep_the_kept_mft_and_stop_after_the_first_output() {
        // #1267: a rejected activation is retried on the next one, so the
        // construction stamps keep the last time; per-frame steps keep the
        // first, and nothing is stamped once the first access unit is out.
        use MediaFoundationStartupStep::*;
        let mut steps = MediaFoundationStartupSteps::default();
        steps.restamp(Activated);
        let first_activation = steps.steps[0].1;
        steps.restamp(Activated);
        assert_eq!(steps.steps.len(), 1);
        assert!(steps.steps[0].1 >= first_activation);
        steps.restamp(Configured);
        assert_eq!(
            steps
                .take()
                .iter()
                .map(|(step, _)| *step)
                .collect::<Vec<_>>(),
            [Activated, Configured]
        );

        steps.stamp_once(FirstInput);
        let first_input = steps.steps[0].1;
        steps.stamp_once(FirstInput);
        assert_eq!(steps.steps, [(FirstInput, first_input)]);
        steps.stamp_once(OutputRenegotiated);
        steps.stamp_once(FirstOutput);
        assert_eq!(
            steps
                .take()
                .iter()
                .map(|(step, _)| *step)
                .collect::<Vec<_>>(),
            [FirstInput, OutputRenegotiated, FirstOutput]
        );
        // A later renegotiation in steady state is not a start step.
        steps.stamp_once(OutputRenegotiated);
        assert!(steps.take().is_empty());
    }

    #[test]
    fn drain_waits_for_owed_frames_only_within_its_bound() {
        // #1527: nothing owed sends the drain at once.
        assert!(!pre_drain_wait_continues(0, Duration::ZERO));
        // An owed frame is waited for until the bound, never past it.
        assert!(pre_drain_wait_continues(1, Duration::ZERO));
        assert!(pre_drain_wait_continues(
            2,
            PRE_DRAIN_OUTPUT_WAIT - Duration::from_millis(1)
        ));
        assert!(!pre_drain_wait_continues(1, PRE_DRAIN_OUTPUT_WAIT));
        // The wait stays far inside the Stop drain bound it precedes.
        assert!(
            PRE_DRAIN_OUTPUT_WAIT * 5 <= crate::encoder_bridge::MEDIA_FOUNDATION_STOP_DRAIN_TIMEOUT
        );
        assert!(SLOW_DRAIN_MESSAGES < DRAIN_TIMEOUT);
    }

    #[test]
    fn cpu_drain_waits_for_owed_frames_inside_its_own_deadline() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        // Budget to spare: the wait is the 100 ms owed-frame bound.
        assert!(pre_drain_wait_within(
            1,
            ms(50),
            start + ms(50),
            start + ms(1000)
        ));
        assert!(!pre_drain_wait_within(
            1,
            PRE_DRAIN_OUTPUT_WAIT,
            start + PRE_DRAIN_OUTPUT_WAIT,
            start + ms(1000)
        ));
        // Less budget than the bound (a Stop pulled the deadline in): the
        // wait ends with the budget, so the drain never outlasts its timeout.
        assert!(!pre_drain_wait_within(
            1,
            ms(20),
            start + ms(20),
            start + ms(20)
        ));
        assert!(!pre_drain_wait_within(
            1,
            ms(30),
            start + ms(30),
            start + ms(20)
        ));
        // Nothing owed: no wait, whatever the budget.
        assert!(!pre_drain_wait_within(
            0,
            Duration::ZERO,
            start,
            start + ms(1000)
        ));
    }

    #[test]
    fn stream_change_hresult_is_classified_as_renegotiation() {
        assert!(is_mf_stream_change(MF_E_TRANSFORM_STREAM_CHANGE));
        // MF_E_TRANSFORM_NEED_MORE_INPUT (0xC00D6D62) is a different condition.
        assert!(!is_mf_stream_change(windows::core::HRESULT(
            0xC00D6D62_u32 as i32
        )));
        assert!(!is_mf_stream_change(windows::core::HRESULT(0)));
    }

    #[test]
    fn stream_change_budget_caps_consecutive_renegotiations_and_resets_on_output() {
        let mut budget = StreamChangeBudget::default();
        assert!(budget.allows_renegotiation());
        assert_eq!(budget.renegotiated(), 1);
        assert!(budget.allows_renegotiation());
        assert_eq!(budget.renegotiated(), 2);
        assert!(
            !budget.allows_renegotiation(),
            "a third consecutive stream change without output is a failure"
        );
        budget.output_produced();
        assert!(budget.allows_renegotiation());
        assert_eq!(
            budget.renegotiated(),
            1,
            "a frame in between resets the count"
        );
    }

    #[test]
    fn hresult_annotations_name_only_known_codes() {
        let annotation = mf_hresult_annotation(MF_E_TRANSFORM_STREAM_CHANGE)
            .expect("stream change must be annotated");
        assert!(annotation.contains("MF_E_TRANSFORM_STREAM_CHANGE"));
        assert!(annotation.contains("Intel iGPU"));
        let e_unexpected = mf_hresult_annotation(windows::core::HRESULT(0x8000FFFF_u32 as i32))
            .expect("E_UNEXPECTED must be annotated");
        assert!(e_unexpected.contains("E_UNEXPECTED"));
        assert_eq!(mf_hresult_annotation(windows::core::HRESULT(0)), None);
    }

    #[test]
    fn the_cpu_upload_device_is_created_like_the_capture_device() {
        // Plan 065 (B1): video support is what lets the hardware MFT use the
        // device the surfaces live on; BGRA stays for the uploads.
        assert_ne!(
            CPU_UPLOAD_DEVICE_FLAGS.0 & D3D11_CREATE_DEVICE_VIDEO_SUPPORT.0,
            0
        );
        assert_ne!(
            CPU_UPLOAD_DEVICE_FLAGS.0 & D3D11_CREATE_DEVICE_BGRA_SUPPORT.0,
            0
        );
    }

    #[test]
    fn probe_fallback_bitrates_cover_intel_recommendations() {
        assert_eq!(probe_fallback_bitrates(6000), vec![6000, 5500, 5000]);
        assert_eq!(probe_fallback_bitrates(5500), vec![5500, 5000]);
        assert_eq!(probe_fallback_bitrates(5000), vec![5000]);
        assert_eq!(probe_fallback_bitrates(4000), vec![4000]);
    }

    #[test]
    fn scheduled_timestamps_do_not_regress_at_fractional_100ns_intervals() {
        let values = (0..120)
            .map(|index| scheduled_time_100ns(index, 60).unwrap())
            .collect::<Vec<_>>();
        assert!(values.windows(2).all(|pair| pair[1] > pair[0]));
        assert_eq!(values[60], 10_000_000);
    }

    #[test]
    fn a_wait_after_stop_never_runs_past_the_catch_up_deadline() {
        // #1075: a stalled MFT at Stop used to hold a 3 s surface wait.
        let now = Instant::now();
        assert_eq!(
            bounded_wait_timeout(None, EVENT_TIMEOUT, now),
            EVENT_TIMEOUT
        );
        let deadline = now + Duration::from_millis(400);
        assert_eq!(
            bounded_wait_timeout(Some(deadline), EVENT_TIMEOUT, now),
            Duration::from_millis(400)
        );
        assert_eq!(
            bounded_wait_timeout(Some(deadline), Duration::from_millis(250), now),
            Duration::from_millis(250)
        );
        assert_eq!(
            bounded_wait_timeout(
                Some(deadline),
                EVENT_TIMEOUT,
                deadline + Duration::from_millis(5)
            ),
            Duration::ZERO
        );
    }

    #[test]
    fn converts_i420_chroma_to_nv12_interleaving() {
        let input = [1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 20, 21];
        let mut output = [0; 12];
        i420_to_nv12_strided(&input, 4, 2, 4, &mut output).unwrap();
        assert_eq!(output, [1, 2, 3, 4, 5, 6, 7, 8, 10, 20, 11, 21]);
    }

    #[test]
    fn converts_i420_into_strided_nv12_rows_without_touching_padding() {
        let input = [1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 20, 21];
        let mut output = [0xff; 24];
        i420_to_nv12_strided(&input, 4, 2, 8, &mut output).unwrap();
        assert_eq!(&output[..8], &[1, 2, 3, 4, 0xff, 0xff, 0xff, 0xff]);
        assert_eq!(&output[8..16], &[5, 6, 7, 8, 0xff, 0xff, 0xff, 0xff]);
        assert_eq!(&output[16..], &[10, 20, 11, 21, 0xff, 0xff, 0xff, 0xff]);
    }

    #[test]
    fn both_cpu_uploads_put_the_same_frame_on_the_encoder_surface() {
        // WARP always, then every card in the PC: the row pitch is the driver's.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
        let mut adapters = vec![None];
        // SAFETY: enumeration ends at the first index past the last adapter.
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapters.len() as u32 - 1) } {
            adapters.push(Some(adapter.cast::<IDXGIAdapter>().unwrap()));
        }
        // 322 is no driver's row alignment, so a mapped row is longer than the
        // picture's; 1080 is no multiple of 16, so a driver that pads the
        // height would move the chroma.
        for adapter in &adapters {
            for size in [(322, 182), (1920, 1080)] {
                cpu_uploads_agree(adapter.as_ref(), size);
            }
        }
    }

    fn cpu_uploads_agree(adapter: Option<&IDXGIAdapter>, (width, height): (u32, u32)) {
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
        use windows::Win32::Graphics::Direct3D11::{D3D11_CPU_ACCESS_READ, D3D11_MAP_READ};

        let (w, h) = (width as usize, height as usize);
        let frame = |seed: usize| -> Vec<u8> {
            (0..w * h * 3 / 2)
                .map(|index| ((index * 31 + index / w * 7 + seed) % 251) as u8)
                .collect()
        };

        let mut device = None;
        let mut context = None;
        // SAFETY: every output lives for the call.
        let created = unsafe {
            D3D11CreateDevice(
                adapter,
                adapter.map_or(D3D_DRIVER_TYPE_WARP, |_| D3D_DRIVER_TYPE_UNKNOWN),
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        let name = adapter.map_or("WARP".to_string(), |adapter| {
            // SAFETY: the adapter is live for the call.
            let desc = unsafe { adapter.GetDesc() }.unwrap();
            String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_string()
        });
        if adapter.is_some() && created.is_err() {
            eprintln!("{name}: no D3D11 device, left out");
            return;
        }
        created.expect("a WARP device");
        eprintln!("{name}: {width}x{height}");
        let (device, context) = (device.unwrap(), context.unwrap());
        let texture = |usage, access: u32, bind: u32| {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: usage,
                BindFlags: bind,
                CPUAccessFlags: access,
                MiscFlags: 0,
            };
            let mut texture: Option<ID3D11Texture2D> = None;
            // SAFETY: the descriptor and output live for the call.
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.unwrap();
            texture.unwrap()
        };
        let readback = texture(D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32, 0);

        // WARP must map before and after the writes, or this would compare the
        // memory path with itself. A card may need the fallback: its path is
        // only printed.
        let check_path = |upload: &Nv12Upload, when: &str| {
            let mapped = matches!(upload, Nv12Upload::Mapped(_));
            eprintln!("  {when}: {}", if mapped { "mapped" } else { "memory" });
            assert!(mapped || adapter.is_some(), "WARP left the mapped path");
        };
        let first = Nv12Upload::new(&device, width, height).unwrap();
        check_path(&first, "before the writes");
        for (mut upload, memory_only) in [
            (first, false),
            (Nv12Upload::memory(width, height).unwrap(), true),
        ] {
            let surface = texture(D3D11_USAGE_DEFAULT, 0, D3D11_BIND_SHADER_RESOURCE.0 as u32);
            // Twice: a surface is used again once the encoder gives it back.
            for seed in [0, 97] {
                let i420 = frame(seed);
                upload
                    .write(&context, &surface, &i420, width, height)
                    .unwrap();
                let mut expected = vec![0; i420.len()];
                i420_to_nv12_strided(&i420, width, height, w, &mut expected).unwrap();
                let mut shown = Vec::with_capacity(expected.len());
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                // SAFETY: each row is read inside the mapping, before Unmap.
                unsafe {
                    context.CopyResource(&readback, &surface);
                    context
                        .Map(&readback, 0, D3D11_MAP_READ, 0, Some(&mut map))
                        .unwrap();
                    for row in 0..h * 3 / 2 {
                        let start = map.pData.cast::<u8>().add(row * map.RowPitch as usize);
                        shown.extend_from_slice(std::slice::from_raw_parts(start, w));
                    }
                    context.Unmap(&readback, 0);
                }
                assert!(shown == expected, "{name} {width}x{height} seed {seed}");
            }
            // A frame of another size is refused, and leaves the texture
            // unmapped for the next one.
            assert!(
                upload
                    .write(&context, &surface, &[0; 6], width, height)
                    .is_err()
            );
            upload
                .write(&context, &surface, &frame(5), width, height)
                .unwrap();
            if !memory_only {
                check_path(&upload, "after the writes");
            }
        }
    }

    #[test]
    fn rejects_an_incorrect_strided_nv12_output_length() {
        let input = [1, 2, 3, 4, 5, 6];
        let mut output = [0; 11];
        let error = i420_to_nv12_strided(&input, 2, 2, 4, &mut output).unwrap_err();
        assert!(error.to_string().contains("output length mismatch"));
    }

    #[test]
    fn normalizes_length_prefixed_access_units_and_finds_parameter_sets() {
        let avcc = [
            0, 0, 0, 2, 0x67, 1, 0, 0, 0, 2, 0x68, 2, 0, 0, 0, 2, 0x65, 3,
        ];
        let annex_b = normalize_annex_b(avcc.to_vec()).unwrap();
        assert!(annex_b_has_parameter_sets(&annex_b));
        assert!(annex_b_contains_nal_type(&annex_b, 5));
    }

    #[test]
    fn windows_d3d11_encoder_surface_descriptor_is_nv12_only() {
        let config = MediaFoundationEncoderConfig {
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 9_000,
            low_latency: true,
            input_topology: MediaFoundationInputTopology::Auto,
        };
        let mut descriptor = D3D11_TEXTURE2D_DESC {
            Width: 1920,
            Height: 1080,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            ..D3D11_TEXTURE2D_DESC::default()
        };
        descriptor.SampleDesc.Count = 1;
        validate_nv12_surface_descriptor(&config, &descriptor).expect("valid NV12 surface");
        descriptor.Format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
        assert!(validate_nv12_surface_descriptor(&config, &descriptor).is_err());
    }

    #[test]
    fn windows_d3d11_encoder_gpu_surface_api_is_separate_from_i420_bytes() {
        type Create = fn(
            MediaFoundationEncoderConfig,
            &ID3D11Device5,
            u64,
            u64,
            WindowsD3d11EncoderRole,
            usize,
            Option<EncoderWake>,
        ) -> Result<MediaFoundationD3d11H264Encoder>;
        let _create: Create = MediaFoundationD3d11H264Encoder::new_on_encoder_thread;
        let _submit: fn(
            &mut MediaFoundationD3d11H264Encoder,
            &ID3D11Texture2D,
            WindowsD3d11EncoderSubmissionMetadata,
        ) -> std::result::Result<
            MediaFoundationD3d11EncoderProgress,
            MediaFoundationD3d11SubmissionFailure,
        > = MediaFoundationD3d11H264Encoder::submit_nv12_texture;
        let _i420: fn(
            &mut MediaFoundationH264Encoder,
            &[u8],
            u64,
        ) -> Result<Vec<MediaFoundationEncodedFrame>> = MediaFoundationH264Encoder::encode_frame;
    }

    #[test]
    fn windows_d3d11_encoder_tracked_callback_keys_and_roles_are_unambiguous() {
        assert_ne!(TRACKED_SAMPLE_GENERATION_KEY, TRACKED_SAMPLE_ROLE_KEY);
        assert_ne!(TRACKED_SAMPLE_GENERATION_KEY, TRACKED_SAMPLE_LEASE_KEY);
        assert_ne!(TRACKED_SAMPLE_ROLE_KEY, TRACKED_SAMPLE_LEASE_KEY);
        assert_ne!(
            encoder_role_value(WindowsD3d11EncoderRole::Record),
            encoder_role_value(WindowsD3d11EncoderRole::Stream)
        );
    }
}
