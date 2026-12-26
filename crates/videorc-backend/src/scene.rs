use std::path::Path;

use crate::protocol::{
    ArrangementMode, LayoutPreset, Scene, SceneConfigParams, SceneOutput, SceneOutputKind,
    SceneSource, SceneSourceKind, SceneSourceOrderParams, SceneSourceParams,
    SceneSourceVisibilityParams, SceneTransform, SceneTransformPatch, SceneTransformSnap,
    SceneTransformUpdateParams, SideBySideCameraSide, SourceSelection,
};
use crate::scene_geometry::{
    camera_box_layout, custom_camera_box_fractions, preset_camera_transform,
    resolved_camera_transform, side_by_side_fractions,
};
use videorc_protocol::cameras::{
    MAIN_CAMERA_SOURCE_ID, MAX_OTHER_CAMERAS, is_other_camera_source_id, other_camera_source_id,
};

#[cfg(test)]
use crate::scene_geometry::{camera_box_size, crop_for_zoom};

const DEFAULT_SCENE_ID: &str = "scene:default";
const BASE_SOURCE_ID: &str = "source:base";
const CAMERA_SOURCE_ID: &str = MAIN_CAMERA_SOURCE_ID;
const TEST_PATTERN_SOURCE_ID: &str = "source:test-pattern";
const SNAP_THRESHOLD: f64 = 0.015;

pub fn default_scene() -> Scene {
    Scene {
        id: DEFAULT_SCENE_ID.to_string(),
        name: "Default Scene".to_string(),
        sources: Vec::new(),
        outputs: vec![SceneOutput {
            id: "output:preview".to_string(),
            kind: SceneOutputKind::Preview,
            width: 1280,
            height: 720,
            fps: 30,
        }],
        background: None,
    }
}

pub fn validate_scene_background(scene: &Scene) -> Result<(), String> {
    let Some(background) = scene.background.as_ref() else {
        return Ok(());
    };

    let path = background.managed_asset_path.trim();
    crate::resource_authority::validate_asset_id(&background.asset_id)
        .map_err(|error| error.to_string())?;
    if path.is_empty() {
        return Err(format!(
            "Scene background {} has no managed asset path. Re-apply or replace the background before recording.",
            background.asset_id
        ));
    }

    let image_path = Path::new(path);
    if !image_path.is_file() {
        return Err(format!(
            "Scene background {} file is missing: {}. Re-apply or replace the background before recording.",
            background.asset_id, path
        ));
    }

    crate::resource_authority::validate_managed_background_path(image_path)
        .map_err(|error| error.to_string())?;

    image::open(image_path).map_err(|error| {
        format!(
            "Scene background {} could not be read from {}: {}. Replace the background before recording.",
            background.asset_id, path, error
        )
    })?;

    Ok(())
}

/// Fit the preview output inside the preview budget box (1280x720) while
/// PRESERVING the canvas aspect. The old independent `min()` clamps distorted
/// any non-16:9 canvas — a portrait 1080x1920 became a 1080x720 (3:2) preview
/// surface inside a correctly 9:16 CSS slot (vertical scene plan S2).
/// Dimensions are rounded down to even values for the YUV conversion paths.
fn preview_output_dimensions(output_width: u32, output_height: u32) -> (u32, u32) {
    const MAX_WIDTH: u32 = 1280;
    const MAX_HEIGHT: u32 = 720;
    let even = |value: u32| (value.max(2) / 2) * 2;
    if output_width <= MAX_WIDTH && output_height <= MAX_HEIGHT {
        return (even(output_width), even(output_height));
    }
    let scale = (f64::from(MAX_WIDTH) / f64::from(output_width.max(1)))
        .min(f64::from(MAX_HEIGHT) / f64::from(output_height.max(1)));
    let width = (f64::from(output_width) * scale).round() as u32;
    let height = (f64::from(output_height) * scale).round() as u32;
    (even(width), even(height))
}

pub fn scene_from_capture_config(params: SceneConfigParams) -> Scene {
    let visibility = params.layout.source_visibility;
    let mut scene = build_scene_from_capture_config(params);
    for source in &mut scene.sources {
        match source.kind {
            SceneSourceKind::Camera => source.visible = visibility.camera,
            SceneSourceKind::Screen | SceneSourceKind::Window | SceneSourceKind::TestPattern => {
                source.visible = visibility.capture
            }
        }
    }
    scene
}

/// Merge only roles present in an acknowledged scene; an omitted camera/base
/// in another preset must not turn an independently hidden role back on.
pub fn source_visibility_from_scene(
    scene: &Scene,
    mut current: crate::protocol::SourceVisibility,
) -> crate::protocol::SourceVisibility {
    for source in &scene.sources {
        match source.kind {
            // The switch hides every camera; the main one says which way it is.
            SceneSourceKind::Camera if is_other_camera_source_id(&source.id) => {}
            SceneSourceKind::Camera => current.camera = source.visible,
            SceneSourceKind::Screen | SceneSourceKind::Window | SceneSourceKind::TestPattern => {
                current.capture = source.visible
            }
        }
    }
    current
}

fn build_scene_from_capture_config(params: SceneConfigParams) -> Scene {
    let (output_width, output_height, fps) = params
        .video
        .as_ref()
        .map(|video| (video.width, video.height, video.fps))
        .unwrap_or((1280, 720, 30));
    let mut scene = Scene {
        id: DEFAULT_SCENE_ID.to_string(),
        name: "Default Scene".to_string(),
        sources: Vec::new(),
        outputs: vec![
            {
                let (preview_width, preview_height) =
                    preview_output_dimensions(output_width, output_height);
                SceneOutput {
                    id: "output:preview".to_string(),
                    kind: SceneOutputKind::Preview,
                    width: preview_width,
                    height: preview_height,
                    fps: fps.min(30),
                }
            },
            SceneOutput {
                id: "output:recording".to_string(),
                kind: SceneOutputKind::Recording,
                width: output_width,
                height: output_height,
                fps,
            },
        ],
        background: params.background.clone(),
    };

    // Freeform bypasses the preset arms entirely: the screen + camera base
    // composition with the user's per-source transform overrides on top. The
    // preset id stays meaningful (orientation, the scene to return to), and
    // default_transform keeps the preset-derived box so Reset stays sane.
    if params.layout.arrangement_mode == ArrangementMode::Freeform {
        push_freeform_sources(&mut scene, &params, output_width, output_height);
        return scene;
    }

    match params.layout.layout_preset {
        LayoutPreset::CameraOnly | LayoutPreset::VerticalCameraOnly => {
            // The camera is the full-frame source: no screen base, no overlay.
            // The vertical variant is the identical arrangement on the
            // portrait canvas (covering, per the vertical fill law).
            if params.sources.camera_id.is_none()
                && params.sources.test_pattern
                && params.sources.screen_id.is_none()
                && params.sources.window_id.is_none()
            {
                // Explicit diagnostic source; never substitute a real saved display.
                scene.sources.push(base_source(&params.sources));
                return scene;
            }
            let mut camera = camera_source(
                params.sources.camera_id.clone().unwrap_or_default(),
                &params.layout,
                output_width,
                output_height,
            );
            camera.device_id = params.sources.camera_id.clone();
            place_camera_keeping_crop(&mut camera, full_frame_transform());
            scene.sources.push(camera);
        }
        LayoutPreset::DualSplit
        | LayoutPreset::CameraPip
        | LayoutPreset::VerticalDualSplit
        | LayoutPreset::VerticalCameraPip => {
            push_two_cameras(&mut scene, &params, output_width, output_height);
        }
        LayoutPreset::ScreenOnly | LayoutPreset::VerticalScreenOnly => {
            // Screen-only never composites the camera; the vertical variant is
            // the same full-frame arrangement on the portrait canvas (covering,
            // per the vertical fill law — horizontal keeps contain).
            scene.sources.push(base_source(&params.sources));
        }
        LayoutPreset::SideBySide => {
            // Screen and camera occupy fixed side-by-side regions (screen larger).
            let (screen_fraction, camera_fraction) =
                side_by_side_fractions(params.layout.side_by_side_split);
            let camera_right = matches!(
                params.layout.side_by_side_camera_side,
                SideBySideCameraSide::Right
            );
            let (screen_x, camera_x) = if camera_right {
                (0.0, screen_fraction)
            } else {
                (camera_fraction, 0.0)
            };

            let mut base = base_source(&params.sources);
            base.transform = region_transform(screen_x, screen_fraction);
            base.default_transform = base.transform.clone();
            scene.sources.push(base);

            if let Some(camera_id) = params.sources.camera_id.clone() {
                let mut camera =
                    camera_source(camera_id, &params.layout, output_width, output_height);
                place_camera_keeping_crop(&mut camera, region_transform(camera_x, camera_fraction));
                scene.sources.push(camera);
            }
        }
        // Stacked portrait arrangements (9:16 short-form). Fractions are
        // canvas-normalized so they stay sane even on a landscape canvas.
        LayoutPreset::VerticalCameraTop => {
            let bands = VerticalStackBands {
                camera_y: 0.0,
                camera_height: VERTICAL_CAMERA_BAND,
            };
            push_vertical_stack(&mut scene, &params, output_width, output_height, bands);
        }
        LayoutPreset::VerticalCameraBottom => {
            let bands = VerticalStackBands {
                camera_y: 1.0 - VERTICAL_CAMERA_BAND,
                camera_height: VERTICAL_CAMERA_BAND,
            };
            push_vertical_stack(&mut scene, &params, output_width, output_height, bands);
        }
        LayoutPreset::VerticalSplit => {
            let bands = VerticalStackBands {
                camera_y: 0.5,
                camera_height: 0.5,
            };
            push_vertical_stack(&mut scene, &params, output_width, output_height, bands);
        }
        // Explicit arm (no wildcard): a new preset must state its composition
        // here or fail to compile — the old `_ =>` silently composited unknown
        // presets as screen-camera. The vertical variant is the identical
        // arrangement on the portrait canvas: screen full-frame (covering, per
        // the vertical fill law), camera as the user's corner/size/shape inset
        // bubble. Vertical only: with no screen-side source the camera covers
        // the whole canvas instead of floating over a dead placeholder (the
        // horizontal twin keeps the placeholder — landscape mode has no fill
        // law and Camera is the camera-only home there).
        LayoutPreset::ScreenCamera | LayoutPreset::VerticalScreenCamera => {
            if matches!(
                params.layout.layout_preset,
                LayoutPreset::VerticalScreenCamera
            ) && !has_screen_source(&params.sources)
                && let Some(camera_id) = params.sources.camera_id.clone()
            {
                let mut camera =
                    camera_source(camera_id, &params.layout, output_width, output_height);
                place_camera_keeping_crop(&mut camera, full_frame_transform());
                scene.sources.push(camera);
            } else {
                scene.sources.push(base_source(&params.sources));
                if let Some(camera_id) = params.sources.camera_id.clone() {
                    scene.sources.push(camera_source(
                        camera_id,
                        &params.layout,
                        output_width,
                        output_height,
                    ));
                }
            }
        }
    }

    scene
}

pub fn update_source_transform(
    scene: &mut Scene,
    params: SceneTransformUpdateParams,
) -> Result<Scene, String> {
    let source = find_source_mut(scene, &params.source_id)?;
    let transform = apply_transform_patch(source.transform.clone(), params.transform);
    source.transform = match params.snap {
        SceneTransformSnap::None => sanitize_transform_unsnapped(transform),
        SceneTransformSnap::Legacy => sanitize_transform(transform),
    };
    Ok(scene.clone())
}

pub fn reset_source_transform(
    scene: &mut Scene,
    params: SceneSourceParams,
) -> Result<Scene, String> {
    let source = find_source_mut(scene, &params.source_id)?;
    source.transform = source.default_transform.clone();
    Ok(scene.clone())
}

