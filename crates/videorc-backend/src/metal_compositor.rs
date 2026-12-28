//! Metal/GPU compositor core (plan Phase 3).
//!
//! The shipping compositor composes frames with a CPU YUV420P loop. OBS composes on the
//! GPU. This module is the GPU foundation: it creates a Metal device and composites
//! textured source quads into an offscreen render target on the GPU, proving the path
//! works on this hardware (Apple M4 / Metal 4) before it is wired into the live
//! preview/recording hot path (the remaining integration, which needs on-device visual
//! validation and a zero-copy IOSurface export to the encoder).
//!
//! macOS-only. Everything renders to an offscreen `MTLTexture`; when available that
//! target is IOSurface-backed so the encoder can adopt it later without an extra copy.
//! The current public compose API still reads pixels back, so it remains testable
//! headlessly (no window) wherever a Metal device is available.

#![cfg(target_os = "macos")]
#![allow(dead_code)]

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

pub use crate::source_mask::SourceMask;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFType, CGSize};
use objc2_core_video::{
    CVMetalTexture, CVMetalTextureCache, CVMetalTextureGetTexture, CVPixelBuffer,
    CVPixelBufferCreate, CVPixelBufferGetIOSurface, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelFormatType_32BGRA,
};
use objc2_foundation::NSString;
use objc2_io_surface::IOSurfaceRef;
use objc2_metal::{
    MTLBlendFactor, MTLClearColor, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue,
    MTLComputeCommandEncoder, MTLComputePipelineState, MTLCreateSystemDefaultDevice, MTLDevice,
    MTLDrawable, MTLLibrary, MTLLoadAction, MTLOrigin, MTLPixelFormat, MTLPrimitiveType, MTLRegion,
    MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState, MTLResourceOptions, MTLSamplerDescriptor, MTLSamplerMinMagFilter,
    MTLSamplerState, MTLSize, MTLStoreAction, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};

use crate::color::rgb_to_yuv_video_range_bt709 as rgb_to_yuv;

pub type MetalDevice = ProtocolObject<dyn MTLDevice>;
pub type MetalTexture = ProtocolObject<dyn MTLTexture>;

const SHADER_SOURCE: &str = r#"
#include <metal_stdlib>
using namespace metal;
struct VOut { float4 pos [[position]]; float2 uv; };
struct FragParams {
    float4 crop;
    float mirror;
    float circle;
    float aspect;
    float radius;
    // (opacity, crop_clamp, premultiplied, reserved). opacity multiplies the
    // quad's alpha (plan 168 S-B2, the Buddy sprite); 1 for every other quad.
    // crop_clamp (plan 200 D3) keeps a linear sample half a texel inside the
    // crop so a scaled draw never blends in pixels the crop removed.
    // premultiplied (plan 233): the texture is a keyed camera its key pass
    // premultiplied, so the sample is divided by its alpha for the
    // straight-alpha blend.
    float4 layer;
    float4 camera_look; // brightness, contrast, saturation, enabled
};
// Plan 233: the key pass's parameters, mirroring scene_geometry's f64
// reference keyer (ANGLE model) in f32. CbCr uses the SAME -43/-85/128 and
// 128/-107/-21 coefficient family as color.rs. If these drift, the CPU and
// GPU keyers disagree.
struct KeyParams {
    // (enabled, key_dir_cb, key_dir_cr, max_angle_rad)
    float4 chroma_key;
    // (band_rad, spill, spill_is_blue, block): block is 2^level, the camera
    // texels one keyed texel averages on each axis.
    float4 chroma_key2;
    // Plan 227: the luma-scaled saturation floor (min, per_luma, max,
    // ramp_ratio), mirroring scene_geometry's CHROMA_KEY_SATURATION_FLOOR_*.
    float4 chroma_key_floor;
    // Plan 227 B, Hide edges: the kept box in source uv (u_min, v_min,
    // u_max, v_max); a texel outside it keys fully out.
    float4 chroma_key_edges;
    // Plan 229: the key judges each texel's neighbourhood, mirroring
    // scene_geometry's CHROMA_KEY_NEIGHBOURHOOD_*: (tap_offset_texels,
    // side_tap_weight, reserved, reserved).
    float4 chroma_key_neighbourhood;
    float4 camera_look; // brightness, contrast, saturation, enabled
    // Despill near the edge, mirroring scene_geometry's
    // CHROMA_KEY_EDGE_DESPILL_PROXIMITY_GAIN and chroma_key_spill_cell:
    // (proximity_gain, spill cell in keyed texels, reserved, reserved).
    float4 edge_despill;
    // The speck cleanup, mirroring scene_geometry's CHROMA_KEY_SPECK_*:
    // (cell in keyed texels, ring in cells, kept_alpha, reserved).
    float4 speck;
    // Guided luma matte refinement, mirroring scene_geometry's
    // CHROMA_KEY_MATTE_*: (cell in keyed texels or 0 when skipped, radius in
    // cells, epsilon, clip black; clip white is 1 - clip black).
    float4 matte;
    // The guided matte's motion-gated temporal average, mirroring
    // scene_geometry's CHROMA_KEY_MATTE_TEMPORAL_KEEP and
    // CHROMA_KEY_MATTE_MOTION_LUMA over the cell: (keep, luma motion low,
    // luma motion high, history valid: 1 when the matte cells' history holds
    // this camera's previous frame under the same key, look and level).
    float4 matte_temporal;
    // CHROMA_KEY_MATTE_MOTION_CHROMA: (colour motion low, high, reserved,
    // reserved).
    float4 matte_motion;
};
vertex VOut v_main(uint vid [[vertex_id]], const device float4* verts [[buffer(0)]]) {
    VOut out;
    float4 v = verts[vid];
    out.pos = float4(v.x, v.y, 0.0, 1.0);
    out.uv = float2(v.z, v.w);
    return out;
}
fragment float4 f_main(VOut in [[stage_in]],
                       texture2d<float> tex [[texture(0)]],
                       sampler samp [[sampler(0)]],
                       constant FragParams& params [[buffer(0)]]) {
    float2 uv = in.uv;
    // Hard-edge circle mask (matches the CPU compositor's inside_circle): drop fragments
    // outside the circle so whatever was drawn underneath (e.g. the screen) shows through.
    // params.aspect is the destination quad's pixel aspect (width/height); normalizing by
    // the shorter side keeps the mask a true circle on a non-square quad instead of an
    // ellipse: the camera bubble must stay round even when the preview drawable's aspect
    // drifts from the output's.
    if (params.circle > 0.5) {
        float2 c = (uv - 0.5) * 2.0;
        if (params.aspect >= 1.0) {
            c.x *= params.aspect;
        } else {
            c.y /= params.aspect;
        }
        if (dot(c, c) > 1.0) {
            discard_fragment();
        }
    }
    // Rounded-rect mask (matches the CPU compositor's inside_rounded_rect and the
    // FFmpeg rounded_alpha_mask_filter): params.radius is the corner radius in
    // shorter-side-half units (2 * pct / 100). Work in the same aspect-normalized
    // space as the circle so the corner arcs stay circular on any quad.
    if (params.radius > 0.0) {
        float2 c = (uv - 0.5) * 2.0;
        float2 half_extent = float2(1.0, 1.0);
        if (params.aspect >= 1.0) {
            c.x *= params.aspect;
            half_extent.x = params.aspect;
        } else {
            c.y /= params.aspect;
            half_extent.y = 1.0 / params.aspect;
        }
        float2 q = max(abs(c) - (half_extent - params.radius), 0.0);
        if (dot(q, q) > params.radius * params.radius) {
            discard_fragment();
        }
    }
    // Horizontal mirror.
    float u = (params.mirror > 0.5) ? (1.0 - uv.x) : uv.x;
    // Crop: sample only the visible region [cl, 1-cr] x [ct, 1-cb] of the source.
    float cl = params.crop.x, ct = params.crop.y, cr = params.crop.z, cb = params.crop.w;
    float2 src = float2(cl + u * (1.0 - cl - cr), ct + uv.y * (1.0 - ct - cb));
    if (params.layer.y > 0.5) {
        float2 half_texel = 0.5 / float2(tex.get_width(), tex.get_height());
        float2 lo = float2(cl, ct) + half_texel;
        float2 hi = float2(1.0 - cr, 1.0 - cb) - half_texel;
        src = clamp(src, min(lo, hi), max(lo, hi));
    }
    float4 color = tex.sample(samp, src);
    // Plan 233: a keyed camera draws the texture its key pass built, which is
    // premultiplied (so one bilinear tap of it is the honest mix of its kept
    // texels); the blend pipeline wants straight alpha. The key itself, the
    // despill and the camera look ran in the key pass (k_key_reduce and
    // f_key_finish below).
    if (params.layer.z > 0.5) {
        color.rgb = (color.a > 1e-5) ? color.rgb / color.a : float3(0.0);
    }
    if (params.camera_look.w > 0.5) {
        float y = dot(color.rgb, float3(0.2126, 0.7152, 0.0722));
        color.rgb = clamp(y + params.camera_look.x
            + (params.camera_look.y - 1.0) * (y - 0.5)
            + params.camera_look.z * (color.rgb - y), 0.0, 1.0);
    }
    color.a *= params.layer.x;
    return color;
}
// scene_geometry::chroma_key_alpha_rgb in f32 (ANGLE model): the angle
// between the judged colour's CbCr vector and the key direction ramps alpha
// 0->1 across the band; a saturation floor that scales with luma (plan 227,
// chroma_key_floor) pulls greys back to opaque.
static float key_alpha(float3 judged, constant KeyParams& p) {
    float r = judged.r * 255.0, g = judged.g * 255.0, b = judged.b * 255.0;
    float vcb = (-43.0 * r - 85.0 * g + 128.0 * b) / 256.0;
    float vcr = (128.0 * r - 107.0 * g - 21.0 * b) / 256.0;
    float saturation = sqrt(vcb * vcb + vcr * vcr);
    float luma = (77.0 * r + 150.0 * g + 29.0 * b) / 256.0;
    float floor_value = clamp(p.chroma_key_floor.y * luma,
        p.chroma_key_floor.x, p.chroma_key_floor.z);
    float ramp = max(floor_value * p.chroma_key_floor.w, 1e-4);
    float angle_alpha = 1.0;
    if (saturation > 1e-4) {
        float cos_theta = clamp(
            (vcb * p.chroma_key.y + vcr * p.chroma_key.z) / saturation, -1.0, 1.0);
        float theta = acos(cos_theta);
        float max_angle = p.chroma_key.w;
        float band = p.chroma_key2.x;
        angle_alpha = (band > 0.0)
            ? clamp((theta - max_angle) / band, 0.0, 1.0)
            : (theta <= max_angle ? 0.0 : 1.0);
    }
    float eligibility = (saturation <= floor_value)
        ? 0.0
        : clamp((saturation - floor_value) / ramp, 0.0, 1.0);
    return 1.0 - eligibility * (1.0 - angle_alpha);
}
// The camera texels a pass 1 threadgroup loads on a side: its tile of keyed
// texels times the block, plus the two-texel apron the 5x5 judge needs. The
// host mirrors it (KEY_REDUCE_WINDOW_SIDE) and sizes the tile to fit. Kept
// small (5 KB of threadgroup memory) so several threadgroups share a GPU core.
constant int KEY_REDUCE_WINDOW_SIDE = 36;
// One row of the key's neighbourhood (plan 229) from the window: the row's
// [1 4 6 4 1] across the column, in 0..255 units over 16.
static float3 window_row(threadgroup const uchar4* window, int side, int wx, int wy) {
    int base = wy * side + wx;
    return (float3(window[base - 2].rgb) + float3(window[base + 2].rgb)) * (1.0 / 16.0)
        + (float3(window[base - 1].rgb) + float3(window[base + 1].rgb)) * (4.0 / 16.0)
        + float3(window[base].rgb) * (6.0 / 16.0);
}
// Plan 233 pass 1: one thread per keyed texel, which is the premultiplied
// average of its block of camera texels, each keyed on its own 5x5
// neighbourhood (plan 229), with Hide edges (plan 227 B) and the capture
// alpha applied. The threadgroup first loads its window of camera texels
// (its blocks plus the apron, edges repeated) into threadgroup memory once,
// so a camera texel is fetched about once instead of once per tap; the
// neighbourhood's rows then slide down each column of the window in a ring
// of five. The target is the keyed texture at the reduction level: no
// full-size keyed picture, no mips.
kernel void k_key_reduce(texture2d<float, access::read> cam [[texture(0)]],
                         texture2d<float, access::write> reduced [[texture(1)]],
                         texture2d<float, access::write> guide [[texture(2)]],
                         constant KeyParams& p [[buffer(0)]],
                         uint2 gid [[thread_position_in_grid]],
                         uint2 lid [[thread_position_in_threadgroup]],
                         uint2 tile [[threads_per_threadgroup]],
                         uint2 group [[threadgroup_position_in_grid]]) {
    threadgroup uchar4 window[KEY_REDUCE_WINDOW_SIDE * KEY_REDUCE_WINDOW_SIDE];
    int block = max(int(p.chroma_key2.w + 0.5), 1);
    int2 cam_size = int2(cam.get_width(), cam.get_height());
    int side = int(tile.x) * block + 4;
    int2 window_origin = int2(group) * int2(tile) * block - 2;
    int threads = int(tile.x * tile.y);
    for (int i = int(lid.y * tile.x + lid.x); i < side * side; i += threads) {
        int2 at = clamp(window_origin + int2(i % side, i / side), int2(0), cam_size - 1);
        window[i] = uchar4(round(cam.read(uint2(at)) * 255.0));
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);
    if (int(gid.x) >= int(reduced.get_width()) || int(gid.y) >= int(reduced.get_height())) {
        return;
    }
    float2 cam_sizef = float2(cam_size);
    int2 cam_origin = int2(gid) * block;
    int2 block_origin = int2(lid) * block + 2;
    float4 kept = p.chroma_key_edges;
    float4 sum = float4(0.0);
    float luma_sum = 0.0;
    float count = 0.0;
    for (int i = 0; i < block; ++i) {
        int x = cam_origin.x + i;
        if (x >= cam_size.x) {
            break;
        }
        int wx = block_origin.x + i;
        float u = (float(x) + 0.5) / cam_sizef.x;
        float3 h0 = window_row(window, side, wx, block_origin.y - 2);
        float3 h1 = window_row(window, side, wx, block_origin.y - 1);
        float3 h2 = window_row(window, side, wx, block_origin.y);
        float3 h3 = window_row(window, side, wx, block_origin.y + 1);
        float3 h4 = window_row(window, side, wx, block_origin.y + 2);
        for (int j = 0; j < block; ++j) {
            int y = cam_origin.y + j;
            if (y >= cam_size.y) {
                break;
            }
            int wy = block_origin.y + j;
            if (j > 0) {
                h0 = h1;
                h1 = h2;
                h2 = h3;
                h3 = h4;
                h4 = window_row(window, side, wx, wy + 2);
            }
            float3 judged = (h0 + h4) * (1.0 / 16.0) + (h1 + h3) * (4.0 / 16.0) + h2 * (6.0 / 16.0);
            float alpha = key_alpha(judged / 255.0, p);
            float v = (float(y) + 0.5) / cam_sizef.y;
            if (u < kept.x || u > kept.z || v < kept.y || v > kept.w) {
                alpha = 0.0;
            }
            float4 texel = float4(window[wy * side + wx]) / 255.0;
            luma_sum += dot(texel.rgb, float3(77.0, 150.0, 29.0) / 256.0);
            alpha *= texel.a;
            sum += float4(texel.rgb * alpha, alpha);
            count += 1.0;
        }
    }
    float inv = 1.0 / max(count, 1.0);
    reduced.write(sum * inv, gid);
    guide.write(float4(luma_sum * inv, 0.0, 0.0, 0.0), gid);
}
// The speck cleanup (scene_geometry::ChromaKeySpecks) between the two
// passes, one thread per cell of speck.x x speck.x keyed texels. Step 1: a
// cell is kept (1) when any of its texels has alpha above speck.z.
kernel void k_speck_cover(texture2d<float, access::read> reduced [[texture(0)]],
                          texture2d<float, access::write> cover [[texture(1)]],
                          constant KeyParams& p [[buffer(0)]],
                          uint2 gid [[thread_position_in_grid]]) {
    if (gid.x >= cover.get_width() || gid.y >= cover.get_height()) {
        return;
    }
    int cell = max(int(p.speck.x + 0.5), 1);
    int2 size = int2(reduced.get_width(), reduced.get_height());
    int2 origin = int2(gid) * cell;
    float most = 0.0;
    for (int j = 0; j < cell && origin.y + j < size.y; ++j) {
        for (int i = 0; i < cell && origin.x + i < size.x; ++i) {
            most = max(most, reduced.read(uint2(origin + int2(i, j))).a);
        }
    }
    cover.write(float4(most > p.speck.z ? 1.0 : 0.0), gid);
}
// Step 2: a cell's window is enclosed (1) when no cell exactly speck.y cells
// away (its ring) is kept. Out past the frame counts as kept.
kernel void k_speck_ring(texture2d<float, access::read> cover [[texture(0)]],
                         texture2d<float, access::write> enclosed [[texture(1)]],
                         constant KeyParams& p [[buffer(0)]],
                         uint2 gid [[thread_position_in_grid]]) {
    int2 size = int2(cover.get_width(), cover.get_height());
    if (int(gid.x) >= size.x || int(gid.y) >= size.y) {
        return;
    }
    int ring = max(int(p.speck.y + 0.5), 1);
    bool clear = true;
    for (int dy = -ring; dy <= ring && clear; ++dy) {
        int step = (abs(dy) == ring) ? 1 : 2 * ring;
        for (int dx = -ring; dx <= ring; dx += step) {
            int2 at = int2(gid) + int2(dx, dy);
            if (at.x < 0 || at.y < 0 || at.x >= size.x || at.y >= size.y
                || cover.read(uint2(at)).r > 0.5) {
                clear = false;
                break;
            }
        }
    }
    enclosed.write(float4(clear ? 1.0 : 0.0), gid);
}
// Step 3: a cell is dropped (1) when it lies inside some enclosed window,
// that is within speck.y - 1 cells of a cell whose ring is clear.
kernel void k_speck_drop(texture2d<float, access::read> enclosed [[texture(0)]],
                         texture2d<float, access::write> dropped [[texture(1)]],
                         constant KeyParams& p [[buffer(0)]],
                         uint2 gid [[thread_position_in_grid]]) {
    int2 size = int2(enclosed.get_width(), enclosed.get_height());
    if (int(gid.x) >= size.x || int(gid.y) >= size.y) {
        return;
    }
    int reach = max(int(p.speck.y + 0.5), 1) - 1;
    bool drop = false;
    for (int dy = -reach; dy <= reach && !drop; ++dy) {
        for (int dx = -reach; dx <= reach; ++dx) {
            int2 at = int2(gid) + int2(dx, dy);
            if (at.x >= 0 && at.y >= 0 && at.x < size.x && at.y < size.y
                && enclosed.read(uint2(at)).r > 0.5) {
                drop = true;
                break;
            }
        }
    }
    dropped.write(float4(drop ? 1.0 : 0.0), gid);
}
// The spill zone (scene_geometry::ChromaKeySpillZone) between the passes, one
// thread per cell of edge_despill.y x edge_despill.y keyed texels. Step 1: a
// cell's mean alpha over its texels in the frame.
kernel void k_spill_cover(texture2d<float, access::read> reduced [[texture(0)]],
                          texture2d<float, access::write> cells [[texture(1)]],
                          constant KeyParams& p [[buffer(0)]],
                          uint2 gid [[thread_position_in_grid]]) {
    if (gid.x >= cells.get_width() || gid.y >= cells.get_height()) {
        return;
    }
    int cell = max(int(p.edge_despill.y + 0.5), 1);
    int2 size = int2(reduced.get_width(), reduced.get_height());
    int2 origin = int2(gid) * cell;
    float sum = 0.0;
    float count = 0.0;
    for (int j = 0; j < cell && origin.y + j < size.y; ++j) {
        for (int i = 0; i < cell && origin.x + i < size.x; ++i) {
            sum += reduced.read(uint2(origin + int2(i, j))).a;
            count += 1.0;
        }
    }
    cells.write(float4(count > 0.0 ? sum / count : 1.0), gid);
}
// Step 2: the cell means over [1 2 1]^2 / 16, cells past the grid repeating
// the edge.
kernel void k_spill_blur(texture2d<float, access::read> means [[texture(0)]],
                         texture2d<float, access::write> smoothed [[texture(1)]],
                         constant KeyParams& p [[buffer(0)]],
                         uint2 gid [[thread_position_in_grid]]) {
    int2 size = int2(means.get_width(), means.get_height());
    if (int(gid.x) >= size.x || int(gid.y) >= size.y) {
        return;
    }
    float sum = 0.0;
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            int2 at = clamp(int2(gid) + int2(dx, dy), int2(0), size - 1);
            sum += float((2 - abs(dx)) * (2 - abs(dy))) * means.read(uint2(at)).r;
        }
    }
    smoothed.write(float4(sum / 16.0), gid);
}
// Guided luma matte refinement (scene_geometry::ChromaKeyMatte) between the
// two passes, one thread per cell of matte.x x matte.x keyed texels.
// Step 1: cell means of unkeyed luma I and speck-cleaned alpha p.
// The cell's mean colour (the keyer's CbCr, /255) for the temporal average
// is each keyed texel's mean over its block of camera texels, averaged.
kernel void k_matte_cover(texture2d<float, access::read> guide [[texture(0)]],
                          texture2d<float, access::read> reduced [[texture(1)]],
                          texture2d<float, access::read> specks [[texture(2)]],
                          texture2d<float, access::write> cells [[texture(3)]],
                          texture2d<float, access::read> cam [[texture(4)]],
                          texture2d<float, access::write> colour [[texture(5)]],
                          constant KeyParams& p [[buffer(0)]],
                          uint2 gid [[thread_position_in_grid]]) {
    if (gid.x >= cells.get_width() || gid.y >= cells.get_height()) {
        return;
    }
    int cell = max(int(p.matte.x + 0.5), 1);
    uint speck_cell = uint(max(int(p.speck.x + 0.5), 1));
    int2 size = int2(reduced.get_width(), reduced.get_height());
    int2 origin = int2(gid) * cell;
    int block = max(int(p.chroma_key2.w + 0.5), 1);
    int2 cam_size = int2(cam.get_width(), cam.get_height());
    float sum_i = 0.0;
    float sum_p = 0.0;
    float2 sum_c = float2(0.0);
    float count = 0.0;
    for (int j = 0; j < cell && origin.y + j < size.y; ++j) {
        for (int i = 0; i < cell && origin.x + i < size.x; ++i) {
            uint2 pos = uint2(origin + int2(i, j));
            sum_i += guide.read(pos).r;
            bool dropped = specks.read(pos / speck_cell).r > 0.5;
            sum_p += dropped ? 0.0 : reduced.read(pos).a;
            int2 cam_origin = int2(pos) * block;
            float2 texel_c = float2(0.0);
            float texel_count = 0.0;
            for (int v = 0; v < block && cam_origin.y + v < cam_size.y; ++v) {
                for (int u = 0; u < block && cam_origin.x + u < cam_size.x; ++u) {
                    float3 rgb = round(cam.read(uint2(cam_origin + int2(u, v))).rgb * 255.0);
                    texel_c += float2(dot(rgb, float3(-43.0, -85.0, 128.0)),
                                      dot(rgb, float3(128.0, -107.0, -21.0))) / (256.0 * 255.0);
                    texel_count += 1.0;
                }
            }
            sum_c += texel_c / max(texel_count, 1.0);
            count += 1.0;
        }
    }
    float inv = count > 0.0 ? (1.0 / count) : 0.0;
    cells.write(float4(sum_i * inv, sum_p * inv, 0.0, 0.0), gid);
    colour.write(float4(sum_c * inv, 0.0, 0.0), gid);
}
// Step 1b: the motion-gated temporal average (scene_geometry's
// ChromaKeyMatte::find_after). Where the guide luma of the cell's 3x3 cells
// held still since the previous frame, the cell's alpha is blended with its
// previous blended alpha; the newest frame weighs at least matte_temporal.x.
// The output is the next frame's history.
kernel void k_matte_temporal(texture2d<float, access::read> cells [[texture(0)]],
                             texture2d<float, access::read> history [[texture(1)]],
                             texture2d<float, access::write> blended [[texture(2)]],
                             texture2d<float, access::read> colour [[texture(3)]],
                             texture2d<float, access::read> colour_history [[texture(4)]],
                             constant KeyParams& p [[buffer(0)]],
                             uint2 gid [[thread_position_in_grid]]) {
    int2 size = int2(cells.get_width(), cells.get_height());
    if (int(gid.x) >= size.x || int(gid.y) >= size.y) {
        return;
    }
    float2 now = cells.read(gid).rg;
    if (p.matte_temporal.w < 0.5) {
        blended.write(float4(now, 0.0, 0.0), gid);
        return;
    }
    float luma_motion = 0.0;
    float colour_motion = 0.0;
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            uint2 at = uint2(clamp(int2(gid) + int2(dx, dy), int2(0), size - 1));
            luma_motion = max(luma_motion, abs(cells.read(at).r - history.read(at).r));
            float2 moved = abs(colour.read(at).rg - colour_history.read(at).rg);
            colour_motion = max(colour_motion, max(moved.x, moved.y));
        }
    }
    float s = clamp(max((luma_motion - p.matte_temporal.y)
                            / (p.matte_temporal.z - p.matte_temporal.y),
                        (colour_motion - p.matte_motion.x) / (p.matte_motion.y - p.matte_motion.x)),
                    0.0, 1.0);
    float keep = p.matte_temporal.x;
    float weight = keep + (1.0 - keep) * (s * s * (3.0 - 2.0 * s));
    float alpha = history.read(gid).g * (1.0 - weight) + now.y * weight;
    blended.write(float4(now.x, alpha, 0.0, 0.0), gid);
}
// Step 2: local linear coefficients (a, b) over the (2*R + 1)^2 cell window.
kernel void k_matte_ab(texture2d<float, access::read> cells [[texture(0)]],
                       texture2d<float, access::write> ab [[texture(1)]],
                       constant KeyParams& p [[buffer(0)]],
                       uint2 gid [[thread_position_in_grid]]) {
    int2 size = int2(cells.get_width(), cells.get_height());
    if (int(gid.x) >= size.x || int(gid.y) >= size.y) {
        return;
    }
    int radius = max(int(p.matte.y + 0.5), 1);
    float sum_i = 0.0;
    float sum_p = 0.0;
    float sum_ii = 0.0;
    float sum_ip = 0.0;
    for (int dy = -radius; dy <= radius; ++dy) {
        for (int dx = -radius; dx <= radius; ++dx) {
            int2 at = clamp(int2(gid) + int2(dx, dy), int2(0), size - 1);
            float2 ip = cells.read(uint2(at)).rg;
            sum_i += ip.x;
            sum_p += ip.y;
            sum_ii += ip.x * ip.x;
            sum_ip += ip.x * ip.y;
        }
    }
    float inv = 1.0 / float((2 * radius + 1) * (2 * radius + 1));
    float mean_i = sum_i * inv;
    float mean_p = sum_p * inv;
    float var_i = max(sum_ii * inv - mean_i * mean_i, 0.0);
    float cov_ip = sum_ip * inv - mean_i * mean_p;
    float a = cov_ip / (var_i + p.matte.z);
    float b = mean_p - a * mean_i;
    ab.write(float4(a, b, 0.0, 0.0), gid);
}
// Step 3: box-averaged (mean_a, mean_b) over the (2*R + 1)^2 cell window.
kernel void k_matte_blur(texture2d<float, access::read> ab [[texture(0)]],
                         texture2d<float, access::write> smoothed [[texture(1)]],
                         constant KeyParams& p [[buffer(0)]],
                         uint2 gid [[thread_position_in_grid]]) {
    int2 size = int2(ab.get_width(), ab.get_height());
    if (int(gid.x) >= size.x || int(gid.y) >= size.y) {
        return;
    }
    int radius = max(int(p.matte.y + 0.5), 1);
    float2 sum = float2(0.0);
    for (int dy = -radius; dy <= radius; ++dy) {
        for (int dx = -radius; dx <= radius; ++dx) {
            int2 at = clamp(int2(gid) + int2(dx, dy), int2(0), size - 1);
            sum += ab.read(uint2(at)).rg;
        }
    }
    float inv = 1.0 / float((2 * radius + 1) * (2 * radius + 1));
    smoothed.write(float4(sum * inv, 0.0, 0.0), gid);
}
// Plan 233 pass 2: the colour treatment on each keyed texel's average
// colour, as one bilinear tap of the camera got it before: guided matte
// refinement (when matte.x > 0), kept-neighbour colour recovery for
// noise-eaten edge texels, despill, then the camera look. The despill
// (scene_geometry::chroma_key_edge_despill_rgb) is the larger of Spill
// removal (the key channel toward the other two's max) and the edge despill
// (toward max(other, (red + other) / 2), by the texel's proximity to the
// keyed-out area: the smoothed spill cells read bilinearly at the texel's
// centre, gained). A texel in a dropped speck cell (k_speck_drop) is keyed
// out. Premultiplied in and out.
fragment float4 f_key_finish(VOut in [[stage_in]],
                             texture2d<float> keyed [[texture(0)]],
                             texture2d<float> specks [[texture(1)]],
                             texture2d<float> spill [[texture(2)]],
                             texture2d<float> guide [[texture(3)]],
                             texture2d<float> matte [[texture(4)]],
                             constant KeyParams& p [[buffer(0)]]) {
    uint2 pos = uint2(in.pos.xy);
    uint speck_cell = uint(max(int(p.speck.x + 0.5), 1));
    if (specks.read(pos / speck_cell).r > 0.5) {
        return float4(0.0);
    }
    float4 texel = keyed.read(pos);
    float alpha = texel.a;
    if (p.matte.x > 0.5) {
        float2 uv = (float2(pos) + 0.5) / float2(keyed.get_width(), keyed.get_height());
        float4 kept = p.chroma_key_edges;
        if (uv.x < kept.x || uv.x > kept.z || uv.y < kept.y || uv.y > kept.w) {
            return float4(0.0);
        }
        float matte_cell = max(floor(p.matte.x + 0.5), 1.0);
        float2 mcells = float2(matte.get_width(), matte.get_height());
        float2 mat = clamp((floor(in.pos.xy) + 0.5) / matte_cell - 0.5, float2(0.0), mcells - 1.0);
        uint2 mfirst = uint2(floor(mat));
        uint2 msecond = min(mfirst + 1, uint2(mcells) - 1);
        float2 mw = mat - float2(mfirst);
        float2 mtop = mix(matte.read(mfirst).rg, matte.read(uint2(msecond.x, mfirst.y)).rg, mw.x);
        float2 mbot = mix(matte.read(uint2(mfirst.x, msecond.y)).rg, matte.read(msecond).rg, mw.x);
        float2 ab = mix(mtop, mbot, mw.y);
        float luma = guide.read(pos).r;
        // Clip black / clip white (scene_geometry::chroma_key_matte_clip).
        alpha = clamp((ab.x * luma + ab.y - p.matte.w) / (1.0 - 2.0 * p.matte.w), 0.0, 1.0);
    }
    if (alpha <= 0.0) {
        return float4(0.0);
    }
    float3 color;
    if (texel.a > 1e-4) {
        color = texel.rgb / texel.a;
    } else {
        int radius = max(int(p.matte.y + 0.5), 1);
        int step = max(int(p.matte.x + 0.5), 1);
        int2 ksize = int2(keyed.get_width(), keyed.get_height());
        float4 nbr = float4(0.0);
        for (int dy = -radius; dy <= radius; ++dy) {
            for (int dx = -radius; dx <= radius; ++dx) {
                int2 at = clamp(int2(pos) + int2(dx, dy) * step, int2(0), ksize - 1);
                uint2 uat = uint2(at);
                if (specks.read(uat / speck_cell).r > 0.5) {
                    continue;
                }
                nbr += keyed.read(uat);
            }
        }
        if (nbr.a <= 1e-4) {
            return float4(0.0);
        }
        color = nbr.rgb / nbr.a;
    }
    float spill_cell = max(floor(p.edge_despill.y + 0.5), 1.0);
    float2 cells = float2(spill.get_width(), spill.get_height());
    float2 at = clamp((floor(in.pos.xy) + 0.5) / spill_cell - 0.5, float2(0.0), cells - 1.0);
    uint2 first = uint2(floor(at));
    uint2 second = min(first + 1, uint2(cells) - 1);
    float2 w = at - float2(first);
    float top = mix(spill.read(first).r, spill.read(uint2(second.x, first.y)).r, w.x);
    float bottom = mix(spill.read(uint2(first.x, second.y)).r, spill.read(second).r, w.x);
    float proximity = clamp((1.0 - mix(top, bottom, w.y)) * p.edge_despill.x, 0.0, 1.0);
    bool blue = p.chroma_key2.z > 0.5;
    float key = blue ? color.b : color.g;
    float other = blue ? color.g : color.b;
    float floor_limit = max(color.r, other);
    float floor_cut = (key > floor_limit) ? max(p.chroma_key2.y, 0.0) * (key - floor_limit) : 0.0;
    float edge_limit = max(other, (color.r + other) * 0.5);
    float edge_cut = (key > edge_limit) ? proximity * (key - edge_limit) : 0.0;
    key -= max(floor_cut, edge_cut);
    if (blue) {
        color.b = key;
    } else {
        color.g = key;
    }
    if (p.camera_look.w > 0.5) {
        float y = dot(color, float3(0.2126, 0.7152, 0.0722));
        color = clamp(y + p.camera_look.x
            + (p.camera_look.y - 1.0) * (y - 0.5)
            + p.camera_look.z * (color - y), 0.0, 1.0);
    }
    return float4(color * alpha, alpha);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct FragParams {
    crop: [f32; 4],
    mirror: f32,
    circle: f32,
    /// Destination quad aspect (width/height in pixels); lets the shader inscribe a true
    /// circle in a non-square quad rather than stretching it into an ellipse.
    aspect: f32,
    /// Rounded-rect corner radius in shorter-side-half units (2 * pct / 100);
    /// 0 disables the rounded mask.
    radius: f32,
    /// (opacity, crop_clamp, premultiplied, reserved); see the MSL comment.
    /// The float4 keeps the struct layout 16-byte aligned on both sides.
    layer: [f32; 4],
    camera_look: [f32; 4],
}

/// Plan 233: the key pass's parameters; see the MSL `KeyParams` comment.
#[repr(C)]
#[derive(Clone, Copy)]
struct KeyParams {
    /// (enabled, key_dir_cb, key_dir_cr, max_angle_rad).
    chroma_key: [f32; 4],
    /// (band_rad, spill, spill_is_blue, block).
    chroma_key2: [f32; 4],
    /// Plan 227: (min, per_luma, max, ramp_ratio) of the saturation floor.
    chroma_key_floor: [f32; 4],
    /// Plan 227 B: the kept box in source uv (u_min, v_min, u_max, v_max).
    chroma_key_edges: [f32; 4],
    /// Plan 229: (tap_offset_texels, side_tap_weight, reserved, reserved).
    chroma_key_neighbourhood: [f32; 4],
    /// Brightness, contrast, saturation, enabled.
    camera_look: [f32; 4],
    /// Despill near the edge: (proximity_gain, spill cell in keyed texels,
    /// reserved, reserved).
    edge_despill: [f32; 4],
    /// The speck cleanup: (cell in keyed texels, ring in cells, kept_alpha,
    /// reserved).
    speck: [f32; 4],
    /// Guided luma matte refinement: (cell in keyed texels or 0 when skipped,
    /// radius in cells, epsilon, clip black).
    matte: [f32; 4],
    /// The matte's temporal average: (keep, luma motion low and high over
    /// the cell, history valid).
    matte_temporal: [f32; 4],
    /// (colour motion low, high, reserved, reserved).
    matte_motion: [f32; 4],
}

/// Per-quad chroma key in shader units, converted once from
/// `scene_geometry::ChromaKeySpec` at the compositor bridge (the spec stays
/// the single source; this is just its f32 projection). Angle model: the key
/// is a unit CbCr DIRECTION plus a max angle and ramp band in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuChromaKey {
    pub key_dir_cb: f32,
    pub key_dir_cr: f32,
    pub max_angle_rad: f32,
    pub band_rad: f32,
    pub spill: f32,
    pub spill_is_blue: bool,
    /// Hide edges (plan 227 B): the kept box in source uv `[u_min, v_min,
    /// u_max, v_max]`; `[0, 0, 1, 1]` keeps the whole frame.
    pub kept_uv: [f32; 4],
}

