//! The Windows half of `preview_cpu_readback.rs` (plan 260 D17/R2): a D3D11
//! session's Preview texture, read back for the CPU preview ring. Everything
//! here runs on the D3D11 media thread, which owns the immediate context.
//!
//! Two staging textures take turns: a due Preview frame is copied into a
//! free one, and each step maps the copies already made, newest first, with
//! `D3D11_MAP_FLAG_DO_NOT_WAIT`. A copy the GPU has not finished stays
//! pending (`DXGI_ERROR_WAS_STILL_DRAWING`), never waited for, so the
//! session's encoders never queue behind the Preview. A copy is never made
//! over one still unread: while both are in flight, copies wait, so a GPU
//! slower than the Preview's rate still returns every copy it finishes.

use std::time::Instant;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

use crate::preview_cpu_readback::{READBACK_INTERVAL, ReadbackFrame};

pub(crate) struct FrameMetadata {
    pub(crate) sequence: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scene_revision: Option<u64>,
    pub(crate) source_live: bool,
    pub(crate) captured_at: Instant,
}

struct Pending {
    /// Rises with each copy: which of the two is newer.
    copy: u64,
    frame: FrameMetadata,
}

/// The two staging textures for one Preview size.
pub(crate) struct WindowsD3d11CpuReadback {
    width: u32,
    height: u32,
    staging: [ID3D11Texture2D; 2],
    pending: [Option<Pending>; 2],
    /// The texture the next copy goes into when both are free.
    next: usize,
    copies: u64,
    last_copy: Option<Instant>,
}

/// The pending slots to map, newest copy first (the `copy` of each slot).
fn map_order(pending: [Option<u64>; 2]) -> Vec<usize> {
    let mut slots: Vec<usize> = (0..2).filter(|&slot| pending[slot].is_some()).collect();
    slots.sort_by_key(|&slot| std::cmp::Reverse(pending[slot]));
    slots
}

/// The slot a copy goes into: a free one, `next` first. `None` while both
/// hold copies not yet read: one finishes before the next copy is made.
fn free_slot(pending: [Option<u64>; 2], next: usize) -> Option<usize> {
    [next, 1 - next]
        .into_iter()
        .find(|&slot| pending[slot].is_none())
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
    /// Two staging textures shaped like `texture` (BGRA, one sample).
    pub(crate) fn create(
        device: &ID3D11Device,
        texture: &ID3D11Texture2D,
    ) -> windows::core::Result<Self> {
        let mut descriptor = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a valid texture and out pointer.
        unsafe { texture.GetDesc(&mut descriptor) };
        descriptor.MipLevels = 1;
        descriptor.ArraySize = 1;
        descriptor.Usage = D3D11_USAGE_STAGING;
        descriptor.BindFlags = 0;
        descriptor.MiscFlags = 0;
        descriptor.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let make = || -> windows::core::Result<ID3D11Texture2D> {
            let mut staging = None;
            // SAFETY: a valid descriptor and out pointer on the media thread.
            unsafe { device.CreateTexture2D(&descriptor, None, Some(&mut staging)) }?;
            staging.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))
        };
        Ok(Self {
            width: descriptor.Width,
            height: descriptor.Height,
            staging: [make()?, make()?],
            pending: [None, None],
            next: 0,
            copies: 0,
            last_copy: None,
        })
    }

    /// Whether these staging textures take a `width`×`height` texture.
    pub(crate) fn fits(&self, width: u32, height: u32) -> bool {
        self.width == width && self.height == height
    }

    /// One Preview frame (`width`×`height` of `texture` are the program):
    /// maps the newest copy the GPU has finished (an older one is then
    /// stale and dropped), and copies this frame into a free texture when
    /// one is due. Returns the mapped frame (`id` 0: the hand-off assigns
    /// it).
    pub(crate) fn step(
        &mut self,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        mut frame: FrameMetadata,
        now: Instant,
    ) -> windows::core::Result<Option<ReadbackFrame>> {
        let mut mapped = None;
        for slot in map_order(self.copy_numbers()) {
            let copy = self.pending[slot].as_ref().map(|pending| pending.copy);
            if let Some(frame) = self.map(context, slot)? {
                // The GPU finishes copies in order: an older one is done and
                // superseded.
                let other = 1 - slot;
                if self.pending[other]
                    .as_ref()
                    .is_some_and(|pending| Some(pending.copy) < copy)
                {
                    self.pending[other] = None;
                }
                mapped = Some(frame);
                break;
            }
        }
        let due = self
            .last_copy
            .is_none_or(|at| now.saturating_duration_since(at) >= READBACK_INTERVAL);
        let slot = free_slot(self.copy_numbers(), self.next);
        if let (true, Some(slot)) = (due, slot) {
            // SAFETY: same-device textures of one size and format (`fits`),
            // on the thread that owns the immediate context. The flush hands
            // the copy to the GPU now: left in the context's command buffer,
            // the next step's non-blocking map would find it still pending
            // until some other work flushed it (about 4 fps, measured).
            unsafe {
                context.CopyResource(&self.staging[slot], texture);
                context.Flush();
            }
            self.copies += 1;
            frame.width = frame.width.min(self.width);
            frame.height = frame.height.min(self.height);
            self.pending[slot] = Some(Pending {
                copy: self.copies,
                frame,
            });
            self.last_copy = Some(now);
            self.next = 1 - slot;
        }
        Ok(mapped)
    }

    fn copy_numbers(&self) -> [Option<u64>; 2] {
        [0, 1].map(|slot| self.pending[slot].as_ref().map(|pending| pending.copy))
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
            Err(error) if error.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(None),
            Err(error) => {
                self.pending[slot] = None;
                return Err(error);
            }
        }
        let Some(pending) = self.pending[slot].take() else {
            // SAFETY: mapped just above.
            unsafe { context.Unmap(&self.staging[slot], 0) };
            return Ok(None);
        };
        let frame = pending.frame;
        let row = frame.width as usize * 4;
        let pitch = mapped.RowPitch as usize;
        let mut bgra = Vec::with_capacity(row * frame.height as usize);
        if !mapped.pData.is_null() && pitch >= row {
            for y in 0..frame.height as usize {
                // SAFETY: the mapping holds `height` rows of `RowPitch`
                // bytes, each at least `row` long (checked above).
                let source = unsafe {
                    std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * pitch), row)
                };
                bgra.extend_from_slice(source);
            }
        }
        // SAFETY: mapped just above.
        unsafe { context.Unmap(&self.staging[slot], 0) };
        if bgra.len() != row * frame.height as usize {
            return Ok(None);
        }
        Ok(Some(ReadbackFrame {
            id: 0,
            sequence: frame.sequence,
            width: frame.width,
            height: frame.height,
            bgra,
            scene_revision: frame.scene_revision,
            source_live: frame.source_live,
            captured_at: frame.captured_at,
        }))
    }
}

