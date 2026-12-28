//! Live backgrounds (plans 190 and 194): shaders behind the screen and camera,
//! on every platform. Ten come from React Bits; Veils, Smoke, Topography,
//! Dot Field, Pixel Valley, Rainy Window, Canyon, Cloudbank and Frost each
//! repeat without a seam.
//!
//! A live background is a bundled picture with a shader attached. The scene's
//! `EffectiveSceneBackground.asset_id` names the look's poster
//! (`live-<id>-<look>`) and `live` names the shader, so every path that can't
//! animate (the legacy FFmpeg graph, the CPU fallbacks, a refused GPU) draws
//! the poster through the picture code that already exists.
//!
//! This module is the one source of truth all renderers share:
//!
//! - [`looks`]: the catalogue (names, looks, speeds) and the uniform packing.
//!   Every renderer gets the same sixteen `vec4`s per pass:
//!   - `u[0] = (target_w, target_h, phase, pixel_scale)`: the pass's render
//!     target, the shader clock (inside one period for a look that repeats)
//!     and one React Bits "CSS pixel" in render pixels (`min(view) / 1080`).
//!   - `u[1] = (view_w, view_h, dim, 0)`: the background's full internal
//!     size (passes like Silk's field or Plasma's coarse trace render smaller
//!     targets) and the Dim style (0–0.8).
//!   - `u[2..16]`: per-look constants ([`looks::LiveLook::statics`]); each
//!     shader's header says what it reads.
//! - [`sizes`]: internal render sizes (soft backgrounds render at most 1080
//!   on their short side and are drawn up; the guard halves them), and the
//!   scratch sizes: Silk's and Beams' fields, Plasma Wave's and Ghost
//!   Fibers' chains, Dither's cells and Ferrofluid's grid.
//! - [`glsl::PassKind`]: full-screen, or instanced quads (Ghost Fibers' dots
//!   and dust, plan 194 N2).
//! - [`steps`]: the backgrounds that draw some pictures once and keep them
//!   (Canyon, Cloudbank, Frost).
//! - [`clock`]: the phase clock (re-based on every change, never jumps).
//! - [`guard`]: the budget guard (full → half → poster, and back one level
//!   at a time after a quiet period).
//! - [`glsl`]: the GLSL ES 3.00 sources (the source of truth; the Linux
//!   renderer and the Electron previews run them as they are, Metal and D3D11
//!   run hand ports checked against golden frames rendered from them).
//! - `metal`, `d3d11`, `gl`: the renderers (macOS, Windows, Linux).
//!
//! Nothing here allocates or runs until a live background is applied: the
//! catalogue is built lazily on first use (the zero-cost-when-off contract).

pub mod clock;
#[cfg(target_os = "windows")]
pub mod d3d11;
#[cfg(any(target_os = "linux", feature = "live-background-gl-check"))]
pub mod gl;
pub mod glsl;
pub mod guard;
pub mod looks;
#[cfg(target_os = "macos")]
pub mod metal;
pub mod room;
pub mod runtime;
pub mod sizes;
pub mod steps;

#[cfg(test)]
mod export;

// The module's surface for every renderer (Metal, D3D11, GLES) and the
// catalogue's users; a binary crate warns about the re-exports a platform's
// build doesn't reach.
#[allow(unused_imports)]
pub use clock::LiveBackgroundClock;
#[allow(unused_imports)]
pub use glsl::{PassBlend, PassKind};
#[allow(unused_imports)]
pub use guard::{GuardLevel, LiveBackgroundGuard};
#[allow(unused_imports)]
pub use looks::{
    ALL_LIVE_BACKGROUNDS, BASE_COLOR, FerrofluidCamera, GhostFibersInstances, LiveLook,
    UNIFORM_VEC4_COUNT, Uniforms, css_id, display_name, ferrofluid_camera, ferrofluid_look_camera,
    ghost_fibers_instances, look_or_first, looks, motion_factor, poster_asset_id, uniforms,
};
pub use runtime::{
    CpuLiveFrame, LiveBackgroundBoard, LiveBackgroundFrameInput, LiveBackgroundRuntime,
    LiveBackgroundTick,
};
#[allow(unused_imports)]
pub use sizes::{
    FerrofluidGrid, PlasmaSizes, beams_field_size, dither_cell, dither_field_size, ferrofluid_grid,
    ghost_fibers_bloom_sizes, internal_size, pixel_valley_field_size, plasma_sizes,
    silk_field_size,
};

use crate::protocol::{LiveBackgroundSpec, LiveBackgroundStillReason};

/// `VIDEORC_LIVE_BACKGROUND_FORCE_STILL=1` forces the poster (debug builds
/// only), for smokes and A/B checks.
pub fn forced_still() -> bool {
    if let Some(forced) = forced_still_test_override() {
        return forced;
    }
    cfg!(debug_assertions)
        && std::env::var("VIDEORC_LIVE_BACKGROUND_FORCE_STILL")
            .map(|value| value == "1")
            .unwrap_or(false)
}

#[cfg(test)]
thread_local! {
    static FORCED_STILL_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Tests force (or un-force) the still on their own thread instead of the
/// process-wide environment, which other tests in the same process read.
#[cfg(all(test, target_os = "macos"))]
pub fn set_forced_still_for_test(forced: Option<bool>) {
    FORCED_STILL_OVERRIDE.with(|cell| cell.set(forced));
}

fn forced_still_test_override() -> Option<bool> {
    #[cfg(test)]
    {
        FORCED_STILL_OVERRIDE.with(|cell| cell.get())
    }
    #[cfg(not(test))]
    {
        None
    }
}

/// The still reason a renderer must report before it even tries the shader,
/// if any.
pub fn preflight_still_reason() -> Option<LiveBackgroundStillReason> {
    forced_still().then_some(LiveBackgroundStillReason::Forced)
}

/// The spec's look, falling back to the first look for an unknown one. The
/// second value is the requested look when it was unknown (for status).
pub fn resolve(spec: &LiveBackgroundSpec) -> (&'static LiveLook, Option<String>) {
    let (look, known) = look_or_first(spec.id, &spec.look);
    (look, (!known).then(|| spec.look.clone()))
}