pub fn update_source_visibility(
    scene: &mut Scene,
    params: SceneSourceVisibilityParams,
) -> Result<Scene, String> {
    let source = find_source_mut(scene, &params.source_id)?;
    source.visible = params.visible;
    Ok(scene.clone())
}

pub fn reorder_sources(scene: &mut Scene, params: SceneSourceOrderParams) -> Result<Scene, String> {
    if params.source_ids.len() != scene.sources.len() {
        return Err("sourceIds must include every source exactly once".to_string());
    }

    let mut reordered = Vec::with_capacity(scene.sources.len());
    for source_id in params.source_ids {
        let Some(index) = scene
            .sources
            .iter()
            .position(|source| source.id == source_id)
        else {
            return Err(format!("Unknown source id: {source_id}"));
        };
        reordered.push(scene.sources.remove(index));
    }
    scene.sources = reordered;
    Ok(scene.clone())
}

pub fn nudge_source(
    scene: &mut Scene,
    source_id: &str,
    direction_x: f64,
    direction_y: f64,
    large: bool,
) -> Result<Scene, String> {
    let step = if large { 0.025 } else { 0.005 };
    let source = find_source_mut(scene, source_id)?;
    // No snapping on nudge: the snap magnet (threshold 0.015) is a DRAG
    // convenience, but it swallowed every small nudge step (0.005) taken from
    // a snapped edge/center — each arrow click moved and instantly snapped
    // back, a permanent no-op. Arrow nudges are precision intent.
    source.transform = sanitize_transform_unsnapped(SceneTransform {
        x: source.transform.x + direction_x * step,
        y: source.transform.y + direction_y * step,
        ..source.transform.clone()
    });
    Ok(scene.clone())
}

pub fn snap_transform(mut transform: SceneTransform) -> SceneTransform {
    transform.x = snap_position(transform.x, transform.width);
    transform.y = snap_position(transform.y, transform.height);
    transform
}

/// Freeform composition: every selected source participates (screen-side base
/// exactly like the ScreenCamera arm, camera when selected), then the user's
/// override moves/sizes each box. Crops (camera zoom/pan) ride the computed
/// transform so the lens controls keep working; overrides are sanitized with
/// the same clamps as a live transform update, WITHOUT the edge/center snap
/// (an override IS a precise user value, like a nudge).
fn push_freeform_sources(
    scene: &mut Scene,
    params: &SceneConfigParams,
    output_width: u32,
    output_height: u32,
) {
    if params.layout.layout_preset.shows_two_cameras() {
        // Freeform over a two-camera preset has no screen either.
        push_two_cameras(scene, params, output_width, output_height);
    } else {
        scene.sources.push(base_source(&params.sources));
        if let Some(camera_id) = params.sources.camera_id.clone() {
            scene.sources.push(camera_source(
                camera_id,
                &params.layout,
                output_width,
                output_height,
            ));
        }
    }
    for camera_id in other_cameras(&params.sources) {
        let id = other_camera_source_id(camera_id);
        if !scene.sources.iter().any(|source| source.id == id) {
            scene.sources.push(other_camera_source(
                camera_id,
                &params.layout,
                output_width,
                output_height,
            ));
        }
    }
    for source in &mut scene.sources {
        let layout = camera_box_layout(&params.layout, source);
        apply_transform_override(
            source,
            &params.layout.source_transform_overrides,
            &layout,
            output_width,
            output_height,
        );
    }
}

/// The scene's other cameras (plan 279 M5), without the main one or a repeat.
fn other_cameras(sources: &SourceSelection) -> Vec<&str> {
    let mut others: Vec<&str> = Vec::new();
    for camera_id in &sources.cameras {
        if sources.camera_id.as_ref() != Some(camera_id) && !others.contains(&camera_id.as_str()) {
            others.push(camera_id);
        }
    }
    others.truncate(MAX_OTHER_CAMERAS);
    others
}

/// Dual split and Picture in picture (plan 279 M5): the main camera under the
/// first of the others. Alone, the main camera fills the canvas.
fn push_two_cameras(
    scene: &mut Scene,
    params: &SceneConfigParams,
    output_width: u32,
    output_height: u32,
) {
    let mut main = camera_source(
        params.sources.camera_id.clone().unwrap_or_default(),
        &params.layout,
        output_width,
        output_height,
    );
    main.device_id = params.sources.camera_id.clone();
    let Some(other_id) = other_cameras(&params.sources).first().copied() else {
        place_camera_keeping_crop(&mut main, full_frame_transform());
        scene.sources.push(main);
        return;
    };
    let mut other = other_camera_source(other_id, &params.layout, output_width, output_height);
    let halves = match params.layout.layout_preset {
        LayoutPreset::DualSplit => Some((region_transform(0.0, 0.5), region_transform(0.5, 0.5))),
        LayoutPreset::VerticalDualSplit => Some((
            vertical_band_transform(0.0, 0.5),
            vertical_band_transform(0.5, 0.5),
        )),
        // Picture in picture: the other one keeps the layout's camera box.
        _ => None,
    };
    match halves {
        Some((first, second)) => {
            place_camera_keeping_crop(&mut main, first);
            place_camera_keeping_crop(&mut other, second);
        }
        None => place_camera_keeping_crop(&mut main, full_frame_transform()),
    }
    scene.sources.push(main);
    scene.sources.push(other);
}

/// Applies a Freeform per-source override on top of a source's layout-derived
/// transform. For the camera source, the box is first conformed to the mask
/// aspect law (circle → square in pixels, `cameraAspect` square → 1:1 px,
/// portrait → 3:4 px, source → free) the same way `custom_camera_box_fractions`
/// conforms a Custom-mode preset box — because Freeform is a bubble everywhere
/// the mask law applies (see `scene_geometry::camera_mask`), so a dragged
/// circle must stay round-in-a-square instead of settling into whatever
/// rectangle the user drew. Width drives, height follows, and the box's
/// CENTRE (not its corner) is preserved so conforming the aspect never makes
/// the box appear to jump. The screen/base source is untouched: it always
/// takes the override box as given, and with it the crop saved beside it
/// (plan 213 G2). The camera's crop stays its zoom and pan.
fn apply_transform_override(
    source: &mut SceneSource,
    overrides: &std::collections::BTreeMap<String, crate::protocol::SourceTransformOverride>,
    layout: &crate::protocol::LayoutSettings,
    output_width: u32,
    output_height: u32,
) {
    let Some(value) = overrides.get(&source.id) else {
        return;
    };
    // Mirrors `custom_camera_box_fractions`' `forced_ratio` match exactly: a
    // free (Rectangle shape, Source aspect) camera box passes straight
    // through as `value.x/y/width/height` — not just numerically close, but
    // the identical f64s — because a saved-override round trip must stay
    // bit-exact (`precision_commits_survive_saved_freeform_overrides_without_resnapping`).
    // Routing that case through the centre/half-width arithmetic below would
    // reproduce `value.x` only up to float rounding, not exactly.
    let is_shaped = source.kind == SceneSourceKind::Camera
        && (matches!(layout.camera_shape, crate::protocol::CameraShape::Circle)
            || matches!(
                layout.camera_aspect,
                crate::protocol::CameraAspect::Square | crate::protocol::CameraAspect::Portrait
            ));
    let (width, height, x, y) = if is_shaped {
        let center_x = value.x + value.width / 2.0;
        let center_y = value.y + value.height / 2.0;
        let (width, height) = custom_camera_box_fractions(
            layout,
            value.camera_box(),
            &source.transform,
            output_width,
            output_height,
        );
        let x = (center_x - width / 2.0).clamp(0.0, (1.0 - width).max(0.0));
        let y = (center_y - height / 2.0).clamp(0.0, (1.0 - height).max(0.0));
        (width, height, x, y)
    } else {
        (value.width, value.height, value.x, value.y)
    };
    let crop = if source_takes_saved_crop(&source.kind) {
        SceneTransform {
            crop_left: value.crop_left,
            crop_top: value.crop_top,
            crop_right: value.crop_right,
            crop_bottom: value.crop_bottom,
            ..source.transform.clone()
        }
    } else {
        source.transform.clone()
    };
    source.transform = sanitize_transform_unsnapped(SceneTransform {
        x,
        y,
        width,
        height,
        ..crop
    });
}

/// Only the screen side keeps a crop of its own (plan 213 G2). The camera
/// frames itself with zoom and pan, and every render path draws the test
/// pattern at the canvas size, so neither takes one.
fn source_takes_saved_crop(kind: &SceneSourceKind) -> bool {
    matches!(kind, SceneSourceKind::Screen | SceneSourceKind::Window)
}

fn base_source(sources: &SourceSelection) -> SceneSource {
    let (id, name, kind, device_id) = if let Some(window_id) = sources.window_id.clone() {
        (
            BASE_SOURCE_ID,
            "Window capture",
            SceneSourceKind::Window,
            Some(window_id),
        )
    } else if let Some(screen_id) = sources.screen_id.clone() {
        (
            BASE_SOURCE_ID,
            "Screen capture",
            SceneSourceKind::Screen,
            Some(screen_id),
        )
    } else if sources.test_pattern {
        (
            TEST_PATTERN_SOURCE_ID,
            "Test pattern",
            SceneSourceKind::TestPattern,
            None,
        )
    } else {
        (
            BASE_SOURCE_ID,
            "Screen capture",
            SceneSourceKind::Screen,
            None,
        )
    };
    let transform = full_frame_transform();

    SceneSource {
        id: id.to_string(),
        name: name.to_string(),
        kind,
        device_id,
        transform: transform.clone(),
        default_transform: transform,
        visible: true,
        locked: false,
    }
}

fn camera_source(
    camera_id: String,
    layout: &crate::protocol::LayoutSettings,
    output_width: u32,
    output_height: u32,
) -> SceneSource {
    let default_transform = preset_camera_transform(layout, output_width, output_height);
    // A dragged or free-resized camera (custom mode) overrides position AND
    // size (aspect law permitting); the crop and the default_transform stay
    // tied to the layout so zoom/pan keep working and Reset restores the
    // corner/size preset.
    let transform = resolved_camera_transform(layout, output_width, output_height);
    SceneSource {
        id: CAMERA_SOURCE_ID.to_string(),
        name: "Camera".to_string(),
        kind: SceneSourceKind::Camera,
        device_id: Some(camera_id),
        transform,
        default_transform,
        visible: true,
        locked: false,
    }
}

/// One of the scene's other cameras, in the camera box of the layout as that
/// camera reads it.
fn other_camera_source(
    camera_id: &str,
    layout: &crate::protocol::LayoutSettings,
    output_width: u32,
    output_height: u32,
) -> SceneSource {
    let layout = layout.for_other_camera(camera_id);
    SceneSource {
        id: other_camera_source_id(camera_id),
        ..camera_source(camera_id.to_string(), &layout, output_width, output_height)
    }
}

/// Place a camera into a preset frame while keeping the zoom/pan crop that
/// `camera_source` derived from the layout. Placement transforms only say
/// WHERE the camera sits; overwriting the whole transform silently discarded
/// the crop, which made Zoom / Pan X / Pan Y no-ops in every preset except
/// ScreenCamera (owner report, 2026-08-19). All three render paths (Metal,
/// CPU, FFmpeg) consume the same crop fields, so parity holds.
fn place_camera_keeping_crop(camera: &mut SceneSource, placement: SceneTransform) {
    let mut placed = placement;
    placed.crop_left = camera.transform.crop_left;
    placed.crop_top = camera.transform.crop_top;
    placed.crop_right = camera.transform.crop_right;
    placed.crop_bottom = camera.transform.crop_bottom;
    camera.transform = placed.clone();
    camera.default_transform = placed;
}

fn full_frame_transform() -> SceneTransform {
    SceneTransform {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        crop_left: 0.0,
        crop_top: 0.0,
        crop_right: 0.0,
        crop_bottom: 0.0,
    }
}

fn region_transform(x: f64, width: f64) -> SceneTransform {
    SceneTransform {
        x,
        y: 0.0,
        width,
        height: 1.0,
        crop_left: 0.0,
        crop_top: 0.0,
        crop_right: 0.0,
        crop_bottom: 0.0,
    }
}

