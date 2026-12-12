//! Headless GLES scene compositor. All GL names, mappings and fences live on
//! one thread. Row zero in every texture represents the top of the picture,
//! including in clip space (logical top maps to GL's bottom at every pass).
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, LazyLock, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use glow::HasContext;

use crate::live_background::gl::{
    HeadlessGlesContext, UnmapBuffer, compositor_quarantine, is_software_renderer, link_program,
    pick_compositor_node,
};
use crate::protocol::LiveBackgroundStillReason;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GpuCompositorMode {
    Auto,
    Disabled,
}

impl GpuCompositorMode {
    fn parse(value: Option<&str>) -> Self {
        match value.unwrap_or("auto").trim().to_ascii_lowercase().as_str() {
            "auto" | "1" | "on" | "true" => Self::Auto,
            _ => Self::Disabled,
        }
    }
    pub(crate) fn from_env() -> Self {
        Self::parse(
            std::env::var("VIDEORC_LINUX_GPU_COMPOSITOR")
                .ok()
                .as_deref(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GpuFallbackReason {
    Disabled,
    ZeroCanvas,
    ChromaKey,
    EditorChrome,
    NoHardware,
    Quarantined,
    SoftwareRenderer,
    ContextLost,
    InvalidInput,
}

impl GpuFallbackReason {
    /// Non-`None` only when an eligible hardware GLES path failed unexpectedly
    /// (reported as `CpuFallback`); disabled, unavailable, or ineligible paths
    /// stay on the expected `Cpu` backend.
    pub(crate) fn fallback_message(self) -> Option<&'static str> {
        match self {
            Self::ContextLost => Some("Linux GLES compositor lost its context"),
            Self::InvalidInput => Some("Linux GLES compositor rejected an eligible scene"),
            Self::Disabled
            | Self::ZeroCanvas
            | Self::ChromaKey
            | Self::EditorChrome
            | Self::NoHardware
            | Self::Quarantined
            | Self::SoftwareRenderer => None,
        }
    }
}

/// Pass the worker's startup/health result here so scene selection requires no
/// GL calls on the compositor thread.
pub(crate) fn preflight(
    mode: GpuCompositorMode,
    canvas: (u32, u32),
    chroma_key: bool,
    editor_chrome: bool,
    hardware: Result<(), GpuFallbackReason>,
) -> Result<(), GpuFallbackReason> {
    if mode == GpuCompositorMode::Disabled {
        return Err(GpuFallbackReason::Disabled);
    }
    if canvas.0 == 0 || canvas.1 == 0 {
        return Err(GpuFallbackReason::ZeroCanvas);
    }
    if chroma_key {
        return Err(GpuFallbackReason::ChromaKey);
    }
    if editor_chrome {
        return Err(GpuFallbackReason::EditorChrome);
    }
    hardware
}

#[derive(Clone, Copy)]
pub(crate) enum GpuLayerMask {
    None,
    RoundedRect { radius_px: f32 },
    Circle,
}

/// Affine adjustments in gamma-encoded RGB. Neutral settings are (0, 1, 1).
#[derive(Clone, Copy)]
pub(crate) struct GpuCameraLook {
    pub(crate) brightness: f32,
    pub(crate) contrast: f32,
    pub(crate) saturation: f32,
}

#[derive(Clone)]
pub(crate) struct GpuTextureSource {
    pub(crate) source_key: u64,
    pub(crate) frame_id: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) is_bgra: bool,
    pub(crate) pixels: Arc<dyn AsRef<[u8]> + Send + Sync>,
}

#[derive(Clone)]
pub(crate) struct GpuLayer {
    pub(crate) source: GpuTextureSource,
    /// x, y, width, height in top-down canvas pixels.
    pub(crate) dest_rect: [i32; 4],
    /// Origin and extent in top-down source pixels, before normalization.
    pub(crate) src_pixel_rect: [f32; 4],
    pub(crate) mirror_x: bool,
    pub(crate) bilinear: bool,
    pub(crate) mask: GpuLayerMask,
    pub(crate) camera_look: Option<GpuCameraLook>,
    pub(crate) opaque: bool,
    pub(crate) premultiplied_alpha: bool,
}

pub(crate) struct GpuCompositeRequest {
    pub(crate) canvas_width: u32,
    pub(crate) canvas_height: u32,
    pub(crate) background_rgba: [u8; 4],
    pub(crate) layers: Vec<GpuLayer>,
    pub(crate) preview_size: Option<(u32, u32)>,
    /// Match the CPU scene blit's pixel origins, alpha threshold and co-sited chroma.
    pub(crate) cpu_scene_sampling: bool,
    pub(crate) privacy_generation: u64,
    pub(crate) output_i420: Vec<u8>,
    pub(crate) output_preview_bgra: Option<Vec<u8>>,
}

impl GpuCompositeRequest {
    pub(crate) fn scene(
        canvas: (u32, u32),
        layers: Vec<GpuLayer>,
        privacy_generation: u64,
        max_size: u32,
        bytes: &mut Vec<u8>,
    ) -> Option<Self> {
        if !valid_texture_size(canvas, max_size)
            || layers.iter().any(|layer| {
                !valid_texture_size((layer.source.width, layer.source.height), max_size)
            })
        {
            return None;
        }
        Some(Self {
            canvas_width: canvas.0,
            canvas_height: canvas.1,
            background_rgba: [0, 0, 0, 255],
            layers,
            preview_size: None,
            cpu_scene_sampling: true,
            privacy_generation,
            output_i420: std::mem::take(bytes),
            output_preview_bgra: None,
        })
    }
}

pub(crate) struct GpuCompositeOutput {
    pub(crate) i420: Vec<u8>,
    #[cfg_attr(not(test), allow(dead_code, reason = "optional preview readback"))]
    pub(crate) preview_bgra: Option<Vec<u8>>,
    pub(crate) upload_us: u64,
    pub(crate) render_us: u64,
    pub(crate) readback_us: u64,
    pub(crate) cache_hits: usize,
    pub(crate) cache_misses: usize,
}

const STARTUP_TIMEOUT: Duration = Duration::from_secs(2);
const COMMAND_TIMEOUT: Duration = Duration::from_millis(500);
const TEARDOWN_TIMEOUT: Duration = Duration::from_millis(500);

#[cfg(test)]
static HARDWARE_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Explicit opt-in gate for tests that touch live Linux GLES hardware: requires
/// a known-safe device pin (`VIDEORC_LINUX_GPU_COMPOSITOR_DEVICE`) and an
/// isolated writable quarantine profile (never the developer's real profile).
#[cfg(test)]
pub(crate) fn hardware_test_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
    use crate::linux_vaapi::{ProbeQuarantine, parse_device_pin};
    use crate::live_background::gl::COMPOSITOR_DEVICE_PIN;

    let pin = std::env::var(COMPOSITOR_DEVICE_PIN).ok();
    let Ok(Some(_)) = parse_device_pin(pin.as_deref()) else {
        eprintln!(
            "SKIP Linux GLES hardware test (set {COMPOSITOR_DEVICE_PIN}=/dev/dri/renderD* to opt in)"
        );
        return None;
    };
    let profile_dir = ProbeQuarantine::default_directory();
    let machine_db = crate::storage::platform_default_database_path();
    if profile_dir.parent().is_some() && profile_dir.parent() == machine_db.parent() {
        eprintln!(
            "SKIP Linux GLES hardware test (refusing to use the real profile directory {})",
            profile_dir.display()
        );
        return None;
    }
    let guard = HARDWARE_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let quarantine_dir = profile_dir.with_file_name("linux-gpu-compositor");
    let write_check = quarantine_dir.join(".write-check");
    if let Err(error) = std::fs::create_dir_all(&quarantine_dir)
        .and_then(|_| std::fs::write(&write_check, b""))
        .and_then(|_| std::fs::remove_file(&write_check))
    {
        eprintln!(
            "SKIP Linux GLES hardware test (isolated profile {} is not writable: {error})",
            quarantine_dir.display()
        );
        return None;
    }
    Some(guard)
}

/// Tracks in-flight worker teardown independently of the render thread so
/// normal stop stays bounded and a stalled driver teardown cannot be bypassed
/// by a replacement worker reopening EGL.
#[derive(Debug, Default)]
struct CleanupTracker {
    in_flight: Mutex<usize>,
    finished: Condvar,
}

impl CleanupTracker {
    fn acquire(self: &Arc<Self>, timeout: Duration) -> Option<WorkerLease> {
        let deadline = Instant::now() + timeout;
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while *in_flight > 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (guard, result) = self
                .finished
                .wait_timeout(in_flight, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            in_flight = guard;
            if result.timed_out() && *in_flight > 0 {
                return None;
            }
        }
        *in_flight += 1;
        Some(WorkerLease {
            tracker: Arc::clone(self),
        })
    }
}

struct WorkerLease {
    tracker: Arc<CleanupTracker>,
}

impl Drop for WorkerLease {
    fn drop(&mut self) {
        let mut in_flight = self
            .tracker
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *in_flight = in_flight.saturating_sub(1);
        self.tracker.finished.notify_all();
    }
}

static COMPOSITOR_CLEANUP: LazyLock<Arc<CleanupTracker>> = LazyLock::new(Default::default);

type CompositeResult = Result<GpuCompositeOutput, (GpuFallbackReason, Option<Vec<u8>>)>;
enum Command {
    Composite(GpuCompositeRequest, mpsc::Sender<CompositeResult>),
    Invalidate(mpsc::Sender<()>),
    Stop,
}

#[derive(Debug)]
pub(crate) struct LinuxGlCompositor {
    commands: Option<mpsc::SyncSender<Command>>,
    done: Option<mpsc::Receiver<()>>,
    worker: Option<JoinHandle<()>>,
    teardown_timeout: Duration,
    max_texture_size: u32,
    healthy: bool,
}

impl LinuxGlCompositor {
    pub(crate) fn open() -> Result<Self, GpuFallbackReason> {
        if GpuCompositorMode::from_env() == GpuCompositorMode::Disabled {
            return Err(GpuFallbackReason::Disabled);
        }
        Self::start()
    }

