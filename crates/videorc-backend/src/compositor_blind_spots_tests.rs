//! Blind spots (plan 283), proven two ways:
//!
//! - **Rendered** ([`Case::check`]): the claimed spots are painted red on the
//!   captured screen, and the real CPU compositor draws the scene without its
//!   camera and with it. What was red must be gone under the camera, and the
//!   camera must cover no screen that wasn't red. Nothing here shares the
//!   mapping's arithmetic, so a wrong inverse can't agree with itself.
//! - **Round trip**: each covered corner through Point's forward mapping lands
//!   on the camera's edge, across a far wider sweep than can be rendered.
use super::*;
use crate::compositor::*;
use crate::focus_zoom::{FocusZoomFrame, SourcePoint};
use crate::protocol::{
    ArrangementMode, CameraCorner, CameraFit, CameraShape, CameraSize, HorizontalScreenFraming,
    LayoutPreset, LayoutSettings, SceneConfigParams, ServerEvent, SourceSelection,
    VerticalScreenFraming, VideoPreset, VideoSettings,
};

const PRESETS: [LayoutPreset; 10] = [
    LayoutPreset::ScreenCamera,
    LayoutPreset::ScreenOnly,
    LayoutPreset::CameraOnly,
    LayoutPreset::SideBySide,
    LayoutPreset::VerticalCameraTop,
    LayoutPreset::VerticalCameraBottom,
    LayoutPreset::VerticalSplit,
    LayoutPreset::VerticalScreenCamera,
    LayoutPreset::VerticalScreenOnly,
    LayoutPreset::VerticalCameraOnly,
];
/// A 16:10 notebook, 16:9, 21:9 and a turned monitor, in captured pixels.
const SCREENS: [(u32, u32); 4] = [(1512, 982), (960, 540), (1720, 720), (540, 960)];