#[cfg(test)]
mod tests {
    //! On a real (or WARP) device: a frame drawn red comes back red after
    //! one more step, and a still-drawing copy is never waited for.

    #[test]
    fn a_slow_gpu_maps_the_newest_finished_copy_and_never_overwrites_an_unread_one() {
        // CodeRabbit on #2734: with copies slower than the Preview's rate,
        // the old ping-pong mapped only the slot it had just copied into and
        // overwrote the other unread, so nothing ever mapped.
        assert_eq!(map_order([None, None]), Vec::<usize>::new());
        assert_eq!(map_order([Some(4), None]), [0]);
        assert_eq!(map_order([Some(4), Some(5)]), [1, 0]);
        assert_eq!(map_order([Some(7), Some(6)]), [0, 1]);
        // Both in flight: no copy until one is read.
        assert_eq!(free_slot([Some(4), Some(5)], 0), None);
        assert_eq!(free_slot([Some(4), None], 0), Some(1));
        assert_eq!(free_slot([None, Some(5)], 0), Some(0));
        assert_eq!(free_slot([None, None], 1), Some(1));
    }
    use super::*;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
        D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11RenderTargetView,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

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

    #[test]
    fn a_frame_comes_back_one_step_later_as_tight_bgra_rows() {
        let (device, context) = device();
        let red = filled(&device, &context, (64, 36), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(bgra_size(&red), Some((64, 36)));
        let mut readback = WindowsD3d11CpuReadback::create(&device, &red).unwrap();
        assert!(readback.fits(64, 36));
        assert!(!readback.fits(64, 37));
        let now = Instant::now();
        let first = readback
            .step(
                &context,
                &red,
                FrameMetadata {
                    width: 64,
                    height: 36,
                    sequence: 1,
                    scene_revision: Some(9),
                    source_live: true,
                    captured_at: now,
                },
                now,
            )
            .unwrap();
        assert!(first.is_none(), "nothing copied before the first step");

        // A later step maps a copy; WARP may still be drawing it, so step
        // until one lands (each step is non-blocking). Newest first: when a
        // green copy made meanwhile finishes before the red one is read, the
        // green one comes back and the red one is dropped.
        let green = filled(&device, &context, (64, 36), [0.0, 1.0, 0.0, 1.0]);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let frame = loop {
            let at = Instant::now();
            if let Some(frame) = readback
                .step(
                    &context,
                    &green,
                    FrameMetadata {
                        width: 64,
                        height: 36,
                        sequence: 2,
                        scene_revision: None,
                        source_live: false,
                        captured_at: at,
                    },
                    at,
                )
                .unwrap()
            {
                break frame;
            }
            assert!(at < deadline, "no frame within 5 s");
            std::thread::yield_now();
        };
        // Each copy comes back with its own pixels and scene.
        let (pixel, scene_revision) = match frame.sequence {
            1 => ([0, 0, 255, 255], Some(9)), // BGRA red
            2 => ([0, 255, 0, 255], None),    // BGRA green
            other => panic!("no copy has sequence {other}"),
        };
        assert_eq!(frame.scene_revision, scene_revision);
        assert_eq!(frame.source_live, frame.sequence == 1);
        assert_eq!((frame.width, frame.height), (64, 36));
        assert_eq!(frame.bgra.len(), 64 * 36 * 4);
        assert_eq!(&frame.bgra[..4], &pixel);
        assert_eq!(&frame.bgra[frame.bgra.len() - 4..], &pixel);
    }

    #[test]
    fn copies_are_paced_to_the_previews_rate() {
        let (device, context) = device();
        let texture = filled(&device, &context, (16, 16), [0.0, 0.0, 1.0, 1.0]);
        let mut readback = WindowsD3d11CpuReadback::create(&device, &texture).unwrap();
        let now = Instant::now();
        let frame = |sequence| FrameMetadata {
            width: 16,
            height: 16,
            sequence,
            scene_revision: None,
            source_live: true,
            captured_at: now,
        };
        readback.step(&context, &texture, frame(1), now).unwrap();
        let before_due = now + READBACK_INTERVAL - std::time::Duration::from_millis(1);
        let second = readback
            .step(&context, &texture, frame(2), before_due)
            .unwrap();
        assert_eq!(readback.copies, 1, "frame 2 was not copied");
        if let Some(frame) = second {
            assert_eq!(frame.sequence, 1);
        }
        let due = now + READBACK_INTERVAL;
        readback.step(&context, &texture, frame(3), due).unwrap();
        assert_eq!(readback.copies, 2, "the next copy is due");
    }
}
