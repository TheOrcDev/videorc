//! The Windows half of `preview_cpu_readback.rs` (plan 260 D17/R2): a D3D11
//! session's Preview texture, read back for the CPU preview ring. Everything
//! here runs on the D3D11 media thread, which owns the immediate context.
//!
//! Three staging textures take turns. A due Preview frame is copied into a
//! free one during its compose ([`WindowsD3d11CpuReadback::copy`]), ahead of
//! the compose's fence signal, so the one hand-over to the GPU the compose
//! makes anyway carries the copy too. The copy has no flush of its own: on a
//! GPU with a full queue a flush waits for room, and that wait held up the
//! frames being recorded (#3113: 50 to 60 ms at p95 on an Iris Xe laptop).
//!
//! When the frame is offered to the Preview, [`WindowsD3d11CpuReadback::step`]
//! maps the copies already made, newest first, with
//! `D3D11_MAP_FLAG_DO_NOT_WAIT`. A copy the GPU has not finished stays
//! pending (`DXGI_ERROR_WAS_STILL_DRAWING`), never waited for, so the
//! session's encoders never queue behind the Preview. A copy is never made
//! over one still unread: while all are in flight, copies wait, so a GPU
//! slower than the Preview's rate still returns every copy it finishes.
//!
//! A Preview the ring halves (above 1280 wide, `ring_size`) is halved here
//! on the GPU first ([`HalfPass`]): the staging textures, the map and the
//! row copy then hold a quarter of the bytes, and so does the ring's writer,
//! which takes the frame as it is (`at_ring_size`).

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob, ID3DInclude,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11BlendState, ID3D11ClassLinkage,
    ID3D11DepthStencilView, ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout,
    ID3D11PixelShader, ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D,
    ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;
use windows::core::PCSTR;

use crate::preview_cpu_readback::{READBACK_INTERVAL, ReadbackFrame, ring_size};
use crate::windows_d3d11_stage_timing::WindowsD3d11ReadbackStepTimings;