const RED: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [255, 0, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

fn canvas_of(preset: &LayoutPreset) -> (u32, u32) {
    if preset.is_vertical() {
        (540, 960)
    } else {
        (960, 540)
    }
}

/// One scene over one captured screen or window.
#[derive(Clone)]
struct Case {
    name: String,
    snapshot: CompositorSceneSnapshot,
    canvas: (u32, u32),
    frame: (u32, u32),
    camera: (u32, u32),
    background: bool,
    place: PointerRect,
    /// The pixel of the frame a window's top left corner is on.
    corner: (f64, f64),
}

impl Case {
    fn new(
        preset: LayoutPreset,
        frame: (u32, u32),
        layout: impl FnOnce(&mut LayoutSettings),
    ) -> Self {
        Self::of(preset, frame, None, layout)
    }

    /// A window of `window` points whose capture buffer is `frame`.
    fn window(frame: (u32, u32), window: (f64, f64)) -> Self {
        Self::of(LayoutPreset::ScreenCamera, frame, Some(window), |_| {})
    }

    fn of(
        preset: LayoutPreset,
        frame: (u32, u32),
        window: Option<(f64, f64)>,
        change: impl FnOnce(&mut LayoutSettings),
    ) -> Self {
        let canvas = canvas_of(&preset);
        let mut layout = crate::protocol::default_layout_settings();
        layout.layout_preset = preset.clone();
        layout.camera_shape = CameraShape::Rectangle;
        change(&mut layout);
        let sources = SourceSelection {
            screen_id: window.is_none().then(|| "screen:test:1".to_string()),
            window_id: window.map(|_| "window:test:1".to_string()),
            camera_id: Some("camera:test:1".to_string()),
            microphone_id: None,
            test_pattern: false,
        };
        let scene = crate::scene::scene_from_capture_config(SceneConfigParams {
            transition_ms: None,
            sources: sources.clone(),
            layout: layout.clone(),
            video: Some(VideoSettings {
                preset: VideoPreset::Custom,
                width: canvas.0,
                height: canvas.1,
                fps: 30,
                bitrate_kbps: 6000,
            }),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        });
        // A Retina display left of and below the main one: nothing here may
        // lean on a zero origin or on one unit being one pixel.
        let (width, height) =
            window.unwrap_or((f64::from(frame.0) / 2.0, f64::from(frame.1) / 2.0));
        Self {
            name: format!("{preset:?} over {frame:?}, window {window:?}"),
            snapshot: CompositorSceneSnapshot {
                synthetic_hard_content: false,
                selected_sources: Some(sources),
                revision: 1,
                scene: Some(scene),
                layout,
                active_screen: None,
            },
            canvas,
            frame,
            camera: (640, 360),
            background: false,
            place: PointerRect {
                x: -731.0,
                y: 212.0,
                width,
                height,
            },
            corner: (0.0, 0.0),
        }
    }

    fn is_window(&self) -> bool {
        self.snapshot.scene.as_ref().unwrap().sources[0].kind == SceneSourceKind::Window
    }

    /// Frame pixels per point of the window, which the capture scales into
    /// what its corner leaves of the frame, whole.
    fn window_scale(&self) -> f64 {
        let (width, height) = (f64::from(self.frame.0), f64::from(self.frame.1));
        ((width - self.corner.0) / self.place.width)
            .min((height - self.corner.1) / self.place.height)
    }

    /// What the capture reports with the frame: a window's place, as
    /// ScreenCaptureKit does.
    fn content(&self) -> Option<ContentPlace> {
        let scale = self.window_scale();
        let (x, y) = self.corner;
        let size = (self.place.width * scale, self.place.height * scale);
        self.is_window().then(|| {
            ContentPlace::reported((x, y, size.0, size.1), 1.0, self.frame).expect("a place")
        })
    }

    fn named(mut self, name: &str) -> Self {
        self.name = format!("{name}: {}", self.name);
        self
    }

    fn sources(&mut self) -> &mut Vec<SceneSource> {
        &mut self.snapshot.scene.as_mut().unwrap().sources
    }

    fn camera_source(&mut self) -> &mut SceneSource {
        self.sources()
            .iter_mut()
            .find(|source| source.kind == SceneSourceKind::Camera)
            .expect("a camera")
    }

    fn at(mut self, x: f64, y: f64, width: f64, height: f64) -> Self {
        let transform = &mut self.camera_source().transform;
        (transform.x, transform.y) = (x, y);
        (transform.width, transform.height) = (width, height);
        self
    }

    fn zoomed(mut self, level: f64, x: f64, y: f64) -> Self {
        crate::focus_zoom::apply_to_scene(
            self.snapshot.scene.as_mut().unwrap(),
            FocusZoomFrame {
                level,
                centre: SourcePoint { x, y },
            },
        );
        self
    }

    fn cropped(mut self, left: f64, top: f64, right: f64, bottom: f64) -> Self {
        let screen = &mut self.sources()[0];
        assert_ne!(screen.kind, SceneSourceKind::Camera);
        screen.transform.crop_left = left;
        screen.transform.crop_top = top;
        screen.transform.crop_right = right;
        screen.transform.crop_bottom = bottom;
        self
    }

    fn on_background(mut self) -> Self {
        self.snapshot.scene.as_mut().unwrap().background = Some(EffectiveSceneBackground {
            asset_id: "blind-spots-test".into(),
            managed_asset_path: "/managed/blind-spots-test.webp".into(),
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
        self.background = true;
        self
    }

    fn drawn(&self) -> DrawnScene<'_> {
        DrawnScene {
            snapshot: &self.snapshot,
            canvas: self.canvas,
            screen: Some(self.frame),
            content: self.content(),
            camera: Some(self.camera),
            background_drawn: self.background,
        }
    }

    fn spots(&self) -> Vec<BlindSpot> {
        blind_spots(&self.drawn(), self.place)
    }

    /// Where a pixel of the captured frame is on the desktop, by the capture's
    /// own rule written out: a display fills its frame, a window is scaled
    /// into it whole, from its corner on.
    fn desktop_of(&self, x: f64, y: f64) -> (f64, f64) {
        let (frame_width, frame_height) = (f64::from(self.frame.0), f64::from(self.frame.1));
        let place = self.place;
        if self.is_window() {
            let scale = self.window_scale();
            (
                place.x + (x - self.corner.0) / scale,
                place.y + (y - self.corner.1) / scale,
            )
        } else {
            (
                place.x + x * place.width / frame_width,
                place.y + y * place.height / frame_height,
            )
        }
    }

    /// The captured screen: blue, and red where a spot is claimed. The bars
    /// beside a resized window are black: no window is there to cover.
    fn painted(&self, spots: &[BlindSpot]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.frame.0 as usize * self.frame.1 as usize * 4);
        for y in 0..self.frame.1 {
            for x in 0..self.frame.0 {
                let at = self.desktop_of(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let place = self.place;
                let on_it = (place.x..place.x + place.width).contains(&at.0)
                    && (place.y..place.y + place.height).contains(&at.1);
                let red = spots.iter().any(|spot| holds(spot, at));
                bytes.extend_from_slice(match (on_it, red) {
                    (_, true) => &RED,
                    (true, false) => &BLUE,
                    (false, false) => &BLACK,
                });
            }
        }
        bytes
    }

    fn render(&self, screen: &[u8], camera_on: bool) -> Vec<(u8, u8, u8)> {
        let mut snapshot = self.snapshot.clone();
        if !camera_on {
            for source in &mut snapshot.scene.as_mut().unwrap().sources {
                source.visible &= source.kind != SceneSourceKind::Camera;
            }
        }
        let screen = pinned(self.frame, screen.to_vec(), PreviewScreenPixelFormat::Bgra8);
        let camera = pinned(
            self.camera,
            GREEN.repeat((self.camera.0 * self.camera.1) as usize),
            PreviewCameraPixelFormat::Bgra8,
        );
        let grey = CompositorImageSource {
            image_path: "/managed/blind-spots-test.webp".into(),
            file_revision: Some("test".into()),
            width: Some(1),
            height: Some(1),
            rgba: Some(Arc::new(vec![128, 128, 128, 255])),
            bgra: Some(Arc::new(vec![128, 128, 128, 255])),
            content_revision: 1,
            state: "live".into(),
            message: None,
        };
        let (width, height) = self.canvas;
        let mut yuv = vec![0; raw_yuv420p_len(width, height)];
        render_compositor_yuv420p_frame(
            CompositorRenderInputs {
                sequence: 1,
                width,
                height,
                snapshot: Some(&snapshot),
                active_image_source: None,
                background_image_source: self.background.then_some(&grey),
                camera_frame: Some(&camera),
                screen_frame: Some(&screen),
                caption_overlay: None,
                highlight_overlay: None,
                chat_overlay: None,
                buddy_overlay: None,
                buddy_leg: None,
                banners: &[],
                live_background: None,
                shared_live_frame: None,
                shared_live_output: None,
            },
            &mut yuv,
        );
        let (width, height) = (width as usize, height as usize);
        let luma = width * height;
        (0..luma)
            .map(|pixel| {
                let chroma = (pixel / width / 2) * (width / 2) + (pixel % width) / 2;
                let (b, g, r) = crate::color::ycbcr_bt709_video_to_bgr(
                    yuv[pixel],
                    yuv[luma + chroma],
                    yuv[luma + luma / 4 + chroma],
                );
                (r, g, b)
            })
            .collect()
    }

    /// The rendered proof for `spots`.
    fn check_spots(&self, spots: &[BlindSpot]) -> Result<(), String> {
        let red = |(r, g, b): (u8, u8, u8)| r > 140 && g < 110 && b < 110;
        let green = |(r, g, b): (u8, u8, u8)| g > 140 && r < 110 && b < 110;
        let blue = |(r, g, b): (u8, u8, u8)| b > 140 && r < 110 && g < 110;
        let screen = self.painted(spots);
        let without = self.render(&screen, false);
        let with = self.render(&screen, true);
        if !spots.is_empty() && !without.iter().any(|pixel| red(*pixel)) {
            return Err(format!("{}: the spot is nowhere in the picture", self.name));
        }
        let still_seen: Vec<bool> = with.iter().map(|pixel| red(*pixel)).collect();
        if self.has_block(&still_seen) {
            return Err(format!("{}: viewers see part of a spot", self.name));
        }
        let missed: Vec<bool> = with
            .iter()
            .zip(&without)
            .map(|(with, without)| green(*with) && blue(*without))
            .collect();
        if self.has_block(&missed) {
            return Err(format!(
                "{}: the camera covers screen no spot claims",
                self.name
            ));
        }
        Ok(())
    }

    /// Two canvas pixels are rounding and chroma; a 3 by 3 block is wrong.
    fn has_block(&self, wrong: &[bool]) -> bool {
        let (width, height) = (self.canvas.0 as usize, self.canvas.1 as usize);
        (0..height - 2).any(|y| {
            (0..width - 2)
                .any(|x| (0..3).all(|dy| (0..3).all(|dx| wrong[(y + dy) * width + x + dx])))
        })
    }

    fn check(&self) -> Vec<BlindSpot> {
        let spots = self.spots();
        if let Err(error) = self.check_spots(&spots) {
            panic!("{error}\n{spots:?}");
        }
        spots
    }
}

fn holds(spot: &BlindSpot, (x, y): (f64, f64)) -> bool {
    let inside = |rect: BlindSpotRect| {
        x >= rect.x && y >= rect.y && x < rect.x + rect.width && y < rect.y + rect.height
    };
    let frame = spot.frame;
    let (dx, dy) = (
        (x - frame.x - frame.width / 2.0).abs(),
        (y - frame.y - frame.height / 2.0).abs(),
    );
    inside(spot.covered)
        && inside(frame)
        && match spot.shape {
            BlindSpotShape::Rectangle => true,
            BlindSpotShape::Circle => dx.hypot(dy) <= frame.width.min(frame.height) / 2.0,
            BlindSpotShape::Rounded { radius } => {
                let over_x = (dx - (frame.width / 2.0 - radius)).max(0.0);
                let over_y = (dy - (frame.height / 2.0 - radius)).max(0.0);
                over_x.hypot(over_y) <= radius
            }
        }
}

fn pinned<P>(size: (u32, u32), bytes: Vec<u8>, pixel_format: P) -> FrameHandle<P> {
    FrameHandle::pin_for_test(stored(size, bytes, pixel_format))
}

fn stored<P>(
    size: (u32, u32),
    bytes: Vec<u8>,
    pixel_format: P,
) -> crate::frame_store::StoredFrame<P, ()> {
    crate::frame_store::StoredFrame {
        storage: crate::frame_store::FrameStorage::untracked(),
        sequence: 1,
        width: size.0,
        height: size.1,
        pixel_format,
        metadata: (),
        bytes,
        source_iosurface: None,
        source_pixel_buffer: None,
        source_d3d11_texture: None,
        recycle_pool: None,
        // Far ahead: a slow debug render must not make the camera stale.
        captured_at: Instant::now() + Duration::from_secs(600),
    }
}

fn screen_framings(layout: &mut LayoutSettings, fill: bool) {
    layout.horizontal_screen_framing = if fill {
        HorizontalScreenFraming::Fill
    } else {
        HorizontalScreenFraming::Fit
    };
    layout.vertical_screen_framing = if fill {
        VerticalScreenFraming::Fill
    } else {
        VerticalScreenFraming::Fit
    };
}

fn near(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual} is not {expected}"
    );
}