/// Camera band height for the stacked vertical (9:16) presets. Owner taste
/// review may tune this (0.35-0.45); Split ignores it and shares evenly.
/// Shared with the legacy FFmpeg path (recording.rs) so the two render paths
/// cannot drift apart.
pub(crate) const VERTICAL_CAMERA_BAND: f64 = 0.4;

/// Aspect assumed for the screen when its real size is not known at scene
/// build time. Displays and most shared windows are 16:9; a different source
/// is CONTAINED inside the band (scene background beside it), never cropped.
pub(crate) const VERTICAL_FIT_DEFAULT_SCREEN_ASPECT: f64 = 16.0 / 9.0;
/// Clamp for the fit screen band (owner decision O3): an ultrawide must not
/// shrink to a sliver and a tall window must not starve the camera.
pub(crate) const VERTICAL_FIT_SCREEN_BAND_MIN: f64 = 0.20;
pub(crate) const VERTICAL_FIT_SCREEN_BAND_MAX: f64 = 0.60;

/// Screen band height, as a canvas fraction, for `VerticalScreenFraming::Fit`:
/// the height a `source_aspect` screen needs at FULL canvas width, clamped,
/// and snapped to an even pixel row so the compositor bands and the legacy
/// FFmpeg vstack (yuv420p) agree to the pixel. 16:9 on 1080x1920 → 608 px.
/// Shared with recording.rs so the render paths cannot drift apart.
pub(crate) fn vertical_fit_screen_band_fraction(
    canvas_width: u32,
    canvas_height: u32,
    source_aspect: Option<f64>,
) -> f64 {
    let canvas_width = f64::from(canvas_width.max(2));
    let canvas_height = f64::from(canvas_height.max(2));
    let aspect = source_aspect
        .filter(|aspect| aspect.is_finite() && *aspect > 0.0)
        .unwrap_or(VERTICAL_FIT_DEFAULT_SCREEN_ASPECT);
    let fraction = ((canvas_width / aspect) / canvas_height)
        .clamp(VERTICAL_FIT_SCREEN_BAND_MIN, VERTICAL_FIT_SCREEN_BAND_MAX);
    let rows = ((fraction * canvas_height / 2.0).round() * 2.0).clamp(2.0, canvas_height - 2.0);
    rows / canvas_height
}

/// Camera band geometry for a stacked vertical preset; the screen takes the
/// complementary band.
struct VerticalStackBands {
    camera_y: f64,
    camera_height: f64,
}

/// Push the stacked vertical arrangement: camera band at the given geometry,
/// screen in the complementary band. Both bands COVER their regions (scale to
/// fill + center crop — scene_geometry's vertical fill law), and like
/// side-by-side regions the camera band keeps no bubble mask. With exactly
/// one active source the bands collapse: the present source covers the WHOLE
/// canvas — a black band where the other source would sit is never lawful
/// short-form output (full-canvas fill plan, 2026-07-13).
fn push_vertical_stack(
    scene: &mut Scene,
    params: &SceneConfigParams,
    output_width: u32,
    output_height: u32,
    bands: VerticalStackBands,
) {
    if let Some(source) = collapsed_vertical_single_source(params, output_width, output_height) {
        scene.sources.push(source);
        return;
    }

    // Fit framing: the SCREEN decides the split. Its band is exactly as tall
    // as the whole screen needs at full width (no crop, no letterbox) and the
    // camera covers everything else; the preset keeps only its stack ORDER.
    let bands = if matches!(
        params.layout.vertical_screen_framing,
        crate::protocol::VerticalScreenFraming::Fit
    ) {
        let screen_height = vertical_fit_screen_band_fraction(output_width, output_height, None);
        let camera_height = 1.0 - screen_height;
        VerticalStackBands {
            camera_y: if bands.camera_y == 0.0 {
                0.0
            } else {
                screen_height
            },
            camera_height,
        }
    } else {
        bands
    };

    let (screen_y, screen_height) = if bands.camera_y == 0.0 {
        (bands.camera_height, 1.0 - bands.camera_height)
    } else {
        (0.0, bands.camera_y)
    };

    let mut base = base_source(&params.sources);
    base.transform = vertical_band_transform(screen_y, screen_height);
    base.default_transform = base.transform.clone();
    scene.sources.push(base);

    if let Some(camera_id) = params.sources.camera_id.clone() {
        let mut camera = camera_source(camera_id, &params.layout, output_width, output_height);
        place_camera_keeping_crop(
            &mut camera,
            vertical_band_transform(bands.camera_y, bands.camera_height),
        );
        scene.sources.push(camera);
    }
}

/// A screen-side source is selected: a window, a screen, or the test pattern
/// (the same precedence base_source composites).
fn has_screen_source(sources: &SourceSelection) -> bool {
    sources.window_id.is_some() || sources.screen_id.is_some() || sources.test_pattern
}

/// The single full-canvas source a two-role vertical preset collapses to when
/// only one source is active, or None when both roles are filled and the
/// preset's own arrangement applies. With neither source active this yields
/// the full-frame placeholder base (never a dead band).
fn collapsed_vertical_single_source(
    params: &SceneConfigParams,
    output_width: u32,
    output_height: u32,
) -> Option<SceneSource> {
    let has_screen = has_screen_source(&params.sources);
    let camera_id = params.sources.camera_id.clone();
    match (has_screen, camera_id) {
        (true, Some(_)) => None,
        (false, Some(camera_id)) => {
            let mut camera = camera_source(camera_id, &params.layout, output_width, output_height);
            place_camera_keeping_crop(&mut camera, full_frame_transform());
            Some(camera)
        }
        (_, None) => Some(base_source(&params.sources)),
    }
}

fn vertical_band_transform(y: f64, height: f64) -> SceneTransform {
    SceneTransform {
        x: 0.0,
        y,
        width: 1.0,
        height,
        crop_left: 0.0,
        crop_top: 0.0,
        crop_right: 0.0,
        crop_bottom: 0.0,
    }
}

fn apply_transform_patch(
    mut transform: SceneTransform,
    patch: SceneTransformPatch,
) -> SceneTransform {
    if let Some(value) = patch.x {
        transform.x = value;
    }
    if let Some(value) = patch.y {
        transform.y = value;
    }
    if let Some(value) = patch.width {
        transform.width = value;
    }
    if let Some(value) = patch.height {
        transform.height = value;
    }
    if let Some(value) = patch.crop_left {
        transform.crop_left = value;
    }
    if let Some(value) = patch.crop_top {
        transform.crop_top = value;
    }
    if let Some(value) = patch.crop_right {
        transform.crop_right = value;
    }
    if let Some(value) = patch.crop_bottom {
        transform.crop_bottom = value;
    }
    transform
}

/// Only the crop half of the sanitizer: each axis' pair under the 95%
/// ceiling, NaN as no crop. The editor's live crop draft uses it too, so the
/// Preview never shows a crop the commit would refuse.
pub(crate) fn sanitize_crop(transform: SceneTransform) -> SceneTransform {
    let (crop_left, crop_right) = normalize_crop_pair(
        clean_number(transform.crop_left),
        clean_number(transform.crop_right),
    );
    let (crop_top, crop_bottom) = normalize_crop_pair(
        clean_number(transform.crop_top),
        clean_number(transform.crop_bottom),
    );
    SceneTransform {
        crop_left,
        crop_top,
        crop_right,
        crop_bottom,
        ..transform
    }
}

fn sanitize_transform(transform: SceneTransform) -> SceneTransform {
    snap_transform(sanitize_transform_unsnapped(transform))
}

// Clamp + clean without the edge/center snap — for precision operations
// (numeric/gesture edits, saved overrides and arrow nudges) where the snap
// magnet must not undo the movement. The bounds are the protocol's (plan 215
// E3, D2): a box up to 400% of the canvas, placed from three canvases left
// or above to four right or below; what hangs off the canvas is cut by every
// render path. The editor keeps at least 5% of the canvas covered
// (`stage-transform.ts`, `transform-fields-math.ts`); the backend only
// bounds the numbers.
fn sanitize_transform_unsnapped(transform: SceneTransform) -> SceneTransform {
    use crate::scene_geometry::{
        MAX_SOURCE_POSITION_FRACTION, MAX_SOURCE_SIZE_FRACTION, MIN_SOURCE_POSITION_FRACTION,
    };
    let transform = sanitize_crop(transform);
    SceneTransform {
        x: clean_number(transform.x)
            .clamp(MIN_SOURCE_POSITION_FRACTION, MAX_SOURCE_POSITION_FRACTION),
        y: clean_number(transform.y)
            .clamp(MIN_SOURCE_POSITION_FRACTION, MAX_SOURCE_POSITION_FRACTION),
        width: clean_number(transform.width).clamp(0.0, MAX_SOURCE_SIZE_FRACTION),
        height: clean_number(transform.height).clamp(0.0, MAX_SOURCE_SIZE_FRACTION),
        ..transform
    }
}

fn normalize_crop_pair(first: f64, second: f64) -> (f64, f64) {
    let mut first = first.clamp(0.0, 0.95);
    let mut second = second.clamp(0.0, 0.95);
    let total = first + second;
    if total > 0.95 {
        let scale = 0.95 / total;
        first *= scale;
        second *= scale;
    }
    (first, second)
}

fn snap_position(position: f64, size: f64) -> f64 {
    if position.abs() <= SNAP_THRESHOLD {
        0.0
    } else if ((position + size) - 1.0).abs() <= SNAP_THRESHOLD {
        1.0 - size
    } else if ((position + (size / 2.0)) - 0.5).abs() <= SNAP_THRESHOLD {
        0.5 - (size / 2.0)
    } else {
        position
    }
}