fn micros_since(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// One full-screen triangle; each output pixel is the mean of the 2x2 block
/// under it, rounded half up in whole 8-bit levels, exactly as
/// `write_ring_bgra` rounds on the CPU (`(a + b + c + d + 2) / 4`). `Load`
/// reads texels, never filters, so no sampler state is involved.
const HALF_PASS_SHADER: &str = r#"
Texture2D<float4> program : register(t0);

float4 HalfVs(uint id : SV_VertexID) : SV_Position {
    float2 corner = float2((id << 1) & 2, id & 2);
    return float4(corner * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

uint4 Levels(int2 texel) {
    return uint4(round(program.Load(int3(texel, 0)) * 255.0));
}

float4 HalfPs(float4 position : SV_Position) : SV_Target {
    int2 texel = int2(position.xy) * 2;
    uint4 sum = Levels(texel) + Levels(texel + int2(1, 0))
        + Levels(texel + int2(0, 1)) + Levels(texel + int2(1, 1));
    return float4((sum + 2) / 4) / 255.0;
}
"#;

/// The Preview halved on the GPU, before the copy to staging.
struct HalfPass {
    device: ID3D11Device,
    width: u32,
    height: u32,
    target: ID3D11Texture2D,
    target_view: ID3D11RenderTargetView,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
}

impl HalfPass {
    fn create(device: &ID3D11Device, width: u32, height: u32) -> windows::core::Result<Self> {
        let descriptor = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut target = None;
        let mut target_view = None;
        let mut vertex = None;
        let mut pixel = None;
        let (vertex_code, pixel_code) = shader_code()?;
        // SAFETY: valid descriptors, bytecode and out pointers, on the media
        // thread that owns `device`.
        unsafe {
            device.CreateTexture2D(&descriptor, None, Some(&mut target))?;
            let target = target
                .as_ref()
                .ok_or_else(|| windows::core::Error::from(E_POINTER))?;
            device.CreateRenderTargetView(target, None, Some(&mut target_view))?;
            device.CreateVertexShader(
                vertex_code,
                None::<&ID3D11ClassLinkage>,
                Some(&mut vertex),
            )?;
            device.CreatePixelShader(pixel_code, None::<&ID3D11ClassLinkage>, Some(&mut pixel))?;
        }
        let missing = || windows::core::Error::from(E_POINTER);
        Ok(Self {
            device: device.clone(),
            width,
            height,
            target: target.ok_or_else(missing)?,
            target_view: target_view.ok_or_else(missing)?,
            vertex: vertex.ok_or_else(missing)?,
            pixel: pixel.ok_or_else(missing)?,
        })
    }

    /// Draws `program` halved into the pass's target. Sets every piece of
    /// state it uses and unbinds its views, as the compositor's passes do.
    fn draw(
        &self,
        context: &ID3D11DeviceContext,
        program: &ID3D11Texture2D,
    ) -> windows::core::Result<()> {
        let mut program_view: Option<ID3D11ShaderResourceView> = None;
        // SAFETY: the Preview texture is a same-device BGRA texture bound
        // for shader reads (the compositor's target contract).
        unsafe {
            self.device
                .CreateShaderResourceView(program, None, Some(&mut program_view))
        }?;
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: self.width as f32,
            Height: self.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        // SAFETY: objects of one device, on the thread that owns its
        // immediate context.
        unsafe {
            context.OMSetRenderTargets(
                Some(&[Some(self.target_view.clone())]),
                None::<&ID3D11DepthStencilView>,
            );
            context.RSSetViewports(Some(&[viewport]));
            context.IASetInputLayout(None::<&ID3D11InputLayout>);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetShaderResources(0, Some(&[program_view]));
            context.OMSetBlendState(None::<&ID3D11BlendState>, None, u32::MAX);
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
        }
        Ok(())
    }
}

/// The pass's vertex and pixel shader bytecode, compiled once: the source
/// never changes, so neither does the result (a failure included). A lost
/// device that remakes the read-back each frame does not recompile.
fn shader_code() -> windows::core::Result<(&'static [u8], &'static [u8])> {
    type Compiled = Result<(Vec<u8>, Vec<u8>), (windows::core::HRESULT, String)>;
    static CODE: OnceLock<Compiled> = OnceLock::new();
    let compiled = CODE.get_or_init(|| {
        let both = || -> windows::core::Result<(Vec<u8>, Vec<u8>)> {
            Ok((
                compile(c"HalfVs", c"vs_5_0")?,
                compile(c"HalfPs", c"ps_5_0")?,
            ))
        };
        both().map_err(|error| (error.code(), error.message()))
    });
    match compiled {
        Ok((vertex, pixel)) => Ok((vertex, pixel)),
        Err((code, message)) => Err(windows::core::Error::new(*code, message.as_str())),
    }
}

fn compile(entry: &std::ffi::CStr, target: &std::ffi::CStr) -> windows::core::Result<Vec<u8>> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source is a live `&str` of the given length; the names are
    // NUL-terminated.
    let compiled = unsafe {
        D3DCompile(
            HALF_PASS_SHADER.as_ptr().cast(),
            HALF_PASS_SHADER.len(),
            PCSTR(c"windows_d3d11_cpu_readback.hlsl".as_ptr().cast()),
            None,
            None::<&ID3DInclude>,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = compiled {
        let detail = errors.as_ref().map(blob_text).unwrap_or_default();
        return Err(windows::core::Error::new(
            error.code(),
            format!("compiling {} failed: {detail}", entry.to_string_lossy()),
        ));
    }
    let code = code.ok_or_else(|| windows::core::Error::from(E_POINTER))?;
    Ok(blob_bytes(&code).to_vec())
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: a valid blob.
    let (pointer, size) = unsafe { (blob.GetBufferPointer(), blob.GetBufferSize()) };
    if pointer.is_null() || size == 0 {
        return &[];
    }
    // SAFETY: a blob's non-null pointer and size describe its own live
    // buffer, which lives as long as the blob.
    unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) }
}

/// A compiler message, without the NUL `D3DCompile` leaves at its end.
fn blob_text(blob: &ID3DBlob) -> String {
    String::from_utf8_lossy(blob_bytes(blob))
        .trim_matches(char::from(0))
        .trim()
        .to_string()
}

/// A Preview frame as it is offered to the Preview: what its copy is handed
/// on with.
pub(crate) struct FrameMetadata {
    /// The frame's texture lease, which names its copy.
    pub(crate) lease: u64,
    pub(crate) sequence: u64,
    pub(crate) scene_revision: Option<u64>,
    pub(crate) source_live: bool,
    pub(crate) captured_at: Instant,
}

struct Pending {
    /// Rises with each copy: which is newer.
    copy: u64,
    /// The lease of the Preview texture the copy was made from.
    lease: u64,
    /// The copy's size in its staging texture.
    width: u32,
    height: u32,
    /// The frame's details, once it is offered to the Preview. A copy whose
    /// frame a newer one replaced before that is never handed on.
    frame: Option<FrameMetadata>,
}

/// How many copies may wait for the GPU. Copies are made about every
/// `READBACK_INTERVAL` and each holds its texture until the GPU has drawn it,
/// so the Preview's rate is at most this many per GPU delay. A GPU a frame
/// behind needs three: a frame is copied during its compose, before the step
/// that reads an earlier copy has freed that copy's texture. An Iris Xe
/// recording 1080p30 ran 250 to 360 ms behind, where three held the Preview
/// at about 12 fps (#3113); eight keep 30 fps up to about 240 ms behind. A
/// texture is the ring's size, 2 MB for a 1080p program.
const STAGING_TEXTURES: usize = 8;

/// How many row buffers are kept: the frame just handed on, the one the ring's
/// writer reads, the one it compares with, and the next.
const ROW_BUFFERS: usize = 4;

/// The buffers earlier frames were handed on in, for the next ones. A new
/// 2 MB buffer for every frame cost the media thread more in fresh memory
/// pages than the rows took to copy.
#[derive(Default)]
struct RowBuffers(Vec<Arc<Vec<u8>>>);

impl RowBuffers {
    /// A buffer of `length` bytes that `fill` appends to. It is a kept one
    /// nobody reads any more, or a new one. `None` when `fill` wrote less.
    fn filled(&mut self, length: usize, fill: impl FnOnce(&mut Vec<u8>)) -> Option<Arc<Vec<u8>>> {
        let free = self
            .0
            .iter_mut()
            .position(|kept| Arc::get_mut(kept).is_some());
        let mut buffer = free
            .map(|index| self.0.swap_remove(index))
            .unwrap_or_default();
        let rows = Arc::get_mut(&mut buffer)?;
        rows.clear();
        rows.reserve_exact(length);
        fill(rows);
        let whole = rows.len() == length;
        if self.0.len() < ROW_BUFFERS {
            self.0.push(Arc::clone(&buffer));
        }
        whole.then_some(buffer)
    }
}

/// The staging textures for one Preview size.
pub(crate) struct WindowsD3d11CpuReadback {
    /// The Preview texture's size.
    width: u32,
    height: u32,
    /// The program's size within it, which decides the halving.
    program: (u32, u32),
    /// Present while the ring halves this program and the GPU pass could be
    /// made; the staging textures then hold the halved frame.
    half: Option<HalfPass>,
    staging: Vec<ID3D11Texture2D>,
    pending: [Option<Pending>; STAGING_TEXTURES],
    rows: RowBuffers,
    /// The texture the next copy goes into when it is free.
    next: usize,
    copies: u64,
    pace: CopyPace,
    /// The last copy's and the last step's parts, for the media thread's
    /// stage timers.
    last_copy_step: WindowsD3d11ReadbackStepTimings,
    last_step: WindowsD3d11ReadbackStepTimings,
    /// Maps in the current step that found their copy still being drawn.
    still_drawing: u32,
}

/// The slots a step maps, newest copy first. Each pending slot gives its
/// copy number and whether it can be handed on yet.
fn map_order(pending: [Option<(u64, bool)>; STAGING_TEXTURES]) -> Vec<usize> {
    let mut slots: Vec<usize> = (0..STAGING_TEXTURES)
        .filter(|&slot| pending[slot].is_some_and(|(_, ready)| ready))
        .collect();
    slots.sort_by_key(|&slot| std::cmp::Reverse(pending[slot].map(|(copy, _)| copy)));
    slots
}

/// How early a frame may be composed and still take the next copy. More than
/// a compose's wobble: it waits up to 4 ms for the capture thread
/// (`WINDOWS_D3D11_CAPTURE_POLL_WAIT_MS`), and the frame after a late one
/// comes that much sooner. Less than half the 16.7 ms between 60 fps frames,
/// so a frame never takes the next one's copy.
const COPY_EARLY: Duration = Duration::from_millis(6);

/// When composed frames are copied: on a schedule of the Preview's rate, not
/// a least gap after the last copy. Such a gap turned a frame away whenever
/// the copy before it was a few milliseconds late, and the Preview held its
/// picture for a frame longer (plan 271).
#[derive(Debug, Default)]
struct CopyPace {
    /// When the next copy is due; `None` before the first.
    next: Option<Instant>,
}

impl CopyPace {
    /// Whether a frame composed at `now` is due a copy.
    fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now + COPY_EARLY >= next)
    }

    /// A frame composed at `now` was copied. The schedule holds through a
    /// wobble, and moves an eighth of the way to the frame: one that began
    /// on a late frame would otherwise keep every later frame at the edge of
    /// `COPY_EARLY`, taking some and not others. It also holds when one frame
    /// of a source a little above the Preview's rate came too early and the
    /// next is most of an interval late: starting again there cost a 32 fps
    /// source every fifth frame. A copy a whole interval late starts it again,
    /// so copies missed in a stall are never made up.
    fn copied(&mut self, now: Instant) {
        let from = match self.next {
            Some(next) if now < next => next - (next - now) / 8,
            Some(next) if now - next < READBACK_INTERVAL => next + (now - next) / 8,
            _ => now,
        };
        self.next = Some(from + READBACK_INTERVAL);
    }
}