#[test]
fn every_layout_covers_exactly_what_its_camera_draws_over() {
    for preset in PRESETS {
        for frame in SCREENS {
            for fill in [false, true] {
                let case = Case::new(preset.clone(), frame, |layout| {
                    screen_framings(layout, fill);
                })
                .named(if fill { "fill" } else { "fit" });
                let spots = case.check();
                let over = matches!(
                    preset,
                    LayoutPreset::ScreenCamera | LayoutPreset::VerticalScreenCamera
                );
                if !over {
                    assert!(spots.is_empty(), "{}: {spots:?}", case.name);
                } else if fill || frame == case.canvas {
                    // Filled, or of the canvas's own shape, the screen is under
                    // every corner. Fitted into another shape it can miss the
                    // camera: a wide screen is a strip across a tall picture.
                    assert_eq!(spots.len(), 1, "{}", case.name);
                }
            }
        }
    }
}

#[test]
fn every_corner_size_and_shape_is_exact() {
    for corner in [
        CameraCorner::TopLeft,
        CameraCorner::TopRight,
        CameraCorner::BottomLeft,
        CameraCorner::BottomRight,
    ] {
        for (size, shape) in [
            (CameraSize::Small, CameraShape::Circle),
            (CameraSize::Medium, CameraShape::Rounded),
            (CameraSize::Large, CameraShape::Rectangle),
        ] {
            let case = Case::new(LayoutPreset::ScreenCamera, (1512, 982), |layout| {
                screen_framings(layout, true);
                layout.camera_corner = corner.clone();
                layout.camera_size = size;
                layout.camera_shape = shape.clone();
                layout.camera_corner_radius_pct = 30;
            });
            let spots = case.check();
            assert_eq!(spots.len(), 1);
            assert_eq!(
                std::mem::discriminant(&spots[0].shape),
                std::mem::discriminant(&match shape {
                    CameraShape::Circle => BlindSpotShape::Circle,
                    CameraShape::Rectangle => BlindSpotShape::Rectangle,
                    CameraShape::Rounded => BlindSpotShape::Rounded { radius: 0.0 },
                })
            );
        }
    }
}