fn clean_number(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

fn find_source_mut<'a>(
    scene: &'a mut Scene,
    source_id: &str,
) -> Result<&'a mut SceneSource, String> {
    scene
        .sources
        .iter_mut()
        .find(|source| source.id == source_id)
        .ok_or_else(|| format!("Unknown source id: {source_id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        BackgroundFit, CameraAspect, CameraCorner, CameraFit, CameraShape, CameraSize,
        CameraTransform, CameraTransformMode, EffectiveSceneBackground, LayoutPreset,
        LayoutSettings, SideBySideSplit, SourceSelection,
    };
    use crate::scene_geometry::scene_source_rect_pixels;

    #[test]
    fn vertical_camera_top_stacks_camera_band_over_covered_screen() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::VerticalCameraTop;
        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 2);
        let screen = &scene.sources[0];
        let camera = &scene.sources[1];

        // Screen fills the lower band edge-to-edge.
        assert_eq!(screen.transform.x, 0.0);
        assert_eq!(screen.transform.y, VERTICAL_CAMERA_BAND);
        assert_eq!(screen.transform.width, 1.0);
        assert_eq!(screen.transform.height, 1.0 - VERTICAL_CAMERA_BAND);

        // Camera band sits on top, full width.
        assert_eq!(camera.transform.x, 0.0);
        assert_eq!(camera.transform.y, 0.0);
        assert_eq!(camera.transform.width, 1.0);
        assert_eq!(camera.transform.height, VERTICAL_CAMERA_BAND);
        assert_eq!(camera.default_transform, camera.transform);
    }

    #[test]
    fn vertical_camera_bottom_mirrors_the_stack() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::VerticalCameraBottom;
        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 2);
        let screen = &scene.sources[0];
        let camera = &scene.sources[1];

        // Screen fills the upper band edge-to-edge.
        assert_eq!(screen.transform.y, 0.0);
        assert_eq!(screen.transform.width, 1.0);
        assert_eq!(screen.transform.height, 1.0 - VERTICAL_CAMERA_BAND);

        // Camera band sits at the bottom, full width.
        assert_eq!(camera.transform.y, 1.0 - VERTICAL_CAMERA_BAND);
        assert_eq!(camera.transform.width, 1.0);
        assert_eq!(camera.transform.height, VERTICAL_CAMERA_BAND);
        assert_eq!(camera.default_transform, camera.transform);
    }

    fn portrait_fit_params(preset: LayoutPreset) -> SceneConfigParams {
        let mut params = base_params();
        params.layout.layout_preset = preset;
        params.layout.vertical_screen_framing = crate::protocol::VerticalScreenFraming::Fit;
        params.video = Some(crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Custom,
            width: 1080,
            height: 1920,
            fps: 30,
            bitrate_kbps: 6000,
        });
        params
    }

    #[test]
    fn fit_screen_band_is_exactly_the_screen_at_full_width() {
        // 16:9 at 1080 wide is 607.5 rows → the even 608, 31.7% of 1920.
        let fraction = vertical_fit_screen_band_fraction(1080, 1920, None);
        assert_eq!(fraction, 608.0 / 1920.0);
        assert_eq!(
            vertical_fit_screen_band_fraction(1080, 1920, Some(16.0 / 9.0)),
            fraction
        );
        // Owner decision O3: clamp 20%-60%. Ultrawide 32:9 would be 15.8%.
        assert_eq!(
            vertical_fit_screen_band_fraction(1080, 1920, Some(32.0 / 9.0)),
            VERTICAL_FIT_SCREEN_BAND_MIN
        );
        // A 3:4 portrait window would want 75%: the camera keeps 40%.
        assert_eq!(
            vertical_fit_screen_band_fraction(1080, 1920, Some(0.75)),
            VERTICAL_FIT_SCREEN_BAND_MAX
        );
        // Garbage aspects fall back to 16:9 instead of poisoning the scene.
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                vertical_fit_screen_band_fraction(1080, 1920, Some(bad)),
                fraction
            );
        }
        // Every band is an even pixel row count (yuv420p vstack parity).
        for (width, height) in [(1080, 1920), (720, 1280), (1440, 2560), (2160, 3840)] {
            let rows = vertical_fit_screen_band_fraction(width, height, None) * f64::from(height);
            assert_eq!(rows.fract(), 0.0, "{width}x{height}");
            assert_eq!(rows as u32 % 2, 0, "{width}x{height}");
        }
    }

    #[test]
    fn fit_camera_bottom_shows_the_whole_screen_on_top_of_the_camera() {
        // The owner's live layout (2026-09-21): screen on top, camera below,
        // nothing on the shared screen cropped away.
        let scene =
            scene_from_capture_config(portrait_fit_params(LayoutPreset::VerticalCameraBottom));
        assert_eq!(scene.sources.len(), 2);
        let screen = scene_source_rect_pixels(&scene.sources[0].transform, 1080, 1920).unwrap();
        let camera = scene_source_rect_pixels(&scene.sources[1].transform, 1080, 1920).unwrap();
        assert_eq!(
            (screen.x, screen.y, screen.width, screen.height),
            (0, 0, 1080, 608)
        );
        assert_eq!(
            (camera.x, camera.y, camera.width, camera.height),
            (0, 608, 1080, 1312)
        );
        assert_eq!(
            scene.sources[1].default_transform,
            scene.sources[1].transform
        );
    }

    #[test]
    fn fit_keeps_each_stacked_presets_order_but_lets_the_screen_size_the_bands() {
        let top = scene_from_capture_config(portrait_fit_params(LayoutPreset::VerticalCameraTop));
        let screen = scene_source_rect_pixels(&top.sources[0].transform, 1080, 1920).unwrap();
        let camera = scene_source_rect_pixels(&top.sources[1].transform, 1080, 1920).unwrap();
        assert_eq!((camera.y, camera.height), (0, 1312));
        assert_eq!((screen.y, screen.height), (1312, 608));

        // Split under fit is screen-on-top like its fill twin; the band
        // follows the screen instead of the 50/50 share.
        let split = scene_from_capture_config(portrait_fit_params(LayoutPreset::VerticalSplit));
        let screen = scene_source_rect_pixels(&split.sources[0].transform, 1080, 1920).unwrap();
        let camera = scene_source_rect_pixels(&split.sources[1].transform, 1080, 1920).unwrap();
        assert_eq!((screen.y, screen.height), (0, 608));
        assert_eq!((camera.y, camera.height), (608, 1312));
    }

    #[test]
    fn fill_framing_is_untouched_by_the_fit_field() {
        // Default (Fill) output must stay byte-identical: the short-form law.
        let mut params = portrait_fit_params(LayoutPreset::VerticalCameraBottom);
        params.layout.vertical_screen_framing = crate::protocol::VerticalScreenFraming::Fill;
        let scene = scene_from_capture_config(params);
        assert_eq!(
            scene.sources[0].transform.height,
            1.0 - VERTICAL_CAMERA_BAND
        );
        assert_eq!(scene.sources[1].transform.y, 1.0 - VERTICAL_CAMERA_BAND);
    }

    #[test]
    fn fit_still_collapses_to_one_full_canvas_source() {
        // No camera: the screen owns the canvas (contained by the fit policy),
        // never a dead camera band.
        let mut params = portrait_fit_params(LayoutPreset::VerticalCameraBottom);
        params.sources.camera_id = None;
        let scene = scene_from_capture_config(params);
        assert_eq!(scene.sources.len(), 1);
        assert_eq!(scene.sources[0].transform.height, 1.0);
    }

    #[test]
    fn vertical_split_shares_the_canvas_evenly_screen_on_top() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::VerticalSplit;
        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 2);
        let screen = &scene.sources[0];
        let camera = &scene.sources[1];

        assert_eq!(screen.transform.y, 0.0);
        assert_eq!(screen.transform.height, 0.5);
        assert_eq!(camera.transform.y, 0.5);
        assert_eq!(camera.transform.height, 0.5);
        assert_eq!(screen.transform.width, 1.0);
        assert_eq!(camera.transform.width, 1.0);
    }

    #[test]
    fn vertical_screen_camera_composes_exactly_like_screen_camera() {
        // The inset scene delegates: full-frame screen + the user's camera
        // bubble (corner/size/shape/drag) — only the canvas differs.
        let mut landscape = base_params();
        landscape.layout.layout_preset = LayoutPreset::ScreenCamera;
        let mut portrait = base_params();
        portrait.layout.layout_preset = LayoutPreset::VerticalScreenCamera;

        let landscape_scene = scene_from_capture_config(landscape);
        let portrait_scene = scene_from_capture_config(portrait);

        assert_eq!(landscape_scene.sources, portrait_scene.sources);
    }

    #[test]
    fn vertical_screen_only_composes_exactly_like_screen_only() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::VerticalScreenOnly;
        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 1);
        assert_eq!(scene.sources[0].transform, full_frame_transform());
    }

    #[test]
    fn vertical_camera_only_composes_exactly_like_camera_only() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::VerticalCameraOnly;
        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 1);
        assert_eq!(scene.sources[0].kind, SceneSourceKind::Camera);
        assert_eq!(scene.sources[0].transform, full_frame_transform());
    }

    #[test]
    fn vertical_stack_without_camera_expands_the_screen_full_canvas() {
        // One active source covers the whole canvas — a black band where the
        // camera would sit is never lawful short-form output.
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::VerticalCameraTop;
        params.sources.camera_id = None;
        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 1);
        assert_eq!(scene.sources[0].transform, full_frame_transform());
    }

    #[test]
    fn vertical_stack_without_screen_expands_the_camera_full_canvas() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::VerticalSplit;
        params.sources.screen_id = None;
        params.sources.window_id = None;
        params.sources.test_pattern = false;
        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 1);
        assert_eq!(scene.sources[0].kind, SceneSourceKind::Camera);
        assert_eq!(scene.sources[0].transform, full_frame_transform());
    }

    #[test]
    fn vertical_screen_camera_without_screen_expands_the_camera_full_canvas() {
        // Vertical only: the bubble collapses to a full-canvas camera instead
        // of floating over a dead placeholder. The horizontal twin keeps the
        // placeholder (landscape mode has no fill law).
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::VerticalScreenCamera;
        params.sources.screen_id = None;
        params.sources.window_id = None;
        params.sources.test_pattern = false;
        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 1);
        assert_eq!(scene.sources[0].kind, SceneSourceKind::Camera);
        assert_eq!(scene.sources[0].transform, full_frame_transform());

        let mut horizontal = base_params();
        horizontal.layout.layout_preset = LayoutPreset::ScreenCamera;
        horizontal.sources.screen_id = None;
        horizontal.sources.window_id = None;
        horizontal.sources.test_pattern = false;
        let horizontal_scene = scene_from_capture_config(horizontal);
        assert_eq!(horizontal_scene.sources.len(), 2);
    }

    #[test]
    fn preview_output_preserves_canvas_aspect_inside_the_budget_box() {
        // Standard landscape canvases keep their historical preview sizes.
        assert_eq!(preview_output_dimensions(1920, 1080), (1280, 720));
        assert_eq!(preview_output_dimensions(3840, 2160), (1280, 720));
        assert_eq!(preview_output_dimensions(1280, 720), (1280, 720));
        // Portrait no longer distorts: 1080x1920 fits height-bound at 9:16.
        assert_eq!(preview_output_dimensions(1080, 1920), (404, 720));
        // Non-16:9 landscape scales by the binding axis instead of squashing.
        assert_eq!(preview_output_dimensions(1500, 1000), (1080, 720));
        // Small canvases pass through (evened), never upscaled.
        assert_eq!(preview_output_dimensions(640, 360), (640, 360));
        assert_eq!(preview_output_dimensions(3, 3), (2, 2));
    }

    // Camera shape/aspect feature (2026-07-06): the box aspect is decided HERE
    // once; every render path center-crops into it via Fill. Portrait = 3:4,
    // square = 1:1, source keeps the per-shape default; circle has no aspect.
    #[test]
    fn camera_box_size_follows_shape_and_aspect() {
        let medium = CameraSize::Medium;

        assert_eq!(
            camera_box_size(&medium, &CameraShape::Rectangle, &CameraAspect::Source),
            (360, 203)
        );
        assert_eq!(
            camera_box_size(&medium, &CameraShape::Rounded, &CameraAspect::Source),
            (360, 203)
        );
        assert_eq!(
            camera_box_size(&medium, &CameraShape::Rounded, &CameraAspect::Square),
            (360, 360)
        );
        assert_eq!(
            camera_box_size(&medium, &CameraShape::Rectangle, &CameraAspect::Portrait),
            (360, 480)
        );
        // Circle ignores aspect — a circle has no aspect.
        assert_eq!(
            camera_box_size(&medium, &CameraShape::Circle, &CameraAspect::Portrait),
            (360, 360)
        );
    }

    // Old persisted layouts predate cameraCornerRadiusPct/cameraAspect — they
    // must deserialize to the defaults, never fail.
    #[test]
    fn layout_settings_without_new_fields_deserialize_to_defaults() {
        let old_json = serde_json::json!({
            "layoutPreset": "screen-camera",
            "cameraCorner": "bottom-right",
            "cameraSize": "medium",
            "cameraShape": "rectangle",
            "cameraMargin": 32
        });
        let layout: LayoutSettings = serde_json::from_value(old_json).expect("old layout parses");

        assert_eq!(layout.camera_corner_radius_pct, 12);
        assert_eq!(layout.camera_aspect, crate::protocol::CameraAspect::Source);
        // Pre-freeform layouts must land in Preset with no overrides.
        assert_eq!(layout.arrangement_mode, ArrangementMode::Preset);
        assert!(layout.source_transform_overrides.is_empty());
    }

    fn two_cameras(preset: LayoutPreset, others: &[&str]) -> SceneConfigParams {
        let mut params = base_params();
        params.sources.camera_id = Some("camera:main".to_string());
        params.sources.cameras = others.iter().map(ToString::to_string).collect();
        params.layout.layout_preset = preset;
        params
    }

    fn boxes(scene: &Scene) -> Vec<(&str, Option<&str>, [f64; 4])> {
        scene
            .sources
            .iter()
            .map(|source| {
                let at = &source.transform;
                (
                    source.id.as_str(),
                    source.device_id.as_deref(),
                    [at.x, at.y, at.width, at.height],
                )
            })
            .collect()
    }

    #[test]
    fn the_two_camera_presets_show_the_main_camera_and_the_first_other_one() {
        // A screen is selected in every case: these presets never show it.
        for (preset, first, second) in [
            (
                LayoutPreset::DualSplit,
                [0.0, 0.0, 0.5, 1.0],
                [0.5, 0.0, 0.5, 1.0],
            ),
            (
                LayoutPreset::VerticalDualSplit,
                [0.0, 0.0, 1.0, 0.5],
                [0.0, 0.5, 1.0, 0.5],
            ),
        ] {
            let scene = scene_from_capture_config(two_cameras(preset, &["camera:b", "camera:c"]));
            assert_eq!(
                boxes(&scene),
                [
                    ("source:camera", Some("camera:main"), first),
                    ("source:camera:camera:b", Some("camera:b"), second),
                ]
            );
        }
        for (preset, one_camera) in [
            (LayoutPreset::CameraPip, LayoutPreset::ScreenCamera),
            (
                LayoutPreset::VerticalCameraPip,
                LayoutPreset::VerticalScreenCamera,
            ),
        ] {
            let scene = scene_from_capture_config(two_cameras(preset, &["camera:b"]));
            let known = scene_from_capture_config(two_cameras(one_camera, &[]));
            let inset = &known.sources[1].transform;
            assert_eq!(
                boxes(&scene),
                [
                    ("source:camera", Some("camera:main"), [0.0, 0.0, 1.0, 1.0]),
                    (
                        "source:camera:camera:b",
                        Some("camera:b"),
                        [inset.x, inset.y, inset.width, inset.height]
                    ),
                ]
            );
        }
    }

    #[test]
    fn a_two_camera_preset_with_no_second_camera_is_the_main_one_full() {
        // The main camera named again is no second camera.
        for others in [&[][..], &["camera:main"]] {
            for preset in [LayoutPreset::DualSplit, LayoutPreset::VerticalCameraPip] {
                let scene = scene_from_capture_config(two_cameras(preset, others));
                assert_eq!(
                    boxes(&scene),
                    [("source:camera", Some("camera:main"), [0.0, 0.0, 1.0, 1.0])]
                );
            }
        }
    }

    #[test]
    fn each_camera_is_framed_by_its_own_options() {
        let mut params = two_cameras(LayoutPreset::DualSplit, &["camera:b"]);
        params.layout.camera_zoom = 200;
        let scene = scene_from_capture_config(params.clone());
        assert!(scene.sources[0].transform.crop_left > 0.0);
        assert_eq!(scene.sources[1].transform.crop_left, 0.0);

        params.layout.camera_zoom = 100;
        params.layout.camera_options.insert(
            "camera:b".to_string(),
            videorc_protocol::cameras::CameraOptions {
                zoom: 200,
                ..Default::default()
            },
        );
        let scene = scene_from_capture_config(params);
        assert_eq!(scene.sources[0].transform.crop_left, 0.0);
        assert!(scene.sources[1].transform.crop_left > 0.0);
    }

    #[test]
    fn freeform_places_every_camera_by_its_own_id() {
        let others = ["camera:b", "camera:c", "camera:b", "camera:d", "camera:e"];
        let mut params = two_cameras(LayoutPreset::ScreenCamera, &others);
        params.layout.arrangement_mode = ArrangementMode::Freeform;
        params.layout.source_transform_overrides.insert(
            "source:camera:camera:c".to_string(),
            serde_json::from_value(serde_json::json!({
                "x": 0.1, "y": 0.2, "width": 0.3, "height": 0.4
            }))
            .unwrap(),
        );
        let scene = scene_from_capture_config(params.clone());
        assert_eq!(
            scene
                .sources
                .iter()
                .map(|source| source.id.as_str())
                .collect::<Vec<_>>(),
            [
                "source:base",
                "source:camera",
                "source:camera:camera:b",
                "source:camera:camera:c",
                "source:camera:camera:d",
            ],
            "three others at most, none twice"
        );
        assert_eq!(boxes(&scene)[3].2, [0.1, 0.2, 0.3, 0.4]);

        // Over a two-camera preset there is no screen, and the boxes start
        // where the preset has them.
        params.layout.layout_preset = LayoutPreset::DualSplit;
        params.layout.source_transform_overrides.clear();
        let scene = scene_from_capture_config(params);
        assert_eq!(boxes(&scene)[0].2, [0.0, 0.0, 0.5, 1.0]);
        assert_eq!(boxes(&scene)[1].2, [0.5, 0.0, 0.5, 1.0]);
        assert_eq!(scene.sources.len(), 4);
    }

    fn base_params() -> SceneConfigParams {
        SceneConfigParams {
            transition_ms: None,
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: Some("screen:screencapturekit:1".to_string()),
                window_id: None,
                camera_id: Some("camera:avfoundation-native:abc123".to_string()),
                microphone_id: None,
                test_pattern: false,
            },
            layout: LayoutSettings {
                camera_options: Default::default(),
                layout_preset: LayoutPreset::ScreenCamera,
                camera_transform_mode: CameraTransformMode::Preset,
                camera_transform: None,
                camera_corner: CameraCorner::BottomRight,
                camera_size: CameraSize::Medium,
                camera_shape: CameraShape::Rectangle,
                camera_corner_radius_pct: 12,
                camera_aspect: crate::protocol::CameraAspect::Source,
                camera_margin: 32,
                camera_fit: CameraFit::Fill,
                camera_mirror: false,
                camera_zoom: 100,
                camera_offset_x: 0,
                camera_offset_y: 0,
                side_by_side_split: SideBySideSplit::SeventyThirty,
                side_by_side_camera_side: SideBySideCameraSide::Right,
                vertical_screen_framing: crate::protocol::VerticalScreenFraming::Fill,
                vertical_camera_framing: crate::protocol::VerticalCameraFraming::Fill,
                horizontal_screen_framing: crate::protocol::HorizontalScreenFraming::Fit,
                arrangement_mode: crate::protocol::ArrangementMode::Preset,
                source_transform_overrides: std::collections::BTreeMap::new(),
                source_visibility: Default::default(),
                camera_look: Default::default(),
                camera_background: None,
                camera_close_up: None,
                camera_chroma_key_enabled: false,
                camera_chroma_key_color: "#00FF00".to_string(),
                camera_chroma_key_similarity_pct: 40,
                camera_chroma_key_smoothness_pct: 8,
                camera_chroma_key_spill_pct: 10,
                camera_chroma_key_edges: Default::default(),
            },
            video: None,
            background: None,
            protected_overlay_window_ids: Vec::new(),
        }
    }

    fn test_background(path: impl Into<String>) -> EffectiveSceneBackground {
        EffectiveSceneBackground {
            asset_id: "asset-1".to_string(),
            managed_asset_path: path.into(),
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
        }
    }

    fn temp_png_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "videorc-scene-{name}-{}-{}.png",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn custom_transform_moves_camera_without_touching_default() {
        let mut params = base_params();
        params.layout.camera_transform_mode = CameraTransformMode::Custom;
        params.layout.camera_transform = Some(CameraTransform {
            x: 0.4,
            y: 0.3,
            width: 0.25,
            height: 0.25,
        });

        let scene = scene_from_capture_config(params);
        let camera = scene
            .sources
            .iter()
            .find(|source| source.kind == SceneSourceKind::Camera)
            .expect("camera source present");

        assert!((camera.transform.x - 0.4).abs() < 1e-6);
        assert!((camera.transform.y - 0.3).abs() < 1e-6);
        // default_transform stays the bottom-right corner preset so Reset restores it.
        assert!(camera.default_transform.x > 0.6);
        assert!(camera.default_transform.y > 0.6);
        assert_ne!(camera.default_transform.x, camera.transform.x);
    }

    #[test]
    fn freeform_composes_base_sources_and_applies_overrides() {
        let mut params = base_params();
        params.layout.arrangement_mode = ArrangementMode::Freeform;
        params.layout.source_transform_overrides = std::collections::BTreeMap::from([
            (
                "source:base".to_string(),
                crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                    x: 0.05,
                    y: 0.1,
                    width: 0.6,
                    height: 0.6,
                }),
            ),
            (
                "source:camera".to_string(),
                crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                    x: 0.7,
                    y: 0.2,
                    width: 0.25,
                    height: 0.5,
                }),
            ),
        ]);

        let scene = scene_from_capture_config(params);
        assert_eq!(scene.sources.len(), 2);
        let screen = &scene.sources[0];
        let camera = &scene.sources[1];

        assert_eq!(screen.kind, SceneSourceKind::Screen);
        assert!((screen.transform.x - 0.05).abs() < 1e-9);
        assert!((screen.transform.width - 0.6).abs() < 1e-9);
        // Reset stays sane: default_transform keeps the preset-derived box.
        assert_eq!(screen.default_transform, full_frame_transform());

        assert_eq!(camera.kind, SceneSourceKind::Camera);
        assert!((camera.transform.x - 0.7).abs() < 1e-9);
        assert!((camera.transform.height - 0.5).abs() < 1e-9);
    }

    #[test]
    fn freeform_keeps_the_screens_saved_crop_and_never_the_cameras() {
        // Plan 213 G2: the crop saved beside the screen's box is the screen's
        // crop in the scene; a crop on the camera's entry is ignored, since
        // the camera frames itself with zoom and pan.
        let cropped =
            |x: f64, y: f64, width: f64, height: f64| crate::protocol::SourceTransformOverride {
                crop_left: 0.1,
                crop_top: 0.05,
                crop_right: 0.2,
                crop_bottom: 0.15,
                ..crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                    x,
                    y,
                    width,
                    height,
                })
            };
        let mut params = base_params();
        params.layout.arrangement_mode = ArrangementMode::Freeform;
        params.layout.source_transform_overrides = std::collections::BTreeMap::from([
            ("source:base".to_string(), cropped(0.0, 0.0, 0.8, 0.8)),
            ("source:camera".to_string(), cropped(0.7, 0.6, 0.25, 0.3)),
        ]);

        let scene = scene_from_capture_config(params.clone());
        let screen = &scene.sources[0];
        assert_eq!(
            (
                screen.transform.crop_left,
                screen.transform.crop_top,
                screen.transform.crop_right,
                screen.transform.crop_bottom
            ),
            (0.1, 0.05, 0.2, 0.15)
        );
        assert_eq!(
            screen.default_transform,
            full_frame_transform(),
            "Reset uncrops"
        );
        let camera = &scene.sources[1];
        assert_eq!(
            (camera.transform.crop_left, camera.transform.crop_right),
            (0.0, 0.0),
            "the camera's crop is its zoom and pan, not the saved one"
        );

        // A commit echoed back into the overrides rebuilds the same scene.
        let mut saved = params;
        for source in &scene.sources {
            let transform = &source.transform;
            saved.layout.source_transform_overrides.insert(
                source.id.clone(),
                crate::protocol::SourceTransformOverride {
                    x: transform.x,
                    y: transform.y,
                    width: transform.width,
                    height: transform.height,
                    crop_left: transform.crop_left,
                    crop_top: transform.crop_top,
                    crop_right: transform.crop_right,
                    crop_bottom: transform.crop_bottom,
                },
            );
        }
        assert_eq!(scene_from_capture_config(saved).sources, scene.sources);

        // An out-of-range crop is held to the same ceiling as a live edit.
        let mut wild = base_params();
        wild.layout.arrangement_mode = ArrangementMode::Freeform;
        wild.layout.source_transform_overrides = std::collections::BTreeMap::from([(
            "source:base".to_string(),
            crate::protocol::SourceTransformOverride {
                crop_left: 0.9,
                crop_right: 0.9,
                crop_top: f64::NAN,
                ..cropped(0.0, 0.0, 1.0, 1.0)
            },
        )]);
        let screen = scene_from_capture_config(wild).sources[0].transform.clone();
        assert!(screen.crop_left + screen.crop_right <= 0.95 + 1e-12);
        assert_eq!(screen.crop_top, 0.0);
    }

    #[test]
    fn freeform_override_wire_leaves_out_the_sides_that_crop_nothing() {
        // A box saved before plan 213 reads with no crop and writes back the
        // same bytes; a cropped screen writes only the sides it crops.
        let legacy = serde_json::json!({ "x": 0.1, "y": 0.2, "width": 0.5, "height": 0.4 });
        let parsed: crate::protocol::SourceTransformOverride =
            serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!((parsed.crop_left, parsed.crop_bottom), (0.0, 0.0));
        assert_eq!(serde_json::to_value(parsed).unwrap(), legacy);

        let cropped = serde_json::json!({
            "x": 0.1, "y": 0.2, "width": 0.5, "height": 0.4, "cropLeft": 0.25, "cropBottom": 0.1
        });
        let parsed: crate::protocol::SourceTransformOverride =
            serde_json::from_value(cropped.clone()).unwrap();
        assert_eq!((parsed.crop_left, parsed.crop_top), (0.25, 0.0));
        assert_eq!(serde_json::to_value(parsed).unwrap(), cropped);
    }

    #[test]
    fn freeform_without_overrides_matches_the_screen_camera_base() {
        let mut freeform = base_params();
        freeform.layout.arrangement_mode = ArrangementMode::Freeform;
        let mut preset = base_params();
        preset.layout.layout_preset = LayoutPreset::ScreenCamera;

        let freeform_scene = scene_from_capture_config(freeform);
        let preset_scene = scene_from_capture_config(preset);
        assert_eq!(freeform_scene.sources, preset_scene.sources);
    }

    #[test]
    fn freeform_ignores_the_selected_preset_arrangement() {
        // The preset id stays for orientation/memory; the composition is the
        // freeform base, not the preset's fixed bands.
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::SideBySide;
        params.layout.arrangement_mode = ArrangementMode::Freeform;
        params.layout.source_transform_overrides = std::collections::BTreeMap::from([(
            "source:base".to_string(),
            crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
            }),
        )]);

        let scene = scene_from_capture_config(params);
        let screen = &scene.sources[0];
        assert!((screen.transform.x - 0.25).abs() < 1e-9);
        assert!((screen.transform.width - 0.5).abs() < 1e-9);
    }

    #[test]
    fn freeform_overrides_keep_camera_crops_and_sanitize_values() {
        let mut params = base_params();
        params.layout.camera_zoom = 150;
        params.layout.arrangement_mode = ArrangementMode::Freeform;
        params.layout.source_transform_overrides = std::collections::BTreeMap::from([(
            "source:camera".to_string(),
            crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                x: f64::NAN,
                y: 9.0,
                width: 0.4,
                height: 0.4,
            }),
        )]);

        let scene = scene_from_capture_config(params);
        let camera = &scene.sources[1];
        // Sanitized like a live transform update: NaN -> 0, position clamped
        // to the protocol's bounds (plan 215 E3).
        assert_eq!(camera.transform.x, 0.0);
        assert_eq!(camera.transform.y, 4.0);
        // The zoom crop rides along.
        assert!(camera.transform.crop_left > 0.0 || camera.transform.crop_right > 0.0);
    }

    #[test]
    fn freeform_circle_override_squares_the_box_in_pixels_and_keeps_its_centre() {
        // A wide, short freeform box (x=0.375,y=0.375,w=0.25,h=0.1 at the
        // 1280x720 default) is far from square in PIXELS. Circle must square
        // it in pixel space (like `custom_camera_box_fractions` does for
        // Custom preset mode) and keep the box's CENTRE fixed rather than its
        // top-left corner.
        let mut params = base_params();
        params.layout.arrangement_mode = ArrangementMode::Freeform;
        params.layout.camera_shape = CameraShape::Circle;
        params.layout.source_transform_overrides = std::collections::BTreeMap::from([(
            "source:camera".to_string(),
            crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                x: 0.375,
                y: 0.375,
                width: 0.25,
                height: 0.1,
            }),
        )]);

        let scene = scene_from_capture_config(params);
        let camera = &scene.sources[1];
        assert_eq!(camera.kind, SceneSourceKind::Camera);

        let width_px = camera.transform.width * 1280.0;
        let height_px = camera.transform.height * 720.0;
        assert!(
            (width_px - height_px).abs() < 1e-6,
            "circle box must be square in pixels: {width_px} vs {height_px}"
        );

        let old_center_x = 0.375 + 0.25 / 2.0;
        let old_center_y = 0.375 + 0.1 / 2.0;
        let new_center_x = camera.transform.x + camera.transform.width / 2.0;
        let new_center_y = camera.transform.y + camera.transform.height / 2.0;
        assert!(
            (new_center_x - old_center_x).abs() < 1e-6,
            "centre x preserved: {new_center_x} vs {old_center_x}"
        );
        assert!(
            (new_center_y - old_center_y).abs() < 1e-6,
            "centre y preserved: {new_center_y} vs {old_center_y}"
        );
        // Width drove; the box grew taller, not narrower.
        assert!(camera.transform.height > 0.1);
    }

    #[test]
    fn freeform_rectangle_source_override_keeps_its_own_box() {
        // Rectangle shape with the free (Source) aspect never gets conformed
        // — the override box passes through exactly like a screen/base
        // override.
        let mut params = base_params();
        params.layout.arrangement_mode = ArrangementMode::Freeform;
        params.layout.source_transform_overrides = std::collections::BTreeMap::from([(
            "source:camera".to_string(),
            crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                x: 0.375,
                y: 0.375,
                width: 0.25,
                height: 0.1,
            }),
        )]);

        let scene = scene_from_capture_config(params);
        let camera = &scene.sources[1];
        assert!((camera.transform.x - 0.375).abs() < 1e-9);
        assert!((camera.transform.y - 0.375).abs() < 1e-9);
        assert!((camera.transform.width - 0.25).abs() < 1e-9);
        assert!((camera.transform.height - 0.1).abs() < 1e-9);
    }

    #[test]
    fn custom_transform_resizes_camera_and_keeps_preset_default() {
        // Free resize: a custom transform's width/height are honored for the
        // free-aspect rectangle; Reset still restores the S/M/L preset box.
        let mut params = base_params();
        params.layout.camera_transform_mode = CameraTransformMode::Custom;
        params.layout.camera_transform = Some(CameraTransform {
            x: 0.1,
            y: 0.1,
            width: 0.5,
            height: 0.45,
        });

        let scene = scene_from_capture_config(params);
        let camera = scene
            .sources
            .iter()
            .find(|source| source.kind == SceneSourceKind::Camera)
            .expect("camera source present");

        assert!((camera.transform.width - 0.5).abs() < 1e-9);
        assert!((camera.transform.height - 0.45).abs() < 1e-9);
        // The default stays the preset box so Reset works.
        assert!(camera.default_transform.width < 0.4);
        assert_ne!(camera.default_transform.width, camera.transform.width);
    }

    #[test]
    fn custom_resize_keeps_circle_boxes_square_in_pixels() {
        // The mask law owns shaped aspects: a circle's box stays square in
        // PIXELS no matter what the custom transform asked for.
        let mut params = base_params();
        params.layout.camera_shape = CameraShape::Circle;
        params.layout.camera_transform_mode = CameraTransformMode::Custom;
        params.layout.camera_transform = Some(CameraTransform {
            x: 0.1,
            y: 0.1,
            width: 0.5,
            height: 0.2,
        });

        let scene = scene_from_capture_config(params);
        let camera = &scene.sources[1];
        // Preview output is 1280x720 for the default params.
        let width_px = camera.transform.width * 1280.0;
        let height_px = camera.transform.height * 720.0;
        assert!(
            (width_px - height_px).abs() < 1.0,
            "{width_px} vs {height_px}"
        );
        assert!((camera.transform.width - 0.5).abs() < 1e-9);
    }

    #[test]
    fn custom_resize_keeps_forced_portrait_pixel_ratio() {
        let mut params = base_params();
        params.layout.camera_aspect = CameraAspect::Portrait;
        params.layout.camera_transform_mode = CameraTransformMode::Custom;
        params.layout.camera_transform = Some(CameraTransform {
            x: 0.0,
            y: 0.0,
            width: 0.3,
            height: 0.9,
        });

        let scene = scene_from_capture_config(params);
        let camera = &scene.sources[1];
        let width_px = camera.transform.width * 1280.0;
        let height_px = camera.transform.height * 720.0;
        assert!(((width_px / height_px) - 0.75).abs() < 1e-6);
        assert!((camera.transform.width - 0.3).abs() < 1e-9);
    }

    #[test]
    fn custom_resize_clamps_to_minimum_and_canvas() {
        let mut params = base_params();
        params.layout.camera_transform_mode = CameraTransformMode::Custom;
        params.layout.camera_transform = Some(CameraTransform {
            x: 0.0,
            y: 0.0,
            width: 0.001,
            height: 4.0,
        });

        let scene = scene_from_capture_config(params);
        let camera = &scene.sources[1];
        assert!((camera.transform.width - 0.05).abs() < 1e-9);
        assert!((camera.transform.height - 1.0).abs() < 1e-9);
    }

    #[test]
    fn custom_resize_reclamps_position_for_the_new_size() {
        let mut params = base_params();
        params.layout.camera_transform_mode = CameraTransformMode::Custom;
        params.layout.camera_transform = Some(CameraTransform {
            x: 0.9,
            y: 0.95,
            width: 0.4,
            height: 0.4,
        });

        let scene = scene_from_capture_config(params);
        let camera = &scene.sources[1];
        assert!((camera.transform.x - 0.6).abs() < 1e-9);
        assert!((camera.transform.y - 0.6).abs() < 1e-9);
    }

    #[test]
    fn custom_resize_preserves_zoom_crop() {
        // Zoom/pan derive a crop; a custom SIZE must not discard it (the crop
        // fields ride the same transform in every render path).
        let mut params = base_params();
        params.layout.camera_zoom = 150;
        params.layout.camera_offset_x = 20;
        params.layout.camera_transform_mode = CameraTransformMode::Custom;
        params.layout.camera_transform = Some(CameraTransform {
            x: 0.2,
            y: 0.2,
            width: 0.5,
            height: 0.4,
        });

        let scene = scene_from_capture_config(params);
        let camera = &scene.sources[1];
        assert!((camera.transform.width - 0.5).abs() < 1e-9);
        assert!(
            camera.transform.crop_left > 0.0 || camera.transform.crop_right > 0.0,
            "custom size must keep the zoom crop, got {:?}",
            camera.transform
        );
    }

    #[test]
    fn screen_only_scene_has_no_camera_source() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::ScreenOnly;

        let scene = scene_from_capture_config(params);

        assert!(
            scene
                .sources
                .iter()
                .all(|source| source.kind != SceneSourceKind::Camera)
        );
    }

    #[test]
    fn camera_only_scene_is_full_frame_camera() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::CameraOnly;

        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources.len(), 1);
        let camera = &scene.sources[0];
        assert_eq!(camera.kind, SceneSourceKind::Camera);
        assert!((camera.transform.width - 1.0).abs() < 1e-9);
        assert!((camera.transform.height - 1.0).abs() < 1e-9);
        assert!(camera.transform.x.abs() < 1e-9);
        assert!(camera.transform.y.abs() < 1e-9);
    }

    /// Plan 235 D9 a: a background never changes where the scene STORES the
    /// camera. The render paths move it onto the stage, and only while the
    /// background really draws, so the stage rule is asked of the scene.
    #[test]
    fn camera_only_scene_with_a_background_stages_the_camera_at_render() {
        use crate::scene_geometry::{
            BackgroundStage, background_stage_margin, scene_camera_uses_background_stage,
            scene_source_render_transform,
        };
        for preset in [LayoutPreset::CameraOnly, LayoutPreset::VerticalCameraOnly] {
            let mut params = base_params();
            params.layout.layout_preset = preset.clone();
            params.background = Some(test_background("/managed/background.webp"));
            let scene = scene_from_capture_config(params.clone());
            assert_eq!(scene.sources.len(), 1, "{preset:?}");
            let camera = &scene.sources[0];
            assert_eq!(camera.kind, SceneSourceKind::Camera);
            assert!(camera.transform.x.abs() < 1e-9, "{preset:?}");
            assert!((camera.transform.width - 1.0).abs() < 1e-9, "{preset:?}");
            assert!((camera.transform.height - 1.0).abs() < 1e-9, "{preset:?}");

            assert!(scene_camera_uses_background_stage(&scene, &params.layout));
            let margin = background_stage_margin(scene.background.as_ref());
            let drawn = scene_source_render_transform(
                &camera.transform,
                &camera.kind,
                BackgroundStage::for_scene(&scene, &params.layout, margin),
            );
            assert!((drawn.x - margin).abs() < 1e-9, "{preset:?}");
            assert!((drawn.y - margin).abs() < 1e-9, "{preset:?}");
            assert!((drawn.width - (1.0 - 2.0 * margin)).abs() < 1e-9);
            assert!((drawn.height - (1.0 - 2.0 * margin)).abs() < 1e-9);
            assert!(margin > 0.0, "the test background has a visible stage");

            // Key out background: the camera stays full frame over it.
            let mut keyed = params.layout.clone();
            keyed.camera_chroma_key_enabled = true;
            assert!(!scene_camera_uses_background_stage(&scene, &keyed));
            // Freeform boxes are the streamer's own.
            let mut freeform = params.clone();
            freeform.layout.arrangement_mode = crate::protocol::ArrangementMode::Freeform;
            let freeform_scene = scene_from_capture_config(freeform.clone());
            assert!(!scene_camera_uses_background_stage(
                &freeform_scene,
                &freeform.layout
            ));
        }
        // A camera over or beside a screen keeps its place.
        for preset in [
            LayoutPreset::ScreenCamera,
            LayoutPreset::SideBySide,
            LayoutPreset::VerticalCameraTop,
            LayoutPreset::VerticalScreenCamera,
            LayoutPreset::ScreenOnly,
        ] {
            let mut params = base_params();
            params.layout.layout_preset = preset.clone();
            params.background = Some(test_background("/managed/background.webp"));
            let scene = scene_from_capture_config(params.clone());
            assert!(
                !scene_camera_uses_background_stage(&scene, &params.layout),
                "{preset:?}"
            );
        }
    }

    #[test]
    fn side_by_side_scene_places_sources_in_regions() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::SideBySide;
        params.layout.side_by_side_split = SideBySideSplit::SeventyThirty;
        params.layout.side_by_side_camera_side = SideBySideCameraSide::Right;

        let scene = scene_from_capture_config(params);
        assert_eq!(scene.sources.len(), 2);
        let base = scene
            .sources
            .iter()
            .find(|source| source.kind != SceneSourceKind::Camera)
            .expect("base source");
        let camera = scene
            .sources
            .iter()
            .find(|source| source.kind == SceneSourceKind::Camera)
            .expect("camera source");

        // Screen left at 70% wide, camera right at 30% wide, full height.
        assert!(base.transform.x.abs() < 1e-9);
        assert!((base.transform.width - 0.7).abs() < 1e-9);
        assert!((camera.transform.x - 0.7).abs() < 1e-9);
        assert!((camera.transform.width - 0.3).abs() < 1e-9);
        assert!((camera.transform.height - 1.0).abs() < 1e-9);
    }

    #[test]
    fn side_by_side_camera_left_swaps_regions() {
        let mut params = base_params();
        params.layout.layout_preset = LayoutPreset::SideBySide;
        params.layout.side_by_side_split = SideBySideSplit::SixtyForty;
        params.layout.side_by_side_camera_side = SideBySideCameraSide::Left;

        let scene = scene_from_capture_config(params);
        let base = scene
            .sources
            .iter()
            .find(|source| source.kind != SceneSourceKind::Camera)
            .expect("base source");
        let camera = scene
            .sources
            .iter()
            .find(|source| source.kind == SceneSourceKind::Camera)
            .expect("camera source");

        // Camera left at 40% wide, screen right at 60% wide.
        assert!(camera.transform.x.abs() < 1e-9);
        assert!((camera.transform.width - 0.4).abs() < 1e-9);
        assert!((base.transform.x - 0.4).abs() < 1e-9);
        assert!((base.transform.width - 0.6).abs() < 1e-9);
    }

    #[test]
    fn reconstructs_hidden_visual_roles_before_first_scene_publication() {
        let mut wire = serde_json::to_value(base_params()).unwrap();
        wire["layout"]["sourceVisibility"] = serde_json::json!({"camera": false, "capture": true});
        let scene = scene_from_capture_config(serde_json::from_value(wire).unwrap());
        assert!(
            !scene
                .sources
                .iter()
                .find(|source| source.kind == SceneSourceKind::Camera)
                .unwrap()
                .visible
        );
        assert!(
            scene
                .sources
                .iter()
                .find(|source| source.id == "source:base")
                .unwrap()
                .visible
        );
    }

    #[test]
    fn reconstructs_capture_visibility_for_screen_window_and_test_pattern() {
        for kind in ["screen", "window", "test-pattern"] {
            for freeform in [false, true] {
                let mut params = base_params();
                params.layout.source_visibility = crate::protocol::SourceVisibility {
                    camera: true,
                    capture: false,
                };
                if freeform {
                    params.layout.arrangement_mode = ArrangementMode::Freeform;
                }
                if kind == "window" {
                    params.sources.screen_id = None;
                    params.sources.window_id = Some("window:screencapturekit:2".into());
                }
                if kind == "test-pattern" {
                    params.sources.screen_id = None;
                    params.sources.test_pattern = true;
                }
                let scene = scene_from_capture_config(params);
                assert!(
                    !scene
                        .sources
                        .iter()
                        .find(|source| source.kind != SceneSourceKind::Camera)
                        .unwrap()
                        .visible,
                    "{kind} freeform={freeform}"
                );
                assert!(
                    scene
                        .sources
                        .iter()
                        .find(|source| source.kind == SceneSourceKind::Camera)
                        .unwrap()
                        .visible
                );
            }
        }
    }

    #[test]
    fn visibility_wire_defaults_legacy_roles_and_rejects_unknown_or_non_boolean_values() {
        let legacy = serde_json::to_value(base_params()).unwrap();
        let mut omitted = legacy.clone();
        omitted["layout"]
            .as_object_mut()
            .unwrap()
            .remove("sourceVisibility");
        let decoded: SceneConfigParams = serde_json::from_value(omitted).unwrap();
        assert_eq!(
            decoded.layout.source_visibility,
            crate::protocol::SourceVisibility::default()
        );
        for visibility in [
            serde_json::json!(null),
            serde_json::json!({"camera": "false"}),
            serde_json::json!({"microphone": false}),
        ] {
            let mut wire = legacy.clone();
            wire["layout"]["sourceVisibility"] = visibility;
            assert!(serde_json::from_value::<SceneConfigParams>(wire).is_err());
        }
        let mut screen = scene_from_capture_config(base_params());
        screen
            .sources
            .retain(|source| source.kind != SceneSourceKind::Camera);
        screen.sources[0].visible = false;
        let merged = source_visibility_from_scene(
            &screen,
            crate::protocol::SourceVisibility {
                camera: false,
                capture: true,
            },
        );
        assert_eq!(
            merged,
            crate::protocol::SourceVisibility {
                camera: false,
                capture: false
            }
        );
    }

    #[test]
    fn builds_scene_from_capture_config_in_source_order() {
        let scene = scene_from_capture_config(base_params());

        assert_eq!(scene.sources.len(), 2);
        assert_eq!(scene.sources[0].kind, SceneSourceKind::Screen);
        assert_eq!(scene.sources[1].kind, SceneSourceKind::Camera);
        assert_eq!(scene.sources[0].transform.width, 1.0);
        assert!(scene.sources[1].transform.x > 0.6);
        assert!(scene.sources[1].transform.y > 0.6);
    }

    #[test]
    fn camera_zoom_crop_survives_every_preset_placement() {
        // Zoom/pan derive a crop in camera_source; the placement arms used to
        // overwrite the whole transform and silently discard it, making
        // Zoom / Pan X / Pan Y no-ops outside ScreenCamera.
        for preset in [
            LayoutPreset::CameraOnly,
            LayoutPreset::SideBySide,
            LayoutPreset::VerticalCameraOnly,
            LayoutPreset::VerticalSplit,
        ] {
            let mut params = base_params();
            params.layout.layout_preset = preset.clone();
            params.layout.camera_zoom = 150;
            params.layout.camera_offset_x = 20;
            let scene = scene_from_capture_config(params);
            let camera = scene
                .sources
                .iter()
                .find(|source| matches!(source.kind, SceneSourceKind::Camera))
                .unwrap_or_else(|| panic!("{preset:?} must place the camera"));
            assert!(
                camera.transform.crop_left > 0.0 || camera.transform.crop_right > 0.0,
                "{preset:?} must keep the zoom crop, got {:?}",
                camera.transform
            );
        }
    }

    #[test]
    fn scene_from_capture_config_preserves_background() {
        let mut params = base_params();
        params.background = Some(test_background("/managed/background.png"));

        let scene = scene_from_capture_config(params);

        assert_eq!(
            scene
                .background
                .as_ref()
                .map(|background| background.asset_id.as_str()),
            Some("asset-1")
        );
        assert_eq!(
            scene
                .background
                .as_ref()
                .map(|background| background.managed_asset_path.as_str()),
            Some("/managed/background.png")
        );
    }

    #[test]
    fn validate_scene_background_blocks_missing_and_unreadable_files() {
        let mut scene = scene_from_capture_config(base_params());

        scene.background = Some(test_background(""));
        assert!(
            validate_scene_background(&scene)
                .unwrap_err()
                .contains("has no managed asset path")
        );

        scene.background = Some(test_background("/tmp/videorc-missing-background.png"));
        assert!(
            validate_scene_background(&scene)
                .unwrap_err()
                .contains("file is missing")
        );

        let path = temp_png_path("invalid");
        std::fs::write(&path, b"not an image").unwrap();
        scene.background = Some(test_background(path.display().to_string()));
        assert!(
            validate_scene_background(&scene)
                .unwrap_err()
                .contains("could not be read")
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn validate_scene_background_accepts_decodable_images() {
        let path = temp_png_path("valid");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .save(&path)
            .unwrap();

        let mut scene = scene_from_capture_config(base_params());
        scene.background = Some(test_background(path.display().to_string()));

        assert_eq!(validate_scene_background(&scene), Ok(()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn validate_scene_background_accepts_bundled_webp() {
        // The exact asset class that shipped broken: the builtin background
        // library is .webp, and the image crate was built png-only — every
        // builtin background failed validation and killed the scene commit
        // ("Waiting for the app to commit its scene", 2026-07-01).
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/desktop/src/renderer/src/assets/backgrounds/light-mode.webp");
        assert!(
            path.is_file(),
            "bundled webp fixture missing: {}",
            path.display()
        );

        let mut scene = scene_from_capture_config(base_params());
        scene.background = Some(test_background(path.display().to_string()));

        assert_eq!(validate_scene_background(&scene), Ok(()));
    }

    #[test]
    fn real_screen_source_wins_over_stale_test_pattern_flag() {
        let mut params = base_params();
        params.sources.test_pattern = true;

        let scene = scene_from_capture_config(params);

        assert_eq!(scene.sources[0].kind, SceneSourceKind::Screen);
        assert_eq!(
            scene.sources[0].device_id.as_deref(),
            Some("screen:screencapturekit:1")
        );
    }

    #[test]
    fn camera_scene_transform_keeps_relative_size_across_output_resolutions() {
        let mut preview_params = base_params();
        preview_params.video = Some(crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Custom,
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 4000,
        });
        let mut recording_params = base_params();
        recording_params.video = Some(crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Custom,
            width: 2560,
            height: 1440,
            fps: 30,
            bitrate_kbps: 8000,
        });

        let preview_scene = scene_from_capture_config(preview_params);
        let recording_scene = scene_from_capture_config(recording_params);
        let preview_camera = &preview_scene.sources[1].transform;
        let recording_camera = &recording_scene.sources[1].transform;

        assert!((preview_camera.width - recording_camera.width).abs() < 0.0001);
        assert!((preview_camera.height - recording_camera.height).abs() < 0.0001);
        assert!((preview_camera.x - recording_camera.x).abs() < 0.0001);
        assert!((preview_camera.y - recording_camera.y).abs() < 0.0001);
    }

    #[test]
    fn camera_margin_below_snap_threshold_stays_visible() {
        let mut params = base_params();
        params.layout.camera_corner = CameraCorner::BottomRight;
        params.layout.camera_margin = 18;

        let scene = scene_from_capture_config(params);
        let camera = scene
            .sources
            .iter()
            .find(|source| source.kind == SceneSourceKind::Camera)
            .expect("camera source present");

        let right_margin = 1.0 - (camera.transform.x + camera.transform.width);
        let bottom_margin = 1.0 - (camera.transform.y + camera.transform.height);

        assert!((right_margin - (18.0 / 1280.0)).abs() < 0.0001);
        assert!((bottom_margin - (18.0 / 720.0)).abs() < 0.0001);
    }

    #[test]
    fn reset_transform_restores_source_default() {
        let mut scene = scene_from_capture_config(base_params());

        update_source_transform(
            &mut scene,
            SceneTransformUpdateParams {
                source_id: CAMERA_SOURCE_ID.to_string(),
                snap: SceneTransformSnap::Legacy,
                transform: SceneTransformPatch {
                    x: Some(0.1),
                    y: Some(0.2),
                    ..SceneTransformPatch::default()
                },
            },
        )
        .unwrap();
        reset_source_transform(
            &mut scene,
            SceneSourceParams {
                source_id: CAMERA_SOURCE_ID.to_string(),
            },
        )
        .unwrap();

        assert_eq!(
            scene.sources[1].transform,
            scene.sources[1].default_transform
        );
    }

    #[test]
    fn clamps_crop_pairs_without_rejecting_tiny_transforms() {
        let mut scene = scene_from_capture_config(base_params());

        update_source_transform(
            &mut scene,
            SceneTransformUpdateParams {
                source_id: CAMERA_SOURCE_ID.to_string(),
                snap: SceneTransformSnap::Legacy,
                transform: SceneTransformPatch {
                    width: Some(0.0),
                    height: Some(0.0),
                    crop_left: Some(0.8),
                    crop_right: Some(0.8),
                    ..SceneTransformPatch::default()
                },
            },
        )
        .unwrap();

        let transform = &scene.sources[1].transform;
        assert_eq!(transform.width, 0.0);
        assert_eq!(transform.height, 0.0);
        assert!(transform.crop_left + transform.crop_right <= 0.95);
    }

    #[test]
    fn transform_update_preserves_precision_only_when_requested() {
        for (snap, expected) in [
            (None, [0.0, 0.3]),
            (Some("legacy"), [0.0, 0.3]),
            (Some("none"), [0.012, 0.301]),
        ] {
            let mut scene = scene_from_capture_config(base_params());
            let mut wire = serde_json::json!({
                "sourceId": CAMERA_SOURCE_ID,
                "transform": { "x": 0.012, "y": 0.301, "width": 0.4, "height": 0.4 }
            });
            if let Some(value) = snap {
                wire["snap"] = serde_json::json!(value);
            }
            let committed =
                update_source_transform(&mut scene, serde_json::from_value(wire).unwrap()).unwrap();
            assert_eq!(committed, scene);
            assert_eq!(scene.sources[1].transform.x, expected[0]);
            assert_eq!(scene.sources[1].transform.y, expected[1]);
        }
    }

    /// Plan 215 E3 (D2): a box bigger than the canvas, placed so part of it
    /// hangs off, commits as typed and round-trips through a saved override.
    #[test]
    fn a_box_bigger_than_the_canvas_round_trips_unsquashed() {
        let mut scene = scene_from_capture_config(base_params());
        let committed = update_source_transform(
            &mut scene,
            SceneTransformUpdateParams {
                source_id: BASE_SOURCE_ID.to_string(),
                snap: SceneTransformSnap::None,
                transform: SceneTransformPatch {
                    x: Some(-0.25),
                    y: Some(-0.25),
                    width: Some(1.5),
                    height: Some(1.5),
                    crop_left: None,
                    crop_right: None,
                    crop_top: None,
                    crop_bottom: None,
                },
            },
        )
        .unwrap();
        let transform = &committed.sources[0].transform;
        assert_eq!(
            (transform.x, transform.y, transform.width, transform.height),
            (-0.25, -0.25, 1.5, 1.5)
        );
        // The 400% ceiling, centred: a quarter past every edge is fine.
        let mut params = base_params();
        params.layout.arrangement_mode = crate::protocol::ArrangementMode::Freeform;
        params.layout.source_transform_overrides.insert(
            BASE_SOURCE_ID.to_string(),
            crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                x: -1.5,
                y: -1.5,
                width: 4.0,
                height: 4.0,
            }),
        );
        let scene = scene_from_capture_config(params);
        let screen = &scene.sources[0].transform;
        assert_eq!(
            (screen.x, screen.y, screen.width, screen.height),
            (-1.5, -1.5, 4.0, 4.0)
        );
        let rect = scene_source_rect_pixels(screen, 1920, 1080).unwrap();
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (-2880, -1620, 7680, 4320)
        );
    }

    #[test]
    fn precision_transform_update_still_sanitizes_every_numeric_field() {
        let mut scene = scene_from_capture_config(base_params());
        update_source_transform(
            &mut scene,
            SceneTransformUpdateParams {
                source_id: CAMERA_SOURCE_ID.to_string(),
                snap: SceneTransformSnap::None,
                transform: SceneTransformPatch {
                    x: Some(f64::NAN),
                    y: Some(9.0),
                    width: Some(-1.0),
                    height: Some(9.0),
                    crop_left: Some(0.8),
                    crop_right: Some(0.8),
                    crop_top: Some(f64::INFINITY),
                    crop_bottom: Some(-1.0),
                },
            },
        )
        .unwrap();
        let transform = &scene.sources[1].transform;
        // The protocol's bounds (plan 215 E3, D2): positions in [-3, 4],
        // sizes up to 400%.
        assert_eq!(transform.x, 0.0);
        assert_eq!(transform.y, 4.0);
        assert_eq!(transform.width, 0.0);
        assert_eq!(transform.height, 4.0);
        assert!((transform.crop_left - 0.475).abs() < 1e-12);
        assert!((transform.crop_right - 0.475).abs() < 1e-12);
        assert_eq!(transform.crop_top, 0.0);
        assert_eq!(transform.crop_bottom, 0.0);
    }

    #[test]
    fn precision_commits_survive_saved_freeform_overrides_without_resnapping() {
        let mut config = base_params();
        config.layout.arrangement_mode = ArrangementMode::Freeform;
        config.layout.camera_zoom = 150;
        let mut scene = scene_from_capture_config(config.clone());
        // Exercise both source paths near each legacy snap magnet, including
        // values around the old threshold that used to jump on release.
        for x in [0.012, 0.0149, 0.0151, 0.301, 0.599] {
            for source_id in [BASE_SOURCE_ID, CAMERA_SOURCE_ID] {
                let committed = update_source_transform(
                    &mut scene,
                    SceneTransformUpdateParams {
                        source_id: source_id.to_string(),
                        snap: SceneTransformSnap::None,
                        transform: SceneTransformPatch {
                            x: Some(x),
                            y: Some(0.012),
                            width: Some(0.4),
                            height: Some(0.4),
                            ..SceneTransformPatch::default()
                        },
                    },
                )
                .unwrap();
                for source in &committed.sources {
                    let transform = &source.transform;
                    config.layout.source_transform_overrides.insert(
                        source.id.clone(),
                        crate::protocol::SourceTransformOverride::from_box(CameraTransform {
                            x: transform.x,
                            y: transform.y,
                            width: transform.width,
                            height: transform.height,
                        }),
                    );
                }
                let rebuilt = scene_from_capture_config(config.clone());
                for (accepted, restored) in committed.sources.iter().zip(&rebuilt.sources) {
                    assert_eq!(accepted.transform, restored.transform);
                }
                let edited = committed
                    .sources
                    .iter()
                    .find(|source| source.id == source_id)
                    .unwrap();
                assert_eq!(edited.transform.x, x);
                assert_eq!(edited.transform.y, 0.012);
            }
        }
    }

    #[test]
    fn snaps_near_edges_and_center() {
        let transform = snap_transform(SceneTransform {
            x: 0.012,
            y: 0.301,
            width: 0.4,
            height: 0.4,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        });

        assert_eq!(transform.x, 0.0);
        assert_eq!(transform.y, 0.3);
    }

    #[test]
    fn reorders_sources_exactly() {
        let mut scene = scene_from_capture_config(base_params());

        reorder_sources(
            &mut scene,
            SceneSourceOrderParams {
                source_ids: vec![CAMERA_SOURCE_ID.to_string(), BASE_SOURCE_ID.to_string()],
            },
        )
        .unwrap();

        assert_eq!(scene.sources[0].id, CAMERA_SOURCE_ID);
        assert_eq!(scene.sources[1].id, BASE_SOURCE_ID);
    }

    #[test]
    fn updates_source_visibility() {
        let mut scene = scene_from_capture_config(base_params());

        update_source_visibility(
            &mut scene,
            SceneSourceVisibilityParams {
                source_id: CAMERA_SOURCE_ID.to_string(),
                visible: false,
            },
        )
        .unwrap();

        assert!(!scene.sources[1].visible);
    }

    #[test]
    fn nudges_with_small_and_large_steps() {
        let mut params = base_params();
        params.layout.camera_corner = CameraCorner::TopLeft;
        let mut scene = scene_from_capture_config(params);
        let original_x = scene.sources[1].transform.x;

        nudge_source(&mut scene, CAMERA_SOURCE_ID, -1.0, 0.0, false).unwrap();
        assert!((scene.sources[1].transform.x - (original_x - 0.005)).abs() < 0.0001);

        nudge_source(&mut scene, CAMERA_SOURCE_ID, 1.0, 0.0, true).unwrap();
        assert!((scene.sources[1].transform.x - (original_x + 0.02)).abs() < 0.0001);
    }

    #[test]
    fn nudges_escape_the_snap_magnet() {
        // The snap threshold (0.015) is larger than the small nudge step
        // (0.005): with snapping applied, every arrow click from a snapped
        // edge moved and instantly snapped back — a permanent no-op the user
        // reported as "the arrows do nothing". Nudges skip the snap.
        let mut scene = scene_from_capture_config(base_params());
        let source_id = scene.sources[0].id.clone();
        scene.sources[0].transform = SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 0.5,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        };

        nudge_source(&mut scene, &source_id, 1.0, 0.0, false).unwrap();
        assert!((scene.sources[0].transform.x - 0.005).abs() < 0.0001);

        // Repeated clicks keep accumulating instead of re-snapping to 0.
        nudge_source(&mut scene, &source_id, 1.0, 0.0, false).unwrap();
        assert!((scene.sources[0].transform.x - 0.010).abs() < 0.0001);
    }

    #[test]
    fn derives_crop_from_zoom_and_pan() {
        let (left, right) = crop_for_zoom(150, 40);

        assert!(left > right);
        assert!(left + right > 0.3);
        assert!(left + right < 0.34);
    }
}