/// The slot a copy goes into: a free one, `next` first. `None` while every
/// texture holds a copy not yet read: one finishes before the next is made.
fn free_slot(taken: [bool; STAGING_TEXTURES], next: usize) -> Option<usize> {
    (0..STAGING_TEXTURES)
        .map(|step| (next + step) % STAGING_TEXTURES)
        .find(|&slot| !taken[slot])
}

/// The CPU-readable staging textures, shaped like `descriptor`.
fn staging_textures(
    device: &ID3D11Device,
    mut descriptor: D3D11_TEXTURE2D_DESC,
) -> windows::core::Result<Vec<ID3D11Texture2D>> {
    descriptor.MipLevels = 1;
    descriptor.ArraySize = 1;
    descriptor.Usage = D3D11_USAGE_STAGING;
    descriptor.BindFlags = 0;
    descriptor.MiscFlags = 0;
    descriptor.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    allocate_staging(|| {
        let mut staging = None;
        // SAFETY: a valid descriptor and out pointer on the media thread.
        unsafe { device.CreateTexture2D(&descriptor, None, Some(&mut staging)) }?;
        staging.ok_or_else(|| windows::core::Error::from(E_POINTER))
    })
}

/// Extra slots absorb GPU latency. Keep the usable prefix on a memory-limited
/// device instead of dropping it and retrying the whole allocation every frame.
fn allocate_staging<T>(
    mut make: impl FnMut() -> windows::core::Result<T>,
) -> windows::core::Result<Vec<T>> {
    let mut staging = Vec::with_capacity(STAGING_TEXTURES);
    staging.push(make()?);
    while staging.len() < STAGING_TEXTURES {
        match make() {
            Ok(texture) => staging.push(texture),
            Err(error) => {
                tracing::warn!(
                    "CPU preview read-back: using {} of {STAGING_TEXTURES} staging textures ({error})",
                    staging.len()
                );
                break;
            }
        }
    }
    Ok(staging)
}

/// A BGRA texture's size, or `None` for any other format.
pub(crate) fn bgra_size(texture: &ID3D11Texture2D) -> Option<(u32, u32)> {
    let mut descriptor = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a valid texture and out pointer.
    unsafe { texture.GetDesc(&mut descriptor) };
    (descriptor.Format == DXGI_FORMAT_B8G8R8A8_UNORM
        && descriptor.SampleDesc.Count == 1
        && descriptor.Width > 0
        && descriptor.Height > 0)
        .then_some((descriptor.Width, descriptor.Height))
}

impl WindowsD3d11CpuReadback {
    /// Staging textures shaped like `texture` (BGRA, one sample), or like
    /// the ring's halved size when the program (`program_width` by
    /// `program_height` of it) is halved on the GPU. If the GPU pass cannot
    /// be made, the full frame is read back and the ring's writer halves it.
    pub(crate) fn create(
        device: &ID3D11Device,
        texture: &ID3D11Texture2D,
        program_width: u32,
        program_height: u32,
    ) -> windows::core::Result<Self> {
        let mut descriptor = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a valid texture and out pointer.
        unsafe { texture.GetDesc(&mut descriptor) };
        let (width, height) = (descriptor.Width, descriptor.Height);
        let program = (program_width.min(width), program_height.min(height));
        let halved = ring_size(program.0, program.1);
        let readable = descriptor.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 != 0;
        let (half, not_halved) = if halved == program {
            (None, None)
        } else if !readable {
            (
                None,
                Some("the Preview texture is not bound for shader reads".to_string()),
            )
        } else {
            match HalfPass::create(device, halved.0, halved.1) {
                Ok(pass) => (Some(pass), None),
                Err(error) => (None, Some(error.to_string())),
            }
        };
        if let Some(pass) = &half {
            descriptor.Width = pass.width;
            descriptor.Height = pass.height;
        }
        // Made before the warning: when the device is gone this fails too,
        // and the caller reports that once instead of a warning per frame.
        let staging = staging_textures(device, descriptor)?;
        if let Some(reason) = not_halved {
            tracing::warn!(
                "CPU preview read-back: not halving on the GPU ({reason}); reading back {}x{} and halving on the CPU",
                program.0,
                program.1
            );
        }
        Ok(Self {
            width,
            height,
            program,
            half,
            staging,
            pending: std::array::from_fn(|_| None),
            rows: RowBuffers::default(),
            next: 0,
            copies: 0,
            pace: CopyPace::default(),
            last_copy_step: WindowsD3d11ReadbackStepTimings::default(),
            last_step: WindowsD3d11ReadbackStepTimings::default(),
            still_drawing: 0,
        })
    }

    /// Whether these staging textures take a `width`×`height` texture whose
    /// program is `program_width`×`program_height`.
    pub(crate) fn fits(
        &self,
        width: u32,
        height: u32,
        program_width: u32,
        program_height: u32,
    ) -> bool {
        self.width == width
            && self.height == height
            && self.program == (program_width.min(width), program_height.min(height))
    }

    /// A composed Preview frame, held under `lease` (`width`×`height` of
    /// `texture` are the program): copies it into a free staging texture
    /// when a copy is due. Called during the frame's compose, before the
    /// compose is handed to the GPU, so that hand-over carries the copy.
    pub(crate) fn copy(
        &mut self,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        lease: u64,
        (width, height): (u32, u32),
        now: Instant,
    ) -> windows::core::Result<()> {
        let mut timings = WindowsD3d11ReadbackStepTimings::default();
        self.last_copy_step = timings;
        if !self.pace.due(now) {
            return Ok(());
        }
        if free_slot(self.taken(), self.next).is_none() {
            timings.staging_full = true;
            self.last_copy_step = timings;
            return Ok(());
        }
        let submit_started = Instant::now();
        let failed = match &self.half {
            Some(pass) => pass
                .draw(context, texture)
                .err()
                .map(|error| (pass.device.clone(), error)),
            None => None,
        };
        if let Some((device, error)) = failed {
            self.read_back_full_frames(&device, texture, &error)?;
        }
        let Some(slot) = free_slot(self.taken(), self.next) else {
            return Ok(());
        };
        // SAFETY (each call): same-device textures of one size and format
        // (`fits`), on the thread that owns the immediate context. No flush
        // follows: the compose's fence signal hands the copy to the GPU.
        let (width, height) = match &self.half {
            Some(pass) => {
                // SAFETY: see above; the pass has just drawn into its
                // target, which has the staging textures' size and format.
                unsafe { context.CopyResource(&self.staging[slot], &pass.target) };
                (pass.width, pass.height)
            }
            None => {
                // SAFETY: see above.
                unsafe { context.CopyResource(&self.staging[slot], texture) };
                (width.min(self.width), height.min(self.height))
            }
        };
        self.copies += 1;
        self.pending[slot] = Some(Pending {
            copy: self.copies,
            lease,
            width,
            height,
            frame: None,
        });
        self.pace.copied(now);
        self.next = (slot + 1) % self.staging.len();
        timings.submit_micros = Some(micros_since(submit_started));
        self.last_copy_step = timings;
        Ok(())
    }