#[test]
fn crop_zoom_background_and_freeform_are_exact() {
    let full = |fill: bool| {
        Case::new(LayoutPreset::ScreenCamera, (1512, 982), |layout| {
            screen_framings(layout, fill);
        })
    };
    for case in [
        full(false).cropped(0.1, 0.25, 0.3, 0.05).named("crop, fit"),
        full(true).cropped(0.1, 0.25, 0.3, 0.05).named("crop, fill"),
        full(false).zoomed(2.0, 0.5, 0.5).named("zoom, middle"),
        full(true).zoomed(2.0, 1.0, 1.0).named("zoom, corner"),
        full(true)
            .cropped(0.2, 0.0, 0.1, 0.3)
            .zoomed(3.0, 0.3, 0.4)
            .named("zoom inside a crop"),
        full(false).on_background().named("background, fit"),
        full(true).on_background().named("background, fill"),
        full(true)
            .on_background()
            .zoomed(1.5, 0.2, 0.9)
            .named("background and zoom"),
        full(false).at(0.3, 0.2, 0.25, 0.3).named("freeform"),
        full(true)
            .at(0.85, 0.8, 0.3, 0.4)
            .named("hangs off the canvas"),
        full(true)
            .at(-0.1, -0.15, 0.3, 0.4)
            .named("hangs off the other corner"),
        full(false)
            .at(-0.02, 0.4, 0.2, 0.3)
            .named("half on a side bar"),
    ] {
        assert_eq!(case.check().len(), 1, "{}", case.name);
    }
    // Wholly on Fit's side bar: over the picture's edge, over no screen.
    let on_the_bar = Case::new(LayoutPreset::ScreenCamera, (540, 960), |layout| {
        screen_framings(layout, false);
    })
    .at(0.02, 0.4, 0.2, 0.3);
    assert!(on_the_bar.check().is_empty());
}

#[test]
fn a_camera_shown_whole_and_hidden_edges_are_exact() {
    let mut whole = Case::new(LayoutPreset::ScreenCamera, (960, 540), |layout| {
        layout.camera_fit = CameraFit::Fit;
        layout.camera_zoom = 100;
    })
    .at(0.4, 0.3, 0.5, 0.3);
    // A 4:3 camera in a wide box: only the picture covers, not the box.
    whole.camera = (400, 300);
    let spot = whole.check()[0];
    near(spot.covered.width / 480.0, 0.225, 0.01, "4:3 in the box");

    for mirror in [false, true] {
        let trimmed = Case::new(LayoutPreset::ScreenCamera, (960, 540), |layout| {
            layout.camera_chroma_key_enabled = true;
            // The test camera is green: key another colour, trim the edges.
            layout.camera_chroma_key_color = "#ff00ff".into();
            layout.camera_chroma_key_edges.left_pct = 25;
            layout.camera_chroma_key_edges.top_pct = 10;
            layout.camera_mirror = mirror;
        })
        .at(0.3, 0.3, 0.4, 0.4);
        let spot = trimmed.check()[0];
        assert!(
            spot.covered.x > spot.frame.x + 0.2 * spot.frame.width,
            "the left edge as the streamer sees it, mirror {mirror}: {spot:?}"
        );
    }
}

#[test]
fn a_resized_window_leaves_its_bars_out() {
    for window in [(700.0, 500.0), (900.0, 400.0), (400.0, 500.0)] {
        Case::window((1400, 1000), window).check();
        assert_eq!(
            Case::window((1400, 1000), window)
                .at(0.4, 0.35, 0.3, 0.4)
                .check()
                .len(),
            1
        );
    }
    // On the empty part beside a narrow window: over no part of it.
    let beside = Case::window((1400, 1000), (200.0, 500.0)).at(0.6, 0.3, 0.1, 0.2);
    assert!(beside.check().is_empty(), "{:?}", beside.spots());
    // A capture that puts the window elsewhere in the frame is followed.
    let mut elsewhere = Case::window((1400, 1000), (900.0, 400.0)).at(0.4, 0.35, 0.3, 0.4);
    elsewhere.corner = (120.0, 300.0);
    assert_eq!(elsewhere.check().len(), 1);
}

/// The windows measured on a Mac ([`crate::focus_zoom_pointer`]'s tests hold
/// the reports): one capture of a window of 960 x 624 points, resized while it
/// ran. The camera is in the bottom right corner, where it covered a thin
/// strip of the wide window and nothing of the narrow one.
#[test]
fn a_window_resized_on_a_mac_is_outlined_where_it_is() {
    let bottom_right = |window| Case::window((1662, 1080), window).at(0.7, 0.62, 0.27, 0.34);
    assert_eq!(bottom_right((960.0, 624.0)).check().len(), 1);
    let wide = bottom_right((900.0, 400.0)).check();
    assert_eq!(wide.len(), 1);
    // Only the window's lowest part is under it.
    let covered = wide[0].covered;
    near(
        covered.y + covered.height,
        212.0 + 400.0,
        0.5,
        "its lower edge",
    );
    assert!(covered.height < 100.0, "{covered:?}");
    assert!(bottom_right((500.0, 600.0)).check().is_empty());
}