    fn start() -> Result<Self, GpuFallbackReason> {
        let Some(lease) = COMPOSITOR_CLEANUP.acquire(TEARDOWN_TIMEOUT) else {
            tracing::warn!("Previous Linux GLES worker is still tearing down; refusing reopen");
            return Err(GpuFallbackReason::ContextLost);
        };
        let (commands, rx) = mpsc::sync_channel(1);
        let (ready, startup) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("linux-gpu-compositor".into())
            .spawn(move || {
                let outcome = run_worker(&ready, rx);
                // Release the cleanup lease only after Renderer, EGL context,
                // and ArmedProbe have all finished dropping, and before telling
                // Drop/startup callers that teardown is done.
                drop(lease);
                let _ = done_tx.send(());
                if let Err(reason) = outcome {
                    let _ = ready.send(Err(reason));
                }
            })
            .map_err(|_| GpuFallbackReason::ContextLost)?;
        // Until startup succeeds the handle is detached on error. EGL setup or
        // cleanup may still be inside the driver when the deadline expires;
        // `lease` stays held by the worker until it exits.
        let max_texture_size = startup
            .recv_timeout(STARTUP_TIMEOUT)
            .map_err(|_| GpuFallbackReason::ContextLost)??;
        Ok(Self {
            commands: Some(commands),
            done: Some(done_rx),
            worker: Some(worker),
            teardown_timeout: TEARDOWN_TIMEOUT,
            max_texture_size,
            healthy: true,
        })
    }

    pub(crate) fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    fn round_trip<T>(
        &mut self,
        command: Command,
        reply: mpsc::Receiver<T>,
    ) -> Result<T, Option<Vec<u8>>> {
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let unsent = if self.healthy
            && let Some(commands) = self.commands.as_ref()
        {
            match commands.try_send(command) {
                Ok(()) => {
                    return reply
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .map_err(|_| {
                            self.healthy = false;
                            None
                        });
                }
                Err(
                    mpsc::TrySendError::Full(command) | mpsc::TrySendError::Disconnected(command),
                ) => command,
            }
        } else {
            command
        };
        self.healthy = false;
        Err(match unsent {
            Command::Composite(request, _) => Some(request.output_i420),
            _ => None,
        })
    }

    pub(crate) fn composite(&mut self, request: GpuCompositeRequest) -> CompositeResult {
        let (reply, rx) = mpsc::channel();
        let result = self
            .round_trip(Command::Composite(request, reply), rx)
            .map_err(|bytes| (GpuFallbackReason::ContextLost, bytes))?;
        if matches!(result, Err((GpuFallbackReason::ContextLost, _))) {
            self.healthy = false;
        }
        result
    }

