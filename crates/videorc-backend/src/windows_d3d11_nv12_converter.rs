//! The NV12 conversion of an encoded output on the D3D11 video processor
//! (#3113), opt-in.
//!
//! The compositor converts its BGRA scene to the encoder's NV12 input with a
//! shader pass on the 3D engine, which the Desktop Window Manager and every
//! app share: on the Iris Xe tester's laptop that engine was 94% busy at
//! 1080p30. The video processor (`ID3D11VideoContext::VideoProcessorBlt`)
//! does the same BT.709 studio-range conversion wherever the driver runs it.
//!
//! The shader stays the default. On an Intel Xe-LPG iGPU the video processor
//! freed no 3D time: the driver first resolves the compositor's compressed
//! render target on the 3D engine, which costs about what the shader pass
//! does, and the Blt then adds work on the VideoProcessing engine. On NVIDIA
//! it took the conversion off the 3D timeline (1080p GPU p95 2.9 to 1.2 ms a
//! frame). `VIDEORC_WINDOWS_NV12_CONVERTER=video-processor` turns it on, so
//! a weak iGPU can be compared in the field.
//!
//! Once it is on, the shader still runs when the video processor cannot be
//! set up, when a new processor's GPU drain before its first Blt does not
//! complete, and after a Blt fails (each for the rest of the compositor's
//! generation). Diagnostics count each converter's frames and say why the
//! shader ran.

// Only Windows builds the video processor; the pure helpers are tested
// everywhere.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

/// Picks the NV12 converter: `video-processor` tries the video processor
/// first; anything else, or nothing, keeps the compositor's shader pass.
pub(crate) const WINDOWS_NV12_CONVERTER_ENV: &str = "VIDEORC_WINDOWS_NV12_CONVERTER";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11Nv12Converter {
    /// `ID3D11VideoContext::VideoProcessorBlt`.
    VideoProcessor,
    /// The compositor's `Nv12LumaPs` and `Nv12ChromaPs` draws.
    Shader,
}

/// Why an encoded output was converted by the shader pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11Nv12ShaderReason {
    /// The video processor was not asked for: the shader is the default.
    Default,
    /// The device or its immediate context has no video interface.
    VideoUnavailable,
    /// The video processor refuses BGRA input, NV12 output or the BT.709
    /// full-range RGB to studio-range YCbCr conversion.
    ConversionUnsupported,
    /// Creating the enumerator, the processor or a view failed.
    SetupFailed,
    /// A new processor's GPU drain before its first Blt timed out or could
    /// not be read, so the Blt could read a scene whose draws had not
    /// landed; the shader converts for the rest of the generation.
    FirstDrainFailed,
    /// A Blt failed; the shader converts for the rest of the generation.
    BltFailed,
}

impl WindowsD3d11Nv12ShaderReason {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::VideoUnavailable => "video-unavailable",
            Self::ConversionUnsupported => "conversion-unsupported",
            Self::SetupFailed => "setup-failed",
            Self::FirstDrainFailed => "first-drain-failed",
            Self::BltFailed => "blt-failed",
        }
    }
}

/// Whether a new processor's first Blt may run, from its drain's answer
/// (#3113). Intel's first Blt on a device reads its input before the
/// frame's 3D draws land, so only a drain that saw the GPU finish lets it
/// run; a timeout or an unreadable query hands the frame, and the rest of
/// the generation, to the shader.
pub(crate) fn first_blt_after_drain(
    drained: Result<bool, WindowsD3d11Nv12VideoProcessorError>,
    timeout: std::time::Duration,
) -> Result<(), WindowsD3d11Nv12VideoProcessorError> {
    if drained? {
        return Ok(());
    }
    Err(WindowsD3d11Nv12VideoProcessorError::new(
        WindowsD3d11Nv12ShaderReason::FirstDrainFailed,
        format!(
            "the GPU did not finish the frame's draws within {} ms before the first Blt",
            timeout.as_millis()
        ),
    ))
}