#[test]
fn a_window_nobody_placed_has_no_spots() {
    let case = Case::window((1662, 1080), (900.0, 400.0)).at(0.4, 0.2, 0.3, 0.3);
    assert_eq!(case.spots().len(), 1);
    let unplaced = DrawnScene {
        content: None,
        ..case.drawn()
    };
    assert!(blind_spots(&unplaced, case.place).is_empty());
    // A display needs no report: its picture is made in its own shape.
    let display = Case::new(LayoutPreset::ScreenCamera, (1920, 1080), |_| {});
    assert_eq!(display.content(), None);
    assert_eq!(display.spots().len(), 1);
}

#[test]
fn a_place_can_be_checked_by_hand() {
    // A 1920x1080 display, one point per pixel, on a canvas of its aspect: a
    // box at 10 % and 20 %, 30 % by 40 % big, is there on the display too.
    let mut case =
        Case::new(LayoutPreset::ScreenCamera, (1920, 1080), |_| {}).at(0.1, 0.2, 0.3, 0.4);
    case.place = PointerRect {
        x: -1920.0,
        y: 100.0,
        width: 1920.0,
        height: 1080.0,
    };
    let by_hand = |spot: BlindSpot, x: f64, y: f64, width: f64, height: f64| {
        near(spot.covered.x, x, 1.0, "x");
        near(spot.covered.y, y, 1.0, "y");
        near(spot.covered.width, width, 1.0, "width");
        near(spot.covered.height, height, 1.0, "height");
    };
    by_hand(case.spots()[0], -1728.0, 316.0, 576.0, 432.0);
    // Zoomed 2x on the middle, viewers see its middle half: half as big, and
    // half as far from the middle.
    by_hand(
        case.zoomed(2.0, 0.5, 0.5).spots()[0],
        -1344.0,
        478.0,
        288.0,
        216.0,
    );
}

#[test]
fn only_a_visible_camera_drawn_after_the_screen_counts() {
    let case = Case::new(LayoutPreset::ScreenCamera, (960, 540), |_| {}).at(0.1, 0.1, 0.3, 0.3);
    // Plan 279: every camera over the screen has its own.
    let mut two = case.clone().named("two cameras");
    let mut second = two.camera_source().clone();
    second.id = "source:camera-2".into();
    second.transform.x = 0.6;
    second.transform.y = 0.55;
    two.sources().push(second);
    assert_eq!(two.check().len(), 2);
    let mut behind = case.clone().named("camera behind the screen");
    behind.sources().reverse();
    // The rendered check's fixtures name source 0 the screen, so only the math.
    assert!(behind.spots().is_empty());
    let mut hidden = case.clone().named("camera hidden");
    hidden.camera_source().visible = false;
    assert!(hidden.check().is_empty());
    let mut none = case.named("no device");
    none.camera_source().device_id = None;
    assert!(none.check().is_empty());
}

#[test]
fn the_rendered_check_catches_a_wrong_spot() {
    let case = Case::new(LayoutPreset::ScreenCamera, (1512, 982), |layout| {
        screen_framings(layout, false);
        layout.camera_shape = CameraShape::Circle;
    })
    .at(0.3, 0.2, 0.3, 0.5);
    let right = case.check()[0];
    let wrong = |change: &dyn Fn(&mut BlindSpot)| {
        let mut spot = right;
        change(&mut spot);
        case.check_spots(&[spot])
    };
    let moved = |dx: f64, dy: f64| {
        move |spot: &mut BlindSpot| {
            for rect in [&mut spot.frame, &mut spot.covered] {
                rect.x += dx;
                rect.y += dy;
            }
        }
    };
    assert!(wrong(&|_| {}).is_ok());
    assert!(wrong(&moved(6.0, 0.0)).is_err(), "moved right");
    assert!(wrong(&moved(0.0, -6.0)).is_err(), "moved up");
    assert!(
        wrong(&|spot| spot.shape = BlindSpotShape::Rectangle).is_err(),
        "the wrong shape"
    );
    assert!(case.check_spots(&[]).is_err(), "nothing claimed");
}