    pub(crate) fn invalidate_sources(&mut self) -> Result<(), GpuFallbackReason> {
        let (reply, rx) = mpsc::channel();
        self.round_trip(Command::Invalidate(reply), rx)
            .map_err(|_| GpuFallbackReason::ContextLost)
    }
}

fn run_worker(
    ready: &mpsc::Sender<Result<u32, GpuFallbackReason>>,
    rx: mpsc::Receiver<Command>,
) -> Result<(), GpuFallbackReason> {
    let node = pick_compositor_node().map_err(|reason| match reason {
        LiveBackgroundStillReason::QuarantinedNode => GpuFallbackReason::Quarantined,
        _ => GpuFallbackReason::NoHardware,
    })?;
    let quarantine = compositor_quarantine();
    let probe = quarantine
        .begin_probe(&node, "linux-gpu-compositor-gles")
        .map_err(|error| {
            tracing::warn!(%error, "Could not arm the compositor probe sentinel");
            GpuFallbackReason::ContextLost
        })?;
    let mut startup_probe = Some(probe);
    let context = HeadlessGlesContext::open(&node.path).map_err(|detail| {
        tracing::warn!(%detail, "Could not open compositor EGL context");
        GpuFallbackReason::NoHardware
    })?;
    if is_software_renderer(&context.renderer_name()) {
        return Err(GpuFallbackReason::SoftwareRenderer);
    }
    let mut state = Renderer::new(&context).map_err(|detail| {
        tracing::warn!(%detail, "Could not initialize compositor GL resources");
        GpuFallbackReason::ContextLost
    })?;
    if ready.send(Ok(state.max_size)).is_err() {
        return Ok(());
    }
    while let Ok(command) = rx.recv() {
        match command {
            Command::Composite(mut request, reply) => {
                let result = state.render(&mut request);
                if result.is_ok()
                    && let Some(probe) = startup_probe.take()
                    && let Err(error) = probe.finish()
                {
                    tracing::warn!(%error, "Could not clear the compositor probe sentinel");
                }
                let lost = matches!(result, Err(GpuFallbackReason::ContextLost));
                let result = result.map_err(|reason| (reason, Some(request.output_i420)));
                let _ = reply.send(result);
                if lost {
                    break;
                }
            }
            Command::Invalidate(reply) => {
                state.clear_sources();
                let _ = reply.send(());
            }
            Command::Stop => break,
        }
    }
    Ok(())
}

impl Drop for LinuxGlCompositor {
    fn drop(&mut self) {
        let commands = self.commands.take();
        if !self.healthy {
            drop(commands);
            return; // Detach immediately; the worker's lease still tracks cleanup.
        }
        if let Some(commands) = commands {
            let _ = commands.try_send(Command::Stop);
            drop(commands);
        }
        if let Some(done) = self.done.take()
            && done.recv_timeout(self.teardown_timeout).is_ok()
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

const QUAD: &str = "#version 300 es
uniform vec4 rect; // normalized offset and extent in the canvas
out highp vec2 local;
void main() {
    local = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    gl_Position = vec4(2.0 * (rect.xy + local * rect.zw) - 1.0, 0.0, 1.0);
}";

const DRAW: &str = "#version 300 es
precision highp float;
uniform highp sampler2D src;
uniform vec4 pixelCrop;
uniform vec2 extent;
uniform float radius;
uniform bool mirrorX, bgra, opaque, premult, cpuScene, linearSample;
uniform vec3 look;
in highp vec2 local;
out vec4 color;
void main() {
    vec2 halfSize = extent * 0.5;
    vec2 distanceFromCenter = abs((local - 0.5) * extent);
    if (radius < 0.0) {
        if (length(distanceFromCenter) > min(halfSize.x, halfSize.y)) discard;
    } else if (radius > 0.0) {
        float r = min(radius, min(halfSize.x, halfSize.y));
        if (length(max(distanceFromCenter - halfSize + r, 0.0)) > r) discard;
    }
    vec2 uv = vec2(mirrorX ? 1.0-local.x : local.x, local.y);
    vec2 size = vec2(textureSize(src, 0));
    uv = (pixelCrop.xy + pixelCrop.zw * uv) / size;
    if (cpuScene) {
        vec2 origin = pixelCrop.xy;
        vec2 span = pixelCrop.zw;
        vec2 index = floor(local * extent);
        if (linearSample) {
            vec2 lo = clamp(origin, vec2(0), size - 1.0);
            vec2 hi = clamp(origin + span - 1.0, vec2(0), size - 1.0);
            vec2 pos = origin + (index + 0.5) * span / extent - 0.5;
            // A sub-texel crop samples its midpoint (linear_source_tap).
            vec2 mid = (lo + hi) * 0.5;
            uv = (clamp(pos, min(lo, mid), max(hi, mid)) + 0.5) / size;
        } else {
            uv = (floor(origin + index * span / extent) + 0.5) / size;
        }
        if (mirrorX) uv.x = 1.0 - uv.x;
    }
    vec4 pixel = texture(src, uv);
    if (cpuScene && pixel.a * 255.0 < 15.5) discard;
    vec3 rgb = bgra ? pixel.bgr : pixel.rgb;
    if (premult && !opaque && pixel.a > 0.0) rgb /= pixel.a;
    float luma = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
    rgb = clamp(vec3(luma + look.x + (look.y - 1.0) * (luma - 0.5))
                + look.z * (rgb - luma), 0.0, 1.0);
    float alpha = opaque ? 1.0 : pixel.a;
    color = vec4(rgb * alpha, alpha);
}";

// Plane byte packing uses color.rs's fixed-point studio-swing matrix. Pad a
// partial last chroma block by extending its final column/row.
const PACK: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
uniform int plane;
uniform bool cpuScene;
out vec4 color;
ivec3 rgb(ivec2 p) {
    p = min(p, textureSize(src, 0) - 1);
    return ivec3(texelFetch(src, p, 0).rgb * 255.0 + 0.5);
}
int sampleByte(ivec2 p) {
    if (plane == 0) {
        ivec3 c = rgb(p);
        return 16 + ((11968*c.r + 40258*c.g + 4064*c.b + 32768) >> 16);
    }
    p *= 2;
    ivec3 c = cpuScene ? rgb(p) : (rgb(p) + rgb(p+ivec2(1,0)) + rgb(p+ivec2(0,1)) + rgb(p+1) + 2) / 4;
    if (plane == 1) return 128 + ((-6596*c.r - 22189*c.g + 28785*c.b + 32768) >> 16);
    return 128 + ((28785*c.r - 26147*c.g - 2638*c.b + 32768) >> 16);
}
void main() {
    ivec2 p = ivec2(gl_FragCoord.xy) * ivec2(4,1);
    color = vec4(sampleByte(p), sampleByte(p+ivec2(1,0)),
                 sampleByte(p+ivec2(2,0)), sampleByte(p+ivec2(3,0))) / 255.0;
}";

const PREVIEW: &str = "#version 300 es
precision highp float;
uniform highp sampler2D src;
in highp vec2 local;
out vec4 color;
void main() { color = texture(src, local).bgra; }";

type Size = (u32, u32);
type SourceKey = (u64, u64, u32, u32);
const CACHE_ENTRIES: usize = 32;
const CACHE_BYTES: u64 = 128 << 20;

fn rgba_bytes(size: Size) -> u64 {
    u64::from(size.0) * u64::from(size.1) * 4
}

fn valid_texture_size(size: Size, max_size: u32) -> bool {
    size.0 > 0
        && size.1 > 0
        && size.0 <= max_size
        && size.1 <= max_size
        && rgba_bytes(size) <= i32::MAX as u64
}

fn filter(gl: &glow::Context, bilinear: bool) {
    let value = if bilinear {
        glow::LINEAR
    } else {
        glow::NEAREST
    };
    unsafe {
        for pname in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, pname, value as i32);
        }
    }
}

struct Texture<'g> {
    gl: &'g glow::Context,
    name: glow::Texture,
    size: Size,
}