    /// One Preview frame, as it is offered: its copy takes the frame's
    /// details, and the newest earlier copy the GPU has finished is mapped
    /// (an older one is then stale and dropped). The frame's own copy went
    /// to the GPU moments ago, so the next step is the first to try it.
    /// Returns the mapped frame (`id` 0: the hand-off assigns it).
    pub(crate) fn step(
        &mut self,
        context: &ID3D11DeviceContext,
        frame: FrameMetadata,
    ) -> windows::core::Result<Option<ReadbackFrame>> {
        let mut timings = WindowsD3d11ReadbackStepTimings::default();
        self.last_step = timings;
        self.still_drawing = 0;
        let lease = frame.lease;
        for pending in &mut self.pending {
            // Latest wins: a newer frame replaced this copy's frame before
            // the Preview took it, so its details never came.
            if pending
                .as_ref()
                .is_some_and(|copy| copy.frame.is_none() && copy.lease < lease)
            {
                *pending = None;
            }
        }
        if let Some(copy) = self
            .pending
            .iter_mut()
            .flatten()
            .find(|copy| copy.lease == lease)
        {
            copy.frame = Some(frame);
        }
        let map_started = Instant::now();
        let order = map_order(self.pending.each_ref().map(|pending| {
            pending
                .as_ref()
                .map(|copy| (copy.copy, copy.frame.is_some() && copy.lease != lease))
        }));
        let tried_map = !order.is_empty();
        let mut mapped = None;
        for slot in order {
            let copy = self.pending[slot].as_ref().map(|pending| pending.copy);
            if let Some(frame) = self.map(context, slot)? {
                // The GPU finishes copies in order: the older ones are done
                // and superseded.
                for older in &mut self.pending {
                    if older.as_ref().is_some_and(|older| Some(older.copy) < copy) {
                        *older = None;
                    }
                }
                mapped = Some(frame);
                break;
            }
        }
        if tried_map {
            timings.map_micros = Some(micros_since(map_started));
        }
        timings.mapped = mapped.is_some();
        timings.still_drawing = self.still_drawing;
        self.last_step = timings;
        Ok(mapped)
    }

    /// What the last [`Self::copy`] did and how long it took (#3113).
    pub(crate) fn last_copy_step(&self) -> WindowsD3d11ReadbackStepTimings {
        self.last_copy_step
    }

    /// What the last [`Self::step`] did and how long its maps took (#3113).
    pub(crate) fn last_step(&self) -> WindowsD3d11ReadbackStepTimings {
        self.last_step
    }

    /// The GPU pass failed to draw: from now on the full program is read back
    /// and the ring's writer halves it, as when the pass cannot be made.
    /// Copies still pending in the halved staging textures go with them.
    fn read_back_full_frames(
        &mut self,
        device: &ID3D11Device,
        texture: &ID3D11Texture2D,
        error: &windows::core::Error,
    ) -> windows::core::Result<()> {
        let mut descriptor = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a valid texture and out pointer.
        unsafe { texture.GetDesc(&mut descriptor) };
        // Made before the warning, as in `create`: when the device is gone
        // this fails too, and the caller reports that once. A warning first
        // would say full frames are being read back when none are.
        self.staging = staging_textures(device, descriptor).map_err(|staging| {
            windows::core::Error::new(
                staging.code(),
                format!(
                    "halving on the GPU failed to draw ({error}), then making full-size staging failed: {}",
                    staging.message()
                ),
            )
        })?;
        tracing::warn!(
            "CPU preview read-back: halving on the GPU failed to draw ({error}); reading back {}x{} and halving on the CPU",
            self.program.0,
            self.program.1
        );
        self.half = None;
        self.pending = std::array::from_fn(|_| None);
        self.next = 0;
        Ok(())
    }

    fn taken(&self) -> [bool; STAGING_TEXTURES] {
        std::array::from_fn(|i| i >= self.staging.len() || self.pending[i].is_some())
    }

    /// The copy in `slot` as tight BGRA rows, or `None` while the GPU is
    /// still drawing it (it stays pending).
    fn map(
        &mut self,
        context: &ID3D11DeviceContext,
        slot: usize,
    ) -> windows::core::Result<Option<ReadbackFrame>> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: a staging texture this module made, mapped for reading on
        // the media thread and unmapped below before anything else runs.
        let result = unsafe {
            context.Map(
                &self.staging[slot],
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            )
        };
        match result {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAS_STILL_DRAWING => {
                self.still_drawing = self.still_drawing.saturating_add(1);
                return Ok(None);
            }
            Err(error) => {
                self.pending[slot] = None;
                return Err(error);
            }
        }
        let copy = self.pending[slot].take();
        let Some((copy, frame)) = copy.and_then(|mut copy| {
            let frame = copy.frame.take()?;
            Some((copy, frame))
        }) else {
            // SAFETY: mapped just above.
            unsafe { context.Unmap(&self.staging[slot], 0) };
            return Ok(None);
        };
        let row = copy.width as usize * 4;
        let pitch = mapped.RowPitch as usize;
        let height = copy.height as usize;
        let bgra = self.rows.filled(row * height, |bgra| {
            if mapped.pData.is_null() || pitch < row {
                return;
            }
            for y in 0..height {
                // SAFETY: the mapping holds `height` rows of `RowPitch`
                // bytes, each at least `row` long (checked above).
                let source = unsafe {
                    std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * pitch), row)
                };
                bgra.extend_from_slice(source);
            }
        });
        // SAFETY: mapped just above.
        unsafe { context.Unmap(&self.staging[slot], 0) };
        let Some(bgra) = bgra else {
            return Ok(None);
        };
        Ok(Some(ReadbackFrame {
            id: 0,
            sequence: frame.sequence,
            width: copy.width,
            height: copy.height,
            bgra,
            at_ring_size: self.half.is_some(),
            scene_revision: frame.scene_revision,
            source_live: frame.source_live,
            captured_at: frame.captured_at,
        }))
    }
}

#[cfg(test)]
mod tests {
    //! On a real (or WARP) device: a frame drawn red comes back red at a
    //! later step, and a still-drawing copy is never waited for.