/// Mirrors scene_geometry::CHROMA_KEY_SATURATION_FLOOR_PARAMS (min, per_luma,
/// max, ramp_ratio) — if these drift the CPU and GPU keyers disagree about
/// which greys survive. This file also builds into the preview helper, which
/// has no scene_geometry, so the constants are mirrored and a compositor test
/// pins them equal.
pub(crate) const CHROMA_KEY_SATURATION_FLOOR_PARAMS: [f32; 4] = [5.0, 0.15, 14.0, 6.0 / 14.0];

/// The kept box of a key with no Hide edges.
pub const CHROMA_KEY_KEEP_ALL_UV: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// Mirrors scene_geometry's CHROMA_KEY_NEIGHBOURHOOD_TAP_OFFSET and
/// CHROMA_KEY_NEIGHBOURHOOD_SIDE_TAP_WEIGHT (plan 229) as
/// `(tap_offset_texels, side_tap_weight, reserved, reserved)`: mirrored for
/// the same reason as the floor, and pinned equal by the same compositor
/// test.
pub(crate) const CHROMA_KEY_NEIGHBOURHOOD_PARAMS: [f32; 4] = [1.2, 5.0 / 16.0, 0.0, 0.0];

impl GpuChromaKey {
    /// The key pass's parameters for a camera keyed at a `block` × `block`
    /// reduction (plan 233) with speck cells of `speck_cell` and spill cells
    /// of `spill_cell` keyed texels, with the camera look the pass applies
    /// after the despill.
    fn key_params(
        &self,
        block: u32,
        speck_cell: usize,
        spill_cell: usize,
        matte_cell: usize,
        camera_look: Option<[f32; 3]>,
    ) -> KeyParams {
        KeyParams {
            chroma_key: [1.0, self.key_dir_cb, self.key_dir_cr, self.max_angle_rad],
            chroma_key2: [
                self.band_rad,
                self.spill,
                if self.spill_is_blue { 1.0 } else { 0.0 },
                block as f32,
            ],
            chroma_key_floor: CHROMA_KEY_SATURATION_FLOOR_PARAMS,
            chroma_key_edges: self.kept_uv,
            chroma_key_neighbourhood: CHROMA_KEY_NEIGHBOURHOOD_PARAMS,
            camera_look: camera_look_params(camera_look),
            edge_despill: [CHROMA_KEY_EDGE_DESPILL_GAIN, spill_cell as f32, 0.0, 0.0],
            speck: [
                speck_cell as f32,
                CHROMA_KEY_SPECK_PARAMS[0],
                CHROMA_KEY_SPECK_PARAMS[1],
                0.0,
            ],
            matte: [
                matte_cell as f32,
                CHROMA_KEY_MATTE_PARAMS[0],
                CHROMA_KEY_MATTE_PARAMS[1],
                CHROMA_KEY_MATTE_CLIP,
            ],
            // History valid is set by the caller that knows the slot.
            matte_temporal: [
                CHROMA_KEY_MATTE_TEMPORAL_PARAMS[0],
                CHROMA_KEY_MATTE_TEMPORAL_PARAMS[1] / matte_cell.max(1) as f32,
                CHROMA_KEY_MATTE_TEMPORAL_PARAMS[2] / matte_cell.max(1) as f32,
                0.0,
            ],
            matte_motion: [
                CHROMA_KEY_MATTE_MOTION_CHROMA[0],
                CHROMA_KEY_MATTE_MOTION_CHROMA[1],
                0.0,
                0.0,
            ],
        }
    }
}

/// Mirrors scene_geometry's CHROMA_KEY_MATTE_RADIUS and
/// CHROMA_KEY_MATTE_EPSILON as `(radius_cells, epsilon)`. Pinned equal by the
/// compositor test.
pub(crate) const CHROMA_KEY_MATTE_PARAMS: [f32; 2] = [3.0, 2.0e-3];

/// Mirrors scene_geometry's CHROMA_KEY_MATTE_CLIP (the refined matte's clip
/// black; clip white is `1 - ` it). Pinned equal by the compositor test.
pub(crate) const CHROMA_KEY_MATTE_CLIP: f32 = 0.2;

/// Mirrors scene_geometry's CHROMA_KEY_MATTE_TEMPORAL_KEEP and
/// CHROMA_KEY_MATTE_MOTION_LUMA as `(keep, luma motion low, luma motion
/// high)` for a 1-texel cell. Pinned equal by the compositor test.
pub(crate) const CHROMA_KEY_MATTE_TEMPORAL_PARAMS: [f32; 3] = [0.35, 0.02, 0.06];

/// Mirrors scene_geometry's CHROMA_KEY_MATTE_MOTION_CHROMA (15 and 30 CbCr
/// units, /255). Pinned equal by the compositor test.
pub(crate) const CHROMA_KEY_MATTE_MOTION_CHROMA: [f32; 2] = [15.0 / 255.0, 30.0 / 255.0];

/// Mirrors `scene_geometry::chroma_key_matte_cell`: the guided matte cell in
/// keyed texels (`1/1080` of the camera's short side over the block), or `0`
/// when skipped on deeply reduced slots and tiny fixtures. Pinned equal by the
/// compositor test.
pub(crate) fn gpu_chroma_key_matte_cell(
    source_width: usize,
    source_height: usize,
    block: usize,
) -> usize {
    let raw = source_width.min(source_height) as f64 * (1.0 / 1080.0) / block.max(1) as f64;
    if raw < 0.6 { 0 } else { raw.round() as usize }
}

/// Mirrors scene_geometry's CHROMA_KEY_EDGE_DESPILL_PROXIMITY_GAIN: mirrored
/// for the same reason as the floor, and pinned equal by the same compositor
/// test.
pub(crate) const CHROMA_KEY_EDGE_DESPILL_GAIN: f32 = 6.0;

/// Mirrors `scene_geometry::chroma_key_spill_cell`: the spill zone's cell in
/// keyed texels, 1/72 of the camera's short side over the block, rounded, at
/// least 1. Pinned equal by the same compositor test.
pub(crate) fn gpu_chroma_key_spill_cell(
    source_width: usize,
    source_height: usize,
    block: usize,
) -> usize {
    let camera_texels = source_width.min(source_height) as f64 * (1.0 / 72.0);
    ((camera_texels / block.max(1) as f64).round() as usize).max(1)
}

/// Mirrors scene_geometry's CHROMA_KEY_SPECK_RING and
/// CHROMA_KEY_SPECK_KEPT_ALPHA as `(ring_cells, kept_alpha)`: mirrored for the
/// same reason as the floor, and pinned equal by the same compositor test.
pub(crate) const CHROMA_KEY_SPECK_PARAMS: [f32; 2] = [3.0, 1.0 / 32.0];

/// Mirrors `scene_geometry::chroma_key_speck_cell`: the speck cleanup's cell
/// in keyed texels, 1/540 of the camera's short side over the block, rounded,
/// at least 1. Pinned equal by the same compositor test.
pub(crate) fn gpu_chroma_key_speck_cell(
    source_width: usize,
    source_height: usize,
    block: usize,
) -> usize {
    let camera_texels = source_width.min(source_height) as f64 / 540.0;
    ((camera_texels / block.max(1) as f64).round() as usize).max(1)
}

/// The shaders' camera look: brightness, contrast, saturation, enabled.
fn camera_look_params(camera_look: Option<[f32; 3]>) -> [f32; 4] {
    camera_look.map_or([0.0, 1.0, 1.0, 0.0], |[b, c, s]| [b, c, s, 1.0])
}

/// Mirrors `scene_geometry::chroma_key_reduction_level` (plan 233): how many
/// halvings a keyed camera takes before it is drawn, `floor(log2(camera px
/// per drawn px))` on the axis with the smaller ratio, never below 0. This
/// file also builds into the preview helper, which has no scene_geometry, so
/// the rule is mirrored and a compositor test pins the two equal.
pub(crate) fn gpu_chroma_key_reduction_level(
    source_width: f64,
    source_height: f64,
    drawn_width: f64,
    drawn_height: f64,
) -> u32 {
    if !(source_width > 0.0 && source_height > 0.0 && drawn_width > 0.0 && drawn_height > 0.0) {
        return 0;
    }
    let ratio = (source_width / drawn_width).min(source_height / drawn_height);
    if ratio.is_nan() || ratio < 2.0 {
        return 0;
    }
    // Mirrors scene_geometry::CHROMA_KEY_REDUCTION_LEVEL_MAX: a 32 × 32 block
    // plus its apron is what one pass 1 thread's window holds.
    (ratio.log2().floor() as u32).min(5)
}

/// Three cameras besides the one drawn: the pool's four.
const MAX_PARKED_KEYED_CAMERAS: usize = 3;
const PARKED_KEY_HISTORY_MAX_AGE: std::time::Duration = std::time::Duration::from_millis(500);

/// The level a keyed quad is keyed at: its crop in texels against its box in
/// output pixels (the same measure as `gpu_draw_is_scaled`).
fn keyed_camera_level(source: &GpuSource<'_>, out_width: usize, out_height: usize) -> u32 {
    let crop_width =
        source.width as f64 * (1.0 - f64::from(source.crop[0]) - f64::from(source.crop[2]));
    let crop_height =
        source.height as f64 * (1.0 - f64::from(source.crop[1]) - f64::from(source.crop[3]));
    let dest_width = f64::from(source.dest[2]) * out_width as f64;
    let dest_height = f64::from(source.dest[3]) * out_height as f64;
    gpu_chroma_key_reduction_level(crop_width, crop_height, dest_width, dest_height)
}

/// One source layer to composite: BGRA8 pixels at `width`×`height`, drawn into the
/// destination rectangle `dest` = (x, y, w, h) in normalized [0,1] coordinates with the
/// origin at the top-left (the convention the scene model uses).
#[derive(Clone, Copy)]
pub struct GpuSource<'a> {
    pub kind: GpuSourceKind,
    pub bgra: &'a [u8],
    /// Stable identity for immutable pixels. For capture sources this is the
    /// process-unique frame-storage identity, allowing a held frame to reuse its
    /// completed CoreVideo/IOSurface import without confusing reset sequences or
    /// recycled backing addresses.
    pub content_key: Option<GpuSourceContentKey>,
    /// Zero-copy capture-source surface. When present (and `VIDEORC_ZEROCOPY_SOURCES` is on) the
    /// compositor imports it as a Metal texture instead of uploading `bgra` via `replaceRegion`.
    /// The caller keeps the backing surface retained for the duration of the compose.
    pub iosurface: Option<&'a IOSurfaceRef>,
    /// Zero-copy capture-source pixel buffer. Camera frames prefer this path because
    /// AVFoundation owns the CoreVideo buffer even when no global IOSurface id is available.
    pub pixel_buffer: Option<&'a CVPixelBuffer>,
    pub width: usize,
    pub height: usize,
    /// Destination rect (x, y, w, h) in normalized [0,1] coords, top-left origin.
    pub dest: [f32; 4],
    /// Crop fractions trimmed off each edge of the source (left, top, right, bottom).
    pub crop: [f32; 4],
    /// Mirror the source horizontally (camera selfie view).
    pub mirror: bool,
    /// Hard-edge mask over the destination rect. Circle inscribes a true circle of
    /// diameter `min(width, height)`, centered; Rounded clips the corners with a
    /// radius of `radius_pct`% of the shorter side. Every render path (CPU, Metal,
    /// FFmpeg) derives its geometry from the same rule.
    pub mask: SourceMask,
    /// Source-over blend this quad using its straight (non-premultiplied) alpha —
    /// required for the caption/comment overlay bitmaps, whose transparent pixels
    /// must show the frame beneath instead of writing opaque black. Capture
    /// sources keep the default opaque overwrite: their alpha channels are not
    /// trustworthy (screen frames can arrive with alpha 0).
    pub blend: bool,
    /// Chroma key (camera green screen). The key pass keys the camera per
    /// texel into a premultiplied texture at the level just above its drawn
    /// size (plan 233), and the quad draws that with one bilinear tap. The
    /// caller must also set `blend` or the computed alpha is ignored.
    pub chroma_key: Option<GpuChromaKey>,
    /// Brightness, contrast and saturation in gamma-encoded RGB.
    pub camera_look: Option<[f32; 3]>,
    /// A turned quad (plan 168 S-B2, the Buddy sprite): the source's corners
    /// in normalized [0,1] canvas coords, top-left origin, in the order
    /// top-left, top-right, bottom-left, bottom-right of the (cropped)
    /// source. `None` draws the axis-aligned `dest` rect.
    pub corners: Option<[[f32; 2]; 4]>,
    /// Which sampler this quad reads with.
    pub sampler: GpuSourceSampler,
    /// Multiplies the quad's alpha (needs `blend`); 1 for everything but
    /// the Buddy sprite.
    pub opacity: f32,
    /// A texture this compositor's device already rendered (plan 190: the
    /// live background frame). Drawn as it is: no import, no upload and no
    /// cache slot; `bgra` is ignored.
    pub texture: Option<&'a MetalTexture>,
}

/// The sampler a quad reads with (plan 168 D7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuSourceSampler {
    /// The compositor's scene sampler: nearest on recording compositors (exact
    /// crop edges at 1:1; a scaled draw reads linear, plan 200 D3), linear on
    /// preview compositors.
    Scene,
    /// Always linear: the Buddy sprite, which is scaled, turned and squashed.
    Linear,
}

/// How far a quad's drawn size may differ from its source crop and still
/// count as a 1:1 draw (plan 200 D3): 0.5% absorbs rounding of a fitted rect.
pub(crate) const SCALED_DRAW_TOLERANCE: f64 = 0.005;

/// Plan 200 D3: does this draw resample its source? Compares the source crop
/// in pixels with the destination rect in output pixels, per axis. A 1:1 draw
/// (a 1080p screen on a 1080p canvas, an overlay bitmap rendered at its rect)
/// is not scaled; a camera minified into a bubble or a 1080p camera upscaled
/// onto a 4K canvas is.
pub(crate) fn gpu_draw_is_scaled(
    source_width: usize,
    source_height: usize,
    crop: [f32; 4],
    dest: [f32; 4],
    out_width: usize,
    out_height: usize,
) -> bool {
    let crop_width = source_width as f64 * (1.0 - f64::from(crop[0]) - f64::from(crop[2]));
    let crop_height = source_height as f64 * (1.0 - f64::from(crop[1]) - f64::from(crop[3]));
    let dest_width = f64::from(dest[2]) * out_width as f64;
    let dest_height = f64::from(dest[3]) * out_height as f64;
    if crop_width <= 0.0 || crop_height <= 0.0 || dest_width <= 0.0 || dest_height <= 0.0 {
        return false;
    }
    (dest_width / crop_width - 1.0).abs() > SCALED_DRAW_TOLERANCE
        || (dest_height / crop_height - 1.0).abs() > SCALED_DRAW_TOLERANCE
}

/// The sampler a quad actually reads with (plan 200 D3). Recording, stream
/// and ISO compositors keep the nearest scene sampler for 1:1 draws, so a
/// 1:1 screen stays pixel-exact, and read scaled draws with the linear
/// sampler: a nearest minification shimmers on fine detail and a nearest
/// upscale is blocky. Preview compositors are linear already.
fn effective_quad_sampler(
    source: &GpuSource<'_>,
    smooth_scaling: bool,
    out_width: usize,
    out_height: usize,
) -> GpuSourceSampler {
    if source.sampler == GpuSourceSampler::Scene
        && !smooth_scaling
        && gpu_draw_is_scaled(
            source.width,
            source.height,
            source.crop,
            source.dest,
            out_width,
            out_height,
        )
    {
        GpuSourceSampler::Linear
    } else {
        source.sampler
    }
}

/// Content namespaces whose texture lives in a key-addressed slot rather than
/// the per-index cache (plan 168 D8): a layer whose index shifts (a caption
/// appearing below it) never re-uploads.
/// Namespace 7 is the Buddy sprite atlas (`buddy_sprite::BUDDY_SPRITE_METAL_NAMESPACE`),
/// one slot whatever its key's `variant`. Namespace 9 is the banners (plan
/// 186 S3, `banner_prepare::BANNER_METAL_NAMESPACE`): one slot per `variant`
/// (the banner's slot id), at most `BANNER_KEYED_TEXTURE_SLOTS` of them, the
/// least recently drawn evicted first. The compositor asserts both at compile
/// time.
pub const KEYED_TEXTURE_NAMESPACES: [u64; 2] = [7, 9];
/// The banners showing at once (D7) plus the Point mark's two (plan 274:
/// the ring or the highlight's box, and the highlight's dim), so none of
/// them ever evicts another.
pub const BANNER_KEYED_TEXTURE_SLOTS: usize = 6;

/// Which key-addressed slot a source draws from: `(namespace, slot)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyedSlotId {
    namespace: u64,
    slot: u64,
}

/// How many slots a keyed namespace may hold.
fn keyed_slot_capacity(namespace: u64) -> usize {
    if namespace == KEYED_TEXTURE_NAMESPACES[1] {
        BANNER_KEYED_TEXTURE_SLOTS
    } else {
        1
    }
}