impl<'g> Texture<'g> {
    fn new(gl: &'g glow::Context, size: Size, data: Option<&[u8]>) -> Result<Self, String> {
        unsafe {
            let texture = Self {
                gl,
                name: gl.create_texture()?,
                size,
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(texture.name));
            filter(gl, true);
            for pname in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, pname, glow::CLAMP_TO_EDGE as i32);
            }
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                size.0 as i32,
                size.1 as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(data),
            );
            check_gl(gl)?;
            Ok(texture)
        }
    }
}
impl Drop for Texture<'_> {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_texture(self.name);
        }
    }
}

struct Target<'g> {
    texture: Texture<'g>,
    fbo: glow::Framebuffer,
}
impl<'g> Target<'g> {
    fn new(gl: &'g glow::Context, size: Size) -> Result<Self, String> {
        let texture = Texture::new(gl, size, None)?;
        unsafe {
            let target = Self {
                texture,
                fbo: gl.create_framebuffer()?,
            };
            target.bind();
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(target.texture.name),
                0,
            );
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("incomplete framebuffer {status:#x}"));
            }
            Ok(target)
        }
    }

    fn bind(&self) {
        let gl = self.texture.gl;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.texture.size.0 as i32, self.texture.size.1 as i32);
        }
    }
}
impl Drop for Target<'_> {
    fn drop(&mut self) {
        unsafe {
            self.texture.gl.delete_framebuffer(self.fbo);
        }
    }
}

struct Program<'g> {
    gl: &'g glow::Context,
    name: glow::Program,
    uniforms: std::collections::HashMap<&'static str, glow::UniformLocation>,
}
impl<'g> Program<'g> {
    fn new(
        gl: &'g glow::Context,
        fragment: &str,
        uniforms: &[&'static str],
    ) -> Result<Self, String> {
        let name = unsafe { link_program(gl, QUAD, fragment)? };
        let mut program = Self {
            gl,
            name,
            uniforms: Default::default(),
        };
        for &uniform in uniforms {
            let location = unsafe { gl.get_uniform_location(name, uniform) }
                .ok_or_else(|| format!("missing shader uniform {uniform}"))?;
            program.uniforms.insert(uniform, location);
        }
        Ok(program)
    }
    fn at(&self, name: &str) -> Option<&glow::UniformLocation> {
        self.uniforms.get(name)
    }

    fn bind(&self, rect: [f32; 4]) {
        unsafe {
            self.gl.use_program(Some(self.name));
            self.gl.uniform_4_f32_slice(self.at("rect"), &rect);
        }
    }
}
impl Drop for Program<'_> {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_program(self.name);
        }
    }
}

fn check_gl(gl: &glow::Context) -> Result<(), String> {
    let error = unsafe { gl.get_error() };
    if error == glow::NO_ERROR {
        Ok(())
    } else {
        Err(format!("GL error {error:#x}"))
    }
}

/// Number of meaningful bytes and padded bytes per row in each PBO transfer.
#[derive(Clone, Copy)]
struct Transfer {
    row: usize,
    stride: usize,
    rows: usize,
    preview: bool,
}

struct PackBuffer<'g> {
    gl: &'g glow::Context,
    buffer: glow::Buffer,
    unmap_buffer: UnmapBuffer,
    capacity: usize,
    pending: Option<(glow::Fence, Transfer)>,
}

impl<'g> PackBuffer<'g> {
    fn new(gl: &'g glow::Context, unmap_buffer: UnmapBuffer) -> Result<Self, String> {
        Ok(Self {
            gl,
            buffer: unsafe { gl.create_buffer()? },
            unmap_buffer,
            capacity: 0,
            pending: None,
        })
    }

    fn issue(&mut self, transfer: Transfer) -> Result<(), String> {
        debug_assert!(self.pending.is_none());
        let gl = self.gl;
        let bytes = transfer.stride * transfer.rows;
        unsafe {
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.buffer));
            if bytes > self.capacity {
                gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, bytes as i32, glow::STREAM_READ);
                self.capacity = bytes;
            }
            gl.read_pixels(
                0,
                0,
                (transfer.stride / 4) as i32,
                transfer.rows as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::BufferOffset(0),
            );
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            self.pending = Some((
                gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0)?,
                transfer,
            ));
            check_gl(gl)
        }
    }

    fn collect(&mut self, i420: &mut Vec<u8>, preview: &mut Option<Vec<u8>>) -> Result<(), String> {
        let Some((fence, transfer)) = self.pending.take() else {
            return Ok(());
        };
        let gl = self.gl;
        let bytes = transfer.stride * transfer.rows;
        let out = if transfer.preview {
            preview.as_mut().expect("requested preview")
        } else {
            i420
        };
        out.reserve(transfer.row * transfer.rows);
        unsafe {
            let status = gl.client_wait_sync(fence, glow::SYNC_FLUSH_COMMANDS_BIT, 250_000_000);
            gl.delete_sync(fence);
            if !matches!(status, glow::ALREADY_SIGNALED | glow::CONDITION_SATISFIED) {
                return Err(format!("pixel-pack fence wait returned {status:#x}"));
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.buffer));
            let ptr =
                gl.map_buffer_range(glow::PIXEL_PACK_BUFFER, 0, bytes as i32, glow::MAP_READ_BIT);
            if ptr.is_null() {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
                return Err("could not map pixel pack buffer".into());
            }
            let pixels = std::slice::from_raw_parts(ptr, bytes);
            if transfer.stride == transfer.row {
                out.extend_from_slice(pixels);
            } else {
                for row in pixels.chunks_exact(transfer.stride) {
                    out.extend_from_slice(&row[..transfer.row]);
                }
            }
            let unmapped = (self.unmap_buffer)(glow::PIXEL_PACK_BUFFER);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            if unmapped == glow::FALSE {
                return Err("pixel pack buffer data store was corrupted".into());
            }
            check_gl(gl)
        }
    }
}