    #[test]
    fn a_failed_extra_allocation_keeps_the_usable_preview_slots() {
        let (device, context) = device();
        let red = filled(&device, &context, (16, 16), [1.0, 0.0, 0.0, 1.0]);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &red, 16, 16).unwrap();
        let mut available = readback.staging.into_iter().take(3);
        readback.staging = allocate_staging(|| {
            available
                .next()
                .ok_or_else(|| windows::core::Error::from(E_POINTER))
        })
        .unwrap();
        assert_eq!(readback.staging.len(), 3);
        let start = Instant::now();
        for frame in 1..=4 {
            readback
                .copy(&context, &red, frame, (16, 16), due(start, frame))
                .unwrap();
        }
        assert!(readback.last_copy_step().staging_full);
        hand_over(&context);
        readback.step(&context, offered(3, None, true)).unwrap();
        readback
            .copy(&context, &red, 5, (16, 16), due(start, 5))
            .unwrap();
        assert_eq!(readback.copies, 4);
        assert!(readback.pending[0].is_some());
    }

    #[test]
    fn a_row_buffer_is_filled_again_only_once_nobody_holds_its_frame() {
        let mut rows = RowBuffers::default();
        let mut frame = |fill: u8| {
            rows.filled(64, |bytes| bytes.resize(64, fill))
                .expect("whole")
        };
        // Held frames keep their own bytes, past the buffers that are kept.
        let held: Vec<_> = (0..ROW_BUFFERS as u8 + 2).map(&mut frame).collect();
        for (fill, bytes) in held.iter().enumerate() {
            assert_eq!(**bytes, vec![fill as u8; 64]);
        }
        let mut first: Vec<_> = held[..ROW_BUFFERS].iter().map(|b| b.as_ptr()).collect();
        drop(held);
        let again: Vec<_> = (0..ROW_BUFFERS as u8)
            .map(|fill| frame(100 + fill))
            .collect();
        for (fill, bytes) in (100..).zip(&again) {
            assert_eq!(**bytes, vec![fill; 64]);
        }
        let mut second: Vec<_> = again.iter().map(|bytes| bytes.as_ptr()).collect();
        first.sort_unstable();
        second.sort_unstable();
        assert_eq!(first, second, "the freed buffers are used again");
        drop(again);

        assert!(
            rows.filled(64, |bytes| bytes.resize(63, 7)).is_none(),
            "a short frame is not handed on"
        );
        assert!(rows.0.len() <= ROW_BUFFERS);
        let whole = rows.filled(64, |bytes| {
            assert!(bytes.is_empty(), "nothing of an earlier frame is left");
            bytes.resize(64, 9);
        });
        assert_eq!(*whole.expect("whole"), vec![9; 64]);
    }

    #[test]
    fn a_slow_gpu_maps_the_newest_finished_copy_and_never_overwrites_an_unread_one() {
        // CodeRabbit on #2734: with copies slower than the Preview's rate,
        // the old ping-pong mapped only the slot it had just copied into and
        // overwrote the other unread, so nothing ever mapped.
        // The first slots as given, the rest `fill`.
        fn slots<T: Copy>(head: &[T], fill: T) -> [T; STAGING_TEXTURES] {
            std::array::from_fn(|slot| head.get(slot).copied().unwrap_or(fill))
        }
        let ready = |copy| Some((copy, true));
        assert_eq!(map_order(slots(&[], None)), Vec::<usize>::new());
        assert_eq!(map_order(slots(&[ready(4)], None)), [0]);
        assert_eq!(map_order(slots(&[ready(4), ready(5)], None)), [1, 0]);
        assert_eq!(
            map_order(slots(&[ready(7), ready(6), ready(8)], None)),
            [2, 0, 1]
        );
        // A copy whose frame has not been offered yet is not mapped.
        assert_eq!(map_order(slots(&[ready(4), Some((5, false))], None)), [0]);
        // All in flight: no copy until one is read.
        assert_eq!(free_slot([true; STAGING_TEXTURES], 0), None);
        assert_eq!(free_slot(slots(&[true, false], true), 0), Some(1));
        assert_eq!(free_slot(slots(&[false, true, false], true), 2), Some(2));
        assert_eq!(free_slot(slots(&[false], true), 1), Some(0));
        assert_eq!(free_slot([false; STAGING_TEXTURES], 1), Some(1));
        // The last slot wraps to the first.
        let last = STAGING_TEXTURES - 1;
        assert_eq!(free_slot(slots(&[false], true), last), Some(0));
    }
    use super::*;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
        D3D11CreateDevice,
    };

    fn device() -> (ID3D11Device, ID3D11DeviceContext) {
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .unwrap();
        (device.unwrap(), context.unwrap())
    }

    fn filled(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        (width, height): (u32, u32),
        rgba: [f32; 4],
    ) -> ID3D11Texture2D {
        let descriptor = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        unsafe { device.CreateTexture2D(&descriptor, None, Some(&mut texture)) }.unwrap();
        let texture = texture.unwrap();
        let mut view: Option<ID3D11RenderTargetView> = None;
        unsafe { device.CreateRenderTargetView(&texture, None, Some(&mut view)) }.unwrap();
        unsafe { context.ClearRenderTargetView(&view.unwrap(), &rgba) };
        texture
    }

    /// What ends a compose: a fence signal, as `WindowsD3d11Device::signal`
    /// makes it. It hands the commands so far, a copy among them, to the
    /// GPU; nothing here flushes. The compose itself is driven in
    /// `windows_d3d11_device`'s
    /// `a_composes_fence_signal_hands_the_previews_read_back_copy_to_the_gpu`.
    fn hand_over(context: &ID3D11DeviceContext) {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_FENCE_FLAG_NONE, ID3D11Device5, ID3D11DeviceContext4, ID3D11Fence,
        };
        use windows::core::Interface;
        // SAFETY (each call): the test's own device and immediate context,
        // on its thread; the fence outlives its signal.
        let device: ID3D11Device5 = unsafe { context.GetDevice() }.unwrap().cast().unwrap();
        let mut fence: Option<ID3D11Fence> = None;
        unsafe { device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence) }.unwrap();
        let context: ID3D11DeviceContext4 = context.cast().unwrap();
        unsafe { context.Signal(&fence.unwrap(), 1) }.unwrap();
    }

    /// The frame held under `lease`, as it is offered to the Preview.
    fn offered(lease: u64, scene_revision: Option<u64>, source_live: bool) -> FrameMetadata {
        FrameMetadata {
            lease,
            sequence: lease,
            scene_revision,
            source_live,
            captured_at: Instant::now(),
        }
    }

    /// When the copy numbered `copy` is due.
    fn due(start: Instant, copy: u64) -> Instant {
        start + READBACK_INTERVAL * u32::try_from(copy).unwrap()
    }

    #[test]
    fn a_frame_comes_back_at_a_later_step_as_tight_bgra_rows() {
        let (device, context) = device();
        let red = filled(&device, &context, (64, 36), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(bgra_size(&red), Some((64, 36)));
        let mut readback = WindowsD3d11CpuReadback::create(&device, &red, 64, 36).unwrap();
        assert!(readback.half.is_none(), "a 64-wide Preview is not halved");
        assert!(readback.fits(64, 36, 64, 36));
        assert!(!readback.fits(64, 37, 64, 37));
        assert!(!readback.fits(64, 36, 32, 36));
        let start = Instant::now();
        readback
            .copy(&context, &red, 1, (64, 36), due(start, 1))
            .unwrap();
        hand_over(&context);
        let first = readback.step(&context, offered(1, Some(9), true)).unwrap();
        assert!(
            first.is_none(),
            "a frame's own copy waits for the next step"
        );
        assert_eq!(readback.last_step().map_micros, None, "no map was tried");

        // A later step maps a copy; WARP may still be drawing it, so step
        // until one lands (each step is non-blocking). Newest first: when a
        // green copy made meanwhile finishes before the red one is read, the
        // green one comes back and the red one is dropped.
        let green = filled(&device, &context, (64, 36), [0.0, 1.0, 0.0, 1.0]);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut lease = 1;
        let frame = loop {
            lease += 1;
            readback
                .copy(&context, &green, lease, (64, 36), due(start, lease))
                .unwrap();
            hand_over(&context);
            if let Some(frame) = readback
                .step(&context, offered(lease, None, false))
                .unwrap()
            {
                break frame;
            }
            assert!(Instant::now() < deadline, "no frame within 5 s");
            std::thread::yield_now();
        };
        // Each copy comes back with its own pixels and scene, and never at
        // the step that offered its frame.
        assert!(frame.sequence < lease);
        let (pixel, scene_revision) = match frame.sequence {
            1 => ([0, 0, 255, 255], Some(9)), // BGRA red
            _ => ([0, 255, 0, 255], None),    // BGRA green
        };
        assert_eq!(frame.scene_revision, scene_revision);
        assert_eq!(frame.source_live, frame.sequence == 1);
        assert!(!frame.at_ring_size);
        assert_eq!((frame.width, frame.height), (64, 36));
        assert_eq!(frame.bgra.len(), 64 * 36 * 4);
        assert_eq!(&frame.bgra[..4], &pixel);
        assert_eq!(&frame.bgra[frame.bgra.len() - 4..], &pixel);
    }

    #[test]
    fn copies_are_paced_to_the_previews_rate() {
        let (device, context) = device();
        let texture = filled(&device, &context, (16, 16), [0.0, 0.0, 1.0, 1.0]);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &texture, 16, 16).unwrap();
        let now = Instant::now();
        readback.copy(&context, &texture, 1, (16, 16), now).unwrap();
        let before_due = now + READBACK_INTERVAL - COPY_EARLY - Duration::from_millis(1);
        readback
            .copy(&context, &texture, 2, (16, 16), before_due)
            .unwrap();
        assert_eq!(readback.copies, 1, "frame 2 was not copied");
        assert_eq!(
            readback.last_copy_step(),
            WindowsD3d11ReadbackStepTimings::default(),
            "a frame that is not due is not a full staging set"
        );
        readback
            .copy(&context, &texture, 3, (16, 16), now + READBACK_INTERVAL)
            .unwrap();
        assert_eq!(readback.copies, 2, "the next copy is due");
    }

    /// Plan 271: when the pace takes a copy from frames composed at
    /// `composed_us`, in microseconds.
    fn copies_in_trace(composed_us: impl IntoIterator<Item = u64>) -> Vec<u64> {
        let start = Instant::now();
        let mut pace = CopyPace::default();
        composed_us
            .into_iter()
            .filter(|&at_us| {
                let now = start + Duration::from_micros(at_us);
                let due = pace.due(now);
                if due {
                    pace.copied(now);
                }
                due
            })
            .collect()
    }

    /// Frame `i` of a steady `fps` source.
    fn steady_us(fps: u64, i: u64) -> u64 {
        (i * 1_000_000 + fps / 2) / fps
    }

    fn longest_gap_us(copies: &[u64]) -> u64 {
        copies
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .max()
            .unwrap()
    }

    /// Plan 271: a fixed least gap between copies lost half of a 30 fps
    /// source whose frames were alternately 4 ms early.
    #[test]
    fn the_copy_pace_keeps_the_previews_rate_when_frames_wobble() {
        for fps in [30, 60] {
            for jitter_us in [0, 3_000, 4_000] {
                for early in [0, 1] {
                    let copies = copies_in_trace(
                        (1..=fps * 60)
                            .map(|i| steady_us(fps, i) - u64::from(i % 2 == early) * jitter_us),
                    );
                    assert!(
                        (1_799..=1_801).contains(&copies.len()),
                        "{fps} fps, {jitter_us} us early: {} copies in 60 s",
                        copies.len()
                    );
                    assert!(longest_gap_us(&copies) < 45_000);
                }
            }
        }
    }

    /// Measured on a PC: a compose waits for the capture thread, which holds
    /// the device's lock for up to 4 ms while the screen has no new picture.
    /// The copy after a late one was then 29.8 ms behind it, under the old
    /// least gap of 30 ms, and the Preview held a picture for 46 ms.
    #[test]
    fn a_frame_composed_late_does_not_cost_the_next_one_its_copy() {
        for fps in [30, 60] {
            for late_us in [3_600, 5_000] {
                // Every phase of a late frame against the copies.
                for every in 2..=9 {
                    let copies = copies_in_trace(
                        (0..fps * 60)
                            .map(|i| steady_us(fps, i) + u64::from(i % every == 0) * late_us),
                    );
                    assert!(
                        (1_799..=1_801).contains(&copies.len()),
                        "{fps} fps, each {every}th {late_us} us late: {} copies",
                        copies.len()
                    );
                    assert!(longest_gap_us(&copies) < 45_000);
                }
            }
        }
    }

    /// A real take's first frame can be composed late, as can any after it.
    /// Wherever that leaves the schedule, the copies settle on the source's
    /// own frames: a schedule that only counted intervals from there took
    /// frames 50 and 17 ms apart for the rest of the take.
    #[test]
    fn the_copy_pace_settles_wherever_the_schedule_begins() {
        for fps in [30, 60] {
            for first_late_us in (0..33_000).step_by(250) {
                // Half a millisecond of wobble either way.
                let copies = copies_in_trace((0..fps * 60).filter_map(|i| {
                    let at_us = 1_000 + steady_us(fps, i) + (i * 7_919) % 1_000;
                    if i == 0 {
                        Some(at_us + first_late_us)
                    } else {
                        (at_us > 2_000 + first_late_us).then_some(at_us)
                    }
                }));
                let settled: Vec<u64> = copies
                    .into_iter()
                    .filter(|&at_us| at_us > 1_000_000)
                    .collect();
                assert!(
                    longest_gap_us(&settled) < 45_000,
                    "{fps} fps, first frame {first_late_us} us late: a gap of {} us",
                    longest_gap_us(&settled)
                );
            }
        }
    }

    /// However fast the source is, the copies stay at the Preview's rate
    /// (give or take what an early copy moves the schedule). A rate between
    /// 30 and 60 fps, which a custom profile can have, is no exception: 33 fps
    /// once gave 25 copies a second.
    #[test]
    fn a_faster_source_is_copied_at_the_previews_rate() {
        for fps in (31..=60).chain([90, 120, 144, 1_000]) {
            let copies = copies_in_trace((0..fps * 60).map(|i| steady_us(fps, i)));
            assert!(
                (1_740..=1_845).contains(&copies.len()),
                "{fps} fps gave {} copies in 60 s",
                copies.len()
            );
        }
    }

    #[test]
    fn a_source_slower_than_the_preview_is_copied_whole() {
        for fps in [5, 15, 24, 25, 29] {
            let copies = copies_in_trace((0..fps * 60).map(|i| steady_us(fps, i)));
            assert_eq!(copies.len() as u64, fps * 60, "{fps} fps");
        }
    }

    #[test]
    fn the_copy_pace_starts_fresh_and_never_catches_up_after_a_stall() {
        let start = Instant::now();
        assert!(
            CopyPace::default().due(start),
            "a new readback copies its first frame"
        );
        for fps in [30, 60] {
            // One second of frames, one second of nothing, one more second.
            let copies =
                copies_in_trace((0..fps).chain(2 * fps..3 * fps).map(|i| steady_us(fps, i)));
            let after: Vec<u64> = copies
                .iter()
                .copied()
                .filter(|&at| at >= 2_000_000)
                .collect();
            assert_eq!(after.first(), Some(&2_000_000), "the first frame back");
            assert_eq!(after.len(), 30, "{fps} fps: the rate, and no more");
            assert!(
                after.windows(2).all(|pair| pair[1] - pair[0] > 33_000),
                "{fps} fps: no burst to make up the stall"
            );
        }
    }

    /// #3113: the copy and the step each say which parts ran, for the media
    /// thread's timers.
    #[test]
    fn the_copy_and_the_step_name_the_parts_they_ran() {
        let (device, context) = device();
        let texture = filled(&device, &context, (16, 16), [0.0, 0.0, 1.0, 1.0]);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &texture, 16, 16).unwrap();
        let start = Instant::now();
        readback
            .copy(&context, &texture, 1, (16, 16), due(start, 1))
            .unwrap();
        let copied = readback.last_copy_step();
        assert!(copied.submit_micros.is_some(), "the first copy was made");
        assert!(!copied.staging_full);
        hand_over(&context);
        assert!(
            readback
                .step(&context, offered(1, None, true))
                .unwrap()
                .is_none()
        );
        let first = readback.last_step();
        assert_eq!(first.map_micros, None, "no earlier copy was pending");
        assert!(!first.mapped);
        assert_eq!(first.still_drawing, 0);

        // The next frame is not copied (not due), and its step maps frame
        // 1's copy. Until that lands, each map that finds it unfinished is
        // counted.
        readback
            .copy(&context, &texture, 2, (16, 16), due(start, 1))
            .unwrap();
        assert_eq!(readback.last_copy_step().submit_micros, None);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let landed = readback.step(&context, offered(2, None, true)).unwrap();
            let step = readback.last_step();
            assert!(step.map_micros.is_some());
            assert_eq!(step.submit_micros, None, "a step makes no copy");
            assert_eq!(step.mapped, landed.is_some());
            if let Some(frame) = landed {
                assert_eq!(frame.sequence, 1);
                break;
            }
            assert_eq!(step.still_drawing, 1);
            assert!(Instant::now() < deadline, "no frame within 5 s");
            std::thread::yield_now();
        }
        assert_eq!(readback.copies, 1);
        // Mapped: nothing is pending, so the next step maps nothing.
        readback.step(&context, offered(3, None, true)).unwrap();
        assert_eq!(readback.last_step().map_micros, None);
    }

    /// #3113: a frame is copied during its compose, before it is offered. A
    /// frame a newer one replaced is never offered, so its copy is never
    /// handed on, and its staging texture is free again.
    #[test]
    fn a_replaced_frames_copy_is_dropped_and_its_texture_freed() {
        let (device, context) = device();
        let red = filled(&device, &context, (16, 16), [1.0, 0.0, 0.0, 1.0]);
        let green = filled(&device, &context, (16, 16), [0.0, 1.0, 0.0, 1.0]);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &red, 16, 16).unwrap();
        let start = Instant::now();
        // A frame per staging texture composed, none offered: every texture
        // is taken. The last one is green.
        let last = STAGING_TEXTURES as u64;
        for frame in 1..=last {
            let texture = if frame == last { &green } else { &red };
            readback
                .copy(&context, texture, frame, (16, 16), due(start, frame))
                .unwrap();
        }
        assert_eq!(readback.copies, last);
        readback
            .copy(&context, &green, last + 1, (16, 16), due(start, last + 1))
            .unwrap();
        assert_eq!(
            readback.copies, last,
            "no texture is free for one more frame"
        );
        let full = readback.last_copy_step();
        assert!(full.staging_full);
        assert_eq!(full.submit_micros, None);
        hand_over(&context);

        // The last frame is offered: every earlier one was replaced, and the
        // last one's own copy waits for the next step.
        assert!(
            readback
                .step(&context, offered(last, None, true))
                .unwrap()
                .is_none()
        );
        let mut only_the_last = [false; STAGING_TEXTURES];
        only_the_last[STAGING_TEXTURES - 1] = true;
        assert_eq!(readback.taken(), only_the_last);
        assert_eq!(readback.last_step().map_micros, None);
        readback
            .copy(&context, &green, last + 2, (16, 16), due(start, last + 2))
            .unwrap();
        assert_eq!(
            readback.copies,
            last + 1,
            "a freed texture takes the next frame"
        );
        hand_over(&context);
        let deadline = Instant::now() + Duration::from_secs(5);
        let frame = loop {
            if let Some(frame) = readback
                .step(&context, offered(last + 2, None, true))
                .unwrap()
            {
                break frame;
            }
            assert!(Instant::now() < deadline, "no frame within 5 s");
            std::thread::yield_now();
        };
        assert_eq!(frame.sequence, last, "only an offered frame comes back");
        assert_eq!(&frame.bgra[..4], &[0, 255, 0, 255]); // BGRA green
    }

    /// A Preview texture (render target and shader resource, as the
    /// compositor makes it) holding `bgra`.
    fn holding(device: &ID3D11Device, (width, height): (u32, u32), bgra: &[u8]) -> ID3D11Texture2D {
        let descriptor = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: bgra.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        unsafe { device.CreateTexture2D(&descriptor, Some(&data), Some(&mut texture)) }.unwrap();
        texture.unwrap()
    }

    fn step_until_frame(
        readback: &mut WindowsD3d11CpuReadback,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        size: (u32, u32),
    ) -> ReadbackFrame {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // A lease per frame, rising across calls as the pool's do.
            let lease = readback.copies + 1;
            let at = due(Instant::now(), lease);
            readback.copy(context, texture, lease, size, at).unwrap();
            hand_over(context);
            if let Some(frame) = readback.step(context, offered(lease, None, true)).unwrap() {
                return frame;
            }
            assert!(Instant::now() < deadline, "no frame within 5 s");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_large_preview_is_halved_on_the_gpu_into_the_bytes_the_cpu_would_make() {
        // Odd sizes drop the last column and row, as `ring_size` does. Every
        // channel varies per pixel, and the sums cover the rounding ties.
        let (width, height) = (1283, 7);
        let mut bgra = Vec::with_capacity((width * height * 4) as usize);
        let mut state = 0x2545_f491_u32;
        for _ in 0..width * height * 4 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            bgra.push((state >> 24) as u8);
        }
        let (device, context) = device();
        let texture = holding(&device, (width, height), &bgra);
        let mut readback =
            WindowsD3d11CpuReadback::create(&device, &texture, width, height).unwrap();
        assert!(readback.half.is_some(), "the GPU pass is made");
        let frame = step_until_frame(&mut readback, &context, &texture, (width, height));
        assert!(frame.at_ring_size);
        assert_eq!((frame.width, frame.height), ring_size(width, height));
        assert_eq!((frame.width, frame.height), (641, 3));

        let full = ReadbackFrame {
            id: 0,
            sequence: 0,
            width,
            height,
            bgra: Arc::new(bgra),
            at_ring_size: false,
            scene_revision: None,
            source_live: true,
            captured_at: Instant::now(),
        };
        let mut expected = vec![0; (641 * 3 * 4) as usize];
        assert!(crate::preview_cpu_readback::write_ring_bgra(
            &full,
            &mut expected
        ));
        assert_eq!(frame.bgra.len(), expected.len());
        let differing = frame
            .bgra
            .iter()
            .zip(&expected)
            .filter(|(gpu, cpu)| gpu != cpu)
            .count();
        assert_eq!(
            differing, 0,
            "GPU and CPU halving differ in {differing} bytes"
        );
        // The ring copies it as it is.
        let mut ring = vec![0; expected.len()];
        assert!(crate::preview_cpu_readback::write_ring_bgra(
            &frame, &mut ring
        ));
        assert_eq!(ring, expected);
    }

    #[test]
    fn a_program_smaller_than_its_texture_is_halved_from_the_program() {
        // 1400x8 of a 1600x10 texture: the ring takes 700x4.
        let (device, context) = device();
        let bgra: Vec<u8> = (0..1600 * 10)
            .flat_map(|i: u32| [(i % 251) as u8, 50, 100, 255])
            .collect();
        let texture = holding(&device, (1600, 10), &bgra);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &texture, 1400, 8).unwrap();
        assert!(readback.fits(1600, 10, 1400, 8));
        let frame = step_until_frame(&mut readback, &context, &texture, (1400, 8));
        assert_eq!((frame.width, frame.height), (700, 4));
        assert_eq!(frame.bgra.len(), 700 * 4 * 4);
        // Pixel (0, 0) averages texels (0, 0), (1, 0), (0, 1), (1, 1).
        let blue = [0u32, 1, 1600, 1601].map(|i| i % 251).iter().sum::<u32>();
        assert_eq!(frame.bgra[..4], [((blue + 2) / 4) as u8, 50, 100, 255]);
    }

    /// Held by every test that reaches the full-frame fallback's `warn!`.
    /// A test that reaches it on another thread with no subscriber can cache
    /// the callsite's interest as never (tracing-core's lock-free JustOne
    /// rebuild), and the test reading it through `warnings()` then sees no
    /// line (Windows CI 48130192580: 0 lines where 1 was due).
    static FALLBACK_WARNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn fallback_warning_lock() -> std::sync::MutexGuard<'static, ()> {
        FALLBACK_WARNING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn a_pass_that_cannot_draw_falls_back_to_full_frames_and_keeps_them_coming() {
        // CodeRabbit on #2956: a draw that failed (here the source view, for
        // a texture of the same size the pass cannot read) failed every step,
        // so no frame came back.
        let _fallback_warning = fallback_warning_lock();
        let (device, context) = device();
        let readable = holding(&device, (1300, 4), &[0; 1300 * 4 * 4]);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &readable, 1300, 4).unwrap();
        assert!(readback.half.is_some(), "the GPU pass is made");
        let texture = filled(&device, &context, (1300, 4), [0.0, 0.0, 1.0, 1.0]);
        let frame = step_until_frame(&mut readback, &context, &texture, (1300, 4));
        assert!(readback.half.is_none(), "the failed pass is dropped");
        assert!(readback.fits(1300, 4, 1300, 4));
        assert!(!frame.at_ring_size, "the ring's writer halves it");
        assert_eq!((frame.width, frame.height), (1300, 4));
        assert_eq!(frame.bgra.len(), 1300 * 4 * 4);
        assert_eq!(&frame.bgra[..4], &[255, 0, 0, 255]); // BGRA blue
        // And the next frames keep coming.
        let next = step_until_frame(&mut readback, &context, &texture, (1300, 4));
        assert_eq!((next.width, next.height), (1300, 4));
    }

    /// What `run` logs on this thread at WARN and above, a line each.
    fn warnings<T>(run: impl FnOnce() -> T) -> (T, Vec<String>) {
        #[derive(Clone, Default)]
        struct Lines(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Lines {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let lines = Lines::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(move || writer.clone())
            .finish();
        let value = tracing::subscriber::with_default(subscriber, run);
        let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        (value, text.lines().map(str::to_string).collect())
    }

    #[test]
    fn a_fallback_that_cannot_make_its_staging_warns_of_no_fallback() {
        // Issue #2970: the warning came before the staging textures were
        // made. With the device removed mid-session the log then said full
        // frames were being read back, right before the error that none were.
        let _fallback_warning = fallback_warning_lock();
        let (device, context) = device();
        let readable = holding(&device, (1300, 4), &[0; 1300 * 4 * 4]);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &readable, 1300, 4).unwrap();
        assert!(readback.half.is_some(), "the GPU pass is made");
        let draw_error = windows::core::Error::from(E_POINTER);

        // Staging textures cannot be multisampled, so this fallback fails
        // where it would with the device gone: at `staging_pair`.
        let descriptor = D3D11_TEXTURE2D_DESC {
            Width: 1300,
            Height: 4,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 4,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut multisampled = None;
        unsafe { device.CreateTexture2D(&descriptor, None, Some(&mut multisampled)) }.unwrap();
        let multisampled = multisampled.unwrap();
        let (result, lines) =
            warnings(|| readback.read_back_full_frames(&device, &multisampled, &draw_error));
        let error = result.expect_err("multisampled staging is refused");
        assert!(
            error
                .message()
                .contains("then making full-size staging failed"),
            "{error}"
        );
        assert_eq!(lines, Vec::<String>::new());
        assert!(readback.half.is_some(), "nothing changed");

        // A fallback that works says so, once.
        let texture = filled(&device, &context, (1300, 4), [0.0, 0.0, 1.0, 1.0]);
        let (result, lines) =
            warnings(|| readback.read_back_full_frames(&device, &texture, &draw_error));
        result.unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("halving on the GPU failed to draw")
                && lines[0].contains("reading back 1300x4"),
            "{lines:?}"
        );
        assert!(readback.half.is_none(), "the failed pass is dropped");
    }

    #[test]
    fn a_texture_shaders_cannot_read_is_halved_on_the_cpu_from_the_start() {
        // Second review on #2956: without the shader-resource binding the
        // pass would be made and then fail on every draw.
        let (device, context) = device();
        let texture = filled(&device, &context, (1300, 4), [0.0, 1.0, 0.0, 1.0]);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &texture, 1300, 4).unwrap();
        assert!(
            readback.half.is_none(),
            "no GPU pass for an unreadable texture"
        );
        let frame = step_until_frame(&mut readback, &context, &texture, (1300, 4));
        assert!(!frame.at_ring_size);
        assert_eq!((frame.width, frame.height), (1300, 4));
        assert_eq!(&frame.bgra[..4], &[0, 255, 0, 255]); // BGRA green
    }

    #[test]
    fn the_pass_shaders_compile_once() {
        let first = shader_code().unwrap();
        let second = shader_code().unwrap();
        assert!(std::ptr::eq(first.0, second.0), "compiled once");
        assert!(!first.0.is_empty() && !first.1.is_empty());
    }
}