/// The converter `VIDEORC_WINDOWS_NV12_CONVERTER` asks for.
pub(crate) fn windows_nv12_converter_preference(value: Option<&str>) -> WindowsD3d11Nv12Converter {
    match value.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("video-processor") => {
            WindowsD3d11Nv12Converter::VideoProcessor
        }
        _ => WindowsD3d11Nv12Converter::Shader,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsD3d11Nv12VideoProcessorError {
    pub(crate) reason: WindowsD3d11Nv12ShaderReason,
    pub(crate) detail: String,
}

impl WindowsD3d11Nv12VideoProcessorError {
    fn new(reason: WindowsD3d11Nv12ShaderReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) use runtime::{WindowsD3d11Nv12VideoProcessor, drain_immediate_context};

#[cfg(target_os = "windows")]
mod runtime {
    use super::{WindowsD3d11Nv12ShaderReason, WindowsD3d11Nv12VideoProcessorError};
    use std::mem::ManuallyDrop;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
        D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
        D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
        D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
        D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device,
        ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoDevice,
        ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorEnumerator1,
        ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL,
    };
    use windows::core::Interface;

    /// Waits, at most `timeout`, until the GPU has run everything `context`
    /// was given; answers whether it did. Intel's first video processor Blt
    /// on a device reads its input before that frame's 3D draws land, so a
    /// new processor drains the 3D work once before its first Blt.
    pub(crate) fn drain_immediate_context(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        timeout: Duration,
    ) -> Result<bool, WindowsD3d11Nv12VideoProcessorError> {
        let desc = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        let mut query = None;
        // SAFETY: the description and output Option outlive the call.
        unsafe { device.CreateQuery(&desc, Some(&mut query)) }.map_err(|error| {
            WindowsD3d11Nv12VideoProcessorError::new(
                WindowsD3d11Nv12ShaderReason::SetupFailed,
                format!("CreateQuery(EVENT): {error}"),
            )
        })?;
        let Some(query) = query else {
            return Err(WindowsD3d11Nv12VideoProcessorError::new(
                WindowsD3d11Nv12ShaderReason::SetupFailed,
                "no event query",
            ));
        };
        // SAFETY: the query belongs to this context's device.
        unsafe { context.End(&query) };
        let deadline = Instant::now() + timeout;
        loop {
            // An event query writes TRUE once the GPU reaches it and leaves
            // the BOOL alone (S_FALSE) until then; flag 0 flushes each try.
            let mut done = 0_i32;
            // SAFETY: `done` is a live 4-byte BOOL, what the event query
            // writes.
            let polled = unsafe {
                context.GetData(
                    &query,
                    Some(std::ptr::from_mut(&mut done).cast()),
                    std::mem::size_of::<i32>() as u32,
                    0,
                )
            };
            if polled.is_ok() && done != 0 {
                return Ok(true);
            }
            if polled.is_err() || Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Views a processor keeps for each direction. The scene surfaces and
    /// the generation's texture pools are made with the compositor and live
    /// as long as it does, so each texture gets its view once instead of on
    /// every frame. Past this many the oldest view goes.
    const CACHED_VIEWS: usize = 32;

    /// One video processor for one output size: BGRA in, NV12 out, the same
    /// size, no scaling.
    pub(crate) struct WindowsD3d11Nv12VideoProcessor {
        video_device: ID3D11VideoDevice,
        video_context: ID3D11VideoContext1,
        enumerator: ID3D11VideoProcessorEnumerator,
        processor: ID3D11VideoProcessor,
        width: u32,
        height: u32,
        /// Each view holds its texture, so a cached texture's address cannot
        /// be reused by another texture.
        input_views: Vec<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
        output_views: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    }

    fn cached<V: Clone>(views: &[(ID3D11Texture2D, V)], texture: &ID3D11Texture2D) -> Option<V> {
        views
            .iter()
            .find(|(cached, _)| cached.as_raw() == texture.as_raw())
            .map(|(_, view)| view.clone())
    }

    fn cache<V: Clone>(views: &mut Vec<(ID3D11Texture2D, V)>, texture: &ID3D11Texture2D, view: &V) {
        if views.len() >= CACHED_VIEWS {
            views.remove(0);
        }
        views.push((texture.clone(), view.clone()));
    }

    impl WindowsD3d11Nv12VideoProcessor {
        /// Sets up a processor for `width`x`height` at `fps`. The context must
        /// be the device's immediate context, so a Blt is ordered after the
        /// scene draws on it and before the frame's fence signal.
        pub(crate) fn new(
            device: &ID3D11Device,
            context: &ID3D11DeviceContext,
            width: u32,
            height: u32,
            fps: u32,
        ) -> Result<Self, WindowsD3d11Nv12VideoProcessorError> {
            use WindowsD3d11Nv12ShaderReason::{
                ConversionUnsupported, SetupFailed, VideoUnavailable,
            };
            let unavailable = |what: &str, error: windows::core::Error| {
                WindowsD3d11Nv12VideoProcessorError::new(
                    VideoUnavailable,
                    format!("{what} is unavailable: {error}"),
                )
            };
            let video_device: ID3D11VideoDevice = device
                .cast()
                .map_err(|error| unavailable("ID3D11VideoDevice", error))?;
            let video_context: ID3D11VideoContext1 = context
                .cast()
                .map_err(|error| unavailable("ID3D11VideoContext1", error))?;
            let rate = DXGI_RATIONAL {
                Numerator: fps.max(1),
                Denominator: 1,
            };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: width,
                InputHeight: height,
                OutputFrameRate: rate,
                OutputWidth: width,
                OutputHeight: height,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            // SAFETY: the description is fully initialized and outlives the call.
            let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&content) }
                .map_err(|error| {
                    WindowsD3d11Nv12VideoProcessorError::new(
                        SetupFailed,
                        format!("CreateVideoProcessorEnumerator {width}x{height}: {error}"),
                    )
                })?;
            let supports = |format, flag: i32, what: &str| {
                // SAFETY: the enumerator is live; the call only reads the format.
                let flags =
                    unsafe { enumerator.CheckVideoProcessorFormat(format) }.map_err(|error| {
                        WindowsD3d11Nv12VideoProcessorError::new(
                            ConversionUnsupported,
                            format!("CheckVideoProcessorFormat({what}): {error}"),
                        )
                    })?;
                if flags & flag as u32 == 0 {
                    return Err(WindowsD3d11Nv12VideoProcessorError::new(
                        ConversionUnsupported,
                        format!("the video processor does not take {what}"),
                    ));
                }
                Ok(())
            };
            supports(
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0,
                "BGRA input",
            )?;
            supports(
                DXGI_FORMAT_NV12,
                D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0,
                "NV12 output",
            )?;
            // Drivers without the D3D11.1 enumerator answer only by format; a
            // driver that has it must accept the exact color spaces.
            if let Ok(enumerator1) = enumerator.cast::<ID3D11VideoProcessorEnumerator1>() {
                // SAFETY: the enumerator is live; the call only reads values.
                let accepted = unsafe {
                    enumerator1.CheckVideoProcessorFormatConversion(
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                        DXGI_FORMAT_NV12,
                        DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    )
                }
                .map_err(|error| {
                    WindowsD3d11Nv12VideoProcessorError::new(
                        ConversionUnsupported,
                        format!("CheckVideoProcessorFormatConversion: {error}"),
                    )
                })?;
                if !accepted.as_bool() {
                    return Err(WindowsD3d11Nv12VideoProcessorError::new(
                        ConversionUnsupported,
                        "the video processor refuses BT.709 full-range RGB to studio-range NV12",
                    ));
                }
            }
            // SAFETY: the enumerator belongs to this video device.
            let processor =
                unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }.map_err(|error| {
                    WindowsD3d11Nv12VideoProcessorError::new(
                        SetupFailed,
                        format!("CreateVideoProcessor: {error}"),
                    )
                })?;
            let rect = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            // SAFETY: the processor belongs to this video context's device;
            // the rectangle outlives each call, which copies it.
            unsafe {
                video_context.VideoProcessorSetStreamFrameFormat(
                    &processor,
                    0,
                    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                );
                video_context.VideoProcessorSetStreamColorSpace1(
                    &processor,
                    0,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
                video_context.VideoProcessorSetOutputColorSpace1(
                    &processor,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                );
                // No driver "enhancements": the encoder gets the scene as drawn.
                video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
                video_context.VideoProcessorSetStreamSourceRect(
                    &processor,
                    0,
                    true,
                    Some(std::ptr::from_ref(&rect)),
                );
                video_context.VideoProcessorSetStreamDestRect(
                    &processor,
                    0,
                    true,
                    Some(std::ptr::from_ref(&rect)),
                );
                video_context.VideoProcessorSetOutputTargetRect(
                    &processor,
                    true,
                    Some(std::ptr::from_ref(&rect)),
                );
            }
            Ok(Self {
                video_device,
                video_context,
                enumerator,
                processor,
                width,
                height,
                input_views: Vec::new(),
                output_views: Vec::new(),
            })
        }

        pub(crate) fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        /// Converts `source` (BGRA, this processor's size) into `output`
        /// (NV12, the same size) on the immediate context.
        pub(crate) fn convert(
            &mut self,
            source: &ID3D11Texture2D,
            output: &ID3D11Texture2D,
        ) -> Result<(), WindowsD3d11Nv12VideoProcessorError> {
            use WindowsD3d11Nv12ShaderReason::BltFailed;
            let input = self.input_view(source)?;
            let output_view = self.output_view(output)?;
            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(input)),
                ..Default::default()
            };
            let streams = [stream];
            // SAFETY: the processor, views and stream array are live for the
            // call; the runtime takes its own references to the views.
            let result = unsafe {
                self.video_context
                    .VideoProcessorBlt(&self.processor, &output_view, 0, &streams)
            };
            let [mut stream] = streams;
            // SAFETY: the stream's input view was moved in above and is
            // released exactly once here.
            unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
            result.map_err(|error| {
                WindowsD3d11Nv12VideoProcessorError::new(
                    BltFailed,
                    format!("VideoProcessorBlt {}x{}: {error}", self.width, self.height),
                )
            })
        }

        fn input_view(
            &mut self,
            source: &ID3D11Texture2D,
        ) -> Result<ID3D11VideoProcessorInputView, WindowsD3d11Nv12VideoProcessorError> {
            if let Some(view) = cached(&self.input_views, source) {
                return Ok(view);
            }
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut view: Option<ID3D11VideoProcessorInputView> = None;
            // SAFETY: the texture and enumerator belong to this device; the
            // description and output Option outlive the call.
            unsafe {
                self.video_device.CreateVideoProcessorInputView(
                    source,
                    &self.enumerator,
                    &desc,
                    Some(&mut view),
                )
            }
            .map_err(|error| {
                WindowsD3d11Nv12VideoProcessorError::new(
                    WindowsD3d11Nv12ShaderReason::SetupFailed,
                    format!("CreateVideoProcessorInputView: {error}"),
                )
            })?;
            let view = view.ok_or_else(|| {
                WindowsD3d11Nv12VideoProcessorError::new(
                    WindowsD3d11Nv12ShaderReason::SetupFailed,
                    "no video processor input view",
                )
            })?;
            cache(&mut self.input_views, source, &view);
            Ok(view)
        }

        fn output_view(
            &mut self,
            output: &ID3D11Texture2D,
        ) -> Result<ID3D11VideoProcessorOutputView, WindowsD3d11Nv12VideoProcessorError> {
            if let Some(view) = cached(&self.output_views, output) {
                return Ok(view);
            }
            let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut view: Option<ID3D11VideoProcessorOutputView> = None;
            // SAFETY: as for the input view.
            unsafe {
                self.video_device.CreateVideoProcessorOutputView(
                    output,
                    &self.enumerator,
                    &desc,
                    Some(&mut view),
                )
            }
            .map_err(|error| {
                WindowsD3d11Nv12VideoProcessorError::new(
                    WindowsD3d11Nv12ShaderReason::SetupFailed,
                    format!("CreateVideoProcessorOutputView: {error}"),
                )
            })?;
            let view = view.ok_or_else(|| {
                WindowsD3d11Nv12VideoProcessorError::new(
                    WindowsD3d11Nv12ShaderReason::SetupFailed,
                    "no video processor output view",
                )
            })?;
            cache(&mut self.output_views, output, &view);
            Ok(view)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_converts_unless_the_video_processor_is_asked_for() {
        for value in [
            None,
            Some(""),
            Some("shader"),
            Some("video-processors"),
            Some("vp"),
        ] {
            assert_eq!(
                windows_nv12_converter_preference(value),
                WindowsD3d11Nv12Converter::Shader,
                "{value:?}"
            );
        }
        for value in ["video-processor", " Video-Processor "] {
            assert_eq!(
                windows_nv12_converter_preference(Some(value)),
                WindowsD3d11Nv12Converter::VideoProcessor,
                "{value:?}"
            );
        }
    }

    #[test]
    fn shader_reasons_are_stable_diagnostics_words() {
        let reasons = [
            WindowsD3d11Nv12ShaderReason::Default,
            WindowsD3d11Nv12ShaderReason::VideoUnavailable,
            WindowsD3d11Nv12ShaderReason::ConversionUnsupported,
            WindowsD3d11Nv12ShaderReason::SetupFailed,
            WindowsD3d11Nv12ShaderReason::FirstDrainFailed,
            WindowsD3d11Nv12ShaderReason::BltFailed,
        ];
        let words: Vec<_> = reasons.iter().map(|reason| reason.as_str()).collect();
        assert_eq!(
            words,
            [
                "default",
                "video-unavailable",
                "conversion-unsupported",
                "setup-failed",
                "first-drain-failed",
                "blt-failed"
            ]
        );
    }

    #[test]
    fn only_a_drained_queue_lets_the_first_blt_run() {
        let timeout = std::time::Duration::from_millis(250);
        assert_eq!(first_blt_after_drain(Ok(true), timeout), Ok(()));

        // A timeout, or an event query GetData refused: no Blt this frame.
        let refused = first_blt_after_drain(Ok(false), timeout).unwrap_err();
        assert_eq!(
            refused.reason,
            WindowsD3d11Nv12ShaderReason::FirstDrainFailed
        );
        assert!(refused.detail.contains("250 ms"), "{}", refused.detail);

        // The query could not be made: the setup error stands.
        let setup = WindowsD3d11Nv12VideoProcessorError::new(
            WindowsD3d11Nv12ShaderReason::SetupFailed,
            "CreateQuery(EVENT): E_OUTOFMEMORY",
        );
        assert_eq!(
            first_blt_after_drain(Err(setup.clone()), timeout),
            Err(setup)
        );
    }
}

/// The two converters on one real device, through the real compositor: the
/// hardware adapter where there is one, else WARP (Windows CI runners have no
/// GPU). Where the adapter has no video processor the compositor must say why
/// and convert with the shader.
#[cfg(all(test, target_os = "windows"))]
mod gpu_tests {
    use super::WindowsD3d11Nv12ShaderReason;
    use crate::windows_d3d11_compositor::{
        WindowsD3d11BgraUpload, WindowsD3d11CanvasOrientation, WindowsD3d11Compositor,
        WindowsD3d11Crop, WindowsD3d11EncodedOutputPlan, WindowsD3d11EncodedOutputRole,
        WindowsD3d11EncodedTarget, WindowsD3d11GpuSource, WindowsD3d11GpuSourceContent,
        WindowsD3d11GpuTargets, WindowsD3d11LayerEffects, WindowsD3d11NormalizedTransform,
        WindowsD3d11OutputDimensions, WindowsD3d11SceneFit, WindowsD3d11SceneLayerInput,
        WindowsD3d11SceneMask, WindowsD3d11SceneOutputTargets, WindowsD3d11ScenePlan,
        WindowsD3d11ScenePlanRequest, WindowsD3d11SceneSourceKind, WindowsD3d11UploadPixelOrder,
        bt709_video_range_reference, build_windows_d3d11_scene_plan,
    };
    use crate::windows_d3d11_device::WindowsD3d11Device;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HMODULE, S_OK};
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
        D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ,
        D3D11_MAPPED_SUBRESOURCE, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_SDK_VERSION,
        D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
        D3D11CreateDevice, ID3D11Device, ID3D11Device5, ID3D11DeviceContext, ID3D11DeviceContext4,
        ID3D11Multithread, ID3D11Query, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter, IDXGIFactory1,
    };
    use windows::core::Interface;

    /// (R, G, B) of the eight blocks: left to right, the top row then the
    /// bottom one.
    const BLOCKS: [(u8, u8, u8); 8] = [
        (255, 255, 255),
        (0, 0, 0),
        (255, 0, 0),
        (0, 255, 0),
        (0, 0, 255),
        (128, 128, 128),
        (255, 255, 0),
        (0, 255, 255),
    ];
    /// Blocks of 80x90.
    const CANVAS: (u32, u32) = (320, 180);
    /// Inside a block, the video processor may round differently from the
    /// shader's integer-shaped BT.709 math, never by more than this.
    const VIDEO_PROCESSOR_TOLERANCE: u8 = 2;

    fn create_device(
        adapter: Option<&IDXGIAdapter>,
        driver: D3D_DRIVER_TYPE,
        video: bool,
    ) -> Option<(ID3D11Device5, ID3D11DeviceContext4)> {
        let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        if video {
            flags |= D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        }
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: the adapter and outputs live for the call.
        unsafe {
            D3D11CreateDevice(
                adapter,
                driver,
                HMODULE::default(),
                flags,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .ok()?;
        let context = context?;
        // The media device is multithread-protected; so is this one.
        if let Ok(multithread) = context.cast::<ID3D11Multithread>() {
            // SAFETY: the context belongs to this thread.
            unsafe {
                let _ = multithread.SetMultithreadProtected(true);
            }
        }
        Some((device?.cast().ok()?, context.cast().ok()?))
    }

    /// The hardware adapter, else WARP; with video support where offered, as
    /// the media device asks for it. `VIDEORC_PROBE_ADAPTER=intel|nvidia|amd`
    /// runs the tests on that adapter instead, with video support.
    fn test_device() -> Option<(ID3D11Device5, ID3D11DeviceContext4)> {
        if let Ok(vendor) = std::env::var("VIDEORC_PROBE_ADAPTER") {
            let adapter = adapter(&vendor).unwrap_or_else(|| panic!("no {vendor} adapter"));
            return Some(
                create_device(Some(&adapter), D3D_DRIVER_TYPE_UNKNOWN, true)
                    .unwrap_or_else(|| panic!("no video device on the {vendor} adapter")),
            );
        }
        let device = [
            (D3D_DRIVER_TYPE_HARDWARE, true),
            (D3D_DRIVER_TYPE_WARP, true),
            (D3D_DRIVER_TYPE_HARDWARE, false),
            (D3D_DRIVER_TYPE_WARP, false),
        ]
        .into_iter()
        .find_map(|(driver, video)| create_device(None, driver, video));
        if device.is_none() {
            eprintln!("skipping: no D3D11 device available in this environment");
        }
        device
    }

    /// A shader fallback from setup is accepted only where no adapter was
    /// named: with `VIDEORC_PROBE_ADAPTER` set, the run is about that
    /// adapter's video processor, so a fallback fails the test instead of
    /// passing without a single Blt.
    fn assert_setup_fallback_allowed(reason: WindowsD3d11Nv12ShaderReason) {
        if let Ok(vendor) = std::env::var("VIDEORC_PROBE_ADAPTER") {
            panic!(
                "the {vendor} adapter was named, so its video processor must convert, but the \
                 shader did ({})",
                reason.as_str()
            );
        }
    }

    fn dimensions((width, height): (u32, u32)) -> WindowsD3d11OutputDimensions {
        WindowsD3d11OutputDimensions::new(width, height).expect("even dimensions")
    }

    /// The eight blocks as BGRA rows.
    fn block_pixels(size: (u32, u32)) -> Vec<u8> {
        block_pixels_shifted(size, 0)
    }

    /// The eight blocks with block `i` showing `BLOCKS[(i + shift) % 8]`:
    /// a shift of 1 changes the color of every block.
    fn block_pixels_shifted((width, height): (u32, u32), shift: usize) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let block = (y / (height / 2) * 4 + x / (width / 4)) as usize;
                let (r, g, b) = BLOCKS[(block + shift) % BLOCKS.len()];
                pixels.extend_from_slice(&[b, g, r, 255]);
            }
        }
        pixels
    }

    /// One full-canvas Display layer; one Primary output at the canvas size
    /// unless `encoded` is false (a Preview-only plan).
    fn plan(device: &WindowsD3d11Device, size: (u32, u32), encoded: bool) -> WindowsD3d11ScenePlan {
        build_windows_d3d11_scene_plan(WindowsD3d11ScenePlanRequest {
            adapter_luid: device.adapter_luid(),
            generation: 1,
            sequence: 1,
            orientation: WindowsD3d11CanvasOrientation::Horizontal,
            canvas_dimensions: dimensions(size),
            layers: vec![WindowsD3d11SceneLayerInput {
                source_id: 1,
                source_kind: WindowsD3d11SceneSourceKind::Display,
                source_dimensions: dimensions(size),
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
            encoded_outputs: if encoded {
                vec![WindowsD3d11EncodedOutputPlan {
                    role: WindowsD3d11EncodedOutputRole::Primary,
                    dimensions: dimensions(size),
                }]
            } else {
                Vec::new()
            },
        })
        .expect("the scene plan")
    }

    fn texture(
        device: &ID3D11Device5,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
    ) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            ..D3D11_TEXTURE2D_DESC::default()
        };
        let mut texture = None;
        // SAFETY: the descriptor and output live for the call.
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.expect("texture");
        texture.expect("texture")
    }

    /// An NV12 render target filled with 0, outside studio range in every
    /// plane, so a converter that writes nothing cannot pass for one that
    /// wrote the answer.
    fn blank_nv12_target(device: &ID3D11Device5, (width, height): (u32, u32)) -> ID3D11Texture2D {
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
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            ..D3D11_TEXTURE2D_DESC::default()
        };
        // NV12 is one subresource: `height` luma rows, then height/2 chroma
        // rows, at one pitch.
        let blank = vec![0_u8; (width * (height + height / 2)) as usize];
        let initial = D3D11_SUBRESOURCE_DATA {
            pSysMem: blank.as_ptr().cast(),
            SysMemPitch: width,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        // SAFETY: the descriptor, initial data and output live for the call.
        unsafe { device.CreateTexture2D(&desc, Some(&initial), Some(&mut texture)) }
            .expect("blank NV12 target");
        texture.expect("blank NV12 target")
    }

    /// Tight Y rows, then interleaved UV rows, without the staging padding.
    fn read_nv12(
        device: &ID3D11Device5,
        context: &ID3D11DeviceContext4,
        texture: &ID3D11Texture2D,
    ) -> Vec<u8> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the output is initialized local storage.
        unsafe { texture.GetDesc(&mut desc) };
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging = None;
        // SAFETY: the descriptor and output live for the call.
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }
            .expect("staging NV12 texture");
        let staging = staging.expect("staging NV12 texture");
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let (width, height) = (desc.Width as usize, desc.Height as usize);
        let rows = height + height / 2;
        let mut out = Vec::with_capacity(width * rows);
        // SAFETY: NV12 has `height` luma rows, then height/2 chroma rows at
        // the same pitch. Both are read before unmapping.
        unsafe {
            context.CopyResource(&staging, texture);
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("map staging NV12 texture");
            for row in 0..rows {
                let start = mapped
                    .pData
                    .cast::<u8>()
                    .add(row * mapped.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(start, width));
            }
            context.Unmap(&staging, 0);
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn compose(
        device: &WindowsD3d11Device,
        compositor: &mut WindowsD3d11Compositor,
        plan: &WindowsD3d11ScenePlan,
        pixels: &[u8],
        size: (u32, u32),
        preview: Option<&ID3D11Texture2D>,
        target: Option<&ID3D11Texture2D>,
    ) {
        compose_revision(device, compositor, plan, pixels, 1, size, preview, target);
    }

    /// As `compose`, with the source's content revision: a new revision
    /// uploads `pixels` again.
    #[allow(clippy::too_many_arguments)]
    fn compose_revision(
        device: &WindowsD3d11Device,
        compositor: &mut WindowsD3d11Compositor,
        plan: &WindowsD3d11ScenePlan,
        pixels: &[u8],
        revision: u64,
        size: (u32, u32),
        preview: Option<&ID3D11Texture2D>,
        target: Option<&ID3D11Texture2D>,
    ) {
        let sources = [WindowsD3d11GpuSource {
            source_id: 1,
            content: WindowsD3d11GpuSourceContent::Upload(WindowsD3d11BgraUpload {
                pixels,
                dimensions: dimensions(size),
                row_pitch: size.0 * 4,
                pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
                content_revision: revision,
                immutable: true,
            }),
        }];
        let targets: Vec<_> = target
            .into_iter()
            .map(|texture| WindowsD3d11EncodedTarget {
                role: WindowsD3d11EncodedOutputRole::Primary,
                texture,
            })
            .collect();
        compositor
            .compose(
                device,
                plan,
                &sources,
                WindowsD3d11GpuTargets {
                    preview_bgra: preview,
                    encoded_nv12: &targets,
                },
            )
            .unwrap_or_else(|error| panic!("compose: {}", error.detail));
    }

    /// The largest difference from the BT.709 studio-range reference inside
    /// each block, as (Y, U, V), away from the block edges where 4:2:0
    /// chroma siting legitimately differs.
    fn worst_block_error(nv12: &[u8], size: (u32, u32)) -> (u8, u8, u8) {
        worst_block_error_shifted(nv12, size, 0)
    }

    /// As `worst_block_error`, against `block_pixels_shifted(size, shift)`.
    fn worst_block_error_shifted(
        nv12: &[u8],
        (width, height): (u32, u32),
        shift: usize,
    ) -> (u8, u8, u8) {
        let (width, height) = (width as usize, height as usize);
        let (block_w, block_h) = (width / 4, height / 2);
        let chroma = &nv12[width * height..];
        let mut worst = (0_u8, 0_u8, 0_u8);
        for index in 0..BLOCKS.len() {
            let (r, g, b) = BLOCKS[(index + shift) % BLOCKS.len()];
            let (x0, y0) = ((index % 4) * block_w, (index / 4) * block_h);
            let (want_y, want_u, want_v) = bt709_video_range_reference(r, g, b);
            for y in y0 + 4..y0 + block_h - 4 {
                for x in x0 + 4..x0 + block_w - 4 {
                    worst.0 = worst.0.max(nv12[y * width + x].abs_diff(want_y));
                }
            }
            for cy in y0 / 2 + 2..(y0 + block_h) / 2 - 2 {
                for cx in x0 / 2 + 2..(x0 + block_w) / 2 - 2 {
                    let at = cy * width + cx * 2;
                    worst.1 = worst.1.max(chroma[at].abs_diff(want_u));
                    worst.2 = worst.2.max(chroma[at + 1].abs_diff(want_v));
                }
            }
        }
        worst
    }

    #[test]
    fn the_video_processor_writes_the_shaders_bt709_studio_range_nv12() {
        let Some((raw_device, raw_context)) = test_device() else {
            return;
        };
        let device = WindowsD3d11Device::from_raw_for_test(raw_device.clone(), raw_context.clone())
            .expect("a media device around the test device");
        let plan = plan(&device, CANVAS, true);
        let pixels = block_pixels(CANVAS);
        let preview = texture(&raw_device, CANVAS, DXGI_FORMAT_B8G8R8A8_UNORM);
        let target = blank_nv12_target(&raw_device, CANVAS);
        let blank = read_nv12(&raw_device, &raw_context, &target);
        assert!(blank.iter().all(|&value| value == 0), "a blank target");

        let mut shader = WindowsD3d11Compositor::new(&device, 1).expect("the shader compositor");
        shader.convert_nv12_with_shader_for_test();
        compose(
            &device,
            &mut shader,
            &plan,
            &pixels,
            CANVAS,
            Some(&preview),
            Some(&target),
        );
        let reference = read_nv12(&raw_device, &raw_context, &target);
        assert_eq!(
            worst_block_error(&reference, CANVAS),
            (0, 0, 0),
            "the shader pass"
        );
        assert_eq!(shader.diagnostics().nv12_shader_frames, 1);
        assert_eq!(shader.diagnostics().nv12_video_processor_frames, 0);

        let mut converter = WindowsD3d11Compositor::new(&device, 1).expect("the compositor");
        converter.convert_nv12_on_video_processor_for_test();
        // The shared Preview scene, then the encoded output's own scene.
        // Each round writes a fresh blank target, so the shader's frame
        // above cannot stand in for one the video processor never wrote.
        for (round, preview) in [Some(&preview), None].into_iter().enumerate() {
            let target = blank_nv12_target(&raw_device, CANVAS);
            compose(
                &device,
                &mut converter,
                &plan,
                &pixels,
                CANVAS,
                preview,
                Some(&target),
            );
            let nv12 = read_nv12(&raw_device, &raw_context, &target);
            let diagnostics = converter.diagnostics();
            if let Some(reason) = diagnostics.nv12_shader_reason {
                assert!(
                    matches!(
                        reason,
                        WindowsD3d11Nv12ShaderReason::VideoUnavailable
                            | WindowsD3d11Nv12ShaderReason::ConversionUnsupported
                            | WindowsD3d11Nv12ShaderReason::SetupFailed
                    ),
                    "an unasked shader fallback must come from setup: {reason:?}"
                );
                assert_setup_fallback_allowed(reason);
                eprintln!(
                    "this adapter has no usable video processor ({}); the shader converted",
                    reason.as_str()
                );
                assert_eq!(nv12, reference, "the fallback is the shader pass");
                assert_eq!(diagnostics.nv12_shader_frames, round as u64 + 1);
                continue;
            }
            assert_eq!(diagnostics.nv12_video_processor_frames, round as u64 + 1);
            assert_eq!(diagnostics.nv12_shader_frames, 0);
            let worst = worst_block_error(&nv12, CANVAS);
            assert!(
                worst.0 <= VIDEO_PROCESSOR_TOLERANCE
                    && worst.1 <= VIDEO_PROCESSOR_TOLERANCE
                    && worst.2 <= VIDEO_PROCESSOR_TOLERANCE,
                "video processor NV12 is off BT.709 studio range by {worst:?} (Y, U, V)"
            );
            let whole_frame = nv12
                .iter()
                .zip(&reference)
                .map(|(left, right)| left.abs_diff(*right))
                .max();
            eprintln!(
                "round {round}: video processor vs reference inside blocks {worst:?}, whole frame vs shader {whole_frame:?}"
            );
        }
    }

    /// Every frame must carry its own scene. Two different scenes alternate,
    /// each frame into a fresh blank target, so a converter that reads the
    /// scene before the frame's draws land (the previous frame, or an
    /// unwritten surface) fails here; repeating one scene could not show it.
    /// Each path runs twice: reading every frame back before the next (the
    /// GPU idle between frames), and queueing all six frames into distinct
    /// targets before any readback, as a session does, so a Blt ordered
    /// against the wrong frame's draws cannot hide behind the readback's wait.
    #[test]
    fn the_video_processor_converts_each_frames_own_scene() {
        const FRAMES: usize = 6;
        let Some((raw_device, raw_context)) = test_device() else {
            return;
        };
        let device = WindowsD3d11Device::from_raw_for_test(raw_device.clone(), raw_context.clone())
            .expect("a media device around the test device");
        let plan = plan(&device, CANVAS, true);
        let scenes = [
            block_pixels_shifted(CANVAS, 0),
            block_pixels_shifted(CANVAS, 1),
        ];
        let mut failures = Vec::new();
        for shared_preview in [true, false] {
            for queued in [false, true] {
                let path = format!(
                    "{}, {}",
                    if shared_preview {
                        "shared Preview scene"
                    } else {
                        "the output's own scene"
                    },
                    if queued {
                        "queued before readback"
                    } else {
                        "read back each frame"
                    }
                );
                let preview = texture(&raw_device, CANVAS, DXGI_FORMAT_B8G8R8A8_UNORM);
                let mut compositor =
                    WindowsD3d11Compositor::new(&device, 1).expect("the compositor");
                compositor.convert_nv12_on_video_processor_for_test();
                let targets: Vec<_> = (0..FRAMES)
                    .map(|_| blank_nv12_target(&raw_device, CANVAS))
                    .collect();
                // Every frame is judged before the test fails, so a failure
                // tells a bad first frame from a converter that is always late.
                let mut errors = vec![(0, 0, 0); FRAMES];
                for (frame, target) in targets.iter().enumerate() {
                    compose_revision(
                        &device,
                        &mut compositor,
                        &plan,
                        &scenes[frame % 2],
                        frame as u64 + 1,
                        CANVAS,
                        shared_preview.then_some(&preview),
                        Some(target),
                    );
                    if !queued {
                        errors[frame] = worst_block_error_shifted(
                            &read_nv12(&raw_device, &raw_context, target),
                            CANVAS,
                            frame % 2,
                        );
                    }
                }
                if queued {
                    for (frame, target) in targets.iter().enumerate() {
                        errors[frame] = worst_block_error_shifted(
                            &read_nv12(&raw_device, &raw_context, target),
                            CANVAS,
                            frame % 2,
                        );
                    }
                }
                let diagnostics = compositor.diagnostics();
                eprintln!(
                    "{path}: worst (Y, U, V) per frame {errors:?}; video processor frames {}, \
                     shader frames {}, shader reason {:?}",
                    diagnostics.nv12_video_processor_frames,
                    diagnostics.nv12_shader_frames,
                    diagnostics.nv12_shader_reason,
                );
                if let Some(reason) = diagnostics.nv12_shader_reason {
                    assert_setup_fallback_allowed(reason);
                } else {
                    assert_eq!(
                        diagnostics.nv12_video_processor_frames, FRAMES as u64,
                        "{path}: every frame on the video processor"
                    );
                }
                for (frame, worst) in errors.iter().enumerate() {
                    if worst.0 > VIDEO_PROCESSOR_TOLERANCE
                        || worst.1 > VIDEO_PROCESSOR_TOLERANCE
                        || worst.2 > VIDEO_PROCESSOR_TOLERANCE
                    {
                        failures.push(format!(
                            "{path}, frame {frame}: NV12 is off its own scene by {worst:?} (Y, U, V)"
                        ));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("; "));
    }

    #[test]
    fn a_failed_video_processor_blt_hands_the_generation_to_the_shader() {
        let Some((raw_device, raw_context)) = test_device() else {
            return;
        };
        let device = WindowsD3d11Device::from_raw_for_test(raw_device.clone(), raw_context.clone())
            .expect("a media device around the test device");
        let plan = plan(&device, CANVAS, true);
        let pixels = block_pixels(CANVAS);
        let target = blank_nv12_target(&raw_device, CANVAS);
        let mut compositor = WindowsD3d11Compositor::new(&device, 1).expect("the compositor");
        compositor.convert_nv12_on_video_processor_for_test();
        compose(
            &device,
            &mut compositor,
            &plan,
            &pixels,
            CANVAS,
            None,
            Some(&target),
        );
        if let Some(reason) = compositor.diagnostics().nv12_shader_reason {
            assert_setup_fallback_allowed(reason);
            eprintln!(
                "this adapter has no usable video processor ({}): only setup fallback runs here",
                reason.as_str()
            );
            return;
        }
        let worst = worst_block_error(&read_nv12(&raw_device, &raw_context, &target), CANVAS);
        assert!(
            worst.0 <= VIDEO_PROCESSOR_TOLERANCE
                && worst.1 <= VIDEO_PROCESSOR_TOLERANCE
                && worst.2 <= VIDEO_PROCESSOR_TOLERANCE,
            "the video processor wrote the first frame: {worst:?}"
        );
        compositor.fail_next_nv12_blt = true;
        // A fresh blank target: what it holds after the frame is the shader's.
        let target = blank_nv12_target(&raw_device, CANVAS);
        compose(
            &device,
            &mut compositor,
            &plan,
            &pixels,
            CANVAS,
            None,
            Some(&target),
        );
        let diagnostics = compositor.diagnostics();
        assert_eq!(
            diagnostics.nv12_shader_reason,
            Some(WindowsD3d11Nv12ShaderReason::BltFailed)
        );
        assert_eq!(diagnostics.nv12_video_processor_frames, 1);
        assert_eq!(diagnostics.nv12_shader_frames, 1);
        let nv12 = read_nv12(&raw_device, &raw_context, &target);
        assert_eq!(
            worst_block_error(&nv12, CANVAS),
            (0, 0, 0),
            "the shader converted"
        );
        // The rest of the generation stays on the shader.
        compose(
            &device,
            &mut compositor,
            &plan,
            &pixels,
            CANVAS,
            None,
            Some(&target),
        );
        let diagnostics = compositor.diagnostics();
        assert_eq!(diagnostics.nv12_video_processor_frames, 1);
        assert_eq!(diagnostics.nv12_shader_frames, 2);
    }

    /// A new processor whose drain before the first Blt times out must not
    /// Blt: that frame and the rest of the generation go to the shader.
    #[test]
    fn a_first_blt_whose_drain_fails_hands_the_generation_to_the_shader() {
        let Some((raw_device, raw_context)) = test_device() else {
            return;
        };
        let device = WindowsD3d11Device::from_raw_for_test(raw_device.clone(), raw_context.clone())
            .expect("a media device around the test device");
        let plan = plan(&device, CANVAS, true);
        let pixels = block_pixels(CANVAS);
        let mut compositor = WindowsD3d11Compositor::new(&device, 1).expect("the compositor");
        compositor.convert_nv12_on_video_processor_for_test();
        compositor.fail_next_nv12_drain = true;
        let target = blank_nv12_target(&raw_device, CANVAS);
        compose(
            &device,
            &mut compositor,
            &plan,
            &pixels,
            CANVAS,
            None,
            Some(&target),
        );
        let diagnostics = compositor.diagnostics();
        match diagnostics.nv12_shader_reason {
            Some(WindowsD3d11Nv12ShaderReason::FirstDrainFailed) => {}
            Some(reason) => {
                // No processor to drain for: setup fell back first.
                assert_setup_fallback_allowed(reason);
                eprintln!(
                    "this adapter has no usable video processor ({}): the drain is never reached",
                    reason.as_str()
                );
                return;
            }
            None => panic!("a failed first drain must hand the frame to the shader"),
        }
        assert_eq!(diagnostics.nv12_video_processor_frames, 0, "no Blt ran");
        assert_eq!(diagnostics.nv12_shader_frames, 1);
        assert_eq!(
            worst_block_error(&read_nv12(&raw_device, &raw_context, &target), CANVAS),
            (0, 0, 0),
            "the shader converted the frame"
        );
        // The rest of the generation stays on the shader.
        let target = blank_nv12_target(&raw_device, CANVAS);
        compose(
            &device,
            &mut compositor,
            &plan,
            &pixels,
            CANVAS,
            None,
            Some(&target),
        );
        let diagnostics = compositor.diagnostics();
        assert_eq!(diagnostics.nv12_video_processor_frames, 0);
        assert_eq!(diagnostics.nv12_shader_frames, 2);
    }

    fn env_u32(name: &str, default: u32) -> u32 {
        std::env::var(name)
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(default)
    }

    fn adapter(vendor: &str) -> Option<IDXGIAdapter> {
        // SAFETY: the factory and adapters are used on this thread only.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
        let mut index = 0;
        // SAFETY: as above; GetDesc1 fills a local description.
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
            index += 1;
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                continue;
            };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let id = match desc.VendorId {
                0x8086 => "intel",
                0x10DE => "nvidia",
                0x1002 => "amd",
                _ => "other",
            };
            let name_len = desc
                .Description
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(128);
            eprintln!(
                "adapter {id}: {}",
                String::from_utf16_lossy(&desc.Description[..name_len])
            );
            if id == vendor {
                return adapter.cast().ok();
            }
        }
        None
    }

    /// Waits for the GPU to finish everything the context has queued.
    fn wait_for_gpu(device: &ID3D11Device5, context: &ID3D11DeviceContext4) -> Duration {
        let started = Instant::now();
        let mut query: Option<ID3D11Query> = None;
        let desc = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        // SAFETY: the description and output live for the call.
        unsafe { device.CreateQuery(&desc, Some(&mut query)) }.expect("event query");
        let query = query.expect("event query");
        let base: ID3D11DeviceContext = context.cast().expect("immediate context");
        // SAFETY: the query belongs to this device; GetData writes at most
        // four bytes into `done`.
        unsafe { base.End(&query) };
        let mut done = 0_u32;
        loop {
            let status = unsafe {
                (Interface::vtable(&base).GetData)(
                    Interface::as_raw(&base),
                    query.as_raw(),
                    std::ptr::from_mut(&mut done).cast(),
                    4,
                    0,
                )
            };
            if status == S_OK {
                break;
            }
            std::thread::yield_now();
        }
        started.elapsed()
    }

    /// #3113 probe, not a gate: what each converter costs on one adapter
    /// that needs no screen. Composes a 1080p30 Preview and Primary output
    /// for `VIDEORC_PROBE_SECONDS` (30) per converter, with
    /// `VIDEORC_PROBE_LOAD` (0) extra Preview-only composes per frame as 3D
    /// load, and prints the GPU engine use of this process, the compositor's
    /// GPU stage timings, and the time to drain the queue after each frame.
    ///
    /// `cargo test -p videorc-backend nv12_converter_probe -- --ignored --nocapture`
    /// (the dev profile builds the backend at opt-level 2)
    /// with `VIDEORC_PROBE_ADAPTER=intel|nvidia|amd` (default intel),
    /// `VIDEORC_PROBE_WIDTH`/`HEIGHT` (1920x1080), `VIDEORC_PROBE_FPS` (30).
    /// `VIDEORC_PROBE_PREVIEW_SHARED=1` makes the Preview scene, which the
    /// converter reads, a `MISC_SHARED` texture: Intel drivers keep those
    /// uncompressed, and the video processor then needs no resolve on 3D.
    #[test]
    #[ignore = "a probe for a named adapter; run it by hand"]
    fn nv12_converter_probe() {
        let vendor = std::env::var("VIDEORC_PROBE_ADAPTER").unwrap_or_else(|_| "intel".into());
        let seconds = env_u32("VIDEORC_PROBE_SECONDS", 30);
        let size = (
            env_u32("VIDEORC_PROBE_WIDTH", 1920),
            env_u32("VIDEORC_PROBE_HEIGHT", 1080),
        );
        let fps = env_u32("VIDEORC_PROBE_FPS", 30).max(1);
        let load = env_u32("VIDEORC_PROBE_LOAD", 0);
        let adapter = adapter(&vendor).unwrap_or_else(|| panic!("no {vendor} adapter"));
        let (raw_device, raw_context) =
            create_device(Some(&adapter), D3D_DRIVER_TYPE_UNKNOWN, true).expect("device");
        let device = WindowsD3d11Device::from_raw_for_test(raw_device.clone(), raw_context.clone())
            .expect("media device");
        let encoded_plan = plan(&device, size, true);
        let preview_plan = plan(&device, size, false);
        // A busy picture: the blocks with a per-pixel ramp over them.
        let mut pixels = block_pixels(size);
        for (index, byte) in pixels.iter_mut().enumerate() {
            if index % 4 != 3 {
                *byte = byte.wrapping_add((index % 251) as u8 / 4);
            }
        }
        let preview = if std::env::var("VIDEORC_PROBE_PREVIEW_SHARED").is_ok_and(|v| v == "1") {
            eprintln!("the Preview scene is a MISC_SHARED texture");
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                MiscFlags: windows::Win32::Graphics::Direct3D11::D3D11_RESOURCE_MISC_SHARED.0
                    as u32,
                ..D3D11_TEXTURE2D_DESC::default()
            };
            let mut shared = None;
            // SAFETY: the descriptor and output live for the call.
            unsafe { raw_device.CreateTexture2D(&desc, None, Some(&mut shared)) }
                .expect("shared texture");
            shared.expect("shared texture")
        } else {
            texture(&raw_device, size, DXGI_FORMAT_B8G8R8A8_UNORM)
        };
        let load_preview = texture(&raw_device, size, DXGI_FORMAT_B8G8R8A8_UNORM);
        let targets: Vec<_> = (0..4)
            .map(|_| texture(&raw_device, size, DXGI_FORMAT_NV12))
            .collect();
        let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
        for shader in [true, false] {
            let label = if shader { "shader" } else { "video-processor" };
            let mut compositor = WindowsD3d11Compositor::new(&device, 1).expect("compositor");
            let mut load_compositor = WindowsD3d11Compositor::new(&device, 1).expect("compositor");
            if shader {
                compositor.convert_nv12_with_shader_for_test();
            } else {
                compositor.convert_nv12_on_video_processor_for_test();
            }
            // Warm up first: the video processor's setup stays out of the
            // numbers, and this process's GPU engine counters exist (they
            // appear with its first work on an engine) before sampling.
            for frame in 0..fps {
                compose(
                    &device,
                    &mut compositor,
                    &encoded_plan,
                    &pixels,
                    size,
                    Some(&preview),
                    Some(&targets[frame as usize % targets.len()]),
                );
            }
            wait_for_gpu(&raw_device, &raw_context);
            let warm = compositor.diagnostics();
            let session = format!("nv12-probe-{label}");
            crate::gpu_engine_usage::begin_session(&session);
            let started = Instant::now();
            let mut next = started;
            let (mut frames, mut late) = (0_u64, 0_u64);
            let mut drains = Vec::new();
            let mut compose_cpu = Vec::new();
            while started.elapsed() < Duration::from_secs(u64::from(seconds)) {
                for _ in 0..load {
                    compose(
                        &device,
                        &mut load_compositor,
                        &preview_plan,
                        &pixels,
                        size,
                        Some(&load_preview),
                        None,
                    );
                }
                let compose_started = Instant::now();
                let target = &targets[(frames % targets.len() as u64) as usize];
                compose(
                    &device,
                    &mut compositor,
                    &encoded_plan,
                    &pixels,
                    size,
                    Some(&preview),
                    Some(target),
                );
                compose_cpu.push(compose_started.elapsed());
                drains.push(wait_for_gpu(&raw_device, &raw_context));
                frames += 1;
                next += interval;
                let now = Instant::now();
                if next > now {
                    std::thread::sleep(next - now);
                } else {
                    late += 1;
                    next = now;
                }
            }
            let elapsed = started.elapsed().as_secs_f64();
            let usage = crate::gpu_engine_usage::finish_session(&session).unwrap_or_default();
            let percentile = |values: &mut Vec<Duration>, p: f64| {
                values.sort();
                values
                    .get(((values.len() as f64 - 1.0) * p).round() as usize)
                    .map_or(0.0, |value| value.as_secs_f64() * 1000.0)
            };
            let diagnostics = compositor.diagnostics();
            eprintln!(
                "=== {label} on {vendor}, {}x{} at {fps} fps, load {load}",
                size.0, size.1
            );
            eprintln!(
                "frames {frames} in {elapsed:.1} s ({:.1} fps), late ticks {late}; video processor {} shader {} reason {:?}",
                frames as f64 / elapsed,
                diagnostics.nv12_video_processor_frames - warm.nv12_video_processor_frames,
                diagnostics.nv12_shader_frames - warm.nv12_shader_frames,
                diagnostics
                    .nv12_shader_reason
                    .map(WindowsD3d11Nv12ShaderReason::as_str),
            );
            eprintln!(
                "compose CPU p50/p95 {:.2}/{:.2} ms; drain after compose p50/p95 {:.2}/{:.2} ms",
                percentile(&mut compose_cpu, 0.5),
                percentile(&mut compose_cpu, 0.95),
                percentile(&mut drains, 0.5),
                percentile(&mut drains, 0.95),
            );
            eprintln!("GPU stages: {:?}", compositor.gpu_timings());
            eprintln!("{usage}");
        }
    }
}