impl Drop for PackBuffer<'_> {
    fn drop(&mut self) {
        unsafe {
            if let Some((fence, _)) = self.pending.take() {
                self.gl.delete_sync(fence);
            }
            self.gl.delete_buffer(self.buffer);
        }
    }
}

struct Renderer<'g> {
    gl: &'g glow::Context,
    draw: Program<'g>,
    pack: Program<'g>,
    preview: Program<'g>,
    vao: glow::VertexArray,
    max_size: u32,
    sources: VecDeque<(SourceKey, Texture<'g>)>,
    cache_bytes: u64,
    generation: Option<u64>,
    scene: Option<Target<'g>>,
    // Luma, chroma (reused for U and V), and preview.
    targets: [Option<Target<'g>>; 3],
    pbos: [PackBuffer<'g>; 2],
}

impl<'g> Renderer<'g> {
    fn new(context: &'g HeadlessGlesContext) -> Result<Self, String> {
        let gl = context.gl();
        let max_size =
            u32::try_from(unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) }).unwrap_or(0);
        if max_size == 0 {
            return Err("invalid GL_MAX_TEXTURE_SIZE".into());
        }
        let unmap_buffer = context.unmap_buffer_proc()?;
        let draw = Program::new(
            gl,
            DRAW,
            &[
                "rect",
                "pixelCrop",
                "extent",
                "radius",
                "mirrorX",
                "bgra",
                "opaque",
                "premult",
                "look",
                "cpuScene",
                "linearSample",
            ],
        )?;
        let pack = Program::new(gl, PACK, &["rect", "plane", "cpuScene"])?;
        let preview = Program::new(gl, PREVIEW, &["rect"])?;
        let pbos = [
            PackBuffer::new(gl, unmap_buffer)?,
            PackBuffer::new(gl, unmap_buffer)?,
        ];
        let vao = unsafe {
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            gl.disable(glow::DITHER);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            vao
        };
        let renderer = Self {
            gl,
            draw,
            pack,
            preview,
            vao,
            max_size,
            sources: VecDeque::new(),
            cache_bytes: 0,
            generation: None,
            scene: None,
            targets: [None, None, None],
            pbos,
        };
        check_gl(gl)?;
        Ok(renderer)
    }

    fn clear_sources(&mut self) {
        self.sources.clear();
        self.cache_bytes = 0;
    }

    /// A cache hit returns no upload time. Sources above the byte budget live
    /// only for this draw, so a large layer can coexist with cached overlays.
    fn draw_source(
        &mut self,
        layer: &GpuLayer,
        canvas: Size,
    ) -> Result<Option<std::time::Duration>, String> {
        let src = &layer.source;
        let key = (src.source_key, src.frame_id, src.width, src.height);
        if let Some(index) = self
            .sources
            .iter()
            .position(|(cached, _)| cached.0 == src.source_key)
        {
            let (cached, texture) = self.sources.remove(index).expect("cached source");
            if cached == key {
                self.draw_layer(layer, texture.name, canvas);
                self.sources.push_back((cached, texture));
                return Ok(None);
            }
            // Drop the previous frame even if its replacement exceeds the budget.
            self.cache_bytes -= rgba_bytes(texture.size);
        }
        let size = (src.width, src.height);
        let bytes = rgba_bytes(size);
        let cacheable = bytes <= CACHE_BYTES;
        if cacheable {
            while self.sources.len() >= CACHE_ENTRIES || self.cache_bytes + bytes > CACHE_BYTES {
                let (_, oldest) = self.sources.pop_front().expect("nonempty cache");
                self.cache_bytes -= rgba_bytes(oldest.size);
            }
        }
        let before = Instant::now();
        let texture = Texture::new(self.gl, size, Some(src.pixels.as_ref().as_ref()))?;
        let upload = before.elapsed();
        self.draw_layer(layer, texture.name, canvas);
        if cacheable {
            self.sources.push_back((key, texture));
            self.cache_bytes += bytes;
        }
        Ok(Some(upload))
    }

    fn draw_layer(&self, layer: &GpuLayer, texture: glow::Texture, canvas: Size) {
        let gl = self.gl;
        let [x, y, w, h] = layer.dest_rect.map(|n| n as f32);
        self.draw.bind([
            x / canvas.0 as f32,
            y / canvas.1 as f32,
            w / canvas.0 as f32,
            h / canvas.1 as f32,
        ]);
        let radius = match layer.mask {
            GpuLayerMask::None => 0.0,
            GpuLayerMask::RoundedRect { radius_px } => radius_px.max(0.0),
            GpuLayerMask::Circle => -1.0,
        };
        let look = layer.camera_look.unwrap_or(GpuCameraLook {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
        });
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            filter(gl, layer.bilinear);
            gl.uniform_4_f32_slice(self.draw.at("pixelCrop"), &layer.src_pixel_rect);
            gl.uniform_2_f32(self.draw.at("extent"), w, h);
            gl.uniform_1_f32(self.draw.at("radius"), radius);
            gl.uniform_3_f32(
                self.draw.at("look"),
                look.brightness,
                look.contrast,
                look.saturation,
            );
            for (name, flag) in [
                ("mirrorX", layer.mirror_x),
                ("linearSample", layer.bilinear),
                ("bgra", layer.source.is_bgra),
                ("opaque", layer.opaque),
                ("premult", layer.premultiplied_alpha),
            ] {
                gl.uniform_1_i32(self.draw.at(name), i32::from(flag));
            }
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }

    fn target(
        gl: &'g glow::Context,
        slot: &mut Option<Target<'g>>,
        size: Size,
    ) -> Result<glow::Texture, String> {
        if slot.as_ref().is_none_or(|t| t.texture.size != size) {
            *slot = Some(Target::new(gl, size)?);
        }
        let target = slot.as_ref().expect("allocated target");
        target.bind();
        Ok(target.texture.name)
    }

    fn render(
        &mut self,
        request: &mut GpuCompositeRequest,
    ) -> Result<GpuCompositeOutput, GpuFallbackReason> {
        if self.generation != Some(request.privacy_generation) {
            self.clear_sources();
            self.generation = Some(request.privacy_generation);
        }
        let canvas = (request.canvas_width, request.canvas_height);
        preflight(GpuCompositorMode::Auto, canvas, false, false, Ok(()))?;
        if !valid_texture_size(canvas, self.max_size)
            || request
                .preview_size
                .is_some_and(|size| !valid_texture_size(size, self.max_size))
            || request.layers.iter().any(|layer| {
                let src = &layer.source;
                let size = (src.width, src.height);
                !valid_texture_size(size, self.max_size)
                    || src.pixels.as_ref().as_ref().len() as u64 != rgba_bytes(size)
            })
        {
            return Err(GpuFallbackReason::InvalidInput);
        }
        self.render_frame(request, canvas).map_err(|detail| {
            tracing::warn!(%detail, "GPU compositor failed");
            GpuFallbackReason::ContextLost
        })
    }

    fn render_frame(
        &mut self,
        request: &mut GpuCompositeRequest,
        canvas: Size,
    ) -> Result<GpuCompositeOutput, String> {
        let started = Instant::now();
        let gl = self.gl;
        let scene = Self::target(gl, &mut self.scene, canvas)?;
        let [r, g, b, a] = request.background_rgba.map(|b| f32::from(b) / 255.0);
        unsafe {
            gl.clear_color(r * a, g * a, b * a, a);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.enable(glow::BLEND);
            for program in [&self.draw, &self.pack] {
                gl.use_program(Some(program.name));
                gl.uniform_1_i32(
                    program.at("cpuScene"),
                    i32::from(request.cpu_scene_sampling),
                );
            }
        }
        let mut hits = 0;
        let mut misses = 0;
        let mut upload = std::time::Duration::ZERO;
        for layer in &request.layers {
            if layer.dest_rect[2] <= 0 || layer.dest_rect[3] <= 0 {
                continue;
            }
            if let Some(elapsed) = self.draw_source(layer, canvas)? {
                misses += 1;
                upload += elapsed;
            } else {
                hits += 1;
            }
        }
        unsafe {
            gl.disable(glow::BLEND);
        }
        let i420 = &mut request.output_i420;
        i420.clear();
        let mut preview = request
            .preview_size
            .map(|_| request.output_preview_bgra.take().unwrap_or_default());
        if let Some(bytes) = &mut preview {
            bytes.clear();
        }
        let mut readback = std::time::Duration::ZERO;
        let chroma = (canvas.0.div_ceil(2), canvas.1.div_ceil(2));
        let passes = if preview.is_some() { 4 } else { 3 };
        // Submit the next plane before collecting the preceding one. At most
        // two transfers are outstanding, and every result belongs to this frame.
        for plane in 0..passes {
            let (target, size, row) = match plane {
                0 => (0, (canvas.0.div_ceil(4), canvas.1), canvas.0),
                1 | 2 => (1, (chroma.0.div_ceil(4), chroma.1), chroma.0),
                _ => {
                    let size = request.preview_size.expect("preview pass");
                    (2, size, size.0 * 4)
                }
            };
            Self::target(gl, &mut self.targets[target], size)?;
            let program = if plane == 3 {
                &self.preview
            } else {
                &self.pack
            };
            program.bind([0.0, 0.0, 1.0, 1.0]);
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(scene));
                gl.uniform_1_i32(program.at("plane"), plane as i32);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
            let before = Instant::now();
            self.pbos[plane % 2].issue(Transfer {
                row: row as usize,
                stride: size.0 as usize * 4,
                rows: size.1 as usize,
                preview: plane == 3,
            })?;
            if plane > 0 {
                self.pbos[(plane - 1) % 2].collect(i420, &mut preview)?;
            }
            readback += before.elapsed();
        }
        let before = Instant::now();
        self.pbos[(passes - 1) % 2].collect(i420, &mut preview)?;
        readback += before.elapsed();
        let render = started.elapsed().saturating_sub(upload + readback);
        Ok(GpuCompositeOutput {
            i420: std::mem::take(i420),
            preview_bgra: preview,
            upload_us: upload.as_micros() as u64,
            render_us: render.as_micros() as u64,
            readback_us: readback.as_micros() as u64,
            cache_hits: hits,
            cache_misses: misses,
        })
    }
}