fn keyed_slot_id(source: &GpuSource<'_>) -> Option<KeyedSlotId> {
    let key = source.content_key?;
    if !KEYED_TEXTURE_NAMESPACES.contains(&key.namespace) {
        return None;
    }
    // A one-slot namespace ignores the variant: the Buddy keeps its slot.
    let slot = if keyed_slot_capacity(key.namespace) > 1 {
        key.variant
    } else {
        0
    };
    Some(KeyedSlotId {
        namespace: key.namespace,
        slot,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuSourceContentKey {
    pub namespace: u64,
    pub revision: u64,
    pub variant: u64,
}

impl SourceMask {
    pub fn circle_flag(self) -> f32 {
        if matches!(self, SourceMask::Circle) {
            1.0
        } else {
            0.0
        }
    }

    /// Corner radius in shorter-side-half units for the shader (2 * pct / 100).
    pub fn shader_radius(self) -> f32 {
        match self {
            SourceMask::Rounded { radius_pct } => (radius_pct.min(50) as f32) * 2.0 / 100.0,
            _ => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuSourceKind {
    Camera,
    Screen,
    Window,
    Image,
    TestPattern,
}

impl GpuSourceKind {
    fn is_capture(self) -> bool {
        matches!(self, Self::Camera | Self::Screen | Self::Window)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MetalSourceImportStats {
    pub iosurface_frames: u64,
    pub cvpixelbuffer_frames: u64,
    pub byte_upload_frames: u64,
    pub immutable_texture_uploads: u64,
    pub immutable_texture_reuses: u64,
    pub capture_texture_reuses: u64,
    pub camera_capture_texture_reuses: u64,
    pub screen_capture_texture_reuses: u64,
    pub texture_cache_flushes: u64,
    pub import_failures: u64,
    pub camera_iosurface_frames: u64,
    pub camera_cvpixelbuffer_frames: u64,
    pub camera_byte_upload_frames: u64,
    pub camera_import_failures: u64,
    pub screen_iosurface_frames: u64,
    pub screen_cvpixelbuffer_frames: u64,
    pub screen_byte_upload_frames: u64,
    pub screen_import_failures: u64,
    pub import_time_ms: f64,
}

impl MetalSourceImportStats {
    pub fn merge(&mut self, other: Self) {
        self.iosurface_frames = self.iosurface_frames.saturating_add(other.iosurface_frames);
        self.cvpixelbuffer_frames = self
            .cvpixelbuffer_frames
            .saturating_add(other.cvpixelbuffer_frames);
        self.byte_upload_frames = self
            .byte_upload_frames
            .saturating_add(other.byte_upload_frames);
        self.immutable_texture_uploads = self
            .immutable_texture_uploads
            .saturating_add(other.immutable_texture_uploads);
        self.immutable_texture_reuses = self
            .immutable_texture_reuses
            .saturating_add(other.immutable_texture_reuses);
        self.capture_texture_reuses = self
            .capture_texture_reuses
            .saturating_add(other.capture_texture_reuses);
        self.camera_capture_texture_reuses = self
            .camera_capture_texture_reuses
            .saturating_add(other.camera_capture_texture_reuses);
        self.screen_capture_texture_reuses = self
            .screen_capture_texture_reuses
            .saturating_add(other.screen_capture_texture_reuses);
        self.texture_cache_flushes = self
            .texture_cache_flushes
            .saturating_add(other.texture_cache_flushes);
        self.import_failures = self.import_failures.saturating_add(other.import_failures);
        self.camera_iosurface_frames = self
            .camera_iosurface_frames
            .saturating_add(other.camera_iosurface_frames);
        self.camera_cvpixelbuffer_frames = self
            .camera_cvpixelbuffer_frames
            .saturating_add(other.camera_cvpixelbuffer_frames);
        self.camera_byte_upload_frames = self
            .camera_byte_upload_frames
            .saturating_add(other.camera_byte_upload_frames);
        self.camera_import_failures = self
            .camera_import_failures
            .saturating_add(other.camera_import_failures);
        self.screen_iosurface_frames = self
            .screen_iosurface_frames
            .saturating_add(other.screen_iosurface_frames);
        self.screen_cvpixelbuffer_frames = self
            .screen_cvpixelbuffer_frames
            .saturating_add(other.screen_cvpixelbuffer_frames);
        self.screen_byte_upload_frames = self
            .screen_byte_upload_frames
            .saturating_add(other.screen_byte_upload_frames);
        self.screen_import_failures = self
            .screen_import_failures
            .saturating_add(other.screen_import_failures);
        self.import_time_ms += other.import_time_ms;
    }

    fn record_ready(&mut self, kind: GpuSourceKind, ready: SourceTextureReady, elapsed_ms: f64) {
        self.import_time_ms += elapsed_ms;
        self.record_import_failures(kind, ready.failures);
        match ready.outcome {
            SourceImportOutcome::IosurfaceImported => {
                self.iosurface_frames = self.iosurface_frames.saturating_add(1);
                match kind {
                    GpuSourceKind::Camera => {
                        self.camera_iosurface_frames =
                            self.camera_iosurface_frames.saturating_add(1);
                    }
                    GpuSourceKind::Screen | GpuSourceKind::Window => {
                        self.screen_iosurface_frames =
                            self.screen_iosurface_frames.saturating_add(1);
                    }
                    GpuSourceKind::Image | GpuSourceKind::TestPattern => {}
                }
            }
            SourceImportOutcome::CvpixelbufferImported => {
                self.cvpixelbuffer_frames = self.cvpixelbuffer_frames.saturating_add(1);
                match kind {
                    GpuSourceKind::Camera => {
                        self.camera_cvpixelbuffer_frames =
                            self.camera_cvpixelbuffer_frames.saturating_add(1);
                    }
                    GpuSourceKind::Screen | GpuSourceKind::Window => {
                        self.screen_cvpixelbuffer_frames =
                            self.screen_cvpixelbuffer_frames.saturating_add(1);
                    }
                    GpuSourceKind::Image | GpuSourceKind::TestPattern => {}
                }
            }
            SourceImportOutcome::ByteUploaded => {
                self.byte_upload_frames = self.byte_upload_frames.saturating_add(1);
                match kind {
                    GpuSourceKind::Camera => {
                        self.camera_byte_upload_frames =
                            self.camera_byte_upload_frames.saturating_add(1);
                    }
                    GpuSourceKind::Screen | GpuSourceKind::Window => {
                        self.screen_byte_upload_frames =
                            self.screen_byte_upload_frames.saturating_add(1);
                    }
                    GpuSourceKind::Image | GpuSourceKind::TestPattern => {}
                }
            }
            SourceImportOutcome::ImmutableByteUploaded => {
                self.byte_upload_frames = self.byte_upload_frames.saturating_add(1);
                self.immutable_texture_uploads = self.immutable_texture_uploads.saturating_add(1);
            }
            SourceImportOutcome::ImmutableByteReused => {
                self.immutable_texture_reuses = self.immutable_texture_reuses.saturating_add(1);
            }
            SourceImportOutcome::CaptureTextureReused => {
                self.capture_texture_reuses = self.capture_texture_reuses.saturating_add(1);
                match kind {
                    GpuSourceKind::Camera => {
                        self.camera_capture_texture_reuses =
                            self.camera_capture_texture_reuses.saturating_add(1);
                    }
                    GpuSourceKind::Screen | GpuSourceKind::Window => {
                        self.screen_capture_texture_reuses =
                            self.screen_capture_texture_reuses.saturating_add(1);
                    }
                    GpuSourceKind::Image | GpuSourceKind::TestPattern => {}
                }
            }
        }
    }

    fn record_failed_source(
        &mut self,
        kind: GpuSourceKind,
        failures: SourceImportFailures,
        elapsed_ms: f64,
    ) {
        self.import_time_ms += elapsed_ms;
        self.record_import_failures(kind, failures);
    }

    fn record_import_failures(&mut self, kind: GpuSourceKind, failures: SourceImportFailures) {
        let failure_count = failures.count();
        if failure_count == 0 {
            return;
        }
        self.import_failures = self.import_failures.saturating_add(failure_count);
        match kind {
            GpuSourceKind::Camera => {
                self.camera_import_failures =
                    self.camera_import_failures.saturating_add(failure_count);
            }
            GpuSourceKind::Screen | GpuSourceKind::Window => {
                self.screen_import_failures =
                    self.screen_import_failures.saturating_add(failure_count);
            }
            GpuSourceKind::Image | GpuSourceKind::TestPattern => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceImportOutcome {
    IosurfaceImported,
    CvpixelbufferImported,
    ByteUploaded,
    ImmutableByteUploaded,
    ImmutableByteReused,
    CaptureTextureReused,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SourceImportFailures {
    cvpixelbuffer: bool,
    iosurface: bool,
}

impl SourceImportFailures {
    fn count(self) -> u64 {
        u64::from(self.cvpixelbuffer) + u64::from(self.iosurface)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SourceTextureReady {
    outcome: SourceImportOutcome,
    failures: SourceImportFailures,
}

/// True when a Metal device is available on this machine.
pub fn metal_available() -> bool {
    MTLCreateSystemDefaultDevice().is_some()
}

/// Render a solid clear colour into an offscreen BGRA8 texture and read the pixels back.
/// `rgba` components are 0.0..=1.0. Returns `None` when no Metal device is available.
pub fn metal_clear_probe(width: usize, height: usize, rgba: [f64; 4]) -> Option<Vec<u8>> {
    let device = MTLCreateSystemDefaultDevice()?;
    let queue = device.newCommandQueue()?;
    let texture = make_texture(
        &device,
        width,
        height,
        MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
    )?;

    let command_buffer = queue.commandBuffer()?;
    let encoder = {
        let pass = clear_pass(&texture, rgba);
        command_buffer.renderCommandEncoderWithDescriptor(&pass)?
    };
    encoder.endEncoding();
    command_buffer.commit();
    command_buffer.waitUntilCompleted();

    Some(read_texture_bgra(&texture, width, height))
}

/// Composite `sources` over a cleared `background` into a `out_width`×`out_height` BGRA8
/// render target on the GPU, and read the result back. Returns `None` when no Metal
/// device is available. This is the GPU analogue of the CPU compositor's per-source blit.
pub fn composite_sources(
    out_width: usize,
    out_height: usize,
    background: [f64; 4],
    sources: &[GpuSource<'_>],
) -> Option<Vec<u8>> {
    let mut compositor = MetalSceneCompositor::new()?;
    compositor.compose_bgra(out_width, out_height, background, sources)
}

/// A persisted GPU compositor: device, command queue, render pipeline, and sampler built
/// once and reused per frame (compiling shaders per frame would stutter). This is the
/// hot-path-ready form of `composite_sources`, used by the flag-gated Metal path in the
/// compositor loop.
// The offscreen target is a RING, not a single texture: the native preview
// helper presents the exported IOSurface from its own process (its own GPU
// queue — no implicit ordering with ours), and VideoToolbox adopts it for the
// recording leg. Re-rendering the same surface every frame let a new render
// land mid-present/mid-encode, which showed up as horizontal tearing on
// moving content (the camera circle). With the ring, frame N is presented and
// encoded from a slot no render touches again until N+TARGET_RING_SIZE.
const TARGET_RING_SIZE: usize = 3;
/// Growth headroom when every base slot is held by an in-flight encode; the
/// VideoToolbox frame-delay cap (≤2) makes reaching this bound an anomaly.
const TARGET_RING_MAX_SIZE: usize = TARGET_RING_SIZE + 2;
/// CoreVideo requires periodic texture-cache housekeeping. At 30 fps with a
/// screen and camera this cadence flushes roughly once per second, after the
/// command buffer that consumed the imported views has completed.
const CV_METAL_TEXTURE_CACHE_FLUSH_INTERVAL_IMPORTS: u64 = 64;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetalRetentionSnapshot {
    pub cached_capture_source_imports_live_count: u64,
    pub cached_capture_source_imports_peak_count: u64,
    pub cached_capture_source_imports_ceiling: u64,
    pub target_ring_slots_live_count: u64,
    pub target_ring_slots_peak_count: u64,
    pub target_ring_slots_ceiling: u64,
    pub encoder_in_flight_target_refs_live_count: u64,
    pub encoder_in_flight_target_refs_peak_count: u64,
    pub encoder_in_flight_target_refs_ceiling: u64,
}

#[derive(Default)]
struct MetalRetentionCounters {
    cached_source_live: AtomicU64,
    cached_source_peak: AtomicU64,
    cached_source_capacity_live: AtomicU64,
    cached_source_capacity_peak: AtomicU64,
    target_ring_live: AtomicU64,
    target_ring_peak: AtomicU64,
    encoder_in_flight_live: AtomicU64,
    encoder_in_flight_peak: AtomicU64,
    compositor_live: AtomicU64,
    compositor_peak: AtomicU64,
}

impl MetalRetentionCounters {
    fn snapshot(&self) -> MetalRetentionSnapshot {
        let compositor_peak = self.compositor_peak.load(Ordering::Acquire);
        let target_capacity = compositor_peak.saturating_mul(TARGET_RING_MAX_SIZE as u64);
        MetalRetentionSnapshot {
            cached_capture_source_imports_live_count: self
                .cached_source_live
                .load(Ordering::Acquire),
            cached_capture_source_imports_peak_count: self
                .cached_source_peak
                .load(Ordering::Acquire),
            cached_capture_source_imports_ceiling: self
                .cached_source_capacity_peak
                .load(Ordering::Acquire),
            target_ring_slots_live_count: self.target_ring_live.load(Ordering::Acquire),
            target_ring_slots_peak_count: self.target_ring_peak.load(Ordering::Acquire),
            target_ring_slots_ceiling: target_capacity,
            encoder_in_flight_target_refs_live_count: self
                .encoder_in_flight_live
                .load(Ordering::Acquire),
            encoder_in_flight_target_refs_peak_count: self
                .encoder_in_flight_peak
                .load(Ordering::Acquire),
            encoder_in_flight_target_refs_ceiling: target_capacity,
        }
    }
}

static PROCESS_METAL_RETENTION_COUNTERS: OnceLock<MetalRetentionCounters> = OnceLock::new();

fn process_metal_retention_counters() -> &'static MetalRetentionCounters {
    PROCESS_METAL_RETENTION_COUNTERS.get_or_init(MetalRetentionCounters::default)
}

pub fn metal_retention_snapshot() -> MetalRetentionSnapshot {
    process_metal_retention_counters().snapshot()
}

#[derive(Clone, Copy)]
enum MetalRetentionKind {
    CachedCaptureSourceImport,
    TargetRingSlot,
    EncoderInFlightTargetRef,
    Compositor,
}

struct MetalRetentionLease {
    local: Arc<MetalRetentionCounters>,
    kind: MetalRetentionKind,
}

impl MetalRetentionLease {
    fn new(local: Arc<MetalRetentionCounters>, kind: MetalRetentionKind) -> Self {
        increment_retention_kind(&local, kind);
        increment_retention_kind(process_metal_retention_counters(), kind);
        Self { local, kind }
    }
}

impl Drop for MetalRetentionLease {
    fn drop(&mut self) {
        decrement_retention_kind(&self.local, self.kind);
        decrement_retention_kind(process_metal_retention_counters(), self.kind);
    }
}

struct MetalSourceRetentionCapacity {
    local: Arc<MetalRetentionCounters>,
    current: u64,
}

impl MetalSourceRetentionCapacity {
    fn new(local: Arc<MetalRetentionCounters>) -> Self {
        Self { local, current: 0 }
    }

    fn set(&mut self, next: usize) {
        let next = u64::try_from(next).unwrap_or(u64::MAX);
        adjust_retention_capacity(&self.local, self.current, next);
        adjust_retention_capacity(process_metal_retention_counters(), self.current, next);
        self.current = next;
    }
}

impl Drop for MetalSourceRetentionCapacity {
    fn drop(&mut self) {
        adjust_retention_capacity(&self.local, self.current, 0);
        adjust_retention_capacity(process_metal_retention_counters(), self.current, 0);
    }
}

fn increment_retention_kind(counters: &MetalRetentionCounters, kind: MetalRetentionKind) {
    let (live, peak) = retention_gauge(counters, kind);
    let next = live.fetch_add(1, Ordering::AcqRel).saturating_add(1);
    update_atomic_peak(peak, next);
}

fn decrement_retention_kind(counters: &MetalRetentionCounters, kind: MetalRetentionKind) {
    let (live, _) = retention_gauge(counters, kind);
    let previous = live.fetch_sub(1, Ordering::AcqRel);
    debug_assert!(previous > 0, "Metal retention counter underflow");
}

fn retention_gauge(
    counters: &MetalRetentionCounters,
    kind: MetalRetentionKind,
) -> (&AtomicU64, &AtomicU64) {
    match kind {
        MetalRetentionKind::CachedCaptureSourceImport => {
            (&counters.cached_source_live, &counters.cached_source_peak)
        }
        MetalRetentionKind::TargetRingSlot => {
            (&counters.target_ring_live, &counters.target_ring_peak)
        }
        MetalRetentionKind::EncoderInFlightTargetRef => (
            &counters.encoder_in_flight_live,
            &counters.encoder_in_flight_peak,
        ),
        MetalRetentionKind::Compositor => (&counters.compositor_live, &counters.compositor_peak),
    }
}

fn adjust_retention_capacity(counters: &MetalRetentionCounters, previous: u64, next: u64) {
    let live = if next >= previous {
        counters
            .cached_source_capacity_live
            .fetch_add(next - previous, Ordering::AcqRel)
            .saturating_add(next - previous)
    } else {
        let prior = counters
            .cached_source_capacity_live
            .fetch_sub(previous - next, Ordering::AcqRel);
        debug_assert!(prior >= previous - next, "Metal source capacity underflow");
        prior.saturating_sub(previous - next)
    };
    update_atomic_peak(&counters.cached_source_capacity_peak, live);
}

// Rust 1.99 renames fetch_update to try_update; release builds still use 1.98.
#[allow(deprecated)]
fn update_atomic_peak(peak: &AtomicU64, value: u64) {
    let _ = peak.fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
        (value > current).then_some(value)
    });
}

pub struct MetalSceneCompositor {
    device: Retained<MetalDevice>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    /// Same shader with straight-alpha source-over blending, selected per quad
    /// for `GpuSource::blend` overlays (caption bar, comment highlight).
    blend_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    /// Plan 233: the key pass's two pipelines, into `KEYED_CAMERA_TEXTURE_FORMAT`:
    /// pass 1 a compute kernel, pass 2 a full-quad render.
    key_reduce_pipeline: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    key_finish_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    /// The speck cleanup's three kernels between the two passes:
    /// `k_speck_cover`, `k_speck_ring`, `k_speck_drop`.
    speck_pipelines: [Retained<ProtocolObject<dyn MTLComputePipelineState>>; 3],
    /// The spill zone's two kernels between the two passes: `k_spill_cover`,
    /// `k_spill_blur`.
    spill_pipelines: [Retained<ProtocolObject<dyn MTLComputePipelineState>>; 2],
    /// Guided luma matte refinement's four kernels between the two passes:
    /// `k_matte_cover`, `k_matte_temporal`, `k_matte_ab`, `k_matte_blur`.
    matte_pipelines: [Retained<ProtocolObject<dyn MTLComputePipelineState>>; 4],
    /// Plan 233: the keyed cameras' textures, per source slot.
    keyed_cameras: Vec<Option<KeyedCameraTexture>>,
    sampler: Retained<ProtocolObject<dyn MTLSamplerState>>,
    /// Always linear, for quads that ask for it (`GpuSourceSampler::Linear`).
    linear_sampler: Retained<ProtocolObject<dyn MTLSamplerState>>,
    smooth_scaling: bool,
    targets: Vec<CachedTargetTexture>,
    // Index of the LAST-RENDERED slot; advanced at the start of each compose.
    target_cursor: usize,
    target_ring_busy: bool,
    target_width: usize,
    target_height: usize,
    source_textures: Vec<Option<CachedSourceTexture>>,
    /// Key-addressed slots (`KEYED_TEXTURE_NAMESPACES`): one per namespace,
    /// or per `(namespace, variant)` for a multi-slot namespace.
    keyed_textures: Vec<KeyedSourceTexture>,
    /// Advances on every keyed use; the eviction order of a full namespace.
    keyed_texture_clock: u64,
    /// Byte uploads into the key-addressed slots, for the "uploads once"
    /// contract (plan 168 S-B2).
    keyed_texture_uploads: u64,
    source_texture_cache: Option<MetalSourceTextureCache>,
    pending_source_import_stats: PendingMetalSourceImportStats,
    retention_counters: Arc<MetalRetentionCounters>,
    _retention_lifetime: MetalRetentionLease,
    source_retention_capacity: MetalSourceRetentionCapacity,
    #[cfg(test)]
    force_next_pixel_buffer_import_failure: bool,
    /// Keyed cameras another camera took the layer from (plan 279 M2b), each
    /// with the time it was last drawn. A cut back to one, or two keyed
    /// cameras in one scene, finds its own matte history again.
    parked_keyed_cameras: Vec<(std::time::Instant, KeyedCameraTexture)>,
    #[cfg(test)]
    force_next_render_encoder_failure: bool,
}

struct CachedTargetTexture {
    texture: Retained<MetalTexture>,
    pixel_buffer: Option<CFRetained<CVPixelBuffer>>,
    /// Number of consumers (VideoToolbox encodes) still holding this slot's
    /// frame. The ring must NEVER hand a slot back to the renderer while an
    /// encode is in flight — the 0.9.44 regression let an uncapped encoder
    /// pipeline hold >2 slots and the ring scribbled over frames mid-encode.
    in_flight: Arc<AtomicUsize>,
    _retention: Option<MetalRetentionLease>,
}

struct CachedSourceTexture {
    // Keep this before `backing`: Rust releases fields in declaration order,
    // so the CVMetalTexture wrapper outlives its derived Metal texture.
    texture: Retained<MetalTexture>,
    backing: CachedSourceBacking,
    width: usize,
    height: usize,
    content_key: Option<GpuSourceContentKey>,
    _retention: Option<MetalRetentionLease>,
}

/// One key-addressed slot: which `(namespace, slot)` it serves and when it
/// was last drawn from.
struct KeyedSourceTexture {
    id: KeyedSlotId,
    cached: CachedSourceTexture,
    used_at: u64,
}

/// Plan 233: a keyed camera's picture at its reduction level, premultiplied,
/// per source slot. It is keyed again only when the camera frame (its
/// content key), the key, the look or the level changes: the camera runs at
/// 25 fps under a 30 fps canvas, so one compose in six draws the kept
/// texture. The preview and program compositors each key on their own.
struct KeyedCameraTexture {
    content_key: Option<GpuSourceContentKey>,
    source_width: usize,
    source_height: usize,
    key: GpuChromaKey,
    camera_look: Option<[f32; 3]>,
    level: u32,
    width: usize,
    height: usize,
    /// Pass 1's target: keyed, reduced and premultiplied, before the colour
    /// treatment.
    reduced: Retained<MetalTexture>,
    /// Pass 1's unkeyed BT.601 luma guide (R32Float, 0..=1) for guided matte
    /// refinement.
    guide: Retained<MetalTexture>,
    /// Pass 2's target: what the quad draws.
    finished: Retained<MetalTexture>,
    /// The speck cleanup's cell (keyed texels) and its three cell grids:
    /// kept cells, enclosed windows, dropped cells (R8, one texel a cell).
    speck_cell: usize,
    speck_cells: [Retained<MetalTexture>; 3],
    /// The spill zone's cell (keyed texels) and its two cell grids: mean
    /// alpha, smoothed (R32Float, one texel a cell).
    spill_cell: usize,
    spill_cells: [Retained<MetalTexture>; 2],
    /// Guided matte cell (keyed texels, or 0 when skipped) and its four
    /// cell grids: `(I, p)` means then `(a, b)` coefficients (one scratch
    /// grid), smoothed `(a, b)`, this frame's `(I, p)` after the temporal
    /// average, and the previous frame's (RG32Float, one texel a cell; 1×1
    /// placeholder when `matte_cell == 0`). The last two swap after each key.
    matte_cell: usize,
    matte_cells: [Retained<MetalTexture>; 4],
    /// The cells' mean colour (CbCr) this frame and the previous frame's,
    /// for the temporal average's motion gate (RG16Float); they swap after
    /// each key too.
    matte_colour: [Retained<MetalTexture>; 2],
    /// Whether the last key of this slot ran with a valid history.
    #[cfg(test)]
    keyed_with_history: bool,
}

impl KeyedCameraTexture {
    fn holds(&self, source: &GpuSource<'_>, key: &GpuChromaKey, level: u32) -> bool {
        source.content_key.is_some()
            && self.content_key == source.content_key
            && self.source_width == source.width
            && self.source_height == source.height
            && self.key == *key
            && self.camera_look == source.camera_look
            && self.level == level
    }
}

/// The keyed camera textures' format: RGBA8 premultiplied loses the colour
/// of a texel at very low alpha, and the outline is made of those.
const KEYED_CAMERA_TEXTURE_FORMAT: MTLPixelFormat = MTLPixelFormat::RGBA16Float;

enum CachedSourceBacking {
    ByteUpload,
    IoSurface,
    /// CoreVideo's contract requires this wrapper to remain retained for as
    /// long as the associated `CachedSourceTexture::texture` is used by the
    /// GPU. Keeping it in the same cache entry makes the ownership inseparable.
    CvPixelBuffer(CFRetained<CVMetalTexture>),
}

struct MetalSourceTextureCache {
    cache: CFRetained<CVMetalTextureCache>,
    flush_policy: MetalTextureCacheFlushPolicy,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MetalTextureCacheFlushPolicy {
    imports_since_flush: u64,
    flush_requested: bool,
}

impl MetalTextureCacheFlushPolicy {
    fn record_import(&mut self) {
        self.imports_since_flush = self.imports_since_flush.saturating_add(1);
        if self.imports_since_flush >= CV_METAL_TEXTURE_CACHE_FLUSH_INTERVAL_IMPORTS {
            self.flush_requested = true;
        }
    }

    fn record_import_failure(&mut self) {
        self.flush_requested = true;
    }

    fn record_flush(&mut self) {
        self.imports_since_flush = 0;
        self.flush_requested = false;
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct PendingMetalSourceImportStats {
    stats: MetalSourceImportStats,
}

impl PendingMetalSourceImportStats {
    fn preserve_failed_compose(&mut self, stats: MetalSourceImportStats) {
        self.stats.merge(stats);
    }

    fn take(&mut self) -> MetalSourceImportStats {
        std::mem::take(&mut self.stats)
    }

    fn complete_successful_compose(
        &mut self,
        current: MetalSourceImportStats,
    ) -> MetalSourceImportStats {
        let mut reported = self.take();
        reported.merge(current);
        reported
    }

    fn snapshot(&self) -> MetalSourceImportStats {
        self.stats
    }
}

/// Own the only post-encode completion boundary used by scene composition.
/// Keeping failure/success as data until after this function returns prevents
/// an import or byte-fallback error from bypassing command completion and the
/// pending CoreVideo cache flush.
fn finish_encoded_work<T, E>(
    encode_result: Result<T, E>,
    end_encoding: impl FnOnce(),
    commit: impl FnOnce(),
    wait_until_completed: impl FnOnce(),
    flush_after_completed: impl FnOnce() -> bool,
) -> (Result<T, E>, bool) {
    end_encoding();
    commit();
    wait_until_completed();
    let flushed = flush_after_completed();
    (encode_result, flushed)
}

impl MetalSourceTextureCache {
    fn new(cache: CFRetained<CVMetalTextureCache>) -> Self {
        Self {
            cache,
            flush_policy: MetalTextureCacheFlushPolicy::default(),
        }
    }

    fn cache(&self) -> &CVMetalTextureCache {
        self.cache.as_ref()
    }

    fn record_import(&mut self) {
        self.flush_policy.record_import();
    }

    fn record_import_failure(&mut self) {
        self.flush_policy.record_import_failure();
    }

    /// Flush only from the post-command-completion boundary. This guarantees
    /// no cached view is in flight on the compositor's serial command queue.
    fn flush_after_completed_work(&mut self) -> bool {
        if !self.flush_policy.flush_requested {
            return false;
        }
        self.cache.flush(0);
        self.flush_policy.record_flush();
        true
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MetalComposeTimings {
    pub ensure_target_ms: f64,
    pub source_texture_ms: f64,
    pub source_import_stats: MetalSourceImportStats,
    /// Plan 233: encoding the keyed cameras' key passes this compose.
    pub key_pass_ms: f64,
    /// Plan 233: how many keyed cameras were keyed again this compose (the
    /// rest drew their kept texture).
    pub keyed_camera_passes: u64,
    /// The GPU's own time on this compose's command buffer (its start to
    /// end timestamps), whatever the CPU was doing meanwhile.
    pub gpu_ms: f64,
    pub command_encode_ms: f64,
    pub command_wait_ms: f64,
    pub total_ms: f64,
    pub gpu_readbacks: u64,
    pub bgra_bytes_copied: u64,
    pub yuv_frames_converted: u64,
}

pub struct MetalBgraComposeOutput {
    pub bgra: Vec<u8>,
    pub timings: MetalComposeTimings,
}

pub struct MetalYuvComposeOutput {
    pub yuv: Vec<u8>,
    pub timings: MetalComposeTimings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetalPreviewPresentFailure {
    IosurfaceImportFailed,
    DrawableUnavailable,
    CommandBufferUnavailable,
    EncodeFailed,
}

impl MetalPreviewPresentFailure {
    pub fn reason(self) -> &'static str {
        match self {
            Self::IosurfaceImportFailed => "iosurface-import-failed",
            Self::DrawableUnavailable => "drawable-unavailable",
            Self::CommandBufferUnavailable => "command-buffer-unavailable",
            Self::EncodeFailed => "encode-failed",
        }
    }
}

#[derive(Debug)]
pub struct MetalImportedIosurfaceTexture {
    iosurface_id: u32,
    width: usize,
    height: usize,
    texture: Retained<MetalTexture>,
}

impl MetalImportedIosurfaceTexture {
    pub fn matches(&self, iosurface_id: u32, width: usize, height: usize) -> bool {
        self.iosurface_id == iosurface_id && self.width == width && self.height == height
    }

    pub fn iosurface_id(&self) -> u32 {
        self.iosurface_id
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    fn texture(&self) -> &MetalTexture {
        &self.texture
    }
}

/// Retained CoreVideo handle for the compositor's latest IOSurface-backed render target.
///
/// VideoToolbox can adopt this buffer in the encoder-export slice, avoiding the current
/// BGRA readback + CPU YUV420P conversion when the platform provides a shared target.
pub struct MetalCompositorTargetPixelBuffer {
    pixel_buffer: CFRetained<CVPixelBuffer>,
    width: usize,
    height: usize,
    in_flight: Arc<AtomicUsize>,
    retention_counters: Arc<MetalRetentionCounters>,
}

/// RAII mark that a consumer (a VideoToolbox encode) still needs this ring
/// slot's pixels. While any guard lives, `ensure_target_texture` will not
/// select the slot for rendering. Dropping the guard (encode callback done,
/// or an encode submission error unwinding) releases the slot.
pub struct MetalTargetInFlightGuard {
    in_flight: Arc<AtomicUsize>,
    retention_counters: Arc<MetalRetentionCounters>,
}

impl Drop for MetalTargetInFlightGuard {
    fn drop(&mut self) {
        let previous = self
            .in_flight
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        debug_assert!(previous > 0, "Metal target in-flight counter underflow");
        if previous == 1 {
            decrement_retention_kind(
                &self.retention_counters,
                MetalRetentionKind::EncoderInFlightTargetRef,
            );
            decrement_retention_kind(
                process_metal_retention_counters(),
                MetalRetentionKind::EncoderInFlightTargetRef,
            );
        }
    }
}

impl MetalCompositorTargetPixelBuffer {
    pub fn pixel_buffer(&self) -> &CVPixelBuffer {
        &self.pixel_buffer
    }

    pub fn into_pixel_buffer(self) -> CFRetained<CVPixelBuffer> {
        self.pixel_buffer
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn has_iosurface(&self) -> bool {
        CVPixelBufferGetIOSurface(Some(self.pixel_buffer.as_ref())).is_some()
    }

    /// Mark this target's ring slot as consumed by an in-flight encode. Hold
    /// the guard until the encoder no longer reads the pixels (output
    /// callback complete).
    pub fn begin_in_flight(&self) -> MetalTargetInFlightGuard {
        let previous = self
            .in_flight
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if previous == 0 {
            increment_retention_kind(
                &self.retention_counters,
                MetalRetentionKind::EncoderInFlightTargetRef,
            );
            increment_retention_kind(
                process_metal_retention_counters(),
                MetalRetentionKind::EncoderInFlightTargetRef,
            );
        }
        MetalTargetInFlightGuard {
            in_flight: self.in_flight.clone(),
            retention_counters: self.retention_counters.clone(),
        }
    }

    pub fn iosurface_id(&self) -> Option<u32> {
        let iosurface = CVPixelBufferGetIOSurface(Some(self.pixel_buffer.as_ref()))?;
        Some(iosurface.id())
    }

    /// Plan 209 S6 (`get_picture`): the target's pixels as tightly packed,
    /// top-down BGRA rows. Holds the slot in flight while it reads, so the
    /// compositor never renders into the rows being copied.
    pub fn copy_bgra(&self) -> Option<Vec<u8>> {
        let mut bytes = vec![0_u8; self.width.checked_mul(4)?.checked_mul(self.height)?];
        self.copy_bgra_into(&mut bytes).then_some(bytes)
    }

    /// Plan 260 S1.7: [`Self::copy_bgra`] into `dest` (the CPU preview
    /// ring's slot), which takes at least `width * 4 * height` bytes, with
    /// no allocation. `false` when the buffer would not lock or `dest` is
    /// short; `dest` is then left as it was or partly written, and the
    /// caller does not publish it.
    pub fn copy_bgra_into(&self, dest: &mut [u8]) -> bool {
        use objc2_core_video::{
            CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress,
            CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        };
        let Some(row_bytes) = self.width.checked_mul(4) else {
            return false;
        };
        let Some(expected_len) = row_bytes.checked_mul(self.height) else {
            return false;
        };
        if dest.len() < expected_len {
            return false;
        }
        let _in_flight = self.begin_in_flight();
        let pixel_buffer: &CVPixelBuffer = &self.pixel_buffer;
        // SAFETY: a retained pixel buffer, locked read-only for the copy and
        // unlocked on every path below.
        if unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly) }
            != 0
        {
            return false;
        }
        let copied = (|| {
            let stride = CVPixelBufferGetBytesPerRow(pixel_buffer);
            let base = CVPixelBufferGetBaseAddress(pixel_buffer);
            if stride < row_bytes || base.is_null() {
                return false;
            }
            for row in 0..self.height {
                let Some(offset) = row.checked_mul(stride) else {
                    return false;
                };
                // SAFETY: `row < height` and `stride >= row_bytes`, inside
                // the locked buffer's `stride * height` bytes.
                let source =
                    unsafe { std::slice::from_raw_parts(base.cast::<u8>().add(offset), row_bytes) };
                let start = row * row_bytes;
                dest[start..start + row_bytes].copy_from_slice(source);
            }
            true
        })();
        // SAFETY: paired with the lock above.
        unsafe {
            CVPixelBufferUnlockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly);
        }
        copied
    }
}

// SAFETY: The wrapper owns a retained CoreVideo pixel buffer whose IOSurface-backed storage
// is designed to be passed between producer, preview, and encoder threads. Access remains
// immutable here; consumers that lock or encode the buffer are responsible for their own API
// synchronization.
unsafe impl Send for MetalCompositorTargetPixelBuffer {}

// SAFETY: Shared references expose only immutable metadata and the retained CVPixelBuffer
// handle. CoreVideo/IOSurface lifetime is retained independently of the compositor.
unsafe impl Sync for MetalCompositorTargetPixelBuffer {}

// SAFETY: The cached render target is owned by one compositor instance and is only used
// sequentially by the compositor loop. Metal resources are valid across threads; this
// wrapper only allows Tokio to move the owning task between worker threads.
unsafe impl Send for CachedTargetTexture {}

// SAFETY: Source textures and their optional retained CVMetalTexture wrapper
// are owned by a single compositor instance and refreshed sequentially in the
// render loop. The wrapper is never accessed independently of that owner.
unsafe impl Send for CachedSourceTexture {}

// SAFETY: A keyed camera's two textures (plan 233) are owned by one
// compositor instance, rendered and read only from its serial render loop,
// and every command buffer that touches them completes before the next
// compose. The wrapper only lets Tokio move the owning task between workers.
unsafe impl Send for KeyedCameraTexture {}

// SAFETY: CVMetalTextureCache is retained by one compositor and only used from the render loop.
// The wrapper exposes immutable references for per-frame texture import.
unsafe impl Send for MetalSourceTextureCache {}
unsafe impl Sync for MetalSourceTextureCache {}

impl MetalSceneCompositor {
    /// Build the compositor, or `None` when no Metal device / shader compile is available.
    pub fn new() -> Option<Self> {
        Self::new_with_smooth_scaling(false)
    }

    /// `smooth_scaling` selects a linear min/mag sampler for scene draws.
    /// Recording compositors keep the nearest sampler for 1:1 draws, where it
    /// preserves exact crop edges, and read scaled draws linear (plan 200 D3,
    /// `effective_quad_sampler`). Preview-owned
    /// compositors render the scene into a small canvas — point-sampling that
    /// minification re-picks a different subset of source pixels every frame,
    /// which reads as crawling grain ("snow") on any noisy source.
    pub fn new_with_smooth_scaling(smooth_scaling: bool) -> Option<Self> {
        let device = MTLCreateSystemDefaultDevice()?;
        let queue = device.newCommandQueue()?;
        let library = build_library(&device)?;
        let pipeline = build_pipeline_from(
            &device,
            &library,
            "f_main",
            false,
            MTLPixelFormat::BGRA8Unorm,
        )?;
        let blend_pipeline = build_pipeline_from(
            &device,
            &library,
            "f_main",
            true,
            MTLPixelFormat::BGRA8Unorm,
        )?;
        let key_reduce_pipeline = build_compute_pipeline(&device, &library, "k_key_reduce")?;
        let speck_pipelines = [
            build_compute_pipeline(&device, &library, "k_speck_cover")?,
            build_compute_pipeline(&device, &library, "k_speck_ring")?,
            build_compute_pipeline(&device, &library, "k_speck_drop")?,
        ];
        let spill_pipelines = [
            build_compute_pipeline(&device, &library, "k_spill_cover")?,
            build_compute_pipeline(&device, &library, "k_spill_blur")?,
        ];
        let matte_pipelines = [
            build_compute_pipeline(&device, &library, "k_matte_cover")?,
            build_compute_pipeline(&device, &library, "k_matte_temporal")?,
            build_compute_pipeline(&device, &library, "k_matte_ab")?,
            build_compute_pipeline(&device, &library, "k_matte_blur")?,
        ];
        let key_finish_pipeline = build_pipeline_from(
            &device,
            &library,
            "f_key_finish",
            false,
            KEYED_CAMERA_TEXTURE_FORMAT,
        )?;
        let sampler = if smooth_scaling {
            build_preview_sampler(&device)?
        } else {
            build_sampler(&device)?
        };
        let linear_sampler = build_preview_sampler(&device)?;
        let source_texture_cache = make_texture_cache(&device).map(MetalSourceTextureCache::new);
        let retention_counters = Arc::new(MetalRetentionCounters::default());
        let retention_lifetime =
            MetalRetentionLease::new(retention_counters.clone(), MetalRetentionKind::Compositor);
        let source_retention_capacity =
            MetalSourceRetentionCapacity::new(retention_counters.clone());
        Some(Self {
            device,
            queue,
            pipeline,
            blend_pipeline,
            key_reduce_pipeline,
            key_finish_pipeline,
            speck_pipelines,
            spill_pipelines,
            matte_pipelines,
            keyed_cameras: Vec::new(),
            sampler,
            linear_sampler,
            smooth_scaling,
            targets: Vec::new(),
            target_cursor: 0,
            target_ring_busy: false,
            target_width: 0,
            target_height: 0,
            source_textures: Vec::new(),
            keyed_textures: Vec::new(),
            keyed_texture_clock: 0,
            keyed_texture_uploads: 0,
            source_texture_cache,
            pending_source_import_stats: PendingMetalSourceImportStats::default(),
            retention_counters,
            _retention_lifetime: retention_lifetime,
            source_retention_capacity,
            #[cfg(test)]
            force_next_pixel_buffer_import_failure: false,
            parked_keyed_cameras: Vec::new(),
            #[cfg(test)]
            force_next_render_encoder_failure: false,
        })
    }

    /// The device this compositor renders on, for a renderer that shares it
    /// (plan 190: the live background renders its frame on the leg's device
    /// and queue, in its own command buffer, so the compose draws a texture
    /// of this device with no import).
    pub fn device(&self) -> &Retained<MetalDevice> {
        &self.device
    }

    /// The queue this compositor commits on (see `device`).
    pub fn queue(&self) -> &Retained<ProtocolObject<dyn MTLCommandQueue>> {
        &self.queue
    }

    /// Swaps the scene sampler in place (instant-record P4): an armed preview
    /// compositor switches to the recording's nearest sampler and back without
    /// rebuilding the device, pipelines or texture caches. Returns false when
    /// the new sampler state could not be built (the current one is kept).
    pub fn set_smooth_scaling(&mut self, smooth_scaling: bool) -> bool {
        if self.smooth_scaling == smooth_scaling {
            return true;
        }
        let sampler = if smooth_scaling {
            build_preview_sampler(&self.device)
        } else {
            build_sampler(&self.device)
        };
        match sampler {
            Some(sampler) => {
                self.sampler = sampler;
                self.smooth_scaling = smooth_scaling;
                true
            }
            None => false,
        }
    }

    /// Let go of every zero-copy capture import this compositor still holds,
    /// and flush the CoreVideo cache behind them. A leg that stops composing
    /// for a while (the Preview's program leg while another leg already
    /// shows its picture) would otherwise keep the last camera and screen
    /// frames it drew for as long as it is parked, and each of those is a
    /// buffer of the capture's own small pool. Byte-uploaded textures, the
    /// keyed slots, the keyed cameras, the pipelines and the target ring all
    /// stay, so the next compose allocates nothing and imports the frames of
    /// its own tick as any compose does.
    ///
    /// Call it between composes only: every compose returns after
    /// `waitUntilCompleted`, so no command buffer reads these textures here.
    /// Returns how many imports it released (0 on every call after the first).
    pub fn release_capture_imports(&mut self) -> usize {
        // A parked leg resumes after a gap: its keyed cameras' matte history
        // is not the frame before the next.
        self.keyed_cameras.clear();
        self.parked_keyed_cameras.clear();
        let mut released = 0;
        for slot in &mut self.source_textures {
            if slot
                .as_ref()
                .is_some_and(|cached| !matches!(cached.backing, CachedSourceBacking::ByteUpload))
            {
                *slot = None;
                released += 1;
            }
        }
        if released > 0 {
            self.source_retention_capacity.set(0);
            if let Some(cache) = self.source_texture_cache.as_mut() {
                cache.cache.flush(0);
                cache.flush_policy.record_flush();
            }
        }
        released
    }

    /// A source that draws from elsewhere (the live background's texture, a
    /// banner's own slot) leaves its position's slot unused: without this, a
    /// capture frame drawn there before stays held for as long as the
    /// compositor runs, a buffer of the capture's own small pool.
    ///
    /// Before anything is encoded: the last compose has completed, and this
    /// one doesn't read these slots.
    fn release_unused_source_slots(&mut self, sources: &[GpuSource<'_>]) {
        for (slot, source) in self.source_textures.iter_mut().zip(sources) {
            if source.texture.is_none() && keyed_slot_id(source).is_none() {
                continue;
            }
            if let Some(cached) = slot.take()
                && !matches!(cached.backing, CachedSourceBacking::ByteUpload)
                && let Some(cache) = self.source_texture_cache.as_mut()
            {
                cache.flush_policy.flush_requested = true;
            }
        }
    }

    /// Composite `sources` over `background` into an offscreen BGRA8 target and read back.
    pub fn compose_bgra(
        &mut self,
        out_width: usize,
        out_height: usize,
        background: [f64; 4],
        sources: &[GpuSource<'_>],
    ) -> Option<Vec<u8>> {
        self.compose_bgra_with_timings(out_width, out_height, background, sources)
            .map(|output| output.bgra)
    }

    pub fn compose_bgra_with_timings(
        &mut self,
        out_width: usize,
        out_height: usize,
        background: [f64; 4],
        sources: &[GpuSource<'_>],
    ) -> Option<MetalBgraComposeOutput> {
        let mut timings =
            self.compose_target_with_timings(out_width, out_height, background, sources)?;
        let target = self.latest_target()?;
        timings.gpu_readbacks = 1;
        timings.bgra_bytes_copied = out_width.saturating_mul(out_height).saturating_mul(4) as u64;
        Some(MetalBgraComposeOutput {
            bgra: read_texture_bgra(&target.texture, out_width, out_height),
            timings,
        })
    }

    /// Composite `sources` into the retained offscreen BGRA8 target without reading it
    /// back to CPU memory. Callers can export the resulting IOSurface-backed target to
    /// VideoToolbox through `latest_target_pixel_buffer`.
    pub fn compose_target(
        &mut self,
        out_width: usize,
        out_height: usize,
        background: [f64; 4],
        sources: &[GpuSource<'_>],
    ) -> Option<()> {
        self.compose_target_with_timings(out_width, out_height, background, sources)?;
        Some(())
    }

    pub fn compose_target_with_timings(
        &mut self,
        out_width: usize,
        out_height: usize,
        background: [f64; 4],
        sources: &[GpuSource<'_>],
    ) -> Option<MetalComposeTimings> {
        let total_started_at = Instant::now();
        let ensure_started_at = Instant::now();
        self.ensure_target_texture(out_width, out_height)?;
        let ensure_target_ms = ensure_started_at.elapsed().as_secs_f64() * 1000.0;
        let command_buffer = self.queue.commandBuffer()?;
        self.source_retention_capacity.set(
            sources
                .iter()
                .filter(|source| source.kind.is_capture())
                .count(),
        );
        self.source_textures.truncate(sources.len());
        self.release_unused_source_slots(sources);
        self.keyed_cameras.truncate(sources.len());
        let mut source_texture_ms = 0.0;
        let mut source_import_stats = MetalSourceImportStats::default();
        let mut encode_result: Result<(), ()> = Ok(());
        // Plan 233: the key pass. Before the scene's render pass, in the same
        // command buffer, each keyed camera is keyed per camera texel into
        // its premultiplied texture at the level just above its drawn size
        // (or keeps the one from the last compose while its frame, key and
        // level hold). The quad below draws that texture with one bilinear
        // tap through the external-texture route, so `f_main` has no key.
        let key_pass_started_at = Instant::now();
        let mut keyed_camera_passes = 0u64;
        let mut keyed_camera_ready = vec![false; sources.len()];
        let mut keyed_now = Vec::new();
        for (source_index, source) in sources.iter().enumerate() {
            let key = source
                .chroma_key
                .as_ref()
                .filter(|_| source.texture.is_none());
            let Some(key) = key else {
                // Whatever sits at this layer now is not a keyed camera (a
                // placeholder, a key turned off, another source after a scene
                // or background change): its keyed slot and matte history go.
                if let Some(slot) = self.keyed_cameras.get_mut(source_index) {
                    *slot = None;
                }
                continue;
            };
            let source_texture_started_at = Instant::now();
            let source_texture = self.ensure_source_texture(source_index, source);
            let source_texture_elapsed_ms =
                source_texture_started_at.elapsed().as_secs_f64() * 1000.0;
            source_texture_ms += source_texture_elapsed_ms;
            match source_texture {
                Ok(ready) => {
                    source_import_stats.record_ready(source.kind, ready, source_texture_elapsed_ms);
                }
                Err(failures) => {
                    source_import_stats.record_failed_source(
                        source.kind,
                        failures,
                        source_texture_elapsed_ms,
                    );
                    encode_result = Err(());
                    break;
                }
            }
            let level = keyed_camera_level(source, out_width, out_height);
            match self.ensure_keyed_camera(source_index, source, key, level, &command_buffer) {
                Ok(keyed) => {
                    keyed_camera_passes += u64::from(keyed);
                    keyed_camera_ready[source_index] = true;
                    if keyed {
                        keyed_now.push(source_index);
                    }
                }
                Err(()) => {
                    encode_result = Err(());
                    break;
                }
            }
        }
        let key_pass_ms = key_pass_started_at.elapsed().as_secs_f64() * 1000.0;
        #[cfg(test)]
        let forced_failure = std::mem::take(&mut self.force_next_render_encoder_failure);
        #[cfg(not(test))]
        let forced_failure = false;
        let encoder = self
            .latest_target()
            .filter(|_| !forced_failure)
            .and_then(|target| {
                let pass = clear_pass(&target.texture, background);
                command_buffer.renderCommandEncoderWithDescriptor(&pass)
            });
        let Some(encoder) = encoder else {
            // The command buffer never runs: the slots keyed into it hold
            // neither this frame's picture nor its matte history.
            for index in keyed_now {
                self.keyed_cameras[index] = None;
            }
            return None;
        };
        encoder.setRenderPipelineState(&self.pipeline);
        unsafe { encoder.setFragmentSamplerState_atIndex(Some(&self.sampler), 0) };
        let mut command_encode_ms = 0.0;
        let mut encode_segment_started_at = Instant::now();
        let mut encoder_blend = false;
        let mut encoder_sampler = GpuSourceSampler::Scene;
        for (source_index, source) in sources.iter().enumerate() {
            if encode_result.is_err() {
                break;
            }
            let keyed = keyed_camera_ready[source_index];
            if source.blend != encoder_blend {
                encoder.setRenderPipelineState(if source.blend {
                    &self.blend_pipeline
                } else {
                    &self.pipeline
                });
                encoder_blend = source.blend;
            }
            // A keyed camera reads its keyed texture with one bilinear tap
            // (plan 233 D2 a), whatever compositor draws it.
            let quad_sampler = if keyed {
                GpuSourceSampler::Linear
            } else {
                effective_quad_sampler(source, self.smooth_scaling, out_width, out_height)
            };
            if quad_sampler != encoder_sampler {
                let sampler = match quad_sampler {
                    GpuSourceSampler::Scene => &self.sampler,
                    GpuSourceSampler::Linear => &self.linear_sampler,
                };
                unsafe { encoder.setFragmentSamplerState_atIndex(Some(sampler), 0) };
                encoder_sampler = quad_sampler;
            }
            let vertices = match source.corners {
                Some(corners) => quad_vertices_corners(corners),
                None => quad_vertices(source.dest),
            };
            let Some(vertices_ptr) = NonNull::new(vertices.as_ptr() as *mut c_void) else {
                encode_result = Err(());
                break;
            };
            let Some(buffer) = (unsafe {
                self.device.newBufferWithBytes_length_options(
                    vertices_ptr,
                    std::mem::size_of_val(&vertices),
                    MTLResourceOptions::StorageModeShared,
                )
            }) else {
                encode_result = Err(());
                break;
            };
            // Pixel aspect of the destination quad — the circle mask normalizes by the
            // shorter side so a non-square quad still masks a round circle, not an ellipse.
            let dest_width_px = f64::from(source.dest[2]) * out_width as f64;
            let dest_height_px = f64::from(source.dest[3]) * out_height as f64;
            let aspect = if dest_height_px > 0.0 {
                (dest_width_px / dest_height_px) as f32
            } else {
                1.0
            };
            let params = FragParams {
                crop: source.crop,
                mirror: f32::from(u8::from(source.mirror)),
                circle: source.mask.circle_flag(),
                aspect,
                radius: source.mask.shader_radius(),
                // A keyed camera's look ran in its key pass.
                camera_look: camera_look_params(source.camera_look.filter(|_| !keyed)),
                layer: [
                    source.opacity.clamp(0.0, 1.0),
                    // Only a draw D3 moved to linear: explicit linear quads
                    // (the Buddy sprite) and preview compositors keep theirs.
                    // A keyed camera's clamp is its keyed texture's texel.
                    f32::from(u8::from(
                        keyed
                            || (quad_sampler == GpuSourceSampler::Linear
                                && source.sampler == GpuSourceSampler::Scene),
                    )),
                    f32::from(u8::from(keyed)),
                    0.0,
                ],
            };
            command_encode_ms += encode_segment_started_at.elapsed().as_secs_f64() * 1000.0;
            let texture = if let Some(external) = source.texture {
                // Plan 190: a texture this device already rendered (the live
                // background frame): no import, no upload, no cache slot.
                external
            } else if keyed {
                // Plan 233: the keyed camera's texture from the key pass.
                let Some(texture) = self.keyed_cameras[source_index]
                    .as_ref()
                    .map(|slot| &*slot.finished)
                else {
                    encode_result = Err(());
                    break;
                };
                texture
            } else {
                let source_texture_started_at = Instant::now();
                let source_texture = self.ensure_source_texture(source_index, source);
                let source_texture_elapsed_ms =
                    source_texture_started_at.elapsed().as_secs_f64() * 1000.0;
                source_texture_ms += source_texture_elapsed_ms;
                match source_texture {
                    Ok(ready) => {
                        source_import_stats.record_ready(
                            source.kind,
                            ready,
                            source_texture_elapsed_ms,
                        );
                    }
                    Err(failures) => {
                        source_import_stats.record_failed_source(
                            source.kind,
                            failures,
                            source_texture_elapsed_ms,
                        );
                        encode_result = Err(());
                        break;
                    }
                }
                let texture = match keyed_slot_id(source) {
                    Some(id) => self.keyed_texture(id),
                    None => self.source_textures[source_index]
                        .as_ref()
                        .map(|cached| &*cached.texture),
                };
                let Some(texture) = texture else {
                    encode_result = Err(());
                    break;
                };
                texture
            };
            let Some(params_ptr) = NonNull::new(std::ptr::addr_of!(params) as *mut c_void) else {
                encode_result = Err(());
                break;
            };
            let draw_started_at = Instant::now();
            unsafe {
                encoder.setVertexBuffer_offset_atIndex(Some(&buffer), 0, 0);
                encoder.setFragmentTexture_atIndex(Some(texture), 0);
                encoder.setFragmentBytes_length_atIndex(
                    params_ptr,
                    std::mem::size_of::<FragParams>(),
                    0,
                );
                encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 6);
            }
            command_encode_ms += draw_started_at.elapsed().as_secs_f64() * 1000.0;
            encode_segment_started_at = Instant::now();
        }
        command_encode_ms += encode_segment_started_at.elapsed().as_secs_f64() * 1000.0;
        let command_wait_started_at = Cell::new(None);
        let command_wait_ms = Cell::new(0.0);
        let source_texture_cache = &mut self.source_texture_cache;
        let (encode_result, cache_flushed) = finish_encoded_work(
            encode_result,
            || encoder.endEncoding(),
            || {
                command_wait_started_at.set(Some(Instant::now()));
                command_buffer.commit();
            },
            || {
                command_buffer.waitUntilCompleted();
                if let Some(started_at) = command_wait_started_at.get() {
                    command_wait_ms.set(started_at.elapsed().as_secs_f64() * 1000.0);
                }
            },
            || {
                source_texture_cache
                    .as_mut()
                    .is_some_and(MetalSourceTextureCache::flush_after_completed_work)
            },
        );
        if cache_flushed {
            source_import_stats.texture_cache_flushes = 1;
        }
        if encode_result.is_err() {
            self.pending_source_import_stats
                .preserve_failed_compose(source_import_stats);
            return None;
        }
        let source_import_stats = self
            .pending_source_import_stats
            .complete_successful_compose(source_import_stats);
        let gpu_ms = (command_buffer.GPUEndTime() - command_buffer.GPUStartTime()) * 1000.0;
        Some(MetalComposeTimings {
            ensure_target_ms,
            source_texture_ms,
            source_import_stats,
            key_pass_ms,
            keyed_camera_passes,
            gpu_ms,
            command_encode_ms,
            command_wait_ms: command_wait_ms.get(),
            total_ms: total_started_at.elapsed().as_secs_f64() * 1000.0,
            ..MetalComposeTimings::default()
        })
    }

    /// Composite over a TV-black (Y=16) background and convert to planar YUV420P, matching
    /// the CPU compositor's output format/coefficients so the encoder pipeline is unchanged.
    pub fn compose_yuv420p(
        &mut self,
        out_width: usize,
        out_height: usize,
        sources: &[GpuSource<'_>],
    ) -> Option<Vec<u8>> {
        self.compose_yuv420p_with_timings(out_width, out_height, sources)
            .map(|output| output.yuv)
    }

    pub fn compose_yuv420p_with_timings(
        &mut self,
        out_width: usize,
        out_height: usize,
        sources: &[GpuSource<'_>],
    ) -> Option<MetalYuvComposeOutput> {
        // The target is RGB; RGB zero converts to TV-range Y=16. Clearing
        // RGB to 16/255 instead produced lifted gray (Y~30) on missing scenes.
        let background = [0.0, 0.0, 0.0, 1.0];
        let output = self.compose_bgra_with_timings(out_width, out_height, background, sources)?;
        let mut timings = output.timings;
        timings.yuv_frames_converted = 1;
        Some(MetalYuvComposeOutput {
            yuv: bgra_to_yuv420p(&output.bgra, out_width, out_height),
            timings,
        })
    }

    /// Present the latest composited target texture to a preview layer without exposing
    /// the Metal texture type outside this module. Returns `false` when no frame has been
    /// composed yet or when the layer has no drawable.
    pub fn present_latest_to_layer(
        &self,
        presenter: &MetalPreviewPresenter,
        layer: &CAMetalLayer,
    ) -> bool {
        let Some(target) = self.latest_target() else {
            return false;
        };
        presenter.present_texture_to_layer(layer, &target.texture)
    }

    /// Build a presenter that shares this compositor's Metal device. The native preview
    /// host uses this to present the cached target texture without exposing raw Metal
    /// device types across module boundaries.
    pub fn make_preview_presenter(&self) -> Option<MetalPreviewPresenter> {
        MetalPreviewPresenter::new(self.device.clone())
    }

    /// Export the retained IOSurface-backed target from the latest composed frame.
    ///
    /// This returns `None` before the first compose call or on platforms where the
    /// compositor had to fall back to a plain `MTLTexture`. The existing readback path
    /// remains available in both cases.
    pub fn latest_target_pixel_buffer(&self) -> Option<MetalCompositorTargetPixelBuffer> {
        let target = self.latest_target()?;
        Some(MetalCompositorTargetPixelBuffer {
            pixel_buffer: target.pixel_buffer.as_ref()?.clone(),
            width: self.target_width,
            height: self.target_height,
            in_flight: target.in_flight.clone(),
            retention_counters: self.retention_counters.clone(),
        })
    }

    /// The last compose could not acquire a slot because native encoders
    /// still retained the entire bounded ring, rather than a GPU failure.
    pub fn target_ring_busy(&self) -> bool {
        self.target_ring_busy
    }

    // Advance to the next ring slot and make sure it exists at the requested
    // size. Called once at the start of each compose; after it returns,
    // `latest_target()` is the slot this frame renders into.
    fn ensure_target_texture(&mut self, width: usize, height: usize) -> Option<()> {
        self.target_ring_busy = false;
        if self.target_width != width || self.target_height != height {
            self.targets.clear();
            self.target_cursor = 0;
            self.target_width = width;
            self.target_height = height;
        }
        if self.targets.len() < TARGET_RING_SIZE {
            self.targets.push(make_target_texture(
                &self.device,
                width,
                height,
                self.retention_counters.clone(),
            )?);
            self.target_cursor = self.targets.len() - 1;
            return Some(());
        }
        // Never render into a slot an encode still holds (in-flight guard):
        // walk the ring for a free slot, and if every slot is held — an
        // encoder pipelining anomaly — grow by a bounded number of extra
        // slots rather than scribbling over frames mid-encode.
        let ring_len = self.targets.len();
        for step in 1..=ring_len {
            let candidate = (self.target_cursor + step) % ring_len;
            if self.targets[candidate]
                .in_flight
                .load(std::sync::atomic::Ordering::Acquire)
                == 0
            {
                self.target_cursor = candidate;
                return Some(());
            }
        }
        if self.targets.len() < TARGET_RING_MAX_SIZE {
            self.targets.push(make_target_texture(
                &self.device,
                width,
                height,
                self.retention_counters.clone(),
            )?);
            self.target_cursor = self.targets.len() - 1;
            return Some(());
        }
        // Pathological: every slot (including growth headroom) is held.
        // Skipping this compose is strictly better than corrupting frames.
        self.target_ring_busy = true;
        None
    }

    // The slot most recently selected by `ensure_target_texture` — during a
    // compose this is the render target; after a compose it is the frame that
    // presents/exports until the next compose advances the ring.
    fn latest_target(&self) -> Option<&CachedTargetTexture> {
        self.targets.get(self.target_cursor)
    }

    /// The texture of a key-addressed slot.
    fn keyed_texture(&self, id: KeyedSlotId) -> Option<&MetalTexture> {
        self.keyed_textures
            .iter()
            .find(|slot| slot.id == id)
            .map(|slot| &*slot.cached.texture)
    }

    /// Plan 233: the keyed camera's texture for source `index`, keyed again
    /// on `command_buffer` when the frame, the key, the look or the level
    /// changed. The camera's own texture must be ready (`ensure_source_texture`).
    /// `Ok(true)` when the key passes ran.
    fn ensure_keyed_camera(
        &mut self,
        index: usize,
        source: &GpuSource<'_>,
        key: &GpuChromaKey,
        level: u32,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    ) -> Result<bool, ()> {
        if self.keyed_cameras.len() <= index {
            self.keyed_cameras.resize_with(index + 1, || None);
        }
        if self.keyed_cameras[index]
            .as_ref()
            .is_some_and(|cached| cached.holds(source, key, level))
        {
            return Ok(false);
        }
        let block = 1usize << level.min(31);
        let width = source.width.div_ceil(block).max(1);
        let height = source.height.div_ceil(block).max(1);
        let speck_cell = gpu_chroma_key_speck_cell(source.width, source.height, block);
        let spill_cell = gpu_chroma_key_spill_cell(source.width, source.height, block);
        let matte_cell = gpu_chroma_key_matte_cell(source.width, source.height, block);
        // Pass 1 is a compute kernel writing `reduced` + `guide`; the speck,
        // spill and guided-matte kernels write their cell grids; pass 2
        // renders into `finished`; the quad samples `finished`.
        let usage = MTLTextureUsage::RenderTarget
            | MTLTextureUsage::ShaderRead
            | MTLTextureUsage::ShaderWrite;
        self.swap_in_keyed_camera(index, source);
        let make_speck_cells = || {
            make_texture_with_format(
                &self.device,
                width.div_ceil(speck_cell),
                height.div_ceil(speck_cell),
                MTLPixelFormat::R8Unorm,
                MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite,
            )
            .ok_or(())
        };
        let make_spill_cells = || {
            make_texture_with_format(
                &self.device,
                width.div_ceil(spill_cell),
                height.div_ceil(spill_cell),
                MTLPixelFormat::R32Float,
                MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite,
            )
            .ok_or(())
        };
        let make_matte_grid = |format: MTLPixelFormat| {
            let (mw, mh) = if matte_cell > 0 {
                (width.div_ceil(matte_cell), height.div_ceil(matte_cell))
            } else {
                (1, 1)
            };
            make_texture_with_format(
                &self.device,
                mw,
                mh,
                format,
                MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite,
            )
            .ok_or(())
        };
        let make_matte_cells = || make_matte_grid(MTLPixelFormat::RG32Float);
        let make_matte_colour = || make_matte_grid(MTLPixelFormat::RG16Float);
        let mut slot = match self.keyed_cameras[index].take().filter(|cached| {
            cached.width == width
                && cached.height == height
                && cached.speck_cell == speck_cell
                && cached.spill_cell == spill_cell
                && cached.matte_cell == matte_cell
        }) {
            Some(slot) => slot,
            None => KeyedCameraTexture {
                content_key: None,
                source_width: 0,
                source_height: 0,
                key: *key,
                camera_look: None,
                level,
                width,
                height,
                reduced: make_texture_with_format(
                    &self.device,
                    width,
                    height,
                    KEYED_CAMERA_TEXTURE_FORMAT,
                    usage,
                )
                .ok_or(())?,
                guide: make_texture_with_format(
                    &self.device,
                    width,
                    height,
                    MTLPixelFormat::R32Float,
                    MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite,
                )
                .ok_or(())?,
                finished: make_texture_with_format(
                    &self.device,
                    width,
                    height,
                    KEYED_CAMERA_TEXTURE_FORMAT,
                    usage,
                )
                .ok_or(())?,
                speck_cell,
                speck_cells: [
                    make_speck_cells()?,
                    make_speck_cells()?,
                    make_speck_cells()?,
                ],
                spill_cell,
                spill_cells: [make_spill_cells()?, make_spill_cells()?],
                matte_cell,
                matte_cells: [
                    make_matte_cells()?,
                    make_matte_cells()?,
                    make_matte_cells()?,
                    make_matte_cells()?,
                ],
                matte_colour: [make_matte_colour()?, make_matte_colour()?],
                #[cfg(test)]
                keyed_with_history: false,
            },
        };
        // The matte's history is this camera's previous frame when the slot
        // last keyed the same camera (namespace and variant: a new revision
        // is its next frame) at the same size, key, look and level. A new
        // slot's history is unwritten, so it never counts.
        let history_valid =
            slot.content_key
                .zip(source.content_key)
                .is_some_and(|(previous, now)| {
                    previous.namespace == now.namespace && previous.variant == now.variant
                })
                && slot.source_width == source.width
                && slot.source_height == source.height
                && slot.key == *key
                && slot.camera_look == source.camera_look
                && slot.level == level;
        let camera = match keyed_slot_id(source) {
            Some(id) => self.keyed_texture(id),
            None => self
                .source_textures
                .get(index)
                .and_then(|cached| cached.as_ref())
                .map(|cached| &*cached.texture),
        }
        .ok_or(())?;
        let mut params = key.key_params(
            block as u32,
            speck_cell,
            spill_cell,
            matte_cell,
            source.camera_look,
        );
        params.matte_temporal[3] = if history_valid { 1.0 } else { 0.0 };
        encode_key_reduce(
            command_buffer,
            &self.key_reduce_pipeline,
            camera,
            &slot.reduced,
            &slot.guide,
            &params,
            block,
        )?;
        encode_cell_passes(
            command_buffer,
            &self.speck_pipelines,
            &slot.reduced,
            &slot.speck_cells,
            &params,
        )?;
        encode_cell_passes(
            command_buffer,
            &self.spill_pipelines,
            &slot.reduced,
            &slot.spill_cells,
            &params,
        )?;
        if matte_cell > 0 {
            encode_matte_passes(
                command_buffer,
                &self.matte_pipelines,
                camera,
                &slot.guide,
                &slot.reduced,
                &slot.speck_cells[2],
                &slot.matte_cells,
                &slot.matte_colour,
                &params,
            )?;
        }
        encode_key_pass(
            &self.device,
            command_buffer,
            &self.key_finish_pipeline,
            &[
                &slot.reduced,
                &slot.speck_cells[2],
                &slot.spill_cells[1],
                &slot.guide,
                &slot.matte_cells[1],
            ],
            &slot.finished,
            &params,
        )?;
        // This frame's averaged cells and colour are the next frame's
        // history. The compose drops this slot if its command buffer never
        // runs (`compose_target_with_timings`).
        slot.matte_cells.swap(2, 3);
        slot.matte_colour.swap(0, 1);
        #[cfg(test)]
        {
            slot.keyed_with_history = history_valid;
        }
        slot.content_key = source.content_key;
        slot.source_width = source.width;
        slot.source_height = source.height;
        slot.key = *key;
        slot.camera_look = source.camera_look;
        slot.level = level;
        self.keyed_cameras[index] = Some(slot);
        Ok(true)
    }

    /// Plan 233: the level and texture size a keyed camera in slot `index`
    /// was last keyed at.
    #[cfg(test)]
    pub(crate) fn keyed_camera_level_and_size(&self, index: usize) -> Option<(u32, usize, usize)> {
        self.keyed_cameras
            .get(index)
            .and_then(|slot| slot.as_ref())
            .map(|slot| (slot.level, slot.width, slot.height))
    }

    /// Plan 168 D8: an immutable source addressed by its content key, not its
    /// layer index. Its slot is reused while the key (and size) holds; a new
    /// revision uploads once into it. A namespace at its slot capacity gives
    /// a new slot id the least recently drawn slot (plan 186: four banners).
    fn ensure_keyed_texture(
        &mut self,
        id: KeyedSlotId,
        source: &GpuSource<'_>,
    ) -> Result<SourceTextureReady, SourceImportFailures> {
        let failures = SourceImportFailures::default();
        self.keyed_texture_clock = self.keyed_texture_clock.wrapping_add(1);
        let now = self.keyed_texture_clock;
        let position = self.keyed_textures.iter().position(|slot| slot.id == id);
        if let Some(index) = position {
            let slot = &mut self.keyed_textures[index];
            if slot.cached.width == source.width
                && slot.cached.height == source.height
                && slot.cached.content_key == source.content_key
            {
                slot.used_at = now;
                return Ok(SourceTextureReady {
                    outcome: SourceImportOutcome::ImmutableByteReused,
                    failures,
                });
            }
        }
        let reusable = position.filter(|index| {
            let cached = &self.keyed_textures[*index].cached;
            cached.width == source.width && cached.height == source.height
        });
        let index = match reusable {
            Some(index) => index,
            None => {
                let texture = make_texture(
                    &self.device,
                    source.width,
                    source.height,
                    MTLTextureUsage::ShaderRead,
                )
                .ok_or(failures)?;
                let slot = KeyedSourceTexture {
                    id,
                    cached: CachedSourceTexture {
                        texture,
                        backing: CachedSourceBacking::ByteUpload,
                        width: source.width,
                        height: source.height,
                        content_key: None,
                        _retention: None,
                    },
                    used_at: now,
                };
                match position.or_else(|| self.keyed_slot_to_evict(id.namespace)) {
                    Some(index) => {
                        self.keyed_textures[index] = slot;
                        index
                    }
                    None => {
                        self.keyed_textures.push(slot);
                        self.keyed_textures.len() - 1
                    }
                }
            }
        };
        let slot = &mut self.keyed_textures[index];
        upload_bgra_to_texture(&slot.cached.texture, source).ok_or(failures)?;
        // The slot id stays on the slot even before the first key lands.
        slot.cached.content_key = source.content_key;
        slot.used_at = now;
        self.keyed_texture_uploads = self.keyed_texture_uploads.saturating_add(1);
        Ok(SourceTextureReady {
            outcome: SourceImportOutcome::ImmutableByteUploaded,
            failures,
        })
    }

    /// The slot a new id in `namespace` replaces: the least recently drawn
    /// one once the namespace holds its capacity, else none (append).
    fn keyed_slot_to_evict(&self, namespace: u64) -> Option<usize> {
        let in_namespace = self
            .keyed_textures
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.id.namespace == namespace)
            .collect::<Vec<_>>();
        if in_namespace.len() < keyed_slot_capacity(namespace) {
            return None;
        }
        in_namespace
            .into_iter()
            .min_by_key(|(_, slot)| slot.used_at)
            .map(|(index, _)| index)
    }

    /// How many key-addressed slots `namespace` holds now.
    #[cfg(test)]
    pub(crate) fn keyed_slot_count(&self, namespace: u64) -> usize {
        self.keyed_textures
            .iter()
            .filter(|slot| slot.id.namespace == namespace)
            .count()
    }

    #[cfg(test)]
    pub(crate) fn keyed_texture_uploads(&self) -> u64 {
        self.keyed_texture_uploads
    }

    fn ensure_source_texture(
        &mut self,
        index: usize,
        source: &GpuSource<'_>,
    ) -> Result<SourceTextureReady, SourceImportFailures> {
        if let Some(id) = keyed_slot_id(source) {
            return self.ensure_keyed_texture(id, source);
        }
        if self.source_textures.len() <= index {
            self.source_textures.resize_with(index + 1, || None);
        }
        // The storage identity is the first decision. In particular, do not
        // create another CoreVideo/IOSurface view for a held capture frame.
        // Capture content keys are storage identities regardless of whether
        // the cached texture came from zero-copy import or the byte fallback.
        if source.content_key.is_some()
            && let Some(cached) = self.source_textures[index].as_ref()
            && cached.width == source.width
            && cached.height == source.height
            && cached.content_key == source.content_key
        {
            return Ok(SourceTextureReady {
                outcome: if source.kind.is_capture() {
                    SourceImportOutcome::CaptureTextureReused
                } else {
                    SourceImportOutcome::ImmutableByteReused
                },
                failures: SourceImportFailures::default(),
            });
        }
        // Zero-copy fast paths: import retained capture-source storage directly as a Metal
        // texture, skipping the per-frame BGRA upload. A fresh texture view is created only when
        // the frame's process-unique storage identity changes; held frames reuse the completed
        // prior import. On any failure we fall through to the byte-upload path.
        let mut failures = SourceImportFailures::default();
        if source_zerocopy_enabled()
            && let Some(pixel_buffer) = source.pixel_buffer
        {
            #[cfg(test)]
            let force_import_failure =
                std::mem::take(&mut self.force_next_pixel_buffer_import_failure);
            #[cfg(not(test))]
            let force_import_failure = false;
            if let Some(cache) = self.source_texture_cache.as_mut()
                && !force_import_failure
                && let Some(imported) = import_pixel_buffer_texture(
                    cache.cache(),
                    pixel_buffer,
                    source.width,
                    source.height,
                )
            {
                cache.record_import();
                self.source_textures[index] = Some(CachedSourceTexture {
                    texture: imported.texture,
                    backing: CachedSourceBacking::CvPixelBuffer(imported.cv_texture),
                    width: source.width,
                    height: source.height,
                    content_key: source.content_key,
                    _retention: None,
                });
                self.source_textures[index]
                    .as_mut()
                    .expect("the CVMetal source cache entry was just installed")
                    ._retention = Some(MetalRetentionLease::new(
                    self.retention_counters.clone(),
                    MetalRetentionKind::CachedCaptureSourceImport,
                ));
                return Ok(SourceTextureReady {
                    outcome: SourceImportOutcome::CvpixelbufferImported,
                    failures,
                });
            }
            if let Some(cache) = self.source_texture_cache.as_mut() {
                cache.record_import_failure();
            }
            failures.cvpixelbuffer = true;
        }

        if source_zerocopy_enabled()
            && let Some(surface) = source.iosurface
        {
            if let Some(texture) =
                import_source_iosurface_texture(&self.device, surface, source.width, source.height)
            {
                self.source_textures[index] = Some(CachedSourceTexture {
                    texture,
                    backing: CachedSourceBacking::IoSurface,
                    width: source.width,
                    height: source.height,
                    content_key: source.content_key,
                    _retention: None,
                });
                self.source_textures[index]
                    .as_mut()
                    .expect("the IOSurface source cache entry was just installed")
                    ._retention = Some(MetalRetentionLease::new(
                    self.retention_counters.clone(),
                    MetalRetentionKind::CachedCaptureSourceImport,
                ));
                return Ok(SourceTextureReady {
                    outcome: SourceImportOutcome::IosurfaceImported,
                    failures,
                });
            }
            failures.iosurface = true;
        }

        let needs_texture = match self.source_textures[index].as_ref() {
            Some(cached) => {
                cached.width != source.width
                    || cached.height != source.height
                    || !matches!(&cached.backing, CachedSourceBacking::ByteUpload)
            }
            None => true,
        };
        if needs_texture {
            let texture = make_texture(
                &self.device,
                source.width,
                source.height,
                MTLTextureUsage::ShaderRead,
            )
            .ok_or(failures)?;
            self.source_textures[index] = Some(CachedSourceTexture {
                texture,
                backing: CachedSourceBacking::ByteUpload,
                width: source.width,
                height: source.height,
                content_key: None,
                _retention: None,
            });
        }

        let cached = self.source_textures[index].as_mut().ok_or(failures)?;
        if source.content_key.is_some() && cached.content_key == source.content_key {
            return Ok(SourceTextureReady {
                outcome: if source.kind.is_capture() {
                    SourceImportOutcome::CaptureTextureReused
                } else {
                    SourceImportOutcome::ImmutableByteReused
                },
                failures,
            });
        }
        upload_bgra_to_texture(&cached.texture, source).ok_or(failures)?;
        cached.content_key = source.content_key;
        Ok(SourceTextureReady {
            outcome: if source.content_key.is_some() && !source.kind.is_capture() {
                SourceImportOutcome::ImmutableByteUploaded
            } else {
                SourceImportOutcome::ByteUploaded
            },
            failures,
        })
    }

    #[cfg(test)]
    fn cached_target_size(&self) -> Option<(usize, usize)> {
        self.latest_target()
            .map(|_| (self.target_width, self.target_height))
    }

    #[cfg(test)]
    fn cached_target_is_iosurface_backed(&self) -> bool {
        self.latest_target()
            .and_then(|target| target.pixel_buffer.as_ref())
            .is_some()
    }

    #[cfg(test)]
    fn target_ring_iosurface_ids(&self) -> Vec<Option<u32>> {
        self.targets
            .iter()
            .map(|target| {
                let pixel_buffer = target.pixel_buffer.as_ref()?;
                let iosurface = CVPixelBufferGetIOSurface(Some(pixel_buffer.as_ref()))?;
                Some(iosurface.id())
            })
            .collect()
    }

    #[cfg(test)]
    fn cached_source_texture_sizes(&self) -> Vec<Option<(usize, usize)>> {
        self.source_textures
            .iter()
            .map(|cached| {
                cached
                    .as_ref()
                    .map(|texture| (texture.width, texture.height))
            })
            .collect()
    }

    #[cfg(test)]
    fn cached_source_texture_count(&self) -> usize {
        self.source_textures
            .iter()
            .filter(|cached| cached.is_some())
            .count()
    }

    #[cfg(test)]
    fn cached_source_cvmetal_texture_count(&self) -> usize {
        self.source_textures
            .iter()
            .filter(|cached| {
                cached.as_ref().is_some_and(|cached| {
                    matches!(&cached.backing, CachedSourceBacking::CvPixelBuffer(_))
                })
            })
            .count()
    }

    /// Capture frames this compositor keeps from their captures' pools.
    #[cfg(test)]
    pub(crate) fn test_capture_imports(&self) -> usize {
        self.cached_source_cvmetal_texture_count()
    }

    /// Draw one picture from a buffer as a capture hands it over (zero-copy),
    /// which the compositor then keeps. False where it can't be imported.
    #[cfg(test)]
    pub(crate) fn test_draw_capture_buffer(&mut self) -> bool {
        const SIDE: usize = 16;
        let Some(pixel_buffer) = make_iosurface_bgra_pixel_buffer(SIDE, SIDE) else {
            return false;
        };
        let bytes = vec![0; SIDE * SIDE * 4];
        let source = GpuSource {
            kind: GpuSourceKind::Screen,
            bgra: &bytes,
            content_key: Some(GpuSourceContentKey {
                namespace: 4,
                revision: u64::MAX,
                variant: 0,
            }),
            iosurface: None,
            pixel_buffer: Some(&pixel_buffer),
            texture: None,
            width: SIDE,
            height: SIDE,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: GpuSourceSampler::Scene,
            opacity: 1.0,
        };
        self.compose_target_with_timings(SIDE, SIDE, [0.0, 0.0, 0.0, 1.0], &[source])
            .is_some()
            && self.test_capture_imports() == 1
    }

    #[cfg(test)]
    fn retention_snapshot(&self) -> MetalRetentionSnapshot {
        self.retention_counters.snapshot()
    }

    #[cfg(test)]
    fn texture_cache_imports_since_flush(&self) -> Option<u64> {
        self.source_texture_cache
            .as_ref()
            .map(|cache| cache.flush_policy.imports_since_flush)
    }

    /// Drain import/flush evidence from a compose that returned no timings so
    /// the outer compositor can attach it to that tick's CPU-fallback report.
    /// Taking the snapshot here prevents a later successful retry from
    /// reporting the same failure a second time.
    pub(crate) fn take_pending_source_import_stats(&mut self) -> MetalSourceImportStats {
        self.pending_source_import_stats.take()
    }

    #[cfg(test)]
    fn pending_source_import_stats(&self) -> MetalSourceImportStats {
        self.pending_source_import_stats.snapshot()
    }

    #[cfg(test)]
    pub(crate) fn force_next_pixel_buffer_import_failure(&mut self) {
        self.force_next_pixel_buffer_import_failure = true;
    }

    /// The next compose fails after its key pass, before its render pass:
    /// its command buffer is never committed.
    #[cfg(test)]
    pub(crate) fn force_next_render_encoder_failure(&mut self) {
        self.force_next_render_encoder_failure = true;
    }

    /// Whether keyed slot `index` holds a keyed camera, and whether its last
    /// key averaged with a history.
    #[cfg(test)]
    pub(crate) fn keyed_camera_history(&self, index: usize) -> Option<bool> {
        self.keyed_cameras
            .get(index)
            .and_then(|slot| slot.as_ref())
            .map(|slot| slot.keyed_with_history)
    }

    /// The content key's variant names one capture of one camera (a new one on
    /// every start, reconnect or recovery), so a matte never averages one
    /// camera's frames with another's. When another camera takes a layer, the
    /// one before it is parked with its history, and the new one gets its own
    /// back if it was parked. A history older than
    /// [`PARKED_KEY_HISTORY_MAX_AGE`] is a picture of the past: the textures
    /// are reused, the average starts afresh.
    fn swap_in_keyed_camera(&mut self, index: usize, source: &GpuSource<'_>) {
        let Some(camera) = source.content_key.map(|key| key.variant) else {
            return;
        };
        let holds = |slot: &KeyedCameraTexture| {
            slot.content_key
                .is_some_and(|content| content.variant == camera)
        };
        if self.keyed_cameras[index].as_ref().is_some_and(holds) {
            return;
        }
        let now = std::time::Instant::now();
        let parked = self
            .parked_keyed_cameras
            .iter()
            .position(|(_, slot)| holds(slot))
            .map(|at| self.parked_keyed_cameras.remove(at));
        if let Some(previous) = self.keyed_cameras[index].take() {
            if self.parked_keyed_cameras.len() >= MAX_PARKED_KEYED_CAMERAS {
                self.parked_keyed_cameras.remove(0);
            }
            self.parked_keyed_cameras.push((now, previous));
        }
        self.keyed_cameras[index] = parked.map(|(parked_at, mut slot)| {
            if now.duration_since(parked_at) > PARKED_KEY_HISTORY_MAX_AGE {
                slot.content_key = None;
            }
            slot
        });
    }
}

/// Convert a BGRA8 buffer to planar YUV420P (Y plane, then U, then V), 2×2-averaged chroma.
pub fn bgra_to_yuv420p(bgra: &[u8], width: usize, height: usize) -> Vec<u8> {
    let y_size = width * height;
    let chroma_w = width / 2;
    let chroma_h = height / 2;
    let chroma_size = chroma_w * chroma_h;
    let mut out = vec![0u8; y_size + 2 * chroma_size];
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) * 4;
            let (yy, _, _) = rgb_to_yuv(bgra[i + 2], bgra[i + 1], bgra[i]);
            out[y * width + x] = yy;
        }
    }
    for cy in 0..chroma_h {
        for cx in 0..chroma_w {
            let (mut rs, mut gs, mut bs) = (0u32, 0u32, 0u32);
            for dy in 0..2 {
                for dx in 0..2 {
                    let px = (cx * 2 + dx).min(width - 1);
                    let py = (cy * 2 + dy).min(height - 1);
                    let i = (py * width + px) * 4;
                    bs += u32::from(bgra[i]);
                    gs += u32::from(bgra[i + 1]);
                    rs += u32::from(bgra[i + 2]);
                }
            }
            let (_, u, v) = rgb_to_yuv((rs / 4) as u8, (gs / 4) as u8, (bs / 4) as u8);
            out[y_size + cy * chroma_w + cx] = u;
            out[y_size + chroma_size + cy * chroma_w + cx] = v;
        }
    }
    out
}

/// Create a `CAMetalLayer` configured to present BGRA8 frames at `width`×`height` device
/// pixels (Phase 2 preview surface). To display, the Electron/native integration attaches
/// it to an on-screen `NSView` positioned over the React preview rect; this owns the
/// GPU-side configuration and present.
pub fn make_preview_layer(device: &MetalDevice, width: f64, height: f64) -> Retained<CAMetalLayer> {
    let layer = CAMetalLayer::new();
    layer.setDevice(Some(device));
    layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    // Keep the layer opaque: the present pipeline does not guarantee alpha=1 in the
    // drawable, and a non-opaque layer with alpha-0 pixels composites as fully
    // invisible. The empty-black-box problem is solved by visibility gating instead
    // (the overlay window only appears after the first successful present).
    layer.setOpaque(true);
    // The drawable is a render target for the scaled preview present path.
    layer.setFramebufferOnly(false);
    layer.setMaximumDrawableCount(3);
    layer.setPresentsWithTransaction(false);
    layer.setAllowsNextDrawableTimeout(true);
    // Keep display sync ON: presents pace to the display refresh so motion stays smooth.
    // Disabling it (dd78b25) won latency metrics but caused visible preview judder.
    layer.setDisplaySyncEnabled(true);
    layer.setDrawableSize(CGSize { width, height });
    layer
}

/// Cached renderer for presenting the compositor target into a `CAMetalLayer`.
///
/// The recording compositor intentionally uses nearest sampling to preserve exact crop
/// edges. Preview presentation is a separate surface concern: it uses linear sampling so
/// the full-resolution compositor texture can be downsampled to the window's drawable
/// size without the hard pixel stair-steps of a blit copy.
#[derive(Debug)]
pub struct MetalPreviewPresenter {
    device: Retained<MetalDevice>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    sampler: Retained<ProtocolObject<dyn MTLSamplerState>>,
}

impl MetalPreviewPresenter {
    pub fn new(device: Retained<MetalDevice>) -> Option<Self> {
        let queue = device.newCommandQueue()?;
        let pipeline = build_pipeline(&device, false)?;
        let sampler = build_preview_sampler(&device)?;
        Some(Self {
            device,
            queue,
            pipeline,
            sampler,
        })
    }

    pub fn new_default() -> Option<Self> {
        Self::new(MTLCreateSystemDefaultDevice()?)
    }

    pub fn device(&self) -> &MetalDevice {
        &self.device
    }

    /// Present a composited texture to the layer's next drawable via a scaled render pass.
    /// Returns `false` when no drawable is available (e.g. a headless test layer).
    pub fn present_texture_to_layer(&self, layer: &CAMetalLayer, texture: &MetalTexture) -> bool {
        self.try_present_texture_to_layer(layer, texture).is_ok()
    }

    pub fn try_present_texture_to_layer(
        &self,
        layer: &CAMetalLayer,
        texture: &MetalTexture,
    ) -> Result<(), MetalPreviewPresentFailure> {
        let Some(drawable) = layer.nextDrawable() else {
            return Err(MetalPreviewPresentFailure::DrawableUnavailable);
        };
        let drawable_texture = drawable.texture();
        let Some(command_buffer) = self.queue.commandBuffer() else {
            return Err(MetalPreviewPresentFailure::CommandBufferUnavailable);
        };
        if encode_texture_present(
            &self.device,
            &command_buffer,
            &self.pipeline,
            &self.sampler,
            texture,
            &drawable_texture,
            [0.0, 0.0, 0.0, 1.0],
        )
        .is_none()
        {
            return Err(MetalPreviewPresentFailure::EncodeFailed);
        }
        let mtl_drawable: &ProtocolObject<dyn MTLDrawable> = ProtocolObject::from_ref(&*drawable);
        command_buffer.presentDrawable(mtl_drawable);
        command_buffer.commit();
        Ok(())
    }

    /// Import an IOSurface-backed compositor target by id, then present it through the
    /// same render-scaled preview path as the in-process compositor target.
    pub fn present_iosurface_to_layer(
        &self,
        layer: &CAMetalLayer,
        iosurface_id: u32,
        width: usize,
        height: usize,
    ) -> bool {
        self.try_present_iosurface_to_layer(layer, iosurface_id, width, height)
            .is_ok()
    }

    pub fn try_present_iosurface_to_layer(
        &self,
        layer: &CAMetalLayer,
        iosurface_id: u32,
        width: usize,
        height: usize,
    ) -> Result<(), MetalPreviewPresentFailure> {
        let Some(imported) = self.import_iosurface_texture_handle(iosurface_id, width, height)
        else {
            return Err(MetalPreviewPresentFailure::IosurfaceImportFailed);
        };
        self.try_present_imported_iosurface_to_layer(layer, &imported)
    }

    pub fn import_iosurface_texture_handle(
        &self,
        iosurface_id: u32,
        width: usize,
        height: usize,
    ) -> Option<MetalImportedIosurfaceTexture> {
        let texture = import_iosurface_texture(&self.device, iosurface_id, width, height)?;
        // The import trusts the IOSurface's own geometry over the caller's
        // frame metadata; record what was actually imported.
        let width = texture.width();
        let height = texture.height();
        Some(MetalImportedIosurfaceTexture {
            iosurface_id,
            width,
            height,
            texture,
        })
    }

    pub fn try_present_imported_iosurface_to_layer(
        &self,
        layer: &CAMetalLayer,
        imported: &MetalImportedIosurfaceTexture,
    ) -> Result<(), MetalPreviewPresentFailure> {
        self.try_present_texture_to_layer(layer, imported.texture())
    }

    #[cfg(test)]
    fn render_texture_to_texture(
        &self,
        source: &MetalTexture,
        target: &MetalTexture,
    ) -> Option<()> {
        let command_buffer = self.queue.commandBuffer()?;
        encode_texture_present(
            &self.device,
            &command_buffer,
            &self.pipeline,
            &self.sampler,
            source,
            target,
            [0.0, 0.0, 0.0, 1.0],
        )?;
        command_buffer.commit();
        command_buffer.waitUntilCompleted();
        Some(())
    }
}

/// Present a composited texture to the layer's next drawable. Returns
/// `false` when no drawable is available (e.g. the layer is not attached to a screen, as
/// in a headless test) so callers degrade gracefully; the on-screen result is validated
/// in a window. This is the GPU-side present that replaces the PNG image-poll path.
pub fn present_texture_to_layer(
    queue: &ProtocolObject<dyn MTLCommandQueue>,
    layer: &CAMetalLayer,
    texture: &MetalTexture,
) -> bool {
    let device = queue.device();
    let Some(pipeline) = build_pipeline(&device, false) else {
        return false;
    };
    let Some(sampler) = build_preview_sampler(&device) else {
        return false;
    };
    let Some(drawable) = layer.nextDrawable() else {
        return false;
    };
    let drawable_texture = drawable.texture();
    let Some(command_buffer) = queue.commandBuffer() else {
        return false;
    };
    if encode_texture_present(
        &device,
        &command_buffer,
        &pipeline,
        &sampler,
        texture,
        &drawable_texture,
        [0.0, 0.0, 0.0, 1.0],
    )
    .is_none()
    {
        return false;
    }
    let mtl_drawable: &ProtocolObject<dyn MTLDrawable> = ProtocolObject::from_ref(&*drawable);
    command_buffer.presentDrawable(mtl_drawable);
    command_buffer.commit();
    true
}

/// Build a `CVMetalTextureCache` for zero-copy import of capture `CVPixelBuffer`s.
pub fn make_texture_cache(device: &MetalDevice) -> Option<CFRetained<CVMetalTextureCache>> {
    let mut cache: *mut CVMetalTextureCache = std::ptr::null_mut();
    let ret =
        unsafe { CVMetalTextureCache::create(None, None, device, None, NonNull::new(&mut cache)?) };
    if ret != 0 {
        return None;
    }
    NonNull::new(cache).map(|ptr| unsafe { CFRetained::from_raw(ptr) })
}

/// A CoreVideo texture view and the Metal texture derived from it. CoreVideo
/// requires callers to retain the CVMetalTexture wrapper until the GPU has
/// finished using the MTLTexture; carrying both handles in one owned value
/// makes that lifetime relationship explicit.
pub struct ImportedPixelBufferTexture {
    // Rust drops fields in declaration order: release the derived Metal
    // texture before releasing the CoreVideo wrapper that owns its view.
    texture: Retained<MetalTexture>,
    cv_texture: CFRetained<CVMetalTexture>,
}

impl ImportedPixelBufferTexture {
    pub fn cv_texture(&self) -> &CVMetalTexture {
        self.cv_texture.as_ref()
    }

    pub fn texture(&self) -> &MetalTexture {
        &self.texture
    }
}

// SAFETY: Both retained objects refer to immutable CoreVideo/Metal handles.
// The compositor moves the owner between Tokio workers but accesses it only
// from its serial render loop and waits for each command buffer to complete.
unsafe impl Send for ImportedPixelBufferTexture {}

/// Import an IOSurface-backed BGRA `CVPixelBuffer` as an `MTLTexture` with no CPU copy —
/// the zero-copy source path the live capture rewrite will use in place of copying camera/
/// screen frames into `Vec<u8>`. Returns `None` if the buffer is not Metal-compatible.
pub fn import_pixel_buffer_texture(
    cache: &CVMetalTextureCache,
    pixel_buffer: &CVPixelBuffer,
    width: usize,
    height: usize,
) -> Option<ImportedPixelBufferTexture> {
    let mut cv_texture: *mut CVMetalTexture = std::ptr::null_mut();
    let ret = unsafe {
        CVMetalTextureCache::create_texture_from_image(
            None,
            cache,
            pixel_buffer,
            None,
            MTLPixelFormat::BGRA8Unorm,
            width,
            height,
            0,
            NonNull::new(&mut cv_texture)?,
        )
    };
    if ret != 0 {
        return None;
    }
    let cv_texture = unsafe { CFRetained::from_raw(NonNull::new(cv_texture)?) };
    let texture = CVMetalTextureGetTexture(&cv_texture)?;
    Some(ImportedPixelBufferTexture {
        texture,
        cv_texture,
    })
}

/// Import a compositor IOSurface handoff as a Metal texture on this process/device.
///
/// This is the native-preview bridge primitive for a helper process or Electron native
/// host: the backend can publish an IOSurface id with a compositor frame, and the host
/// can import that shared storage without a PNG/JPEG readback path.
/// Whether live capture sources should be imported zero-copy via their IOSurface.
/// Defaults on for OBS-parity capture; `VIDEORC_ZEROCOPY_SOURCES=0` keeps the byte-upload
/// escape hatch for diagnosis.
pub fn source_zerocopy_enabled() -> bool {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        source_zerocopy_enabled_from_env(std::env::var("VIDEORC_ZEROCOPY_SOURCES").ok().as_deref())
    })
}

fn source_zerocopy_enabled_from_env(value: Option<&str>) -> bool {
    !matches!(
        value.map(|value| value.trim().to_ascii_lowercase()),
        Some(value) if matches!(value.as_str(), "0" | "false" | "off" | "no")
    )
}

/// Import an already-retained capture-source IOSurface as a BGRA Metal texture with no CPU copy.
/// Same primitive as `import_iosurface_texture`, but takes the in-process surface reference
/// directly instead of a global IOSurface id lookup (capture surfaces are not global).
fn import_source_iosurface_texture(
    device: &MetalDevice,
    surface: &IOSurfaceRef,
    width: usize,
    height: usize,
) -> Option<Retained<MetalTexture>> {
    let descriptor = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::BGRA8Unorm,
            width,
            height,
            false,
        )
    };
    descriptor.setUsage(MTLTextureUsage::ShaderRead);
    device.newTextureWithDescriptor_iosurface_plane(&descriptor, surface, 0)
}

pub fn import_iosurface_texture(
    device: &MetalDevice,
    iosurface_id: u32,
    width: usize,
    height: usize,
) -> Option<Retained<MetalTexture>> {
    let surface = IOSurfaceRef::lookup(iosurface_id)?;
    // Metal's validation layer aborts the whole process (assert -> SIGABRT,
    // not a catchable error) when the descriptor disagrees with the
    // IOSurface's real geometry. The caller's dimensions ride frame metadata
    // and can be stale across a canvas resize — the preview -> recording
    // handoff recreates surfaces at new sizes while old metadata is still in
    // flight. The surface's own geometry is the only safe source of truth: a
    // mismatched frame presents scaled for one beat instead of killing the
    // app (observed as a recording-start crash in 0.9.52).
    let surface_width = surface.width();
    let surface_height = surface.height();
    if surface_width == 0 || surface_height == 0 {
        return None;
    }
    if surface_width != width || surface_height != height {
        eprintln!(
            "[videorc-native-preview] IOSurface {iosurface_id} is {surface_width}x{surface_height} but frame metadata says {width}x{height}; importing at surface geometry"
        );
    }
    let descriptor = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::BGRA8Unorm,
            surface_width,
            surface_height,
            false,
        )
    };
    descriptor.setUsage(MTLTextureUsage::ShaderRead);
    device.newTextureWithDescriptor_iosurface_plane(&descriptor, surface.as_ref(), 0)
}

// --- helpers ---

fn make_texture(
    device: &MetalDevice,
    width: usize,
    height: usize,
    usage: MTLTextureUsage,
) -> Option<Retained<MetalTexture>> {
    make_texture_with_format(device, width, height, MTLPixelFormat::BGRA8Unorm, usage)
}

fn make_texture_with_format(
    device: &MetalDevice,
    width: usize,
    height: usize,
    format: MTLPixelFormat,
    usage: MTLTextureUsage,
) -> Option<Retained<MetalTexture>> {
    let descriptor = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            format, width, height, false,
        )
    };
    descriptor.setUsage(usage);
    device.newTextureWithDescriptor(&descriptor)
}

/// Plan 233: one key pass, a full-quad draw of `pipeline` reading `inputs`
/// (fragment textures 0, 1, …) into the whole of `target`.
fn encode_key_pass(
    device: &MetalDevice,
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    pipeline: &ProtocolObject<dyn MTLRenderPipelineState>,
    inputs: &[&MetalTexture],
    target: &MetalTexture,
    params: &KeyParams,
) -> Result<(), ()> {
    let pass = MTLRenderPassDescriptor::new();
    let attachment = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
    attachment.setTexture(Some(target));
    attachment.setLoadAction(MTLLoadAction::DontCare);
    attachment.setStoreAction(MTLStoreAction::Store);
    let encoder = command_buffer
        .renderCommandEncoderWithDescriptor(&pass)
        .ok_or(())?;
    encoder.setRenderPipelineState(pipeline);
    let vertices = quad_vertices([0.0, 0.0, 1.0, 1.0]);
    let encoded = (|| {
        let vertices_ptr = NonNull::new(vertices.as_ptr() as *mut c_void)?;
        let buffer = unsafe {
            device.newBufferWithBytes_length_options(
                vertices_ptr,
                std::mem::size_of_val(&vertices),
                MTLResourceOptions::StorageModeShared,
            )
        }?;
        let params_ptr = NonNull::new(std::ptr::from_ref(params) as *mut c_void)?;
        unsafe {
            encoder.setVertexBuffer_offset_atIndex(Some(&buffer), 0, 0);
            for (slot, input) in inputs.iter().enumerate() {
                encoder.setFragmentTexture_atIndex(Some(*input), slot);
            }
            encoder.setFragmentBytes_length_atIndex(
                params_ptr,
                std::mem::size_of::<KeyParams>(),
                0,
            );
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 6);
        }
        Some(())
    })();
    encoder.endEncoding();
    encoded.ok_or(())
}

fn make_target_texture(
    device: &MetalDevice,
    width: usize,
    height: usize,
    retention_counters: Arc<MetalRetentionCounters>,
) -> Option<CachedTargetTexture> {
    make_iosurface_target_texture(device, width, height, retention_counters).or_else(|| {
        make_texture(
            device,
            width,
            height,
            MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
        )
        .map(|texture| CachedTargetTexture {
            texture,
            pixel_buffer: None,
            in_flight: Arc::new(AtomicUsize::new(0)),
            _retention: None,
        })
    })
}

fn make_iosurface_target_texture(
    device: &MetalDevice,
    width: usize,
    height: usize,
    retention_counters: Arc<MetalRetentionCounters>,
) -> Option<CachedTargetTexture> {
    let pixel_buffer = make_iosurface_bgra_pixel_buffer(width, height)?;
    let surface = CVPixelBufferGetIOSurface(Some(pixel_buffer.as_ref()))?;
    let descriptor = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::BGRA8Unorm,
            width,
            height,
            false,
        )
    };
    descriptor.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
    let texture =
        device.newTextureWithDescriptor_iosurface_plane(&descriptor, surface.as_ref(), 0)?;
    Some(CachedTargetTexture {
        texture,
        pixel_buffer: Some(pixel_buffer),
        in_flight: Arc::new(AtomicUsize::new(0)),
        _retention: Some(MetalRetentionLease::new(
            retention_counters,
            MetalRetentionKind::TargetRingSlot,
        )),
    })
}

fn make_iosurface_bgra_pixel_buffer(
    width: usize,
    height: usize,
) -> Option<CFRetained<CVPixelBuffer>> {
    #[allow(deprecated)]
    let iosurface_is_global_key = unsafe { objc2_io_surface::kIOSurfaceIsGlobal };
    // The helper-process preview host can only import by IOSurface id when the surface is
    // globally lookupable. A future Mach-port/native-addon handoff can remove this.
    let iosurface_properties = CFDictionary::<CFType, CFType>::from_slices(
        &[iosurface_is_global_key.as_ref()],
        &[CFBoolean::new(true).as_ref()],
    );
    let pixel_buffer_attributes = CFDictionary::<CFType, CFType>::from_slices(
        &[unsafe { kCVPixelBufferIOSurfacePropertiesKey }.as_ref()],
        &[iosurface_properties.as_ref()],
    );
    let mut pb: *mut CVPixelBuffer = std::ptr::null_mut();
    let ret = unsafe {
        CVPixelBufferCreate(
            None,
            width,
            height,
            kCVPixelFormatType_32BGRA,
            Some(pixel_buffer_attributes.as_ref()),
            NonNull::new(&mut pb)?,
        )
    };
    if ret != 0 {
        return None;
    }
    NonNull::new(pb).map(|ptr| unsafe { CFRetained::from_raw(ptr) })
}

#[cfg(test)]
pub(crate) fn make_test_iosurface_bgra_pixel_buffer(
    width: usize,
    height: usize,
) -> Option<CFRetained<CVPixelBuffer>> {
    make_iosurface_bgra_pixel_buffer(width, height)
}

fn clear_pass(texture: &MetalTexture, rgba: [f64; 4]) -> Retained<MTLRenderPassDescriptor> {
    let pass = MTLRenderPassDescriptor::new();
    let attachment = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
    attachment.setTexture(Some(texture));
    attachment.setLoadAction(MTLLoadAction::Clear);
    attachment.setClearColor(MTLClearColor {
        red: rgba[0],
        green: rgba[1],
        blue: rgba[2],
        alpha: rgba[3],
    });
    attachment.setStoreAction(MTLStoreAction::Store);
    pass
}

/// The compositor's shader library, compiled once per compositor.
fn build_library(device: &MetalDevice) -> Option<Retained<ProtocolObject<dyn MTLLibrary>>> {
    let source = NSString::from_str(SHADER_SOURCE);
    device
        .newLibraryWithSource_options_error(&source, None)
        .ok()
}

/// The scene pipeline on its own library (the preview present and probes).
fn build_pipeline(
    device: &MetalDevice,
    blending: bool,
) -> Option<Retained<ProtocolObject<dyn MTLRenderPipelineState>>> {
    let library = build_library(device)?;
    build_pipeline_from(
        device,
        &library,
        "f_main",
        blending,
        MTLPixelFormat::BGRA8Unorm,
    )
}

/// A compute pipeline of the kernel `kernel` (plan 233's key pass 1).
fn build_compute_pipeline(
    device: &MetalDevice,
    library: &ProtocolObject<dyn MTLLibrary>,
    kernel: &str,
) -> Option<Retained<ProtocolObject<dyn MTLComputePipelineState>>> {
    let function = library.newFunctionWithName(&NSString::from_str(kernel))?;
    device
        .newComputePipelineStateWithFunction_error(&function)
        .ok()
}

/// Mirrors the shader's KEY_REDUCE_WINDOW_SIDE: the camera texels a pass 1
/// threadgroup loads on a side (its tile × block + 4), which sizes its
/// threadgroup memory (5 KB, so several threadgroups share a core). A test
/// pins the two equal.
const KEY_REDUCE_WINDOW_SIDE: usize = 36;

/// The threadgroup's side in keyed texels for pass 1, at most 8 (64
/// threads): the window it loads must fit `KEY_REDUCE_WINDOW_SIDE` and its
/// threads the pipeline's limit.
fn key_reduce_tile(block: usize, max_threads: usize) -> usize {
    let by_window = (KEY_REDUCE_WINDOW_SIDE - 4) / block.max(1);
    let by_threads = (max_threads.max(1) as f64).sqrt().floor() as usize;
    by_window.min(by_threads).clamp(1, 8)
}

/// Plan 233 pass 1: `k_key_reduce` over the whole of `reduced`, reading the
/// camera.
fn encode_key_reduce(
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    pipeline: &ProtocolObject<dyn MTLComputePipelineState>,
    camera: &MetalTexture,
    reduced: &MetalTexture,
    guide: &MetalTexture,
    params: &KeyParams,
    block: usize,
) -> Result<(), ()> {
    let encoder = command_buffer.computeCommandEncoder().ok_or(())?;
    encoder.setComputePipelineState(pipeline);
    let tile = key_reduce_tile(block, pipeline.maxTotalThreadsPerThreadgroup());
    let encoded = match NonNull::new(std::ptr::from_ref(params) as *mut c_void) {
        Some(params_ptr) => {
            unsafe {
                encoder.setTexture_atIndex(Some(camera), 0);
                encoder.setTexture_atIndex(Some(reduced), 1);
                encoder.setTexture_atIndex(Some(guide), 2);
                encoder.setBytes_length_atIndex(params_ptr, std::mem::size_of::<KeyParams>(), 0);
            }
            encoder.dispatchThreadgroups_threadsPerThreadgroup(
                MTLSize {
                    width: reduced.width().div_ceil(tile),
                    height: reduced.height().div_ceil(tile),
                    depth: 1,
                },
                MTLSize {
                    width: tile,
                    height: tile,
                    depth: 1,
                },
            );
            Ok(())
        }
        None => Err(()),
    };
    encoder.endEncoding();
    encoded
}

/// A chain of cell kernels between the passes, one thread per cell: each
/// pipeline reads the texture before it (the first reads pass 1's `reduced`)
/// and writes its own cell grid. The speck cleanup is `k_speck_cover` (into
/// the kept cells), `k_speck_ring` (into the enclosed windows) and
/// `k_speck_drop` (into the dropped cells); the spill zone is `k_spill_cover`
/// (into the cell means) and `k_spill_blur` (into the smoothed means). One
/// serial compute encoder, so each dispatch sees the one before it.
fn encode_cell_passes(
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    pipelines: &[Retained<ProtocolObject<dyn MTLComputePipelineState>>],
    reduced: &MetalTexture,
    cells: &[Retained<MetalTexture>],
    params: &KeyParams,
) -> Result<(), ()> {
    let Some(params_ptr) = NonNull::new(std::ptr::from_ref(params) as *mut c_void) else {
        return Err(());
    };
    let (Some(first_cells), true) = (cells.first(), pipelines.len() == cells.len()) else {
        return Err(());
    };
    let encoder = command_buffer.computeCommandEncoder().ok_or(())?;
    let inputs = std::iter::once(reduced).chain(cells.iter().map(|cell| &**cell));
    let grid = MTLSize {
        width: first_cells.width().div_ceil(8),
        height: first_cells.height().div_ceil(8),
        depth: 1,
    };
    for ((pipeline, input), output) in pipelines.iter().zip(inputs).zip(cells.iter()) {
        encoder.setComputePipelineState(pipeline);
        unsafe {
            encoder.setTexture_atIndex(Some(input), 0);
            encoder.setTexture_atIndex(Some(output), 1);
            encoder.setBytes_length_atIndex(params_ptr, std::mem::size_of::<KeyParams>(), 0);
        }
        encoder.dispatchThreadgroups_threadsPerThreadgroup(
            grid,
            MTLSize {
                width: 8,
                height: 8,
                depth: 1,
            },
        );
    }
    encoder.endEncoding();
    Ok(())
}

/// Guided luma matte refinement's four cell kernels (`k_matte_cover`,
/// `k_matte_temporal`, `k_matte_ab`, `k_matte_blur`) in one serial compute
/// encoder. `cells` are the slot's four matte grids and `colour` its two
/// colour grids (`KeyedCameraTexture::matte_cells`, `matte_colour`): the
/// cover writes this frame's means into `cells[0]` and colour into
/// `colour[0]`; the temporal average writes `cells[2]` from them and the
/// previous frame's `cells[3]` and `colour[1]`; the fit reads `cells[2]`
/// into `cells[0]` and smooths it into `cells[1]`.
#[allow(clippy::too_many_arguments)]
fn encode_matte_passes(
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    pipelines: &[Retained<ProtocolObject<dyn MTLComputePipelineState>>; 4],
    camera: &MetalTexture,
    guide: &MetalTexture,
    reduced: &MetalTexture,
    specks: &MetalTexture,
    cells: &[Retained<MetalTexture>; 4],
    colour: &[Retained<MetalTexture>; 2],
    params: &KeyParams,
) -> Result<(), ()> {
    let Some(params_ptr) = NonNull::new(std::ptr::from_ref(params) as *mut c_void) else {
        return Err(());
    };
    let encoder = command_buffer.computeCommandEncoder().ok_or(())?;
    let grid = MTLSize {
        width: cells[0].width().div_ceil(8),
        height: cells[0].height().div_ceil(8),
        depth: 1,
    };
    let threads = MTLSize {
        width: 8,
        height: 8,
        depth: 1,
    };
    let params_len = std::mem::size_of::<KeyParams>();
    // Step 1: cell means of (guide luma, speck-cleaned alpha) and colour.
    encoder.setComputePipelineState(&pipelines[0]);
    unsafe {
        encoder.setTexture_atIndex(Some(guide), 0);
        encoder.setTexture_atIndex(Some(reduced), 1);
        encoder.setTexture_atIndex(Some(specks), 2);
        encoder.setTexture_atIndex(Some(&*cells[0]), 3);
        encoder.setTexture_atIndex(Some(camera), 4);
        encoder.setTexture_atIndex(Some(&*colour[0]), 5);
        encoder.setBytes_length_atIndex(params_ptr, params_len, 0);
    }
    encoder.dispatchThreadgroups_threadsPerThreadgroup(grid, threads);
    // Step 1b: the temporal average against the previous frame's.
    encoder.setComputePipelineState(&pipelines[1]);
    unsafe {
        encoder.setTexture_atIndex(Some(&*cells[0]), 0);
        encoder.setTexture_atIndex(Some(&*cells[3]), 1);
        encoder.setTexture_atIndex(Some(&*cells[2]), 2);
        encoder.setTexture_atIndex(Some(&*colour[0]), 3);
        encoder.setTexture_atIndex(Some(&*colour[1]), 4);
        encoder.setBytes_length_atIndex(params_ptr, params_len, 0);
    }
    encoder.dispatchThreadgroups_threadsPerThreadgroup(grid, threads);
    // Step 2: local linear coefficients (a, b), into the scratch grid.
    encoder.setComputePipelineState(&pipelines[2]);
    unsafe {
        encoder.setTexture_atIndex(Some(&*cells[2]), 0);
        encoder.setTexture_atIndex(Some(&*cells[0]), 1);
        encoder.setBytes_length_atIndex(params_ptr, params_len, 0);
    }
    encoder.dispatchThreadgroups_threadsPerThreadgroup(grid, threads);
    // Step 3: smoothed (mean_a, mean_b).
    encoder.setComputePipelineState(&pipelines[3]);
    unsafe {
        encoder.setTexture_atIndex(Some(&*cells[0]), 0);
        encoder.setTexture_atIndex(Some(&*cells[1]), 1);
        encoder.setBytes_length_atIndex(params_ptr, params_len, 0);
    }
    encoder.dispatchThreadgroups_threadsPerThreadgroup(grid, threads);
    encoder.endEncoding();
    Ok(())
}

/// A pipeline of `v_main` and the fragment function `fragment` into
/// `format`, blending straight alpha when `blending`.
fn build_pipeline_from(
    device: &MetalDevice,
    library: &ProtocolObject<dyn MTLLibrary>,
    fragment: &str,
    blending: bool,
    format: MTLPixelFormat,
) -> Option<Retained<ProtocolObject<dyn MTLRenderPipelineState>>> {
    let vertex = library.newFunctionWithName(&NSString::from_str("v_main"))?;
    let fragment = library.newFunctionWithName(&NSString::from_str(fragment))?;

    let descriptor = MTLRenderPipelineDescriptor::new();
    descriptor.setVertexFunction(Some(&vertex));
    descriptor.setFragmentFunction(Some(&fragment));
    let attachment = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
    attachment.setPixelFormat(format);
    if blending {
        // Straight-alpha source-over: overlay bitmaps are PNG-decoded and NOT
        // premultiplied, so the RGB factors scale by source alpha here.
        attachment.setBlendingEnabled(true);
        attachment.setSourceRGBBlendFactor(MTLBlendFactor::SourceAlpha);
        attachment.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        attachment.setSourceAlphaBlendFactor(MTLBlendFactor::One);
        attachment.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
    }

    device
        .newRenderPipelineStateWithDescriptor_error(&descriptor)
        .ok()
}

fn build_sampler(device: &MetalDevice) -> Option<Retained<ProtocolObject<dyn MTLSamplerState>>> {
    let descriptor = MTLSamplerDescriptor::new();
    descriptor.setMinFilter(MTLSamplerMinMagFilter::Nearest);
    descriptor.setMagFilter(MTLSamplerMinMagFilter::Nearest);
    device.newSamplerStateWithDescriptor(&descriptor)
}

fn build_preview_sampler(
    device: &MetalDevice,
) -> Option<Retained<ProtocolObject<dyn MTLSamplerState>>> {
    let descriptor = MTLSamplerDescriptor::new();
    descriptor.setMinFilter(MTLSamplerMinMagFilter::Linear);
    descriptor.setMagFilter(MTLSamplerMinMagFilter::Linear);
    device.newSamplerStateWithDescriptor(&descriptor)
}

fn encode_texture_present(
    device: &MetalDevice,
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    pipeline: &ProtocolObject<dyn MTLRenderPipelineState>,
    sampler: &ProtocolObject<dyn MTLSamplerState>,
    source: &MetalTexture,
    target: &MetalTexture,
    background: [f64; 4],
) -> Option<()> {
    let encoder = {
        let pass = clear_pass(target, background);
        command_buffer.renderCommandEncoderWithDescriptor(&pass)?
    };
    encoder.setRenderPipelineState(pipeline);
    unsafe { encoder.setFragmentSamplerState_atIndex(Some(sampler), 0) };
    // Aspect-safe present (plan 024 S3): contain the composited source in the
    // drawable instead of stretching to fill, so a transient source/drawable
    // aspect mismatch letterboxes rather than squeezes. Identical [0,0,1,1]
    // blit when the aspects agree (the steady state).
    let vertices = quad_vertices(contain_dest_rect(
        source.width(),
        source.height(),
        target.width(),
        target.height(),
    ));
    let buffer = unsafe {
        device.newBufferWithBytes_length_options(
            NonNull::new(vertices.as_ptr() as *mut c_void)?,
            std::mem::size_of_val(&vertices),
            MTLResourceOptions::StorageModeShared,
        )?
    };
    let params = FragParams {
        crop: [0.0; 4],
        mirror: 0.0,
        circle: 0.0,
        aspect: 1.0,
        radius: 0.0,
        layer: [1.0, 0.0, 0.0, 0.0],
        camera_look: [0.0, 1.0, 1.0, 0.0],
    };
    unsafe {
        encoder.setVertexBuffer_offset_atIndex(Some(&buffer), 0, 0);
        encoder.setFragmentTexture_atIndex(Some(source), 0);
        encoder.setFragmentBytes_length_atIndex(
            NonNull::new(std::ptr::addr_of!(params) as *mut c_void)?,
            std::mem::size_of::<FragParams>(),
            0,
        );
        encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 6);
    }
    encoder.endEncoding();
    Some(())
}

fn upload_bgra_to_texture(texture: &MetalTexture, source: &GpuSource<'_>) -> Option<()> {
    if source.bgra.len() < source.width.saturating_mul(source.height).saturating_mul(4) {
        return None;
    }
    let region = MTLRegion {
        origin: MTLOrigin { x: 0, y: 0, z: 0 },
        size: MTLSize {
            width: source.width,
            height: source.height,
            depth: 1,
        },
    };
    unsafe {
        texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
            region,
            0,
            NonNull::new(source.bgra.as_ptr() as *mut c_void)?,
            source.width * 4,
        );
    }
    Some(())
}

/// Two triangles (6 vertices) covering `dest` = (x, y, w, h) in top-left-origin [0,1]
/// space, each vertex packed as float4(ndc_x, ndc_y, u, v).
/// Fit a source of `src_w x src_h` into a `dst_w x dst_h` destination preserving
/// aspect (letterbox/pillarbox), returned as a normalized `[x, y, w, h]` dest
/// rect for `quad_vertices`. When the aspects agree this is `[0, 0, 1, 1]` — a
/// 1:1 full-drawable blit identical to the previous stretch-to-fill behavior.
///
/// Plan 024 S3: the preview present blitted with a fixed `[0,0,1,1]`, so a
/// transient mismatch between the compositor's frozen create-time target aspect
/// and the live drawable aspect (which tracks every bounds update) showed as a
/// ~3% horizontal stretch. Containing the source removes the stretch — a
/// mismatch shows as a correct letterbox for the fraction of a second before
/// the drawable conforms, never a squeeze.
fn contain_dest_rect(src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> [f32; 4] {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    let src_aspect = src_w as f64 / src_h as f64;
    let dst_aspect = dst_w as f64 / dst_h as f64;
    if (src_aspect - dst_aspect).abs() < 1e-4 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    if src_aspect > dst_aspect {
        // Source is wider: fit width, letterbox top/bottom.
        let h = (dst_aspect / src_aspect) as f32;
        [0.0, (1.0 - h) / 2.0, 1.0, h]
    } else {
        // Source is taller: fit height, pillarbox left/right.
        let w = (src_aspect / dst_aspect) as f32;
        [(1.0 - w) / 2.0, 0.0, w, 1.0]
    }
}

fn quad_vertices(dest: [f32; 4]) -> [f32; 24] {
    let [x, y, w, h] = dest;
    let x0 = 2.0 * x - 1.0;
    let x1 = 2.0 * (x + w) - 1.0;
    let y0 = 1.0 - 2.0 * y;
    let y1 = 1.0 - 2.0 * (y + h);
    [
        x0, y0, 0.0, 0.0, // top-left
        x0, y1, 0.0, 1.0, // bottom-left
        x1, y0, 1.0, 0.0, // top-right
        x1, y0, 1.0, 0.0, // top-right
        x0, y1, 0.0, 1.0, // bottom-left
        x1, y1, 1.0, 1.0, // bottom-right
    ]
}

/// [`quad_vertices`] for a turned quad (plan 168 S-B2): `corners` are the
/// source's top-left, top-right, bottom-left and bottom-right in top-left
/// origin [0,1] space; the triangles and UVs are the same as the
/// axis-aligned quad's, so the crop and every mask read the same `uv`.
fn quad_vertices_corners(corners: [[f32; 2]; 4]) -> [f32; 24] {
    let ndc = |[x, y]: [f32; 2]| [2.0 * x - 1.0, 1.0 - 2.0 * y];
    let [top_left, top_right, bottom_left, bottom_right] = corners.map(ndc);
    [
        top_left[0],
        top_left[1],
        0.0,
        0.0,
        bottom_left[0],
        bottom_left[1],
        0.0,
        1.0,
        top_right[0],
        top_right[1],
        1.0,
        0.0,
        top_right[0],
        top_right[1],
        1.0,
        0.0,
        bottom_left[0],
        bottom_left[1],
        0.0,
        1.0,
        bottom_right[0],
        bottom_right[1],
        1.0,
        1.0,
    ]
}

fn read_texture_bgra(texture: &MetalTexture, width: usize, height: usize) -> Vec<u8> {
    let bytes_per_row = width * 4;
    let mut out = vec![0u8; bytes_per_row * height];
    let region = MTLRegion {
        origin: MTLOrigin { x: 0, y: 0, z: 0 },
        size: MTLSize {
            width,
            height,
            depth: 1,
        },
    };
    if let Some(ptr) = NonNull::new(out.as_mut_ptr() as *mut c_void) {
        unsafe {
            texture.getBytes_bytesPerRow_fromRegion_mipmapLevel(ptr, bytes_per_row, region, 0);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_video::{CVPixelBufferGetHeight, CVPixelBufferGetWidth};

    // Plan 024 S3: aspect-safe present. Matching aspects = 1:1 full blit;
    // a mismatch letterboxes/pillarboxes and never stretches.
    #[test]
    fn contain_dest_rect_letterboxes_without_stretching() {
        // Identical aspect (16:9 into 16:9) — full-drawable, byte-for-byte the
        // old stretch-to-fill blit.
        assert_eq!(
            contain_dest_rect(1920, 1080, 1280, 720),
            [0.0, 0.0, 1.0, 1.0]
        );
        assert_eq!(
            contain_dest_rect(3840, 2160, 1920, 1080),
            [0.0, 0.0, 1.0, 1.0]
        );
        // Sub-threshold (<1e-4) aspect drift still counts as "matched" — a
        // hairline rounding difference must not paint a bar.
        assert_eq!(
            contain_dest_rect(1_000_000, 562_500, 1280, 720),
            [0.0, 0.0, 1.0, 1.0]
        );

        // Source WIDER than drawable (16:9 into 4:3) → letterbox top/bottom:
        // fitted height = (4/3)/(16/9) = 0.75, centered.
        let wide = contain_dest_rect(1920, 1080, 1024, 768);
        assert_eq!(wide[0], 0.0);
        assert!((wide[1] - 0.125).abs() < 1e-4);
        assert_eq!(wide[2], 1.0);
        assert!((wide[3] - 0.75).abs() < 1e-4);

        // Source TALLER than drawable (the reported case: ~15.47:9 screen into a
        // 16:9 drawable) → pillarbox left/right, width < 1, centered.
        let tall = contain_dest_rect(3456, 2234, 1280, 720);
        assert!(tall[0] > 0.0 && tall[0] < 0.5);
        assert_eq!(tall[1], 0.0);
        assert!(tall[2] > 0.0 && tall[2] < 1.0);
        assert_eq!(tall[3], 1.0);
        // Symmetric bars.
        assert!((tall[0] - (1.0 - tall[2]) / 2.0).abs() < 1e-6);

        // Degenerate dimensions never panic; fall back to full blit.
        assert_eq!(contain_dest_rect(0, 1080, 1280, 720), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(contain_dest_rect(1920, 1080, 0, 720), [0.0, 0.0, 1.0, 1.0]);
    }

    fn pixel(buf: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * width + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn metal_clear_renders_the_requested_colour_or_skips_without_a_gpu() {
        // Clear to opaque red → BGRA [0, 0, 255, 255].
        let Some(pixels) = metal_clear_probe(4, 4, [1.0, 0.0, 0.0, 1.0]) else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        assert_eq!(pixels.len(), 4 * 4 * 4);
        for chunk in pixels.chunks_exact(4) {
            assert_eq!(chunk, [0, 0, 255, 255]);
        }
    }

    #[test]
    fn bgra_to_yuv420p_matches_video_range_bt709() {
        // 4×4 solid red. BGRA red = [0, 0, 255, 255]. Video-range BT.709:
        // Y=63, U=102, V=240 (the recording colorimetry law — matches the
        // color.rs round-trip fixtures and the tagged bitstream).
        let red = [0u8, 0, 255, 255].repeat(16);
        let yuv = bgra_to_yuv420p(&red, 4, 4);
        assert_eq!(yuv.len(), 16 + 2 * 4); // Y(16) + U(4) + V(4)
        assert!(yuv[..16].iter().all(|&y| y == 63), "Y plane");
        assert!(yuv[16..20].iter().all(|&u| u == 102), "U plane");
        assert!(yuv[20..24].iter().all(|&v| v == 240), "V plane");
    }

    #[test]
    fn source_zerocopy_defaults_on_with_falsey_escape_hatch() {
        assert!(source_zerocopy_enabled_from_env(None));
        assert!(source_zerocopy_enabled_from_env(Some("1")));
        assert!(source_zerocopy_enabled_from_env(Some("true")));
        assert!(source_zerocopy_enabled_from_env(Some("yes")));
        assert!(source_zerocopy_enabled_from_env(Some("on")));

        assert!(!source_zerocopy_enabled_from_env(Some("0")));
        assert!(!source_zerocopy_enabled_from_env(Some("false")));
        assert!(!source_zerocopy_enabled_from_env(Some("off")));
        assert!(!source_zerocopy_enabled_from_env(Some("no")));
    }

    #[test]
    fn metal_scene_compositor_is_send() {
        // The async compositor loop holds this across await points.
        fn assert_send<T: Send>() {}
        assert_send::<MetalSceneCompositor>();
    }

    #[test]
    fn metal_scene_compositor_composes_a_full_frame_source_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // A 2×2 solid-red source filling a 4×4 frame → all red → YUV (76,85,255).
        let red = [0u8, 0, 255, 255].repeat(4);
        let sources = [GpuSource {
            kind: GpuSourceKind::TestPattern,
            bgra: &red,
            content_key: None,
            iosurface: None,
            pixel_buffer: None,
            texture: None,
            width: 2,
            height: 2,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        }];
        let yuv = compositor.compose_yuv420p(4, 4, &sources).unwrap();
        assert_eq!(yuv.len(), 16 + 2 * 4);
        assert!(yuv[..16].iter().all(|&y| y == 63), "Y plane red");
        assert!(yuv[16..20].iter().all(|&u| u == 102), "U plane red");
    }

    #[test]
    fn blend_source_composites_straight_alpha_over_the_frame_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // The caption-bar regression: the overlay PNG is straight-alpha, mostly
        // transparent. A blend quad must show the frame through alpha-0 texels
        // (they used to overwrite the stream as an opaque black box), land
        // opaque texels verbatim, and mix half-alpha texels.
        let overlay = [
            0u8, 0, 0, 0, // transparent
            0, 0, 255, 255, // opaque red
            0, 0, 255, 128, // half-alpha red
            0, 0, 0, 0, // transparent
        ];
        let mut source = full_frame(&overlay, 4, 1, false, SourceMask::None, [0.0; 4]);
        source.blend = true;
        let px = compositor
            .compose_bgra(4, 1, [0.0, 1.0, 0.0, 1.0], &[source])
            .unwrap();
        assert_eq!(
            pixel(&px, 4, 0, 0)[..3],
            [0, 255, 0],
            "alpha-0 texel keeps the green frame"
        );
        assert_eq!(
            pixel(&px, 4, 1, 0)[..3],
            [0, 0, 255],
            "opaque texel lands verbatim"
        );
        let mixed = pixel(&px, 4, 2, 0);
        assert!(
            mixed[2] >= 126 && mixed[2] <= 130 && mixed[1] >= 125 && mixed[1] <= 129,
            "half-alpha texel blends red over green, got {mixed:?}"
        );
        assert_eq!(
            pixel(&px, 4, 3, 0)[..3],
            [0, 255, 0],
            "alpha-0 texel keeps the green frame"
        );
    }

    #[test]
    fn non_blend_source_keeps_the_opaque_overwrite_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // Capture sources keep the historical overwrite: their alpha channels
        // are not trustworthy, so an alpha-0 texel still replaces the frame.
        let overlay = [0u8, 0, 0, 0];
        let source = full_frame(&overlay, 1, 1, false, SourceMask::None, [0.0; 4]);
        let px = compositor
            .compose_bgra(1, 1, [0.0, 1.0, 0.0, 1.0], &[source])
            .unwrap();
        assert_eq!(pixel(&px, 1, 0, 0)[..3], [0, 0, 0]);
    }

    /// Pure-green key DIRECTION (unit CbCr vector) with angles in radians —
    /// the same -85/-107 coefficient family the Rust reference keyer uses.
    fn green_key(max_angle_deg: f32, band_deg: f32, spill: f32) -> GpuChromaKey {
        let cb = -85.0_f32 * 255.0 / 256.0;
        let cr = -107.0_f32 * 255.0 / 256.0;
        let length = (cb * cb + cr * cr).sqrt();
        GpuChromaKey {
            key_dir_cb: cb / length,
            key_dir_cr: cr / length,
            max_angle_rad: max_angle_deg.to_radians(),
            band_rad: band_deg.to_radians(),
            spill,
            spill_is_blue: false,
            kept_uv: CHROMA_KEY_KEEP_ALL_UV,
        }
    }

    /// One BGRA tone keyed over a BLUE frame. A 1×1 texture, so the key's
    /// neighbourhood (plan 229, clamped at the edge) is the tone itself.
    fn keyed_tone(
        compositor: &mut MetalSceneCompositor,
        bgra: [u8; 4],
        key: GpuChromaKey,
    ) -> [u8; 4] {
        let mut source = full_frame(&bgra, 1, 1, false, SourceMask::None, [0.0; 4]);
        source.blend = true;
        source.chroma_key = Some(key);
        let px = compositor
            .compose_bgra(1, 1, [0.0, 0.0, 1.0, 1.0], &[source])
            .unwrap();
        pixel(&px, 1, 0, 0)
    }

    #[test]
    fn chroma_key_quad_keys_green_and_keeps_foreground_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // BGRA tones: a REALISTIC shadowed screen tone (the 0.9.39 model
        // failed exactly here), red (kept), a desaturated screen tone in the
        // saturation-floor ramp (partial), grey (kept). Over a BLUE frame.
        let key = green_key(24.0, 4.8, 0.0);
        assert_eq!(
            keyed_tone(&mut compositor, [40, 100, 30, 255], key)[..3],
            [255, 0, 0],
            "shadowed REAL screen tone keys with defaults (the 0.9.39 bug)"
        );
        assert_eq!(
            keyed_tone(&mut compositor, [0, 0, 255, 255], key)[..3],
            [0, 0, 255],
            "red survives"
        );
        // Reference alpha for (100,135,100) is ~55/255 (saturation 18.7 in
        // the 14..20 ramp): out ≈ src*0.22 + blue*0.78 → BGRA ≈ (221, 30, 22).
        let partial = keyed_tone(&mut compositor, [100, 135, 100, 255], key);
        assert!(
            partial[0] > 190 && partial[0] < 245 && partial[1] > 15 && partial[1] < 60,
            "saturation-ramp tone blends fractionally over blue, got {partial:?}"
        );
        assert_eq!(
            keyed_tone(&mut compositor, [128, 128, 128, 255], key)[..3],
            [128, 128, 128],
            "grey survives untouched"
        );
    }

    #[test]
    fn chroma_key_spill_clamps_the_green_fringe_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // A green-contaminated foreground pixel far from the key: kept, but
        // full spill suppression clamps G down to max(R, B) = 100.
        let camera = [80u8, 200, 100, 255]; // BGRA: r=100 g=200 b=80
        let mut source = full_frame(&camera, 1, 1, false, SourceMask::None, [0.0; 4]);
        source.blend = true;
        // Narrow 5-degree cone: this green-dominant tone sits ~8.5 degrees
        // off the key direction, so it is KEPT — and only despilled.
        source.chroma_key = Some(green_key(5.0, 0.0, 1.0));
        let px = compositor
            .compose_bgra(1, 1, [0.0, 0.0, 0.0, 1.0], &[source])
            .unwrap();
        let out = pixel(&px, 1, 0, 0);
        assert!(
            out[1] >= 98 && out[1] <= 102,
            "spill clamps green toward max(r, b), got {out:?}"
        );
        assert_eq!(out[0], 80, "blue untouched");
        assert_eq!(out[2], 100, "red untouched");
    }

    #[test]
    fn chroma_key_composes_with_the_circle_mask_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // A red quad with circle mask + keying: corners are discarded by the
        // mask, the center survives the key — both treatments in one pass.
        let out = 8usize;
        let red = [0u8, 0, 255, 255].repeat(2 * 2);
        let mut source = full_frame(&red, 2, 2, false, SourceMask::Circle, [0.0; 4]);
        source.blend = true;
        source.chroma_key = Some(green_key(24.0, 4.8, 0.1));
        let px = compositor
            .compose_bgra(out, out, [0.0, 0.0, 1.0, 1.0], &[source])
            .unwrap();
        assert_eq!(pixel(&px, out, 4, 4)[..3], [0, 0, 255], "center red kept");
        assert_eq!(
            pixel(&px, out, 0, 0)[..3],
            [255, 0, 0],
            "corner masked to the blue frame"
        );
    }

    /// Plan 227: the owner's deep-shadowed screen keys and the near-black
    /// subject (t-shirt, mic arm) stays, through the real shader.
    #[test]
    fn chroma_key_keys_the_shadowed_screen_and_keeps_near_black_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // BGRA tones over a BLUE frame.
        let key = green_key(24.0, 4.8, 0.0);
        for (label, bgra, expected) in [
            (
                "deep shadow (rgb 1,23,6) keys",
                [6u8, 23, 1, 255],
                [255u8, 0, 0],
            ),
            ("shadow (rgb 0,26,9) keys", [9, 26, 0, 255], [255, 0, 0]),
            (
                "black t-shirt (rgb 27,23,25) kept",
                [25, 23, 27, 255],
                [25, 23, 27],
            ),
            ("mic arm (rgb 6,9,6) kept", [6, 9, 6, 255], [6, 9, 6]),
        ] {
            assert_eq!(
                keyed_tone(&mut compositor, bgra, key)[..3],
                expected,
                "{label}"
            );
        }
    }

    /// Plan 229, the owner's "snow": a 2×2 speck of real screen texels that
    /// key only part way alone (rgb 9,107,53 is 25° from the key), in the
    /// lit screen around it (rgb 21,124,55), keys fully through the real
    /// shader; the same speck as a whole frame stays part way.
    #[test]
    fn chroma_key_keys_a_speck_with_the_screen_around_it_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let key = green_key(24.0, 4.8, 0.0);
        let screen = [55u8, 124, 21, 255];
        let speck = [53u8, 107, 9, 255];
        // Alone it blends about a quarter of the way over the blue frame
        // (reference alpha 62/255).
        let alone = keyed_tone(&mut compositor, speck, key);
        assert!(
            alone[0] < 240 && alone[1] > 10,
            "the speck alone stays part way, got {alone:?}"
        );

        let size = 9usize;
        let camera: Vec<u8> = (0..size * size)
            .flat_map(|index| {
                let (x, y) = (index % size, index / size);
                if (4..6).contains(&x) && (4..6).contains(&y) {
                    speck
                } else {
                    screen
                }
            })
            .collect();
        let mut source = full_frame(&camera, size, size, false, SourceMask::None, [0.0; 4]);
        source.blend = true;
        source.chroma_key = Some(key);
        let px = compositor
            .compose_bgra(size, size, [0.0, 0.0, 1.0, 1.0], &[source])
            .unwrap();
        for (x, y) in [(4, 4), (5, 4), (4, 5), (5, 5), (0, 0), (8, 8)] {
            assert_eq!(
                pixel(&px, size, x, y)[..3],
                [255, 0, 0],
                "texel ({x}, {y}) keys to the blue frame"
            );
        }
    }

    /// Plan 227 B: Hide edges keys out everything outside the kept box, in
    /// SOURCE uv, so a mirrored quad hides the source's right column on the
    /// canvas's left.
    #[test]
    fn chroma_key_hide_edges_follow_the_source_through_a_mirror_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let red = [0u8, 0, 255, 255].repeat(4);
        let mut source = full_frame(&red, 4, 1, false, SourceMask::None, [0.0; 4]);
        source.blend = true;
        let mut key = green_key(24.0, 4.8, 0.0);
        key.kept_uv = [0.25, 0.0, 1.0, 1.0];
        source.chroma_key = Some(key);
        let px = compositor
            .compose_bgra(4, 1, [0.0, 0.0, 1.0, 1.0], &[source])
            .unwrap();
        assert_eq!(
            pixel(&px, 4, 0, 0)[..3],
            [255, 0, 0],
            "source column 0 hidden"
        );
        assert_eq!(pixel(&px, 4, 1, 0)[..3], [0, 0, 255], "column 1 kept");

        source.mirror = true;
        let px = compositor
            .compose_bgra(4, 1, [0.0, 0.0, 1.0, 1.0], &[source])
            .unwrap();
        assert_eq!(
            pixel(&px, 4, 3, 0)[..3],
            [255, 0, 0],
            "mirrored: hidden on the right"
        );
        assert_eq!(pixel(&px, 4, 0, 0)[..3], [0, 0, 255], "mirrored: left kept");
    }

    /// Plan 233: the draw shader has no key branch; the key pass keys.
    #[test]
    fn f_main_has_no_key_branch() {
        let start = SHADER_SOURCE
            .find("fragment float4 f_main(")
            .expect("f_main in the shader");
        let rest = &SHADER_SOURCE[start..];
        // The function ends at its first closing brace in column 0.
        let end = rest.find("\n}\n").map_or(rest.len(), |at| at + 3);
        let f_main = &rest[..end];
        assert!(
            !f_main.contains("chroma_key") && !f_main.contains("acos"),
            "f_main keys:\n{f_main}"
        );
        assert!(
            SHADER_SOURCE.contains(&format!(
                "constant int KEY_REDUCE_WINDOW_SIDE = {KEY_REDUCE_WINDOW_SIDE};"
            )),
            "the host's window side mirrors the shader's"
        );
        // The tile fits the window and the thread limit: a 4K camera in the
        // Large slot (block 4) runs 8×8 threads over a 36-texel window.
        assert_eq!(key_reduce_tile(4, 1024), 8);
        assert_eq!(key_reduce_tile(1, 1024), 8);
        assert_eq!(key_reduce_tile(1, 16), 4);
        assert_eq!(key_reduce_tile(8, 1024), 4);
        assert_eq!(key_reduce_tile(32, 1024), 1);
        for pass in [
            "kernel void k_key_reduce(",
            "kernel void k_speck_cover(",
            "kernel void k_speck_ring(",
            "kernel void k_speck_drop(",
            "kernel void k_matte_cover(",
            "kernel void k_matte_temporal(",
            "kernel void k_matte_ab(",
            "kernel void k_matte_blur(",
            "fragment float4 f_key_finish(",
        ] {
            assert!(SHADER_SOURCE.contains(pass), "{pass} missing");
        }
    }

    /// Plan 233: a keyed camera is keyed once per frame, key and level. The
    /// next compose of the same frame draws the kept texture; a new key or
    /// a new frame keys again; the picture is the same either way.
    #[test]
    fn keyed_camera_texture_is_reused_while_the_frame_and_key_hold_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // A 4×4 camera: green screen on the left half, red on the right.
        let camera: Vec<u8> = (0..16)
            .flat_map(|index| {
                if index % 4 < 2 {
                    [0u8, 255, 0, 255]
                } else {
                    [0, 0, 255, 255]
                }
            })
            .collect();
        let mut source = full_frame(&camera, 4, 4, false, SourceMask::None, [0.0; 4]);
        source.kind = GpuSourceKind::Camera;
        source.blend = true;
        source.chroma_key = Some(green_key(24.0, 4.8, 0.1));
        source.content_key = Some(GpuSourceContentKey {
            namespace: 4,
            revision: 1,
            variant: 0,
        });
        let compose = |compositor: &mut MetalSceneCompositor, source: &GpuSource<'_>| {
            let output = compositor
                .compose_bgra_with_timings(4, 4, [0.0, 0.0, 1.0, 1.0], &[*source])
                .expect("metal compose");
            (output.timings.keyed_camera_passes, output.bgra)
        };
        let (passes, first) = compose(&mut compositor, &source);
        assert_eq!(passes, 1, "the first compose keys");
        assert_eq!(
            pixel(&first, 4, 0, 0)[..3],
            [255, 0, 0],
            "green keys to blue"
        );
        assert_eq!(pixel(&first, 4, 3, 3)[..3], [0, 0, 255], "red stays");
        let (passes, second) = compose(&mut compositor, &source);
        assert_eq!(passes, 0, "the same frame and key draw the kept texture");
        assert_eq!(second, first);
        let mut respilled = source;
        respilled.chroma_key = Some(green_key(24.0, 4.8, 0.2));
        assert_eq!(
            compose(&mut compositor, &respilled).0,
            1,
            "a new key keys again"
        );
        let mut next_frame = source;
        next_frame.content_key = Some(GpuSourceContentKey {
            namespace: 4,
            revision: 2,
            variant: 0,
        });
        assert_eq!(
            compose(&mut compositor, &next_frame).0,
            1,
            "a new frame keys again"
        );
        let mut unkeyed_frame = source;
        unkeyed_frame.content_key = None;
        assert_eq!(
            compose(&mut compositor, &unkeyed_frame).0,
            1,
            "a frame without a content key keys every compose"
        );
    }

    /// W282: a keyed camera's matte averages with its history only while the
    /// slot keys the same camera's next frame under the same key, look,
    /// level and size. Every other change starts it afresh: a new camera
    /// capture or another camera (the content key's variant), the key
    /// turned off or a placeholder at its layer, the camera moving to another
    /// layer (a scene background turned on or off), a parked leg
    /// (`release_capture_imports`), and a compose whose command buffer never
    /// ran.
    #[test]
    fn keyed_camera_matte_history_follows_one_camera_and_resets_on_every_change_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // 720×720: a 1-texel guided matte cell at level 0.
        const SIDE: usize = 720;
        let camera: Vec<u8> = (0..SIDE * SIDE)
            .flat_map(|index| {
                if index % SIDE < SIDE / 2 {
                    [0u8, 255, 0, 255]
                } else {
                    [0, 0, 255, 255]
                }
            })
            .collect();
        let wall = vec![128u8; SIDE * SIDE * 4];
        let mut base = full_frame(&camera, SIDE, SIDE, false, SourceMask::None, [0.0; 4]);
        base.kind = GpuSourceKind::Camera;
        base.blend = true;
        base.chroma_key = Some(green_key(24.0, 4.8, 0.1));
        let background = full_frame(&wall, SIDE, SIDE, false, SourceMask::None, [0.0; 4]);
        let mut revision = 0u64;
        let mut frame = |variant: u64| {
            revision += 1;
            let mut source = base;
            source.content_key = Some(GpuSourceContentKey {
                namespace: 4,
                revision,
                variant,
            });
            source
        };
        let compose =
            |compositor: &mut MetalSceneCompositor, out: usize, sources: &[GpuSource<'_>]| {
                compositor
                    .compose_bgra(out, out, [0.0, 0.0, 0.0, 1.0], sources)
                    .expect("metal compose");
            };
        let history = |compositor: &MetalSceneCompositor, index: usize| {
            compositor.keyed_camera_history(index)
        };

        compose(&mut compositor, SIDE, &[frame(0)]);
        assert_eq!(
            history(&compositor, 0),
            Some(false),
            "the first frame has no history"
        );
        compose(&mut compositor, SIDE, &[frame(0)]);
        assert_eq!(
            history(&compositor, 0),
            Some(true),
            "the next frame averages"
        );

        compose(&mut compositor, SIDE, &[frame(1)]);
        assert_eq!(
            history(&compositor, 0),
            Some(false),
            "another capture or camera starts afresh"
        );
        compose(&mut compositor, SIDE, &[frame(1)]);
        assert_eq!(history(&compositor, 0), Some(true), "and then averages");
        compose(&mut compositor, SIDE, &[frame(0)]);
        assert_eq!(
            history(&compositor, 0),
            Some(true),
            "a cut back finds the first camera's own history"
        );
        compositor.parked_keyed_cameras[0].0 -= PARKED_KEY_HISTORY_MAX_AGE * 2;
        compose(&mut compositor, SIDE, &[frame(1)]);
        assert_eq!(
            history(&compositor, 0),
            Some(false),
            "a history from too long ago is not averaged"
        );

        let mut placeholder = frame(1);
        placeholder.chroma_key = None;
        placeholder.blend = false;
        placeholder.content_key = None;
        compose(&mut compositor, SIDE, &[placeholder]);
        assert_eq!(
            history(&compositor, 0),
            None,
            "a placeholder drops the slot"
        );
        compose(&mut compositor, SIDE, &[frame(1)]);
        assert_eq!(
            history(&compositor, 0),
            Some(false),
            "the key back after a placeholder"
        );
        let mut unkeyed = frame(1);
        unkeyed.chroma_key = None;
        unkeyed.blend = false;
        compose(&mut compositor, SIDE, &[unkeyed]);
        assert_eq!(
            history(&compositor, 0),
            None,
            "the key turned off drops the slot"
        );
        compose(&mut compositor, SIDE, &[frame(1)]);
        assert_eq!(
            history(&compositor, 0),
            Some(false),
            "the key turned back on"
        );

        compose(&mut compositor, SIDE, &[frame(1)]);
        compose(&mut compositor, SIDE, &[background, frame(1)]);
        assert_eq!(
            history(&compositor, 0),
            None,
            "the background's layer holds no keyed slot"
        );
        assert_eq!(
            history(&compositor, 1),
            Some(false),
            "the camera on a new layer"
        );
        compose(&mut compositor, SIDE, &[background, frame(1)]);
        assert_eq!(history(&compositor, 1), Some(true));
        compose(&mut compositor, SIDE, &[frame(1)]);
        assert_eq!(
            history(&compositor, 0),
            Some(false),
            "back on layer 0, the camera does not inherit the layer's old history"
        );

        let mut rekeyed = frame(1);
        rekeyed.chroma_key = Some(green_key(30.0, 4.8, 0.1));
        compose(&mut compositor, SIDE, &[rekeyed]);
        assert_eq!(history(&compositor, 0), Some(false), "a new key");
        let mut looked = frame(1);
        looked.chroma_key = rekeyed.chroma_key;
        looked.camera_look = Some([0.1, 1.0, 1.0]);
        compose(&mut compositor, SIDE, &[looked]);
        assert_eq!(history(&compositor, 0), Some(false), "a new look");
        let mut smaller = frame(1);
        smaller.chroma_key = rekeyed.chroma_key;
        smaller.camera_look = looked.camera_look;
        compose(&mut compositor, SIDE / 2, &[smaller]);
        assert_eq!(
            history(&compositor, 0),
            Some(false),
            "a smaller slot keys at a reduced level, afresh"
        );
        let mut again = frame(1);
        again.chroma_key = rekeyed.chroma_key;
        again.camera_look = looked.camera_look;
        compose(&mut compositor, SIDE, &[again]);
        assert_eq!(history(&compositor, 0), Some(false), "a new level");

        compositor.release_capture_imports();
        assert_eq!(history(&compositor, 0), None, "a parked leg drops the slot");

        let mut next = frame(1);
        next.chroma_key = rekeyed.chroma_key;
        next.camera_look = looked.camera_look;
        compose(&mut compositor, SIDE, &[next]);
        let mut failed = frame(1);
        failed.chroma_key = rekeyed.chroma_key;
        failed.camera_look = looked.camera_look;
        compositor.force_next_render_encoder_failure();
        assert!(
            compositor
                .compose_bgra(SIDE, SIDE, [0.0, 0.0, 0.0, 1.0], &[failed])
                .is_none(),
            "the forced failure fails the compose"
        );
        assert_eq!(
            history(&compositor, 0),
            None,
            "a compose that never ran drops the slot"
        );
        let mut after = frame(1);
        after.chroma_key = rekeyed.chroma_key;
        after.camera_look = looked.camera_look;
        compose(&mut compositor, SIDE, &[after]);
        assert_eq!(
            history(&compositor, 0),
            Some(false),
            "and the next frame starts afresh"
        );
    }

    /// Plan 233 D2 a: a keyed camera is keyed at the power-of-two level just
    /// above its slot, into a texture of that size, and drawn with one
    /// bilinear tap: a 16×16 green-and-red camera in a 4×4 slot is level 2
    /// and reads as its honest average, with no green on the join.
    #[test]
    fn keyed_camera_reduces_to_the_level_above_its_slot_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        // 16×16: screen green on the left 8 columns, red on the right 8.
        let camera: Vec<u8> = (0..256)
            .flat_map(|index| {
                if index % 16 < 8 {
                    [30u8, 150, 40, 255]
                } else {
                    [0, 0, 255, 255]
                }
            })
            .collect();
        let mut source = full_frame(&camera, 16, 16, false, SourceMask::None, [0.0; 4]);
        source.kind = GpuSourceKind::Camera;
        source.blend = true;
        source.chroma_key = Some(green_key(24.0, 4.8, 0.1));
        let px = compositor
            .compose_bgra(4, 4, [0.0, 0.0, 1.0, 1.0], &[source])
            .expect("metal compose");
        assert_eq!(
            compositor.keyed_camera_level_and_size(0),
            Some((2, 4, 4)),
            "16 texels into 4 pixels is level 2, a 4×4 keyed texture"
        );
        for y in 0..4 {
            assert_eq!(pixel(&px, 4, 0, y)[..3], [255, 0, 0], "screen keys to blue");
            assert_eq!(pixel(&px, 4, 3, y)[..3], [0, 0, 255], "red stays");
            for x in 0..4 {
                let [b, g, r, _] = pixel(&px, 4, x, y);
                assert!(
                    i16::from(g) <= i16::from(r.max(b)) + 8,
                    "no green on the join at ({x}, {y}): {:?}",
                    [r, g, b]
                );
            }
        }
    }

    #[test]
    fn metal_scene_compositor_reuses_same_size_target_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let src = vec![255u8; 8 * 8 * 4];
        let sources = [full_frame(&src, 8, 8, false, SourceMask::None, [0.0; 4])];

        compositor.compose_yuv420p(16, 16, &sources).unwrap();
        assert_eq!(compositor.cached_target_size(), Some((16, 16)));
        compositor.compose_yuv420p(16, 16, &sources).unwrap();
        assert_eq!(compositor.cached_target_size(), Some((16, 16)));
        compositor.compose_yuv420p(32, 16, &sources).unwrap();
        assert_eq!(compositor.cached_target_size(), Some((32, 16)));
    }

    #[test]
    fn metal_scene_compositor_uses_iosurface_backed_target_when_available_or_falls_back() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let red = [0u8, 0, 255, 255];
        let sources = [full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4])];

        let pixels = compositor
            .compose_bgra(4, 4, [0.0, 0.0, 0.0, 1.0], &sources)
            .expect("compose into cached target");

        assert_eq!(pixel(&pixels, 4, 0, 0), [0, 0, 255, 255]);
        assert_eq!(pixel(&pixels, 4, 3, 3), [0, 0, 255, 255]);
        if let Some(target) = compositor.latest_target() {
            if compositor.cached_target_is_iosurface_backed() {
                assert!(
                    target.texture.iosurface().is_some(),
                    "cached target should expose its IOSurface"
                );
            } else {
                eprintln!("skipping: IOSurface-backed render target unavailable on this device");
            }
        }
    }

    #[test]
    fn metal_scene_compositor_exports_retained_target_pixel_buffer_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let red = [0u8, 0, 255, 255];
        let sources = [full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4])];

        assert!(compositor.latest_target_pixel_buffer().is_none());
        compositor
            .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &sources)
            .expect("compose into cached target");
        let Some(target) = compositor.latest_target_pixel_buffer() else {
            eprintln!("skipping: IOSurface-backed render target unavailable on this device");
            return;
        };

        assert_eq!(target.width(), 8);
        assert_eq!(target.height(), 4);
        assert!(target.has_iosurface(), "target should retain its IOSurface");
        let pixel_buffer = target.into_pixel_buffer();
        assert_eq!(CVPixelBufferGetWidth(&pixel_buffer), 8);
        assert_eq!(CVPixelBufferGetHeight(&pixel_buffer), 4);
        assert!(CVPixelBufferGetIOSurface(Some(&pixel_buffer)).is_some());
    }

    // PT3 regression (preview res/tearing plan): the target must ROTATE
    // across composes so the helper process never presents a surface the next
    // render is writing into (cross-process queues have no implicit ordering
    // — a single reused surface tore on moving content).
    #[test]
    fn metal_scene_compositor_rotates_target_ring_across_composes_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let red = [0u8, 0, 255, 255];
        let sources = [full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4])];

        let mut exported_ids = Vec::new();
        for _ in 0..(TARGET_RING_SIZE * 2) {
            compositor
                .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &sources)
                .expect("compose into ring target");
            let Some(target) = compositor.latest_target_pixel_buffer() else {
                eprintln!("skipping: IOSurface-backed render target unavailable on this device");
                return;
            };
            exported_ids.push(target.iosurface_id());
        }

        let ring_ids = compositor.target_ring_iosurface_ids();
        assert_eq!(ring_ids.len(), TARGET_RING_SIZE);
        assert!(
            ring_ids.iter().all(Option::is_some),
            "every ring slot should be IOSurface-backed: {ring_ids:?}"
        );

        // Consecutive frames never export the same surface...
        for pair in exported_ids.windows(2) {
            assert_ne!(
                pair[0], pair[1],
                "consecutive exports must differ: {exported_ids:?}"
            );
        }
        // ...and the ring wraps: frame N and frame N+RING share a slot.
        assert_eq!(exported_ids[0], exported_ids[TARGET_RING_SIZE]);

        // A size change rebuilds the ring rather than stretching stale slots.
        compositor
            .compose_bgra(16, 8, [0.0, 0.0, 0.0, 1.0], &sources)
            .expect("compose after resize");
        assert_eq!(compositor.cached_target_size(), Some((16, 8)));
        assert_eq!(compositor.target_ring_iosurface_ids().len(), 1);
    }

    #[test]
    fn ring_never_reuses_a_slot_held_by_an_in_flight_encode_or_skips() {
        // The 0.9.44 regression: an uncapped encoder pipeline held >2 ring
        // slots and `ensure_target_texture` cycled into them anyway,
        // scribbling over frames mid-encode. With the in-flight guard the
        // ring must route around held slots (growing if necessary) and only
        // hand them back once the guard drops.
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let red = [0u8, 0, 255, 255];
        let sources = [full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4])];

        // Hold guards on two consecutive composed frames, like an encoder
        // with two frames in flight.
        let mut held = Vec::new();
        for _ in 0..2 {
            compositor
                .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &sources)
                .expect("compose into ring target");
            let Some(target) = compositor.latest_target_pixel_buffer() else {
                eprintln!("skipping: IOSurface-backed render target unavailable on this device");
                return;
            };
            held.push((target.iosurface_id(), target.begin_in_flight(), target));
        }
        let held_ids: Vec<_> = held.iter().map(|(id, _, _)| *id).collect();

        // Twice around the (grown) ring: no compose may land on a held slot.
        for _ in 0..(TARGET_RING_MAX_SIZE * 2) {
            compositor
                .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &sources)
                .expect("compose must keep succeeding while slots are held");
            let exported = compositor
                .latest_target_pixel_buffer()
                .and_then(|target| target.iosurface_id());
            assert!(
                !held_ids.contains(&exported),
                "compose landed on a slot held by an in-flight encode: {exported:?} in {held_ids:?}"
            );
        }

        // Releasing the guards returns the slots to the rotation.
        drop(held);
        let mut seen = Vec::new();
        for _ in 0..(TARGET_RING_MAX_SIZE * 2) {
            compositor
                .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &sources)
                .expect("compose after guards released");
            seen.push(
                compositor
                    .latest_target_pixel_buffer()
                    .and_then(|target| target.iosurface_id()),
            );
        }
        assert!(
            held_ids.iter().any(|id| seen.contains(id)),
            "released slots should rejoin the rotation: held {held_ids:?}, saw {seen:?}"
        );
        let retention = compositor.retention_snapshot();
        assert_eq!(retention.encoder_in_flight_target_refs_live_count, 0);
        assert_eq!(retention.encoder_in_flight_target_refs_peak_count, 2);
        assert!(retention.target_ring_slots_live_count <= TARGET_RING_MAX_SIZE as u64);
        assert_eq!(
            retention.target_ring_slots_ceiling,
            TARGET_RING_MAX_SIZE as u64
        );
    }

    #[test]
    fn target_ring_and_encoder_retention_reach_but_never_exceed_five_slots_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            return;
        };
        let red = [0u8, 0, 255, 255];
        let sources = [full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4])];
        let counters = compositor.retention_counters.clone();
        let mut held = Vec::new();
        for _ in 0..TARGET_RING_MAX_SIZE {
            compositor
                .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &sources)
                .expect("a free or newly bounded ring slot");
            let Some(target) = compositor.latest_target_pixel_buffer() else {
                return;
            };
            held.push((target.begin_in_flight(), target));
        }
        let saturated = compositor.retention_snapshot();
        assert_eq!(saturated.target_ring_slots_live_count, 5);
        assert_eq!(saturated.target_ring_slots_peak_count, 5);
        assert_eq!(saturated.target_ring_slots_ceiling, 5);
        assert_eq!(saturated.encoder_in_flight_target_refs_live_count, 5);
        assert_eq!(saturated.encoder_in_flight_target_refs_peak_count, 5);
        assert_eq!(saturated.encoder_in_flight_target_refs_ceiling, 5);
        assert!(
            compositor
                .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &sources)
                .is_none(),
            "a sixth target slot must never be allocated"
        );

        drop(held);
        assert_eq!(
            compositor
                .retention_snapshot()
                .encoder_in_flight_target_refs_live_count,
            0
        );
        drop(compositor);
        assert_eq!(counters.snapshot().target_ring_slots_live_count, 0);
    }

    #[test]
    fn repeated_encoder_guards_for_one_target_count_one_unique_retained_slot_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            return;
        };
        let red = [0u8, 0, 255, 255];
        let sources = [full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4])];
        compositor
            .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &sources)
            .expect("compose a retained encoder target");
        let Some(target) = compositor.latest_target_pixel_buffer() else {
            return;
        };

        let first = target.begin_in_flight();
        let second = target.begin_in_flight();
        let duplicated = compositor.retention_snapshot();
        assert_eq!(duplicated.encoder_in_flight_target_refs_live_count, 1);
        assert_eq!(duplicated.encoder_in_flight_target_refs_peak_count, 1);
        assert!(
            duplicated.encoder_in_flight_target_refs_peak_count
                <= duplicated.encoder_in_flight_target_refs_ceiling
        );

        drop(first);
        assert_eq!(
            compositor
                .retention_snapshot()
                .encoder_in_flight_target_refs_live_count,
            1,
            "the target remains retained until its final encode callback guard drops"
        );
        drop(second);
        assert_eq!(
            compositor
                .retention_snapshot()
                .encoder_in_flight_target_refs_live_count,
            0
        );
    }

    #[test]
    fn metal_scene_compositor_reuses_same_size_source_textures_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let small = vec![255u8; 8 * 8 * 4];
        let wide = vec![128u8; 16 * 8 * 4];
        let sources = [full_frame(&small, 8, 8, false, SourceMask::None, [0.0; 4])];

        compositor.compose_yuv420p(16, 16, &sources).unwrap();
        assert_eq!(compositor.cached_source_texture_sizes(), vec![Some((8, 8))]);
        compositor.compose_yuv420p(16, 16, &sources).unwrap();
        assert_eq!(compositor.cached_source_texture_sizes(), vec![Some((8, 8))]);

        let resized_sources = [full_frame(&wide, 16, 8, false, SourceMask::None, [0.0; 4])];
        compositor
            .compose_yuv420p(16, 16, &resized_sources)
            .unwrap();
        assert_eq!(
            compositor.cached_source_texture_sizes(),
            vec![Some((16, 8))]
        );
    }

    #[test]
    fn immutable_source_revision_uploads_once_then_reuses_until_changed_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let red = [0u8, 0, 255, 255].repeat(4);
        let blue = [255u8, 0, 0, 255].repeat(4);
        let key = GpuSourceContentKey {
            namespace: 1,
            revision: 7,
            variant: 0,
        };
        let mut source = full_frame(&red, 2, 2, false, SourceMask::None, [0.0; 4]);
        source.content_key = Some(key);

        let first = compositor
            .compose_target_with_timings(8, 8, [0.0, 0.0, 0.0, 1.0], &[source])
            .expect("first immutable compose");
        assert_eq!(first.source_import_stats.immutable_texture_uploads, 1);
        assert_eq!(first.source_import_stats.immutable_texture_reuses, 0);

        let mut source = full_frame(&red, 2, 2, false, SourceMask::None, [0.0; 4]);
        source.content_key = Some(key);
        let repeated = compositor
            .compose_target_with_timings(8, 8, [0.0, 0.0, 0.0, 1.0], &[source])
            .expect("repeated immutable compose");
        assert_eq!(repeated.source_import_stats.immutable_texture_uploads, 0);
        assert_eq!(repeated.source_import_stats.immutable_texture_reuses, 1);

        let mut changed = full_frame(&blue, 2, 2, false, SourceMask::None, [0.0; 4]);
        changed.content_key = Some(GpuSourceContentKey {
            revision: key.revision + 1,
            ..key
        });
        let revised = compositor
            .compose_target_with_timings(8, 8, [0.0, 0.0, 0.0, 1.0], &[changed])
            .expect("revised immutable compose");
        assert_eq!(revised.source_import_stats.immutable_texture_uploads, 1);
        assert_eq!(revised.source_import_stats.immutable_texture_reuses, 0);
    }

    #[test]
    fn compose_timings_count_only_explicit_cpu_readback_and_yuv_conversion_or_skip() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let red = [0u8, 0, 255, 255];
        let sources = [full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4])];

        let retained = compositor
            .compose_target_with_timings(16, 8, [0.0, 0.0, 0.0, 1.0], &sources)
            .expect("retained target compose");
        assert_eq!(retained.gpu_readbacks, 0);
        assert_eq!(retained.bgra_bytes_copied, 0);
        assert_eq!(retained.yuv_frames_converted, 0);

        let cpu = compositor
            .compose_yuv420p_with_timings(16, 8, &sources)
            .expect("CPU YUV publication compose");
        assert_eq!(cpu.timings.gpu_readbacks, 1);
        assert_eq!(cpu.timings.bgra_bytes_copied, 16 * 8 * 4);
        assert_eq!(cpu.timings.yuv_frames_converted, 1);
    }

    fn full_frame(
        bgra: &[u8],
        w: usize,
        h: usize,
        mirror: bool,
        mask: SourceMask,
        crop: [f32; 4],
    ) -> GpuSource<'_> {
        GpuSource {
            kind: GpuSourceKind::TestPattern,
            bgra,
            content_key: None,
            iosurface: None,
            pixel_buffer: None,
            texture: None,
            width: w,
            height: h,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop,
            mirror,
            mask,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        }
    }

    #[test]
    fn gpu_circle_mask_discards_corners_or_skips() {
        if !metal_available() {
            return;
        }
        let out = 8usize;
        let green = [0u8, 255, 0, 255].repeat(2 * 2);
        let sources = [full_frame(
            &green,
            2,
            2,
            false,
            SourceMask::Circle,
            [0.0; 4],
        )];
        // Black background; the circle mask drops the corners so the background shows.
        let px = composite_sources(out, out, [0.0, 0.0, 0.0, 1.0], &sources).unwrap();
        assert_eq!(pixel(&px, out, 4, 4), [0, 255, 0, 255], "center is green");
        assert_eq!(
            pixel(&px, out, 0, 0),
            [0, 0, 0, 255],
            "corner masked to background"
        );
    }

    #[test]
    fn gpu_circle_mask_stays_round_on_a_wide_frame_or_skips() {
        if !metal_available() {
            return;
        }
        // A 16×8 (2:1) frame with a full-frame circle source: the mask must inscribe a
        // circle of radius 4 (min side / 2) centered at (8, 4). A horizontal extreme at
        // x=14 sits well outside that circle and must show the black background — the old
        // unit-circle-in-UV mask stretched into an ellipse and kept it.
        let out_w = 16usize;
        let out_h = 8usize;
        let green = [0u8, 255, 0, 255].repeat(out_w * out_h);
        let sources = [full_frame(
            &green,
            out_w,
            out_h,
            false,
            SourceMask::Circle,
            [0.0; 4],
        )];
        let px = composite_sources(out_w, out_h, [0.0, 0.0, 0.0, 1.0], &sources).unwrap();
        assert_eq!(pixel(&px, out_w, 8, 4), [0, 255, 0, 255], "center is green");
        assert_eq!(
            pixel(&px, out_w, 14, 4),
            [0, 0, 0, 255],
            "horizontal extreme masked to background — round, not elliptical"
        );
    }

    // Rounded camera bubble (2026-07-06): must agree with the CPU compositor's
    // inside_rounded_rect and the FFmpeg rounded_alpha_mask_filter.
    #[test]
    fn gpu_rounded_mask_clips_corners_keeps_edges_or_skips() {
        if !metal_available() {
            return;
        }
        let out = 20usize;
        let green = [0u8, 255, 0, 255].repeat(out * out);
        // 30% of the 20px side = 6px corner radius.
        let sources = [full_frame(
            &green,
            out,
            out,
            false,
            SourceMask::Rounded { radius_pct: 30 },
            [0.0; 4],
        )];
        let px = composite_sources(out, out, [0.0, 0.0, 0.0, 1.0], &sources).unwrap();
        assert_eq!(pixel(&px, out, 10, 10), [0, 255, 0, 255], "center is green");
        assert_eq!(
            pixel(&px, out, 10, 0),
            [0, 255, 0, 255],
            "top edge midpoint survives"
        );
        assert_eq!(
            pixel(&px, out, 0, 10),
            [0, 255, 0, 255],
            "left edge midpoint survives"
        );
        assert_eq!(
            pixel(&px, out, 0, 0),
            [0, 0, 0, 255],
            "corner tip masked to background"
        );
        assert_eq!(
            pixel(&px, out, 19, 19),
            [0, 0, 0, 255],
            "opposite corner tip masked to background"
        );
    }

    #[test]
    fn gpu_mirror_flips_the_source_horizontally_or_skips() {
        if !metal_available() {
            return;
        }
        // 2×2 source: column 0 red, column 1 blue (BGRA).
        let src = [
            0u8, 0, 255, 255, 255, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0, 255,
        ];
        let sources = [full_frame(&src, 2, 2, true, SourceMask::None, [0.0; 4])];
        let px = composite_sources(4, 4, [0.0, 0.0, 0.0, 1.0], &sources).unwrap();
        assert_eq!(
            pixel(&px, 4, 0, 0),
            [255, 0, 0, 255],
            "mirrored left is blue"
        );
        assert_eq!(
            pixel(&px, 4, 3, 0),
            [0, 0, 255, 255],
            "mirrored right is red"
        );
    }

    #[test]
    fn gpu_crop_samples_only_the_visible_region_or_skips() {
        if !metal_available() {
            return;
        }
        // 4×2 source: left half (cols 0,1) red, right half (cols 2,3) blue.
        let mut src = Vec::new();
        for _row in 0..2 {
            for col in 0..4 {
                src.extend(if col < 2 {
                    [0, 0, 255, 255]
                } else {
                    [255, 0, 0, 255]
                });
            }
        }
        // Crop off the right 50% → only the red half is sampled, stretched to the frame.
        let sources = [full_frame(
            &src,
            4,
            2,
            false,
            SourceMask::None,
            [0.0, 0.0, 0.5, 0.0],
        )];
        let px = composite_sources(4, 4, [0.0, 0.0, 0.0, 1.0], &sources).unwrap();
        assert_eq!(pixel(&px, 4, 0, 0), [0, 0, 255, 255], "left red");
        assert_eq!(
            pixel(&px, 4, 3, 0),
            [0, 0, 255, 255],
            "right still red after crop"
        );
    }

    fn checker(side: usize) -> Vec<u8> {
        let mut bgra = Vec::with_capacity(side * side * 4);
        for y in 0..side {
            for x in 0..side {
                let value = if (x + y) % 2 == 0 { 255 } else { 0 };
                bgra.extend([value, value, value, 255]);
            }
        }
        bgra
    }

    #[test]
    fn scaled_draw_detection_compares_the_crop_with_the_drawn_rect() {
        // 1:1, and a fitted rect that rounds within 0.5%.
        assert!(!gpu_draw_is_scaled(
            1920,
            1080,
            [0.0; 4],
            [0.0, 0.0, 1.0, 1.0],
            1920,
            1080
        ));
        assert!(!gpu_draw_is_scaled(
            1000,
            1000,
            [0.0; 4],
            [0.0, 0.0, 1.0, 1.0],
            1004,
            1000
        ));
        // A 1080p camera minified into a bubble, or upscaled onto 4K.
        assert!(gpu_draw_is_scaled(
            1920,
            1080,
            [0.0; 4],
            [0.7, 0.0, 0.25, 0.25],
            1920,
            1080
        ));
        assert!(gpu_draw_is_scaled(
            1920,
            1080,
            [0.0; 4],
            [0.0, 0.0, 1.0, 1.0],
            3840,
            2160
        ));
        // The crop counts: half of a 3840-wide source drawn 1920 wide is 1:1.
        assert!(!gpu_draw_is_scaled(
            3840,
            1080,
            [0.25, 0.0, 0.25, 0.0],
            [0.0, 0.0, 1.0, 1.0],
            1920,
            1080
        ));
        // Degenerate sizes never claim a resample.
        assert!(!gpu_draw_is_scaled(
            0,
            0,
            [0.0; 4],
            [0.0, 0.0, 1.0, 1.0],
            8,
            8
        ));
    }

    #[test]
    fn recording_compositor_minifies_with_linear_and_keeps_1_to_1_exact_or_skips() {
        if !metal_available() {
            return;
        }
        // Plan 200 D3: a 1-pixel checker minified 4:1. Nearest picks the same
        // parity texel for every output pixel (solid black or white: aliasing);
        // linear averages two white and two black texels into an even grey.
        let source = checker(32);
        let sources = [full_frame(
            &source,
            32,
            32,
            false,
            SourceMask::None,
            [0.0; 4],
        )];
        let px = composite_sources(8, 8, [1.0, 0.0, 0.0, 1.0], &sources).unwrap();
        for y in 0..8 {
            for x in 0..8 {
                let [b, g, r, a] = pixel(&px, 8, x, y);
                assert_eq!(a, 255);
                for channel in [b, g, r] {
                    assert!(
                        (124..=131).contains(&channel),
                        "minified checker at {x},{y} is grey, not aliased: {channel}"
                    );
                }
            }
        }
        // A 1:1 draw keeps the nearest sampler: bit-exact against the source.
        let exact = composite_sources(32, 32, [1.0, 0.0, 0.0, 1.0], &sources).unwrap();
        assert_eq!(exact, source, "a 1:1 draw is pixel-exact");
    }

    #[test]
    fn preview_and_explicit_linear_quads_keep_their_sampler() {
        let source = checker(4);
        let mut quad = full_frame(&source, 4, 4, false, SourceMask::None, [0.0; 4]);
        // A preview compositor's scene sampler is linear already: no change.
        assert_eq!(
            effective_quad_sampler(&quad, true, 2, 2),
            GpuSourceSampler::Scene
        );
        // A recording compositor promotes the scaled draw, never a 1:1 one.
        assert_eq!(
            effective_quad_sampler(&quad, false, 2, 2),
            GpuSourceSampler::Linear
        );
        assert_eq!(
            effective_quad_sampler(&quad, false, 4, 4),
            GpuSourceSampler::Scene
        );
        quad.sampler = GpuSourceSampler::Linear;
        assert_eq!(
            effective_quad_sampler(&quad, false, 4, 4),
            GpuSourceSampler::Linear
        );
    }

    #[test]
    fn gpu_composites_1080p_screen_plus_camera_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            return;
        };
        // A 1080p screen fill + a 320×180 camera in the corner — the common scene at the
        // real output resolution, proving the GPU path handles full size (not just tiles).
        let screen = vec![200u8; 1920 * 1080 * 4];
        let camera = vec![100u8; 320 * 180 * 4];
        let sources = [
            GpuSource {
                kind: GpuSourceKind::Screen,
                bgra: &screen,
                content_key: None,
                iosurface: None,
                pixel_buffer: None,
                texture: None,
                width: 1920,
                height: 1080,
                dest: [0.0, 0.0, 1.0, 1.0],
                crop: [0.0; 4],
                mirror: false,
                mask: SourceMask::None,
                blend: false,
                chroma_key: None,
                camera_look: None,
                corners: None,
                sampler: crate::metal_compositor::GpuSourceSampler::Scene,
                opacity: 1.0,
            },
            GpuSource {
                kind: GpuSourceKind::Camera,
                bgra: &camera,
                content_key: None,
                iosurface: None,
                pixel_buffer: None,
                texture: None,
                width: 320,
                height: 180,
                dest: [0.7, 0.7, 0.28, 0.28],
                crop: [0.0; 4],
                mirror: true,
                mask: SourceMask::None,
                blend: false,
                chroma_key: None,
                camera_look: None,
                corners: None,
                sampler: crate::metal_compositor::GpuSourceSampler::Scene,
                opacity: 1.0,
            },
        ];
        let yuv = compositor.compose_yuv420p(1920, 1080, &sources).unwrap();
        assert_eq!(yuv.len(), 1920 * 1080 + 2 * (960 * 540));
    }

    #[test]
    fn compose_timings_count_source_byte_uploads_by_kind_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            return;
        };
        let screen = vec![200u8; 2 * 2 * 4];
        let camera = vec![100u8; 2 * 2 * 4];
        let sources = [
            GpuSource {
                kind: GpuSourceKind::Screen,
                bgra: &screen,
                content_key: None,
                iosurface: None,
                pixel_buffer: None,
                texture: None,
                width: 2,
                height: 2,
                dest: [0.0, 0.0, 1.0, 1.0],
                crop: [0.0; 4],
                mirror: false,
                mask: SourceMask::None,
                blend: false,
                chroma_key: None,
                camera_look: None,
                corners: None,
                sampler: crate::metal_compositor::GpuSourceSampler::Scene,
                opacity: 1.0,
            },
            GpuSource {
                kind: GpuSourceKind::Camera,
                bgra: &camera,
                content_key: None,
                iosurface: None,
                pixel_buffer: None,
                texture: None,
                width: 2,
                height: 2,
                dest: [0.0, 0.0, 0.5, 0.5],
                crop: [0.0; 4],
                mirror: true,
                mask: SourceMask::None,
                blend: false,
                chroma_key: None,
                camera_look: None,
                corners: None,
                sampler: crate::metal_compositor::GpuSourceSampler::Scene,
                opacity: 1.0,
            },
        ];

        let output = compositor
            .compose_bgra_with_timings(4, 4, [0.0, 0.0, 0.0, 1.0], &sources)
            .expect("compose source import stats");

        assert_eq!(output.timings.source_import_stats.byte_upload_frames, 2);
        assert_eq!(
            output.timings.source_import_stats.screen_byte_upload_frames,
            1
        );
        assert_eq!(
            output.timings.source_import_stats.camera_byte_upload_frames,
            1
        );
        assert_eq!(output.timings.source_import_stats.iosurface_frames, 0);
        assert_eq!(output.timings.source_import_stats.import_failures, 0);
    }

    #[test]
    fn zero_copy_import_path_runs_against_the_texture_cache_or_skips() {
        let Some(device) = MTLCreateSystemDefaultDevice() else {
            return;
        };
        // The CVMetalTextureCache is created on the real device — the entry point of the
        // zero-copy source import.
        let Some(cache) = make_texture_cache(&device) else {
            return;
        };
        let (w, h) = (16usize, 16usize);
        let Some(pb) = make_iosurface_bgra_pixel_buffer(w, h) else {
            return;
        };
        // Runs the real CVMetalTextureCacheCreateTextureFromImage path against an
        // IOSurface-backed buffer, matching the live capture import path.
        match import_pixel_buffer_texture(&cache, &pb, w, h) {
            Some(imported) => {
                assert_eq!(imported.texture().width(), w);
                assert_eq!(imported.texture().height(), h);
            }
            None => {
                eprintln!("skipping: IOSurface-backed pixel buffer did not import on this device")
            }
        }
    }

    #[test]
    fn metal_source_texture_cache_retains_cvmetal_wrapper_with_texture() {
        let device = MTLCreateSystemDefaultDevice()
            .expect("focused CVMetal cache tests require a Metal device on macOS");
        let cache = make_texture_cache(&device)
            .expect("focused CVMetal cache tests require CVMetalTextureCache creation");
        let (w, h) = (16usize, 16usize);
        let pixel_buffer = make_iosurface_bgra_pixel_buffer(w, h)
            .expect("focused CVMetal cache tests require local IOSurface allocation");
        let imported = import_pixel_buffer_texture(&cache, &pixel_buffer, w, h)
            .expect("local IOSurface-backed BGRA buffer must import through CVMetalTextureCache");

        assert_eq!(imported.texture().width(), w);
        assert_eq!(imported.texture().height(), h);
        assert!(CVMetalTextureGetTexture(imported.cv_texture()).is_some());

        drop(pixel_buffer);
        assert_eq!(imported.texture().width(), w);
        assert_eq!(imported.texture().height(), h);
    }

    #[test]
    fn metal_source_texture_cache_reuses_held_storage_identity() {
        assert!(
            source_zerocopy_enabled(),
            "focused CVMetal cache tests require VIDEORC_ZEROCOPY_SOURCES enabled"
        );
        let mut compositor = MetalSceneCompositor::new()
            .expect("focused CVMetal cache tests require a Metal compositor");
        let (w, h) = (16usize, 16usize);
        let pixel_buffer = make_iosurface_bgra_pixel_buffer(w, h)
            .expect("focused CVMetal cache tests require local IOSurface allocation");
        let fallback_bgra = vec![0u8; w * h * 4];
        let key = GpuSourceContentKey {
            namespace: 4,
            revision: 41,
            variant: 0,
        };
        let make_source = || GpuSource {
            kind: GpuSourceKind::Camera,
            bgra: &fallback_bgra,
            content_key: Some(key),
            iosurface: None,
            pixel_buffer: Some(&pixel_buffer),
            texture: None,
            width: w,
            height: h,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        };

        let first = compositor
            .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &[make_source()])
            .expect("first capture import");
        assert_eq!(first.source_import_stats.cvpixelbuffer_frames, 1);
        // `compose_target_with_timings` returns only after waitUntilCompleted;
        // the cache entry must still own the CoreVideo wrapper at that point.
        assert_eq!(compositor.cached_source_cvmetal_texture_count(), 1);
        let held = compositor
            .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &[make_source()])
            .expect("held capture reuse");

        assert_eq!(held.source_import_stats.cvpixelbuffer_frames, 0);
        assert_eq!(held.source_import_stats.capture_texture_reuses, 1);
        assert_eq!(held.source_import_stats.camera_capture_texture_reuses, 1);
        assert_eq!(held.source_import_stats.screen_capture_texture_reuses, 0);
        assert_eq!(held.source_import_stats.import_failures, 0);
        assert_eq!(compositor.cached_source_cvmetal_texture_count(), 1);
    }

    /// A position whose capture frame gives way to a texture of its own (the
    /// live background) or a banner's slot keeps nothing of the capture, and
    /// the capture drawn in another position is imported there.
    #[test]
    fn a_position_that_draws_from_elsewhere_lets_go_of_its_capture_frame() {
        let mut compositor = MetalSceneCompositor::new()
            .expect("focused CVMetal cache tests require a Metal compositor");
        let side = 16usize;
        let pixel_buffer = make_iosurface_bgra_pixel_buffer(side, side)
            .expect("focused CVMetal cache tests require local IOSurface allocation");
        let bytes = vec![0u8; side * side * 4];
        let key = |namespace| GpuSourceContentKey {
            namespace,
            revision: 1,
            variant: 0,
        };
        let screen = GpuSource {
            kind: GpuSourceKind::Screen,
            bgra: &bytes,
            content_key: Some(key(5)),
            iosurface: None,
            pixel_buffer: Some(&pixel_buffer),
            texture: None,
            width: side,
            height: side,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: GpuSourceSampler::Scene,
            opacity: 1.0,
        };
        let live = {
            let mut other = MetalSceneCompositor::new().expect("a second Metal compositor");
            assert!(other.test_draw_capture_buffer());
            other
                .latest_target()
                .expect("a drawn texture")
                .texture
                .clone()
        };
        let background = GpuSource {
            kind: GpuSourceKind::Image,
            content_key: None,
            pixel_buffer: None,
            texture: Some(&live),
            ..screen
        };
        let banner = GpuSource {
            kind: GpuSourceKind::Image,
            content_key: Some(key(KEYED_TEXTURE_NAMESPACES[1])),
            pixel_buffer: None,
            ..screen
        };
        let mut held = |sources: &[GpuSource<'_>]| {
            compositor
                .compose_target_with_timings(side, side, [0.0, 0.0, 0.0, 1.0], sources)
                .expect("a compose");
            (
                compositor.test_capture_imports(),
                compositor.texture_cache_imports_since_flush(),
            )
        };

        assert_eq!(held(&[screen]), (1, Some(1)));
        assert_eq!(held(&[background]), (0, Some(0)), "a live background");
        assert_eq!(held(&[screen]).0, 1);
        assert_eq!(held(&[banner]), (0, Some(0)), "a banner");
        assert_eq!(held(&[screen]).0, 1);
        assert_eq!(
            held(&[background, screen]).0,
            1,
            "only the position the screen is drawn in now"
        );
    }

    /// A parked leg lets go of the capture frame it drew last and keeps
    /// everything else: the ring is not reallocated, and the next compose
    /// imports its frame again.
    #[test]
    fn release_capture_imports_drops_the_held_capture_frame_and_keeps_the_ring() {
        assert!(
            source_zerocopy_enabled(),
            "focused CVMetal cache tests require VIDEORC_ZEROCOPY_SOURCES enabled"
        );
        let mut compositor = MetalSceneCompositor::new()
            .expect("focused CVMetal cache tests require a Metal compositor");
        let (w, h) = (16usize, 16usize);
        let pixel_buffer = make_iosurface_bgra_pixel_buffer(w, h)
            .expect("focused CVMetal cache tests require local IOSurface allocation");
        let fallback_bgra = vec![0u8; w * h * 4];
        let overlay_bgra = vec![255u8; w * h * 4];
        let capture_key = GpuSourceContentKey {
            namespace: 4,
            revision: 77,
            variant: 0,
        };
        let make_sources = || {
            let capture = GpuSource {
                kind: GpuSourceKind::Camera,
                bgra: &fallback_bgra,
                content_key: Some(capture_key),
                iosurface: None,
                pixel_buffer: Some(&pixel_buffer),
                texture: None,
                width: w,
                height: h,
                dest: [0.0, 0.0, 1.0, 1.0],
                crop: [0.0; 4],
                mirror: false,
                mask: SourceMask::None,
                blend: false,
                chroma_key: None,
                camera_look: None,
                corners: None,
                sampler: crate::metal_compositor::GpuSourceSampler::Scene,
                opacity: 1.0,
            };
            // A byte-uploaded overlay above it: no capture storage behind it.
            let overlay = GpuSource {
                kind: GpuSourceKind::Image,
                bgra: &overlay_bgra,
                content_key: None,
                pixel_buffer: None,
                blend: true,
                ..capture
            };
            [capture, overlay]
        };

        compositor
            .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &make_sources())
            .expect("first compose");
        assert_eq!(compositor.cached_source_cvmetal_texture_count(), 1);
        assert_eq!(compositor.cached_source_texture_count(), 2);
        assert_eq!(
            compositor
                .retention_snapshot()
                .cached_capture_source_imports_live_count,
            1
        );
        let ring_before = compositor.target_ring_iosurface_ids();

        assert_eq!(compositor.release_capture_imports(), 1);
        assert_eq!(compositor.cached_source_cvmetal_texture_count(), 0);
        assert_eq!(
            compositor.cached_source_texture_count(),
            1,
            "the byte-uploaded overlay texture stays"
        );
        assert_eq!(
            compositor
                .retention_snapshot()
                .cached_capture_source_imports_live_count,
            0
        );
        assert_eq!(compositor.texture_cache_imports_since_flush(), Some(0));
        assert_eq!(
            compositor.target_ring_iosurface_ids(),
            ring_before,
            "the target ring is kept"
        );
        assert_eq!(
            compositor.release_capture_imports(),
            0,
            "nothing is left to release"
        );

        let resumed = compositor
            .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &make_sources())
            .expect("the compose after the park");
        assert_eq!(
            resumed.source_import_stats.cvpixelbuffer_frames, 1,
            "the held frame is imported again, not read from a released texture"
        );
        assert_eq!(resumed.source_import_stats.import_failures, 0);
        assert_eq!(compositor.cached_source_cvmetal_texture_count(), 1);
    }

    #[test]
    fn metal_source_texture_cache_reuses_held_capture_byte_fallback() {
        let mut compositor = MetalSceneCompositor::new()
            .expect("focused Metal source-cache tests require a Metal compositor");
        let (w, h) = (16usize, 16usize);
        let fallback_bgra = vec![0u8; w * h * 4];
        let make_source = || GpuSource {
            kind: GpuSourceKind::Camera,
            bgra: &fallback_bgra,
            content_key: Some(GpuSourceContentKey {
                namespace: 4,
                revision: 42,
                variant: 0,
            }),
            iosurface: None,
            pixel_buffer: None,
            texture: None,
            width: w,
            height: h,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        };

        let first = compositor
            .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &[make_source()])
            .expect("first capture byte upload");
        assert_eq!(first.source_import_stats.byte_upload_frames, 1);
        assert_eq!(first.source_import_stats.camera_byte_upload_frames, 1);
        assert_eq!(first.source_import_stats.immutable_texture_uploads, 0);
        assert_eq!(compositor.cached_source_cvmetal_texture_count(), 0);

        let held = compositor
            .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &[make_source()])
            .expect("held capture byte reuse");
        assert_eq!(held.source_import_stats.byte_upload_frames, 0);
        assert_eq!(held.source_import_stats.capture_texture_reuses, 1);
        assert_eq!(held.source_import_stats.camera_capture_texture_reuses, 1);
        assert_eq!(held.source_import_stats.immutable_texture_reuses, 0);
    }

    #[test]
    fn metal_source_texture_cache_characterizes_bounded_lifetimes() {
        assert!(
            source_zerocopy_enabled(),
            "focused CVMetal cache tests require VIDEORC_ZEROCOPY_SOURCES enabled"
        );
        let mut compositor = MetalSceneCompositor::new()
            .expect("focused CVMetal cache tests require a Metal compositor");
        let cache = compositor
            .source_texture_cache
            .as_ref()
            .expect("focused CVMetal cache tests require CVMetalTextureCache creation");
        let (w, h) = (16usize, 16usize);
        let probe_pixel_buffer = make_iosurface_bgra_pixel_buffer(w, h)
            .expect("focused CVMetal cache tests require local IOSurface allocation");
        import_pixel_buffer_texture(cache.cache(), &probe_pixel_buffer, w, h)
            .expect("local IOSurface-backed BGRA buffer must import through CVMetalTextureCache");

        let distinct_frame_count = CV_METAL_TEXTURE_CACHE_FLUSH_INTERVAL_IMPORTS * 4;
        let backing_bytes = (w * h * 4) as u64;
        let mut store: crate::frame_store::FrameStore<()> = crate::frame_store::FrameStore::new(1);
        let mut prior_external_handle = None;
        let mut imports = 0u64;
        let mut held_reuses = 0u64;
        let mut flushes = 0u64;

        for sequence in 0..distinct_frame_count {
            let Some(pixel_buffer) = make_iosurface_bgra_pixel_buffer(w, h) else {
                panic!("IOSurface allocation failed after the successful preflight");
            };
            let had_prior_external_handle = prior_external_handle.is_some();
            let frame = store.publish_with_source_handles(
                sequence,
                w as u32,
                h as u32,
                (),
                Instant::now(),
                vec![0; backing_bytes as usize],
                None,
                Some(crate::frame_store::RetainedPixelBuffer::new(pixel_buffer)),
            );
            assert_eq!(
                store.stats().surface_backing_live_count,
                if had_prior_external_handle { 2 } else { 1 },
                "the replaced frame stays accounted while its external handle lives"
            );
            drop(prior_external_handle.take());
            assert_eq!(store.stats().surface_backing_live_count, 1);

            let source = GpuSource {
                kind: GpuSourceKind::Screen,
                bgra: &frame.bytes,
                content_key: Some(GpuSourceContentKey {
                    namespace: 5,
                    revision: frame.storage_identity(),
                    variant: 0,
                }),
                iosurface: None,
                pixel_buffer: frame
                    .source_pixel_buffer
                    .as_ref()
                    .map(|retained| retained.pixel_buffer()),
                texture: None,
                width: w,
                height: h,
                dest: [0.0, 0.0, 1.0, 1.0],
                crop: [0.0; 4],
                mirror: false,
                mask: SourceMask::None,
                blend: false,
                chroma_key: None,
                camera_look: None,
                corners: None,
                sampler: crate::metal_compositor::GpuSourceSampler::Scene,
                opacity: 1.0,
            };
            let imported = compositor
                .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &[source])
                .expect("fresh-frame characterization compose");
            assert_eq!(imported.source_import_stats.cvpixelbuffer_frames, 1);
            assert_eq!(compositor.cached_source_cvmetal_texture_count(), 1);
            let retained_import = compositor.retention_snapshot();
            assert_eq!(retained_import.cached_capture_source_imports_live_count, 1);
            assert_eq!(retained_import.cached_capture_source_imports_peak_count, 1);
            assert_eq!(retained_import.cached_capture_source_imports_ceiling, 1);
            imports = imports.saturating_add(imported.source_import_stats.cvpixelbuffer_frames);
            flushes = flushes.saturating_add(imported.source_import_stats.texture_cache_flushes);

            let held = compositor
                .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &[source])
                .expect("held-frame characterization compose");
            assert_eq!(held.source_import_stats.cvpixelbuffer_frames, 0);
            assert_eq!(held.source_import_stats.capture_texture_reuses, 1);
            assert_eq!(held.source_import_stats.screen_capture_texture_reuses, 1);
            held_reuses =
                held_reuses.saturating_add(held.source_import_stats.capture_texture_reuses);
            flushes = flushes.saturating_add(held.source_import_stats.texture_cache_flushes);
            prior_external_handle = Some(frame);
        }

        assert_eq!(imports, distinct_frame_count);
        assert_eq!(held_reuses, distinct_frame_count);
        assert_eq!(flushes, 4);
        assert_eq!(compositor.texture_cache_imports_since_flush(), Some(0));
        let retained = store.stats();
        assert_eq!(retained.surface_backing_live_count, 1);
        assert_eq!(retained.surface_backing_peak_count, 2);
        assert_eq!(retained.surface_backing_estimated_bytes, backing_bytes);
        assert_eq!(
            retained.surface_backing_peak_estimated_bytes,
            backing_bytes * 2
        );

        let replacement = store.publish(0, 1, 1, (), Instant::now(), vec![0; 4]);
        drop(replacement);
        assert_eq!(store.stats().surface_backing_live_count, 1);
        drop(prior_external_handle);
        let released = store.stats();
        assert_eq!(released.surface_backing_live_count, 0);
        assert_eq!(released.surface_backing_estimated_bytes, 0);
        assert_eq!(released.surface_backing_oldest_age_ms, None);
        assert_eq!(
            compositor
                .retention_snapshot()
                .cached_capture_source_imports_live_count,
            1,
            "dropping FrameHandle storage must not hide the CVMetal cache owner"
        );

        compositor
            .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &[])
            .expect("drop cached source texture after completed work");
        assert_eq!(compositor.cached_source_texture_count(), 0);
        assert_eq!(compositor.cached_source_cvmetal_texture_count(), 0);
        let evicted = compositor.retention_snapshot();
        assert_eq!(evicted.cached_capture_source_imports_live_count, 0);
        assert_eq!(evicted.cached_capture_source_imports_peak_count, 1);
    }

    #[test]
    fn metal_source_texture_cache_flushes_after_import_failure() {
        let mut compositor = MetalSceneCompositor::new()
            .expect("focused CVMetal cache tests require a Metal compositor");
        {
            let cache = compositor
                .source_texture_cache
                .as_mut()
                .expect("focused CVMetal cache tests require CVMetalTextureCache creation");
            cache.record_import_failure();
            assert!(cache.flush_policy.flush_requested);
        }

        let timings = compositor
            .compose_target_with_timings(16, 16, [0.0, 0.0, 0.0, 1.0], &[])
            .expect("completed command boundary");

        assert_eq!(timings.source_import_stats.texture_cache_flushes, 1);
        let cache = compositor.source_texture_cache.as_ref().unwrap();
        assert!(!cache.flush_policy.flush_requested);
        assert_eq!(cache.flush_policy.imports_since_flush, 0);
    }

    #[test]
    fn metal_source_texture_cache_injected_import_failure_orders_completion_before_flush() {
        let events = std::cell::RefCell::new(Vec::new());
        let mut flush_policy = MetalTextureCacheFlushPolicy::default();
        flush_policy.record_import_failure();
        let injected_failure = SourceImportFailures {
            cvpixelbuffer: true,
            iosurface: false,
        };

        let (result, flushed) = finish_encoded_work(
            Err::<(), _>(injected_failure),
            || events.borrow_mut().push("end-encoding"),
            || events.borrow_mut().push("commit"),
            || events.borrow_mut().push("wait"),
            || {
                assert_eq!(events.borrow().last(), Some(&"wait"));
                events.borrow_mut().push("flush");
                if flush_policy.flush_requested {
                    flush_policy.record_flush();
                    true
                } else {
                    false
                }
            },
        );

        assert_eq!(result, Err(injected_failure));
        assert!(flushed);
        assert_eq!(
            events.into_inner(),
            vec!["end-encoding", "commit", "wait", "flush"]
        );
        assert_eq!(flush_policy, MetalTextureCacheFlushPolicy::default());
    }

    #[test]
    fn metal_source_texture_cache_failed_fallback_reports_once_then_recovers() {
        assert!(
            source_zerocopy_enabled(),
            "focused CVMetal cache tests require VIDEORC_ZEROCOPY_SOURCES enabled"
        );
        let mut compositor = MetalSceneCompositor::new()
            .expect("focused CVMetal cache tests require a Metal compositor");
        compositor
            .source_texture_cache
            .as_ref()
            .expect("focused CVMetal cache tests require CVMetalTextureCache creation");
        let (w, h) = (16usize, 16usize);
        let pixel_buffer = make_iosurface_bgra_pixel_buffer(w, h)
            .expect("focused CVMetal cache tests require local IOSurface allocation");
        let source = GpuSource {
            kind: GpuSourceKind::Camera,
            bgra: &[],
            content_key: Some(GpuSourceContentKey {
                namespace: 4,
                revision: 99,
                variant: 0,
            }),
            iosurface: None,
            pixel_buffer: Some(&pixel_buffer),
            texture: None,
            width: w,
            height: h,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        };

        compositor.force_next_pixel_buffer_import_failure();
        assert!(
            compositor
                .compose_target_with_timings(
                    w,
                    h,
                    [0.0, 0.0, 0.0, 1.0],
                    std::slice::from_ref(&source),
                )
                .is_none(),
            "empty zero-copy fallback must preserve the compose failure"
        );
        let fallback_report = compositor.take_pending_source_import_stats();
        assert_eq!(fallback_report.import_failures, 1);
        assert_eq!(fallback_report.camera_import_failures, 1);
        assert_eq!(fallback_report.texture_cache_flushes, 1);
        assert_eq!(
            compositor.take_pending_source_import_stats(),
            MetalSourceImportStats::default(),
            "the failed tick's fallback evidence must be take-once"
        );
        let cache = compositor.source_texture_cache.as_ref().unwrap();
        assert_eq!(cache.flush_policy, MetalTextureCacheFlushPolicy::default());

        let recovered = compositor
            .compose_target_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], std::slice::from_ref(&source))
            .expect("post-flush retry must import the same held frame");
        assert_eq!(recovered.source_import_stats.cvpixelbuffer_frames, 1);
        assert_eq!(recovered.source_import_stats.import_failures, 0);
        assert_eq!(recovered.source_import_stats.camera_import_failures, 0);
        assert_eq!(recovered.source_import_stats.texture_cache_flushes, 0);
        assert_eq!(
            compositor.pending_source_import_stats(),
            MetalSourceImportStats::default()
        );
    }

    #[test]
    fn metal_source_texture_cache_failure_accounting_survives_fallback_and_failed_compose() {
        let pixel_buffer_failure = SourceImportFailures {
            cvpixelbuffer: true,
            iosurface: false,
        };
        let mut fallback_stats = MetalSourceImportStats::default();
        fallback_stats.record_ready(
            GpuSourceKind::Screen,
            SourceTextureReady {
                outcome: SourceImportOutcome::IosurfaceImported,
                failures: pixel_buffer_failure,
            },
            1.0,
        );
        assert_eq!(fallback_stats.iosurface_frames, 1);
        assert_eq!(fallback_stats.import_failures, 1);
        assert_eq!(fallback_stats.screen_import_failures, 1);

        let mut failed_compose_stats = MetalSourceImportStats::default();
        failed_compose_stats.record_failed_source(GpuSourceKind::Camera, pixel_buffer_failure, 2.0);
        let mut pending = PendingMetalSourceImportStats::default();
        pending.preserve_failed_compose(failed_compose_stats);
        assert_eq!(pending.snapshot().import_failures, 1);
        assert_eq!(pending.snapshot().camera_import_failures, 1);

        let reported = pending.complete_successful_compose(fallback_stats);
        assert_eq!(reported.import_failures, 2);
        assert_eq!(reported.camera_import_failures, 1);
        assert_eq!(reported.screen_import_failures, 1);
        assert_eq!(reported.iosurface_frames, 1);
        assert_eq!(pending.snapshot(), MetalSourceImportStats::default());
    }

    #[test]
    fn compose_timings_count_camera_cvpixelbuffer_import_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            return;
        };
        let Some(cache) = compositor.source_texture_cache.as_ref() else {
            return;
        };
        let (w, h) = (16usize, 16usize);
        let Some(pixel_buffer) = make_iosurface_bgra_pixel_buffer(w, h) else {
            return;
        };
        if import_pixel_buffer_texture(cache.cache(), &pixel_buffer, w, h).is_none() {
            return;
        }
        let fallback_bgra = vec![0u8; w * h * 4];
        let sources = [GpuSource {
            kind: GpuSourceKind::Camera,
            bgra: &fallback_bgra,
            content_key: None,
            iosurface: None,
            pixel_buffer: Some(&pixel_buffer),
            texture: None,
            width: w,
            height: h,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        }];

        let output = compositor
            .compose_bgra_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &sources)
            .expect("compose CVPixelBuffer source import");

        assert_eq!(output.timings.source_import_stats.cvpixelbuffer_frames, 1);
        assert_eq!(
            output
                .timings
                .source_import_stats
                .camera_cvpixelbuffer_frames,
            1
        );
        assert_eq!(output.timings.source_import_stats.byte_upload_frames, 0);
        assert_eq!(output.timings.source_import_stats.import_failures, 0);
    }

    #[test]
    fn compose_timings_count_screen_cvpixelbuffer_import_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            return;
        };
        let Some(cache) = compositor.source_texture_cache.as_ref() else {
            return;
        };
        let (w, h) = (16usize, 16usize);
        let Some(pixel_buffer) = make_iosurface_bgra_pixel_buffer(w, h) else {
            return;
        };
        if import_pixel_buffer_texture(cache.cache(), &pixel_buffer, w, h).is_none() {
            return;
        }
        let sources = [GpuSource {
            kind: GpuSourceKind::Screen,
            bgra: &[],
            content_key: None,
            iosurface: None,
            pixel_buffer: Some(&pixel_buffer),
            texture: None,
            width: w,
            height: h,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        }];

        let output = compositor
            .compose_bgra_with_timings(w, h, [0.0, 0.0, 0.0, 1.0], &sources)
            .expect("compose screen CVPixelBuffer source import");

        assert_eq!(output.timings.source_import_stats.cvpixelbuffer_frames, 1);
        assert_eq!(
            output
                .timings
                .source_import_stats
                .screen_cvpixelbuffer_frames,
            1
        );
        assert_eq!(output.timings.source_import_stats.byte_upload_frames, 0);
        assert_eq!(output.timings.source_import_stats.import_failures, 0);
    }

    #[test]
    fn preview_layer_present_path_runs_without_panicking_or_skips_without_a_gpu() {
        let Some(device) = MTLCreateSystemDefaultDevice() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let Some(queue) = device.newCommandQueue() else {
            return;
        };
        let layer = make_preview_layer(&device, 16.0, 16.0);
        let texture = make_texture(
            &device,
            16,
            16,
            MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
        )
        .unwrap();
        // Headless: no drawable is attached, so this returns false — but it must exercise
        // the present entry point (layer config, nextDrawable) without panicking.
        let _presented = present_texture_to_layer(&queue, &layer, &texture);
    }

    #[test]
    fn preview_layer_keeps_display_sync_enabled_or_skips_without_a_gpu() {
        let Some(device) = MTLCreateSystemDefaultDevice() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let layer = make_preview_layer(&device, 16.0, 16.0);
        // Regression guard: display sync MUST stay on so preview presents pace to the
        // display refresh. Disabling it (dd78b25) caused visible preview judder.
        assert!(
            layer.displaySyncEnabled(),
            "preview layer must keep display sync enabled for smooth, vsynced presentation"
        );
    }

    #[test]
    fn preview_presenter_renders_texture_into_target_or_skips_without_a_gpu() {
        let Some(device) = MTLCreateSystemDefaultDevice() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let Some(presenter) = MetalPreviewPresenter::new(device) else {
            return;
        };
        let source = make_texture(presenter.device(), 1, 1, MTLTextureUsage::ShaderRead).unwrap();
        let target = make_texture(
            presenter.device(),
            4,
            4,
            MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
        )
        .unwrap();
        let green = [0u8, 255, 0, 255];
        let source_frame = full_frame(&green, 1, 1, false, SourceMask::None, [0.0; 4]);
        upload_bgra_to_texture(&source, &source_frame).unwrap();

        presenter
            .render_texture_to_texture(&source, &target)
            .expect("preview render pass");

        let pixels = read_texture_bgra(&target, 4, 4);
        assert_eq!(pixel(&pixels, 4, 0, 0), [0, 255, 0, 255]);
        assert_eq!(pixel(&pixels, 4, 3, 3), [0, 255, 0, 255]);
    }

    #[test]
    fn preview_presenter_imports_iosurface_handoff_or_skips_without_a_gpu() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let Some(presenter) = compositor.make_preview_presenter() else {
            return;
        };
        let red = [0u8, 0, 255, 255];
        let source = full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4]);
        compositor
            .compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &[source])
            .expect("compose IOSurface-backed target");
        let Some(target) = compositor.latest_target_pixel_buffer() else {
            eprintln!("skipping: IOSurface-backed render target unavailable on this device");
            return;
        };
        let Some(iosurface_id) = target.iosurface_id() else {
            eprintln!("skipping: target has no IOSurface id");
            return;
        };

        let imported = import_iosurface_texture(
            presenter.device(),
            iosurface_id,
            target.width(),
            target.height(),
        )
        .expect("import compositor IOSurface handoff");

        assert_eq!(imported.width(), 8);
        assert_eq!(imported.height(), 4);
        assert_eq!(
            imported.iosurface().as_deref().map(IOSurfaceRef::id),
            Some(iosurface_id)
        );

        let layer = make_preview_layer(presenter.device(), 8.0, 4.0);
        // Headless layers usually have no drawable. This still exercises the complete
        // import-then-present path without requiring an on-screen AppKit host.
        let present_result = presenter.try_present_iosurface_to_layer(
            &layer,
            iosurface_id,
            target.width(),
            target.height(),
        );
        if let Err(failure) = present_result {
            assert_ne!(failure, MetalPreviewPresentFailure::IosurfaceImportFailed);
        }
    }

    #[test]
    fn compositor_presents_latest_target_to_layer_or_skips_without_a_gpu() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let Some(presenter) = compositor.make_preview_presenter() else {
            return;
        };
        let layer = make_preview_layer(presenter.device(), 4.0, 4.0);
        let red = [0u8, 0, 255, 255];
        let source = full_frame(&red, 1, 1, false, SourceMask::None, [0.0; 4]);

        assert!(!compositor.present_latest_to_layer(&presenter, &layer));
        let _pixels = compositor
            .compose_bgra(4, 4, [0.0, 0.0, 0.0, 1.0], &[source])
            .expect("compose target");

        // Headless layers normally have no drawable, so the return value can be false; the
        // important contract is that the compositor can hand the cached target to the
        // presenter without exposing the raw texture outside this module.
        let _presented = compositor.present_latest_to_layer(&presenter, &layer);
    }

    #[test]
    fn gpu_composites_a_source_quad_over_the_background_or_skips_without_a_gpu() {
        if !metal_available() {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        }
        // 8×8 blue background; a 2×2 solid-green source drawn into the right half
        // (dest x=0.5,y=0, w=0.5,h=1.0 → covers columns 4..8).
        let out = 8usize;
        let green = [0u8, 255, 0, 255].repeat(2 * 2); // BGRA green, 2×2
        let sources = [GpuSource {
            kind: GpuSourceKind::TestPattern,
            bgra: &green,
            content_key: None,
            iosurface: None,
            pixel_buffer: None,
            texture: None,
            width: 2,
            height: 2,
            dest: [0.5, 0.0, 0.5, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        }];
        let pixels = composite_sources(out, out, [0.0, 0.0, 1.0, 1.0], &sources).unwrap();
        assert_eq!(pixels.len(), out * out * 4);

        // Left half stays background blue; right half is the green source.
        assert_eq!(
            pixel(&pixels, out, 1, 4),
            [255, 0, 0, 255],
            "left should be blue"
        );
        assert_eq!(
            pixel(&pixels, out, 6, 4),
            [0, 255, 0, 255],
            "right should be green"
        );
    }
}