/// The wide sweep: covered corners forward through Point's own mapping.
#[test]
fn covered_corners_round_trip_through_points_mapping() {
    let mut compared = 0;
    for preset in PRESETS {
        for frame in SCREENS {
            for fill in [false, true] {
                for background in [false, true] {
                    for (level, x, y) in [(1.0, 0.5, 0.5), (1.5, 0.1, 0.9), (4.0, 0.8, 0.3)] {
                        for crop in [(0.0, 0.0, 0.0, 0.0), (0.15, 0.05, 0.25, 0.35)] {
                            for at in [(0.62, 0.55), (0.0, 0.0), (0.8, -0.1)] {
                                let mut case = Case::new(preset.clone(), frame, |layout| {
                                    screen_framings(layout, fill);
                                    layout.arrangement_mode = ArrangementMode::Preset;
                                });
                                let kinds = case.sources().iter().map(|s| s.kind.clone());
                                if !kinds.collect::<Vec<_>>().contains(&SceneSourceKind::Screen) {
                                    assert!(case.spots().is_empty());
                                    continue;
                                }
                                case = case.cropped(crop.0, crop.1, crop.2, crop.3);
                                if case.sources().len() > 1 {
                                    case = case.at(at.0, at.1, 0.3, 0.35);
                                }
                                if background {
                                    case = case.on_background();
                                }
                                compared += round_trip(&case.zoomed(level, x, y));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(compared > 500, "only {compared} spots were compared");
}

fn round_trip(case: &Case) -> usize {
    let drawn = case.drawn();
    let shown = base_source_placement(
        &case.snapshot,
        case.canvas,
        Some(case.frame),
        case.background,
    )
    .unwrap();
    let shown = Edges::of(shown.fit.rect());
    let cameras = case.snapshot.scene.as_ref().unwrap().sources[1..]
        .iter()
        .filter_map(|source| camera_box(&drawn, source)?.drawn.cut(shown));
    let spots = case.spots();
    for (spot, expected) in spots.iter().zip(cameras) {
        let corner = |x: f64, y: f64| {
            let (x, y, visible) = point_canvas_mapping(
                &case.snapshot,
                case.canvas,
                Some(case.frame),
                case.background,
                SourcePoint {
                    x: (x - case.place.x) / case.place.width,
                    y: (y - case.place.y) / case.place.height,
                },
            )
            .unwrap();
            assert!(visible, "{}: a covered corner viewers can't see", case.name);
            (x, y)
        };
        // A corner on the canvas's very edge maps back to it within a few
        // trillionths of a pixel, on either side: ask just inside it.
        let inside = 1e-6;
        let covered = BlindSpotRect {
            x: spot.covered.x + inside,
            y: spot.covered.y + inside,
            width: spot.covered.width - 2.0 * inside,
            height: spot.covered.height - 2.0 * inside,
        };
        let (left, top) = corner(covered.x, covered.y);
        let (right, bottom) = corner(covered.x + covered.width, covered.y + covered.height);
        near(left, expected.left, 1.0, &case.name);
        near(top, expected.top, 1.0, &case.name);
        near(right, expected.right, 1.0, &case.name);
        near(bottom, expected.bottom, 1.0, &case.name);
    }
    spots.len()
}

/// Screens are never mirrored today; the placement still runs both ways.
#[test]
fn a_mirrored_placement_is_its_own_inverse() {
    let case = Case::new(LayoutPreset::ScreenCamera, (1512, 982), |_| {}).zoomed(2.0, 0.3, 0.7);
    let mut placement =
        base_source_placement(&case.snapshot, case.canvas, Some(case.frame), false).unwrap();
    for mirror_x in [false, true] {
        placement.mirror_x = mirror_x;
        for (x, y) in [(100.0, 50.0), (480.0, 270.0), (900.5, 533.25)] {
            let (u, v) = placement.to_source(x, y);
            let (back_x, back_y) = placement.to_canvas(u * 1512.0, v * 982.0);
            near(back_x, x, 1e-6, "x");
            near(back_y, y, 1e-6, "y");
        }
    }
}

fn tick_of(case: &Case, paused: bool) -> BlindSpotsStatus {
    let tick = Tick {
        snapshot: Some(&case.snapshot),
        canvas: case.canvas,
        screen: Some(case.frame),
        content: case.content(),
        camera: Some(case.camera),
        background_drawn: false,
        paused,
    };
    status_for_tick(&tick, paused, |_| Some(case.place))
}

#[test]
fn a_paused_picture_or_a_place_unknown_has_no_spots() {
    let case = Case::new(LayoutPreset::ScreenCamera, (960, 540), |_| {});
    let on = tick_of(&case, false);
    assert_eq!(on.source_id.as_deref(), Some("screen:test:1"));
    assert_eq!(on.spots.len(), 1);
    assert!(tick_of(&case, true).spots.is_empty());
    let tick = |screen| Tick {
        snapshot: Some(&case.snapshot),
        canvas: case.canvas,
        screen,
        content: None,
        camera: None,
        background_drawn: false,
        paused: false,
    };
    // A window minimized or gone, and a screen with no picture yet.
    let nowhere = status_for_tick(&tick(Some(case.frame)), false, |_| None);
    assert!(nowhere.spots.is_empty());
    let no_picture = status_for_tick(&tick(None), false, |_| Some(case.place));
    assert!(no_picture.spots.is_empty());
    // A camera with no frame still covers: viewers see its empty box.
    let no_camera = status_for_tick(&tick(Some(case.frame)), false, |_| Some(case.place));
    assert_eq!(no_camera.spots.len(), 1);
}

fn said(
    control: &BlindSpotsControl,
    status: BlindSpotsStatus,
    now: Instant,
) -> Option<BlindSpotsStatus> {
    let mut heard = None;
    control.say(status, now, |status| heard = Some(status));
    heard
}

#[test]
fn clients_hear_changes_only_and_the_last_place_always() {
    let control = BlindSpotsControl::default();
    let case = Case::new(LayoutPreset::ScreenCamera, (960, 540), |_| {});
    let at = |x: f64| tick_of(&case.clone().at(x, 0.2, 0.3, 0.3), false);
    let start = Instant::now();
    let ms = |ms| start + Duration::from_millis(ms);
    assert_eq!(said(&control, at(0.1), start), None, "off says nothing");
    assert!(control.set(true).0.spots.is_empty());
    assert!(said(&control, at(0.1), start).is_some());
    assert!(
        said(&control, at(0.1), ms(500)).is_none(),
        "nothing changed"
    );
    assert!(said(&control, at(0.2), ms(600)).is_some());
    assert!(said(&control, at(0.3), ms(616)).is_none(), "too soon");
    assert_eq!(
        said(&control, at(0.3), ms(650)),
        Some(at(0.3)),
        "the last place still goes out"
    );
    // Going is never held back.
    assert!(said(&control, tick_of(&case, true), ms(651)).is_some());
    assert!(said(&control, at(0.3), ms(652)).is_some());
    // On while on keeps what it knows; off and on starts again.
    assert_eq!(control.set(true).0.spots.len(), 1);
    assert!(control.set(false).0.spots.is_empty());
    assert_eq!(said(&control, at(0.4), ms(900)), None);
    control.set(true);
    assert!(
        said(&control, tick_of(&case, true), ms(901)).is_some(),
        "an empty answer is an answer"
    );
}

fn state_with_events() -> (AppState, tokio::sync::broadcast::Receiver<ServerEvent>) {
    let (sender, _) = tokio::sync::broadcast::channel(16);
    let state = AppState::new(
        "test-token".to_string(),
        1234,
        sender,
        crate::storage::Database::open_in_memory_for_tests(),
    );
    let events = state.events.subscribe();
    (state, events)
}

/// The Preview's capture may leave the outline out while FFmpeg's own grab of
/// the same screen can't. It may be lit when that grab wants to start.
#[tokio::test(start_paused = true)]
async fn a_session_that_grabs_the_display_waits_until_the_outline_is_dark() {
    let (state, mut events) = state_with_events();
    let control = &state.blind_spots;
    let case = Case::new(LayoutPreset::ScreenCamera, (960, 540), |_| {});
    let spots = || tick_of(&case, false);
    control.set(true);
    assert!(said(control, spots(), Instant::now()).is_some(), "lit");

    let start = tokio::spawn({
        let state = state.clone();
        async move { hold_for_display_grab(&state).await }
    });
    let told = events.recv().await.expect("told before FFmpeg starts");
    assert_eq!(told.event, CHANGED_EVENT);
    assert_eq!(told.payload["spots"], serde_json::json!([]));
    let hold = told.payload["hold"].as_u64().expect("a hold") as u32;
    // A tick that began before the hold can't light it again.
    assert_eq!(said(control, spots(), Instant::now()), None);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!start.is_finished(), "FFmpeg waits for the app");
    control.cleared(hold.wrapping_sub(1));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!start.is_finished(), "an older answer is no answer");
    control.cleared(hold);
    let grab = start.await.expect("joined").expect("it starts");

    // Asked again meanwhile, on or off and on, the answer names the hold.
    assert_eq!(control.set(true).0.hold, Some(hold));
    control.set(false);
    let (again, _) = control.set(true);
    assert!(again.spots.is_empty() && again.hold == Some(hold));
    // A second one (a restart) that ends first must not end the first.
    drop(control.grab());
    assert_eq!(control.set(true).0.hold, Some(hold));
    drop(grab);
    let back = said(control, spots(), Instant::now()).expect("it comes back");
    assert!(back.hold.is_none() && back.spots.len() == 1);
}

/// Turned on in the very moment a session starts: either the session waits, or
/// whoever turned it on heard of the hold before anything could light.
#[test]
fn whether_a_start_waits_is_decided_with_the_hold() {
    let control = Arc::new(BlindSpotsControl::default());
    let (first, wait_for) = control.grab();
    assert_eq!(wait_for, None, "off, there is nothing to wait for");
    let (status, _) = control.set(true);
    assert!(status.hold.is_some() && status.spots.is_empty());
    let (second, wait_for) = control.grab();
    assert_eq!(wait_for, status.hold, "on, a start waits");
    drop((first, second));
}

#[tokio::test(start_paused = true)]
async fn an_outline_that_stays_lit_refuses_the_start() {
    let (state, _events) = state_with_events();
    // Off, there is nothing to wait for.
    let off = tokio::time::Instant::now();
    drop(hold_for_display_grab(&state).await.expect("off"));
    assert_eq!(off.elapsed(), Duration::ZERO);

    state.blind_spots.set(true);
    let refused = hold_for_display_grab(&state).await.expect_err("no answer");
    assert_eq!(refused.to_string(), NOT_CLEARED);
    assert_eq!(state.blind_spots.set(true).0.hold, None, "the hold is over");

    // Switched off while it waits: the window is gone before that is said.
    let waiting = tokio::spawn({
        let state = state.clone();
        async move { hold_for_display_grab(&state).await.is_ok() }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    state.blind_spots.set(false);
    assert!(waiting.await.expect("joined"));
}

/// On another page the Preview rests and no compositor runs, while the
/// outline stays on the screen: the scene and the frames it needs are there.
#[tokio::test]
async fn it_is_followed_while_no_compositor_runs() {
    let (state, _events) = state_with_events();
    let case = Case::new(LayoutPreset::ScreenCamera, (960, 540), |_| {});
    let place = |_: &SceneSource| Some(case.place);
    state.compositor.lock().await.scene = Some(case.snapshot.clone());
    let video = VideoSettings {
        preset: VideoPreset::Custom,
        width: case.frame.0,
        height: case.frame.1,
        fps: 30,
        bitrate_kbps: 6000,
    };
    crate::preview_screen::test_install_live_screen_generation(
        &state,
        "screen:test:1",
        1,
        1,
        &video,
    )
    .await;
    state.blind_spots.set(true);
    assert!(resting(&state).await.is_none(), "no canvas is known yet");
    state.blind_spots.canvas_is(case.canvas);
    let now = resting(&state).await.expect("nothing else speaks");
    // No camera frame: its whole box is covered, as a tick without one says.
    let mut without = tick_of(&case, false);
    without.spots = blind_spots(
        &DrawnScene {
            camera: None,
            ..case.drawn()
        },
        case.place,
    );
    assert_eq!(without.spots.len(), 1);
    assert_eq!(status_for_tick(&now.tick(), now.paused, place), without);

    // A changed layout is seen at the next look.
    let moved = case.clone().at(0.1, 0.1, 0.4, 0.4);
    state.compositor.lock().await.scene = Some(moved.snapshot.clone());
    let next = resting(&state).await.expect("still nothing else");
    let spots = status_for_tick(&next.tick(), next.paused, place).spots;
    assert!(spots.len() == 1 && spots != without.spots);

    // A capture the scene doesn't name places nothing.
    crate::preview_screen::test_install_live_screen_generation(
        &state,
        "screen:test:2",
        2,
        2,
        &video,
    )
    .await;
    let other = resting(&state).await.expect("still nothing else");
    assert!(
        status_for_tick(&other.tick(), false, place)
            .spots
            .is_empty()
    );

    // A run, or a session that draws the program, speaks for itself.
    let session = state.blind_spots.session_draws();
    assert!(resting(&state).await.is_none());
    drop(session);
    state.compositor.lock().await.run_id = Some("run".into());
    assert!(resting(&state).await.is_none());
}

/// The follower read the scene before a compositor started: what that one said
/// since stands.
#[test]
fn what_was_read_at_rest_never_follows_a_tick() {
    let control = BlindSpotsControl::default();
    let case = Case::new(LayoutPreset::ScreenCamera, (960, 540), |_| {});
    let before = case.clone().at(0.1, 0.1, 0.4, 0.4);
    let now = Instant::now();
    let later = now + MOVING_EVERY;
    let at_rest = |since, at| {
        let mut said = None;
        control.say_at_rest(since, tick_of(&before, false), at, |status| {
            said = Some(status)
        });
        said
    };
    control.set(true);
    let since = control.ticks();
    assert!(said(&control, tick_of(&case, false), now).is_some());
    assert_eq!(at_rest(since, later), None);
    assert!(at_rest(control.ticks(), later).is_some(), "nothing since");
}

/// Each switch-on has one follower, and it ends with it.
#[tokio::test(start_paused = true)]
async fn switching_off_ends_the_follower() {
    let (state, _events) = state_with_events();
    let refs = || Arc::strong_count(&state.blind_spots);
    let idle = refs();
    set(&state, true);
    set(&state, true);
    assert_eq!(refs(), idle + 1, "one, however often it is asked");
    let control = &state.blind_spots;
    assert_eq!(control.set(true).1, None, "only the call that turns it on");
    set(&state, false);
    tokio::time::sleep(REST_EVERY * 2).await;
    assert_eq!(refs(), idle);
}

#[test]
fn a_session_that_draws_the_program_silences_the_compositor() {
    let control = Arc::new(BlindSpotsControl::default());
    assert!(!control.compositor_speaks(), "off");
    control.set(true);
    assert!(control.compositor_speaks());
    // A session that restarts overlaps the one it replaces.
    let first = control.session_draws();
    let second = control.session_draws();
    drop(first);
    assert!(!control.compositor_speaks());
    drop(second);
    assert!(control.compositor_speaks());
}

/// A camera that stopped sending: the compositor fills its whole box, also
/// one that showed a smaller picture inside it.
#[test]
fn a_stale_camera_covers_its_whole_box() {
    let mut case = Case::new(LayoutPreset::ScreenCamera, (960, 540), |layout| {
        layout.camera_fit = CameraFit::Fit;
        layout.camera_zoom = 100;
    })
    .at(0.4, 0.3, 0.5, 0.3);
    case.camera = (400, 300);
    let frame = |age: Duration| {
        let mut frame = stored(
            (400, 300),
            GREEN.repeat(400 * 300),
            PreviewCameraPixelFormat::Bgra8,
        );
        frame.captured_at = Instant::now() - age;
        FrameHandle::pin_for_test(frame)
    };
    let fresh = frame(Duration::ZERO);
    let stale = frame(COMPOSITOR_MISSING_SOURCE_PLACEHOLDER_AFTER * 2);
    assert_eq!(drawn_camera_size(Some(&fresh)), Some((400, 300)));
    assert_eq!(drawn_camera_size(Some(&stale)), None);
    let covered = |camera| {
        let drawn = DrawnScene {
            camera,
            ..case.drawn()
        };
        blind_spots(&drawn, case.place)[0].covered.width / case.place.width
    };
    near(
        covered(drawn_camera_size(Some(&fresh))),
        0.225,
        0.01,
        "the picture",
    );
    near(
        covered(drawn_camera_size(Some(&stale))),
        0.5,
        0.01,
        "the box",
    );
}

/// The Windows media path lays sources out in `f32`, in its own copy of the
/// fit. Its boxes and source windows must stay within a pixel of these.
#[test]
fn the_windows_path_draws_the_same_boxes() {
    use crate::windows_d3d11_compositor::fit_for_parity_test;
    let mut compared = 0;
    for source in [
        (3024, 1964),
        (1920, 1080),
        (3440, 1440),
        (1081, 1921),
        (639, 479),
    ] {
        for rect in [
            (0, 0, 1920, 1080),
            (0, 0, 1080, 1920),
            (1367, 731, 481, 271),
            (-97, 13, 333, 555),
            (192, 108, 1536, 864),
        ] {
            for contain in [false, true] {
                for crop in [[0.0; 4], [0.25, 0.25, 0.25, 0.25], [0.1, 0.33, 0.21, 0.07]] {
                    let rect = SignedPixelRect {
                        x: rect.0,
                        y: rect.1,
                        width: rect.2,
                        height: rect.3,
                    };
                    let ours = source_fit(
                        source.0,
                        source.1,
                        rect,
                        contain,
                        SceneCrop {
                            left: crop[0],
                            top: crop[1],
                            right: crop[2],
                            bottom: crop[3],
                        },
                        (0.0, 0.0),
                    )
                    .unwrap();
                    let theirs = fit_for_parity_test(source, rect, contain, crop);
                    let ours = [
                        ours.x as f64,
                        ours.y as f64,
                        f64::from(ours.width),
                        f64::from(ours.height),
                        ours.source_x,
                        ours.source_y,
                        ours.source_width,
                        ours.source_height,
                    ];
                    for (ours, theirs) in ours.into_iter().zip(theirs) {
                        near(theirs, ours, 1.0, "the D3D11 fit");
                    }
                    compared += 1;
                }
            }
        }
    }
    assert_eq!(compared, 150);
}