impl Drop for Renderer<'_> {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_vertex_array(self.vao);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_to_yuv_video_range_bt709;
    use crate::linux_vaapi::{QuarantineEntry, RenderNodeCandidate};
    use crate::live_background::gl::choose_compositor_node;

    #[test]
    fn mode_and_preflight() {
        use GpuCompositorMode::{Auto, Disabled};
        use GpuFallbackReason::*;
        for value in [None, Some("on"), Some("TRUE"), Some("1"), Some("auto")] {
            assert_eq!(GpuCompositorMode::parse(value), Auto);
        }
        for value in ["0", "off", "False", "invalid"] {
            assert_eq!(GpuCompositorMode::parse(Some(value)), Disabled);
        }
        assert_eq!(
            preflight(Disabled, (1, 1), false, false, Ok(())),
            Err(GpuFallbackReason::Disabled)
        );
        for size in [(0, 1), (1, 0)] {
            assert_eq!(preflight(Auto, size, false, false, Ok(())), Err(ZeroCanvas));
        }
        assert_eq!(preflight(Auto, (1, 1), true, false, Ok(())), Err(ChromaKey));
        assert_eq!(
            preflight(Auto, (1, 1), false, true, Ok(())),
            Err(EditorChrome)
        );
        for reason in [SoftwareRenderer, ContextLost, Quarantined, NoHardware] {
            assert_eq!(
                preflight(Auto, (1, 1), false, false, Err(reason)),
                Err(reason)
            );
        }
        assert_eq!(preflight(Auto, (1, 1), false, false, Ok(())), Ok(()));
    }

    #[test]
    fn inherited_vaapi_pin_never_overrides_either_quarantine() {
        let gpu = |number| RenderNodeCandidate {
            path: format!("/dev/dri/renderD{number}").into(),
            driver: None,
            device: None,
        };
        let nodes = [gpu(128), gpu(129)];
        let pin = Some(nodes[0].path.as_path());
        let entry = [QuarantineEntry {
            node: nodes[0].node_name(),
            driver: None,
            device: None,
            ffmpeg_path: String::new(),
            probe_started_at_unix_secs: 0,
            quarantined_at_unix_secs: 1,
            timed_out_after_secs: None,
        }];
        for (vaapi, compositor) in [(entry.as_slice(), &[][..]), (&[][..], entry.as_slice())] {
            assert_eq!(
                choose_compositor_node(&nodes, None, pin, vaapi, compositor),
                Err(LiveBackgroundStillReason::QuarantinedNode)
            );
            assert_eq!(
                choose_compositor_node(&nodes, None, None, vaapi, compositor),
                Ok(nodes[1].clone())
            );
            assert_eq!(
                choose_compositor_node(&nodes, pin, None, vaapi, compositor),
                Ok(nodes[0].clone())
            );
        }
    }

    fn layer(size: Size, pixels: Vec<u8>) -> GpuLayer {
        GpuLayer {
            source: GpuTextureSource {
                source_key: 1,
                frame_id: 1,
                width: size.0,
                height: size.1,
                is_bgra: false,
                pixels: Arc::new(pixels),
            },
            dest_rect: [0, 0, size.0 as i32, size.1 as i32],
            src_pixel_rect: [0.0, 0.0, size.0 as f32, size.1 as f32],
            mirror_x: false,
            bilinear: false,
            mask: GpuLayerMask::None,
            camera_look: None,
            opaque: true,
            premultiplied_alpha: false,
        }
    }

    fn request(
        size: Size,
        layer: GpuLayer,
        preview: Option<Size>,
        generation: u64,
    ) -> GpuCompositeRequest {
        GpuCompositeRequest {
            canvas_width: size.0,
            canvas_height: size.1,
            background_rgba: [0, 0, 0, 255],
            layers: vec![layer],
            preview_size: preview,
            cpu_scene_sampling: false,
            privacy_generation: generation,
            output_i420: vec![0xee; 23],
            output_preview_bgra: Some(vec![0xee; 17]),
        }
    }

    #[test]
    fn unsent_frames_keep_their_buffers_and_retire_the_worker() {
        for disconnected in [false, true] {
            let (commands, rx) = mpsc::sync_channel(1);
            if disconnected {
                drop(rx);
            } else {
                assert!(commands.try_send(Command::Stop).is_ok());
            }
            let mut compositor = LinuxGlCompositor {
                commands: Some(commands),
                done: None,
                worker: None,
                teardown_timeout: TEARDOWN_TIMEOUT,
                max_texture_size: 8,
                healthy: true,
            };
            // The first call encounters the send error. The second is already unhealthy.
            for _ in 0..2 {
                let frame = request((1, 1), layer((1, 1), vec![0; 4]), None, 0);
                let allocation = frame.output_i420.as_ptr();
                let Err((GpuFallbackReason::ContextLost, Some(bytes))) =
                    compositor.composite(frame)
                else {
                    panic!("an unsent request must return its buffer");
                };
                assert_eq!(bytes.as_ptr(), allocation);
                assert!(!compositor.healthy);
            }
        }
    }

    #[test]
    fn stalled_composite_times_out_and_detaches_on_drop() {
        let (commands, rx) = mpsc::sync_channel(1);
        let (release, stalled) = mpsc::channel::<()>();
        let worker = thread::spawn(move || {
            let command = rx.recv().unwrap();
            // Keep the reply sender alive as a stalled driver would. The outer
            // limit also lets the test finish if Drop regresses to joining.
            let _ = stalled.recv_timeout(Duration::from_secs(5));
            drop(command);
        });
        let mut compositor = LinuxGlCompositor {
            commands: Some(commands),
            done: None,
            worker: Some(worker),
            teardown_timeout: TEARDOWN_TIMEOUT,
            max_texture_size: 8,
            healthy: true,
        };
        let frame = request((1, 1), layer((1, 1), vec![0; 4]), None, 0);
        assert!(matches!(
            compositor.composite(frame),
            Err((GpuFallbackReason::ContextLost, None))
        ));
        assert!(!compositor.healthy);
        drop(compositor);
        release
            .send(())
            .expect("render thread waited for the stalled worker");
    }

    #[test]
    fn healthy_stop_bounds_stalled_teardown_and_blocks_reopen_until_release() {
        let tracker = Arc::new(CleanupTracker::default());
        let lease = tracker.acquire(Duration::from_millis(50)).unwrap();
        let (commands, rx) = mpsc::sync_channel(1);
        let (done_tx, done_rx) = mpsc::channel();
        let (release, stalled) = mpsc::channel::<()>();
        let worker = thread::spawn(move || {
            let _lease = lease;
            let _ = rx.recv();
            let _ = stalled.recv_timeout(Duration::from_secs(5));
            drop(_lease);
            let _ = done_tx.send(());
        });
        let compositor = LinuxGlCompositor {
            commands: Some(commands),
            done: Some(done_rx),
            worker: Some(worker),
            teardown_timeout: Duration::from_millis(40),
            max_texture_size: 8,
            healthy: true,
        };
        let started = Instant::now();
        drop(compositor);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "normal stop must detach when teardown stalls"
        );
        // While teardown is still stalled, reopening must be refused.
        assert!(tracker.acquire(Duration::from_millis(20)).is_none());
        release
            .send(())
            .expect("drop waited for the stalled teardown");
        // Once teardown returns, a replacement worker can acquire the lease.
        let replacement = tracker
            .acquire(Duration::from_secs(1))
            .expect("reopen should succeed after teardown finishes");
        drop(replacement);
    }

    fn parity(worker: &mut LinuxGlCompositor, size: Size) {
        let (w, h) = size;
        // Vary both axes and all four members of each 2x2 chroma footprint.
        let rgb = |x: u32, y: u32| {
            [
                (7 * x + y) as u8,
                (91 * x + 13 * y) as u8,
                (x + 31 * y) as u8,
            ]
        };
        let mut pixels = Vec::new();
        let mut expected = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = rgb(x, y);
                pixels.extend([r, g, b, 255]);
                expected.push(rgb_to_yuv_video_range_bt709(r, g, b).0);
            }
        }
        let mut v_plane = Vec::new();
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let block = [
                    rgb(x, y),
                    rgb((x + 1).min(w - 1), y),
                    rgb(x, (y + 1).min(h - 1)),
                    rgb((x + 1).min(w - 1), (y + 1).min(h - 1)),
                ];
                let [r, g, b] = std::array::from_fn(|i| {
                    ((block.iter().map(|pixel| u16::from(pixel[i])).sum::<u16>() + 2) / 4) as u8
                });
                let (_, u, v) = rgb_to_yuv_video_range_bt709(r, g, b);
                expected.push(u);
                v_plane.push(v);
            }
        }
        expected.extend(v_plane);
        let frame = worker
            .composite(request(size, layer(size, pixels), None, 0))
            .unwrap();
        assert!(frame.preview_bgra.is_none());
        assert_eq!(frame.i420.len(), expected.len());
        for (index, (actual, reference)) in frame.i420.iter().zip(expected).enumerate() {
            assert!(
                actual.abs_diff(reference) <= 2,
                "{size:?} byte {index}: {actual} vs {reference}"
            );
        }
    }

    fn cache_and_preview(worker: &mut LinuxGlCompositor) {
        // Bilinear 2:1 downsampling averages each asymmetric BGRA block.
        let mut src = layer(
            (4, 4),
            (0..4)
                .flat_map(|y| (0..4).flat_map(move |x| [x * 40, y * 60, 150, 255]))
                .collect(),
        );
        src.source.is_bgra = true;
        let composite = |worker: &mut LinuxGlCompositor, src: &GpuLayer, generation| {
            worker
                .composite(request((4, 4), src.clone(), Some((2, 2)), generation))
                .unwrap()
        };
        let original = composite(worker, &src, 1);
        let expected = [
            20, 30, 150, 255, 100, 30, 150, 255, 20, 150, 150, 255, 100, 150, 150, 255,
        ];
        assert_eq!(original.preview_bgra.as_deref().unwrap(), expected);
        assert_eq!((original.cache_hits, original.cache_misses), (0, 1));

        src.source.pixels = Arc::new([51, 71, 91, 255].repeat(16));
        let cached = composite(worker, &src, 1);
        assert_eq!(
            (cached.cache_hits, cached.cache_misses, cached.upload_us),
            (1, 0, 0)
        );
        assert_eq!(cached.preview_bgra, original.preview_bgra);
        let fresh = composite(worker, &src, 2);
        assert_eq!((fresh.cache_hits, fresh.cache_misses), (0, 1));
        assert_eq!(fresh.preview_bgra.unwrap(), [51, 71, 91, 255].repeat(4));
        worker.invalidate_sources().unwrap();
        let fresh = composite(worker, &src, 2);
        assert_eq!((fresh.cache_hits, fresh.cache_misses), (0, 1));

        // A new frame for this source evicts its predecessor in the same generation.
        src.source.frame_id = 2;
        assert_eq!(composite(worker, &src, 2).cache_misses, 1);
        src.source.frame_id = 1;
        assert_eq!(composite(worker, &src, 2).cache_misses, 1);
    }

    fn masks_and_look(worker: &mut LinuxGlCompositor) {
        let mut src = layer((1, 1), vec![200, 120, 40, 255]);
        src.dest_rect = [0, 0, 12, 12];
        src.camera_look = Some(GpuCameraLook {
            brightness: 0.05,
            contrast: 1.2,
            saturation: 0.65,
        });
        // camera_look_rgb_f64 for RGB(200, 120, 40) with the settings above,
        // rounded to bytes in preview BGRA order. Contrast adjusts luma only.
        let expected = [85, 137, 189];
        for (mask, top_edge_colored) in [
            (GpuLayerMask::RoundedRect { radius_px: 3.0 }, true),
            (GpuLayerMask::Circle, false),
        ] {
            src.mask = mask;
            let frame = worker
                .composite(request((12, 12), src.clone(), Some((12, 12)), 4))
                .unwrap();
            let pixels = frame.preview_bgra.unwrap();
            assert_eq!(&pixels[0..4], &[0, 0, 0, 255]);
            assert_eq!(pixels[8] != 0, top_edge_colored);
            let center = (6 * 12 + 6) * 4;
            for (byte, expected) in pixels[center..center + 3].iter().zip(expected) {
                assert!(
                    byte.abs_diff(expected) <= 1,
                    "look channel {byte} vs {expected}"
                );
            }
        }
    }

    fn layer_order_and_alpha(worker: &mut LinuxGlCompositor) {
        let mut base = layer((1, 1), vec![0, 0, 100, 255]);
        base.dest_rect = [0, 0, 3, 1];
        for premult in [false, true] {
            // After cropping to the first three texels, mirroring and clipping
            // the left edge, the visible overlay samples are green then red.
            let v = if premult { 100 } else { 200 };
            let mut overlay = layer(
                (4, 1),
                vec![v, 0, 0, 128, 0, v, 0, 128, 0, 0, v, 128, 255, 255, 255, 255],
            );
            overlay.source.frame_id = u64::from(premult);
            overlay.dest_rect = [-1, 0, 3, 1];
            overlay.src_pixel_rect = [0.0, 0.0, 3.0, 1.0];
            overlay.mirror_x = true;
            overlay.opaque = false;
            overlay.premultiplied_alpha = premult;
            let mut req = request((3, 1), base.clone(), Some((3, 1)), 5);
            req.layers.push(overlay);
            let pixels = worker.composite(req).unwrap().preview_bgra.unwrap();
            for (actual, expected) in pixels
                .iter()
                .zip([50, 100, 0, 255, 50, 0, 100, 255, 100, 0, 0, 255])
            {
                assert!(
                    actual.abs_diff(expected) <= 1,
                    "alpha channel {actual} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn hardware_compositor_pixels_and_privacy() {
        let Some(_probe) = hardware_test_guard() else {
            return;
        };
        let mut worker = match LinuxGlCompositor::start() {
            Ok(worker) => worker,
            Err(
                reason @ (GpuFallbackReason::NoHardware
                | GpuFallbackReason::SoftwareRenderer
                | GpuFallbackReason::Quarantined
                | GpuFallbackReason::Disabled),
            ) => {
                eprintln!("SKIP compositor hardware tests: {reason:?}");
                return;
            }
            Err(reason) => panic!("GPU compositor startup: {reason:?}"),
        };
        let invalid = request((2, 2), layer((2, 2), vec![]), None, 0);
        let allocation = invalid.output_i420.as_ptr();
        let Err((GpuFallbackReason::InvalidInput, Some(bytes))) = worker.composite(invalid) else {
            panic!("invalid texture must return the supplied I420 buffer");
        };
        assert_eq!(bytes.as_ptr(), allocation);
        for size in [(640, 360), (322, 182), (17, 9)] {
            parity(&mut worker, size);
        }
        cache_and_preview(&mut worker);
        masks_and_look(&mut worker);
        layer_order_and_alpha(&mut worker);
    }
}
