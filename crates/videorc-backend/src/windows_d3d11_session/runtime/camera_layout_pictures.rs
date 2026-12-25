//! W211, engine plan 7 step 0, never merged: the chip's picture of every
//! camera layout beside the processor's, drawn by the session's own plan,
//! uploads and shaders on a hardware chip or, without one, WARP. What is
//! compared is the finished NV12 picture the encoder would get.
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};

use super::*;
use crate::compositor::camera_layout_timing::{
    CANVAS, CameraLayout, draw_on_processor, report_difference,
};
use crate::windows_d3d11_compositor::{
    WindowsD3d11BgraUpload, WindowsD3d11Compositor, WindowsD3d11EncodedOutputRole,
    WindowsD3d11EncodedTarget, WindowsD3d11GpuSource, WindowsD3d11GpuSourceContent,
    WindowsD3d11GpuTargets,
};
use crate::windows_d3d11_device::WindowsD3d11Device;

fn nv12_texture(device: &WindowsD3d11Device, readable: bool) -> ID3D11Texture2D {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: CANVAS.0,
        Height: CANVAS.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if readable {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: if readable {
            0
        } else {
            (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32
        },
        CPUAccessFlags: if readable {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: the descriptor and output live for the call.
    unsafe {
        device
            .raw_device()
            .CreateTexture2D(&desc, None, Some(&mut texture))
    }
    .expect("an NV12 texture");
    texture.expect("an NV12 texture")
}

/// Tight Y rows, then interleaved UV rows.
fn read_nv12(device: &WindowsD3d11Device, texture: &ID3D11Texture2D) -> Vec<u8> {
    let staging = nv12_texture(device, true);
    let context = device.immediate_context();
    let (width, height) = (CANVAS.0 as usize, CANVAS.1 as usize);
    let rows = height + height / 2;
    let mut out = Vec::with_capacity(width * rows);
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: NV12 has `height` luma rows, then height/2 chroma rows at the
    // same pitch. All are read before unmapping.
    unsafe {
        context.CopyResource(&staging, texture);
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .expect("map the NV12 picture");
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

fn draw_on_chip(device: &WindowsD3d11Device, shown: &CameraLayout) -> Vec<u8> {
    let session = WindowsD3d11SessionPlan {
        screen_id: format!("screen:dxgi:{}:0", device.adapter_luid()),
        source_width: CANVAS.0,
        source_height: CANVAS.1,
        primary: crate::windows_d3d11_session::WindowsD3d11VideoPlan {
            width: CANVAS.0,
            height: CANVAS.1,
            fps: 30,
            bitrate_kbps: 6000,
        },
        auxiliary: None,
        camera_required: true,
        preview_required_at_startup: false,
        primary_role: WindowsD3d11MediaRole::Record,
        roles: [WindowsD3d11MediaRole::Record].into_iter().collect(),
    };
    let uploads: Vec<CameraUpload> =
        (std::iter::once(crate::windows_d3d11_cameras::MAIN_CAMERA_UPLOAD_ID)
            .chain(OTHER_CAMERA_UPLOAD_ID_BASE..))
        .zip(&shown.cameras)
        .enumerate()
        .map(|(index, (upload_id, camera))| CameraUpload {
            picture: CameraPicture {
                upload_id,
                camera_id: Some(camera.id.clone()),
                dimensions: (camera.frame.width, camera.frame.height),
            },
            revision: index as u64 + 1,
            frame: camera.frame.clone(),
        })
        .collect();
    let edit = crate::compositor::CompositorSourceEdit::test_from_scenes(
        shown.scene.clone(),
        None,
        shown.layout.clone(),
        shown.sources.clone(),
    );
    let committed = WindowsLiveSnapshot {
        render_edit: edit.clone(),
        edit,
        camera: None,
        capture: None,
        confirmed: shown.sources.clone(),
        source_revision: 1,
        takeover: None,
        takeover_active: false,
        backgrounds: vec![None],
        banners: Arc::new(crate::banners::BannerSet::default()),
        live_background: None,
        live_background_budget_notice: false,
        point: None,
        blind_spots_paused: false,
    };
    let pictures: Vec<_> = uploads
        .iter()
        .map(|upload| upload.picture.clone())
        .collect();
    let plan = build_scene_plan(
        &session,
        device.adapter_luid(),
        1,
        1,
        &pictures,
        Some(&shown.layout),
        &[],
        &[],
        &[],
        Some(&committed),
        None,
    )
    .expect("the session's scene plan");
    let sources: Vec<_> = uploads
        .iter()
        .map(|upload| camera_upload_source(upload).expect("a camera upload"))
        .collect();
    let gpu_sources: Vec<_> = sources
        .iter()
        .map(|source| match source {
            WindowsD3d11CompositionSource::BgraUpload {
                source_id,
                pixels,
                dimensions,
                row_pitch,
                pixel_order,
                content_revision,
                immutable,
            } => WindowsD3d11GpuSource {
                source_id: *source_id,
                content: WindowsD3d11GpuSourceContent::Upload(WindowsD3d11BgraUpload {
                    pixels: pixels.as_slice(),
                    dimensions: *dimensions,
                    row_pitch: *row_pitch,
                    pixel_order: *pixel_order,
                    content_revision: *content_revision,
                    immutable: *immutable,
                }),
            },
            _ => panic!("a camera is an upload"),
        })
        .collect();
    let target = nv12_texture(device, false);
    let mut compositor = WindowsD3d11Compositor::new(device, 1)
        .unwrap_or_else(|error| panic!("the chip's compositor: {}", error.detail));
    compositor
        .compose(
            device,
            &plan,
            &gpu_sources,
            WindowsD3d11GpuTargets {
                preview_bgra: None,
                encoded_nv12: &[WindowsD3d11EncodedTarget {
                    role: WindowsD3d11EncodedOutputRole::Primary,
                    texture: &target,
                }],
            },
        )
        .unwrap_or_else(|error| panic!("{}: {}", shown.name, error.detail));
    read_nv12(device, &target)
}

pub(crate) fn compare_camera_layout_pictures(layouts: &[CameraLayout]) {
    let Some(device) = crate::windows_d3d11_device::media_device_for_test() else {
        panic!("no D3D11 device, not even the software one");
    };
    let mut within = Vec::new();
    let luma = CANVAS.0 as usize * CANVAS.1 as usize;
    let mut processor = vec![0; luma + luma / 2];
    for shown in layouts {
        draw_on_processor(shown, &mut processor);
        let chip = draw_on_chip(&device, shown);
        within.push((shown.name, report_difference(shown.name, &processor, &chip)));
    }
    for (name, within) in &within {
        println!(
            "CAMERA LAYOUT rule, picture, {name}: within 2 of 255 away from edges: {}",
            if *within { "YES" } else { "NO" }
        );
    }
}
