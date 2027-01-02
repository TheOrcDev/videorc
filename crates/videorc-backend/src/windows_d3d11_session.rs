use std::collections::BTreeSet;

#[cfg(any(target_os = "windows", test))]
use crate::windows_d3d11_device::DxgiAdapterLuid;
use crate::windows_d3d11_device::WindowsD3d11MediaRole;
use crate::windows_displays::WindowsScreenId;

pub(crate) const WINDOWS_D3D11_MEDIA_ENV: &str = "VIDEORC_WINDOWS_D3D11_MEDIA";
pub(crate) const WINDOWS_REQUIRE_D3D11_MEDIA_ENV: &str = "VIDEORC_WINDOWS_REQUIRE_D3D11_MEDIA";
// How long the capture owner may wait for a picture. It waits on its own
// thread and the pump takes the answer on its next tick, so this never spends
// the pump's deadline; it waits between short asks, so the device stays free
// for the compose meanwhile (`ask_for_a_picture`). With no wait, a request made within about a millisecond
// before the display's refresh finds nothing and the next one finds two
// pictures: a 60 fps take that starts in that phase stays there and shows
// every second picture (#3615, measured on a GTX 1650 SUPER). It stays well
// under half a 60 fps tick, so the answer is there when the pump looks.
const WINDOWS_D3D11_CAPTURE_POLL_WAIT_MS: u32 = 4;
// The D3D11 capture/compositor/Media Foundation path takes every output a
// level 5.1 H.264 encoder must accept (#173): 1440p60 and 4K30 measured on the
// GTX 1650 SUPER host. An encoder that still refuses the size fails the pump's
// startup, and the session falls back to the legacy bridge with that reason.
// 4K60 (level 5.2) stays on the legacy bridge.
const WINDOWS_D3D11_QUALIFIED_MAX_SIDE: u32 = 4096;
const WINDOWS_D3D11_QUALIFIED_MAX_FRAME_MACROBLOCKS: u64 = 36_864;
const WINDOWS_D3D11_QUALIFIED_MAX_MACROBLOCK_RATE: u64 = 983_040;

#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_terminal_source_error(
    terminal_error: Option<&str>,
    stopped: bool,
) -> Option<String> {
    terminal_error.map(str::to_owned).or_else(|| {
        stopped.then(|| "D3D11 session pump stopped without a terminal result".to_string())
    })
}

/// Normalized destination transform + source crop for a caption/highlight
/// overlay layer. Pure so it is unit-tested on every host; the pixel layout
/// comes from the shared compositor oracle, so D3D11 cannot diverge from the
/// CPU and Metal paths (including the highlight's corner anchors).
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_overlay_layer_geometry(
    overlay_size: (u32, u32),
    output_size: (u32, u32),
    rect: crate::overlay_layout::OverlayRect,
    safe_inset: usize,
) -> (
    crate::windows_d3d11_compositor::WindowsD3d11NormalizedTransform,
    crate::windows_d3d11_compositor::WindowsD3d11Crop,
) {
    let overlay_width = overlay_size.0.max(1) as usize;
    let overlay_height = overlay_size.1.max(1) as usize;
    let output_width = output_size.0.max(1) as usize;
    let output_height = output_size.1.max(1) as usize;
    let (source_left, destination_left, destination_top, draw_width) =
        crate::overlay_layout::overlay_blit_layout(
            overlay_width,
            overlay_height,
            output_width,
            output_height,
            rect,
            safe_inset,
        );
    let draw_height = overlay_height.min(output_height);
    (
        crate::windows_d3d11_compositor::WindowsD3d11NormalizedTransform {
            x: destination_left as f32 / output_width as f32,
            y: destination_top as f32 / output_height as f32,
            width: draw_width as f32 / output_width as f32,
            height: draw_height as f32 / output_height as f32,
        },
        crate::windows_d3d11_compositor::WindowsD3d11Crop {
            left: source_left as f32 / overlay_width as f32,
            top: 0.0,
            right: (overlay_width - source_left - draw_width) as f32 / overlay_width as f32,
            bottom: (overlay_height - draw_height) as f32 / overlay_height as f32,
        },
    )
}

/// The Buddy's bubble above the pet's head (plan 168 D16) as a normalized
/// transform and crop: the same oracle as the CPU and Metal paths
/// (`buddy_sprite::buddy_bubble_blit_layout`).
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_bubble_layer_geometry(
    overlay_size: (u32, u32),
    output_size: (u32, u32),
    anchor: crate::buddy_sprite::BuddyBubbleAnchor,
) -> (
    crate::windows_d3d11_compositor::WindowsD3d11NormalizedTransform,
    crate::windows_d3d11_compositor::WindowsD3d11Crop,
) {
    let overlay_width = overlay_size.0.max(1) as usize;
    let overlay_height = overlay_size.1.max(1) as usize;
    let output_width = output_size.0.max(1) as usize;
    let output_height = output_size.1.max(1) as usize;
    let (source_left, destination_left, destination_top, draw_width) =
        crate::buddy_sprite::buddy_bubble_blit_layout(
            overlay_width,
            overlay_height,
            output_width,
            output_height,
            anchor,
        );
    let draw_height = overlay_height.min(output_height);
    (
        crate::windows_d3d11_compositor::WindowsD3d11NormalizedTransform {
            x: destination_left as f32 / output_width as f32,
            y: destination_top as f32 / output_height as f32,
            width: draw_width as f32 / output_width as f32,
            height: draw_height as f32 / output_height as f32,
        },
        crate::windows_d3d11_compositor::WindowsD3d11Crop {
            left: source_left as f32 / overlay_width as f32,
            top: 0.0,
            right: (overlay_width - source_left - draw_width) as f32 / overlay_width as f32,
            bottom: (overlay_height - draw_height) as f32 / overlay_height as f32,
        },
    )
}

/// A banner's draw rect (canvas pixels from `banners::banner_draw_rect`, the
/// oracle the CPU and Metal paths draw at) as the layer's normalized
/// transform (plan 186 S4). The prepared bitmap is the rect's exact size, so
/// the layer needs no crop; a stale bitmap (a re-prepare in flight) is
/// scaled into the rect like Metal does.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_banner_layer_transform(
    draw_rect: (usize, usize, usize, usize),
    output_size: (u32, u32),
) -> crate::windows_d3d11_compositor::WindowsD3d11NormalizedTransform {
    let (x, y, width, height) = draw_rect;
    let output_width = output_size.0.max(1) as f32;
    let output_height = output_size.1.max(1) as f32;
    crate::windows_d3d11_compositor::WindowsD3d11NormalizedTransform {
        x: x as f32 / output_width,
        y: y as f32 / output_height,
        width: width as f32 / output_width,
        height: height as f32 / output_height,
    }
}

/// Banner stacking on D3D11 (plan 186 D5): above the scene and the takeover
/// (z 0 and the source order), below captions (z 10). Later banners draw on
/// top; past the fourth they share z 9 and keep their input order (the scene
/// planner sorts by z, then input order).
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_BANNER_Z_INDEX_BASE: i32 = 6;
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_BANNER_Z_INDEX_TOP: i32 = 9;

#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_banner_z_index(index: usize) -> i32 {
    let index = i32::try_from(index).unwrap_or(i32::MAX);
    WINDOWS_D3D11_BANNER_Z_INDEX_BASE
        .saturating_add(index)
        .min(WINDOWS_D3D11_BANNER_Z_INDEX_TOP)
}

/// The layers one overlay item (the highlight card, captions, the Buddy, a
/// banner) has this tick, and which outputs each draws on (plan 205 S8).
/// The `PreviewBgra` texture is composed on the primary's canvas from the
/// primary's sources, so an item lands there from its primary-canvas layer
/// whenever one exists, else from its auxiliary one, scaled.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11ItemTargets {
    /// The layer laid out on the primary's canvas: the primary leg's own
    /// (`PRIMARY | PREVIEW`) when that leg burns the item; the Preview's
    /// alone (`PREVIEW`) when no encoded leg burns it but the program carries
    /// it (a Clips ring's stream-only item, D2); `None` otherwise.
    pub(crate) primary_canvas:
        Option<crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets>,
    /// The auxiliary leg's layer when that leg burns the item: `AUXILIARY`,
    /// plus `PREVIEW` when the primary does not burn it (the Preview draws
    /// each item once).
    pub(crate) auxiliary_canvas:
        Option<crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets>,
}

/// The rule (plan 205, "The Preview shows the program"), per item, from
/// which encoded legs burn it (`overlay_leg_plan` with the D13 fallbacks, or
/// `banner_leg_carries`) and whether the program carries it
/// (`program_shows`). Each encoded leg keeps exactly its own layer; only the
/// `PREVIEW` bit moves. Pure; the table is the unit test below.
///
/// | primary burns | auxiliary burns | program carries | primary canvas    | auxiliary canvas    |
/// |---------------|-----------------|-----------------|-------------------|---------------------|
/// | yes           | yes             | (yes)           | PRIMARY + PREVIEW | AUXILIARY           |
/// | yes           | no              | (yes)           | PRIMARY + PREVIEW | none                |
/// | no            | yes             | (yes)           | none              | AUXILIARY + PREVIEW |
/// | no            | no              | yes             | PREVIEW           | none                |
/// | no            | no              | no              | none              | none                |
///
/// An item an output carries is in the program by definition (nothing that
/// goes out is missing from the Preview), so `program_carries` decides only
/// the no-leg row: a buffer-only session's ring keeps the recording plan
/// while its Preview shows the idle program, every item with either switch
/// on (D2). In every other session shape the program is the union of the
/// legs' plans, and that row never happens.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_d3d11_item_targets(
    primary_burns: bool,
    auxiliary_burns: bool,
    program_carries: bool,
) -> WindowsD3d11ItemTargets {
    use crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets as Targets;
    let primary_canvas = if primary_burns {
        Some(Targets::PRIMARY.union(Targets::PREVIEW))
    } else if !auxiliary_burns && program_carries {
        Some(Targets::PREVIEW)
    } else {
        None
    };
    let auxiliary_canvas = auxiliary_burns.then(|| {
        if primary_burns {
            Targets::AUXILIARY
        } else {
            Targets::AUXILIARY.union(Targets::PREVIEW)
        }
    });
    WindowsD3d11ItemTargets {
        primary_canvas,
        auxiliary_canvas,
    }
}

/// The pump's Buddy clock (plan 168 S-C4): `output_sequence / fps`, the
/// pump's own deterministic time, the first animation clock on this path.
/// Both legs of a tick read the same value, so the animator steps once per
/// tick and a repeated tick draws exactly what it drew.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_buddy_clock_seconds(output_sequence: u64, render_fps: u32) -> f64 {
    output_sequence as f64 / f64::from(render_fps.max(1))
}

/// When the pump's next render tick is due: the first point after
/// `started_at` on the wall-clock grid `due + k * interval`. Sleeping
/// `interval - elapsed` after each tick added the sleep's overshoot to every
/// period, so a 60fps pump ran near 58 Hz and the CFR encoder writer, which
/// keeps wall time, found no new frame about every half second. A late tick
/// skips the grid points it missed instead of bursting to catch up, like the
/// Windows record compositor's `MissedTickBehavior::Skip`.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_next_render_tick_due(
    due: std::time::Instant,
    started_at: std::time::Instant,
    interval: std::time::Duration,
) -> std::time::Instant {
    let missed = started_at.saturating_duration_since(due).as_nanos() / interval.as_nanos().max(1);
    u32::try_from(missed.saturating_add(1))
        .ok()
        .and_then(|steps| interval.checked_mul(steps))
        .and_then(|step| due.checked_add(step))
        .unwrap_or(started_at + interval)
}

/// The takeover as a D3D11 layer: the whole output frame, edge to edge,
/// scaled to cover (a picture of another aspect is cropped, never
/// letterboxed), whatever the scene's background stage inset (owner fix
/// list 2026-12-17, item 14; the compositor's `takeover_rect_pixels` is the
/// same rule). The caller draws nothing of the scene under it.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_takeover_layer(
    image_size: (u32, u32),
    output_targets: crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets,
) -> Result<crate::windows_d3d11_compositor::WindowsD3d11SceneLayerInput, String> {
    use crate::windows_d3d11_compositor::{
        WindowsD3d11Crop, WindowsD3d11LayerEffects, WindowsD3d11NormalizedTransform,
        WindowsD3d11OutputDimensions, WindowsD3d11SceneFit, WindowsD3d11SceneLayerInput,
        WindowsD3d11SceneMask, WindowsD3d11SceneSourceKind,
    };
    Ok(WindowsD3d11SceneLayerInput {
        source_id: 20,
        source_kind: WindowsD3d11SceneSourceKind::Image,
        source_dimensions: WindowsD3d11OutputDimensions::new(image_size.0, image_size.1)
            .map_err(|error| error.to_string())?,
        transform: WindowsD3d11NormalizedTransform::full_canvas(),
        crop: WindowsD3d11Crop::none(),
        fit: WindowsD3d11SceneFit::Cover,
        pan: [0.0; 2],
        mirror_x: false,
        mask: WindowsD3d11SceneMask::None,
        effects: WindowsD3d11LayerEffects::default(),
        z_index: 0,
        output_targets,
    })
}

/// The Buddy's pet as a D3D11 layer (plan 168 S-B4): the untransformed
/// square (plus the draw's translation) normalized to the leg's output, the
/// atlas cell as the crop, and the 2x2 turn about the pivot for `SceneVs`.
/// The planner keeps the square unclamped so the edge clips, never squashes.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_buddy_sprite_layer(
    source_id: u64,
    sprite: &crate::buddy_sprite::BuddySpriteLayer,
    output_size: (u32, u32),
    output_targets: crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets,
    z_index: i32,
) -> Result<crate::windows_d3d11_compositor::WindowsD3d11SceneLayerInput, String> {
    use crate::windows_d3d11_compositor::{
        WindowsD3d11Crop, WindowsD3d11LayerEffects, WindowsD3d11NormalizedTransform,
        WindowsD3d11OutputDimensions, WindowsD3d11SceneFit, WindowsD3d11SceneLayerInput,
        WindowsD3d11SceneMask, WindowsD3d11SceneSourceKind, WindowsD3d11SpriteTransform,
    };
    let draw = &sprite.draw;
    let atlas = &sprite.atlas;
    let [cell_x, cell_y, cell_width, cell_height] = draw.cell;
    if !draw.is_drawable()
        || cell_x + cell_width > atlas.width
        || cell_y + cell_height > atlas.height
    {
        return Err(format!(
            "Buddy sprite revision {} has an undrawable cell",
            atlas.revision
        ));
    }
    let width = output_size.0.max(1) as f32;
    let height = output_size.1.max(1) as f32;
    let left = draw.center[0] - draw.size / 2.0 + draw.translate[0];
    let top = draw.center[1] - draw.size / 2.0 + draw.translate[1];
    let pivot = draw.pivot_point();
    let atlas_width = atlas.width as f32;
    let atlas_height = atlas.height as f32;
    Ok(WindowsD3d11SceneLayerInput {
        source_id,
        source_kind: WindowsD3d11SceneSourceKind::BuddySprite,
        source_dimensions: WindowsD3d11OutputDimensions::new(atlas.width, atlas.height)
            .map_err(|error| error.to_string())?,
        transform: WindowsD3d11NormalizedTransform {
            x: left / width,
            y: top / height,
            width: draw.size / width,
            height: draw.size / height,
        },
        crop: WindowsD3d11Crop {
            left: cell_x as f32 / atlas_width,
            top: cell_y as f32 / atlas_height,
            right: (atlas.width - cell_x - cell_width) as f32 / atlas_width,
            bottom: (atlas.height - cell_y - cell_height) as f32 / atlas_height,
        },
        fit: WindowsD3d11SceneFit::Cover,
        pan: [0.0; 2],
        mirror_x: false,
        mask: WindowsD3d11SceneMask::None,
        effects: WindowsD3d11LayerEffects {
            opacity: draw.opacity.clamp(0.0, 1.0),
            sprite: Some(WindowsD3d11SpriteTransform {
                affine: draw.affine,
                pivot: [
                    (pivot[0] + draw.translate[0]) / width,
                    (pivot[1] + draw.translate[1]) / height,
                ],
            }),
            ..Default::default()
        },
        z_index,
        output_targets,
    })
}

/// Presenter liveness follows the sources actually required by the effective
/// scene. A valid intentional empty scene is distinct from a failed input.
#[cfg(any(target_os = "windows", test))]
fn windows_scene_sources_live<'a>(
    mut scenes: impl Iterator<Item = &'a crate::protocol::Scene>,
    camera_pixels: bool,
    capture_pixels: bool,
    takeover: Option<bool>,
) -> bool {
    if let Some(available) = takeover {
        return available;
    }
    scenes.all(|scene| {
        let needs = crate::live_layout::required_scene_sources(scene);
        (!needs.camera || camera_pixels) && (!needs.screen || capture_pixels)
    })
}

/// Capture and primary render pool depth for every session shape. Size it so
/// transient fence lag cannot starve a CFR tick into a silent single-frame
/// skip. Screen-camera composition keeps one more full-frame layer in flight,
/// but screen-only sessions need the same depth too: at 60 fps on an i5-8400
/// with a GTX 1650 Super, three slots showed texture pool pressure and cadence
/// loss, while five showed none (#280). Five stays inside the per-format pool
/// ceiling of 8.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_RENDER_POOL_SLOTS: usize = 5;

/// The NV12 texture ceiling the device pool enforces; the primary and
/// auxiliary NV12 buckets share it.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_NV12_POOL_CEILING: usize = crate::windows_d3d11_device::D3D11_MAX_NV12_TEXTURES;

/// How long a Quick Sync stall the Record leg's encoder queue rides out
/// without refusing a frame (#1042). On the Intel UHD 620 the transform's
/// hold per input is about 22 ms (p95), but while the iGPU clock moves it
/// spikes to 70–220 ms mid-take. The transform keeps issuing input credits
/// through those spikes (0 credit refusals in 29 takes on 0.35.0); Videorc's
/// own cap of 4 inputs refused 4–80 frames per spike and failed one take in
/// nine at 2.7% short.
///
/// #3113: 200 ms was not enough on an Iris Xe laptop recording 1080p30
/// Screen + Camera with Quick Sync. Holds averaged 160 ms and reached 651 ms,
/// and the 6-input queue that 200 ms gives at 30 fps refused 77 frames in the
/// take's last 36 s. 400 ms gives 12 inputs at 30 fps (about 19 MB more NV12
/// at 1080p); at 60 fps the NV12 ceiling still bounds it.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_RECORD_HOLD_BUDGET_MS: u32 = 400;

/// The depth #1042 shipped, kept for a device that cannot allocate the
/// deeper pool (#3113): at 4K30 the 400 ms queue adds six NV12 surfaces,
/// about 71 MiB, and the pool allocates every surface before the session
/// starts.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_RECORD_FALLBACK_HOLD_BUDGET_MS: u32 = 200;

/// The Record leg never queues fewer inputs than #1362 shipped.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_RECORD_MIN_IN_FLIGHT: usize = 4;

/// The auxiliary (Stream) leg's NV12 bucket.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_AUXILIARY_NV12_SLOTS: usize = 3;

/// How the primary leg's Media Foundation encoder is pipelined (#1042).
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowsD3d11PrimaryEncoderPlan {
    low_latency: bool,
    /// Inputs the encoder may hold at once (Videorc's own cap; the transform
    /// also has to issue a credit for each).
    in_flight: usize,
    nv12_slots: usize,
}

/// #1042: on the Intel UHD 620, Quick Sync holds each 1080p60 input for
/// about 19 ms (p95), longer than one frame. In low-latency mode the
/// transform hands out input credits one at a time, and Videorc capped the
/// encoder at two inputs in flight, so 60 fps lasted only while that hold
/// stayed under about 33 ms. When the iGPU's clock moved it rose to 50–136 ms
/// for a second or two, the encoder refused hundreds of inputs, and about
/// one take in eight came up 4–12% short while composition held 60 fps. A
/// recording has no latency budget, so the Record leg runs the transform in
/// its pipelined mode with more inputs in flight. A live (Stream) leg keeps
/// low latency and the original depth.
///
/// The Record queue is sized in time, not frames: enough inputs to cover
/// `WINDOWS_D3D11_RECORD_HOLD_BUDGET_MS` at the leg's frame rate (12 at
/// 30 fps; 60 fps reaches the ceiling at 14), bounded by the NV12 ceiling left after an auxiliary
/// leg's bucket. The NV12 bucket must hold the encoder's inputs plus the
/// texture being composed and the newest published frame, hence
/// `nv12_slots = in_flight + 2`.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_primary_encoder_plan(
    record: bool,
    has_auxiliary: bool,
    fps: u32,
) -> WindowsD3d11PrimaryEncoderPlan {
    windows_d3d11_primary_encoder_plan_for_budget(
        record,
        has_auxiliary,
        fps,
        WINDOWS_D3D11_RECORD_HOLD_BUDGET_MS,
    )
}

/// The plans a session start tries in order: the 400 ms Record queue, then,
/// only when it is deeper, the 200 ms queue #1042 shipped, for a device
/// whose texture allocation refuses the deeper pool (#3113).
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_primary_encoder_plans(
    record: bool,
    has_auxiliary: bool,
    fps: u32,
) -> Vec<WindowsD3d11PrimaryEncoderPlan> {
    let preferred = windows_d3d11_primary_encoder_plan(record, has_auxiliary, fps);
    let fallback = windows_d3d11_primary_encoder_plan_for_budget(
        record,
        has_auxiliary,
        fps,
        WINDOWS_D3D11_RECORD_FALLBACK_HOLD_BUDGET_MS,
    );
    let mut plans = vec![preferred];
    if fallback.nv12_slots < preferred.nv12_slots {
        plans.push(fallback);
    }
    plans
}

/// Whether a start that failed with `code` is retried with the next,
/// shallower plan: only when creating the pool's textures failed.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_retry_at_shallower_depth(
    code: crate::windows_d3d11_device::WindowsD3d11ErrorCode,
) -> bool {
    code == crate::windows_d3d11_device::WindowsD3d11ErrorCode::TextureCreationFailed
}

#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_primary_encoder_plan_for_budget(
    record: bool,
    has_auxiliary: bool,
    fps: u32,
    hold_budget_ms: u32,
) -> WindowsD3d11PrimaryEncoderPlan {
    if !record {
        return WindowsD3d11PrimaryEncoderPlan {
            low_latency: true,
            in_flight: 2,
            nv12_slots: WINDOWS_D3D11_RENDER_POOL_SLOTS,
        };
    }
    let available_slots = if has_auxiliary {
        WINDOWS_D3D11_NV12_POOL_CEILING - WINDOWS_D3D11_AUXILIARY_NV12_SLOTS
    } else {
        WINDOWS_D3D11_NV12_POOL_CEILING
    };
    let budget_inputs = usize::try_from(
        u64::from(fps)
            .saturating_mul(u64::from(hold_budget_ms))
            .div_ceil(1000),
    )
    .unwrap_or(usize::MAX);
    let in_flight = budget_inputs
        .max(WINDOWS_D3D11_RECORD_MIN_IN_FLIGHT)
        .min(available_slots - 2);
    WindowsD3d11PrimaryEncoderPlan {
        low_latency: false,
        in_flight,
        nv12_slots: in_flight + 2,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11MediaMode {
    Disabled,
    Automatic,
    Required,
}

impl WindowsD3d11MediaMode {
    pub(crate) fn from_process_env() -> Result<Self, String> {
        Self::from_env_values(
            std::env::var(WINDOWS_D3D11_MEDIA_ENV).ok().as_deref(),
            std::env::var(WINDOWS_REQUIRE_D3D11_MEDIA_ENV)
                .ok()
                .as_deref(),
        )
    }

    pub(crate) fn from_env_values(
        media: Option<&str>,
        require: Option<&str>,
    ) -> Result<Self, String> {
        let media = match media.map(str::trim) {
            None | Some("") | Some("1") | Some("true") | Some("on") | Some("auto")
            | Some("automatic") => Self::Automatic,
            Some("0") | Some("false") | Some("off") | Some("disabled") => Self::Disabled,
            Some("required") | Some("require") => Self::Required,
            Some(value) => {
                return Err(format!(
                    "{WINDOWS_D3D11_MEDIA_ENV} has unsupported value {value:?}; use auto, required, or disabled"
                ));
            }
        };
        let require = match require.map(str::trim) {
            None | Some("") | Some("0") | Some("false") | Some("off") => false,
            Some("1") | Some("true") | Some("on") | Some("required") => true,
            Some(value) => {
                return Err(format!(
                    "{WINDOWS_REQUIRE_D3D11_MEDIA_ENV} has unsupported value {value:?}; use 1 or 0"
                ));
            }
        };
        if require && media == Self::Disabled {
            return Err(format!(
                "{WINDOWS_REQUIRE_D3D11_MEDIA_ENV}=1 conflicts with {WINDOWS_D3D11_MEDIA_ENV}=disabled"
            ));
        }
        Ok(if require { Self::Required } else { media })
    }

    pub(crate) const fn is_required(self) -> bool {
        matches!(self, Self::Required)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11VideoPlan {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) fps: u32,
    pub(crate) bitrate_kbps: u32,
}

/// The output is inside H.264 level 5.1: at most 36,864 macroblocks a frame
/// and 983,040 a second, no side past 4096. That holds 1440p60, 4K30 and their
/// portrait twins; 4K60 needs level 5.2 and stays on the legacy bridge.
pub(crate) fn windows_d3d11_output_fits_qualified_envelope(video: WindowsD3d11VideoPlan) -> bool {
    let macroblocks = u64::from(video.width.div_ceil(16)) * u64::from(video.height.div_ceil(16));
    video.width.max(video.height) <= WINDOWS_D3D11_QUALIFIED_MAX_SIDE
        && macroblocks <= WINDOWS_D3D11_QUALIFIED_MAX_FRAME_MACROBLOCKS
        && macroblocks * u64::from(video.fps) <= WINDOWS_D3D11_QUALIFIED_MAX_MACROBLOCK_RATE
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsD3d11SessionRequest {
    pub(crate) platform_supported: bool,
    pub(crate) screen_id: Option<String>,
    pub(crate) window_selected: bool,
    pub(crate) screen_available: bool,
    pub(crate) source_width: Option<u32>,
    pub(crate) source_height: Option<u32>,
    pub(crate) supported_layout: bool,
    pub(crate) camera_required: bool,
    pub(crate) camera_source_available: bool,
    /// Shipping scene semantics that do not yet have a D3D11 layer/input
    /// mapping. Keeping this explicit makes each future bounded `BgraUpload`
    /// source a selector capability change rather than a silent omission.
    /// An explicit scene adds what `windows_d3d11_unmapped_scene_features`
    /// names; its background, takeover, screen and camera layers are mapped.
    pub(crate) unsupported_scene_features: Vec<String>,
    pub(crate) media_foundation_selected: bool,
    pub(crate) record_enabled: bool,
    pub(crate) stream_enabled: bool,
    pub(crate) primary: WindowsD3d11VideoPlan,
    pub(crate) auxiliary: Option<WindowsD3d11VideoPlan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsD3d11NaturalFallback {
    pub(crate) code: &'static str,
    pub(crate) detail: String,
}

impl std::fmt::Display for WindowsD3d11NaturalFallback {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsD3d11SessionPlan {
    pub(crate) screen_id: String,
    pub(crate) source_width: u32,
    pub(crate) source_height: u32,
    pub(crate) primary: WindowsD3d11VideoPlan,
    pub(crate) auxiliary: Option<WindowsD3d11VideoPlan>,
    pub(crate) camera_required: bool,
    /// The presenter is generation-bound after the media pump starts, so a
    /// normal session has no preview target at its startup claim gate. Preview
    /// tickets become required only while a trusted presenter generation is
    /// configured.
    pub(crate) preview_required_at_startup: bool,
    pub(crate) primary_role: WindowsD3d11MediaRole,
    pub(crate) roles: BTreeSet<WindowsD3d11MediaRole>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowsD3d11SessionSelection {
    Disabled,
    Candidate(WindowsD3d11SessionPlan),
    NaturalFallback(WindowsD3d11NaturalFallback),
}

/// The visible layers of a requested scene the D3D11 scene plan cannot draw
/// (#1067). The plan maps the background (picture or live), the image
/// takeover, and screen and camera sources; a visible test pattern would be
/// skipped and a window source would be drawn from the display, so either
/// keeps the session on the compositor that draws them.
pub(crate) fn windows_d3d11_unmapped_scene_features(
    scene: &crate::protocol::Scene,
) -> Vec<&'static str> {
    use crate::protocol::SceneSourceKind;
    let visible = |kind: SceneSourceKind| {
        scene
            .sources
            .iter()
            .any(|source| source.visible && source.kind == kind)
    };
    let mut features = Vec::new();
    if visible(SceneSourceKind::TestPattern) {
        features.push("test-pattern");
    }
    if visible(SceneSourceKind::Window) {
        features.push("window-source");
    }
    features
}

fn fallback_or_required(
    mode: WindowsD3d11MediaMode,
    code: &'static str,
    detail: impl Into<String>,
) -> Result<WindowsD3d11SessionSelection, String> {
    let fallback = WindowsD3d11NaturalFallback {
        code,
        detail: detail.into(),
    };
    if mode.is_required() {
        Err(format!(
            "{WINDOWS_REQUIRE_D3D11_MEDIA_ENV}=1 rejected session startup: {fallback}"
        ))
    } else {
        Ok(WindowsD3d11SessionSelection::NaturalFallback(fallback))
    }
}

/// What a start asks of the encoders: width, height and rate of the primary
/// output and of the second encoder, when there is one.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct MediaEncoderSetup {
    primary: (u32, u32, u32),
    auxiliary: Option<(u32, u32, u32)>,
}

#[cfg(any(target_os = "windows", test))]
impl MediaEncoderSetup {
    fn new(primary: WindowsD3d11VideoPlan, auxiliary: Option<WindowsD3d11VideoPlan>) -> Self {
        let video = |plan: WindowsD3d11VideoPlan| (plan.width, plan.height, plan.fps);
        Self {
            primary: video(primary),
            auxiliary: auxiliary.map(video),
        }
    }
}

/// Where a monitor's sessions could encode (#3619), per monitor adapter and
/// setup: a card that refused a heavy take says nothing about a light one,
/// which stays on the monitor's own card.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default)]
struct MediaAdapterMemories(
    std::collections::BTreeMap<(DxgiAdapterLuid, MediaEncoderSetup), MediaAdapterMemory>,
);

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct MediaAdapterMemory {
    /// The hardware adapters in DXGI's order. It changes with the displays,
    /// and which encoders start changes with it, so another order starts over.
    hardware: Vec<DxgiAdapterLuid>,
    works_on: DxgiAdapterLuid,
}

#[cfg(target_os = "windows")]
static MEDIA_ADAPTERS: std::sync::Mutex<MediaAdapterMemories> =
    std::sync::Mutex::new(MediaAdapterMemories(std::collections::BTreeMap::new()));

#[cfg(any(target_os = "windows", test))]
impl MediaAdapterMemories {
    fn order(
        &self,
        monitor: DxgiAdapterLuid,
        setup: MediaEncoderSetup,
        hardware: &[DxgiAdapterLuid],
    ) -> Vec<DxgiAdapterLuid> {
        media_adapter_order(monitor, hardware, self.0.get(&(monitor, setup)))
    }

    fn remember(
        &mut self,
        monitor: DxgiAdapterLuid,
        setup: MediaEncoderSetup,
        hardware: &[DxgiAdapterLuid],
        works_on: DxgiAdapterLuid,
    ) {
        self.0.insert(
            (monitor, setup),
            MediaAdapterMemory {
                hardware: hardware.to_vec(),
                works_on,
            },
        );
    }
}

/// Whether an encoder's refusal says anything about the next start. A wait
/// that ran out (a busy PC) and a card whose encoder sessions are all taken
/// do not.
#[cfg(any(target_os = "windows", test))]
fn encoder_refusal_lasts(error: &crate::windows_d3d11_device::WindowsD3d11Error) -> bool {
    use crate::windows_mf_rejections::{FailureMemory, failure_memory};
    error.code != crate::windows_d3d11_device::WindowsD3d11ErrorCode::ResponseTimeout
        && failure_memory(&error.detail) == FailureMemory::Week
}

/// The adapters a session tries, in order: the one that drives the monitor,
/// then the others. A start that already had to look elsewhere is remembered,
/// so the next one does not wait for the same refusal again.
#[cfg(any(target_os = "windows", test))]
fn media_adapter_order(
    monitor: DxgiAdapterLuid,
    hardware: &[DxgiAdapterLuid],
    memory: Option<&MediaAdapterMemory>,
) -> Vec<DxgiAdapterLuid> {
    // The remembered adapter comes first, and the others still follow it: its
    // encoder can stop starting too.
    let mut order = Vec::with_capacity(hardware.len() + 1);
    for luid in memory
        .filter(|memory| memory.hardware == hardware)
        .map(|memory| memory.works_on)
        .into_iter()
        .chain([monitor])
        .chain(hardware.iter().copied())
    {
        if !order.contains(&luid) {
            order.push(luid);
        }
    }
    order
}

/// Whether a recovery's new generation follows the one the device lost. The
/// start's first try must be the immediate successor, so nothing else came in
/// between; when no encoder started there, its later tries on the other
/// adapters (#3619) took the generations after it.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn recovered_generation_follows(
    failed_generation: u64,
    first_try_generation: u64,
    recovered_generation: u64,
) -> Result<(), String> {
    let expected = failed_generation.saturating_add(1);
    if first_try_generation == expected && recovered_generation >= expected {
        return Ok(());
    }
    Err(format!(
        "D3D11 recovery expected generation {expected}, received {recovered_generation} (first try {first_try_generation})"
    ))
}

pub(crate) fn select_windows_d3d11_session(
    mode: WindowsD3d11MediaMode,
    request: WindowsD3d11SessionRequest,
) -> Result<WindowsD3d11SessionSelection, String> {
    if mode == WindowsD3d11MediaMode::Disabled {
        return Ok(WindowsD3d11SessionSelection::Disabled);
    }
    if !request.platform_supported {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-platform-unsupported",
            "the unified D3D11 media authority is available only on Windows",
        );
    }
    if !request.media_foundation_selected {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-foundation-not-selected",
            "the effective encoder is not the Media Foundation H.264 bridge",
        );
    }
    if request.window_selected {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-window-capture-unsupported",
            "the first production D3D11 session supports DXGI monitor capture only",
        );
    }
    if !request.supported_layout {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-layout-unsupported",
            "the selected layout needs sources that are not yet mapped into the D3D11 scene plan",
        );
    }
    if !request.unsupported_scene_features.is_empty() {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-scene-features-unsupported",
            format!(
                "the D3D11 scene input map does not yet support: {}",
                request.unsupported_scene_features.join(", ")
            ),
        );
    }
    if request.camera_required && !request.camera_source_available {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-camera-source-unavailable",
            "the screen-camera layout requires a live camera frame source for its measured GPU upload",
        );
    }
    if !request.record_enabled && !request.stream_enabled {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-no-output",
            "the session has neither a recording nor a livestream output",
        );
    }
    let Some(screen_id) = request.screen_id else {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-screen-missing",
            "no DXGI monitor was selected",
        );
    };
    if WindowsScreenId::parse(&screen_id).is_none() {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-screen-id-invalid",
            "the selected screen does not name a Windows monitor",
        );
    }
    if !request.screen_available {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-screen-unavailable",
            format!("selected monitor {screen_id} is not currently available"),
        );
    }
    let (Some(source_width), Some(source_height)) = (request.source_width, request.source_height)
    else {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-screen-dimensions-missing",
            format!("selected monitor {screen_id} did not report native dimensions"),
        );
    };
    if source_width == 0 || source_height == 0 {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-screen-dimensions-invalid",
            format!("selected monitor {screen_id} reported {source_width}x{source_height}"),
        );
    }
    if !windows_d3d11_output_fits_qualified_envelope(request.primary) {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-primary-output-unqualified",
            format!(
                "the D3D11/Media Foundation path takes outputs within H.264 level 5.1 (up to 4K30 or 1440p60); primary output is {}x{} at {} fps",
                request.primary.width, request.primary.height, request.primary.fps
            ),
        );
    }
    if let Some(auxiliary) = request.auxiliary
        && !windows_d3d11_output_fits_qualified_envelope(auxiliary)
    {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-auxiliary-output-unqualified",
            format!(
                "the D3D11/Media Foundation path takes outputs within H.264 level 5.1 (up to 4K30 or 1440p60); auxiliary output is {}x{} at {} fps",
                auxiliary.width, auxiliary.height, auxiliary.fps
            ),
        );
    }
    if !request.primary.width.is_multiple_of(2)
        || !request.primary.height.is_multiple_of(2)
        || request.primary.fps == 0
    {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-primary-profile-invalid",
            "the primary NV12 output requires even, non-zero dimensions and a non-zero frame rate",
        );
    }
    if let Some(auxiliary) = request.auxiliary
        && (!auxiliary.width.is_multiple_of(2)
            || !auxiliary.height.is_multiple_of(2)
            || auxiliary.fps == 0)
    {
        return fallback_or_required(
            mode,
            "windows-d3d11-media-auxiliary-profile-invalid",
            "the auxiliary NV12 output requires even, non-zero dimensions and a non-zero frame rate",
        );
    }

    let primary_role = if request.auxiliary.is_some() || !request.stream_enabled {
        WindowsD3d11MediaRole::Record
    } else {
        WindowsD3d11MediaRole::Stream
    };
    let mut roles = BTreeSet::from([
        WindowsD3d11MediaRole::Compositor,
        WindowsD3d11MediaRole::Preview,
        primary_role,
    ]);
    if request.auxiliary.is_some() {
        roles.insert(WindowsD3d11MediaRole::Stream);
    }
    Ok(WindowsD3d11SessionSelection::Candidate(
        WindowsD3d11SessionPlan {
            screen_id,
            source_width,
            source_height,
            primary: request.primary,
            auxiliary: request.auxiliary,
            camera_required: request.camera_required,
            preview_required_at_startup: false,
            primary_role,
            roles,
        },
    ))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11StartupEvidence {
    pub(crate) capture_started: bool,
    pub(crate) resumed_committed_sources: bool,
    pub(crate) preview_ticket: bool,
    pub(crate) primary_ticket: bool,
    pub(crate) auxiliary_ticket: bool,
    pub(crate) primary_encoder_attached: bool,
    pub(crate) auxiliary_encoder_attached: bool,
}

pub(crate) fn validate_windows_d3d11_startup_evidence(
    mode: WindowsD3d11MediaMode,
    plan: &WindowsD3d11SessionPlan,
    evidence: WindowsD3d11StartupEvidence,
) -> Result<Option<WindowsD3d11NaturalFallback>, String> {
    let missing = if !evidence.capture_started && !evidence.resumed_committed_sources {
        Some((
            "windows-d3d11-media-capture-not-started",
            "capture did not start on the D3D11 media authority",
        ))
    } else if plan.preview_required_at_startup && !evidence.preview_ticket {
        Some((
            "windows-d3d11-media-preview-ticket-missing",
            "the compositor did not publish a role-bound BGRA preview ticket",
        ))
    } else if !evidence.primary_ticket {
        Some((
            "windows-d3d11-media-primary-ticket-missing",
            "the compositor did not publish a role-bound primary NV12 ticket",
        ))
    } else if plan.auxiliary.is_some() && !evidence.auxiliary_ticket {
        Some((
            "windows-d3d11-media-auxiliary-ticket-missing",
            "the compositor did not publish a role-bound auxiliary NV12 ticket",
        ))
    } else if !evidence.primary_encoder_attached {
        Some((
            "windows-d3d11-media-primary-encoder-unattached",
            "the primary NV12 ticket was not attached to its Media Foundation surface encoder",
        ))
    } else if plan.auxiliary.is_some() && !evidence.auxiliary_encoder_attached {
        Some((
            "windows-d3d11-media-auxiliary-encoder-unattached",
            "the auxiliary NV12 ticket was not attached to its Media Foundation surface encoder",
        ))
    } else {
        None
    };
    let Some((code, detail)) = missing else {
        return Ok(None);
    };
    let fallback = WindowsD3d11NaturalFallback {
        code,
        detail: detail.to_string(),
    };
    if mode.is_required() {
        Err(format!(
            "{WINDOWS_REQUIRE_D3D11_MEDIA_ENV}=1 rejected session startup: {fallback}"
        ))
    } else {
        Ok(Some(fallback))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowsD3d11CfrTick {
    output_sequence: u64,
    source_sequence: u64,
    repeated_source: bool,
}

/// Win11 grind B7: whether a tick drew the captured screen frame already on
/// air because capture had nothing new, the only ticks a still screen
/// explains. A blank tick or a resume bootstrap (`source_sequence` 0) drew no
/// captured frame, and a tick while the capture source has failed or is
/// being retired holds a frame for a fault, not a still screen.
fn tick_held_screen_frame(tick: &WindowsD3d11CfrTick, capture_faulted: bool) -> bool {
    tick.repeated_source && tick.source_sequence != 0 && !capture_faulted
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct WindowsD3d11CfrSequencer {
    output_sequence: u64,
    source_sequence: Option<u64>,
    /// Counts source replacements, so a source frame is named by its binding
    /// as well as its sequence (two bindings' clocks can share a number).
    source_epoch: u64,
}

impl WindowsD3d11CfrSequencer {
    fn replace_source(&mut self) {
        // Capture sequences restart per binding; encoder time never does.
        self.source_sequence = None;
        self.source_epoch = self.source_epoch.wrapping_add(1);
    }
    /// The newest source frame the sequencer accepted, by binding and
    /// sequence. Recorded after a publish, it names the frame on air.
    fn source_frame(&self) -> Option<(u64, u64)> {
        self.source_sequence
            .map(|sequence| (self.source_epoch, sequence))
    }
    fn advance_blank(&mut self) -> Result<Option<WindowsD3d11CfrTick>, String> {
        if self.output_sequence == 0 {
            return Ok(None);
        }
        self.output_sequence = self
            .output_sequence
            .checked_add(1)
            .ok_or_else(|| "D3D11 CFR output sequence was exhausted".to_string())?;
        Ok(Some(WindowsD3d11CfrTick {
            output_sequence: self.output_sequence,
            source_sequence: 0,
            repeated_source: true,
        }))
    }
    fn advance(
        &mut self,
        new_source_sequence: Option<u64>,
    ) -> Result<Option<WindowsD3d11CfrTick>, String> {
        let repeated_source = new_source_sequence.is_none();
        if let Some(sequence) = new_source_sequence {
            if sequence == 0
                || self
                    .source_sequence
                    .is_some_and(|previous| sequence <= previous)
            {
                return Err(format!(
                    "D3D11 capture sequence {sequence} did not advance beyond {:?}",
                    self.source_sequence
                ));
            }
            self.source_sequence = Some(sequence);
        }
        let Some(source_sequence) = self.source_sequence else {
            return Ok(None);
        };
        self.output_sequence = self
            .output_sequence
            .checked_add(1)
            .ok_or_else(|| "D3D11 CFR output sequence was exhausted".to_string())?;
        Ok(Some(WindowsD3d11CfrTick {
            output_sequence: self.output_sequence,
            source_sequence,
            repeated_source,
        }))
    }
}

/// The second half of one render tick's native capture poll: the right to ask
/// for the next picture, which only [`take_capture_answer`] hands out.
///
/// The capture owner answers a request on its own thread, so an answer is
/// usually there on the next tick. Each tick takes that answer, uses it, and
/// then asks for the next picture. Asking only on a tick that began with no
/// request outstanding brought a new picture on every second tick, half the
/// output rate (#3615). Asking before the answer is used would need one more
/// capture texture, and would ask a capture that has just failed.
#[cfg(any(target_os = "windows", test))]
#[must_use = "a tick that never asks gets no picture on the next one"]
struct CaptureTurn(());

/// Takes the answer to the outstanding request, if it is ready.
#[cfg(any(target_os = "windows", test))]
fn take_capture_answer<P, A>(
    pending: &mut Option<P>,
    poll: impl FnOnce(&mut P) -> Option<A>,
) -> (Option<A>, CaptureTurn) {
    let answer = pending.as_mut().and_then(poll);
    if answer.is_some() {
        *pending = None;
    }
    (answer, CaptureTurn(()))
}

#[cfg(any(target_os = "windows", test))]
impl CaptureTurn {
    /// Asks for the next picture, unless a request is still outstanding.
    fn ask_next<P, E>(
        self,
        pending: &mut Option<P>,
        may_ask: bool,
        ask: impl FnOnce() -> Result<P, E>,
    ) -> Result<(), E> {
        if may_ask && pending.is_none() {
            *pending = Some(ask()?);
        }
        Ok(())
    }
}

/// Plan 210 S7 (Hide screen): how long the media loop keeps the frame it
/// already had on air at a Hide edge while it waits for the gate's still.
/// `screen.hide` covers the stores in 55–70 ms on a GTX 1650 SUPER (#1329);
/// past this bound the loop draws no screen until the still arrives.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_D3D11_PRIVACY_EDGE_HOLD: std::time::Duration = std::time::Duration::from_millis(300);

/// Plan 210 S7 (Hide screen): the gate as the media loop last acted on it.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SeenPrivacy {
    hidden: bool,
    span: u64,
}

#[cfg(any(target_os = "windows", test))]
impl SeenPrivacy {
    /// Whether the loop has an edge to act on now. A hide and its Show can
    /// both come between two ticks (the span moved, the screen is visible
    /// again): that is a Show edge like any other, or a native frame taken
    /// while the screen was hidden could still take over. A Show and the next
    /// hide between two ticks change nothing: the still is on air already.
    fn edge(&mut self, now: crate::screen_privacy::ScreenPrivacyView) -> bool {
        let edge = now.hidden != self.hidden || (!now.hidden && now.span != self.span);
        *self = Self {
            hidden: now.hidden,
            span: now.span,
        };
        edge
    }
}

/// Plan 210 S7 (Hide screen): whether the frame in hand at a Hide edge may be
/// held. Only when it is the frame last published: a tick that acquired a
/// newer frame and then skipped its publish (composition pressure, a startup
/// gate) leaves a frame in hand that never went on air, possibly captured
/// after the press, and publishing it after the edge would put a new live
/// frame on air while hidden. Such a frame is dropped as before the hold.
#[cfg(any(target_os = "windows", test))]
fn privacy_edge_may_hold(in_hand: Option<(u64, u64)>, published: Option<(u64, u64)>) -> bool {
    in_hand.is_some() && in_hand == published
}

/// Plan 210 S7 (Hide screen): at a Hide edge the frame in hand (captured
/// before the loop saw the edge, and already composed on air) stays until
/// the gate's still is read, but never past `hold_until`. Dropping it at the
/// edge drew ticks with no screen until the still came: two black frames on
/// the recording, every stream and Clips at 30 fps. No newer live frame is
/// taken meanwhile. Returns whether the hold ended this tick; the caller then
/// drops the held frame and restarts the source fence for the store's clock.
#[cfg(any(target_os = "windows", test))]
fn privacy_edge_hold_ends(
    hold_until: &mut Option<std::time::Instant>,
    now: std::time::Instant,
    still_read: bool,
) -> bool {
    let Some(until) = *hold_until else {
        return false;
    };
    if still_read || now >= until {
        *hold_until = None;
        return true;
    }
    false
}

/// Plan 210 D8 (Hide screen's Show edge): whether a native capture frame
/// acquired after a Show may take over from the store's stand-in. Only one
/// the capture dated at or after the Show: Desktop Duplication hands over the
/// last frame it presented, which can be from before the Show, and Windows
/// Graphics Capture can have one queued. The date is the desktop's, never the
/// pointer's: a mouse move after the Show also hands over a frame, drawn on
/// the desktop from before it. An undated frame never takes over;
/// the stand-in keeps drawing the store, whose own gate holds anything it
/// can't trust.
#[cfg(any(target_os = "windows", test))]
fn native_frame_may_take_over_after_show(
    captured_at: Option<std::time::Instant>,
    shown_at: Option<std::time::Instant>,
) -> bool {
    match shown_at {
        None => true,
        Some(shown_at) => captured_at.is_some_and(|captured_at| captured_at >= shown_at),
    }
}

/// Plan 210 S7 (Hide screen): the first native frame after a Show takes over
/// from the BGRA stand-in. The stand-in's sequences are the preview store's,
/// the native frame's are the capture owner's: two clocks, so the source
/// fence restarts with the takeover, as it does for any source replacement
/// (encoder time never does). Without it the first live frame after a Show
/// reads as a capture that went backwards and the recording ends.
fn take_over_from_privacy_stand_in(
    cfr: &mut WindowsD3d11CfrSequencer,
    resume_pending: &mut bool,
) -> bool {
    if !std::mem::take(resume_pending) {
        return false;
    }
    cfr.replace_source();
    true
}

/// #3113: whether the preview store's CPU copies may slow to the direct
/// path's pace (10 a second). Only while the session's own capture draws the
/// screen: the store's frames are then a stand-in nobody draws. Hidden, and
/// until the first native frame after a Show, the loop composes from the
/// store, and after a screen switch or a capture loss it draws the store for
/// good; then the store copies every frame again.
#[cfg(any(target_os = "windows", test))]
fn preview_store_copies_may_slow(
    native_capture: bool,
    privacy_hidden: bool,
    privacy_resume_pending: bool,
) -> bool {
    native_capture && !privacy_hidden && !privacy_resume_pending
}

#[cfg(target_os = "windows")]
mod runtime {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Condvar, Mutex as StdMutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::captions::{
        CaptionOverlay, CaptionOverlaySlot, CaptionOverlaySlots, current_caption_overlay,
        current_caption_overlays,
    };
    use crate::compositor::{
        CompositorFrameExportHandle, CompositorFrameStore, CompositorPixelFormat,
        caption_overlay_safe_inset,
    };
    use crate::frame_store::{FrameHandle, FrameStore};
    use crate::preview_camera::PreviewCameraFrameSource;
    use crate::protocol::{LayoutSettings, SceneSourceKind};
    use crate::recording_timeline::RecordingStartPhase;
    use crate::scene_geometry::{
        SceneFit, SceneMask, camera_chroma_key, camera_mask, resolved_camera_transform,
        scene_crop_from_transform, scene_source_fit,
    };
    use crate::state::{
        WindowsD3d11MediaCoordinatorSlot, WindowsD3d11MediaRoleHandle, acquire_windows_d3d11_media,
    };
    use crate::windows_d3d11_cameras::{
        CameraPicture, CameraUpload, OTHER_CAMERA_UPLOAD_ID_BASE, SessionCameras, main_picture,
        picture_for,
    };
    use crate::windows_d3d11_capture::{
        WindowsD3d11CapturePlan, WindowsD3d11WgcCursorExclusionProbe,
    };
    use crate::windows_d3d11_compositor::{
        WindowsD3d11CanvasOrientation, WindowsD3d11ChromaKey, WindowsD3d11Crop,
        WindowsD3d11EncodedOutputPlan, WindowsD3d11EncodedOutputRole, WindowsD3d11LayerEffects,
        WindowsD3d11NormalizedTransform, WindowsD3d11OutputDimensions, WindowsD3d11SceneFit,
        WindowsD3d11SceneLayerInput, WindowsD3d11SceneMask, WindowsD3d11SceneOutputTargets,
        WindowsD3d11ScenePlanRequest, WindowsD3d11SceneSourceKind, WindowsD3d11UploadPixelOrder,
        build_windows_d3d11_scene_plan,
    };
    use crate::windows_d3d11_device::{
        DxgiAdapterLuid, WindowsD3d11BgraTextureDescriptor, WindowsD3d11ComposedTextureKind,
        WindowsD3d11CompositionConsumers, WindowsD3d11CompositionSource, WindowsD3d11DeviceStatus,
        WindowsD3d11Error, WindowsD3d11ErrorCode, WindowsD3d11MediaClient, WindowsD3d11MediaRole,
        WindowsD3d11Nv12TextureDescriptor, WindowsD3d11TextureFormat,
        WindowsD3d11TextureLeaseTicket, WindowsD3d11TexturePoolConfig, WindowsD3d11TicketedTexture,
        WindowsD3d11UploadPixels, WindowsDxgiOutputSelection,
    };
    use crate::windows_d3d11_preview::{WindowsD3d11PresenterStatus, WindowsD3d11PreviewPlacement};
    use crate::windows_media_foundation_encoder::MediaFoundationEncoderConfig;

    use super::{
        WindowsD3d11CfrSequencer, WindowsD3d11CfrTick, WindowsD3d11SessionPlan,
        WindowsD3d11StartupEvidence, tick_held_screen_frame, windows_d3d11_terminal_source_error,
    };

    /// Plan 210 D8: when a native frame's desktop was presented, on `Instant`'s clock, from
    /// its own counter (the QPC time of its desktop's last present, or Windows
    /// Graphics Capture's `SystemRelativeTime`).
    fn native_desktop_instant(
        metadata: &crate::windows_d3d11_capture::WindowsD3d11CaptureSubmissionMetadata,
    ) -> Option<Instant> {
        use crate::windows_d3d11_capture::WindowsD3d11CaptureTimestampKind;
        let presented = metadata.desktop_timestamp?;
        match metadata.timestamp_kind {
            WindowsD3d11CaptureTimestampKind::QueryPerformanceCounter => {
                crate::screen_privacy::windows_clock::instant_for_qpc(presented)
            }
            WindowsD3d11CaptureTimestampKind::SystemRelativeHundredNanoseconds => {
                crate::screen_privacy::windows_clock::instant_for_system_relative_100ns(presented)
            }
        }
    }

    const STARTUP_TIMEOUT: Duration = Duration::from_secs(4);
    pub(super) const CAPTURE_SOURCE_ID: u64 = 1;
    /// A colour, not an upload: every black box of a tick has it.
    const BLACK_CAMERA_BOX_SOURCE_ID: u64 = 3;
    const CAPTION_PRIMARY_SOURCE_ID: u64 = 10;
    const CAPTION_AUXILIARY_SOURCE_ID: u64 = 11;
    const HIGHLIGHT_PRIMARY_SOURCE_ID: u64 = 12;
    const HIGHLIGHT_AUXILIARY_SOURCE_ID: u64 = 13;
    /// The Buddy's bubble per target (plan 168 D16).
    const BUDDY_PRIMARY_SOURCE_ID: u64 = 14;
    const BUDDY_AUXILIARY_SOURCE_ID: u64 = 15;
    /// The Buddy's pet atlas per leg (plan 168 S-B4).
    const BUDDY_SPRITE_PRIMARY_SOURCE_ID: u64 = 16;
    const BUDDY_SPRITE_AUXILIARY_SOURCE_ID: u64 = 17;
    /// The chat box per leg (plan 215 G).
    const CHAT_PRIMARY_SOURCE_ID: u64 = 18;
    const CHAT_AUXILIARY_SOURCE_ID: u64 = 19;
    /// Overlay stacking (plan 164 owner answer 7, plan 168 D9, plan 215 G):
    /// captions, then the chat box, then the Buddy (pet, then bubble), then
    /// the highlight card on top. `build_windows_d3d11_scene_plan` sorts
    /// layers by z, so the numbers are the order.
    const CAPTION_Z_INDEX: i32 = 10;
    const CHAT_Z_INDEX: i32 = 11;
    const BUDDY_SPRITE_Z_INDEX: i32 = 12;
    const BUDDY_Z_INDEX: i32 = 13;
    const HIGHLIGHT_Z_INDEX: i32 = 14;
    /// Banners per leg (plan 186 S4): `banners::BANNER_MAX_SHOWN` plus room
    /// for the ones still fading out. Ids 40.. are the primary leg's, 48.. the
    /// auxiliary's; z 6 to 9 sits under the captions.
    const BANNER_LAYERS_PER_LEG: usize = 8;
    const BANNER_PRIMARY_SOURCE_ID_BASE: u64 = 40;
    const BANNER_AUXILIARY_SOURCE_ID_BASE: u64 = 48;
    /// Plan 205 S8: the banners only the Preview draws (a buffer-only
    /// session's ring keeps the recording plan while the Preview shows the
    /// idle program, D2), ids 56.., laid out on the primary's canvas.
    const BANNER_PREVIEW_SOURCE_ID_BASE: u64 = 56;
    /// Plan 274 S5: Point's mark per leg (the ring is one draw; the
    /// Highlight is its plate in pieces plus its ring), above the scene and
    /// under the banners, as the CPU and Metal paths stack it.
    const POINT_LAYERS_PER_LEG: usize = 8;
    const POINT_PRIMARY_SOURCE_ID_BASE: u64 = 64;
    const POINT_AUXILIARY_SOURCE_ID_BASE: u64 = 72;
    const POINT_MARK_Z_INDEX: i32 = 5;
    const _: () = {
        assert!(
            BANNER_PREVIEW_SOURCE_ID_BASE + BANNER_LAYERS_PER_LEG as u64
                <= POINT_PRIMARY_SOURCE_ID_BASE
        );
        assert!(
            POINT_PRIMARY_SOURCE_ID_BASE + POINT_LAYERS_PER_LEG as u64
                <= POINT_AUXILIARY_SOURCE_ID_BASE
        );
        assert!(
            POINT_AUXILIARY_SOURCE_ID_BASE + POINT_LAYERS_PER_LEG as u64
                <= OTHER_CAMERA_UPLOAD_ID_BASE
        );
        assert!(POINT_MARK_Z_INDEX < super::WINDOWS_D3D11_BANNER_Z_INDEX_BASE);
    };
    const _: () = assert!(super::WINDOWS_D3D11_BANNER_Z_INDEX_TOP < CAPTION_Z_INDEX);
    const _: () = assert!(
        BANNER_PRIMARY_SOURCE_ID_BASE + BANNER_LAYERS_PER_LEG as u64
            <= BANNER_AUXILIARY_SOURCE_ID_BASE
    );
    const _: () = assert!(
        BANNER_AUXILIARY_SOURCE_ID_BASE + BANNER_LAYERS_PER_LEG as u64
            <= BANNER_PREVIEW_SOURCE_ID_BASE
    );

    /// Shared committed authority only; no recording/pump back-reference.
    pub(crate) struct WindowsLiveSources {
        session_id: String,
        compositor: crate::compositor::CompositorSlot,
        cameras: crate::camera_pool::CameraPool,
        capture: crate::preview_screen::PreviewScreenSlot,
        coordinator: Arc<StdMutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        generation: u64,
        authority: Option<crate::compositor::NativeSourceOutputLease>,
        bootstrap: Option<WindowsLiveSnapshot>,
        /// #1067: the session's committed startup scene, drawn until the
        /// source coordinator lists the session. Unlike `bootstrap` it is not
        /// a recovery and never publishes a source binding.
        startup: Option<WindowsLiveSnapshot>,
        events: tokio::sync::broadcast::Sender<crate::protocol::ServerEvent>,
        /// For the live background's budget notice (plan 190 S4).
        state: crate::state::AppState,
    }
    struct WindowsLiveSnapshot {
        edit: crate::compositor::CompositorSourceEdit,
        render_edit: crate::compositor::CompositorSourceEdit,
        camera: Option<PreviewCameraFrameSource>,
        capture: Option<crate::preview_screen::PreviewScreenFrameSource>,
        confirmed: crate::protocol::SourceSelection,
        source_revision: u64,
        takeover: Option<crate::compositor::WindowsSceneImage>,
        takeover_active: bool,
        backgrounds: Vec<Option<crate::compositor::WindowsSceneImage>>,
        /// The banner set (plan 186 S4), swapped as one `Arc` by the
        /// compositor; each leg's draws are derived per tick.
        banners: Arc<crate::banners::BannerSet>,
        /// Plan 190 S4: the live background this tick, when one shows (the
        /// pump stamps the tick; `primary_live_background` checks the leg).
        live_background: Option<crate::live_background::LiveBackgroundFrameInput>,
        /// The guard just fell back to the poster: the pump says so once.
        live_background_budget_notice: bool,
        /// Plan 274 S5: Point's mark this tick, ticked with Focus zoom.
        point: Option<crate::say_point::PointFrame>,
        /// Plan 283: a performance check or a scene glide, during which
        /// nothing is said about what the camera covers.
        blind_spots_paused: bool,
    }
    impl WindowsLiveSources {
        pub(crate) fn new(state: &crate::state::AppState, session_id: &str) -> Self {
            Self {
                session_id: session_id.into(),
                compositor: state.compositor.clone(),
                cameras: state.cameras.clone(),
                capture: state.preview_screen.clone(),
                coordinator: state.live_source_switch.clone(),
                generation: 0,
                authority: None,
                bootstrap: None,
                startup: None,
                events: state.events.clone(),
                state: state.clone(),
            }
        }
        pub(crate) async fn for_recovery(
            state: &crate::state::AppState,
            session_id: &str,
        ) -> Result<Self, String> {
            let mut sources = Self::new(state, session_id);
            let deadline = Instant::now() + Duration::from_secs(1);
            loop {
                if let Some(snapshot) = sources.snapshot() {
                    sources.bootstrap = Some(snapshot);
                    return Ok(sources);
                }
                if sources
                    .coordinator
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .running_snapshot(session_id)
                    .is_err()
                {
                    return Err("Source authority stopped during GPU recovery".into());
                }
                if Instant::now() >= deadline {
                    return Err("Current committed sources were busy during GPU recovery; no previous source was reopened".into());
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        fn snapshot(&self) -> Option<WindowsLiveSnapshot> {
            // Match the publication lock order and never wait on an async lock
            // from the CFR thread. A busy transaction leaves the last route live.
            // The confirmed camera may be open beside the main one (plan 279):
            // its own entry is read, and the check below drops it if a cut
            // lands in between.
            let shown = self
                .coordinator
                .try_lock()
                .ok()?
                .running_snapshot(&self.session_id)
                .ok()?
                .confirmed
                .camera_id;
            let camera = self
                .cameras
                .entry_showing(shown.as_deref())
                .try_lock_owned()
                .ok()?;
            let capture = self.capture.try_lock().ok()?;
            let mut compositor = self.compositor.try_lock().ok()?;
            let coordinator = self.coordinator.try_lock().ok()?;
            let confirmed = coordinator.running_snapshot(&self.session_id).ok()?;
            // Same-ID retry candidates can be installed before commit. Their
            // generation is not authorized merely because the ID still matches.
            if confirmed.pending.as_ref().is_some_and(|operation| {
                operation.kind != crate::live_source_switch::SourceKind::Microphone
            }) {
                return None;
            }
            let mut snapshot = Self::snapshot_locked(
                &camera,
                &capture,
                &mut compositor,
                confirmed.confirmed,
                confirmed.source_revision,
            )?;
            // Plan 269 S6 (Neon review, #3286): this is the session's tick,
            // so Point and Focus zoom tick here and the legs are drawn
            // zoomed, as the CPU tick draws them; Point's mark is drawn on
            // them too (plan 274 S5).
            (snapshot.render_edit, snapshot.point) =
                compositor.focus_zoomed_render_edit(&self.state, snapshot.render_edit);
            Some(snapshot)
        }
        fn snapshot_locked(
            camera: &crate::preview_camera::PreviewCameraRuntime,
            capture: &crate::preview_screen::PreviewScreenRuntime,
            compositor: &mut crate::compositor::CompositorRuntime,
            confirmed: crate::protocol::SourceSelection,
            source_revision: u64,
        ) -> Option<WindowsLiveSnapshot> {
            let camera =
                crate::preview_camera::available_frame_source_locked(camera).filter(|source| {
                    source
                        .source_key()
                        .is_some_and(|key| Some(&key.id) == confirmed.camera_id.as_ref())
                });
            let capture =
                crate::preview_screen::available_frame_source_locked(capture).filter(|source| {
                    source.source_key().is_some_and(|key| {
                        Some(&key.id)
                            == confirmed
                                .window_id
                                .as_ref()
                                .or(confirmed.screen_id.as_ref())
                    })
                });
            let edit = compositor.source_edit_snapshot()?;
            let (takeover, backgrounds) = compositor.windows_scene_images(&edit);
            let (live_background, live_background_budget_notice) =
                compositor.windows_live_background(Instant::now());
            Some(WindowsLiveSnapshot {
                render_edit: compositor.source_render_edit(Instant::now())?,
                edit,
                takeover,
                takeover_active: compositor.windows_takeover_active(),
                backgrounds,
                banners: compositor.windows_banner_set(),
                live_background,
                live_background_budget_notice,
                // The session's tick sets it with the zoom (`snapshot`).
                point: None,
                blind_spots_paused: compositor.blind_spots_paused(Instant::now()),
                camera,
                capture,
                confirmed,
                source_revision,
            })
        }
        /// #1067: hold the scene the session just committed, so the pump's
        /// ticks before the source coordinator lists the session (it starts
        /// after the muxer runs) already draw its background and stage
        /// instead of the bare layout. Locks in the publication order.
        pub(crate) async fn with_startup_scene(
            mut self,
            requested: crate::protocol::SourceSelection,
        ) -> Self {
            let camera = self
                .cameras
                .entry_showing(requested.camera_id.as_deref())
                .lock_owned()
                .await;
            let capture = self.capture.lock().await;
            let mut compositor = self.compositor.lock().await;
            let startup = Self::snapshot_locked(&camera, &capture, &mut compositor, requested, 0);
            drop(compositor);
            drop(capture);
            drop(camera);
            self.startup = startup;
            self
        }
        /// Plan 190 S4: the guard fell back to the poster (once per fall).
        fn notify_live_background_budget(&self) {
            let _ = crate::recording::emit_health_event(
                &self.state,
                Some(&self.session_id),
                crate::protocol::HealthLevel::Info,
                "live-background-gpu-budget",
                crate::live_background::runtime::GPU_BUDGET_NOTICE,
            );
        }
        fn observe(
            &self,
            snapshot: &WindowsLiveSnapshot,
            camera_pixels: bool,
            capture_pixels: bool,
            all_legs: bool,
        ) {
            let Ok(mut compositor) = self.compositor.try_lock() else {
                return;
            };
            if all_legs && compositor.record_windows_media_frame_scene(&snapshot.edit) {
                let _ = self.events.send(crate::protocol::ServerEvent::new(
                    "compositor.status",
                    compositor.status.clone(),
                ));
            }
            let Ok(mut coordinator) = self.coordinator.try_lock() else {
                return;
            };
            let observed =
                compositor.observe_windows_source_publication(
                    &mut coordinator,
                    &snapshot.edit,
                    &self.session_id,
                    self.generation,
                    snapshot.camera.as_ref().and_then(|source| {
                        source.source_key().map(|key| (key, source.generation()))
                    }),
                    snapshot.capture.as_ref().and_then(|source| {
                        source.source_key().map(|key| (key, source.generation()))
                    }),
                    camera_pixels,
                    capture_pixels,
                    all_legs,
                );
            let changed = observed
                .then(|| coordinator.snapshot(&self.session_id).ok())
                .flatten();
            drop(coordinator);
            drop(compositor);
            if let Some(changed) = changed {
                let _ = self.events.send(crate::protocol::ServerEvent::new(
                    "session.sources.changed",
                    changed,
                ));
            }
        }
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11CameraInput {
        pub(crate) source: PreviewCameraFrameSource,
        pub(crate) layout: LayoutSettings,
    }

    #[derive(Clone)]
    pub(crate) struct WindowsD3d11OverlayInput {
        pub(crate) captions: CaptionOverlaySlots,
        pub(crate) highlight: CaptionOverlaySlot,
        /// The chat box (plan 215 G): the landscape raster, drawn on every
        /// leg its plan carries like the card (the Windows session, like the
        /// card's path here, has no portrait slot yet).
        pub(crate) chat: CaptionOverlaySlot,
        /// The Buddy's bubble, one raster per target like captions (plan 164;
        /// the bubble only since plan 168).
        pub(crate) buddy: CaptionOverlaySlots,
        /// The Buddy's pet atlases and draws (plan 168 S-B4).
        pub(crate) buddy_sprite: crate::buddy_sprite::BuddySpriteSlot,
        pub(crate) caption_on_primary: bool,
        pub(crate) caption_on_auxiliary: bool,
        pub(crate) highlight_on_primary: bool,
        pub(crate) highlight_on_auxiliary: bool,
        pub(crate) chat_on_primary: bool,
        pub(crate) chat_on_auxiliary: bool,
        pub(crate) buddy_on_primary: bool,
        pub(crate) buddy_on_auxiliary: bool,
        /// Plan 205 S8: the program carries the highlight card / the Buddy /
        /// the chat box (`program_shows` over the layout at session start,
        /// like the leg flags above; mid-session switches apply at the next
        /// start, as the log says). It differs from "some leg burns it" only
        /// for a buffer-only session, whose ring keeps the recording plan
        /// (D2) while its Preview shows the idle program.
        pub(crate) highlight_in_program: bool,
        pub(crate) chat_in_program: bool,
        pub(crate) buddy_in_program: bool,
        /// The banners' leg plan shape (plan 186 S4): each banner's switches
        /// pick its legs through `banners::banner_leg_carries`, live, so a
        /// switch change mid-session moves it on the next tick.
        pub(crate) banner_shape: crate::overlay_layout::OverlaySessionShape,
        /// Plan 205 S8: the shape the Preview's program is read from, for the
        /// banners (live, from the committed set). `Some(banner_shape)` for a
        /// session that is an output; `None` for a buffer-only (Clips)
        /// session, whose program is the idle one: every shown banner with
        /// either switch on, while the ring keeps `banner_shape`'s plan.
        pub(crate) program_shape: Option<crate::overlay_layout::OverlaySessionShape>,
        /// The shared prepare service: the bitmaps are prepared once per
        /// (banner, canvas, rect, opacity) off this thread and shared here.
        pub(crate) banner_prepare: crate::banner_prepare::BannerPrepareService,
        /// Plan 232 S11: the latest frame of every showing HTML banner, as
        /// Electron main uploaded it (straight alpha, converted off this
        /// thread). Its draw is a banner's: the same layer, keyed upload
        /// (once per new frame, the texture reused while the size holds)
        /// and leg plan.
        pub(crate) html_overlays: crate::html_overlay::HtmlOverlayService,
    }

    impl WindowsD3d11OverlayInput {
        /// Where this session's banner pixels come from: prepared bitmaps for
        /// images, the latest page frame for HTML banners (plan 232 S11).
        fn banner_pixels(&self) -> crate::compositor::BannerPixels<'_> {
            crate::compositor::BannerPixels {
                prepare: &self.banner_prepare,
                html_overlays: &self.html_overlays,
            }
        }
    }

    /// One banner on one leg for one tick (plan 186 S4).
    #[derive(Clone)]
    struct WindowsD3d11BannerFrame {
        source_id: u64,
        draw: crate::compositor::BannerDraw,
        output_targets: WindowsD3d11SceneOutputTargets,
        output_dimensions: WindowsD3d11OutputDimensions,
        z_index: i32,
    }

    #[derive(Clone)]
    struct WindowsD3d11OverlayFrame {
        source_id: u64,
        source_kind: WindowsD3d11SceneSourceKind,
        overlay: CaptionOverlay,
        output_targets: WindowsD3d11SceneOutputTargets,
        output_dimensions: WindowsD3d11OutputDimensions,
        safe_inset: usize,
        z_index: i32,
        /// The Buddy's bubble: anchored above the pet's head on its leg
        /// (plan 168 D16) instead of inside its rect.
        bubble_anchor: Option<crate::buddy_sprite::BuddyBubbleAnchor>,
    }

    /// The Buddy's pet on one leg for one tick (plan 168 S-B4).
    #[derive(Clone)]
    struct WindowsD3d11SpriteFrame {
        source_id: u64,
        layer: crate::buddy_sprite::BuddySpriteLayer,
        output_targets: WindowsD3d11SceneOutputTargets,
        output_dimensions: WindowsD3d11OutputDimensions,
        z_index: i32,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) struct WindowsD3d11SessionPumpSnapshot {
        pub(crate) generation: u64,
        /// The generation of this start's first try. It differs from
        /// `generation` when another adapter had to take over (#3619).
        pub(crate) first_try_generation: u64,
        pub(crate) authority_adapter_luid: u64,
        pub(crate) capture_adapter_luid: u64,
        pub(crate) compositor_adapter_luid: u64,
        pub(crate) primary_encoder_adapter_luid: u64,
        pub(crate) auxiliary_encoder_adapter_luid: Option<u64>,
        pub(crate) adapter_mismatches: u64,
        pub(crate) captured_frames: u64,
        pub(crate) capture_upload_frames: u64,
        pub(crate) capture_route_bgra: bool,
        pub(crate) source_revision: u64,
        pub(crate) capture_cleanup_pending: bool,
        pub(crate) capture_source_error: Option<String>,
        pub(crate) composed_frames: u64,
        pub(crate) camera_upload_frames: u64,
        pub(crate) latest_capture_sequence: Option<u64>,
        pub(crate) repeated_capture_frames: u64,
        pub(crate) pressure_skips: u64,
        pub(crate) render_ticks: u64,
        pub(crate) render_tick_overruns: u64,
        pub(crate) render_tick_lag_max_us: u64,
        pub(crate) render_compose_stage_max_us: u64,
        pub(crate) render_publish_stage_max_us: u64,
        pub(crate) preview_offered_sequence: Option<u64>,
        pub(crate) preview_offer_failures: u64,
        pub(crate) preview_sequence: Option<u64>,
        pub(crate) primary_sequence: Option<u64>,
        pub(crate) auxiliary_sequence: Option<u64>,
        pub(crate) device_lost: bool,
        pub(crate) terminal_error: Option<String>,
        pub(crate) stopped: bool,
    }

    pub(crate) struct WindowsD3d11SessionPump {
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<()>>,
        client: WindowsD3d11MediaClient,
        preview_store: CompositorFrameStore,
        primary_store: CompositorFrameStore,
        auxiliary_store: Option<CompositorFrameStore>,
        snapshot: Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        preview_generation: Arc<AtomicU64>,
        roles: Vec<WindowsD3d11MediaRoleHandle>,
        primary_role: WindowsD3d11MediaRole,
        startup_evidence: WindowsD3d11StartupEvidence,
        /// When each start step finished (#1330), for the Record timeline.
        startup_trace: Vec<(RecordingStartPhase, Instant)>,
    }

    #[derive(Debug, Clone)]
    struct WindowsD3d11EncoderTicketSourceState {
        client: WindowsD3d11MediaClient,
        frame_store: CompositorFrameStore,
        snapshot: Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        recovery_count: u8,
    }

    #[derive(Debug)]
    struct WindowsD3d11EncoderTicketSourceSlot {
        current: StdMutex<WindowsD3d11EncoderTicketSourceState>,
        changed: Condvar,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11EncoderTicketSource {
        pub(crate) role: WindowsD3d11MediaRole,
        slot: Arc<WindowsD3d11EncoderTicketSourceSlot>,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11EncoderTicketSourceSnapshot {
        pub(crate) client: WindowsD3d11MediaClient,
        pub(crate) frame_store: CompositorFrameStore,
        pub(crate) role: WindowsD3d11MediaRole,
        snapshot: Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        recovery_count: u8,
    }

    #[derive(Clone)]
    pub(crate) struct WindowsD3d11SessionMonitor {
        client: WindowsD3d11MediaClient,
        snapshot: Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        preview_generation: Arc<AtomicU64>,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsD3d11SessionDiagnosticsSnapshot {
        pub(crate) pump: WindowsD3d11SessionPumpSnapshot,
        pub(crate) device: crate::windows_d3d11_device::WindowsD3d11DeviceStatus,
        pub(crate) presenter: Option<WindowsD3d11PresenterStatus>,
    }

    impl WindowsD3d11SessionMonitor {
        pub(crate) fn configure_preview(
            &self,
            placement: WindowsD3d11PreviewPlacement,
        ) -> Result<WindowsD3d11PresenterStatus, WindowsD3d11Error> {
            let preview_generation = placement.preview_generation;
            let status = self
                .client
                .configure_preview(placement)
                .inspect_err(|error| {
                    attribute_adapter_mismatch(&self.snapshot, error);
                })?;
            self.preview_generation
                .store(preview_generation, Ordering::Release);
            Ok(status)
        }

        pub(crate) fn preview_status(
            &self,
        ) -> Result<WindowsD3d11PresenterStatus, WindowsD3d11Error> {
            self.client.preview_status()
        }

        pub(crate) fn destroy_preview(&self) -> Result<bool, WindowsD3d11Error> {
            let destroyed = self.client.destroy_preview()?;
            self.preview_generation.store(0, Ordering::Release);
            Ok(destroyed)
        }

        /// Plan 260 S0.2b: hands this generation's preview to another process.
        pub(crate) fn open_preview_handover(
            &self,
            route: crate::protocol::PreviewHandoverRoute,
            consumer_pid: u32,
        ) -> Result<
            crate::windows_d3d11_preview_handover::WindowsD3d11PreviewHandoverGrant,
            WindowsD3d11Error,
        > {
            self.client.open_preview_handover(route, consumer_pid)
        }

        pub(crate) fn close_preview_handover(&self, token: u64) {
            self.client.close_preview_handover(token);
        }

        pub(crate) fn diagnostics_snapshot(
            &self,
        ) -> Result<WindowsD3d11SessionDiagnosticsSnapshot, WindowsD3d11Error> {
            let device = self.client.status()?;
            let presenter = self.client.preview_status().ok();
            Ok(WindowsD3d11SessionDiagnosticsSnapshot {
                pump: self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone(),
                device,
                presenter,
            })
        }
    }

    impl WindowsD3d11EncoderTicketSource {
        fn new(
            client: WindowsD3d11MediaClient,
            frame_store: CompositorFrameStore,
            role: WindowsD3d11MediaRole,
            snapshot: Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        ) -> Self {
            Self {
                role,
                slot: Arc::new(WindowsD3d11EncoderTicketSourceSlot {
                    current: StdMutex::new(WindowsD3d11EncoderTicketSourceState {
                        client,
                        frame_store,
                        snapshot,
                        recovery_count: 0,
                    }),
                    changed: Condvar::new(),
                }),
            }
        }

        /// A source without a pump, for tests that drive the writer.
        #[cfg(test)]
        pub(crate) fn without_pump(
            client: WindowsD3d11MediaClient,
            frame_store: CompositorFrameStore,
            role: WindowsD3d11MediaRole,
            generation: u64,
        ) -> Self {
            let snapshot = WindowsD3d11SessionPumpSnapshot {
                generation,
                ..Default::default()
            };
            Self::new(client, frame_store, role, Arc::new(StdMutex::new(snapshot)))
        }

        pub(crate) fn current(&self) -> WindowsD3d11EncoderTicketSourceSnapshot {
            let current = self
                .slot
                .current
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            WindowsD3d11EncoderTicketSourceSnapshot {
                client: current.client.clone(),
                frame_store: Arc::clone(&current.frame_store),
                role: self.role,
                snapshot: Arc::clone(&current.snapshot),
                recovery_count: current.recovery_count,
            }
        }

        pub(crate) fn generation(&self) -> u64 {
            self.current().generation()
        }

        /// Atomically rebinds every clone of this role's source handle. The
        /// failed generation may be replaced only by the start that directly
        /// follows it (see [`super::recovered_generation_follows`]); delayed
        /// callbacks cannot overwrite a newer recovery.
        pub(crate) fn replace_generation(
            &self,
            expected_generation: u64,
            replacement: &Self,
        ) -> Result<bool, String> {
            if !self.can_replace_generation(expected_generation, replacement)? {
                return Ok(false);
            }
            let replacement = replacement.current();
            let mut current = self
                .slot
                .current
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let current_generation = current
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .generation;
            if current_generation != expected_generation {
                return Ok(false);
            }
            let recovery_count = current.recovery_count.saturating_add(1);
            *current = WindowsD3d11EncoderTicketSourceState {
                client: replacement.client,
                frame_store: replacement.frame_store,
                snapshot: replacement.snapshot,
                recovery_count,
            };
            drop(current);
            self.slot.changed.notify_all();
            Ok(true)
        }

        pub(crate) fn can_replace_generation(
            &self,
            expected_generation: u64,
            replacement: &Self,
        ) -> Result<bool, String> {
            if self.role != replacement.role {
                return Err(format!(
                    "cannot replace {:?} D3D11 ticket source with {:?}",
                    self.role, replacement.role
                ));
            }
            {
                let replacement = replacement.current();
                let replacement = replacement
                    .snapshot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                super::recovered_generation_follows(
                    expected_generation,
                    replacement.first_try_generation,
                    replacement.generation,
                )?;
            }
            let current = self
                .slot
                .current
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let current_generation = current
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .generation;
            if current_generation != expected_generation {
                return Ok(false);
            }
            if current.recovery_count != 0 {
                return Err(format!(
                    "{:?} D3D11 ticket source already consumed its one recovery",
                    self.role
                ));
            }
            Ok(true)
        }

        pub(crate) fn wait_for_generation_change(
            &self,
            observed_generation: u64,
            timeout: Duration,
        ) -> Option<WindowsD3d11EncoderTicketSourceSnapshot> {
            let current = self
                .slot
                .current
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let (current, _) = self
                .slot
                .changed
                .wait_timeout_while(current, timeout, |current| {
                    current
                        .snapshot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .generation
                        == observed_generation
                })
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let generation = current
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .generation;
            (generation != observed_generation).then(|| WindowsD3d11EncoderTicketSourceSnapshot {
                client: current.client.clone(),
                frame_store: Arc::clone(&current.frame_store),
                role: self.role,
                snapshot: Arc::clone(&current.snapshot),
                recovery_count: current.recovery_count,
            })
        }

        pub(crate) fn latest_ticket(
            &self,
        ) -> Option<(u64, Instant, WindowsD3d11TextureLeaseTicket)> {
            self.current().latest_ticket()
        }

        pub(crate) fn terminal_error(&self) -> Option<String> {
            self.current().terminal_error()
        }
    }

    impl WindowsD3d11EncoderTicketSourceSnapshot {
        pub(crate) fn generation(&self) -> u64 {
            self.snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .generation
        }

        pub(crate) const fn recovery_count(&self) -> u8 {
            self.recovery_count
        }

        /// Newest primary-output sequence the pump has published to the frame
        /// store, or `None` before the first composition. The encoder drain
        /// uses this to wake as soon as a fresh frame exists instead of
        /// discovering it one clock period late.
        pub(crate) fn latest_published_sequence(&self) -> Option<u64> {
            self.snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .primary_sequence
        }

        pub(crate) fn latest_ticket(
            &self,
        ) -> Option<(u64, Instant, WindowsD3d11TextureLeaseTicket)> {
            let frame = self
                .frame_store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .latest()?;
            if !matches!(frame.pixel_format, CompositorPixelFormat::D3d11Nv12 { .. }) {
                return None;
            }
            let ticket = frame.metadata.d3d11_texture_for_role(self.role)?;
            Some((frame.sequence, frame.captured_at, ticket))
        }

        /// The compositor pump is the producer authority for every ticket in
        /// this store. Once it fails no future sequence can arrive, so bridge
        /// writers must close their FIFO instead of polling the last frame
        /// forever and leaving FFmpeg blocked on an open input.
        pub(crate) fn terminal_error(&self) -> Option<String> {
            let snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            windows_d3d11_terminal_source_error(
                snapshot.terminal_error.as_deref(),
                snapshot.stopped,
            )
        }
    }

    impl std::fmt::Debug for WindowsD3d11SessionPump {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter
                .debug_struct("WindowsD3d11SessionPump")
                .field("snapshot", &self.snapshot())
                .field("roles", &self.roles.len())
                .finish_non_exhaustive()
        }
    }

    /// What [`WindowsD3d11SessionPump::open_media_on`] opened, ready for the
    /// pump.
    struct WindowsD3d11OpenedMedia {
        selection: WindowsDxgiOutputSelection,
        roles: Vec<WindowsD3d11MediaRoleHandle>,
        client: WindowsD3d11MediaClient,
        status: WindowsD3d11DeviceStatus,
        /// See [`WindowsD3d11SessionPumpSnapshot::first_try_generation`].
        first_try_generation: u64,
        startup_trace: Vec<(RecordingStartPhase, Instant)>,
        capture_adapter_luid: u64,
        primary_encoder_adapter_luid: u64,
        auxiliary_encoder_adapter_luid: Option<u64>,
    }

    struct WindowsD3d11MediaOpenError {
        message: String,
        /// No encoder attached: another adapter's may.
        encoder: bool,
        /// See [`super::encoder_refusal_lasts`].
        lasts: bool,
    }

    impl WindowsD3d11MediaOpenError {
        fn encoder(role: WindowsD3d11MediaRole, error: &WindowsD3d11Error) -> Self {
            Self {
                message: format!(
                    "could not attach the {role:?} Media Foundation surface encoder: {error}"
                ),
                encoder: true,
                lasts: super::encoder_refusal_lasts(error),
            }
        }
    }

    impl From<String> for WindowsD3d11MediaOpenError {
        fn from(message: String) -> Self {
            Self {
                message,
                encoder: false,
                lasts: false,
            }
        }
    }

    impl From<&str> for WindowsD3d11MediaOpenError {
        fn from(message: &str) -> Self {
            message.to_string().into()
        }
    }

    impl WindowsD3d11SessionPump {
        /// The session's texture pool with `primary_nv12_slots` encoder
        /// surfaces on the primary leg.
        fn texture_pool(
            plan: &WindowsD3d11SessionPlan,
            primary_nv12_slots: usize,
        ) -> Result<WindowsD3d11TexturePoolConfig, String> {
            WindowsD3d11TexturePoolConfig::dimension_keyed(
                WindowsD3d11BgraTextureDescriptor::new(plan.source_width, plan.source_height)
                    .map_err(|error| error.to_string())?,
                super::WINDOWS_D3D11_RENDER_POOL_SLOTS,
                WindowsD3d11BgraTextureDescriptor::new(plan.primary.width, plan.primary.height)
                    .map_err(|error| error.to_string())?,
                3,
                WindowsD3d11Nv12TextureDescriptor::new(plan.primary.width, plan.primary.height)
                    .map_err(|error| error.to_string())?,
                primary_nv12_slots,
                plan.auxiliary
                    .map(|auxiliary| {
                        Ok((
                            WindowsD3d11Nv12TextureDescriptor::new(
                                auxiliary.width,
                                auxiliary.height,
                            )?,
                            super::WINDOWS_D3D11_AUXILIARY_NV12_SLOTS,
                        ))
                    })
                    .transpose()
                    .map_err(|error: WindowsD3d11Error| error.to_string())?,
            )
            .map_err(|error| error.to_string())
        }

        /// The media device, the monitor's capture and the encoders. It starts
        /// on the adapter that drives the monitor. When no encoder starts
        /// there, it tries the other hardware adapters, with the monitor read
        /// through Windows Graphics Capture (#3619): NVIDIA's H.264 MFT only
        /// starts while NVIDIA is the process's first adapter, so a monitor on
        /// the second card used to leave this path.
        fn open_media(
            coordinator: &WindowsD3d11MediaCoordinatorSlot,
            monitor: WindowsDxgiOutputSelection,
            plan: &WindowsD3d11SessionPlan,
            live_sources: &mut WindowsLiveSources,
            resuming: bool,
        ) -> Result<WindowsD3d11OpenedMedia, String> {
            let hardware = crate::windows_d3d11_capture::dxgi_hardware_adapter_luids();
            let own = monitor.adapter_luid;
            let setup = super::MediaEncoderSetup::new(plan.primary, plan.auxiliary);
            let adapters = super::MEDIA_ADAPTERS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .order(own, setup, &hardware);
            let mut refusals: Vec<String> = Vec::new();
            let mut remember = true;
            let mut first_try_generation = None;
            for adapter in &adapters {
                let opened = Self::open_media_on(
                    coordinator,
                    monitor.on_adapter(*adapter),
                    plan,
                    live_sources,
                    resuming,
                );
                // An encoder refuses only after its try got a generation.
                let first_try_generation =
                    *first_try_generation.get_or_insert(live_sources.generation);
                match opened {
                    Ok(mut opened) => {
                        opened.first_try_generation = first_try_generation;
                        if opened.selection.crosses_adapters() {
                            tracing::warn!(
                                "D3D11 session for {} runs on adapter {adapter} because no encoder started on adapter {own}, which drives this monitor{}",
                                plan.screen_id,
                                if refusals.is_empty() {
                                    " (remembered from an earlier start)".to_string()
                                } else {
                                    format!(": {}", refusals.join(" | "))
                                }
                            );
                        }
                        if remember && !refusals.is_empty() {
                            super::MEDIA_ADAPTERS
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .remember(own, setup, &hardware, *adapter);
                        }
                        return Ok(opened);
                    }
                    Err(error) => {
                        // Before the next try: a claim belongs to the media
                        // generation that just ended.
                        live_sources.authority = None;
                        if !error.encoder {
                            refusals.push(error.message);
                            return Err(refusals.join(" | "));
                        }
                        remember &= error.lasts;
                        refusals.push(error.message);
                    }
                }
            }
            // Not remembered: the next start tries every adapter again.
            Err(refusals.join(" | "))
        }

        fn open_media_on(
            coordinator: &WindowsD3d11MediaCoordinatorSlot,
            selection: WindowsDxgiOutputSelection,
            plan: &WindowsD3d11SessionPlan,
            live_sources: &mut WindowsLiveSources,
            resuming: bool,
        ) -> Result<WindowsD3d11OpenedMedia, WindowsD3d11MediaOpenError> {
            let encoder_plans = super::windows_d3d11_primary_encoder_plans(
                plan.primary_role == WindowsD3d11MediaRole::Record,
                plan.auxiliary.is_some(),
                plan.primary.fps,
            );
            let mut attempt = 0;
            // #3113: a device that cannot allocate the deeper Record pool
            // starts at the depth #1042 shipped instead of leaving the path.
            let (encoder_plan, roles) = loop {
                let encoder_plan = encoder_plans[attempt];
                let pool = Self::texture_pool(plan, encoder_plan.nv12_slots)?;
                let mut roles = Vec::with_capacity(plan.roles.len());
                let mut failure = None;
                for role in &plan.roles {
                    match acquire_windows_d3d11_media(coordinator, selection, *role, pool) {
                        Ok(handle) => roles.push(handle),
                        Err(error) => {
                            failure = Some((*role, error));
                            break;
                        }
                    }
                }
                let Some((role, error)) = failure else {
                    break (encoder_plan, roles);
                };
                drop(roles);
                if let Some(next) = encoder_plans.get(attempt + 1)
                    && super::windows_d3d11_retry_at_shallower_depth(error.code)
                {
                    tracing::warn!(
                        "D3D11 {role:?} pool of {} NV12 surfaces could not be created ({error}); retrying with {}",
                        encoder_plan.nv12_slots,
                        next.nv12_slots
                    );
                    attempt += 1;
                    continue;
                }
                return Err(format!("could not acquire D3D11 {role:?} authority: {error}").into());
            };
            let client = roles
                .first()
                .ok_or_else(|| "D3D11 session plan acquired no roles".to_string())?
                .client();
            let status = client.status().map_err(|error| error.to_string())?;
            if status.generation == 0
                || status.adapter_luid != selection.adapter_luid
                || status.output_index != selection.output_index
                || !status.compositor_ready
            {
                return Err(format!(
                    "D3D11 media authority status did not confirm compositor/output ownership for {}",
                    plan.screen_id
                )
                .into());
            }
            let mut startup_trace = Vec::with_capacity(4);
            startup_trace.push((RecordingStartPhase::D3d11Roles, Instant::now()));
            live_sources.generation = status.generation;
            live_sources.authority = Some({
                let compositor = live_sources
                    .compositor
                    .try_lock()
                    .map_err(|_| "source output authority is busy")?;
                if resuming {
                    live_sources
                        .coordinator
                        .try_lock()
                        .map_err(|_| "source authority is busy")?
                        .running_snapshot(&live_sources.session_id)
                        .map_err(|error| error.message())?;
                }
                compositor.claim_native_source_output(&live_sources.session_id, status.generation)
            });
            let capture_plan = WindowsD3d11CapturePlan::for_selection(
                selection,
                true,
                status.adapter_luid,
                status.generation,
                WindowsD3d11WgcCursorExclusionProbe::default(),
            )
            .map_err(|error| error.to_string())?;
            let authority_adapter_luid = status.adapter_luid.as_u64();
            let capture_adapter_luid = if resuming {
                // Recovery retains GPU/encoder affinity but never reopens the
                // startup display. Current committed BGRA/None supplies frames.
                authority_adapter_luid
            } else {
                // Record pressed during a display change: the capture's first
                // picture must be the chosen monitor's.
                let asked_at = Instant::now();
                if !crate::windows_displays::wait_until_still(|| {
                    asked_at.elapsed() > 2 * crate::windows_displays::STAND_STILL
                }) {
                    return Err("the displays keep changing".into());
                }
                let capture = client
                    .start_capture(capture_plan)
                    .map_err(|error| format!("could not start D3D11 capture: {error}"))?;
                if let Some(reason) = capture.diagnostics.duplication_fallback_reason {
                    // Issue #906: the session stays on the D3D11 path, so the
                    // route change is named here rather than as a fallback.
                    tracing::warn!(
                        "D3D11 session for {} captures through {} ({}) because Desktop Duplication could not open on this GPU",
                        plan.screen_id,
                        capture.plan.backend.as_str(),
                        reason.as_str()
                    );
                }
                capture.diagnostics.adapter_luid
            };
            if capture_adapter_luid != authority_adapter_luid {
                let _ = client.stop_capture();
                return Err(format!(
                    "D3D11 capture adapter {capture_adapter_luid:016x} does not match authority adapter {authority_adapter_luid:016x}"
                )
                .into());
            }
            startup_trace.push((RecordingStartPhase::D3d11CaptureStart, Instant::now()));
            let primary_encoder = client
                .create_encoder(
                    plan.primary_role,
                    encoder_config(plan.primary, encoder_plan.low_latency),
                    encoder_plan.in_flight,
                )
                .map_err(|error| {
                    // It waits for the capture to close: the next adapter's
                    // capture needs its place (two may be open at once).
                    let _ = client.stop_capture();
                    WindowsD3d11MediaOpenError::encoder(plan.primary_role, &error)
                })?;
            if primary_encoder.role != plan.primary_role
                || !primary_encoder.diagnostics.d3d11_aware
                || !primary_encoder.diagnostics.dxgi_manager_bound
                || primary_encoder.diagnostics.adapter_luid != authority_adapter_luid
            {
                let _ = client.shutdown_encoder(plan.primary_role, 2_000);
                let _ = client.stop_capture();
                return Err(format!(
                    "Media Foundation {:?} encoder did not confirm the D3D11/DXGI authority",
                    plan.primary_role
                )
                .into());
            }
            let primary_encoder_adapter_luid = primary_encoder.diagnostics.adapter_luid;
            let mut auxiliary_encoder_adapter_luid = None;
            if let Some(auxiliary) = plan.auxiliary {
                match client.create_encoder(
                    WindowsD3d11MediaRole::Stream,
                    encoder_config(auxiliary, true),
                    2,
                ) {
                    Ok(status)
                        if status.role == WindowsD3d11MediaRole::Stream
                            && status.diagnostics.d3d11_aware
                            && status.diagnostics.dxgi_manager_bound
                            && status.diagnostics.adapter_luid == authority_adapter_luid =>
                    {
                        auxiliary_encoder_adapter_luid = Some(status.diagnostics.adapter_luid);
                    }
                    Ok(_) => {
                        let _ = client.shutdown_encoder(WindowsD3d11MediaRole::Stream, 2_000);
                        let _ = client.shutdown_encoder(plan.primary_role, 2_000);
                        let _ = client.stop_capture();
                        return Err(
                            "Media Foundation stream encoder did not confirm the D3D11/DXGI authority"
                                .into(),
                        );
                    }
                    Err(error) => {
                        let _ = client.shutdown_encoder(plan.primary_role, 2_000);
                        let _ = client.stop_capture();
                        return Err(WindowsD3d11MediaOpenError::encoder(
                            WindowsD3d11MediaRole::Stream,
                            &error,
                        ));
                    }
                }
            }
            startup_trace.push((RecordingStartPhase::D3d11Encoder, Instant::now()));
            Ok(WindowsD3d11OpenedMedia {
                selection,
                roles,
                client,
                first_try_generation: status.generation,
                status,
                startup_trace,
                capture_adapter_luid,
                primary_encoder_adapter_luid,
                auxiliary_encoder_adapter_luid,
            })
        }

        pub(crate) fn start(
            coordinator: &WindowsD3d11MediaCoordinatorSlot,
            mut plan: WindowsD3d11SessionPlan,
            mut camera: Option<WindowsD3d11CameraInput>,
            overlays: WindowsD3d11OverlayInput,
            mut live_sources: WindowsLiveSources,
        ) -> Result<Self, String> {
            let resuming = live_sources.bootstrap.is_some();
            if let Some(current) = live_sources.bootstrap.as_ref() {
                plan.camera_required = current
                    .edit
                    .scenes()
                    .any(|scene| crate::live_layout::required_scene_sources(scene).camera);
                camera = current
                    .camera
                    .clone()
                    .map(|source| WindowsD3d11CameraInput {
                        source,
                        layout: current
                            .edit
                            .legs()
                            .next()
                            .expect("primary recovery scene")
                            .1
                            .clone(),
                    });
            }
            if !resuming && plan.camera_required != camera.is_some() {
                return Err(format!(
                    "D3D11 screen-camera plan/source mismatch: plan requires camera={}, source supplied={}",
                    plan.camera_required,
                    camera.is_some()
                ));
            }
            if plan.auxiliary.is_none()
                && (overlays.caption_on_auxiliary
                    || overlays.highlight_on_auxiliary
                    || overlays.chat_on_auxiliary
                    || overlays.buddy_on_auxiliary)
            {
                return Err(
                    "D3D11 overlay plan targets an auxiliary leg that this session did not create"
                        .to_string(),
                );
            }
            // Once for the whole session, so every role and the capture agree.
            let monitor = WindowsDxgiOutputSelection::resolve(&plan.screen_id)
                .map_err(|error| error.to_string())?;
            let WindowsD3d11OpenedMedia {
                selection,
                roles,
                client,
                status,
                first_try_generation,
                mut startup_trace,
                capture_adapter_luid,
                primary_encoder_adapter_luid,
                auxiliary_encoder_adapter_luid,
            } = Self::open_media(coordinator, monitor, &plan, &mut live_sources, resuming)?;
            let authority_adapter_luid = status.adapter_luid.as_u64();

            let stop = Arc::new(AtomicBool::new(false));
            let preview_store = new_frame_store();
            let primary_store = new_frame_store();
            let auxiliary_store = plan.auxiliary.map(|_| new_frame_store());
            let snapshot = Arc::new(StdMutex::new(WindowsD3d11SessionPumpSnapshot {
                generation: status.generation,
                first_try_generation,
                authority_adapter_luid,
                capture_adapter_luid,
                compositor_adapter_luid: selection.adapter_luid.as_u64(),
                primary_encoder_adapter_luid,
                auxiliary_encoder_adapter_luid,
                capture_route_bgra: resuming,
                ..Default::default()
            }));
            let preview_generation = Arc::new(AtomicU64::new(0));
            let (startup_tx, startup_rx) = mpsc::sync_channel(1);
            let worker = {
                let stop = Arc::clone(&stop);
                let preview_store = Arc::clone(&preview_store);
                let primary_store = Arc::clone(&primary_store);
                let auxiliary_store = auxiliary_store.clone();
                let worker_snapshot = Arc::clone(&snapshot);
                let panic_snapshot = Arc::clone(&snapshot);
                let panic_client = client.clone();
                let preview_generation = Arc::clone(&preview_generation);
                let worker_plan = plan.clone();
                thread::Builder::new()
                    .name("videorc-windows-d3d11-session".to_string())
                    .spawn(move || {
                        let result =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                                run_pump(
                                    client,
                                    worker_plan,
                                    stop,
                                    preview_store,
                                    primary_store,
                                    auxiliary_store,
                                    worker_snapshot,
                                    startup_tx,
                                    camera,
                                    overlays,
                                    preview_generation,
                                    live_sources,
                                );
                            }));
                        if result.is_err() {
                            update_snapshot(&panic_snapshot, |current| {
                                current.terminal_error.get_or_insert_with(|| {
                                    "D3D11 session pump panicked".to_string()
                                });
                                current.stopped = true;
                            });
                            let _ = panic_client.stop_capture();
                        }
                    })
                    .map_err(|error| {
                        format!("could not start D3D11 session pump thread: {error}")
                    })?
            };
            match startup_rx.recv_timeout(STARTUP_TIMEOUT) {
                Ok(Ok(evidence)) => Ok(Self {
                    startup_trace: {
                        startup_trace
                            .push((RecordingStartPhase::D3d11FirstSurfaces, Instant::now()));
                        startup_trace
                    },
                    stop,
                    worker: Some(worker),
                    client: roles
                        .first()
                        .expect("D3D11 roles were validated before worker startup")
                        .client(),
                    preview_store,
                    primary_store,
                    auxiliary_store,
                    snapshot,
                    preview_generation,
                    roles,
                    primary_role: plan.primary_role,
                    startup_evidence: evidence,
                }),
                Ok(Err(error)) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = worker.join();
                    Err(error)
                }
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = worker.join();
                    Err(format!(
                        "D3D11 session did not publish its first preview/encoder surfaces within {}ms",
                        STARTUP_TIMEOUT.as_millis()
                    ))
                }
            }
        }

        pub(crate) fn preview_store(&self) -> CompositorFrameStore {
            Arc::clone(&self.preview_store)
        }

        pub(crate) fn primary_store(&self) -> CompositorFrameStore {
            Arc::clone(&self.primary_store)
        }

        pub(crate) fn auxiliary_store(&self) -> Option<CompositorFrameStore> {
            self.auxiliary_store.clone()
        }

        pub(crate) fn primary_encoder_source(&self) -> WindowsD3d11EncoderTicketSource {
            WindowsD3d11EncoderTicketSource::new(
                self.client.clone(),
                self.primary_store(),
                self.primary_role,
                Arc::clone(&self.snapshot),
            )
        }

        pub(crate) fn auxiliary_encoder_source(&self) -> Option<WindowsD3d11EncoderTicketSource> {
            Some(WindowsD3d11EncoderTicketSource::new(
                self.client.clone(),
                self.auxiliary_store()?,
                WindowsD3d11MediaRole::Stream,
                Arc::clone(&self.snapshot),
            ))
        }

        pub(crate) const fn startup_evidence(&self) -> WindowsD3d11StartupEvidence {
            self.startup_evidence
        }

        /// The start steps in the order they finished (#1330).
        pub(crate) fn startup_trace(&self) -> &[(RecordingStartPhase, Instant)] {
            &self.startup_trace
        }

        pub(crate) fn destroy_preview(&self) -> Result<bool, WindowsD3d11Error> {
            let destroyed = self.client.destroy_preview()?;
            self.preview_generation.store(0, Ordering::Release);
            Ok(destroyed)
        }

        pub(crate) fn monitor(&self) -> WindowsD3d11SessionMonitor {
            WindowsD3d11SessionMonitor {
                client: self.client.clone(),
                snapshot: Arc::clone(&self.snapshot),
                preview_generation: Arc::clone(&self.preview_generation),
            }
        }

        pub(crate) fn snapshot(&self) -> WindowsD3d11SessionPumpSnapshot {
            self.snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }

        pub(crate) fn stop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
            let _ = self.destroy_preview();
            let roles = self
                .roles
                .iter()
                .map(WindowsD3d11MediaRoleHandle::role)
                .collect::<BTreeSet<_>>();
            if roles.contains(&WindowsD3d11MediaRole::Stream) {
                let _ = self
                    .client
                    .shutdown_encoder(WindowsD3d11MediaRole::Stream, 2_000);
            }
            if roles.contains(&WindowsD3d11MediaRole::Record) {
                let _ = self
                    .client
                    .shutdown_encoder(WindowsD3d11MediaRole::Record, 2_000);
            }
        }
    }

    impl Drop for WindowsD3d11SessionPump {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn new_frame_store() -> CompositorFrameStore {
        Arc::new(StdMutex::new(FrameStore::new(0)))
    }

    pub(super) fn encoder_config(
        plan: super::WindowsD3d11VideoPlan,
        low_latency: bool,
    ) -> MediaFoundationEncoderConfig {
        MediaFoundationEncoderConfig {
            width: plan.width,
            height: plan.height,
            fps: plan.fps,
            bitrate_kbps: plan.bitrate_kbps,
            low_latency,
            input_topology:
                crate::windows_d3d11_encoder_contract::MediaFoundationInputTopology::Auto,
        }
    }

    /// A published capture or camera frame, shared as the bytes of its BGRA
    /// upload (plan 191). The pump used to clone each new frame into a fresh
    /// `Vec` (8.3 MB at 1080p, 3.7 MB for a 720p camera) on the thread that
    /// must hit its frame interval. `FrameHandle` bytes are immutable, and the
    /// frame store returns a buffer to its pool only after the last handle
    /// drops, so the upload reads the same pixels without the copy.
    struct FrameUploadBytes<P>(FrameHandle<P>);

    impl<P> AsRef<[u8]> for FrameUploadBytes<P> {
        fn as_ref(&self) -> &[u8] {
            &self.0.bytes
        }
    }

    fn frame_upload_pixels<P: 'static>(frame: &FrameHandle<P>) -> WindowsD3d11UploadPixels
    where
        FrameHandle<P>: Send + Sync,
    {
        WindowsD3d11UploadPixels::shared(FrameUploadBytes(frame.clone()))
    }

    fn camera_upload_source(
        upload: &CameraUpload,
    ) -> Result<WindowsD3d11CompositionSource, String> {
        let (width, height) = upload.picture.dimensions;
        Ok(WindowsD3d11CompositionSource::BgraUpload {
            source_id: upload.picture.upload_id,
            pixels: frame_upload_pixels(&upload.frame),
            dimensions: WindowsD3d11OutputDimensions::new(width, height)
                .map_err(|error| error.to_string())?,
            row_pitch: width.checked_mul(4).ok_or_else(|| {
                format!(
                    "D3D11 camera frame {} has an overflowing row pitch",
                    upload.frame.sequence
                )
            })?,
            pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
            content_revision: upload.revision,
            immutable: true,
        })
    }

    /// Plan 205 S8: the captions' layers this tick. Their program is "burned
    /// on any running leg" (plan 090, one shared encode), so the Preview
    /// draws them from whichever leg burns them; a buffer-only session has
    /// no captions.
    fn caption_targets(
        plan: &WindowsD3d11SessionPlan,
        input: &WindowsD3d11OverlayInput,
    ) -> super::WindowsD3d11ItemTargets {
        let on_auxiliary = plan.auxiliary.is_some() && input.caption_on_auxiliary;
        super::windows_d3d11_item_targets(
            input.caption_on_primary,
            on_auxiliary,
            input.caption_on_primary || on_auxiliary,
        )
    }

    /// Plan 205 S8: the highlight card's layers this tick.
    fn highlight_targets(
        plan: &WindowsD3d11SessionPlan,
        input: &WindowsD3d11OverlayInput,
    ) -> super::WindowsD3d11ItemTargets {
        super::windows_d3d11_item_targets(
            input.highlight_on_primary,
            plan.auxiliary.is_some() && input.highlight_on_auxiliary,
            input.highlight_in_program,
        )
    }

    /// Plan 215 G: the chat box's layers this tick, planned like the card's.
    fn chat_targets(
        plan: &WindowsD3d11SessionPlan,
        input: &WindowsD3d11OverlayInput,
    ) -> super::WindowsD3d11ItemTargets {
        super::windows_d3d11_item_targets(
            input.chat_on_primary,
            plan.auxiliary.is_some() && input.chat_on_auxiliary,
            input.chat_in_program,
        )
    }

    /// Plan 205 S8: the Buddy's layers (pet and bubble) this tick.
    fn buddy_targets(
        plan: &WindowsD3d11SessionPlan,
        input: &WindowsD3d11OverlayInput,
    ) -> super::WindowsD3d11ItemTargets {
        super::windows_d3d11_item_targets(
            input.buddy_on_primary,
            plan.auxiliary.is_some() && input.buddy_on_auxiliary,
            input.buddy_in_program,
        )
    }

    /// The Buddy on each leg for this tick (plan 168 S-B4): the pet's draw
    /// and the bubble's anchor, from the sprite slot, with the gaze targets
    /// Phase C reads (the card's and the caption bar's blits on the leg).
    /// `now_seconds` is the pump's deterministic clock. The primary leg's
    /// frame is also the Preview's when only the program carries the Buddy
    /// (plan 205 S8): the Preview is composed on the primary's canvas.
    fn current_buddy_legs(
        plan: &WindowsD3d11SessionPlan,
        input: &WindowsD3d11OverlayInput,
        now_seconds: f64,
    ) -> [Option<crate::buddy_sprite::BuddyLegFrame>; 2] {
        use crate::buddy_sprite::{BuddyLegRequest, BuddySpriteLeg};
        let targets = buddy_targets(plan, input);
        if targets.primary_canvas.is_none() && targets.auxiliary_canvas.is_none() {
            return [None, None];
        }
        let caption_on = caption_targets(plan, input);
        let highlight_on = highlight_targets(plan, input);
        let captions = current_caption_overlays(&input.captions);
        let highlight = current_caption_overlay(&input.highlight);
        let blit = |overlay: &CaptionOverlay, (width, height): (u32, u32), inset: usize| {
            let (_, left, top, draw_width) = crate::overlay_layout::overlay_blit_layout(
                overlay.width as usize,
                overlay.height as usize,
                width.max(1) as usize,
                height.max(1) as usize,
                overlay.blit_rect(width, height),
                inset,
            );
            [
                left as f32,
                top as f32,
                draw_width as f32,
                overlay.height.min(height.max(1)) as f32,
            ]
        };
        let leg = |leg: BuddySpriteLeg,
                   canvas: (u32, u32),
                   caption: Option<&CaptionOverlay>,
                   card: Option<&CaptionOverlay>| {
            input.buddy_sprite.leg_frame(BuddyLegRequest {
                leg,
                canvas,
                now_seconds,
                highlight_rect: card.map(|card| blit(card, canvas, 0)),
                caption_rect: caption.map(|caption| {
                    blit(
                        caption,
                        canvas,
                        caption_overlay_safe_inset(Some(caption), card, canvas.0, canvas.1),
                    )
                }),
            })
        };
        let primary = targets.primary_canvas.map(|_| {
            leg(
                BuddySpriteLeg::Primary,
                (plan.primary.width, plan.primary.height),
                captions
                    .primary
                    .as_ref()
                    .filter(|_| caption_on.primary_canvas.is_some()),
                highlight
                    .as_ref()
                    .filter(|_| highlight_on.primary_canvas.is_some()),
            )
        });
        let auxiliary = plan
            .auxiliary
            .filter(|_| targets.auxiliary_canvas.is_some())
            .map(|video| {
                leg(
                    BuddySpriteLeg::Auxiliary,
                    (video.width, video.height),
                    captions
                        .auxiliary
                        .as_ref()
                        .filter(|_| caption_on.auxiliary_canvas.is_some()),
                    highlight
                        .as_ref()
                        .filter(|_| highlight_on.auxiliary_canvas.is_some()),
                )
            });
        [primary, auxiliary]
    }

    /// The pet's layer per leg that has an atlas this tick, on the targets
    /// `buddy_targets` gives each leg (plan 205 S8).
    fn buddy_sprite_frames(
        plan: &WindowsD3d11SessionPlan,
        input: &WindowsD3d11OverlayInput,
        buddy_legs: &[Option<crate::buddy_sprite::BuddyLegFrame>; 2],
    ) -> Result<Vec<WindowsD3d11SpriteFrame>, String> {
        let targets = buddy_targets(plan, input);
        let primary_dimensions =
            WindowsD3d11OutputDimensions::new(plan.primary.width, plan.primary.height)
                .map_err(|error| error.to_string())?;
        let mut frames = Vec::with_capacity(2);
        if let (Some(sprite), Some(output_targets)) = (
            buddy_legs[0].as_ref().and_then(|leg| leg.sprite.clone()),
            targets.primary_canvas,
        ) {
            frames.push(WindowsD3d11SpriteFrame {
                source_id: BUDDY_SPRITE_PRIMARY_SOURCE_ID,
                layer: sprite,
                output_targets,
                output_dimensions: primary_dimensions,
                z_index: BUDDY_SPRITE_Z_INDEX,
            });
        }
        if let (Some(sprite), Some(video), Some(output_targets)) = (
            buddy_legs[1].as_ref().and_then(|leg| leg.sprite.clone()),
            plan.auxiliary,
            targets.auxiliary_canvas,
        ) {
            frames.push(WindowsD3d11SpriteFrame {
                source_id: BUDDY_SPRITE_AUXILIARY_SOURCE_ID,
                layer: sprite,
                output_targets,
                output_dimensions: WindowsD3d11OutputDimensions::new(video.width, video.height)
                    .map_err(|error| error.to_string())?,
                z_index: BUDDY_SPRITE_Z_INDEX,
            });
        }
        Ok(frames)
    }

    /// The banners each leg carries this tick (plan 186 S4), bottom to top:
    /// the same `banner_draws_for_leg` the Metal and CPU paths draw (leg
    /// plan, fade, prepared bitmap). Each encoded leg's list is its own plan;
    /// the Preview draws the program's banners once each (plan 205 S8,
    /// `windows_d3d11_item_targets`), plus, for a buffer-only session, the
    /// banners the ring skips, from the idle plan on the primary's canvas.
    /// No draft: drafts only exist while idle.
    fn current_banner_frames(
        plan: &WindowsD3d11SessionPlan,
        input: &WindowsD3d11OverlayInput,
        set: &crate::banners::BannerSet,
        now: Instant,
    ) -> Result<Vec<WindowsD3d11BannerFrame>, String> {
        use crate::banners::BannerLeg;
        use crate::compositor::banner_draws_for_leg;
        if set.layers.is_empty() {
            return Ok(Vec::new());
        }
        let primary_canvas = (plan.primary.width, plan.primary.height);
        let primary_dimensions =
            WindowsD3d11OutputDimensions::new(primary_canvas.0, primary_canvas.1)
                .map_err(|error| error.to_string())?;
        let shape = Some(input.banner_shape);
        let primary_draws = banner_draws_for_leg(
            set,
            shape,
            BannerLeg::Primary,
            primary_canvas,
            now,
            None,
            input.banner_pixels(),
        );
        let auxiliary_draws = match plan.auxiliary {
            Some(video) => {
                let canvas = (video.width, video.height);
                Some((
                    WindowsD3d11OutputDimensions::new(canvas.0, canvas.1)
                        .map_err(|error| error.to_string())?,
                    banner_draws_for_leg(
                        set,
                        shape,
                        BannerLeg::Auxiliary,
                        canvas,
                        now,
                        None,
                        input.banner_pixels(),
                    ),
                ))
            }
            None => None,
        };
        let primary_slots: Vec<u64> = primary_draws.iter().map(|draw| draw.slot).collect();
        let auxiliary_slots: Vec<u64> = auxiliary_draws
            .iter()
            .flat_map(|(_, draws)| draws.iter().map(|draw| draw.slot))
            .collect();
        // Plan 205 S8 (D2): a buffer-only session's ring keeps `banner_shape`'s
        // plan (the recording's) while its Preview shows the idle program,
        // every shown banner with either switch on, in Scene order. The ring's
        // list is a sub-sequence of that program (same bitmaps, same fades);
        // the banners it skips become Preview-only layers, and every layer at
        // this canvas takes its z from its place in the program, so the
        // Preview stacks the program's way while the ring's own order is
        // unchanged. In every other shape the program at this canvas is the
        // primary leg's own list, and nothing here changes.
        let program_only_draws = match input.program_shape {
            Some(_) => Vec::new(),
            None => banner_draws_for_leg(
                set,
                None,
                BannerLeg::Primary,
                primary_canvas,
                now,
                None,
                input.banner_pixels(),
            ),
        };
        let program_index_of = |slot: u64, ring_index: usize| {
            if program_only_draws.is_empty() {
                ring_index
            } else {
                program_only_draws
                    .iter()
                    .position(|draw| draw.slot == slot)
                    .unwrap_or(ring_index)
            }
        };
        let mut frames = Vec::new();
        for (index, draw) in primary_draws
            .into_iter()
            .take(BANNER_LAYERS_PER_LEG)
            .enumerate()
        {
            let output_targets =
                super::windows_d3d11_item_targets(true, auxiliary_slots.contains(&draw.slot), true)
                    .primary_canvas
                    .ok_or_else(|| "the primary leg's own banner lost its layer".to_string())?;
            let z_index = super::windows_d3d11_banner_z_index(program_index_of(draw.slot, index));
            frames.push(WindowsD3d11BannerFrame {
                source_id: BANNER_PRIMARY_SOURCE_ID_BASE + index as u64,
                draw,
                output_targets,
                output_dimensions: primary_dimensions,
                z_index,
            });
        }
        let preview_only = program_only_draws
            .into_iter()
            .enumerate()
            .filter(|(_, draw)| !primary_slots.contains(&draw.slot))
            .take(BANNER_LAYERS_PER_LEG)
            .enumerate();
        for (index, (program_index, draw)) in preview_only {
            let output_targets = super::windows_d3d11_item_targets(false, false, true)
                .primary_canvas
                .ok_or_else(|| "a program-only banner lost its Preview layer".to_string())?;
            frames.push(WindowsD3d11BannerFrame {
                source_id: BANNER_PREVIEW_SOURCE_ID_BASE + index as u64,
                draw,
                output_targets,
                output_dimensions: primary_dimensions,
                z_index: super::windows_d3d11_banner_z_index(program_index),
            });
        }
        if let Some((output_dimensions, draws)) = auxiliary_draws {
            for (index, draw) in draws.into_iter().take(BANNER_LAYERS_PER_LEG).enumerate() {
                let output_targets = super::windows_d3d11_item_targets(
                    primary_slots.contains(&draw.slot),
                    true,
                    true,
                )
                .auxiliary_canvas
                .ok_or_else(|| "the auxiliary leg's own banner lost its layer".to_string())?;
                frames.push(WindowsD3d11BannerFrame {
                    source_id: BANNER_AUXILIARY_SOURCE_ID_BASE + index as u64,
                    draw,
                    output_targets,
                    output_dimensions,
                    z_index: super::windows_d3d11_banner_z_index(index),
                });
            }
        }
        Ok(frames)
    }

    /// Plan 274 S5: Point's mark on each leg this tick, as banner layers
    /// (the same upload and layer path), drawn between the scene and the
    /// banners. The draws are the CPU and Metal paths' own
    /// (`windows_point_mark_draws`): each leg's zoomed scene, on its stage
    /// when its background draws (as `build_scene_plan` stages it), against
    /// the captured screen's size. Each leg's mark goes where that leg's
    /// scene goes (`build_scene_plan`'s targets); a takeover draws none.
    fn current_point_mark_frames(
        plan: &WindowsD3d11SessionPlan,
        committed: &WindowsLiveSnapshot,
        capture_dimensions: Option<(u32, u32)>,
    ) -> Result<Vec<WindowsD3d11BannerFrame>, String> {
        let Some(frame) = committed.point.as_ref() else {
            return Ok(Vec::new());
        };
        if committed.takeover_active {
            return Ok(Vec::new());
        }
        let legs = committed.render_edit.legs().count();
        let mut frames = Vec::new();
        for index in 0..legs {
            let (video, output_targets, base) = if index == 0 {
                let targets = if legs == 1 {
                    WindowsD3d11SceneOutputTargets::ALL
                } else {
                    WindowsD3d11SceneOutputTargets::PRIMARY
                        .union(WindowsD3d11SceneOutputTargets::PREVIEW)
                };
                (plan.primary, targets, POINT_PRIMARY_SOURCE_ID_BASE)
            } else {
                let Some(video) = plan.auxiliary else {
                    break;
                };
                (
                    video,
                    WindowsD3d11SceneOutputTargets::AUXILIARY,
                    POINT_AUXILIARY_SOURCE_ID_BASE,
                )
            };
            let background_drawn = (index == 0 && primary_live_background(committed).is_some())
                || committed
                    .backgrounds
                    .get(index)
                    .is_some_and(Option::is_some);
            let draws = crate::compositor::windows_point_mark_draws(
                Some(frame),
                &committed.render_edit,
                index,
                (video.width, video.height),
                capture_dimensions,
                background_drawn,
            );
            let output_dimensions = WindowsD3d11OutputDimensions::new(video.width, video.height)
                .map_err(|error| error.to_string())?;
            for (offset, draw) in draws.into_iter().take(POINT_LAYERS_PER_LEG).enumerate() {
                frames.push(WindowsD3d11BannerFrame {
                    source_id: base + offset as u64,
                    draw,
                    output_targets,
                    output_dimensions,
                    z_index: POINT_MARK_Z_INDEX,
                });
            }
        }
        Ok(frames)
    }

    /// The captions, the Buddy's bubble and the highlight card per leg this
    /// tick, each on the targets `windows_d3d11_item_targets` gives it (plan
    /// 205 S8): the encoded legs keep their own plans, the Preview draws the
    /// program's items once each, the primary-canvas layer first.
    fn current_overlay_frames(
        plan: &WindowsD3d11SessionPlan,
        input: &WindowsD3d11OverlayInput,
        buddy_legs: &[Option<crate::buddy_sprite::BuddyLegFrame>; 2],
    ) -> Result<Vec<WindowsD3d11OverlayFrame>, String> {
        let captions = current_caption_overlays(&input.captions);
        let highlight = current_caption_overlay(&input.highlight);
        let chat = current_caption_overlay(&input.chat);
        let buddy = current_caption_overlays(&input.buddy);
        let caption_on = caption_targets(plan, input);
        let highlight_on = highlight_targets(plan, input);
        let chat_on = chat_targets(plan, input);
        let buddy_on = buddy_targets(plan, input);
        let primary_dimensions =
            WindowsD3d11OutputDimensions::new(plan.primary.width, plan.primary.height)
                .map_err(|error| error.to_string())?;
        let auxiliary_dimensions = plan
            .auxiliary
            .map(|video| WindowsD3d11OutputDimensions::new(video.width, video.height))
            .transpose()
            .map_err(|error| error.to_string())?;
        let mut frames = Vec::with_capacity(8);

        if let (Some(output_targets), Some(caption)) = (caption_on.primary_canvas, captions.primary)
        {
            let safe_inset = caption_overlay_safe_inset(
                Some(&caption),
                highlight_on.primary_canvas.and(highlight.as_ref()),
                primary_dimensions.width,
                primary_dimensions.height,
            );
            frames.push(WindowsD3d11OverlayFrame {
                source_id: CAPTION_PRIMARY_SOURCE_ID,
                source_kind: WindowsD3d11SceneSourceKind::CaptionOverlay,
                overlay: caption,
                output_targets,
                output_dimensions: primary_dimensions,
                safe_inset,
                z_index: CAPTION_Z_INDEX,
                bubble_anchor: None,
            });
        }
        if let (Some(output_targets), Some(caption), Some(output_dimensions)) = (
            caption_on.auxiliary_canvas,
            captions.auxiliary,
            auxiliary_dimensions,
        ) {
            let safe_inset = caption_overlay_safe_inset(
                Some(&caption),
                highlight_on.auxiliary_canvas.and(highlight.as_ref()),
                output_dimensions.width,
                output_dimensions.height,
            );
            frames.push(WindowsD3d11OverlayFrame {
                source_id: CAPTION_AUXILIARY_SOURCE_ID,
                source_kind: WindowsD3d11SceneSourceKind::CaptionOverlay,
                overlay: caption,
                output_targets,
                output_dimensions,
                safe_inset,
                z_index: CAPTION_Z_INDEX,
                bubble_anchor: None,
            });
        }
        // Plan 215 G: the chat box, after the bars and under the Buddy and the
        // card, inside its own rect (no safe inset: it yields to nothing).
        if let (Some(output_targets), Some(overlay)) = (chat_on.primary_canvas, chat.clone()) {
            frames.push(WindowsD3d11OverlayFrame {
                source_id: CHAT_PRIMARY_SOURCE_ID,
                source_kind: WindowsD3d11SceneSourceKind::ChatOverlay,
                overlay,
                output_targets,
                output_dimensions: primary_dimensions,
                safe_inset: 0,
                z_index: CHAT_Z_INDEX,
                bubble_anchor: None,
            });
        }
        if let (Some(output_targets), Some(overlay), Some(output_dimensions)) =
            (chat_on.auxiliary_canvas, chat, auxiliary_dimensions)
        {
            frames.push(WindowsD3d11OverlayFrame {
                source_id: CHAT_AUXILIARY_SOURCE_ID,
                source_kind: WindowsD3d11SceneSourceKind::ChatOverlay,
                overlay,
                output_targets,
                output_dimensions,
                safe_inset: 0,
                z_index: CHAT_Z_INDEX,
                bubble_anchor: None,
            });
        }
        if let (Some(output_targets), Some(overlay)) = (buddy_on.primary_canvas, buddy.primary) {
            frames.push(WindowsD3d11OverlayFrame {
                source_id: BUDDY_PRIMARY_SOURCE_ID,
                source_kind: WindowsD3d11SceneSourceKind::BuddyOverlay,
                overlay,
                output_targets,
                output_dimensions: primary_dimensions,
                safe_inset: 0,
                z_index: BUDDY_Z_INDEX,
                bubble_anchor: buddy_legs[0].as_ref().map(|leg| leg.bubble_anchor),
            });
        }
        if let (Some(output_targets), Some(overlay), Some(output_dimensions)) = (
            buddy_on.auxiliary_canvas,
            buddy.auxiliary,
            auxiliary_dimensions,
        ) {
            frames.push(WindowsD3d11OverlayFrame {
                source_id: BUDDY_AUXILIARY_SOURCE_ID,
                source_kind: WindowsD3d11SceneSourceKind::BuddyOverlay,
                overlay,
                output_targets,
                output_dimensions,
                safe_inset: 0,
                z_index: BUDDY_Z_INDEX,
                bubble_anchor: buddy_legs[1].as_ref().map(|leg| leg.bubble_anchor),
            });
        }
        if let (Some(output_targets), Some(overlay)) =
            (highlight_on.primary_canvas, highlight.clone())
        {
            frames.push(WindowsD3d11OverlayFrame {
                source_id: HIGHLIGHT_PRIMARY_SOURCE_ID,
                source_kind: WindowsD3d11SceneSourceKind::CommentHighlight,
                overlay,
                output_targets,
                output_dimensions: primary_dimensions,
                safe_inset: 0,
                z_index: HIGHLIGHT_Z_INDEX,
                bubble_anchor: None,
            });
        }
        if let (Some(output_targets), Some(overlay), Some(output_dimensions)) = (
            highlight_on.auxiliary_canvas,
            highlight,
            auxiliary_dimensions,
        ) {
            frames.push(WindowsD3d11OverlayFrame {
                source_id: HIGHLIGHT_AUXILIARY_SOURCE_ID,
                source_kind: WindowsD3d11SceneSourceKind::CommentHighlight,
                overlay,
                output_targets,
                output_dimensions,
                safe_inset: 0,
                z_index: HIGHLIGHT_Z_INDEX,
                bubble_anchor: None,
            });
        }
        Ok(frames)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_pump(
        client: WindowsD3d11MediaClient,
        plan: WindowsD3d11SessionPlan,
        stop: Arc<AtomicBool>,
        preview_store: CompositorFrameStore,
        primary_store: CompositorFrameStore,
        auxiliary_store: Option<CompositorFrameStore>,
        snapshot: Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        startup_tx: mpsc::SyncSender<Result<WindowsD3d11StartupEvidence, String>>,
        camera: Option<WindowsD3d11CameraInput>,
        overlays: WindowsD3d11OverlayInput,
        preview_generation: Arc<AtomicU64>,
        mut live_sources: WindowsLiveSources,
    ) {
        let mut startup_tx = Some(startup_tx);
        let render_fps = plan
            .auxiliary
            .map(|auxiliary| auxiliary.fps)
            .unwrap_or_default()
            .max(plan.primary.fps)
            .max(1);
        let frame_interval = Duration::from_secs_f64(1.0 / f64::from(render_fps));
        let mut retained_capture_ticket: Option<WindowsD3d11TextureLeaseTicket> = None;
        let mut cfr = WindowsD3d11CfrSequencer::default();
        // B7: this session's longest run of ticks holding the screen frame.
        let mut screen_hold_streak = crate::diagnostics::ScreenHoldStreak::default();
        let mut pending_capture: Option<crate::windows_d3d11_device::WindowsD3d11CapturePoll> =
            None;
        let resuming = live_sources.bootstrap.is_some();
        let mut committed = live_sources.bootstrap.take();
        // #1067: before the coordinator lists the session, draw the scene
        // the session committed. It only shapes the picture: the first fresh
        // snapshot replaces it, and it is never observed as a publication.
        let mut committed_is_startup = false;
        if committed.is_none() {
            committed = live_sources.startup.take();
            committed_is_startup = committed.is_some();
        }
        let mut camera = camera;
        let mut cameras = SessionCameras::default();
        let startup_camera = committed.as_ref().and_then(|scene| scene.camera.clone());
        cameras
            .set_main(startup_camera.or_else(|| camera.as_ref().map(|input| input.source.clone())));
        let mut capture_identity = None;
        let mut native_binding = None;
        let mut native_capture = !resuming;
        let mut native_retire_required = false;
        let mut native_retirement = None;
        let mut capture_frame: Option<
            FrameHandle<crate::preview_screen::PreviewScreenPixelFormat>,
        > = None;
        // #3113: held while the preview store's CPU copies are slowed, with
        // the store it slows; dropping it restores every copy.
        let mut slowed_store_copies: Option<(
            (crate::source_registry::SourceKey, u64),
            Arc<crate::preview_screen::PreviewScreenDirectD3d11ConsumerLease>,
        )> = None;
        // Plan 210 S7 (Hide screen): the native texture route only runs while
        // the screen is visible. Hidden, this loop composes from the gated
        // BGRA store, the one `screen.hide` covers synchronously; the capture
        // owner keeps running, nothing is retired, and the next native frame
        // after a show takes over again.
        let screen_privacy = Arc::clone(&live_sources.state.screen_privacy);
        // Hides from before this session are none of its edges; one in force
        // now is the first.
        let mut seen_privacy = super::SeenPrivacy {
            hidden: false,
            span: screen_privacy.view().span,
        };
        // Plan 283: from here on this loop's picture is the viewers' one.
        let _blind_spots = live_sources.state.blind_spots.session_draws();
        let mut privacy_hidden = false;
        let mut privacy_resume_pending = false;
        let mut privacy_edge_hold_until: Option<Instant> = None;
        // The source frame of the last published composition: what is on air.
        let mut published_source_frame: Option<(u64, u64)> = None;
        let mut upload_revision = 0u64;
        let mut last_capture_upload: Option<(u64, WindowsD3d11UploadPixels, u64)> = None;
        let mut previous_tick_started: Option<Instant> = None;
        // Due time of the coming tick; every pace below sleeps to the next one.
        let mut next_tick_due = Instant::now();
        // #2786: `pace_render_tick` sleeps on the system timer, so hold the
        // 1 ms period for the pump's life. Starting this session suspends the
        // CPU compositor and its guard with it.
        let _frame_clock = crate::timer_resolution::FrameClockResolution::acquire();
        while !stop.load(Ordering::Relaxed) {
            let frame_started_at = Instant::now();
            next_tick_due = super::windows_d3d11_next_render_tick_due(
                next_tick_due,
                frame_started_at,
                frame_interval,
            );
            // Plan 190 S4: the live background's guard reads late ticks (a
            // gap of more than one and a half intervals).
            let live_missed_deadline =
                previous_tick_started
                    .replace(frame_started_at)
                    .is_some_and(|previous| {
                        frame_started_at.duration_since(previous) > frame_interval * 3 / 2
                    });
            let privacy_now = screen_privacy.view();
            let privacy_hidden_now = privacy_now.hidden;
            if seen_privacy.edge(privacy_now) {
                privacy_hidden = privacy_hidden_now;
                privacy_resume_pending = !privacy_hidden_now;
                // The outstanding request stays, and its answer is judged
                // below: dropped while hidden, and after Show unless it is
                // dated after the Show. Dropping only this side of it here
                // left the media thread working on it, so a quick Show asked
                // again too early, and that error ended the native capture
                // for the rest of the take.
                if privacy_hidden_now
                    && super::privacy_edge_may_hold(cfr.source_frame(), published_source_frame)
                {
                    // The frame in hand (the texture lease, or the BGRA frame
                    // and its upload) is the one on air, from before the edge.
                    // It stays until the still is read below, within a bound,
                    // so the edge draws no black ticks; the native poll stops
                    // and a lease answering after the edge is dropped.
                    privacy_edge_hold_until =
                        Some(frame_started_at + super::WINDOWS_D3D11_PRIVACY_EDGE_HOLD);
                } else if privacy_hidden_now {
                    // The frame in hand never went on air: dropped with its
                    // lease and upload. Until the still is read below, no
                    // screen is drawn at all.
                    privacy_edge_hold_until = None;
                    retained_capture_ticket = None;
                    capture_frame = None;
                    last_capture_upload = None;
                    cfr.replace_source();
                } else {
                    privacy_edge_hold_until = None;
                    retained_capture_ticket = None;
                    cfr.replace_source();
                }
            }
            let fresh_committed = live_sources.snapshot();
            if fresh_committed
                .as_ref()
                .is_some_and(|next| next.live_background_budget_notice)
            {
                live_sources.notify_live_background_budget();
            }
            if resuming && startup_tx.is_some() && fresh_committed.is_none() {
                // A recovery bootstrap is a source of dimensions/readiness, not
                // permission to publish an older binding through contention.
                record_render_tick_overrun(&snapshot, frame_started_at, frame_interval);
                pace_render_tick(next_tick_due);
                continue;
            }
            if let Some(next) = fresh_committed {
                cameras.set_main(next.camera.clone());
                camera = next.camera.clone().map(|source| WindowsD3d11CameraInput {
                    source,
                    layout: next.edit.legs().next().expect("primary scene").1.clone(),
                });
                let next_capture = next.capture.as_ref().and_then(|source| {
                    source
                        .source_key()
                        .cloned()
                        .map(|key| (key, source.generation()))
                });
                let requested_capture = next
                    .confirmed
                    .window_id
                    .as_ref()
                    .or(next.confirmed.screen_id.as_ref());
                if native_capture
                    && (requested_capture.map(String::as_str) != Some(plan.screen_id.as_str())
                        || next_capture
                            .as_ref()
                            .zip(native_binding.as_ref())
                            .is_some_and(|(next, previous)| next != previous))
                {
                    native_capture = false;
                    update_snapshot(&snapshot, |current| current.capture_route_bgra = true);
                    native_retire_required = true;
                    pending_capture = None;
                    retained_capture_ticket = None;
                    cfr.replace_source();
                }
                if native_capture && native_binding.is_none() {
                    native_binding = next_capture.clone();
                }
                if !native_capture && next_capture != capture_identity {
                    capture_frame = None;
                    last_capture_upload = None;
                    cfr.replace_source();
                }
                capture_identity = next_capture;
                update_snapshot(&snapshot, |current| {
                    current.source_revision = next.source_revision
                });
                committed = Some(next);
                committed_is_startup = false;
            }
            if native_retire_required && native_retirement.is_none() {
                match client.begin_stop_capture() {
                    Ok(receipt) => {
                        native_retirement = Some(receipt);
                        native_retire_required = false;
                        update_snapshot(&snapshot, |current| {
                            current.capture_cleanup_pending = true
                        });
                    }
                    Err(error) if is_transient_pressure(&error) => {}
                    Err(error) => {
                        finish_with_error(&snapshot, &mut startup_tx, error.to_string());
                        break;
                    }
                }
            }
            if let Some(receipt) = native_retirement.as_ref() {
                match receipt.try_recv() {
                    Ok(Ok(_)) => {
                        native_retirement = None;
                        update_snapshot(&snapshot, |current| {
                            current.capture_cleanup_pending = false
                        });
                    }
                    Ok(Err(error)) => {
                        native_retirement = None;
                        crate::diagnostics::mark_session_capture_disturbed();
                        update_snapshot(&snapshot, |current| {
                            current.capture_source_error =
                                Some(format!("Previous capture cleanup: {error}"))
                        });
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => {
                        finish_with_error(
                            &snapshot,
                            &mut startup_tx,
                            "Capture owner retirement lost its completion receipt".into(),
                        );
                        break;
                    }
                }
            }
            // #3113: on an Iris Xe the store's full-size copies (8 MB a frame
            // at 1080p) took 86 ms each at p95 while this capture drew the
            // take: GPU time the take and the Preview were short of.
            let slow_source = super::preview_store_copies_may_slow(
                native_capture,
                privacy_hidden,
                privacy_resume_pending,
            )
            .then(|| {
                committed
                    .as_ref()
                    .and_then(|current| current.capture.as_ref())
            })
            .flatten()
            .and_then(|source| {
                source
                    .source_key()
                    .cloned()
                    .map(|key| ((key, source.generation()), source))
            });
            if slow_source.as_ref().map(|(identity, _)| identity)
                != slowed_store_copies.as_ref().map(|(identity, _)| identity)
            {
                slowed_store_copies =
                    slow_source.map(|(identity, source)| (identity, source.slow_cpu_copies()));
            }
            let mut new_capture_sequence = None;
            let (acquired, capture_turn) =
                super::take_capture_answer(&mut pending_capture, |pending| pending.poll());
            match acquired.unwrap_or(Ok(None)) {
                Ok(Some(capture)) if privacy_hidden => {
                    // Hidden between the poll and its answer: the lease is
                    // released unadopted. The still comes from the BGRA store.
                    drop(capture);
                }
                Ok(Some(capture))
                    if privacy_resume_pending
                        && !super::native_frame_may_take_over_after_show(
                            native_desktop_instant(&capture.metadata),
                            screen_privacy.view().shown_at,
                        ) =>
                {
                    // Plan 210 D8: shown again, but this frame was taken
                    // before the Show (or is undated): released unadopted.
                    // The stand-in keeps drawing the gated store.
                    drop(capture);
                }
                Ok(Some(capture)) => {
                    let sequence = capture.metadata.sequence;
                    let source_ticket = match ticket_for_role(
                        capture.texture,
                        WindowsD3d11MediaRole::Compositor,
                        WindowsD3d11ComposedTextureKind::CapturedBgra,
                        WindowsD3d11TextureFormat::Bgra8Unorm,
                    ) {
                        Ok(ticket) => ticket,
                        Err(error) => {
                            finish_with_error(&snapshot, &mut startup_tx, error);
                            break;
                        }
                    };
                    retained_capture_ticket = Some(source_ticket);
                    new_capture_sequence = Some(sequence);
                    if super::take_over_from_privacy_stand_in(&mut cfr, &mut privacy_resume_pending)
                    {
                        // The first native frame after a show: the BGRA
                        // stand-in is done.
                        capture_frame = None;
                        last_capture_upload = None;
                    }
                    update_snapshot(&snapshot, |current| {
                        current.captured_frames = current.captured_frames.saturating_add(1);
                        current.latest_capture_sequence = Some(sequence);
                    });
                }
                Ok(None) => {}
                Err(error) if is_transient_pressure(&error) => {
                    update_snapshot(&snapshot, |current| {
                        current.pressure_skips = current.pressure_skips.saturating_add(1);
                    });
                }
                Err(error)
                    if error.code == WindowsD3d11ErrorCode::CaptureUnavailable
                        && startup_tx.is_none() =>
                {
                    native_capture = false;
                    // The Preview may not have noticed yet that the displays
                    // changed: its newest picture can be another monitor's.
                    if crate::windows_displays::displays_are_changing()
                        && let Some(source) = committed
                            .as_ref()
                            .and_then(|current| current.capture.as_ref())
                    {
                        source.withdraw_unproven_picture(Instant::now());
                    }
                    // This iteration already reads the BGRA store below.
                    // Restore its full copy rate before taking that frame.
                    slowed_store_copies = None;
                    update_snapshot(&snapshot, |current| current.capture_route_bgra = true);
                    native_retire_required = true;
                    retained_capture_ticket = None;
                    cfr.replace_source();
                    // B7: the session keeps the plain freeze rule.
                    crate::diagnostics::mark_session_capture_disturbed();
                    update_snapshot(&snapshot, |current| {
                        current.capture_source_error = Some(error.to_string())
                    });
                }
                Err(error) => {
                    attribute_adapter_mismatch(&snapshot, &error);
                    attribute_device_loss(&snapshot, &error);
                    finish_with_error(
                        &snapshot,
                        &mut startup_tx,
                        format!("D3D11 capture stopped: {error}"),
                    );
                    break;
                }
            }
            match capture_turn.ask_next(
                &mut pending_capture,
                native_capture && !privacy_hidden,
                || {
                    client.begin_capture_poll(
                        super::WINDOWS_D3D11_CAPTURE_POLL_WAIT_MS,
                        vec![WindowsD3d11MediaRole::Compositor],
                    )
                },
            ) {
                Ok(()) => {}
                Err(error) if is_transient_pressure(&error) => {
                    update_snapshot(&snapshot, |current| {
                        current.pressure_skips = current.pressure_skips.saturating_add(1)
                    });
                }
                Err(error) => {
                    finish_with_error(&snapshot, &mut startup_tx, error.to_string());
                    break;
                }
            }
            if !native_capture || privacy_hidden || privacy_resume_pending {
                if let Some(source) = committed
                    .as_ref()
                    .and_then(|current| current.capture.as_ref())
                {
                    // Hidden, only the gate's still is taken from the store:
                    // the gate closes before `screen.hide` covers the store,
                    // so its newest frame can still be live for a tick.
                    let latest = if privacy_hidden {
                        source.try_latest_still_frame_result()
                    } else {
                        source.try_latest_frame_result()
                    };
                    if let Ok(Some(frame)) = latest
                        && frame.bytes.len() == frame.width as usize * frame.height as usize * 4
                        && capture_frame
                            .as_ref()
                            .is_none_or(|previous| previous.sequence != frame.sequence)
                    {
                        if privacy_hidden
                            && super::privacy_edge_hold_ends(
                                &mut privacy_edge_hold_until,
                                frame_started_at,
                                true,
                            )
                        {
                            // The still takes over from the frame held at the
                            // edge; the store counts on its own clock.
                            retained_capture_ticket = None;
                            cfr.replace_source();
                        }
                        new_capture_sequence = Some(frame.sequence);
                        capture_frame = Some(frame);
                    }
                } else {
                    capture_frame = None;
                    last_capture_upload = None;
                }
            }
            if privacy_hidden
                && super::privacy_edge_hold_ends(
                    &mut privacy_edge_hold_until,
                    frame_started_at,
                    false,
                )
            {
                retained_capture_ticket = None;
                capture_frame = None;
                last_capture_upload = None;
                cfr.replace_source();
                tracing::warn!(
                    hold_ms = super::WINDOWS_D3D11_PRIVACY_EDGE_HOLD.as_millis() as u64,
                    "Hide screen: no still within the edge hold; the D3D11 program draws no screen until it arrives"
                );
            }
            if !resuming
                && startup_tx.is_some()
                && retained_capture_ticket.is_none()
                && capture_frame.is_none()
            {
                record_render_tick_overrun(&snapshot, frame_started_at, frame_interval);
                pace_render_tick(next_tick_due);
                continue;
            }
            let tick_result = if new_capture_sequence.is_none()
                && retained_capture_ticket.is_none()
                && capture_frame.is_none()
            {
                if resuming && cfr.output_sequence == 0 {
                    cfr.output_sequence = 1;
                    Ok(Some(WindowsD3d11CfrTick {
                        output_sequence: 1,
                        source_sequence: 0,
                        repeated_source: true,
                    }))
                } else {
                    cfr.advance_blank()
                }
            } else {
                cfr.advance(new_capture_sequence)
            };
            let tick = match tick_result {
                Ok(Some(tick)) => tick,
                Ok(None) => {
                    record_render_tick_overrun(&snapshot, frame_started_at, frame_interval);
                    pace_render_tick(next_tick_due);
                    continue;
                }
                Err(error) => {
                    finish_with_error(&snapshot, &mut startup_tx, error);
                    break;
                }
            };
            let camera_uploads = cameras.uploads(
                &live_sources.state,
                committed
                    .iter()
                    .flat_map(|current| current.render_edit.scenes()),
            );
            let camera_pictures: Vec<_> = camera_uploads
                .iter()
                .map(|upload| upload.picture.clone())
                .collect();
            let main_camera = main_picture(&camera_pictures);
            if !resuming && startup_tx.is_some() && plan.camera_required && main_camera.is_none() {
                record_render_tick_overrun(&snapshot, frame_started_at, frame_interval);
                pace_render_tick(next_tick_due);
                continue;
            }
            // Plan 168 S-B4 / S-C4: the Buddy's pet per leg on the pump's
            // own deterministic clock; the animator steps once per tick.
            let buddy_legs = current_buddy_legs(
                &plan,
                &overlays,
                super::windows_d3d11_buddy_clock_seconds(tick.output_sequence, render_fps),
            );
            let overlay_frames = match current_overlay_frames(&plan, &overlays, &buddy_legs) {
                Ok(frames) => frames,
                Err(error) => {
                    finish_with_error(&snapshot, &mut startup_tx, error);
                    break;
                }
            };
            let sprite_frames = match buddy_sprite_frames(&plan, &overlays, &buddy_legs) {
                Ok(frames) => frames,
                Err(error) => {
                    finish_with_error(&snapshot, &mut startup_tx, error);
                    break;
                }
            };
            // Plan 186 S4: the banners each leg carries, from the committed
            // snapshot's set; fades read the wall clock like the compositor's.
            let banner_frames = match committed.as_ref() {
                Some(committed) => {
                    match current_banner_frames(
                        &plan,
                        &overlays,
                        &committed.banners,
                        Instant::now(),
                    ) {
                        Ok(frames) => frames,
                        Err(error) => {
                            finish_with_error(&snapshot, &mut startup_tx, error);
                            break;
                        }
                    }
                }
                None => Vec::new(),
            };
            let capture_dimensions = if retained_capture_ticket.is_some() {
                Some((plan.source_width, plan.source_height))
            } else {
                capture_frame
                    .as_ref()
                    .map(|frame| (frame.width, frame.height))
            };
            // Plan 283: what the camera covers in this tick's picture.
            if live_sources.state.blind_spots.enabled()
                && let Some(committed) = committed.as_ref()
            {
                crate::compositor::blind_spots::publish_for_windows_tick(
                    &live_sources.state,
                    &committed.render_edit,
                    (plan.primary.width, plan.primary.height),
                    capture_dimensions,
                    main_camera.map(|camera| camera.dimensions),
                    primary_live_background(committed).is_some()
                        || committed.backgrounds.first().is_some_and(Option::is_some),
                    committed.takeover_active || committed.blind_spots_paused,
                );
            }
            // Plan 274 S5: Point's mark under the banners, through the same
            // layers and uploads.
            let banner_frames = match committed.as_ref() {
                Some(committed) => {
                    match current_point_mark_frames(&plan, committed, capture_dimensions) {
                        Ok(mut marks) => {
                            marks.extend(banner_frames);
                            marks
                        }
                        Err(error) => {
                            finish_with_error(&snapshot, &mut startup_tx, error);
                            break;
                        }
                    }
                }
                None => banner_frames,
            };
            let scene = match build_scene_plan(
                &plan,
                client.adapter_luid(),
                tick.output_sequence,
                live_sources.generation,
                &camera_pictures,
                camera.as_ref().map(|input| &input.layout),
                &overlay_frames,
                &sprite_frames,
                &banner_frames,
                committed.as_ref(),
                capture_dimensions,
            ) {
                Ok(scene) => scene,
                Err(error) => {
                    finish_with_error(&snapshot, &mut startup_tx, error);
                    break;
                }
            };
            let mut sources = Vec::new();
            if let Some(ticket) = retained_capture_ticket.as_ref() {
                sources.push(WindowsD3d11CompositionSource::TextureLease {
                    source_id: CAPTURE_SOURCE_ID,
                    ticket: ticket.clone(),
                });
            }
            if let Some(frame) = capture_frame.as_ref() {
                let (pixels, revision) = match last_capture_upload.as_ref() {
                    Some((sequence, pixels, revision)) if *sequence == frame.sequence => {
                        (pixels.clone(), *revision)
                    }
                    _ => {
                        upload_revision += 1;
                        let pixels = frame_upload_pixels(frame);
                        last_capture_upload =
                            Some((frame.sequence, pixels.clone(), upload_revision));
                        update_snapshot(&snapshot, |current| current.capture_upload_frames += 1);
                        (pixels, upload_revision)
                    }
                };
                sources.push(WindowsD3d11CompositionSource::BgraUpload {
                    source_id: CAPTURE_SOURCE_ID,
                    pixels,
                    dimensions: WindowsD3d11OutputDimensions::new(frame.width, frame.height)
                        .expect("validated preview dimensions"),
                    row_pitch: frame.width * 4,
                    pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
                    content_revision: revision,
                    immutable: true,
                });
            }
            // FrameHandle bytes are immutable. Repeated CFR ticks at a higher
            // render cadence reuse the generation-scoped upload until the
            // camera's own revision advances.
            let camera_sources = camera_uploads
                .iter()
                .map(camera_upload_source)
                .collect::<Result<Vec<_>, _>>();
            match camera_sources {
                Ok(camera_sources) => sources.extend(camera_sources),
                Err(error) => {
                    finish_with_error(&snapshot, &mut startup_tx, error);
                    break;
                }
            }
            if let Some(committed) = committed.as_ref() {
                for (source_id, image) in std::iter::once((20, committed.takeover.as_ref())).chain(
                    committed
                        .backgrounds
                        .iter()
                        .enumerate()
                        .map(|(index, image)| (30 + index as u64, image.as_ref())),
                ) {
                    // Plan 190 S4: the primary leg's live background renders
                    // on the media thread; its poster rides along for a still.
                    if source_id == 30
                        && let Some(input) = primary_live_background(committed)
                    {
                        let mut input = input.clone();
                        // The guard takes no reading while a takeover
                        // screen stands in for the scene.
                        input.tick = crate::live_background::LiveBackgroundTick::new(
                            frame_started_at,
                            frame_interval,
                            live_missed_deadline,
                        )
                        .under_takeover(committed.takeover_active);
                        sources.push(WindowsD3d11CompositionSource::LiveBackground {
                            source_id,
                            input: Box::new(input),
                            output: (plan.primary.width, plan.primary.height),
                            poster: image.cloned(),
                        });
                        continue;
                    }
                    if let Some(image) = image {
                        sources.push(WindowsD3d11CompositionSource::BgraUpload {
                            source_id,
                            pixels: image.pixels.clone().into(),
                            dimensions: WindowsD3d11OutputDimensions::new(
                                image.width,
                                image.height,
                            )
                            .expect("prepared image dimensions"),
                            row_pitch: image.width * 4,
                            pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
                            content_revision: image.revision,
                            immutable: true,
                        });
                    }
                }
            }
            // The pet's atlas uploads once per revision (immutable, keyed
            // by source id and revision); then the bubbles and cards.
            let overlay_sources = banner_frames
                .iter()
                .map(banner_upload_source)
                .chain(sprite_frames.iter().map(sprite_upload_source))
                .chain(overlay_frames.iter().map(overlay_upload_source))
                .collect::<Result<Vec<_>, _>>();
            match overlay_sources {
                Ok(overlay_sources) => sources.extend(overlay_sources),
                Err(error) => {
                    finish_with_error(&snapshot, &mut startup_tx, error);
                    break;
                }
            }
            let configured_preview_generation = preview_generation.load(Ordering::Acquire);
            // Plan 260 S0.2b: a process holding the preview hand-over needs
            // the preview composed even with no presenter configured; so
            // does the CPU preview ring (D17/R2), which reads it back.
            let preview_wanted = configured_preview_generation != 0
                || client.preview_handover_active()
                || crate::preview_cpu_readback::readback().wanted();
            let consumers = WindowsD3d11CompositionConsumers {
                preview: preview_wanted
                    .then_some(WindowsD3d11MediaRole::Preview)
                    .into_iter()
                    .collect(),
                primary: vec![plan.primary_role],
                auxiliary: plan
                    .auxiliary
                    .map(|_| vec![WindowsD3d11MediaRole::Stream])
                    .unwrap_or_default(),
            };
            let compose_started_at = Instant::now();
            let composition = match client.compose_scene(scene, sources, consumers) {
                Ok(composition) => composition,
                Err(error) if is_transient_pressure(&error) => {
                    // #3116: the session's frame accounting sees the interval
                    // this loop gave up.
                    crate::diagnostics::RECORDING_FRAME_ACCOUNTING
                        .record_compositor_skipped_interval();
                    update_snapshot(&snapshot, |current| {
                        current.pressure_skips = current.pressure_skips.saturating_add(1);
                        current.render_compose_stage_max_us =
                            current.render_compose_stage_max_us.max(
                                u64::try_from(compose_started_at.elapsed().as_micros())
                                    .unwrap_or(u64::MAX),
                            );
                    });
                    record_render_tick_overrun(&snapshot, frame_started_at, frame_interval);
                    pace_render_tick(next_tick_due);
                    continue;
                }
                Err(error) => {
                    attribute_adapter_mismatch(&snapshot, &error);
                    attribute_device_loss(&snapshot, &error);
                    finish_with_error(
                        &snapshot,
                        &mut startup_tx,
                        format!("D3D11 composition stopped: {error}"),
                    );
                    break;
                }
            };
            let compose_stage_us =
                u64::try_from(compose_started_at.elapsed().as_micros()).unwrap_or(u64::MAX);
            if composition.diagnostics.production_readback_frames != 0 {
                finish_with_error(
                    &snapshot,
                    &mut startup_tx,
                    "D3D11 compositor reported a forbidden production GPU readback".to_string(),
                );
                break;
            }
            if !resuming
                && startup_tx.is_some()
                && plan.camera_required
                && composition.diagnostics.camera_upload_frames == 0
            {
                // Which side was missing: no committed snapshot, or one with or
                // without a live camera source.
                let committed_camera = match committed.as_ref() {
                    None => "no committed scene",
                    Some(committed) if committed.camera.is_some() => {
                        "a live camera source was committed"
                    }
                    Some(_) => "no live camera source was committed",
                };
                finish_with_error(
                    &snapshot,
                    &mut startup_tx,
                    format!(
                        "D3D11 screen-camera composition did not report its measured camera upload ({committed_camera})"
                    ),
                );
                break;
            }
            let camera_upload_frames = composition.diagnostics.camera_upload_frames;
            if preview_wanted
                && let Some(ticket) = clone_ticket_for_role(
                    &composition.textures,
                    WindowsD3d11MediaRole::Preview,
                    WindowsD3d11ComposedTextureKind::PreviewBgra,
                    WindowsD3d11TextureFormat::Bgra8Unorm,
                )
            {
                let source_live = committed.as_ref().map_or_else(
                    || {
                        retained_capture_ticket.is_some()
                            && (!plan.camera_required || main_camera.is_some())
                    },
                    |current| {
                        super::windows_scene_sources_live(
                            current.render_edit.scenes(),
                            main_camera.is_some(),
                            retained_capture_ticket.is_some() || capture_frame.is_some(),
                            current
                                .takeover_active
                                .then_some(current.takeover.is_some()),
                        )
                    },
                );
                let scene_revision = committed.as_ref().map(|current| current.edit.revision());
                match client.offer_preview(
                    ticket,
                    configured_preview_generation,
                    source_live,
                    scene_revision,
                ) {
                    Ok(offer) => {
                        update_snapshot(&snapshot, |current| {
                            current.preview_offered_sequence = Some(offer.sequence);
                        });
                    }
                    Err(_) => {
                        update_snapshot(&snapshot, |current| {
                            current.preview_offer_failures =
                                current.preview_offer_failures.saturating_add(1);
                        });
                    }
                }
            }
            let publish_started_at = Instant::now();
            let published = publish_composition(
                composition.textures,
                plan.primary_role,
                &preview_store,
                &primary_store,
                auxiliary_store.as_ref(),
            );
            let publish_stage_us =
                u64::try_from(publish_started_at.elapsed().as_micros()).unwrap_or(u64::MAX);
            let (preview_sequence, primary_sequence, auxiliary_sequence) = match published {
                Ok(published) => published,
                Err(error) => {
                    finish_with_error(&snapshot, &mut startup_tx, error);
                    break;
                }
            };
            published_source_frame = cfr.source_frame();
            if let Some(committed) = committed.as_ref().filter(|_| !committed_is_startup) {
                live_sources.observe(
                    committed,
                    main_camera.is_some(),
                    retained_capture_ticket.is_some() || capture_frame.is_some(),
                    plan.auxiliary.is_none() || auxiliary_sequence.is_some(),
                );
            }
            // #3116: this loop is the session's compositor on the D3D11 path,
            // so it feeds the frame accounting the CPU compositor feeds.
            crate::diagnostics::RECORDING_FRAME_ACCOUNTING.record_compositor_tick(0);
            update_snapshot(&snapshot, |current| {
                current.composed_frames = current.composed_frames.saturating_add(1);
                let capture_faulted =
                    current.capture_source_error.is_some() || current.capture_cleanup_pending;
                let held = tick_held_screen_frame(&tick, capture_faulted);
                if held {
                    current.repeated_capture_frames =
                        current.repeated_capture_frames.saturating_add(1);
                }
                screen_hold_streak.observe(held);
                current.camera_upload_frames = camera_upload_frames;
                current.preview_sequence = preview_sequence;
                current.primary_sequence = Some(primary_sequence);
                current.auxiliary_sequence = auxiliary_sequence;
                current.render_ticks = current.render_ticks.saturating_add(1);
                current.render_compose_stage_max_us =
                    current.render_compose_stage_max_us.max(compose_stage_us);
                current.render_publish_stage_max_us =
                    current.render_publish_stage_max_us.max(publish_stage_us);
            });
            if let Some(sender) = startup_tx.take() {
                let _ = sender.send(Ok(WindowsD3d11StartupEvidence {
                    capture_started: !resuming,
                    resumed_committed_sources: resuming,
                    preview_ticket: preview_sequence.is_some(),
                    primary_ticket: true,
                    auxiliary_ticket: plan.auxiliary.is_none() || auxiliary_sequence.is_some(),
                    // The media-thread encoder attachment command augments
                    // these before the production claim gate is evaluated.
                    primary_encoder_attached: true,
                    auxiliary_encoder_attached: true,
                }));
            }
            record_render_tick_overrun(&snapshot, frame_started_at, frame_interval);
            pace_render_tick(next_tick_due);
        }
        let _ = client.stop_capture();
        update_snapshot(&snapshot, |current| current.stopped = true);
        if let Some(sender) = startup_tx {
            let _ = sender.send(Err(
                "D3D11 session pump stopped before first-frame readiness".to_string(),
            ));
        }
    }

    fn overlay_upload_source(
        frame: &WindowsD3d11OverlayFrame,
    ) -> Result<WindowsD3d11CompositionSource, String> {
        let row_pitch = frame.overlay.width.checked_mul(4).ok_or_else(|| {
            format!(
                "D3D11 overlay revision {} has an overflowing row pitch",
                frame.overlay.revision
            )
        })?;
        let dimensions =
            WindowsD3d11OutputDimensions::new(frame.overlay.width, frame.overlay.height)
                .map_err(|error| error.to_string())?;
        Ok(WindowsD3d11CompositionSource::BgraUpload {
            source_id: frame.source_id,
            pixels: Arc::clone(&frame.overlay.bgra).into(),
            dimensions,
            row_pitch,
            pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
            content_revision: frame.overlay.revision,
            immutable: true,
        })
    }

    fn sprite_upload_source(
        frame: &WindowsD3d11SpriteFrame,
    ) -> Result<WindowsD3d11CompositionSource, String> {
        let atlas = &frame.layer.atlas;
        let row_pitch = atlas.width.checked_mul(4).ok_or_else(|| {
            format!(
                "D3D11 Buddy sprite revision {} has an overflowing row pitch",
                atlas.revision
            )
        })?;
        Ok(WindowsD3d11CompositionSource::BgraUpload {
            source_id: frame.source_id,
            pixels: Arc::clone(&atlas.bgra).into(),
            dimensions: WindowsD3d11OutputDimensions::new(atlas.width, atlas.height)
                .map_err(|error| error.to_string())?,
            row_pitch,
            pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
            content_revision: atlas.revision,
            immutable: true,
        })
    }

    /// A banner's prepared bitmap (plan 186 S4): immutable, keyed by the
    /// prepare's revision, so it uploads once per prepare and never per tick.
    fn banner_upload_source(
        frame: &WindowsD3d11BannerFrame,
    ) -> Result<WindowsD3d11CompositionSource, String> {
        let bitmap = &frame.draw.bitmap;
        let row_pitch = bitmap.width.checked_mul(4).ok_or_else(|| {
            format!(
                "D3D11 banner revision {} has an overflowing row pitch",
                bitmap.revision
            )
        })?;
        Ok(WindowsD3d11CompositionSource::BgraUpload {
            source_id: frame.source_id,
            pixels: Arc::clone(&bitmap.bgra).into(),
            dimensions: WindowsD3d11OutputDimensions::new(bitmap.width, bitmap.height)
                .map_err(|error| error.to_string())?,
            row_pitch,
            pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
            content_revision: bitmap.revision,
            immutable: true,
        })
    }

    fn pace_render_tick(due: Instant) {
        let remaining = due.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            thread::sleep(remaining);
        }
    }

    /// Overshoot of one render tick beyond its frame interval, in micros.
    pub(crate) fn tick_overrun_micros(total: Duration, interval: Duration) -> Option<u64> {
        total
            .checked_sub(interval)
            .filter(|overrun| !overrun.is_zero())
            .map(|overrun| u64::try_from(overrun.as_micros()).unwrap_or(u64::MAX))
    }

    fn record_render_tick_overrun(
        snapshot: &Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        started_at: Instant,
        frame_interval: Duration,
    ) {
        let Some(overrun_us) = tick_overrun_micros(started_at.elapsed(), frame_interval) else {
            return;
        };
        update_snapshot(snapshot, |current| {
            current.render_tick_overruns = current.render_tick_overruns.saturating_add(1);
            current.render_tick_lag_max_us = current.render_tick_lag_max_us.max(overrun_us);
        });
    }

    pub(super) fn is_transient_pressure(error: &WindowsD3d11Error) -> bool {
        matches!(
            error.code,
            WindowsD3d11ErrorCode::TexturePoolExhausted | WindowsD3d11ErrorCode::CommandQueueFull
        )
    }

    fn attribute_adapter_mismatch(
        snapshot: &Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        error: &WindowsD3d11Error,
    ) {
        if error.code == WindowsD3d11ErrorCode::AdapterMismatch {
            update_snapshot(snapshot, |current| {
                current.adapter_mismatches = current.adapter_mismatches.saturating_add(1);
            });
        }
    }

    fn attribute_device_loss(
        snapshot: &Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        error: &WindowsD3d11Error,
    ) {
        if error.code == WindowsD3d11ErrorCode::DeviceLost {
            update_snapshot(snapshot, |current| current.device_lost = true);
        }
    }

    fn finish_with_error(
        snapshot: &Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        startup_tx: &mut Option<mpsc::SyncSender<Result<WindowsD3d11StartupEvidence, String>>>,
        error: String,
    ) {
        update_snapshot(snapshot, |current| {
            current.terminal_error.get_or_insert_with(|| error.clone());
        });
        if let Some(sender) = startup_tx.take() {
            let _ = sender.send(Err(error));
        }
    }

    fn update_snapshot(
        snapshot: &Arc<StdMutex<WindowsD3d11SessionPumpSnapshot>>,
        update: impl FnOnce(&mut WindowsD3d11SessionPumpSnapshot),
    ) {
        update(
            &mut snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
    }

    /// Plan 190 S4: the live background the primary leg draws this tick,
    /// when its scene shows one.
    fn primary_live_background(
        committed: &WindowsLiveSnapshot,
    ) -> Option<&crate::live_background::LiveBackgroundFrameInput> {
        let input = committed.live_background.as_ref()?;
        let (scene, _) = committed.render_edit.legs().next()?;
        scene.background.as_ref()?.live.as_ref()?;
        Some(input)
    }

    /// Issue #3117: the performance check's D3D11 rung draws one layer, the
    /// benchmark noise where the captured screen would be, with nothing of
    /// the user's scene, camera or overlays.
    pub(super) fn benchmark_scene_plan(
        plan: &WindowsD3d11SessionPlan,
        adapter_luid: DxgiAdapterLuid,
        sequence: u64,
        generation: u64,
        capture_dimensions: (u32, u32),
    ) -> Result<crate::windows_d3d11_compositor::WindowsD3d11ScenePlan, String> {
        build_scene_plan(
            plan,
            adapter_luid,
            sequence,
            generation,
            &[],
            None,
            &[],
            &[],
            &[],
            None,
            Some(capture_dimensions),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_scene_plan(
        plan: &WindowsD3d11SessionPlan,
        adapter_luid: DxgiAdapterLuid,
        sequence: u64,
        generation: u64,
        cameras: &[CameraPicture],
        camera_layout: Option<&LayoutSettings>,
        overlays: &[WindowsD3d11OverlayFrame],
        sprites: &[WindowsD3d11SpriteFrame],
        banners: &[WindowsD3d11BannerFrame],
        committed: Option<&WindowsLiveSnapshot>,
        capture_dimensions: Option<(u32, u32)>,
    ) -> Result<crate::windows_d3d11_compositor::WindowsD3d11ScenePlan, String> {
        let dimensions = WindowsD3d11OutputDimensions::new(plan.primary.width, plan.primary.height)
            .map_err(|error| error.to_string())?;
        let mut encoded_outputs = vec![WindowsD3d11EncodedOutputPlan {
            role: WindowsD3d11EncodedOutputRole::Primary,
            dimensions,
        }];
        if let Some(auxiliary) = plan.auxiliary {
            encoded_outputs.push(WindowsD3d11EncodedOutputPlan {
                role: WindowsD3d11EncodedOutputRole::Auxiliary,
                dimensions: WindowsD3d11OutputDimensions::nv12(auxiliary.width, auxiliary.height)
                    .map_err(|error| error.to_string())?,
            });
        }
        let display_fit = camera_layout
            .map(|layout| scene_source_fit(&SceneSourceKind::Screen, layout))
            .map(windows_scene_fit)
            .unwrap_or(WindowsD3d11SceneFit::Cover);
        let mut layers = vec![WindowsD3d11SceneLayerInput {
            source_id: CAPTURE_SOURCE_ID,
            source_kind: WindowsD3d11SceneSourceKind::Display,
            source_dimensions: WindowsD3d11OutputDimensions::new(
                plan.source_width,
                plan.source_height,
            )
            .map_err(|error| error.to_string())?,
            transform: WindowsD3d11NormalizedTransform::full_canvas(),
            crop: WindowsD3d11Crop::none(),
            fit: display_fit,
            pan: [0.0; 2],
            mirror_x: false,
            mask: WindowsD3d11SceneMask::None,
            effects: WindowsD3d11LayerEffects::default(),
            z_index: 0,
            output_targets: WindowsD3d11SceneOutputTargets::ALL,
        }];
        if let (Some(camera), Some(layout)) = (main_picture(cameras), camera_layout) {
            let (camera_width, camera_height) = camera.dimensions;
            let transform = resolved_camera_transform(layout, dimensions.width, dimensions.height);
            let crop = scene_crop_from_transform(&transform);
            let chroma_key =
                camera_chroma_key(layout).map(|key| WindowsD3d11ChromaKey::from_spec(&key));
            layers.push(WindowsD3d11SceneLayerInput {
                source_id: camera.upload_id,
                source_kind: WindowsD3d11SceneSourceKind::CameraUpload,
                source_dimensions: WindowsD3d11OutputDimensions::new(camera_width, camera_height)
                    .map_err(|error| error.to_string())?,
                transform: WindowsD3d11NormalizedTransform {
                    x: transform.x as f32,
                    y: transform.y as f32,
                    width: transform.width as f32,
                    height: transform.height as f32,
                },
                crop: WindowsD3d11Crop {
                    left: crop.left as f32,
                    top: crop.top as f32,
                    right: crop.right as f32,
                    bottom: crop.bottom as f32,
                },
                fit: windows_scene_fit(scene_source_fit(&SceneSourceKind::Camera, layout)),
                pan: windows_cover_pan(&SceneSourceKind::Camera, layout),
                mirror_x: layout.camera_mirror,
                mask: windows_scene_mask(camera_mask(layout)),
                effects: WindowsD3d11LayerEffects {
                    brightness: layout.camera_look.brightness as f32,
                    contrast: layout.camera_look.contrast as f32,
                    saturation: layout.camera_look.saturation as f32,
                    chroma_key,
                    ..Default::default()
                },
                z_index: 1,
                output_targets: WindowsD3d11SceneOutputTargets::ALL,
            });
        }
        if let Some(committed) = committed {
            layers.clear();
            let legs = committed.render_edit.legs().collect::<Vec<_>>();
            for (index, (scene, layout)) in legs.iter().enumerate() {
                let targets = if legs.len() == 1 {
                    WindowsD3d11SceneOutputTargets::ALL
                } else if index == 0 {
                    WindowsD3d11SceneOutputTargets::PRIMARY
                        .union(WindowsD3d11SceneOutputTargets::PREVIEW)
                } else {
                    WindowsD3d11SceneOutputTargets::AUXILIARY
                };
                // A takeover covers the whole frame, edge to edge, and hides
                // the scene: no background and no source under it (owner fix
                // list 2026-12-17, item 14; the compositor's
                // `takeover_rect_pixels` is the same rule).
                if committed.takeover_active {
                    if let Some(image) = committed.takeover.as_ref() {
                        layers.push(super::windows_d3d11_takeover_layer(
                            (image.width, image.height),
                            targets,
                        )?);
                    }
                    continue;
                }
                // Plan 190 S4: the primary leg's live background is a frame
                // at its Full internal size; every other background is its
                // prepared picture.
                let live_size = (index == 0)
                    .then(|| primary_live_background(committed))
                    .flatten()
                    .map(|input| {
                        crate::live_background::internal_size(
                            input.spec.id,
                            (dimensions.width, dimensions.height),
                            crate::live_background::GuardLevel::Full,
                        )
                    });
                let background_size = live_size.or_else(|| {
                    committed
                        .backgrounds
                        .get(index)
                        .and_then(Option::as_ref)
                        .map(|image| (image.width, image.height))
                });
                if let (Some((width, height)), Some(background)) =
                    (background_size, scene.background.as_ref())
                {
                    let crop = crate::scene_geometry::background_zoom_crop(Some(background));
                    layers.push(WindowsD3d11SceneLayerInput {
                        source_id: 30 + index as u64,
                        source_kind: WindowsD3d11SceneSourceKind::BackgroundImage,
                        source_dimensions: WindowsD3d11OutputDimensions::new(width, height)
                            .map_err(|error| error.to_string())?,
                        transform: WindowsD3d11NormalizedTransform::full_canvas(),
                        crop: WindowsD3d11Crop {
                            left: crop.left as f32,
                            top: crop.top as f32,
                            right: crop.right as f32,
                            bottom: crop.bottom as f32,
                        },
                        fit: if matches!(background.fit, crate::protocol::BackgroundFit::Fit) {
                            WindowsD3d11SceneFit::Contain
                        } else {
                            WindowsD3d11SceneFit::Cover
                        },
                        pan: [0.0; 2],
                        mirror_x: false,
                        mask: WindowsD3d11SceneMask::None,
                        effects: WindowsD3d11LayerEffects::default(),
                        z_index: -1,
                        output_targets: targets,
                    });
                }
                let stage_margin = if background_size.is_some() {
                    crate::scene_geometry::background_stage_margin(scene.background.as_ref())
                } else {
                    0.0
                };
                for (order, source) in scene
                    .sources
                    .iter()
                    .enumerate()
                    .filter(|(_, source)| source.visible && source.device_id.is_some())
                {
                    let transform = crate::scene_geometry::scene_source_render_transform(
                        &source.transform,
                        &source.kind,
                        // One rule for every path (plan 235 D9 a): the camera
                        // of an unkeyed camera-only scene sits on the stage.
                        crate::scene_geometry::BackgroundStage::for_scene(
                            scene,
                            layout,
                            stage_margin,
                        ),
                    );
                    let (id, kind, size) = match source.kind {
                        SceneSourceKind::Camera => {
                            let Some(camera) = picture_for(cameras, source) else {
                                let mask = camera_mask(&crate::scene_geometry::camera_box_layout(
                                    layout, source,
                                ));
                                layers.push(black_camera_box(
                                    &transform,
                                    mask,
                                    dimensions,
                                    order as i32,
                                    targets,
                                ));
                                continue;
                            };
                            (
                                camera.upload_id,
                                WindowsD3d11SceneSourceKind::CameraUpload,
                                Some(camera.dimensions),
                            )
                        }
                        SceneSourceKind::Screen | SceneSourceKind::Window => (
                            CAPTURE_SOURCE_ID,
                            WindowsD3d11SceneSourceKind::Display,
                            capture_dimensions,
                        ),
                        SceneSourceKind::TestPattern => continue,
                    };
                    let Some((width, height)) = size else {
                        continue;
                    };
                    // Plan 279 M11: here, because the close-up needs the canvas
                    // the planner fits every layer to.
                    let transform = crate::compositor::main_camera_close_up(
                        source,
                        &transform,
                        layout,
                        (width, height),
                        (plan.primary.width, plan.primary.height),
                    )
                    .unwrap_or(transform);
                    let crop = scene_crop_from_transform(&transform);
                    let is_camera = source.kind == SceneSourceKind::Camera;
                    // Each camera's own options (plan 279 M5).
                    let box_layout = crate::scene_geometry::camera_box_layout(layout, source);
                    let layout = box_layout.as_ref();
                    layers.push(WindowsD3d11SceneLayerInput {
                        source_id: id,
                        source_kind: kind,
                        source_dimensions: WindowsD3d11OutputDimensions::new(width, height)
                            .map_err(|error| error.to_string())?,
                        transform: WindowsD3d11NormalizedTransform {
                            x: transform.x as f32,
                            y: transform.y as f32,
                            width: transform.width as f32,
                            height: transform.height as f32,
                        },
                        crop: WindowsD3d11Crop {
                            left: crop.left as f32,
                            top: crop.top as f32,
                            right: crop.right as f32,
                            bottom: crop.bottom as f32,
                        },
                        fit: windows_scene_fit(scene_source_fit(&source.kind, layout)),
                        pan: windows_cover_pan(&source.kind, layout),
                        mirror_x: is_camera && layout.camera_mirror,
                        mask: if is_camera {
                            windows_scene_mask(camera_mask(layout))
                        } else {
                            WindowsD3d11SceneMask::None
                        },
                        effects: WindowsD3d11LayerEffects {
                            brightness: if is_camera {
                                layout.camera_look.brightness as f32
                            } else {
                                0.0
                            },
                            contrast: if is_camera {
                                layout.camera_look.contrast as f32
                            } else {
                                1.0
                            },
                            saturation: if is_camera {
                                layout.camera_look.saturation as f32
                            } else {
                                1.0
                            },
                            chroma_key: is_camera
                                .then(|| camera_chroma_key(layout))
                                .flatten()
                                .map(|key| WindowsD3d11ChromaKey::from_spec(&key)),
                            ..Default::default()
                        },
                        z_index: order as i32,
                        output_targets: targets,
                    });
                }
            }
        } else if capture_dimensions.is_none() {
            layers.retain(|layer| layer.source_id != CAPTURE_SOURCE_ID);
        }
        for sprite in sprites {
            layers.push(super::windows_d3d11_buddy_sprite_layer(
                sprite.source_id,
                &sprite.layer,
                (
                    sprite.output_dimensions.width,
                    sprite.output_dimensions.height,
                ),
                sprite.output_targets,
                sprite.z_index,
            )?);
        }
        // Plan 186 S4: each banner at the shared oracle's pixels, opacity
        // baked into its bitmap and the fade as the layer's opacity.
        for banner in banners {
            let output = (
                banner.output_dimensions.width,
                banner.output_dimensions.height,
            );
            let bitmap = &banner.draw.bitmap;
            layers.push(WindowsD3d11SceneLayerInput {
                source_id: banner.source_id,
                source_kind: WindowsD3d11SceneSourceKind::Image,
                source_dimensions: WindowsD3d11OutputDimensions::new(bitmap.width, bitmap.height)
                    .map_err(|error| error.to_string())?,
                transform: super::windows_d3d11_banner_layer_transform(
                    banner.draw.draw_rect(output.0, output.1),
                    output,
                ),
                crop: WindowsD3d11Crop::none(),
                fit: WindowsD3d11SceneFit::Contain,
                pan: [0.0; 2],
                mirror_x: false,
                mask: WindowsD3d11SceneMask::None,
                effects: WindowsD3d11LayerEffects {
                    opacity: banner.draw.opacity.clamp(0.0, 1.0),
                    ..Default::default()
                },
                z_index: banner.z_index,
                output_targets: banner.output_targets,
            });
        }
        for overlay in overlays {
            let (transform, crop) = match overlay.bubble_anchor {
                Some(anchor) => super::windows_d3d11_bubble_layer_geometry(
                    (overlay.overlay.width, overlay.overlay.height),
                    (
                        overlay.output_dimensions.width,
                        overlay.output_dimensions.height,
                    ),
                    anchor,
                ),
                None => super::windows_d3d11_overlay_layer_geometry(
                    (overlay.overlay.width, overlay.overlay.height),
                    (
                        overlay.output_dimensions.width,
                        overlay.output_dimensions.height,
                    ),
                    overlay.overlay.blit_rect(
                        overlay.output_dimensions.width,
                        overlay.output_dimensions.height,
                    ),
                    overlay.safe_inset,
                ),
            };
            layers.push(WindowsD3d11SceneLayerInput {
                source_id: overlay.source_id,
                source_kind: overlay.source_kind,
                source_dimensions: WindowsD3d11OutputDimensions::new(
                    overlay.overlay.width,
                    overlay.overlay.height,
                )
                .map_err(|error| error.to_string())?,
                transform,
                crop,
                fit: WindowsD3d11SceneFit::Contain,
                pan: [0.0; 2],
                mirror_x: false,
                mask: WindowsD3d11SceneMask::None,
                effects: WindowsD3d11LayerEffects::default(),
                z_index: overlay.z_index,
                output_targets: overlay.output_targets,
            });
        }
        build_windows_d3d11_scene_plan(WindowsD3d11ScenePlanRequest {
            adapter_luid,
            generation,
            sequence,
            orientation: if dimensions.width >= dimensions.height {
                WindowsD3d11CanvasOrientation::Horizontal
            } else {
                WindowsD3d11CanvasOrientation::Vertical
            },
            canvas_dimensions: dimensions,
            layers,
            encoded_outputs,
        })
        .map_err(|error| error.to_string())
    }

    const fn windows_scene_fit(fit: SceneFit) -> WindowsD3d11SceneFit {
        match fit {
            SceneFit::Contain => WindowsD3d11SceneFit::Contain,
            SceneFit::Cover => WindowsD3d11SceneFit::Cover,
        }
    }

    fn windows_cover_pan(kind: &SceneSourceKind, layout: &LayoutSettings) -> [f32; 2] {
        let (x, y) = crate::compositor::source_cover_pan(kind, layout);
        [x as f32, y as f32]
    }

    /// The box of a camera without a picture (unplugged, or opening): black in
    /// its own shape, as on every other path, so nothing under it shows.
    fn black_camera_box(
        transform: &crate::protocol::SceneTransform,
        mask: SceneMask,
        canvas: WindowsD3d11OutputDimensions,
        z_index: i32,
        output_targets: WindowsD3d11SceneOutputTargets,
    ) -> WindowsD3d11SceneLayerInput {
        WindowsD3d11SceneLayerInput {
            source_id: BLACK_CAMERA_BOX_SOURCE_ID,
            source_kind: WindowsD3d11SceneSourceKind::SolidColor([0, 0, 0, 255]),
            source_dimensions: canvas,
            transform: WindowsD3d11NormalizedTransform {
                x: transform.x as f32,
                y: transform.y as f32,
                width: transform.width as f32,
                height: transform.height as f32,
            },
            crop: WindowsD3d11Crop::none(),
            fit: WindowsD3d11SceneFit::Cover,
            pan: [0.0; 2],
            mirror_x: false,
            mask: windows_scene_mask(mask),
            effects: WindowsD3d11LayerEffects::default(),
            z_index,
            output_targets,
        }
    }

    const fn windows_scene_mask(mask: SceneMask) -> WindowsD3d11SceneMask {
        match mask {
            SceneMask::None => WindowsD3d11SceneMask::None,
            SceneMask::Circle => WindowsD3d11SceneMask::Circle,
            SceneMask::Rounded { radius_pct } => WindowsD3d11SceneMask::Rounded { radius_pct },
        }
    }

    #[cfg(test)]
    #[test]
    fn windows_live_scene_mapping_keeps_slots_auxiliary_geometry_and_takeover() {
        use crate::protocol::{SceneSource, SceneTransform, SourceSelection};
        let transform = SceneTransform {
            x: 0.2,
            y: 0.1,
            width: 0.4,
            height: 0.6,
            crop_left: 0.1,
            crop_top: 0.05,
            crop_right: 0.15,
            crop_bottom: 0.1,
        };
        let mut scene = crate::scene::default_scene();
        scene.sources.push(SceneSource {
            id: "camera-slot".into(),
            name: "Camera".into(),
            kind: SceneSourceKind::Camera,
            device_id: None,
            transform: transform.clone(),
            default_transform: transform,
            visible: true,
            locked: true,
        });
        let mut layout = crate::protocol::default_layout_settings();
        layout.camera_fit = crate::protocol::CameraFit::Fill;
        let confirmed = SourceSelection {
            cameras: Vec::new(),
            screen_id: None,
            window_id: None,
            camera_id: None,
            microphone_id: None,
            test_pattern: false,
        };
        let edit = crate::compositor::CompositorSourceEdit::test_from_scenes(
            scene.clone(),
            Some(scene),
            layout.clone(),
            confirmed.clone(),
        );
        let mut current = WindowsLiveSnapshot {
            render_edit: edit.clone(),
            edit,
            camera: None,
            capture: None,
            confirmed,
            source_revision: 1,
            takeover: None,
            takeover_active: false,
            backgrounds: vec![None, None],
            banners: Arc::new(crate::banners::BannerSet::default()),
            live_background: None,
            live_background_budget_notice: false,
            point: None,
            blind_spots_paused: false,
        };
        let primary = super::WindowsD3d11VideoPlan {
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 4500,
        };
        let plan = WindowsD3d11SessionPlan {
            screen_id: "screen:dxgi:00000000000003f1:2".into(),
            source_width: 1920,
            source_height: 1080,
            primary,
            auxiliary: Some(primary),
            camera_required: false,
            preview_required_at_startup: false,
            primary_role: WindowsD3d11MediaRole::Record,
            roles: [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Stream]
                .into_iter()
                .collect(),
        };
        let map = |current: &WindowsLiveSnapshot, camera: Option<(u32, u32)>| {
            let cameras: Vec<_> = camera
                .map(|dimensions| CameraPicture {
                    upload_id: crate::windows_d3d11_cameras::MAIN_CAMERA_UPLOAD_ID,
                    camera_id: Some("camera:B".into()),
                    dimensions,
                })
                .into_iter()
                .collect();
            build_scene_plan(
                &plan,
                crate::windows_d3d11_device::DxgiAdapterLuid::from_u64(0x3f1),
                9,
                4,
                &cameras,
                Some(&layout),
                &[],
                &[],
                &[],
                Some(current),
                None,
            )
            .unwrap()
        };
        assert!(
            map(&current, None).layers.is_empty(),
            "None is black even with a retained slot"
        );
        let original = current.render_edit.clone();
        current.confirmed.camera_id = Some("camera:B".into());
        current.render_edit.patch(
            crate::live_source_switch::SourceKind::Camera,
            Some("camera:B"),
            &current.confirmed,
        );
        let applied = map(&current, Some((640, 480)));
        assert_eq!(applied.layers.len(), 2);
        assert_eq!((applied.generation, applied.sequence), (4, 9));
        assert_eq!(applied.encoded_outputs.len(), 2);
        assert_eq!(
            applied.layers[0].destination_normalized,
            [0.2, 0.1, 0.4, 0.6]
        );
        assert_ne!(
            applied.layers[0].source_uv,
            [0.0, 0.0, 1.0, 1.0],
            "slot crop remains in the actual GPU plan"
        );
        assert!(applied.layers[0].applies_to(
            crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTarget::Encoded(
                WindowsD3d11EncodedOutputRole::Primary
            )
        ));
        assert!(!applied.layers[0].applies_to(
            crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTarget::Encoded(
                WindowsD3d11EncodedOutputRole::Auxiliary
            )
        ));
        assert!(applied.layers[1].applies_to(
            crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTarget::Encoded(
                WindowsD3d11EncodedOutputRole::Auxiliary
            )
        ));
        current.confirmed.camera_id = None;
        current.render_edit.patch(
            crate::live_source_switch::SourceKind::Camera,
            None,
            &current.confirmed,
        );
        assert!(current.render_edit == original);
        assert!(
            map(&current, Some((640, 480))).layers.is_empty(),
            "stale available camera bytes cannot fill None"
        );
        current.takeover_active = true;
        current.takeover = Some(crate::compositor::WindowsSceneImage {
            pixels: Arc::new(vec![255; 16]),
            width: 2,
            height: 2,
            revision: 1,
        });
        assert!(
            map(&current, Some((640, 480)))
                .layers
                .iter()
                .all(|layer| layer.source_id == 20)
        );
    }

    /// Plan 193 S3: a record-and-stream session composing one scene puts
    /// the primary leg's live background on every target, the AUXILIARY
    /// (stream) one included, at its Full internal size; with a vertical
    /// simulcast leg it stays off the auxiliary target (plan 190 D9).
    #[cfg(test)]
    #[test]
    fn windows_live_plan_draws_the_live_background_on_the_stream_target() {
        use crate::protocol::{
            EffectiveSceneBackground, LiveBackgroundId, LiveBackgroundMotion, LiveBackgroundSpec,
            SceneSource, SceneTransform, SourceSelection,
        };
        use crate::windows_d3d11_compositor::{
            WindowsD3d11SceneOutputTarget, WindowsD3d11SceneOutputTargets,
            WindowsD3d11SceneSourceKind,
        };
        let spec = LiveBackgroundSpec {
            id: LiveBackgroundId::Silk,
            look: "satin".to_string(),
            motion: LiveBackgroundMotion::Calm,
        };
        let background = EffectiveSceneBackground {
            asset_id: crate::live_background::poster_asset_id(spec.id, &spec.look),
            managed_asset_path: String::new(),
            fit: crate::protocol::BackgroundFit::Fill,
            scale: 100.0,
            offset_x: 0.0,
            offset_y: 0.0,
            blur_px: 0.0,
            dim_percent: 0.0,
            saturation_percent: 100.0,
            vignette_percent: 0.0,
            visibility_percent: 20.0,
            live: Some(spec.clone()),
        };
        let mut scene = crate::scene::default_scene();
        scene.background = Some(background.clone());
        let transform = SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        };
        scene.sources.push(SceneSource {
            id: "screen-slot".into(),
            name: "Screen".into(),
            kind: SceneSourceKind::Screen,
            device_id: Some("screen:dxgi:00000000000003f1:2".into()),
            transform: transform.clone(),
            default_transform: transform,
            visible: true,
            locked: true,
        });
        let layout = crate::protocol::default_layout_settings();
        let confirmed = SourceSelection {
            cameras: Vec::new(),
            screen_id: Some("screen:dxgi:00000000000003f1:2".into()),
            window_id: None,
            camera_id: None,
            microphone_id: None,
            test_pattern: false,
        };
        let now = std::time::Instant::now();
        let mut runtime = None;
        crate::live_background::runtime::sync(&mut runtime, Some(&spec), now);
        let live_background = runtime.unwrap().frame_input(
            &background,
            &Arc::default(),
            crate::live_background::LiveBackgroundTick::unmeasured(now),
        );
        let snapshot = |auxiliary: Option<crate::protocol::Scene>| {
            let edit = crate::compositor::CompositorSourceEdit::test_from_scenes(
                scene.clone(),
                auxiliary,
                layout.clone(),
                confirmed.clone(),
            );
            WindowsLiveSnapshot {
                render_edit: edit.clone(),
                edit,
                camera: None,
                capture: None,
                confirmed: confirmed.clone(),
                source_revision: 1,
                takeover: None,
                takeover_active: false,
                backgrounds: vec![None, None],
                banners: Arc::new(crate::banners::BannerSet::default()),
                live_background: Some(live_background.clone()),
                live_background_budget_notice: false,
                point: None,
                blind_spots_paused: false,
            }
        };
        let primary = super::WindowsD3d11VideoPlan {
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 4500,
        };
        let plan = WindowsD3d11SessionPlan {
            screen_id: "screen:dxgi:00000000000003f1:2".into(),
            source_width: 1920,
            source_height: 1080,
            primary,
            auxiliary: Some(primary),
            camera_required: false,
            preview_required_at_startup: false,
            primary_role: WindowsD3d11MediaRole::Record,
            roles: [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Stream]
                .into_iter()
                .collect(),
        };
        let map = |current: &WindowsLiveSnapshot| {
            build_scene_plan(
                &plan,
                crate::windows_d3d11_device::DxgiAdapterLuid::from_u64(0x3f1),
                9,
                4,
                &[],
                Some(&layout),
                &[],
                &[],
                &[],
                Some(current),
                Some((1920, 1080)),
            )
            .unwrap()
        };
        let auxiliary =
            WindowsD3d11SceneOutputTarget::Encoded(WindowsD3d11EncodedOutputRole::Auxiliary);
        let primary_target =
            WindowsD3d11SceneOutputTarget::Encoded(WindowsD3d11EncodedOutputRole::Primary);

        // One scene, two outputs: the live layer and the screen are on ALL.
        let one_leg = map(&snapshot(None));
        assert_eq!(one_leg.encoded_outputs.len(), 2);
        let live = one_leg
            .layers
            .iter()
            .find(|layer| layer.source_id == 30)
            .expect("the live background layer");
        assert_eq!(
            live.source_kind,
            WindowsD3d11SceneSourceKind::BackgroundImage
        );
        assert_eq!(
            (live.source_dimensions.width, live.source_dimensions.height),
            crate::live_background::internal_size(
                spec.id,
                (1280, 720),
                crate::live_background::GuardLevel::Full
            ),
            "the frame at its Full internal size"
        );
        assert_eq!(live.output_targets, WindowsD3d11SceneOutputTargets::ALL);
        assert!(live.applies_to(auxiliary) && live.applies_to(primary_target));
        assert!(live.applies_to(WindowsD3d11SceneOutputTarget::Preview));
        let screen = one_leg
            .layers
            .iter()
            .find(|layer| layer.source_kind == WindowsD3d11SceneSourceKind::Display)
            .expect("the screen layer");
        assert!(screen.applies_to(auxiliary) && screen.applies_to(primary_target));

        // A vertical simulcast leg composes its own scene: the primary's live
        // layer stays off the auxiliary target, and the vertical leg has no
        // live layer of its own (its poster rides in `backgrounds[1]`).
        let two_legs = map(&snapshot(Some(scene.clone())));
        let live = two_legs
            .layers
            .iter()
            .find(|layer| layer.source_id == 30)
            .expect("the primary leg's live background layer");
        assert!(live.applies_to(primary_target) && !live.applies_to(auxiliary));
        assert!(two_legs.layers.iter().all(|layer| layer.source_id != 31));
    }

    /// Plan 164 S-C3: the Buddy rides its own per-target slot between the
    /// caption bar and the highlight card on both legs, and a session with no
    /// auxiliary leg refuses an auxiliary Buddy like it refuses auxiliary
    /// captions. Mirrored from the CPU/Metal order by reading; this is the
    /// Windows CI gate for it.
    #[cfg(test)]
    #[test]
    fn windows_buddy_legs_of_one_tick_share_the_animator_step() {
        // Plan 168 S-C4: the pump asks both legs at one clock; asking again
        // at that clock draws the same, the next tick moves on.
        let video = super::WindowsD3d11VideoPlan {
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 4500,
        };
        let plan = WindowsD3d11SessionPlan {
            screen_id: "screen:dxgi:00000000000003f1:2".into(),
            source_width: 1920,
            source_height: 1080,
            primary: video,
            auxiliary: Some(video),
            camera_required: false,
            preview_required_at_startup: false,
            primary_role: WindowsD3d11MediaRole::Record,
            roles: [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Stream]
                .into_iter()
                .collect(),
        };
        let input = WindowsD3d11OverlayInput {
            captions: crate::captions::new_caption_overlay_slots(),
            highlight: crate::captions::new_caption_overlay_slot(),
            chat: crate::captions::new_caption_overlay_slot(),
            buddy: crate::captions::new_caption_overlay_slots(),
            buddy_sprite: crate::buddy_sprite::BuddySpriteSlot::new(
                &crate::cohost::CohostPersona::default(),
                crate::overlay_layout::OverlayLayout::default().buddy,
                None,
            ),
            caption_on_primary: false,
            caption_on_auxiliary: false,
            highlight_on_primary: false,
            highlight_on_auxiliary: false,
            chat_on_primary: false,
            chat_on_auxiliary: false,
            buddy_on_primary: true,
            buddy_on_auxiliary: true,
            highlight_in_program: false,
            chat_in_program: false,
            buddy_in_program: true,
            banner_shape: crate::overlay_layout::OverlaySessionShape {
                record_enabled: true,
                stream_enabled: true,
                aux_leg: crate::overlay_layout::OverlayAuxLeg::Stream,
            },
            program_shape: Some(crate::overlay_layout::OverlaySessionShape {
                record_enabled: true,
                stream_enabled: true,
                aux_leg: crate::overlay_layout::OverlayAuxLeg::Stream,
            }),
            banner_prepare: crate::banner_prepare::BannerPrepareService::new(),
            html_overlays: crate::html_overlay::HtmlOverlayService::default(),
        };
        input
            .buddy_sprite
            .set_source(Box::new(crate::buddy_animator::BuddyAnimatorSource::new(
                crate::buddy_animator::BuddyAnimatorSettings::default(),
                7,
            )));
        for leg in crate::buddy_sprite::BuddySpriteLeg::ALL {
            input.buddy_sprite.install_atlas_for_test(
                leg,
                (1280, 720),
                crate::buddy_animator::tests::alive(),
            );
        }
        let draws = |clock: f64| {
            current_buddy_legs(&plan, &input, clock)
                .map(|leg| leg.and_then(|leg| leg.sprite).map(|sprite| sprite.draw))
        };
        let mut previous = None;
        for sequence in 1..=90_u64 {
            if sequence == 10 {
                input
                    .buddy_sprite
                    .notify(crate::buddy_animator::BuddyAnimatorEvent::React {
                        reaction: "surprised".to_string(),
                    });
            }
            let clock = super::windows_d3d11_buddy_clock_seconds(sequence, 30);
            let first = draws(clock);
            assert!(first.iter().all(Option::is_some), "tick {sequence}");
            assert_eq!(draws(clock), first, "tick {sequence} asked twice");
            if (11..20).contains(&sequence) {
                assert_ne!(
                    Some(first),
                    previous,
                    "tick {sequence} moves with the reaction"
                );
            }
            previous = Some(first);
        }
    }

    #[cfg(test)]
    #[test]
    fn windows_overlay_frames_stack_the_buddy_between_captions_and_the_card() {
        use crate::captions::CaptionOverlayPosition;
        use crate::overlay_layout::OverlayRect;
        let video = super::WindowsD3d11VideoPlan {
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 4500,
        };
        let mut plan = WindowsD3d11SessionPlan {
            screen_id: "screen:dxgi:00000000000003f1:2".into(),
            source_width: 1920,
            source_height: 1080,
            primary: video,
            auxiliary: Some(video),
            camera_required: false,
            preview_required_at_startup: false,
            primary_role: WindowsD3d11MediaRole::Record,
            roles: [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Stream]
                .into_iter()
                .collect(),
        };
        let png = {
            use base64::Engine as _;
            let mut bytes = Vec::new();
            image::RgbaImage::from_pixel(200, 100, image::Rgba([0, 255, 0, 255]))
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
            base64::engine::general_purpose::STANDARD.encode(bytes)
        };
        let input = WindowsD3d11OverlayInput {
            captions: crate::captions::new_caption_overlay_slots(),
            highlight: crate::captions::new_caption_overlay_slot(),
            chat: crate::captions::new_caption_overlay_slot(),
            buddy: crate::captions::new_caption_overlay_slots(),
            buddy_sprite: crate::buddy_sprite::BuddySpriteSlot::new(
                &crate::cohost::CohostPersona::default(),
                crate::overlay_layout::OverlayLayout::default().buddy,
                None,
            ),
            caption_on_primary: true,
            caption_on_auxiliary: true,
            highlight_on_primary: true,
            highlight_on_auxiliary: true,
            chat_on_primary: true,
            chat_on_auxiliary: true,
            buddy_on_primary: true,
            buddy_on_auxiliary: true,
            highlight_in_program: true,
            chat_in_program: true,
            buddy_in_program: true,
            banner_shape: crate::overlay_layout::OverlaySessionShape {
                record_enabled: true,
                stream_enabled: true,
                aux_leg: crate::overlay_layout::OverlayAuxLeg::Stream,
            },
            program_shape: Some(crate::overlay_layout::OverlaySessionShape {
                record_enabled: true,
                stream_enabled: true,
                aux_leg: crate::overlay_layout::OverlayAuxLeg::Stream,
            }),
            banner_prepare: crate::banner_prepare::BannerPrepareService::new(),
            html_overlays: crate::html_overlay::HtmlOverlayService::default(),
        };
        crate::captions::install_caption_overlays(
            &input.captions,
            crate::captions::SetCaptionOverlayParams {
                png_base64: png.clone(),
                position: CaptionOverlayPosition::Bottom,
                rect: None,
                target: None,
                style_revision: None,
            },
        )
        .unwrap();
        crate::captions::install_caption_overlay(
            &input.highlight,
            &png,
            CaptionOverlayPosition::Top,
        )
        .unwrap();
        // Plan 215 G: the chat box at its placed rect, like the card.
        let chat_rect = OverlayRect::new(0.6, 0.1, 0.3, 0.44);
        crate::captions::install_prepared_caption_overlay(
            &input.chat,
            crate::captions::prepare_caption_overlay(&png).unwrap(),
            crate::chat_overlay::chat_overlay_placement(Some(chat_rect)),
        );
        let buddy_rect = OverlayRect::new(0.15, 0.25, 0.25, 0.2);
        crate::buddy_overlay::install_buddy_overlay(
            &input.buddy,
            crate::buddy_overlay::SetBuddyOverlayParams {
                png_base64: png,
                target: None,
                rect: Some(buddy_rect),
            },
        )
        .unwrap();
        let frames = current_overlay_frames(&plan, &input, &[None, None]).unwrap();
        let stack = |frames: &[WindowsD3d11OverlayFrame]| {
            frames
                .iter()
                .map(|frame| (frame.source_id, frame.z_index, frame.source_kind))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            stack(&frames),
            vec![
                (
                    CAPTION_PRIMARY_SOURCE_ID,
                    CAPTION_Z_INDEX,
                    WindowsD3d11SceneSourceKind::CaptionOverlay
                ),
                (
                    CAPTION_AUXILIARY_SOURCE_ID,
                    CAPTION_Z_INDEX,
                    WindowsD3d11SceneSourceKind::CaptionOverlay
                ),
                (
                    CHAT_PRIMARY_SOURCE_ID,
                    CHAT_Z_INDEX,
                    WindowsD3d11SceneSourceKind::ChatOverlay
                ),
                (
                    CHAT_AUXILIARY_SOURCE_ID,
                    CHAT_Z_INDEX,
                    WindowsD3d11SceneSourceKind::ChatOverlay
                ),
                (
                    BUDDY_PRIMARY_SOURCE_ID,
                    BUDDY_Z_INDEX,
                    WindowsD3d11SceneSourceKind::BuddyOverlay
                ),
                (
                    BUDDY_AUXILIARY_SOURCE_ID,
                    BUDDY_Z_INDEX,
                    WindowsD3d11SceneSourceKind::BuddyOverlay
                ),
                (
                    HIGHLIGHT_PRIMARY_SOURCE_ID,
                    HIGHLIGHT_Z_INDEX,
                    WindowsD3d11SceneSourceKind::CommentHighlight
                ),
                (
                    HIGHLIGHT_AUXILIARY_SOURCE_ID,
                    HIGHLIGHT_Z_INDEX,
                    WindowsD3d11SceneSourceKind::CommentHighlight
                ),
            ]
        );
        const _: () = assert!(
            CAPTION_Z_INDEX < CHAT_Z_INDEX
                && CHAT_Z_INDEX < BUDDY_SPRITE_Z_INDEX
                && BUDDY_SPRITE_Z_INDEX < BUDDY_Z_INDEX
                && BUDDY_Z_INDEX < HIGHLIGHT_Z_INDEX
        );
        // Plan 215 G: the chat box lands in its placed rect on both legs, with
        // no safe inset; the same geometry oracle as the CPU and Metal paths
        // hugs the rect's right edge (its centre is right of the middle) and
        // its top: a 200 px raster in 768..1152 lands at (952, 72).
        let chat_primary = &frames[2];
        assert_eq!(chat_primary.overlay.blit_rect(1280, 720), chat_rect);
        assert_eq!(chat_primary.safe_inset, 0);
        assert_eq!(
            chat_primary.output_targets,
            WindowsD3d11SceneOutputTargets::PRIMARY.union(WindowsD3d11SceneOutputTargets::PREVIEW)
        );
        assert_eq!(
            frames[3].output_targets,
            WindowsD3d11SceneOutputTargets::AUXILIARY
        );
        let (chat_transform, _) = super::windows_d3d11_overlay_layer_geometry(
            (200, 100),
            (1280, 720),
            chat_primary.overlay.blit_rect(1280, 720),
            0,
        );
        assert_eq!(chat_transform.x, 952.0 / 1280.0);
        assert_eq!(chat_transform.y, 72.0 / 720.0);
        // Plan 205 S8: both legs burn the Buddy, so the Preview draws it once,
        // from the primary's layer (the Preview's canvas and sources are the
        // primary's); the stream leg's layer is the stream's alone.
        let buddy_primary = &frames[4];
        assert_eq!(
            buddy_primary.output_targets,
            WindowsD3d11SceneOutputTargets::PRIMARY.union(WindowsD3d11SceneOutputTargets::PREVIEW)
        );
        assert_eq!(
            frames[5].output_targets,
            WindowsD3d11SceneOutputTargets::AUXILIARY
        );
        assert_eq!(buddy_primary.overlay.blit_rect(1280, 720), buddy_rect);
        assert_eq!(buddy_primary.safe_inset, 0);
        // The same geometry oracle as the CPU and Metal paths: the parity
        // fixture's Buddy lands at (192, 180).
        let (transform, _) = super::windows_d3d11_overlay_layer_geometry(
            (200, 100),
            (1280, 720),
            buddy_primary.overlay.blit_rect(1280, 720),
            0,
        );
        assert_eq!(transform.x, 192.0 / 1280.0);
        assert_eq!(transform.y, 180.0 / 720.0);
        // The scene plan keeps the stack: z sorts captions, Buddy, card.
        let scene = build_scene_plan(
            &plan,
            crate::windows_d3d11_device::DxgiAdapterLuid::from_u64(0x3f1),
            1,
            1,
            &[],
            None,
            &frames,
            &[],
            &[],
            None,
            Some((1920, 1080)),
        )
        .unwrap();
        let overlay_layers = scene
            .layers
            .iter()
            .filter(|layer| layer.source_id >= CAPTION_PRIMARY_SOURCE_ID)
            .map(|layer| layer.source_id)
            .collect::<Vec<_>>();
        assert_eq!(
            overlay_layers,
            vec![
                CAPTION_PRIMARY_SOURCE_ID,
                CAPTION_AUXILIARY_SOURCE_ID,
                CHAT_PRIMARY_SOURCE_ID,
                CHAT_AUXILIARY_SOURCE_ID,
                BUDDY_PRIMARY_SOURCE_ID,
                BUDDY_AUXILIARY_SOURCE_ID,
                HIGHLIGHT_PRIMARY_SOURCE_ID,
                HIGHLIGHT_AUXILIARY_SOURCE_ID,
            ]
        );
        // No auxiliary leg: only the primary frames remain, in the same stack
        // (the pump's start refuses an auxiliary flag without a leg).
        plan.auxiliary = None;
        assert_eq!(
            stack(&current_overlay_frames(&plan, &input, &[None, None]).unwrap()),
            vec![
                (
                    CAPTION_PRIMARY_SOURCE_ID,
                    CAPTION_Z_INDEX,
                    WindowsD3d11SceneSourceKind::CaptionOverlay
                ),
                (
                    CHAT_PRIMARY_SOURCE_ID,
                    CHAT_Z_INDEX,
                    WindowsD3d11SceneSourceKind::ChatOverlay
                ),
                (
                    BUDDY_PRIMARY_SOURCE_ID,
                    BUDDY_Z_INDEX,
                    WindowsD3d11SceneSourceKind::BuddyOverlay
                ),
                (
                    HIGHLIGHT_PRIMARY_SOURCE_ID,
                    HIGHLIGHT_Z_INDEX,
                    WindowsD3d11SceneSourceKind::CommentHighlight
                ),
            ]
        );
    }

    /// Plan 205 S8: the `PreviewBgra` composition draws the program (every
    /// item at least one running output carries; the idle program for a
    /// Clips ring) while each encoded leg keeps exactly its own plan.
    #[cfg(test)]
    #[test]
    fn windows_preview_composition_draws_the_program_while_each_leg_keeps_its_plan() {
        use crate::banner_prepare::{BannerBitmapKey, BannerFileRevision, prepare_banner_bitmap};
        use crate::banners::{
            BannerFade, BannerLayer, BannerSet, banner_draw_rect, banner_rect_for,
        };
        use crate::overlay_layout::{OverlayAuxLeg, OverlayOrientation, OverlaySessionShape};
        use crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTarget;

        let canvas = (1280_u32, 720_u32);
        let video = super::WindowsD3d11VideoPlan {
            width: canvas.0,
            height: canvas.1,
            fps: 30,
            bitrate_kbps: 4500,
        };
        let split_plan = WindowsD3d11SessionPlan {
            screen_id: "screen:dxgi:00000000000003f1:2".into(),
            source_width: 1920,
            source_height: 1080,
            primary: video,
            auxiliary: Some(video),
            camera_required: false,
            preview_required_at_startup: false,
            primary_role: WindowsD3d11MediaRole::Record,
            roles: [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Stream]
                .into_iter()
                .collect(),
        };
        let split_shape = OverlaySessionShape {
            record_enabled: true,
            stream_enabled: true,
            aux_leg: OverlayAuxLeg::Stream,
        };
        let record_shape = OverlaySessionShape {
            record_enabled: true,
            stream_enabled: false,
            aux_leg: OverlayAuxLeg::None,
        };
        let now = Instant::now();
        let file_revision = BannerFileRevision {
            size: 1,
            modified_nanos: 1,
        };
        let prepare = crate::banner_prepare::BannerPrepareService::with_decoder(
            Arc::new(|_: &std::path::Path| Err("no decode in this test".to_string())),
            crate::banner_prepare::BANNER_BITMAP_BUDGET_BYTES,
        );
        // Two banners with their exact bitmaps seeded for the canvas: one the
        // recording alone carries, one the stream alone carries.
        let mut recording_only = crate::banners::tests::sample_banner("recording-only", 0);
        recording_only.show_on_stream = false;
        let mut stream_only = crate::banners::tests::sample_banner("stream-only", 1);
        stream_only.show_in_recording = false;
        for banner in [&recording_only, &stream_only] {
            let rect = banner_rect_for(
                banner,
                OverlayOrientation::for_canvas(canvas.0, canvas.1),
                None,
            );
            let (_, _, width, height) = banner_draw_rect(
                banner.width,
                banner.height,
                canvas.0 as usize,
                canvas.1 as usize,
                rect,
            );
            let image = image::RgbaImage::from_pixel(
                banner.width,
                banner.height,
                image::Rgba([255, 0, 255, 255]),
            );
            prepare.insert_for_test(
                BannerBitmapKey::new(&banner.id, file_revision, canvas, rect, banner.opacity),
                prepare_banner_bitmap(&image, width as u32, height as u32, banner.opacity),
            );
        }
        let layer = |banner: &crate::protocol::Banner| BannerLayer {
            image_path: Arc::from(std::path::Path::new("/nonexistent").join(&banner.image_file)),
            banner: banner.clone(),
            file_revision: Some(file_revision),
            fade: BannerFade {
                from: 1.0,
                to: 1.0,
                started_at: now,
            },
        };
        let set = BannerSet {
            layers: vec![layer(&recording_only), layer(&stream_only)],
        };
        let png = {
            use base64::Engine as _;
            let mut bytes = Vec::new();
            image::RgbaImage::from_pixel(200, 100, image::Rgba([0, 255, 0, 255]))
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
            base64::engine::general_purpose::STANDARD.encode(bytes)
        };
        // A stream-only Buddy: its bubble on both targets, its pet's atlas on
        // both legs, as a real session has them.
        let input = |shape: OverlaySessionShape, program_shape: Option<OverlaySessionShape>| {
            let input = WindowsD3d11OverlayInput {
                captions: crate::captions::new_caption_overlay_slots(),
                highlight: crate::captions::new_caption_overlay_slot(),
                chat: crate::captions::new_caption_overlay_slot(),
                buddy: crate::captions::new_caption_overlay_slots(),
                buddy_sprite: crate::buddy_sprite::BuddySpriteSlot::new(
                    &crate::cohost::CohostPersona::default(),
                    crate::overlay_layout::OverlayLayout::default().buddy,
                    None,
                ),
                caption_on_primary: false,
                caption_on_auxiliary: false,
                highlight_on_primary: false,
                highlight_on_auxiliary: false,
                chat_on_primary: false,
                chat_on_auxiliary: false,
                buddy_on_primary: false,
                buddy_on_auxiliary: shape.stream_enabled && shape.aux_leg == OverlayAuxLeg::Stream,
                highlight_in_program: false,
                chat_in_program: false,
                buddy_in_program: crate::overlay_layout::program_shows(program_shape, true, false),
                banner_shape: shape,
                program_shape,
                banner_prepare: prepare.clone(),
                html_overlays: crate::html_overlay::HtmlOverlayService::default(),
            };
            crate::buddy_overlay::install_buddy_overlay(
                &input.buddy,
                crate::buddy_overlay::SetBuddyOverlayParams {
                    png_base64: png.clone(),
                    target: None,
                    rect: None,
                },
            )
            .unwrap();
            input.buddy_sprite.set_source(Box::new(
                crate::buddy_animator::BuddyAnimatorSource::new(
                    crate::buddy_animator::BuddyAnimatorSettings::default(),
                    7,
                ),
            ));
            for leg in crate::buddy_sprite::BuddySpriteLeg::ALL {
                input.buddy_sprite.install_atlas_for_test(
                    leg,
                    canvas,
                    crate::buddy_animator::tests::alive(),
                );
            }
            input
        };
        let compose = |plan: &WindowsD3d11SessionPlan, input: &WindowsD3d11OverlayInput| {
            let buddy_legs =
                current_buddy_legs(plan, input, super::windows_d3d11_buddy_clock_seconds(1, 30));
            let overlays = current_overlay_frames(plan, input, &buddy_legs).unwrap();
            let sprites = buddy_sprite_frames(plan, input, &buddy_legs).unwrap();
            let banners = current_banner_frames(plan, input, &set, now).unwrap();
            build_scene_plan(
                plan,
                crate::windows_d3d11_device::DxgiAdapterLuid::from_u64(0x3f1),
                1,
                1,
                &[],
                None,
                &overlays,
                &sprites,
                &banners,
                None,
                Some((1920, 1080)),
            )
            .unwrap()
        };
        let ids_on = |scene: &crate::windows_d3d11_compositor::WindowsD3d11ScenePlan,
                      target: WindowsD3d11SceneOutputTarget| {
            let mut ids = scene
                .layers
                .iter()
                .filter(|layer| layer.source_id >= CAPTION_PRIMARY_SOURCE_ID)
                .filter(|layer| layer.applies_to(target))
                .map(|layer| layer.source_id)
                .collect::<Vec<_>>();
            ids.sort_unstable();
            ids
        };
        let preview = WindowsD3d11SceneOutputTarget::Preview;
        let recording =
            WindowsD3d11SceneOutputTarget::Encoded(WindowsD3d11EncodedOutputRole::Primary);
        let stream =
            WindowsD3d11SceneOutputTarget::Encoded(WindowsD3d11EncodedOutputRole::Auxiliary);

        // Record + stream on a split leg: the Preview has the stream-only
        // Buddy and banner (from the stream leg's layers) and the
        // recording-only banner (from the recording's); the recording has
        // its banner alone, the stream the Buddy and its banner alone.
        let scene = compose(&split_plan, &input(split_shape, Some(split_shape)));
        assert_eq!(
            ids_on(&scene, preview),
            vec![
                BUDDY_AUXILIARY_SOURCE_ID,
                BUDDY_SPRITE_AUXILIARY_SOURCE_ID,
                BANNER_PRIMARY_SOURCE_ID_BASE,
                BANNER_AUXILIARY_SOURCE_ID_BASE,
            ]
        );
        assert_eq!(
            ids_on(&scene, recording),
            vec![BANNER_PRIMARY_SOURCE_ID_BASE]
        );
        assert_eq!(
            ids_on(&scene, stream),
            vec![
                BUDDY_AUXILIARY_SOURCE_ID,
                BUDDY_SPRITE_AUXILIARY_SOURCE_ID,
                BANNER_AUXILIARY_SOURCE_ID_BASE,
            ]
        );

        // Record only: the stream-only Buddy and banner go nowhere, so the
        // Preview drops them with the recording.
        let record_plan = WindowsD3d11SessionPlan {
            auxiliary: None,
            roles: [WindowsD3d11MediaRole::Record].into_iter().collect(),
            ..split_plan.clone()
        };
        let scene = compose(&record_plan, &input(record_shape, Some(record_shape)));
        assert_eq!(ids_on(&scene, preview), vec![BANNER_PRIMARY_SOURCE_ID_BASE]);
        assert_eq!(
            ids_on(&scene, recording),
            vec![BANNER_PRIMARY_SOURCE_ID_BASE]
        );

        // Buffer only (D2): the ring keeps the recording plan, so it has the
        // recording-only banner alone; the Preview shows the idle program,
        // the stream-only Buddy and banner too, from Preview-only layers.
        let scene = compose(&record_plan, &input(record_shape, None));
        assert_eq!(
            ids_on(&scene, preview),
            vec![
                BUDDY_PRIMARY_SOURCE_ID,
                BUDDY_SPRITE_PRIMARY_SOURCE_ID,
                BANNER_PRIMARY_SOURCE_ID_BASE,
                BANNER_PREVIEW_SOURCE_ID_BASE,
            ]
        );
        assert_eq!(
            ids_on(&scene, recording),
            vec![BANNER_PRIMARY_SOURCE_ID_BASE]
        );
        let preview_only = scene
            .layers
            .iter()
            .find(|layer| layer.source_id == BANNER_PREVIEW_SOURCE_ID_BASE)
            .expect("the stream-only banner's Preview layer");
        assert_eq!(
            preview_only.output_targets,
            WindowsD3d11SceneOutputTargets::PREVIEW
        );
        // The Preview stacks the program's way: the stream-only banner is
        // second in the Scene order, so it draws above the ring's banner.
        let ring_banner = scene
            .layers
            .iter()
            .find(|layer| layer.source_id == BANNER_PRIMARY_SOURCE_ID_BASE)
            .expect("the recording-only banner's layer");
        assert_eq!(ring_banner.z_index, super::windows_d3d11_banner_z_index(0));
        assert_eq!(preview_only.z_index, super::windows_d3d11_banner_z_index(1));
        // Every overlay layer has its own source id, so the upload table
        // (one entry per id) stays valid.
        let mut overlay_ids = scene
            .layers
            .iter()
            .filter(|layer| layer.source_id >= CAPTION_PRIMARY_SOURCE_ID)
            .map(|layer| layer.source_id)
            .collect::<Vec<_>>();
        overlay_ids.sort_unstable();
        overlay_ids.dedup();
        assert_eq!(overlay_ids.len(), 4);
    }

    /// Plan 279 M11: both legs' camera is narrowed where the layers are built,
    /// to the canvas they are fitted to.
    #[cfg(test)]
    #[test]
    fn windows_camera_close_up_narrows_the_camera_on_each_leg() {
        use crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTarget;

        let shown = |(width, height), close_up| {
            let video = super::WindowsD3d11VideoPlan {
                width,
                height,
                fps: 30,
                bitrate_kbps: 4500,
            };
            let plan = WindowsD3d11SessionPlan {
                screen_id: "screen:dxgi:00000000000003f1:2".into(),
                source_width: 1920,
                source_height: 1080,
                primary: video,
                auxiliary: Some(video),
                camera_required: true,
                preview_required_at_startup: false,
                primary_role: WindowsD3d11MediaRole::Record,
                roles: [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Stream]
                    .into_iter()
                    .collect(),
            };
            let edit = crate::compositor::CompositorSourceEdit::test_camera_close_up(close_up);
            let committed = WindowsLiveSnapshot {
                render_edit: edit.clone(),
                edit,
                camera: None,
                capture: None,
                confirmed: crate::protocol::SourceSelection {
                    cameras: Vec::new(),
                    screen_id: None,
                    window_id: None,
                    camera_id: Some("camera-1".into()),
                    microphone_id: None,
                    test_pattern: false,
                },
                source_revision: 1,
                takeover: None,
                takeover_active: false,
                backgrounds: vec![None, None],
                banners: Arc::new(crate::banners::BannerSet::default()),
                live_background: None,
                live_background_budget_notice: false,
                point: None,
                blind_spots_paused: false,
            };
            let scene = build_scene_plan(
                &plan,
                crate::windows_d3d11_device::DxgiAdapterLuid::from_u64(0x3f1),
                1,
                1,
                &[CameraPicture {
                    upload_id: crate::windows_d3d11_cameras::MAIN_CAMERA_UPLOAD_ID,
                    camera_id: Some("camera-1".into()),
                    dimensions: (1920, 1080),
                }],
                None,
                &[],
                &[],
                &[],
                Some(&committed),
                None,
            )
            .unwrap();
            [
                WindowsD3d11EncodedOutputRole::Primary,
                WindowsD3d11EncodedOutputRole::Auxiliary,
            ]
            .map(|role| {
                let layer = scene
                    .layers
                    .iter()
                    .find(|layer| {
                        layer.source_id == crate::windows_d3d11_cameras::MAIN_CAMERA_UPLOAD_ID
                            && layer.applies_to(WindowsD3d11SceneOutputTarget::Encoded(role))
                    })
                    .unwrap_or_else(|| panic!("no camera on {role:?}"));
                layer.source_uv
            })
        };
        // The whole camera, and its 9:16 slice: 81/256 of its width.
        for (canvas, slice) in [((1280, 720), 1.0), ((720, 1280), 81.0 / 256.0)] {
            for (zoom, close_up) in [
                (1.0, None),
                (
                    2.0,
                    Some(videorc_protocol::cameras::CameraCloseUp {
                        zoom_pct: 200,
                        offset_x: 0,
                        offset_y: 0,
                    }),
                ),
            ] {
                let (width, height) = (slice / zoom, 1.0 / zoom);
                let expected = [(1.0 - width) / 2.0, (1.0 - height) / 2.0, width, height];
                for uv in shown(canvas, close_up) {
                    assert!(
                        uv.iter()
                            .zip(expected)
                            .all(|(one, other): (&f32, f32)| (one - other).abs() < 2e-3),
                        "{canvas:?} {close_up:?}: {uv:?}"
                    );
                }
            }
        }
    }

    /// Plan 274 S5: Point's mark draws on the D3D11 session where the CPU
    /// and Metal paths draw it: the ring at the same canvas point on each
    /// leg (the primary with the Preview, the auxiliary alone), between the
    /// scene and the banners, uploaded once per ring; nothing without a
    /// mark or under a takeover.
    #[cfg(test)]
    #[test]
    fn windows_point_mark_draws_on_each_leg_between_scene_and_banners() {
        use crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTarget;

        let video = super::WindowsD3d11VideoPlan {
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 4500,
        };
        let plan = WindowsD3d11SessionPlan {
            screen_id: "screen:dxgi:00000000000003f1:2".into(),
            source_width: 1920,
            source_height: 1080,
            primary: video,
            auxiliary: Some(video),
            camera_required: false,
            preview_required_at_startup: false,
            primary_role: WindowsD3d11MediaRole::Record,
            roles: [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Stream]
                .into_iter()
                .collect(),
        };
        let edit = crate::compositor::CompositorSourceEdit::test_screen_only();
        let mut committed = WindowsLiveSnapshot {
            render_edit: edit.clone(),
            edit,
            camera: None,
            capture: None,
            confirmed: crate::protocol::SourceSelection {
                cameras: Vec::new(),
                screen_id: Some("screen-1".into()),
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
            source_revision: 1,
            takeover: None,
            takeover_active: false,
            backgrounds: vec![None, None],
            banners: Arc::new(crate::banners::BannerSet::default()),
            live_background: None,
            live_background_budget_notice: false,
            point: None,
            blind_spots_paused: false,
        };
        let screen = Some((1920, 1080));

        // No mark: nothing drawn.
        assert!(
            current_point_mark_frames(&plan, &committed, screen)
                .unwrap()
                .is_empty()
        );

        committed.point = Some(crate::say_point::PointFrame {
            id: 1,
            point: crate::focus_zoom::SourcePoint { x: 0.5, y: 0.75 },
            size: None,
            look: crate::protocol::PointLook::Circle,
            opacity: 1.0,
        });
        let frames = current_point_mark_frames(&plan, &committed, screen).unwrap();
        assert_eq!(frames.len(), 2, "one ring per leg");
        let centre = |frame: &WindowsD3d11BannerFrame| {
            let (x, y, w, h) = frame.draw.draw_rect(1280, 720);
            (x as f64 + w as f64 / 2.0, y as f64 + h as f64 / 2.0)
        };
        for frame in &frames {
            // The screen fills the canvas: (0.5, 0.75) of it is (640, 540).
            assert_eq!(centre(frame), (640.0, 540.0));
            assert_eq!(frame.z_index, POINT_MARK_Z_INDEX);
        }
        assert_eq!(frames[0].source_id, POINT_PRIMARY_SOURCE_ID_BASE);
        assert_eq!(frames[1].source_id, POINT_AUXILIARY_SOURCE_ID_BASE);
        // The same ring the CPU and Metal paths draw, uploaded once.
        assert!(Arc::ptr_eq(&frames[0].draw.bitmap, &frames[1].draw.bitmap));
        let upload = banner_upload_source(&frames[0]).unwrap();
        assert!(matches!(
            upload,
            WindowsD3d11CompositionSource::BgraUpload {
                immutable: true,
                ..
            }
        ));

        let scene = build_scene_plan(
            &plan,
            crate::windows_d3d11_device::DxgiAdapterLuid::from_u64(0x3f1),
            1,
            1,
            &[],
            None,
            &[],
            &[],
            &frames,
            Some(&committed),
            screen,
        )
        .unwrap();
        let on = |target: WindowsD3d11SceneOutputTarget| {
            scene
                .layers
                .iter()
                .filter(|layer| layer.applies_to(target))
                .map(|layer| (layer.source_id, layer.z_index))
                .collect::<Vec<_>>()
        };
        for (target, mark) in [
            (
                WindowsD3d11SceneOutputTarget::Encoded(WindowsD3d11EncodedOutputRole::Primary),
                POINT_PRIMARY_SOURCE_ID_BASE,
            ),
            (
                WindowsD3d11SceneOutputTarget::Preview,
                POINT_PRIMARY_SOURCE_ID_BASE,
            ),
            (
                WindowsD3d11SceneOutputTarget::Encoded(WindowsD3d11EncodedOutputRole::Auxiliary),
                POINT_AUXILIARY_SOURCE_ID_BASE,
            ),
        ] {
            let layers = on(target);
            let screen_at = layers
                .iter()
                .position(|(id, _)| *id == CAPTURE_SOURCE_ID)
                .unwrap_or_else(|| panic!("no screen on {target:?}: {layers:?}"));
            let mark_at = layers
                .iter()
                .position(|(id, _)| *id == mark)
                .unwrap_or_else(|| panic!("no mark on {target:?}: {layers:?}"));
            assert!(screen_at < mark_at, "{target:?}: {layers:?}");
            let others = [POINT_PRIMARY_SOURCE_ID_BASE, POINT_AUXILIARY_SOURCE_ID_BASE]
                .into_iter()
                .filter(|id| *id != mark);
            for other in others {
                assert!(
                    !layers.iter().any(|(id, _)| *id == other),
                    "{target:?} carries the other leg's mark: {layers:?}"
                );
            }
        }

        // A takeover hides the scene, and the mark with it.
        committed.takeover_active = true;
        assert!(
            current_point_mark_frames(&plan, &committed, screen)
                .unwrap()
                .is_empty()
        );
    }

    /// Plan 279 M10: two and four cameras through the session's own plan and
    /// uploads, drawn by the GPU (WARP on Windows CI) and read back: every box
    /// shows the camera it names with that camera's own options, a cut changes
    /// the main box alone, and one that is not running leaves its box black.
    #[cfg(test)]
    #[test]
    fn every_camera_of_a_scene_is_drawn_in_its_own_box() {
        use crate::protocol::{LayoutPreset, SceneConfigParams, SourceSelection};
        use crate::windows_d3d11_compositor::{
            WindowsD3d11BgraUpload, WindowsD3d11Compositor, WindowsD3d11GpuSource,
            WindowsD3d11GpuSourceContent,
        };

        const CANVAS: (u32, u32) = (640, 360);
        const CAMERA: (u32, u32) = (64, 36);
        // The left half of every camera's picture; its right half is white.
        const COLOURS: [[u8; 4]; 5] = [
            [200, 30, 30, 255],
            [30, 200, 30, 255],
            [30, 30, 200, 255],
            [200, 200, 30, 255],
            [30, 200, 200, 255],
        ];
        const WHITE: [u8; 4] = [255; 4];
        const BLACK: [u8; 4] = [0, 0, 0, 255];
        let Some(device) = crate::windows_d3d11_device::media_device_for_test() else {
            eprintln!("skipping: no D3D11 media device in this environment");
            return;
        };
        let mut compositor = WindowsD3d11Compositor::new(&device, 1).unwrap();
        let screen_id = format!("screen:dxgi:{}:0", device.adapter_luid());
        let plan = WindowsD3d11SessionPlan {
            screen_id,
            source_width: 1920,
            source_height: 1080,
            primary: super::WindowsD3d11VideoPlan {
                width: CANVAS.0,
                height: CANVAS.1,
                fps: 30,
                bitrate_kbps: 4500,
            },
            auxiliary: None,
            camera_required: true,
            preview_required_at_startup: false,
            primary_role: WindowsD3d11MediaRole::Record,
            roles: [WindowsD3d11MediaRole::Record].into_iter().collect(),
        };
        let camera_id = |number: usize| format!("camera:{number}");
        let mut store = FrameStore::<crate::preview_camera::PreviewCameraPixelFormat>::new(1);
        let mut frame = |number: usize| {
            let row: Vec<u8> = (0..CAMERA.0)
                .flat_map(|x| {
                    if x < CAMERA.0 / 2 {
                        COLOURS[number]
                    } else {
                        WHITE
                    }
                })
                .collect();
            store.publish(
                1,
                CAMERA.0,
                CAMERA.1,
                crate::preview_camera::PreviewCameraPixelFormat::Bgra8,
                Instant::now(),
                row.repeat(CAMERA.1 as usize),
            )
        };
        let frames: Vec<_> = (0..COLOURS.len()).map(&mut frame).collect();
        // The first of `running` is the main camera. Every camera's picture has
        // the same sequence: only the revision tells them apart.
        let uploads = |running: &[usize]| -> Vec<CameraUpload> {
            (std::iter::once(crate::windows_d3d11_cameras::MAIN_CAMERA_UPLOAD_ID)
                .chain(OTHER_CAMERA_UPLOAD_ID_BASE..))
            .zip(running)
            .map(|(upload_id, &number)| CameraUpload {
                picture: CameraPicture {
                    upload_id,
                    camera_id: Some(camera_id(number)),
                    dimensions: CAMERA,
                },
                revision: number as u64 + 1,
                frame: frames[number].clone(),
            })
            .collect()
        };
        let mut sequence = 0;
        let mut draw = |scene: &crate::protocol::Scene,
                        layout: &LayoutSettings,
                        confirmed: &SourceSelection,
                        uploads: &[CameraUpload]| {
            sequence += 1;
            let edit = crate::compositor::CompositorSourceEdit::test_from_scenes(
                scene.clone(),
                None,
                layout.clone(),
                confirmed.clone(),
            );
            let committed = WindowsLiveSnapshot {
                render_edit: edit.clone(),
                edit,
                camera: None,
                capture: None,
                confirmed: confirmed.clone(),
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
            let mut plan = build_scene_plan(
                &plan,
                device.adapter_luid(),
                sequence,
                1,
                &pictures,
                Some(layout),
                &[],
                &[],
                &[],
                Some(&committed),
                None,
            )
            .unwrap();
            // Read back from the Preview's BGRA picture alone.
            plan.encoded_outputs.clear();
            let sources: Vec<_> = uploads
                .iter()
                .map(|upload| camera_upload_source(upload).unwrap())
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
                    other => panic!("a camera is an upload: {other:?}"),
                })
                .collect();
            compositor
                .preview_pixels_for_test(&device, &plan, &gpu_sources)
                .unwrap()
        };
        let at = |pixels: &[u8], (x, y): (f64, f64)| -> [u8; 4] {
            let x = (x * f64::from(CANVAS.0)) as usize;
            let y = (y * f64::from(CANVAS.1)) as usize;
            let start = (y * CANVAS.0 as usize + x) * 4;
            pixels[start..start + 4].try_into().unwrap()
        };
        let assert_colour = |pixels: &[u8], place, expected: [u8; 4], what: &str| {
            let actual = at(pixels, place);
            assert!(
                actual
                    .iter()
                    .zip(expected)
                    .all(|(actual, expected)| actual.abs_diff(expected) <= 2),
                "{what}: {actual:?} at {place:?}, expected {expected:?}"
            );
        };
        let scene_of = |layout: &LayoutSettings, sources: &SourceSelection| {
            crate::scene::scene_from_capture_config(SceneConfigParams {
                transition_ms: None,
                sources: sources.clone(),
                layout: layout.clone(),
                video: None,
                background: None,
                protected_overlay_window_ids: Vec::new(),
            })
        };
        let sources = |cameras: &[usize]| SourceSelection {
            screen_id: None,
            window_id: None,
            camera_id: Some(camera_id(cameras[0])),
            cameras: cameras[1..].iter().copied().map(camera_id).collect(),
            microphone_id: None,
            test_pattern: false,
        };

        // Dual split: each box is half as wide as its camera's picture, so
        // its middle is the seam between the camera's two halves.
        let mut layout = crate::protocol::default_layout_settings();
        layout.layout_preset = LayoutPreset::DualSplit;
        // The second camera's own option; the main one keeps the layout's.
        layout.camera_options.insert(
            camera_id(1),
            videorc_protocol::cameras::CameraOptions {
                mirror: true,
                ..Default::default()
            },
        );
        let two = sources(&[0, 1]);
        let split = scene_of(&layout, &two);
        let pixels = draw(&split, &layout, &two, &uploads(&[0, 1]));
        assert_colour(&pixels, (0.1, 0.5), COLOURS[0], "main, left half");
        assert_colour(&pixels, (0.4, 0.5), WHITE, "main, right half");
        assert_colour(&pixels, (0.6, 0.5), WHITE, "second, mirrored");
        assert_colour(&pixels, (0.9, 0.5), COLOURS[1], "second, mirrored");

        // Position at the right end: Fill keeps each camera's right half, and
        // the second one is turned after the cut, not before it.
        let mut positioned = layout.clone();
        positioned.camera_offset_x = 100;
        positioned
            .camera_options
            .get_mut(&camera_id(1))
            .unwrap()
            .offset_x = 100;
        let right = scene_of(&positioned, &two);
        let pixels = draw(&right, &positioned, &two, &uploads(&[0, 1]));
        for x in [0.1, 0.4, 0.6, 0.9] {
            assert_colour(&pixels, (x, 0.5), WHITE, "the right half of each");
        }

        // A cut: the main box alone changes, on the very next picture.
        let cut_sources = sources(&[4, 1]);
        let cut = scene_of(&layout, &cut_sources);
        let pixels = draw(&cut, &layout, &cut_sources, &uploads(&[4, 1]));
        assert_colour(&pixels, (0.1, 0.5), COLOURS[4], "main after the cut");
        assert_colour(&pixels, (0.9, 0.5), COLOURS[1], "second after the cut");

        // Over another picture too: Picture in picture's box lies on the main
        // camera, which must not show through it.
        let mut pip_layout = layout.clone();
        pip_layout.layout_preset = LayoutPreset::CameraPip;
        let pip = scene_of(&pip_layout, &two);
        let inset = &pip.sources[1].transform;
        let middle = (inset.x + inset.width / 2.0, inset.y + inset.height / 2.0);
        let pixels = draw(&pip, &pip_layout, &two, &uploads(&[0]));
        assert_colour(&pixels, middle, BLACK, "a stopped camera's inset");
        assert_colour(&pixels, (0.1, 0.1), COLOURS[0], "the main camera around it");

        // The second camera stopped: its box is black, never the main camera.
        let pixels = draw(&split, &layout, &two, &uploads(&[0]));
        assert_colour(&pixels, (0.1, 0.5), COLOURS[0], "main beside a stopped one");
        assert_colour(&pixels, (0.6, 0.5), BLACK, "a stopped camera's box");
        assert_colour(&pixels, (0.9, 0.5), BLACK, "a stopped camera's box");

        // Four cameras, a quarter of the canvas each.
        let four = sources(&[0, 1, 2, 3]);
        let mut quarters = scene_of(&layout, &two);
        quarters.sources.clear();
        for (index, number) in [0, 1, 2, 3].into_iter().enumerate() {
            let id = camera_id(number);
            let mut source = split.sources[0].clone();
            if index > 0 {
                source.id = videorc_protocol::cameras::other_camera_source_id(&id);
            }
            source.device_id = Some(id);
            source.transform.x = (index % 2) as f64 * 0.5;
            source.transform.y = (index / 2) as f64 * 0.5;
            source.transform.width = 0.5;
            source.transform.height = 0.5;
            quarters.sources.push(source);
        }
        let pixels = draw(&quarters, &layout, &four, &uploads(&[0, 1, 2, 3]));
        for (number, left, right) in [
            (0, COLOURS[0], WHITE),
            (1, WHITE, COLOURS[1]),
            (2, COLOURS[2], WHITE),
            (3, COLOURS[3], WHITE),
        ] {
            let (x, y) = ((number % 2) as f64 * 0.5, (number / 2) as f64 * 0.5);
            let what = format!("camera {number} of four");
            assert_colour(&pixels, (x + 0.1, y + 0.25), left, &what);
            assert_colour(&pixels, (x + 0.4, y + 0.25), right, &what);
        }
    }

    /// Plan 232 S11: an HTML banner draws on the D3D11 session as an image
    /// banner does: its latest page frame on every leg its switches pick,
    /// nothing before the first frame, and a new upload only when a new
    /// frame arrives (the revision is the cached texture's content key).
    #[cfg(test)]
    #[test]
    fn windows_html_banner_draws_its_latest_frame_on_each_leg() {
        use crate::banners::{BannerFade, BannerLayer, BannerSet, banner_default_places};
        use crate::html_overlay::{FrameHeader, HtmlOverlayService};
        use crate::overlay_layout::{OverlayAuxLeg, OverlaySessionShape};

        let video = super::WindowsD3d11VideoPlan {
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 4500,
        };
        let plan = WindowsD3d11SessionPlan {
            screen_id: "screen:dxgi:00000000000003f1:2".into(),
            source_width: 1920,
            source_height: 1080,
            primary: video,
            auxiliary: Some(video),
            camera_required: false,
            preview_required_at_startup: false,
            primary_role: WindowsD3d11MediaRole::Record,
            roles: [WindowsD3d11MediaRole::Record, WindowsD3d11MediaRole::Stream]
                .into_iter()
                .collect(),
        };
        let shape = OverlaySessionShape {
            record_enabled: true,
            stream_enabled: true,
            aux_leg: OverlayAuxLeg::Stream,
        };
        let id = uuid::Uuid::new_v4();
        let mut banner = crate::banners::tests::sample_banner(&id.to_string(), 0);
        banner.kind = crate::protocol::BannerKind::Html;
        (banner.width, banner.height) = (640, 360);
        (banner.horizontal, banner.vertical) = banner_default_places(640, 360);
        let now = Instant::now();
        let set_of = |banner: &crate::protocol::Banner| BannerSet {
            layers: vec![BannerLayer {
                image_path: Arc::from(
                    std::path::Path::new("/nonexistent").join(&banner.image_file),
                ),
                banner: banner.clone(),
                // An HTML banner has no prepared file: its frames are its picture.
                file_revision: None,
                fade: BannerFade {
                    from: 1.0,
                    to: 1.0,
                    started_at: now,
                },
            }],
        };
        let html_overlays = HtmlOverlayService::default();
        let input = WindowsD3d11OverlayInput {
            captions: crate::captions::new_caption_overlay_slots(),
            highlight: crate::captions::new_caption_overlay_slot(),
            chat: crate::captions::new_caption_overlay_slot(),
            buddy: crate::captions::new_caption_overlay_slots(),
            buddy_sprite: crate::buddy_sprite::BuddySpriteSlot::new(
                &crate::cohost::CohostPersona::default(),
                crate::overlay_layout::OverlayLayout::default().buddy,
                None,
            ),
            caption_on_primary: false,
            caption_on_auxiliary: false,
            highlight_on_primary: false,
            highlight_on_auxiliary: false,
            chat_on_primary: false,
            chat_on_auxiliary: false,
            buddy_on_primary: false,
            buddy_on_auxiliary: false,
            highlight_in_program: false,
            chat_in_program: false,
            buddy_in_program: false,
            banner_shape: shape,
            program_shape: Some(shape),
            banner_prepare: crate::banner_prepare::BannerPrepareService::new(),
            html_overlays: html_overlays.clone(),
        };
        let set = set_of(&banner);

        // The page is loading: no frame, nothing drawn.
        assert!(
            current_banner_frames(&plan, &input, &set, now)
                .unwrap()
                .is_empty()
        );

        let header = |sequence| FrameHeader {
            id,
            width: 640,
            height: 360,
            sequence,
        };
        let upload_revision =
            |frame: &WindowsD3d11BannerFrame| match banner_upload_source(frame).unwrap() {
                WindowsD3d11CompositionSource::BgraUpload {
                    content_revision,
                    dimensions,
                    ..
                } => {
                    assert_eq!((dimensions.width, dimensions.height), (640, 360));
                    content_revision
                }
                _ => panic!("an HTML banner frame is a BGRA upload"),
            };
        html_overlays.store(header(1), vec![255; 640 * 360 * 4], now);
        let first = html_overlays.latest_frame(&id.to_string()).unwrap();
        let frames = current_banner_frames(&plan, &input, &set, now).unwrap();
        // The recording leg (with the Preview) and the stream leg.
        let mut ids = frames
            .iter()
            .map(|frame| frame.source_id)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(
            ids,
            vec![
                BANNER_PRIMARY_SOURCE_ID_BASE,
                BANNER_AUXILIARY_SOURCE_ID_BASE
            ]
        );
        for frame in &frames {
            assert!(Arc::ptr_eq(&frame.draw.bitmap, &first));
            assert!(frame.draw.scales_to_rect);
            assert_eq!(upload_revision(frame), first.revision);
        }

        // A new frame is a new revision: the texture uploads once more.
        html_overlays.store(header(2), vec![128; 640 * 360 * 4], now);
        let second = html_overlays.latest_frame(&id.to_string()).unwrap();
        assert_ne!(second.revision, first.revision);
        for frame in &current_banner_frames(&plan, &input, &set, now).unwrap() {
            assert_eq!(upload_revision(frame), second.revision);
        }

        // "Appears in: Stream" off: the recording leg alone carries it.
        let mut recording_only = banner.clone();
        recording_only.show_on_stream = false;
        let frames = current_banner_frames(&plan, &input, &set_of(&recording_only), now).unwrap();
        assert_eq!(
            frames
                .iter()
                .map(|frame| frame.source_id)
                .collect::<Vec<_>>(),
            vec![BANNER_PRIMARY_SOURCE_ID_BASE]
        );
    }

    #[cfg(test)]
    #[tokio::test]
    async fn windows_live_snapshot_fences_precommit_same_id_generations_and_recovery_bootstrap() {
        use crate::live_source_switch::{SourceKind, SourceSwitchParams};
        use std::future::Future;
        let (events, _) = tokio::sync::broadcast::channel(16);
        let state = crate::state::AppState::new(
            "fixture".into(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        let layout = crate::protocol::default_layout_settings();
        let video = crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Tutorial720p30,
            width: 64,
            height: 36,
            fps: 30,
            bitrate_kbps: 1000,
        };
        crate::compositor::update_compositor_scene(
            &state,
            crate::protocol::CompositorSceneUpdateParams {
                revision: 1,
                scene: Some(crate::scene::default_scene()),
                layout: layout.clone(),
                active_screen: None,
                transition_ms: None,
            },
        )
        .await;
        crate::preview_camera::test_install_live_camera_for_layout(
            &state, "camera:A", &layout, &video,
        )
        .await;
        let confirmed = crate::protocol::SourceSelection {
            cameras: Vec::new(),
            camera_id: Some("camera:A".into()),
            screen_id: None,
            window_id: None,
            microphone_id: None,
            test_pattern: false,
        };
        {
            let mut coordinator = state.live_source_switch.lock().unwrap();
            coordinator.start("session".into(), confirmed);
            coordinator.enable_video();
        }
        let sources = WindowsLiveSources::new(&state, "session");
        let first = sources.snapshot().unwrap().camera.unwrap().generation();
        let request = SourceSwitchParams {
            session_id: "session".into(),
            request_id: "retry-A".into(),
            expected_source_revision: 0,
            kind: SourceKind::Camera,
            device_id: Some("camera:A".into()),
            protected_overlay_window_ids: vec![],
            camera: Some(Default::default()),
        };
        state
            .live_source_switch
            .lock()
            .unwrap()
            .admit(&request)
            .unwrap();
        crate::preview_camera::test_install_live_camera_for_layout(
            &state, "camera:A", &layout, &video,
        )
        .await;
        assert!(
            sources.snapshot().is_none(),
            "prepared same-ID pixels are not committed bindings"
        );
        state
            .live_source_switch
            .lock()
            .unwrap()
            .commit_video(&request)
            .unwrap();
        let next = sources.snapshot().unwrap().camera.unwrap().generation();
        assert_ne!(next, first);
        let remove = SourceSwitchParams {
            request_id: "none".into(),
            expected_source_revision: 1,
            device_id: None,
            ..request.clone()
        };
        state
            .live_source_switch
            .lock()
            .unwrap()
            .admit(&remove)
            .unwrap();
        state
            .live_source_switch
            .lock()
            .unwrap()
            .commit_video(&remove)
            .unwrap();
        let compositor_guard = state.compositor.lock().await;
        let mut recovery = std::pin::pin!(WindowsLiveSources::for_recovery(&state, "session"));
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(
            recovery.as_mut().poll(&mut context).is_pending(),
            "busy current authority cannot fall back to startup A"
        );
        drop(compositor_guard);
        let recovered = recovery.await.unwrap();
        assert!(recovered.bootstrap.as_ref().unwrap().camera.is_none());
        assert!(
            recovered
                .bootstrap
                .as_ref()
                .unwrap()
                .confirmed
                .camera_id
                .is_none()
        );
        let stopped = SourceSwitchParams {
            request_id: "stop-race".into(),
            expected_source_revision: 2,
            device_id: Some("camera:A".into()),
            ..request
        };
        state
            .live_source_switch
            .lock()
            .unwrap()
            .admit(&stopped)
            .unwrap();
        assert!(sources.snapshot().is_none());
        state.live_source_switch.lock().unwrap().stop("session");
        assert!(
            sources.snapshot().is_none(),
            "late candidate cannot survive Stop authority"
        );
        assert!(
            WindowsLiveSources::for_recovery(&state, "session")
                .await
                .is_err()
        );
        crate::preview_camera::stop_preview_camera(&state).await;
    }

    /// Plan 279 M3: a cut on the D3D11 media path. The scene plan's camera and
    /// both scenes change together, and no camera restarts.
    #[cfg(test)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_cut_changes_the_camera_the_d3d11_session_draws() {
        let (state, first, second) = crate::camera_cut::tests::two_cameras_on_air().await;
        state.live_source_switch.lock().unwrap().start(
            "session".into(),
            crate::protocol::SourceSelection {
                cameras: Vec::new(),
                camera_id: Some(first.clone()),
                screen_id: None,
                window_id: None,
                microphone_id: None,
                test_pattern: false,
            },
        );
        let sources = WindowsLiveSources::new(&state, "session");
        let shown = || async {
            // The session tries again next tick when a lock is taken.
            for _ in 0..200 {
                if let Some(snapshot) = sources.snapshot() {
                    let camera = snapshot
                        .camera
                        .as_ref()
                        .and_then(|camera| camera.source_key())
                        .map(|key| key.id.clone());
                    let scenes = snapshot
                        .edit
                        .scenes()
                        .map(crate::compositor::scene_camera_id)
                        .collect::<Vec<_>>();
                    return (camera, scenes);
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            panic!("the session never read its sources");
        };
        assert_eq!(shown().await, (Some(first.clone()), vec![Some(first); 2]));
        crate::camera_cut::cut_to_camera(&state, &second)
            .await
            .unwrap();
        assert_eq!(shown().await, (Some(second.clone()), vec![Some(second); 2]));
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// #1067: the coordinator lists a session only after its muxer runs, so
    /// the pump's first ticks have no committed snapshot. The startup scene
    /// carries the scene the session committed (its background) and the
    /// requested sources instead.
    #[cfg(test)]
    #[tokio::test]
    async fn windows_live_startup_scene_holds_the_committed_scene_before_the_coordinator() {
        let (events, _) = tokio::sync::broadcast::channel(16);
        let state = crate::state::AppState::new(
            "fixture".into(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        let layout = crate::protocol::default_layout_settings();
        let video = crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Tutorial720p30,
            width: 64,
            height: 36,
            fps: 30,
            bitrate_kbps: 1000,
        };
        let mut scene = crate::scene::default_scene();
        scene.background = Some(crate::protocol::EffectiveSceneBackground {
            asset_id: "background-asset".into(),
            managed_asset_path: String::new(),
            fit: crate::protocol::BackgroundFit::Fill,
            scale: 100.0,
            offset_x: 0.0,
            offset_y: 0.0,
            blur_px: 0.0,
            dim_percent: 0.0,
            saturation_percent: 100.0,
            vignette_percent: 0.0,
            visibility_percent: 20.0,
            live: None,
        });
        crate::compositor::update_compositor_scene(
            &state,
            crate::protocol::CompositorSceneUpdateParams {
                revision: 1,
                scene: Some(scene),
                layout: layout.clone(),
                active_screen: None,
                transition_ms: None,
            },
        )
        .await;
        crate::preview_camera::test_install_live_camera_for_layout(
            &state, "camera:A", &layout, &video,
        )
        .await;
        let requested = crate::protocol::SourceSelection {
            cameras: Vec::new(),
            camera_id: Some("camera:A".into()),
            screen_id: None,
            window_id: None,
            microphone_id: None,
            test_pattern: false,
        };

        let plain = WindowsLiveSources::new(&state, "session");
        assert!(
            plain.snapshot().is_none(),
            "the coordinator has not listed the session yet"
        );
        assert!(
            plain.startup.is_none(),
            "a session without a scene has none"
        );

        let sources = WindowsLiveSources::new(&state, "session")
            .with_startup_scene(requested.clone())
            .await;
        let startup = sources.startup.as_ref().expect("startup scene");
        assert!(
            startup
                .render_edit
                .scenes()
                .next()
                .and_then(|scene| scene.background.as_ref())
                .is_some_and(|background| background.asset_id == "background-asset"),
            "the startup ticks draw the committed background"
        );
        assert_eq!(startup.confirmed, requested);
        assert_eq!(startup.source_revision, 0);
        assert!(
            startup.camera.is_some(),
            "the requested camera is the startup camera"
        );

        let other = WindowsLiveSources::new(&state, "session")
            .with_startup_scene(crate::protocol::SourceSelection {
                camera_id: Some("camera:B".into()),
                ..requested
            })
            .await;
        assert!(
            other.startup.as_ref().unwrap().camera.is_none(),
            "a source the session did not request is never drawn"
        );
        crate::preview_camera::stop_preview_camera(&state).await;
    }

    fn publish_composition(
        textures: Vec<WindowsD3d11TicketedTexture>,
        primary_role: WindowsD3d11MediaRole,
        preview_store: &CompositorFrameStore,
        primary_store: &CompositorFrameStore,
        auxiliary_store: Option<&CompositorFrameStore>,
    ) -> Result<(Option<u64>, u64, Option<u64>), String> {
        let mut preview = None;
        let mut primary = None;
        let mut auxiliary = None;
        for texture in textures {
            match texture.kind {
                WindowsD3d11ComposedTextureKind::PreviewBgra => {
                    preview = Some(publish_texture(
                        texture,
                        WindowsD3d11MediaRole::Preview,
                        WindowsD3d11TextureFormat::Bgra8Unorm,
                        preview_store,
                    )?);
                }
                WindowsD3d11ComposedTextureKind::PrimaryNv12 => {
                    primary = Some(publish_texture(
                        texture,
                        primary_role,
                        WindowsD3d11TextureFormat::Nv12,
                        primary_store,
                    )?);
                }
                WindowsD3d11ComposedTextureKind::AuxiliaryNv12 => {
                    let store = auxiliary_store.ok_or_else(|| {
                        "D3D11 compositor returned an unrequested auxiliary output".to_string()
                    })?;
                    auxiliary = Some(publish_texture(
                        texture,
                        WindowsD3d11MediaRole::Stream,
                        WindowsD3d11TextureFormat::Nv12,
                        store,
                    )?);
                }
                WindowsD3d11ComposedTextureKind::CapturedBgra => {
                    return Err(
                        "D3D11 compositor returned a captured texture as an output".to_string()
                    );
                }
            }
        }
        Ok((
            preview,
            primary.ok_or_else(|| "D3D11 primary output was missing".to_string())?,
            auxiliary,
        ))
    }

    fn publish_texture(
        texture: WindowsD3d11TicketedTexture,
        role: WindowsD3d11MediaRole,
        expected_format: WindowsD3d11TextureFormat,
        store: &CompositorFrameStore,
    ) -> Result<u64, String> {
        let sequence = texture.sequence;
        let width = texture.width;
        let height = texture.height;
        let ticket = ticket_for_role(
            texture,
            role,
            expected_kind(expected_format),
            expected_format,
        )?;
        let pixel_format = match expected_format {
            WindowsD3d11TextureFormat::Bgra8Unorm => {
                CompositorPixelFormat::d3d11_bgra8(width, height)
            }
            WindowsD3d11TextureFormat::Nv12 => CompositorPixelFormat::d3d11_nv12(width, height),
        };
        store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .publish_with_metadata(
                sequence,
                width,
                height,
                pixel_format,
                CompositorFrameExportHandle::d3d11_texture(ticket),
                Instant::now(),
                Vec::new(),
            );
        Ok(sequence)
    }

    fn expected_kind(format: WindowsD3d11TextureFormat) -> WindowsD3d11ComposedTextureKind {
        match format {
            WindowsD3d11TextureFormat::Bgra8Unorm => WindowsD3d11ComposedTextureKind::PreviewBgra,
            WindowsD3d11TextureFormat::Nv12 => WindowsD3d11ComposedTextureKind::PrimaryNv12,
        }
    }

    fn clone_ticket_for_role(
        textures: &[WindowsD3d11TicketedTexture],
        role: WindowsD3d11MediaRole,
        expected_kind: WindowsD3d11ComposedTextureKind,
        expected_format: WindowsD3d11TextureFormat,
    ) -> Option<WindowsD3d11TextureLeaseTicket> {
        let texture = textures.iter().find(|texture| {
            texture.kind == expected_kind && texture.lease.format == expected_format
        })?;
        texture
            .tickets
            .iter()
            .find(|ticket| ticket.metadata().role == role)
            .cloned()
    }

    pub(super) fn ticket_for_role(
        mut texture: WindowsD3d11TicketedTexture,
        role: WindowsD3d11MediaRole,
        expected_kind: WindowsD3d11ComposedTextureKind,
        expected_format: WindowsD3d11TextureFormat,
    ) -> Result<WindowsD3d11TextureLeaseTicket, String> {
        if texture.kind != expected_kind
            && !(expected_format == WindowsD3d11TextureFormat::Nv12
                && texture.kind == WindowsD3d11ComposedTextureKind::AuxiliaryNv12)
        {
            return Err(format!(
                "D3D11 ticket kind {:?} did not match expected {:?}",
                texture.kind, expected_kind
            ));
        }
        if texture.lease.format != expected_format {
            return Err(format!(
                "D3D11 ticket format {:?} did not match expected {:?}",
                texture.lease.format, expected_format
            ));
        }
        let ticket_index = texture
            .tickets
            .iter()
            .position(|ticket| ticket.metadata().role == role)
            .ok_or_else(|| format!("D3D11 output did not grant the {role:?} role"))?;
        Ok(texture.tickets.swap_remove(ticket_index))
    }
}

#[cfg(target_os = "windows")]
pub(crate) mod benchmark;

#[cfg(target_os = "windows")]
pub(crate) use runtime::{
    WindowsD3d11CameraInput, WindowsD3d11EncoderTicketSource,
    WindowsD3d11EncoderTicketSourceSnapshot, WindowsD3d11OverlayInput,
    WindowsD3d11SessionDiagnosticsSnapshot, WindowsD3d11SessionMonitor, WindowsD3d11SessionPump,
    WindowsLiveSources,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Plan 186 S4: a banner layer on D3D11 lands on the same pixels the CPU
    /// and Metal paths draw (the shared `banner_draw_rect` oracle, pinned by
    /// `protocol-fixtures/banner-geometry.json`), and banners stack above the
    /// scene and the takeover and below captions.
    #[test]
    fn windows_banner_layers_sit_between_scene_and_captions() {
        // The fixture's "wide default 1080p" case: a 2400 x 400 banner in the
        // default wide place lands at (384, 845) as 1152 x 192.
        let rect = crate::overlay_layout::OverlayRect::new(0.2, 0.782222, 0.6, 0.177778);
        let draw_rect = crate::banners::banner_draw_rect(2400, 400, 1920, 1080, rect);
        assert_eq!(draw_rect, (384, 845, 1152, 192));
        let transform = windows_d3d11_banner_layer_transform(draw_rect, (1920, 1080));
        assert_eq!(transform.x, 384.0 / 1920.0);
        assert_eq!(transform.y, 845.0 / 1080.0);
        assert_eq!(transform.width, 1152.0 / 1920.0);
        assert_eq!(transform.height, 192.0 / 1080.0);
        // Back to pixels the transform is exactly the draw rect.
        assert_eq!((transform.x * 1920.0).round(), 384.0);
        assert_eq!((transform.height * 1080.0).round(), 192.0);

        // Stacking: z 6 to 9 in Assets order, above the takeover and the
        // scene sources (z 0 and their order) and below captions (z 10).
        let zs: Vec<i32> = (0..6).map(windows_d3d11_banner_z_index).collect();
        assert_eq!(zs, vec![6, 7, 8, 9, 9, 9]);
        assert!(zs.windows(2).all(|pair| pair[0] <= pair[1]));
        const { assert!(WINDOWS_D3D11_BANNER_Z_INDEX_BASE > 0) };
        const {
            assert!(
                WINDOWS_D3D11_BANNER_Z_INDEX_TOP < 10,
                "captions draw at z 10"
            )
        };
    }

    fn draws_on(
        targets: Option<crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets>,
        output: crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets,
    ) -> bool {
        targets.is_some_and(|targets| targets.union(output) == targets)
    }

    /// Plan 205 S8, the three cases the slice names: record + stream with a
    /// stream-only Buddy and a recording-only banner (the Preview has both,
    /// the recording only the banner, the stream only the Buddy); record
    /// only (the Preview drops a stream-only item); buffer only (the Preview
    /// has a stream-only item, the ring does not).
    #[test]
    fn the_preview_draws_the_program_and_each_encoded_leg_keeps_its_plan() {
        use crate::overlay_layout::{OverlayAuxLeg, OverlaySessionShape, program_shows};
        use crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets as Targets;

        let split = OverlaySessionShape {
            record_enabled: true,
            stream_enabled: true,
            aux_leg: OverlayAuxLeg::Stream,
        };
        let record = OverlaySessionShape {
            record_enabled: true,
            stream_enabled: false,
            aux_leg: OverlayAuxLeg::None,
        };
        let stream_only = |shape: OverlaySessionShape, program: Option<OverlaySessionShape>| {
            item_targets_for(shape, program, true, false)
        };
        let recording_only = |shape: OverlaySessionShape, program: Option<OverlaySessionShape>| {
            item_targets_for(shape, program, false, true)
        };

        // Record + stream, split leg.
        let buddy = stream_only(split, Some(split));
        assert_eq!(
            buddy,
            WindowsD3d11ItemTargets {
                primary_canvas: None,
                auxiliary_canvas: Some(Targets::AUXILIARY.union(Targets::PREVIEW)),
            }
        );
        let banner = recording_only(split, Some(split));
        assert_eq!(
            banner,
            WindowsD3d11ItemTargets {
                primary_canvas: Some(Targets::PRIMARY.union(Targets::PREVIEW)),
                auxiliary_canvas: None,
            }
        );
        // An item both legs burn is in the Preview once, from the primary's
        // layer; the stream leg's layer is the stream's alone.
        assert_eq!(
            item_targets_for(split, Some(split), true, true),
            WindowsD3d11ItemTargets {
                primary_canvas: Some(Targets::PRIMARY.union(Targets::PREVIEW)),
                auxiliary_canvas: Some(Targets::AUXILIARY),
            }
        );

        // Record only: a stream-only item goes nowhere, and the Preview says so.
        assert_eq!(
            stream_only(record, Some(record)),
            WindowsD3d11ItemTargets {
                primary_canvas: None,
                auxiliary_canvas: None,
            }
        );
        assert!(!program_shows(Some(record), true, false));

        // Buffer only (D2): the ring keeps the recording plan, the Preview
        // shows the idle program.
        assert_eq!(
            stream_only(record, None),
            WindowsD3d11ItemTargets {
                primary_canvas: Some(Targets::PREVIEW),
                auxiliary_canvas: None,
            }
        );
        assert_eq!(
            recording_only(record, None),
            WindowsD3d11ItemTargets {
                primary_canvas: Some(Targets::PRIMARY.union(Targets::PREVIEW)),
                auxiliary_canvas: None,
            }
        );
    }

    /// The item's targets for a session shape and a pair of switches, the
    /// way the pump's inputs are built: the leg plan with the D13 fallback
    /// (`overlay_session_plans`, `banner_leg_carries`) and `program_shows`.
    fn item_targets_for(
        shape: crate::overlay_layout::OverlaySessionShape,
        program_shape: Option<crate::overlay_layout::OverlaySessionShape>,
        show_on_stream: bool,
        show_in_recording: bool,
    ) -> WindowsD3d11ItemTargets {
        let plan = crate::overlay_layout::overlay_leg_plan(
            shape.record_enabled,
            shape.stream_enabled,
            shape.aux_leg,
            show_on_stream,
            show_in_recording,
        );
        let plan = if plan.needs_split {
            plan.shared_leg_fallback()
        } else {
            plan
        };
        windows_d3d11_item_targets(
            plan.primary,
            plan.aux,
            crate::overlay_layout::program_shows(program_shape, show_on_stream, show_in_recording),
        )
    }

    /// Plan 205 S8, the whole table: over every session shape the D3D11 path
    /// runs (record, stream, record + stream on one leg or a split leg, and
    /// a buffer-only ring) and every switch pair, the Preview draws an item
    /// exactly once when the program carries it and never otherwise, and
    /// each encoded leg's layer exists exactly when its plan burns the item.
    #[test]
    fn the_preview_bit_follows_program_shows_over_every_d3d11_session_shape() {
        use crate::overlay_layout::{OverlayAuxLeg, OverlaySessionShape, program_shows};
        use crate::windows_d3d11_compositor::WindowsD3d11SceneOutputTargets as Targets;

        let shape = |record_enabled: bool, stream_enabled: bool, aux_leg: OverlayAuxLeg| {
            OverlaySessionShape {
                record_enabled,
                stream_enabled,
                aux_leg,
            }
        };
        let sessions = [
            ("record only", shape(true, false, OverlayAuxLeg::None), true),
            ("stream only", shape(false, true, OverlayAuxLeg::None), true),
            (
                "record + stream, one leg",
                shape(true, true, OverlayAuxLeg::None),
                true,
            ),
            (
                "record + stream, split",
                shape(true, true, OverlayAuxLeg::Stream),
                true,
            ),
            (
                "buffer only",
                shape(true, false, OverlayAuxLeg::None),
                false,
            ),
        ];
        for (name, session, is_output) in sessions {
            let program_shape = is_output.then_some(session);
            for (show_on_stream, show_in_recording) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let plan = crate::overlay_layout::overlay_leg_plan(
                    session.record_enabled,
                    session.stream_enabled,
                    session.aux_leg,
                    show_on_stream,
                    show_in_recording,
                );
                let plan = if plan.needs_split {
                    plan.shared_leg_fallback()
                } else {
                    plan
                };
                let targets =
                    item_targets_for(session, program_shape, show_on_stream, show_in_recording);
                let case =
                    format!("{name}, on_stream={show_on_stream}, in_rec={show_in_recording}");
                let in_preview = usize::from(draws_on(targets.primary_canvas, Targets::PREVIEW))
                    + usize::from(draws_on(targets.auxiliary_canvas, Targets::PREVIEW));
                assert_eq!(
                    in_preview,
                    usize::from(program_shows(
                        program_shape,
                        show_on_stream,
                        show_in_recording
                    )),
                    "{case}: the Preview draws the item once when the program carries it"
                );
                assert_eq!(
                    draws_on(targets.primary_canvas, Targets::PRIMARY),
                    plan.primary,
                    "{case}: the primary leg keeps its own plan"
                );
                assert_eq!(
                    targets.auxiliary_canvas.is_some(),
                    plan.aux,
                    "{case}: the auxiliary leg keeps its own plan"
                );
                assert!(
                    targets
                        .auxiliary_canvas
                        .is_none_or(|aux| aux.union(Targets::AUXILIARY) == aux),
                    "{case}: the auxiliary canvas layer is the auxiliary leg's"
                );
                assert!(
                    !draws_on(targets.primary_canvas, Targets::AUXILIARY)
                        && !draws_on(targets.auxiliary_canvas, Targets::PRIMARY),
                    "{case}: no layer crosses legs"
                );
            }
        }
    }

    /// Every sleep wakes a little late. Pacing each tick relative to its own
    /// start added that overshoot to every period (the GTX 1650 run measured
    /// 57.9 fps for a 60 fps pump, and the CFR writer recorded the shortfall
    /// as skipped frames); the grid absorbs it.
    #[test]
    fn render_ticks_stay_on_the_wall_clock_grid_despite_sleep_overshoot() {
        use std::time::{Duration, Instant};

        let interval = Duration::from_secs_f64(1.0 / 60.0);
        let overshoot = Duration::from_micros(600);
        let origin = Instant::now();
        let ten_seconds = origin + Duration::from_secs(10);
        let ticks_within_ten_seconds = |next_start: &mut dyn FnMut(Instant) -> Instant| {
            let mut started_at = origin;
            let mut ticks = 0;
            while started_at < ten_seconds {
                ticks += 1;
                started_at = next_start(started_at);
            }
            ticks
        };

        let relative =
            ticks_within_ten_seconds(&mut |started_at| started_at + interval + overshoot);
        assert_eq!(relative, 580, "the old pacing loses ~3% of a 60 fps pump");

        let mut due = origin;
        let grid = ticks_within_ten_seconds(&mut |started_at| {
            due = windows_d3d11_next_render_tick_due(due, started_at, interval);
            due + overshoot
        });
        assert_eq!(grid, 600);

        // A slightly late tick keeps the grid; a stalled one skips the points
        // it missed instead of bursting through them.
        assert_eq!(
            windows_d3d11_next_render_tick_due(origin, origin + overshoot, interval),
            origin + interval
        );
        assert_eq!(
            windows_d3d11_next_render_tick_due(origin, origin + interval * 5 / 2, interval),
            origin + interval * 3
        );
        assert_eq!(
            windows_d3d11_next_render_tick_due(origin + interval, origin, interval),
            origin + interval * 2,
            "an early start never moves the grid backwards"
        );
    }

    #[test]
    fn the_buddy_clock_is_the_output_sequence_over_the_fps() {
        assert_eq!(windows_d3d11_buddy_clock_seconds(0, 30), 0.0);
        assert_eq!(windows_d3d11_buddy_clock_seconds(30, 30), 1.0);
        assert_eq!(windows_d3d11_buddy_clock_seconds(90, 60), 1.5);
        // The same tick is the same time, to the bit.
        assert_eq!(
            windows_d3d11_buddy_clock_seconds(1234, 30).to_bits(),
            windows_d3d11_buddy_clock_seconds(1234, 30).to_bits()
        );
        // A tick later is one frame later.
        let step = windows_d3d11_buddy_clock_seconds(1235, 30)
            - windows_d3d11_buddy_clock_seconds(1234, 30);
        assert!((step - 1.0 / 30.0).abs() < 1e-12, "{step}");
    }

    fn request() -> WindowsD3d11SessionRequest {
        WindowsD3d11SessionRequest {
            platform_supported: true,
            screen_id: Some("screen:dxgi:00000000000003f1:2".to_string()),
            window_selected: false,
            screen_available: true,
            source_width: Some(1920),
            source_height: Some(1080),
            supported_layout: true,
            camera_required: false,
            camera_source_available: false,
            unsupported_scene_features: Vec::new(),
            media_foundation_selected: true,
            record_enabled: true,
            stream_enabled: true,
            primary: WindowsD3d11VideoPlan {
                width: 1920,
                height: 1080,
                fps: 30,
                bitrate_kbps: 8_000,
            },
            auxiliary: None,
        }
    }

    #[test]
    fn windows_d3d11_overlay_layer_geometry_follows_the_shared_rect_oracle() {
        use crate::captions::{CaptionOverlayPosition, OverlayPlacement};
        use crate::comment_highlight::CommentHighlightAnchor;
        use crate::overlay_layout::OverlayRect;

        let legacy = |placement: OverlayPlacement, width: u32, height: u32| {
            placement.rect_for_canvas(width, height)
        };
        // 1920x1080: margin = round(1080 * 0.04) = 43 px on BOTH axes.
        let (right, crop) = windows_d3d11_overlay_layer_geometry(
            (600, 200),
            (1920, 1080),
            legacy(CommentHighlightAnchor::BottomRight.into(), 1920, 1080),
            0,
        );
        assert_eq!(right.x, (1920 - 600 - 43) as f32 / 1920.0);
        assert_eq!(right.y, (1080 - 200 - 43) as f32 / 1080.0);
        assert_eq!(right.width, 600.0 / 1920.0);
        assert_eq!(right.height, 200.0 / 1080.0);
        assert_eq!(
            (crop.left, crop.top, crop.right, crop.bottom),
            (0.0, 0.0, 0.0, 0.0)
        );

        let (left, _) = windows_d3d11_overlay_layer_geometry(
            (600, 200),
            (1920, 1080),
            legacy(CommentHighlightAnchor::TopLeft.into(), 1920, 1080),
            0,
        );
        assert_eq!(left.x, 43.0 / 1920.0);
        assert_eq!(left.y, 43.0 / 1080.0);

        // Vertical 1080x1920: side margin round(1920 * 0.04) = 77 px; the top
        // edge keeps the portrait platform safe area, round(1920 * 0.08) = 154
        // px (plan 077).
        let (vertical, _) = windows_d3d11_overlay_layer_geometry(
            (600, 200),
            (1080, 1920),
            legacy(CommentHighlightAnchor::TopRight.into(), 1080, 1920),
            0,
        );
        assert_eq!(vertical.x, (1080 - 600 - 77) as f32 / 1080.0);
        assert_eq!(vertical.y, 154.0 / 1920.0);

        // Captions stay centred and honour the collision inset.
        let (caption, _) = windows_d3d11_overlay_layer_geometry(
            (1000, 100),
            (1920, 1080),
            legacy(
                OverlayPlacement::from(CaptionOverlayPosition::Top),
                1920,
                1080,
            ),
            222,
        );
        assert_eq!(caption.x, 460.0 / 1920.0);
        assert_eq!(caption.y, (43 + 222) as f32 / 1080.0);

        // A placed rect (plan 164): the bitmap sits at the rect's top-left.
        let (placed, placed_crop) = windows_d3d11_overlay_layer_geometry(
            (200, 100),
            (1280, 720),
            OverlayRect::new(0.1, 0.2, 0.25, 0.2),
            0,
        );
        assert_eq!(placed.x, 128.0 / 1280.0);
        assert_eq!(placed.y, 144.0 / 720.0);
        assert_eq!(placed.width, 200.0 / 1280.0);
        assert_eq!(placed.height, 100.0 / 720.0);
        assert_eq!((placed_crop.left, placed_crop.right), (0.0, 0.0));

        // Over-wide overlays centre-crop to the full-canvas rect.
        let (wide, wide_crop) = windows_d3d11_overlay_layer_geometry(
            (2400, 100),
            (1920, 1080),
            OverlayRect::new(0.0, 0.0, 1.0, 1.0),
            0,
        );
        assert_eq!((wide.x, wide.width), (0.0, 1.0));
        assert_eq!((wide_crop.left, wide_crop.right), (0.1, 0.1));
    }

    #[test]
    fn windows_d3d11_ticket_source_treats_every_stopped_pump_as_terminal() {
        assert_eq!(
            windows_d3d11_terminal_source_error(Some("device removed"), true).as_deref(),
            Some("device removed")
        );
        assert_eq!(
            windows_d3d11_terminal_source_error(None, true).as_deref(),
            Some("D3D11 session pump stopped without a terminal result")
        );
        assert_eq!(windows_d3d11_terminal_source_error(None, false), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_d3d11_render_tick_overrun_accounting_is_interval_relative() {
        use std::time::Duration;

        let interval = Duration::from_millis(33);
        assert_eq!(
            runtime::tick_overrun_micros(Duration::from_millis(20), interval),
            None
        );
        assert_eq!(runtime::tick_overrun_micros(interval, interval), None);
        assert_eq!(
            runtime::tick_overrun_micros(Duration::from_millis(34), interval),
            Some(1_000)
        );
        assert_eq!(
            runtime::tick_overrun_micros(Duration::from_secs(3600), Duration::from_micros(1)),
            Some(3_599_999_999)
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_d3d11_pump_snapshot_defaults_render_telemetry_to_zero() {
        let snapshot = runtime::WindowsD3d11SessionPumpSnapshot::default();
        assert_eq!(snapshot.render_ticks, 0);
        assert_eq!(snapshot.render_tick_overruns, 0);
        assert_eq!(snapshot.render_tick_lag_max_us, 0);
        assert_eq!(snapshot.render_compose_stage_max_us, 0);
        assert_eq!(snapshot.render_publish_stage_max_us, 0);
    }

    #[test]
    fn windows_d3d11_sessions_size_deep_render_pools() {
        // Screen-only sessions get the same depth as screen-camera ones (#280).
        assert_eq!(WINDOWS_D3D11_RENDER_POOL_SLOTS, 5);
    }

    #[test]
    fn windows_d3d11_record_encoder_pipelines_and_live_keeps_low_latency() {
        // #1042: a recording trades latency for headroom against Quick Sync's
        // hold time; a live leg keeps the shipped low-latency depth.
        let live = windows_d3d11_primary_encoder_plan(false, false, 60);
        assert_eq!(
            live,
            WindowsD3d11PrimaryEncoderPlan {
                low_latency: true,
                in_flight: 2,
                nv12_slots: WINDOWS_D3D11_RENDER_POOL_SLOTS,
            }
        );
        assert_eq!(windows_d3d11_primary_encoder_plan(false, true, 60), live);
        assert_eq!(windows_d3d11_primary_encoder_plan(false, false, 30), live);

        // A recording's queue covers a 400 ms Quick Sync stall at its rate
        // (#3113), up to the NV12 ceiling.
        let record_30 = windows_d3d11_primary_encoder_plan(true, false, 30);
        assert!(!record_30.low_latency);
        assert_eq!(record_30.in_flight, 12);
        assert_eq!(record_30.nv12_slots, 14);
        let record_60 = windows_d3d11_primary_encoder_plan(true, false, 60);
        assert_eq!(record_60.in_flight, 14);
        assert_eq!(record_60.nv12_slots, WINDOWS_D3D11_NV12_POOL_CEILING);
        // Never shallower than the depth #1362 shipped.
        let record_5 = windows_d3d11_primary_encoder_plan(true, false, 5);
        assert_eq!(record_5.in_flight, WINDOWS_D3D11_RECORD_MIN_IN_FLIGHT);

        // With a Stream leg the Record queue gives up the auxiliary bucket.
        let record_and_stream_60 = windows_d3d11_primary_encoder_plan(true, true, 60);
        assert!(!record_and_stream_60.low_latency);
        assert_eq!(record_and_stream_60.in_flight, 11);
        assert_eq!(record_and_stream_60.nv12_slots, 13);
        let record_and_stream_30 = windows_d3d11_primary_encoder_plan(true, true, 30);
        assert_eq!(record_and_stream_30.in_flight, 11);
        assert_eq!(record_and_stream_30.nv12_slots, 13);

        // A rate past the ceiling is clamped, never overflowed.
        let record_max = windows_d3d11_primary_encoder_plan(true, false, u32::MAX);
        assert_eq!(record_max.nv12_slots, WINDOWS_D3D11_NV12_POOL_CEILING);

        // One texture being composed and the newest published frame stay
        // outside the encoder, and both legs fit the NV12 ceiling.
        for plan in [
            live,
            record_60,
            record_30,
            record_5,
            record_and_stream_60,
            record_and_stream_30,
            record_max,
        ] {
            assert!(plan.in_flight + 2 <= plan.nv12_slots);
            assert!(plan.nv12_slots <= WINDOWS_D3D11_NV12_POOL_CEILING);
        }
        for plan in [record_and_stream_60, record_and_stream_30] {
            assert!(
                plan.nv12_slots + WINDOWS_D3D11_AUXILIARY_NV12_SLOTS
                    <= WINDOWS_D3D11_NV12_POOL_CEILING
            );
        }
    }

    #[test]
    fn windows_d3d11_record_start_falls_back_to_the_shipped_depth_when_the_deeper_pool_fails() {
        use crate::windows_d3d11_device::WindowsD3d11ErrorCode;

        // #3113: at 4K30 the 400 ms Record queue holds 14 NV12 surfaces; a
        // device that cannot create them retries with the 8 that #1042
        // shipped before the session leaves the D3D11 path.
        let record_30 = windows_d3d11_primary_encoder_plans(true, false, 30);
        assert_eq!(
            record_30
                .iter()
                .map(|plan| (plan.in_flight, plan.nv12_slots))
                .collect::<Vec<_>>(),
            [(12, 14), (6, 8)]
        );
        assert!(record_30.iter().all(|plan| !plan.low_latency));
        let nv12_4k_bytes = 3840 * 2160 * 3 / 2;
        let extra_mib =
            (record_30[0].nv12_slots - record_30[1].nv12_slots) * nv12_4k_bytes / (1024 * 1024);
        assert_eq!(extra_mib, 71);

        let record_60 = windows_d3d11_primary_encoder_plans(true, false, 60);
        assert_eq!(
            record_60
                .iter()
                .map(|plan| (plan.in_flight, plan.nv12_slots))
                .collect::<Vec<_>>(),
            [(14, 16), (12, 14)]
        );
        let record_and_stream_30 = windows_d3d11_primary_encoder_plans(true, true, 30);
        assert_eq!(
            record_and_stream_30
                .iter()
                .map(|plan| (plan.in_flight, plan.nv12_slots))
                .collect::<Vec<_>>(),
            [(11, 13), (6, 8)]
        );

        // No shallower plan to retry: a live leg, or a rate both budgets
        // clamp to the same depth.
        assert_eq!(
            windows_d3d11_primary_encoder_plans(false, false, 60),
            [windows_d3d11_primary_encoder_plan(false, false, 60)]
        );
        assert_eq!(
            windows_d3d11_primary_encoder_plans(true, false, 5),
            [windows_d3d11_primary_encoder_plan(true, false, 5)]
        );
        assert_eq!(
            windows_d3d11_primary_encoder_plans(true, false, 120).len(),
            1
        );

        // Only a texture allocation failure retries; anything else is the
        // same on a shallower pool.
        assert!(windows_d3d11_retry_at_shallower_depth(
            WindowsD3d11ErrorCode::TextureCreationFailed
        ));
        for code in [
            WindowsD3d11ErrorCode::AdapterNotFound,
            WindowsD3d11ErrorCode::DeviceCreationFailed,
            WindowsD3d11ErrorCode::DeviceLost,
            WindowsD3d11ErrorCode::AdapterMismatch,
            WindowsD3d11ErrorCode::GenerationClosing,
        ] {
            assert!(!windows_d3d11_retry_at_shallower_depth(code), "{code:?}");
        }
    }

    /// #3619: a monitor on the second card, whose encoder does not start
    /// there. The first start tries the monitor's own adapter, then the
    /// other; later starts go straight to the one that worked, until DXGI
    /// lists the adapters in another order.
    #[test]
    fn windows_d3d11_media_tries_the_monitors_adapter_first_and_remembers_the_one_that_worked() {
        let luid = crate::windows_d3d11_device::DxgiAdapterLuid::from_u64;
        let (intel, nvidia) = (luid(1), luid(2));
        let hardware = [intel, nvidia];
        assert_eq!(
            media_adapter_order(nvidia, &hardware, None),
            [nvidia, intel],
            "the monitor's own adapter first"
        );
        assert_eq!(media_adapter_order(intel, &[intel], None), [intel]);

        let mut memory = MediaAdapterMemory {
            hardware: hardware.to_vec(),
            works_on: intel,
        };
        assert_eq!(
            media_adapter_order(nvidia, &hardware, Some(&memory)),
            [intel, nvidia],
            "no second wait for the refusal"
        );
        assert_eq!(
            media_adapter_order(nvidia, &[nvidia, intel], Some(&memory)),
            [nvidia, intel],
            "the monitor's card is first now, and its encoder may start"
        );

        // The monitor's own adapter worked after the remembered one failed:
        // it is tried once, and the others stay in reach.
        memory.works_on = nvidia;
        assert_eq!(
            media_adapter_order(nvidia, &hardware, Some(&memory)),
            [nvidia, intel]
        );
        let three = [intel, nvidia, luid(3)];
        let remembered = MediaAdapterMemory {
            hardware: three.to_vec(),
            works_on: luid(3),
        };
        assert_eq!(
            media_adapter_order(nvidia, &three, Some(&remembered)),
            [luid(3), nvidia, intel]
        );
    }

    /// Review of #3625: the monitor's own card refused one heavy take. A light
    /// one still starts there, and so does the same size without the stream.
    #[test]
    fn windows_d3d11_media_remembers_a_refused_setup_and_not_the_card() {
        use crate::windows_d3d11_device::{WindowsD3d11Error, WindowsD3d11ErrorCode};

        let luid = crate::windows_d3d11_device::DxgiAdapterLuid::from_u64;
        let (own, other) = (luid(1), luid(2));
        let hardware = [own, other];
        let video = |width, height, fps| WindowsD3d11VideoPlan {
            width,
            height,
            fps,
            bitrate_kbps: 12_000,
        };
        let light = MediaEncoderSetup::new(video(1920, 1080, 30), None);
        let heavy = MediaEncoderSetup::new(video(2560, 1440, 60), Some(video(1920, 1080, 60)));
        let heavy_without_stream = MediaEncoderSetup::new(video(2560, 1440, 60), None);

        let mut memories = MediaAdapterMemories::default();
        memories.remember(own, heavy, &hardware, other);
        assert_eq!(memories.order(own, heavy, &hardware), [other, own]);
        assert_eq!(memories.order(own, light, &hardware), [own, other]);
        assert_eq!(
            memories.order(own, heavy_without_stream, &hardware),
            [own, other]
        );
        assert_eq!(memories.order(other, heavy, &hardware), [other, own]);

        // A slow moment and taken sessions are no verdict on the card.
        let refusal = |code, detail: &str| {
            encoder_refusal_lasts(&WindowsD3d11Error {
                code,
                detail: detail.to_string(),
            })
        };
        let refused = WindowsD3d11ErrorCode::EncoderUnavailable;
        assert!(refusal(refused, "stage=process-output HRESULT=0x8000FFFF"));
        assert!(!refusal(refused, "stage=need-input: no credit"));
        assert!(!refusal(
            refused,
            "stage=set-output-type HRESULT=0xC00D6D76"
        ));
        assert!(!refusal(
            WindowsD3d11ErrorCode::ResponseTimeout,
            "D3D11 media response was not received"
        ));
    }

    /// #3619: a recovery whose first adapter refused the encoder runs one
    /// generation later. Any other gap is still refused.
    #[test]
    fn windows_d3d11_recovery_accepts_its_own_later_try_and_no_other_gap() {
        assert!(recovered_generation_follows(7, 8, 8).is_ok());
        assert!(recovered_generation_follows(7, 8, 9).is_ok());
        for (first_try, recovered) in [(9, 9), (7, 8), (7, 7), (8, 7), (0, 0)] {
            assert!(
                recovered_generation_follows(7, first_try, recovered).is_err(),
                "{first_try} then {recovered}"
            );
        }
    }

    #[test]
    fn windows_d3d11_media_env_selects_auto_required_and_disabled() {
        assert_eq!(
            WindowsD3d11MediaMode::from_env_values(None, None).unwrap(),
            WindowsD3d11MediaMode::Automatic
        );
        assert_eq!(
            WindowsD3d11MediaMode::from_env_values(Some("disabled"), None).unwrap(),
            WindowsD3d11MediaMode::Disabled
        );
        assert_eq!(
            WindowsD3d11MediaMode::from_env_values(Some("auto"), Some("1")).unwrap(),
            WindowsD3d11MediaMode::Required
        );
        assert!(WindowsD3d11MediaMode::from_env_values(Some("off"), Some("true")).is_err());
        assert!(WindowsD3d11MediaMode::from_env_values(Some("surprise"), None).is_err());
    }

    #[test]
    fn windows_source_presenter_liveness_distinguishes_unavailable_inputs_none_and_takeover() {
        let mut scene = crate::scene::default_scene();
        assert!(windows_scene_sources_live(
            [&scene].into_iter(),
            false,
            false,
            None
        ));
        let transform = crate::protocol::SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        };
        scene.sources.push(crate::protocol::SceneSource {
            id: "capture".into(),
            name: "Screen".into(),
            kind: crate::protocol::SceneSourceKind::Screen,
            device_id: Some("screen:A".into()),
            transform: transform.clone(),
            default_transform: transform,
            visible: true,
            locked: false,
        });
        assert!(!windows_scene_sources_live(
            [&scene].into_iter(),
            true,
            false,
            None
        ));
        assert!(
            windows_scene_sources_live([&scene].into_iter(), false, true, None),
            "static healthy capture remains live"
        );
        scene.sources[0].kind = crate::protocol::SceneSourceKind::Camera;
        assert!(!windows_scene_sources_live(
            [&scene].into_iter(),
            false,
            true,
            None
        ));
        assert!(windows_scene_sources_live(
            [&scene].into_iter(),
            true,
            false,
            None
        ));
        assert!(windows_scene_sources_live(
            [&scene].into_iter(),
            false,
            false,
            Some(true)
        ));
        assert!(!windows_scene_sources_live(
            [&scene].into_iter(),
            true,
            true,
            Some(false)
        ));
        scene.sources[0].device_id = None;
        assert!(
            windows_scene_sources_live([&scene].into_iter(), false, false, None),
            "intentional camera None is a valid black scene"
        );
    }

    #[test]
    fn windows_d3d11_cfr_repeats_retained_static_source_at_render_cadence() {
        // The capture owner waits on its own thread (the pump only looks for
        // the answer), so a static source costs the pump nothing. The wait
        // must span the refresh, and end long before the next 60 fps tick.
        const {
            assert!(WINDOWS_D3D11_CAPTURE_POLL_WAIT_MS >= 2);
            assert!(WINDOWS_D3D11_CAPTURE_POLL_WAIT_MS * 2 < 1000 / 60);
        }
        let mut sequencer = WindowsD3d11CfrSequencer::default();
        let first = sequencer.advance(Some(41)).unwrap().unwrap();
        let repeats = [
            sequencer.advance(None).unwrap().unwrap(),
            sequencer.advance(None).unwrap().unwrap(),
            sequencer.advance(None).unwrap().unwrap(),
        ];

        assert_eq!(first.output_sequence, 1);
        assert_eq!(first.source_sequence, 41);
        assert!(!first.repeated_source);
        assert_eq!(
            repeats.map(|tick| (tick.output_sequence, tick.source_sequence)),
            [(2, 41), (3, 41), (4, 41)]
        );
        assert!(repeats.iter().all(|tick| tick.repeated_source));
    }

    /// A capture owner with `textures` textures. It answers a request
    /// `answer_after` ticks later, never within the tick that asked.
    struct FakeCapture {
        textures: usize,
        answer_after: u64,
        fails_on_tick: Option<u64>,
        asked: Vec<u64>,
    }

    /// Runs the poll the way the media loop does (take the answer, use it, ask
    /// again) and returns the ticks that got a new picture.
    fn ticks_with_a_new_picture(ticks: u64, capture: &mut FakeCapture) -> Vec<u64> {
        let mut pending: Option<u64> = None;
        let mut picture_in_hand = false;
        let mut native_capture = true;
        let mut fresh = Vec::new();
        for tick in 0..ticks {
            let (answer, turn) = take_capture_answer(&mut pending, |asked_on| {
                (tick >= *asked_on + capture.answer_after)
                    .then_some(capture.fails_on_tick != Some(tick))
            });
            match answer {
                // The new picture replaces the one in hand and frees it.
                Some(true) => {
                    picture_in_hand = true;
                    fresh.push(tick);
                }
                Some(false) => native_capture = false,
                None => {}
            }
            turn.ask_next(&mut pending, native_capture, || {
                assert!(
                    usize::from(picture_in_hand) < capture.textures,
                    "no free texture on tick {tick}"
                );
                capture.asked.push(tick);
                Ok::<_, ()>(tick)
            })
            .unwrap();
        }
        fresh
    }

    #[test]
    fn windows_d3d11_capture_poll_takes_a_new_picture_on_every_tick() {
        let mut capture = FakeCapture {
            textures: 2,
            answer_after: 1,
            fails_on_tick: None,
            asked: Vec::new(),
        };
        assert_eq!(
            ticks_with_a_new_picture(30, &mut capture),
            (1..30).collect::<Vec<_>>(),
            "a moving screen must give every tick after the first a new picture"
        );
        // An owner that needs two ticks is asked again as soon as it answers.
        capture.answer_after = 2;
        assert_eq!(
            ticks_with_a_new_picture(9, &mut capture),
            vec![2, 4, 6, 8],
            "a slow answer is waited for, never asked for twice"
        );
    }

    #[test]
    fn windows_d3d11_capture_poll_asks_for_nothing_while_it_may_not() {
        // Hidden (plan 210 D8) or retired: no request may start.
        let mut pending: Option<u8> = None;
        let (answer, turn) = take_capture_answer(&mut pending, |_| Some(()));
        assert!(answer.is_none());
        turn.ask_next(&mut pending, false, || -> Result<u8, ()> {
            panic!("asked while it may not")
        })
        .unwrap();
        assert!(pending.is_none());
        // The answer in flight is still collected, so the caller can drop it.
        pending = Some(1);
        let (answer, turn) = take_capture_answer(&mut pending, |_| Some(()));
        assert!(answer.is_some());
        turn.ask_next(&mut pending, false, || -> Result<u8, ()> {
            panic!("asked while it may not")
        })
        .unwrap();
        assert!(pending.is_none());
    }

    #[test]
    fn windows_d3d11_capture_poll_never_asks_a_failed_capture_again() {
        let mut capture = FakeCapture {
            textures: 2,
            answer_after: 1,
            fails_on_tick: Some(4),
            asked: Vec::new(),
        };
        // The failure is seen before the tick asks: tick 4 asks for nothing.
        assert_eq!(ticks_with_a_new_picture(8, &mut capture), vec![1, 2, 3]);
        assert_eq!(capture.asked, vec![0, 1, 2, 3]);
    }

    /// A Hide and a Show inside one request: it stays the only one, so the
    /// capture never refuses a second one as already in flight.
    #[test]
    fn windows_d3d11_capture_poll_keeps_one_request_across_a_quick_hide_and_show() {
        let mut pending = Some(1_u8);
        for hidden in [true, false] {
            let (answer, turn) = take_capture_answer(&mut pending, |_| None::<()>);
            assert!(answer.is_none(), "still in flight");
            turn.ask_next(&mut pending, !hidden, || -> Result<u8, ()> {
                panic!("asked again while a request is in flight")
            })
            .unwrap();
        }
        assert_eq!(pending, Some(1));
    }

    #[test]
    fn b7_only_ticks_that_hold_a_captured_screen_frame_count_as_held() {
        let mut sequencer = WindowsD3d11CfrSequencer::default();
        let fresh = sequencer.advance(Some(41)).unwrap().unwrap();
        let held = sequencer.advance(None).unwrap().unwrap();
        // A fresh capture frame is not a hold.
        assert!(!super::tick_held_screen_frame(&fresh, false));
        // The captured frame already on air, capture healthy: a hold.
        assert!(super::tick_held_screen_frame(&held, false));
        // The same tick while the capture source failed or is retiring.
        assert!(!super::tick_held_screen_frame(&held, true));

        // No captured frame drawn at all: a blank tick after the source
        // was replaced, and a resume bootstrap.
        sequencer.replace_source();
        let blank = sequencer.advance_blank().unwrap().unwrap();
        assert_eq!((blank.source_sequence, blank.repeated_source), (0, true));
        assert!(!super::tick_held_screen_frame(&blank, false));
        let bootstrap = WindowsD3d11CfrTick {
            output_sequence: 1,
            source_sequence: 0,
            repeated_source: true,
        };
        assert!(!super::tick_held_screen_frame(&bootstrap, false));
    }

    #[test]
    fn windows_d3d11_cfr_replacement_resets_only_the_source_fence() {
        let mut sequencer = WindowsD3d11CfrSequencer::default();
        assert_eq!(
            sequencer
                .advance(Some(500))
                .unwrap()
                .unwrap()
                .output_sequence,
            1
        );
        assert_eq!(sequencer.advance(None).unwrap().unwrap().output_sequence, 2);
        sequencer.replace_source();
        assert!(sequencer.advance(None).unwrap().is_none());
        let first_b = sequencer.advance(Some(1)).unwrap().unwrap();
        assert_eq!((first_b.output_sequence, first_b.source_sequence), (3, 1));
        assert!(sequencer.advance(Some(1)).is_err());
    }

    #[test]
    fn windows_d3d11_sees_a_hide_and_its_show_between_two_ticks() {
        use crate::protocol::ScreenPrivacyReason::You;
        let gate = crate::screen_privacy::ScreenPrivacyGate::default();
        let mut seen = SeenPrivacy::default();
        assert!(!seen.edge(gate.view()));
        // Both between two ticks: visible before and after, and still an edge.
        gate.hide(You, "t".into());
        gate.show();
        assert!(seen.edge(gate.view()));
        assert!(!seen.edge(gate.view()), "one edge, once");
        // Each on its own tick.
        gate.hide(You, "t".into());
        assert!(seen.edge(gate.view()));
        assert!(!seen.edge(gate.view()));
        // A Show and the next hide between two ticks: still hidden.
        gate.show();
        gate.hide(You, "t".into());
        assert!(!seen.edge(gate.view()));
        gate.show();
        assert!(seen.edge(gate.view()));
    }

    #[test]
    fn windows_d3d11_hide_edge_holds_only_the_frame_last_published() {
        let mut cfr = WindowsD3d11CfrSequencer::default();
        assert!(!privacy_edge_may_hold(cfr.source_frame(), None));
        assert!(cfr.advance(Some(10)).unwrap().is_some());
        let mut published = cfr.source_frame();
        assert!(privacy_edge_may_hold(cfr.source_frame(), published));
        // A repeat of the frame on air is still that frame.
        assert!(cfr.advance(None).unwrap().is_some());
        assert!(privacy_edge_may_hold(cfr.source_frame(), published));
        // Composition pressure: frame 11 is acquired and sequenced, but its
        // tick never publishes. Hide now must not put it on air.
        assert!(cfr.advance(Some(11)).unwrap().is_some());
        assert!(!privacy_edge_may_hold(cfr.source_frame(), published));
        // Once a later tick publishes it, it is the frame on air.
        published = cfr.source_frame();
        assert!(privacy_edge_may_hold(cfr.source_frame(), published));
        // A new binding's frame 11 is a different frame.
        cfr.replace_source();
        assert!(!privacy_edge_may_hold(cfr.source_frame(), published));
        assert!(cfr.advance(Some(11)).unwrap().is_some());
        assert!(!privacy_edge_may_hold(cfr.source_frame(), published));
    }

    /// Plan 210 D8: after a Show, a native frame takes over from the store's
    /// stand-in only when the capture dated it at or after the Show.
    #[test]
    fn windows_d3d11_show_edge_takes_over_only_with_a_frame_taken_after_the_show() {
        let shown_at = std::time::Instant::now();
        let ms = std::time::Duration::from_millis;
        // Never hidden and shown: nothing to wait for.
        assert!(native_frame_may_take_over_after_show(None, None));
        assert!(native_frame_may_take_over_after_show(Some(shown_at), None));
        // Desktop Duplication's last present, from before the Show: no.
        assert!(!native_frame_may_take_over_after_show(
            Some(shown_at - ms(1)),
            Some(shown_at)
        ));
        // An undated frame never does; the stand-in keeps the gated store.
        assert!(!native_frame_may_take_over_after_show(None, Some(shown_at)));
        assert!(native_frame_may_take_over_after_show(
            Some(shown_at),
            Some(shown_at)
        ));
        assert!(native_frame_may_take_over_after_show(
            Some(shown_at + ms(16)),
            Some(shown_at)
        ));
    }

    /// #3113: the preview store copies every frame again whenever the loop
    /// may compose from it.
    #[test]
    fn windows_d3d11_preview_store_copies_slow_only_while_the_native_capture_draws() {
        assert!(preview_store_copies_may_slow(true, false, false));
        // A screen switch or a capture loss: the store is the screen.
        assert!(!preview_store_copies_may_slow(false, false, false));
        // Hidden: the loop draws the store's still.
        assert!(!preview_store_copies_may_slow(true, true, false));
        // Shown, before the first native frame after the Show.
        assert!(!preview_store_copies_may_slow(true, false, true));
        assert!(!preview_store_copies_may_slow(false, true, true));
    }

    #[test]
    fn windows_d3d11_hide_edge_holds_the_frame_on_air_until_the_still() {
        let edge = std::time::Instant::now();
        let ms = std::time::Duration::from_millis;
        // No Hide edge, nothing held.
        let mut hold = None;
        assert!(!privacy_edge_hold_ends(&mut hold, edge, true));

        // Hide: the frame on air stays while the still is pending...
        let mut hold = Some(edge + WINDOWS_D3D11_PRIVACY_EDGE_HOLD);
        assert!(!privacy_edge_hold_ends(&mut hold, edge, false));
        assert!(!privacy_edge_hold_ends(&mut hold, edge + ms(67), false));
        // ...and the still takes over the tick it is read, once.
        assert!(privacy_edge_hold_ends(&mut hold, edge + ms(70), true));
        assert_eq!(hold, None);
        assert!(!privacy_edge_hold_ends(&mut hold, edge + ms(100), true));

        // A still that never comes ends the hold at its bound, not before.
        let mut hold = Some(edge + WINDOWS_D3D11_PRIVACY_EDGE_HOLD);
        assert!(!privacy_edge_hold_ends(
            &mut hold,
            edge + WINDOWS_D3D11_PRIVACY_EDGE_HOLD - ms(1),
            false
        ));
        assert!(privacy_edge_hold_ends(
            &mut hold,
            edge + WINDOWS_D3D11_PRIVACY_EDGE_HOLD,
            false
        ));
        assert_eq!(hold, None);

        // The bound covers the measured cover (55–70 ms) with room to spare,
        // and stays far inside the smoke's 700 ms Hide edge.
        assert!(WINDOWS_D3D11_PRIVACY_EDGE_HOLD >= ms(200));
        assert!(WINDOWS_D3D11_PRIVACY_EDGE_HOLD <= ms(500));
    }

    #[test]
    fn windows_d3d11_cfr_show_hands_back_to_the_native_capture_clock() {
        // Issue #1088: native Desktop Duplication frames count from the
        // capture owner (~70 here); the hidden still and the stand-in after
        // a Show count from the preview store (~420). Measured on a UHD 620
        // laptop: the first native frame after Show ended the recording with
        // "D3D11 capture sequence 73 did not advance beyond Some(421)".
        let mut cfr = WindowsD3d11CfrSequencer::default();
        assert!(cfr.advance(Some(68)).unwrap().is_some());
        assert!(cfr.advance(Some(69)).unwrap().is_some());
        // Hide: the held edge frame repeats on the native clock...
        let held = cfr.advance(None).unwrap().unwrap();
        assert_eq!((held.source_sequence, held.repeated_source), (69, true));
        // ...then the still takes over: the loop replaces the source.
        cfr.replace_source();
        assert!(cfr.advance(Some(419)).unwrap().is_some());
        // Show: replaced again; the stand-in keeps drawing from the store
        // until the first native frame.
        cfr.replace_source();
        assert!(cfr.advance(Some(420)).unwrap().is_some());
        assert!(cfr.advance(Some(421)).unwrap().is_some());
        let mut without_takeover = cfr;
        assert!(
            without_takeover.advance(Some(73)).is_err(),
            "without a takeover the native clock reads as going backwards"
        );

        let mut resume_pending = true;
        assert!(take_over_from_privacy_stand_in(
            &mut cfr,
            &mut resume_pending
        ));
        assert!(!resume_pending);
        let first_live = cfr.advance(Some(73)).unwrap().unwrap();
        assert_eq!(
            (first_live.output_sequence, first_live.source_sequence),
            (7, 73),
            "encoder time continues; the source fence restarts"
        );
        assert!(cfr.advance(Some(74)).unwrap().is_some());
        // Only the first native frame takes over.
        assert!(!take_over_from_privacy_stand_in(
            &mut cfr,
            &mut resume_pending
        ));
        assert!(cfr.advance(Some(74)).is_err());
    }

    #[test]
    fn windows_d3d11_cfr_blank_preserves_clock_after_start_but_never_supplies_startup() {
        let mut sequencer = WindowsD3d11CfrSequencer::default();
        assert!(
            sequencer.advance_blank().unwrap().is_none(),
            "delayed first acquire cannot fake startup"
        );
        assert_eq!(
            sequencer
                .advance(Some(100))
                .unwrap()
                .unwrap()
                .output_sequence,
            1
        );
        sequencer.replace_source();
        assert_eq!(
            sequencer.advance_blank().unwrap().unwrap().output_sequence,
            2
        );
        assert_eq!(
            sequencer.advance_blank().unwrap().unwrap().output_sequence,
            3
        );
        assert_eq!(
            sequencer.advance(Some(1)).unwrap().unwrap().output_sequence,
            4
        );
    }

    #[test]
    fn windows_d3d11_cfr_rejects_nonadvancing_capture_sequence() {
        let mut sequencer = WindowsD3d11CfrSequencer::default();
        assert!(sequencer.advance(None).unwrap().is_none());
        assert!(sequencer.advance(Some(7)).unwrap().is_some());
        assert!(
            sequencer
                .advance(Some(7))
                .unwrap_err()
                .contains("did not advance")
        );
    }

    #[test]
    fn windows_d3d11_supported_auto_session_gets_generation_roles() {
        let selection =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, request()).unwrap();
        let WindowsD3d11SessionSelection::Candidate(plan) = selection else {
            panic!("supported request should select D3D11");
        };
        assert_eq!(plan.primary_role, WindowsD3d11MediaRole::Stream);
        assert_eq!(
            plan.roles,
            BTreeSet::from([
                WindowsD3d11MediaRole::Compositor,
                WindowsD3d11MediaRole::Preview,
                WindowsD3d11MediaRole::Stream,
            ])
        );
    }

    #[test]
    fn windows_d3d11_split_session_assigns_record_and_stream_roles() {
        let mut request = request();
        request.auxiliary = Some(request.primary);
        let selection =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, request).unwrap();
        let WindowsD3d11SessionSelection::Candidate(plan) = selection else {
            panic!("supported split request should select D3D11");
        };
        assert_eq!(plan.primary_role, WindowsD3d11MediaRole::Record);
        assert!(plan.roles.contains(&WindowsD3d11MediaRole::Record));
        assert!(plan.roles.contains(&WindowsD3d11MediaRole::Stream));
    }

    #[test]
    fn windows_d3d11_scene_with_a_background_stays_on_d3d11() {
        use crate::protocol::{
            BackgroundFit, EffectiveSceneBackground, SceneSource, SceneSourceKind, SceneTransform,
        };
        let full = SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        };
        let source = |kind: SceneSourceKind, visible: bool| SceneSource {
            id: format!("{kind:?}"),
            name: format!("{kind:?}"),
            kind,
            device_id: Some("device".to_string()),
            transform: full.clone(),
            default_transform: full.clone(),
            visible,
            locked: false,
        };
        let mut scene = crate::scene::default_scene();
        scene.sources = vec![
            source(SceneSourceKind::Screen, true),
            source(SceneSourceKind::Camera, true),
        ];
        scene.background = Some(EffectiveSceneBackground {
            asset_id: "background-asset".to_string(),
            managed_asset_path: "C:\\assets\\background.webp".to_string(),
            fit: BackgroundFit::Fill,
            scale: 100.0,
            offset_x: 0.0,
            offset_y: 0.0,
            blur_px: 0.0,
            dim_percent: 0.0,
            saturation_percent: 100.0,
            vignette_percent: 0.0,
            visibility_percent: 20.0,
            live: None,
        });
        // The issue's case: a screen + camera scene with a picture
        // background is fully mapped, so it is a D3D11 candidate.
        assert!(windows_d3d11_unmapped_scene_features(&scene).is_empty());
        let mut mapped = request();
        mapped.unsupported_scene_features = windows_d3d11_unmapped_scene_features(&scene)
            .into_iter()
            .map(str::to_string)
            .collect();
        assert!(matches!(
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, mapped).unwrap(),
            WindowsD3d11SessionSelection::Candidate(_)
        ));

        // Hidden layers draw nothing, so they never cost the session D3D11.
        scene
            .sources
            .push(source(SceneSourceKind::TestPattern, false));
        scene.sources.push(source(SceneSourceKind::Window, false));
        assert!(windows_d3d11_unmapped_scene_features(&scene).is_empty());

        // Any number of cameras is drawn (plan 279 M10).
        scene.sources.push(source(SceneSourceKind::Camera, true));
        assert!(windows_d3d11_unmapped_scene_features(&scene).is_empty());

        // A visible layer the plan cannot draw is named, never dropped.
        scene
            .sources
            .push(source(SceneSourceKind::TestPattern, true));
        scene.sources.push(source(SceneSourceKind::Window, true));
        assert_eq!(
            windows_d3d11_unmapped_scene_features(&scene),
            vec!["test-pattern", "window-source"]
        );
        let mut unmapped = request();
        unmapped.unsupported_scene_features = windows_d3d11_unmapped_scene_features(&scene)
            .into_iter()
            .map(str::to_string)
            .collect();
        let WindowsD3d11SessionSelection::NaturalFallback(fallback) =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, unmapped).unwrap()
        else {
            panic!("an unmapped visible layer should use a named fallback");
        };
        assert_eq!(
            fallback.code,
            "windows-d3d11-media-scene-features-unsupported"
        );
        assert!(fallback.detail.contains("test-pattern, window-source"));
    }

    #[test]
    fn windows_d3d11_auto_names_layout_and_window_fallbacks() {
        let mut window = request();
        window.window_selected = true;
        let WindowsD3d11SessionSelection::NaturalFallback(fallback) =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, window).unwrap()
        else {
            panic!("window capture should use a named fallback");
        };
        assert_eq!(
            fallback.code,
            "windows-d3d11-media-window-capture-unsupported"
        );

        let mut overlay = request();
        overlay.unsupported_scene_features = vec![
            "caption-overlay".to_string(),
            "comment-highlight-overlay".to_string(),
        ];
        let WindowsD3d11SessionSelection::NaturalFallback(fallback) =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, overlay).unwrap()
        else {
            panic!("unmapped shipping overlays must use one whole-session fallback");
        };
        assert_eq!(
            fallback.code,
            "windows-d3d11-media-scene-features-unsupported"
        );
        assert!(fallback.detail.contains("caption-overlay"));
        assert!(fallback.detail.contains("comment-highlight-overlay"));
    }

    #[test]
    fn windows_d3d11_required_fails_closed_for_unsupported_session() {
        let mut unsupported = request();
        unsupported.primary.width = 1279;
        let error =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Required, unsupported).unwrap_err();
        assert!(error.contains(WINDOWS_REQUIRE_D3D11_MEDIA_ENV));
        assert!(error.contains("primary-profile-invalid"));
    }

    #[test]
    fn windows_d3d11_takes_every_level_5_1_shipping_profile() {
        // #173: 1440p and 4K30 (and their portrait twins) stay on D3D11.
        for (width, height, fps) in [
            (1920, 1080, 60),
            (1080, 1920, 60),
            (2560, 1440, 30),
            (2560, 1440, 60),
            (1440, 2560, 60),
            (3840, 2160, 30),
            (2160, 3840, 30),
        ] {
            let mut output = request();
            output.primary.width = width;
            output.primary.height = height;
            output.primary.fps = fps;
            assert!(
                matches!(
                    select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, output),
                    Ok(WindowsD3d11SessionSelection::Candidate(_))
                ),
                "{width}x{height}@{fps} must stay on D3D11"
            );
        }
    }

    #[test]
    fn windows_d3d11_auto_falls_back_past_level_5_1() {
        // 4K60 needs level 5.2; a side past 4096 is past level 5.1's frame.
        for (width, height, fps, named) in [
            (3840, 2160, 60, "3840x2160 at 60 fps"),
            (4352, 1080, 30, "4352x1080 at 30 fps"),
        ] {
            let mut output = request();
            output.primary.width = width;
            output.primary.height = height;
            output.primary.fps = fps;
            let WindowsD3d11SessionSelection::NaturalFallback(fallback) =
                select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, output).unwrap()
            else {
                panic!("{named} must use the legacy bridge");
            };
            assert_eq!(
                fallback.code,
                "windows-d3d11-media-primary-output-unqualified"
            );
            assert!(fallback.detail.contains(named), "{}", fallback.detail);
        }

        let mut required_4k60 = request();
        required_4k60.primary.width = 3840;
        required_4k60.primary.height = 2160;
        required_4k60.primary.fps = 60;
        let error = select_windows_d3d11_session(WindowsD3d11MediaMode::Required, required_4k60)
            .unwrap_err();
        assert!(error.contains("primary-output-unqualified"));

        let mut auxiliary_4k60 = request();
        auxiliary_4k60.auxiliary = Some(WindowsD3d11VideoPlan {
            width: 3840,
            height: 2160,
            fps: 60,
            bitrate_kbps: 30_000,
        });
        let WindowsD3d11SessionSelection::NaturalFallback(fallback) =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, auxiliary_4k60).unwrap()
        else {
            panic!("a 4K60 auxiliary output must use the legacy bridge");
        };
        assert_eq!(
            fallback.code,
            "windows-d3d11-media-auxiliary-output-unqualified"
        );
    }

    #[test]
    fn windows_d3d11_accepts_scaled_split_outputs_and_screen_camera_upload() {
        let mut scaled = request();
        scaled.source_width = Some(2560);
        scaled.source_height = Some(1440);
        scaled.primary.width = 1920;
        scaled.primary.height = 1080;
        scaled.auxiliary = Some(WindowsD3d11VideoPlan {
            width: 1280,
            height: 720,
            fps: 60,
            bitrate_kbps: 4_500,
        });
        scaled.camera_required = true;
        scaled.camera_source_available = true;
        let WindowsD3d11SessionSelection::Candidate(plan) =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, scaled).unwrap()
        else {
            panic!("dimension-keyed screen-camera session should remain on D3D11");
        };
        assert_eq!((plan.source_width, plan.source_height), (2560, 1440));
        assert_eq!(
            plan.auxiliary.map(|video| (video.width, video.height)),
            Some((1280, 720))
        );
        assert!(plan.camera_required);
    }

    #[test]
    fn windows_d3d11_claim_gate_requires_every_ticket_and_encoder() {
        let WindowsD3d11SessionSelection::Candidate(plan) =
            select_windows_d3d11_session(WindowsD3d11MediaMode::Automatic, request()).unwrap()
        else {
            panic!("supported request should select D3D11");
        };
        let fallback = validate_windows_d3d11_startup_evidence(
            WindowsD3d11MediaMode::Automatic,
            &plan,
            WindowsD3d11StartupEvidence {
                capture_started: true,
                preview_ticket: true,
                primary_ticket: true,
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            fallback.code,
            "windows-d3d11-media-primary-encoder-unattached"
        );
        assert!(
            validate_windows_d3d11_startup_evidence(
                WindowsD3d11MediaMode::Required,
                &plan,
                WindowsD3d11StartupEvidence {
                    capture_started: true,
                    preview_ticket: true,
                    primary_ticket: true,
                    ..Default::default()
                },
            )
            .is_err()
        );
    }
    /// The S-B5 draw (the CPU and Metal parity fixture's): cell 4 of the 3 x
    /// 2 atlas, 150 px from 120 px cells, turned 30 degrees, scaled 1.1 x 0.9
    /// about page-pet's pivot and nudged by (12, -7).
    fn buddy_parity_sprite() -> crate::buddy_sprite::BuddySpriteLayer {
        let atlas = std::sync::Arc::new(crate::buddy_sprite::tests::parity_atlas(120));
        let (sin, cos) = 30.0_f32.to_radians().sin_cos();
        let draw = crate::buddy_sprite::BuddySpriteDraw {
            affine: [cos * 1.1, sin * 1.1, -sin * 0.9, cos * 0.9],
            translate: [12.0, -7.0],
            ..crate::buddy_sprite::BuddySpriteDraw::at_rest(
                atlas.cell("cell-4").unwrap().rect,
                [565.0, 285.0, 150.0, 150.0],
                crate::buddy_sprite::BUDDY_SPRITE_DEFAULT_PIVOT,
            )
        };
        crate::buddy_sprite::BuddySpriteLayer { atlas, draw }
    }

    fn plan_one_layer(
        layer: crate::windows_d3d11_compositor::WindowsD3d11SceneLayerInput,
        canvas: (u32, u32),
    ) -> crate::windows_d3d11_compositor::WindowsD3d11PlannedLayer {
        use crate::windows_d3d11_compositor::{
            WindowsD3d11CanvasOrientation, WindowsD3d11OutputDimensions,
            WindowsD3d11ScenePlanRequest, build_windows_d3d11_scene_plan,
        };
        build_windows_d3d11_scene_plan(WindowsD3d11ScenePlanRequest {
            adapter_luid: crate::windows_d3d11_device::DxgiAdapterLuid::from_u64(1),
            generation: 1,
            sequence: 1,
            orientation: if canvas.0 >= canvas.1 {
                WindowsD3d11CanvasOrientation::Horizontal
            } else {
                WindowsD3d11CanvasOrientation::Vertical
            },
            canvas_dimensions: WindowsD3d11OutputDimensions::new(canvas.0, canvas.1).unwrap(),
            layers: vec![layer],
            encoded_outputs: vec![],
        })
        .unwrap()
        .layers[0]
    }

    /// Plan 268 V2, the D3D11 twin on every host: a playing video
    /// takeover's frames each carry a new revision (from the takeover slot),
    /// so the immutable takeover upload copies every new frame once, never a
    /// held one, and each frame still plans edge to edge.
    #[test]
    fn windows_d3d11_a_moving_takeover_uploads_every_new_frame() {
        use crate::windows_d3d11_compositor::{
            WindowsD3d11SceneOutputTargets, windows_d3d11_upload_requires_update,
        };
        let frames = crate::video_takeover_player::TakeoverFrames::default();
        frames.publish_for_test("intro", vec![0; 16 * 9 * 4], 16, 9);
        let first = frames.latest_for("intro").unwrap().revision;
        frames.publish_for_test("intro", vec![255; 16 * 9 * 4], 16, 9);
        let second = frames.latest_for("intro").unwrap().revision;
        assert_ne!(first, second);
        // A fresh slot (u64::MAX) and every new frame copy; a held one not.
        assert!(windows_d3d11_upload_requires_update(true, u64::MAX, first));
        assert!(windows_d3d11_upload_requires_update(true, first, second));
        assert!(!windows_d3d11_upload_requires_update(true, second, second));
        assert!(windows_d3d11_upload_requires_update(false, second, second));
        let layer =
            windows_d3d11_takeover_layer((16, 9), WindowsD3d11SceneOutputTargets::ALL).unwrap();
        let planned = plan_one_layer(layer, (1280, 720));
        assert_eq!(
            (planned.destination.width, planned.destination.height),
            (1280, 720)
        );
    }

    /// Owner fix list 2026-12-17, item 14, the D3D11 twin on every host: the
    /// takeover's planned box is the whole canvas on 16:9 and 9:16 and the
    /// picture is cut to cover it (cropped, never letterboxed or stretched),
    /// on every output.
    #[test]
    fn windows_d3d11_takeover_covers_the_whole_canvas_at_its_own_aspect() {
        use crate::windows_d3d11_compositor::{
            WindowsD3d11SceneOutputTargets, WindowsD3d11SceneSourceKind,
        };
        for canvas in [(1280_u32, 720_u32), (720, 1280)] {
            for image in [(1920_u32, 1080_u32), (1080, 1920), (800, 800), (4000, 600)] {
                let layer =
                    windows_d3d11_takeover_layer(image, WindowsD3d11SceneOutputTargets::ALL)
                        .unwrap();
                let planned = plan_one_layer(layer, canvas);
                let what = format!("{image:?} on {canvas:?}");
                assert_eq!(planned.source_kind, WindowsD3d11SceneSourceKind::Image);
                assert_eq!(planned.output_targets, WindowsD3d11SceneOutputTargets::ALL);
                // Cover: the box is the whole canvas and the picture's
                // middle is cut to the canvas's aspect (one side whole).
                assert_eq!(
                    planned.destination,
                    crate::windows_d3d11_compositor::WindowsD3d11PixelRect {
                        x: 0,
                        y: 0,
                        width: canvas.0,
                        height: canvas.1,
                    },
                    "{what}: edge to edge"
                );
                let [u, v, uv_width, uv_height] = planned.source_uv;
                assert!(
                    (uv_width - 1.0).abs() < 1e-4 || (uv_height - 1.0).abs() < 1e-4,
                    "{what}: one side of the picture is whole: {:?}",
                    planned.source_uv
                );
                assert!(
                    (u - (1.0 - uv_width) / 2.0).abs() < 1e-4
                        && (v - (1.0 - uv_height) / 2.0).abs() < 1e-4,
                    "{what}: the cut is centred: {:?}",
                    planned.source_uv
                );
                let shown_aspect = f64::from(uv_width) * f64::from(image.0)
                    / (f64::from(uv_height) * f64::from(image.1));
                let canvas_aspect = f64::from(canvas.0) / f64::from(canvas.1);
                assert!(
                    (shown_aspect / canvas_aspect - 1.0).abs() < 0.01,
                    "{what}: the part shown keeps the picture's aspect (no stretch)"
                );
            }
        }
    }

    /// Plan 168 S-B4/S-B5, the D3D11 twin on every host: the planned sprite
    /// layer and `SceneVs`'s turn (its Rust twin) put the quad's corners
    /// where the CPU and Metal paths put them, on the leg's own output and on
    /// a larger target of the same aspect; the source rect is the atlas cell.
    #[test]
    fn windows_d3d11_buddy_sprite_vertices_match_the_cpu_and_metal_quad() {
        use crate::windows_d3d11_compositor::{
            WindowsD3d11SceneOutputTargets, WindowsD3d11SceneSourceKind, windows_d3d11_scene_vertex,
        };
        let sprite = buddy_parity_sprite();
        let layer = windows_d3d11_buddy_sprite_layer(
            16,
            &sprite,
            (1280, 720),
            WindowsD3d11SceneOutputTargets::PRIMARY,
            11,
        )
        .unwrap();
        let planned = plan_one_layer(layer, (1280, 720));
        assert_eq!(
            planned.source_kind,
            WindowsD3d11SceneSourceKind::BuddySprite
        );
        assert_eq!(planned.effects.opacity, 1.0);
        let expected = sprite.draw.corners();
        for (width, height) in [(1280.0_f32, 720.0_f32), (1920.0, 1080.0)] {
            let scale = width / 1280.0;
            for (unit, want) in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]
                .into_iter()
                .zip(expected)
            {
                let [x, y] = windows_d3d11_scene_vertex(
                    planned.destination_normalized,
                    planned.effects.sprite,
                    [1.0 / width, 1.0 / height],
                    unit,
                );
                assert!(
                    (x * width - want[0] * scale).abs() < 0.05
                        && (y * height - want[1] * scale).abs() < 0.05,
                    "corner {unit:?} at {width}x{height}: ({}, {}) vs {want:?}",
                    x * width,
                    y * height
                );
            }
        }
        let [cell_x, cell_y, cell_w, cell_h] = sprite.draw.cell;
        let (atlas_w, atlas_h) = (sprite.atlas.width as f32, sprite.atlas.height as f32);
        for (got, want) in planned.source_uv.into_iter().zip([
            cell_x as f32 / atlas_w,
            cell_y as f32 / atlas_h,
            cell_w as f32 / atlas_w,
            cell_h as f32 / atlas_h,
        ]) {
            assert!((got - want).abs() < 1e-6, "source uv {got} vs {want}");
        }
        // Every other layer keeps its exact axis-aligned vertices.
        assert_eq!(
            windows_d3d11_scene_vertex([0.25, 0.5, 0.5, 0.25], None, [1.0, 1.0], [1.0, 1.0]),
            [0.75, 0.75]
        );
    }

    /// D7: the pet hanging off the canvas edge is clipped by the rasterizer
    /// (its square stays whole). Since plan 215 E an ordinary layer is cut
    /// the same way: the planner keeps its uncut box and never squashes it
    /// into the canvas.
    #[test]
    fn windows_d3d11_buddy_sprite_clips_at_the_canvas_edge_instead_of_squashing() {
        use crate::windows_d3d11_compositor::{
            WindowsD3d11SceneOutputTargets, WindowsD3d11SceneSourceKind,
        };
        let mut sprite = buddy_parity_sprite();
        sprite.draw = crate::buddy_sprite::BuddySpriteDraw::at_rest(
            sprite.draw.cell,
            [1200.0, 300.0, 120.0, 120.0],
            crate::buddy_sprite::BUDDY_SPRITE_DEFAULT_PIVOT,
        );
        let layer = windows_d3d11_buddy_sprite_layer(
            16,
            &sprite,
            (1280, 720),
            WindowsD3d11SceneOutputTargets::PRIMARY,
            11,
        )
        .unwrap();
        let planned = plan_one_layer(layer, (1280, 720));
        let [x, _, w, _] = planned.destination_normalized;
        assert!((x - 1200.0 / 1280.0).abs() < 1e-6);
        assert!(
            (w - 120.0 / 1280.0).abs() < 1e-6,
            "the square is not squashed"
        );
        assert!(
            x + w > 1.0,
            "it hangs off the right edge; the rasterizer clips it"
        );
        let mut plain = layer;
        plain.source_kind = WindowsD3d11SceneSourceKind::BuddyOverlay;
        plain.effects.sprite = None;
        let ordinary = plan_one_layer(plain, (1280, 720));
        let [ordinary_x, _, ordinary_w, _] = ordinary.destination_normalized;
        assert!((ordinary_x - 1200.0 / 1280.0).abs() < 1e-6);
        assert!(
            (ordinary_w - 120.0 / 1280.0).abs() < 1e-6,
            "an ordinary layer is cut at the edge, never squashed (plan 215 E)"
        );
        // A sprite transform on any other kind is refused.
        let mut stray = layer;
        stray.source_kind = WindowsD3d11SceneSourceKind::BuddyOverlay;
        assert!(
            crate::windows_d3d11_compositor::build_windows_d3d11_scene_plan(
                crate::windows_d3d11_compositor::WindowsD3d11ScenePlanRequest {
                    adapter_luid: crate::windows_d3d11_device::DxgiAdapterLuid::from_u64(1),
                    generation: 1,
                    sequence: 1,
                    orientation:
                        crate::windows_d3d11_compositor::WindowsD3d11CanvasOrientation::Horizontal,
                    canvas_dimensions:
                        crate::windows_d3d11_compositor::WindowsD3d11OutputDimensions::new(
                            1280, 720
                        )
                        .unwrap(),
                    layers: vec![stray],
                    encoded_outputs: vec![],
                }
            )
            .is_err()
        );
    }

    /// D16 on D3D11: the bubble sits above the pet's head through the same
    /// oracle as the CPU and Metal paths.
    #[test]
    fn windows_d3d11_buddy_bubble_sits_above_the_head_like_cpu_and_metal() {
        let anchor = crate::buddy_sprite::BuddyBubbleAnchor { x: 650.0, y: 320.0 };
        let (transform, crop) = windows_d3d11_bubble_layer_geometry((60, 40), (1280, 720), anchor);
        assert_eq!(
            crate::buddy_sprite::buddy_bubble_blit_layout(60, 40, 1280, 720, anchor),
            (0, 620, 280, 60)
        );
        assert_eq!(transform.x, 620.0 / 1280.0);
        assert_eq!(transform.y, 280.0 / 720.0);
        assert_eq!(transform.width, 60.0 / 1280.0);
        assert_eq!(transform.height, 40.0 / 720.0);
        assert_eq!(
            (crop.left, crop.top, crop.right, crop.bottom),
            (0.0, 0.0, 0.0, 0.0)
        );
    }
}
