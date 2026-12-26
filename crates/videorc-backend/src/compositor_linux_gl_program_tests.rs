//! The program on Linux with something on top of the scene, and with more
//! cameras than one in it: which scenes go to the graphics chip, whose picture lands in
//! which box, and that nobody can see who drew it.
//!
//! The first half needs no graphics chip. The second half draws on a real one
//! where a test run is allowed to (`hardware_test_guard`), and skips elsewhere.
use super::camera_cut_tests::{HEIGHT, WIDTH, two_camera_config};
use super::linux_gl_slot::try_linux_gl_compose;
use super::tests::linux_gl_tests::{desktop, hardware_output, image};
use super::tests::{graded_test_background, screen_crop_inputs, test_scene_snapshot};
use super::*;
use crate::buddy_sprite::{
    BUDDY_SPRITE_DEFAULT_PIVOT, BuddyLegFrame, BuddySpriteDraw, BuddySpriteLayer,
};
use crate::linux_gl_compositor::{GpuCompositeOutput, hardware_test_guard};
use crate::overlay_layout::OverlayRect;
use crate::protocol::{ArrangementMode, CameraTransform, SourceTransformOverride, VideoSettings};
use videorc_protocol::cameras::{
    CameraKey, CameraOptions, MAIN_CAMERA_SOURCE_ID, other_camera_source_id,
};

const SCREEN: &str = "screen-1";
const FIRST: &str = "camera-1";
const SECOND: &str = "camera-2";
type Size = (u32, u32);
type Camera = FrameHandle<PreviewCameraPixelFormat>;

fn camera(size: Size, pixels: Vec<u8>) -> Camera {
    FrameStore::new(0).publish(
        1,
        size.0,
        size.1,
        PreviewCameraPixelFormat::Bgra8,
        sustained_camera_fixture_time(),
        pixels,
    )
}

/// Somebody in front of a green cloth: soft light, a round head, thin hair.
fn green_cloth((width, height): Size) -> Vec<u8> {
    let (w, h) = (f64::from(width), f64::from(height));
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = ((f64::from(x) - w / 2.0) / h, f64::from(y) / h - 0.6);
            let far = (dx * dx + dy * dy).sqrt();
            let hair = far < 0.42 && dy < 0.0 && (x / 3) % 4 == 0;
            let light = (20.0 * f64::from(x) / w) as u8;
            pixels.extend(if far < 0.35 || hair {
                [70 + light, 110 + light, 190 + light, 255]
            } else {
                [25 + light, 215 + light, 30 + light, 255]
            });
        }
    }
    pixels
}

/// What one tick has: a screen, and the camera of each box.
struct Sources {
    screen: FrameHandle<PreviewScreenPixelFormat>,
    main: SourceKey,
    main_frame: Camera,
    others: Vec<LiveCameraFrame>,
}

impl Sources {
    fn new(size: Size) -> Self {
        Self::of(
            size,
            camera(size, desktop(size.0, size.1, 5)),
            camera(size, green_cloth(size)),
        )
    }

    fn small() -> Self {
        Self::new((64, 36))
    }

    /// `count` cameras, each with a picture of its own.
    fn many(count: usize, size: Size) -> Self {
        let mut sources = Self::new(size);
        for number in 3..=count {
            let picture = camera(size, desktop(size.0, size.1, 4 * number as u32));
            let camera = Self::other(&id(number), number as u64, picture);
            sources.others.push(camera);
        }
        sources
    }

    fn of(screen: Size, first: Camera, second: Camera) -> Self {
        Self {
            screen: FrameStore::new(0).publish(
                1,
                screen.0,
                screen.1,
                PreviewScreenPixelFormat::Bgra8,
                Instant::now(),
                desktop(screen.0, screen.1, 0),
            ),
            main: SourceKey::camera(FIRST),
            main_frame: first,
            others: vec![Self::other(SECOND, 2, second)],
        }
    }

    fn other(camera_id: &str, identity: u64, frame: Camera) -> LiveCameraFrame {
        LiveCameraFrame {
            key: SourceKey::camera(camera_id),
            identity,
            frame,
        }
    }

    fn inputs<'a>(
        &'a self,
        scene: &'a CompositorSceneSnapshot,
        canvas: Size,
    ) -> CompositorRenderInputs<'a> {
        CompositorRenderInputs {
            camera_frame: Some(&self.main_frame),
            cameras: CameraBinding {
                main: Some((&self.main, 1)),
                others: &self.others,
            },
            ..screen_crop_inputs(scene, &self.screen, canvas.0, canvas.1)
        }
    }

    /// The pixels of the camera a box names.
    fn pixels_of(&self, camera_id: &str) -> *const u8 {
        if self.main.id == camera_id {
            return self.main_frame.bytes.as_ptr();
        }
        let other = self.others.iter().find(|other| other.key.id == camera_id);
        other.expect("a camera of this tick").frame.bytes.as_ptr()
    }
}

fn two_cameras(
    preset: LayoutPreset,
    canvas: Size,
    main: &str,
    other: &str,
    edit: impl FnOnce(&mut LayoutSettings),
) -> CompositorSceneSnapshot {
    let mut config = two_camera_config(preset.clone(), main, &[other]).config;
    let video = config.video.as_mut().unwrap();
    (video.width, video.height) = canvas;
    edit(&mut config.layout);
    CompositorSceneSnapshot {
        layout: config.layout.clone(),
        scene: Some(crate::scene::scene_from_capture_config(config)),
        ..test_scene_snapshot(preset, None, None)
    }
}

/// How many cameras the chip draws beside each other, arranged by hand.
const COUNTS: [usize; 3] = [2, 3, 4];

fn id(number: usize) -> String {
    format!("camera-{number}")
}

/// Each camera in its own quarter of the canvas, the main one first. With
/// `overlap` a box reaches into the next one.
fn arrange<S: AsRef<str>>(layout: &mut LayoutSettings, cameras: &[S], overlap: f64) {
    layout.arrangement_mode = ArrangementMode::Freeform;
    layout.source_transform_overrides.clear();
    for (place, camera) in cameras.iter().enumerate() {
        let source = match place {
            0 => MAIN_CAMERA_SOURCE_ID.to_string(),
            _ => other_camera_source_id(camera.as_ref()),
        };
        let at = CameraTransform {
            x: (place % 2) as f64 * (0.5 - overlap),
            y: (place / 2) as f64 * (0.5 - overlap),
            width: 0.5 + overlap,
            height: 0.5 + overlap,
        };
        let over = SourceTransformOverride::from_box(at);
        layout.source_transform_overrides.insert(source, over);
    }
}

/// `count` cameras over a screen, their boxes one over the other.
fn arranged(
    count: usize,
    canvas: Size,
    look: impl FnOnce(&mut LayoutSettings),
) -> CompositorSceneSnapshot {
    let cameras: Vec<String> = (1..=count).map(id).collect();
    let others: Vec<&str> = cameras[1..].iter().map(String::as_str).collect();
    let mut config = two_camera_config(LayoutPreset::ScreenCamera, FIRST, &others).config;
    config.sources.screen_id = Some(SCREEN.into());
    let video = config.video.as_mut().unwrap();
    (video.width, video.height) = canvas;
    look(&mut config.layout);
    arrange(&mut config.layout, &cameras, 0.06);
    CompositorSceneSnapshot {
        layout: config.layout.clone(),
        scene: Some(crate::scene::scene_from_capture_config(config)),
        ..test_scene_snapshot(LayoutPreset::ScreenCamera, Some(SCREEN), None)
    }
}

const TWO_CAMERA_LAYOUTS: [LayoutPreset; 4] = [
    LayoutPreset::DualSplit,
    LayoutPreset::CameraPip,
    LayoutPreset::VerticalDualSplit,
    LayoutPreset::VerticalCameraPip,
];

fn canvas_of(preset: &LayoutPreset, (long, short): Size) -> Size {
    if preset.is_vertical() {
        (short, long)
    } else {
        (long, short)
    }
}

fn green_screen(layout: &mut LayoutSettings) {
    layout.camera_chroma_key_enabled = true;
    layout.camera_chroma_key_color = "#00FF00".into();
}

/// Everything that can lie on the scene, one of each. They overlap in the
/// middle, are half see-through and each has a colour of its own, so a wrong
/// order, place or number of times shows.
struct OnTop {
    caption: crate::captions::CaptionOverlay,
    chat: crate::captions::CaptionOverlay,
    bubble: crate::captions::CaptionOverlay,
    comment: crate::captions::CaptionOverlay,
    sidekick: BuddyLegFrame,
    banners: Vec<BannerDraw>,
}

const KINDS: [&str; 6] = ["banner", "caption", "chat", "sidekick", "bubble", "comment"];

fn see_through((width, height): Size, [r, g, b]: [u8; 3]) -> Vec<u8> {
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, _)| [r, g, b, (60 + 180 * x / width) as u8])
        .collect()
}

impl OnTop {
    fn new(canvas: Size) -> Self {
        let size = |rect: OverlayRect| {
            (
                (rect.w * f64::from(canvas.0)) as u32,
                (rect.h * f64::from(canvas.1)) as u32,
            )
        };
        let overlay = |rect: OverlayRect, colour| {
            let (width, height) = size(rect);
            let rgba = see_through((width, height), colour);
            crate::captions::CaptionOverlay {
                bgra: Arc::new(rgba_to_bgra_bytes(&rgba)),
                rgba: Arc::new(rgba),
                width,
                height,
                placement: crate::captions::OverlayPlacement::new(
                    Some(rect),
                    crate::captions::CaptionOverlayPosition::Bottom,
                ),
                revision: 1,
            }
        };
        let at = OverlayRect::new(0.25, 0.3, 0.4, 0.3);
        let image = size(at);
        let atlas = Arc::new(crate::buddy_sprite::tests::parity_atlas(120));
        let side = canvas.0.min(canvas.1) as f32 / 3.0;
        let middle = [canvas.0 as f32 / 2.0, canvas.1 as f32 / 2.0];
        let buddy_box = [middle[0] - side / 2.0, middle[1] - side / 2.0, side, side];
        let draw = BuddySpriteDraw::at_rest(
            atlas.cell("cell-4").unwrap().rect,
            buddy_box,
            BUDDY_SPRITE_DEFAULT_PIVOT,
        );
        Self {
            caption: overlay(OverlayRect::new(0.3, 0.45, 0.4, 0.2), [250, 240, 40]),
            chat: overlay(OverlayRect::new(0.45, 0.2, 0.25, 0.6), [40, 60, 240]),
            bubble: overlay(OverlayRect::new(0.4, 0.4, 0.2, 0.2), [250, 250, 250]),
            comment: overlay(OverlayRect::new(0.35, 0.5, 0.4, 0.15), [240, 30, 200]),
            sidekick: BuddyLegFrame {
                buddy_box,
                sprite: Some(BuddySpriteLayer { atlas, draw }),
                bubble_anchor: crate::buddy_sprite::buddy_bubble_anchor(buddy_box, 0.25),
            },
            banners: vec![BannerDraw {
                bitmap: Arc::new(crate::banner_prepare::BannerBitmap {
                    width: image.0,
                    height: image.1,
                    bgra: Arc::new(see_through(image, [20, 220, 240])),
                    revision: 1,
                }),
                slot: 1,
                image,
                rect: at,
                opacity: 0.8,
                scales_to_rect: false,
            }],
        }
    }

    fn add<'a>(
        &'a self,
        kind: &str,
        inputs: CompositorRenderInputs<'a>,
    ) -> CompositorRenderInputs<'a> {
        let mut inputs = inputs;
        match kind {
            "banner" => inputs.banners = &self.banners,
            "caption" => inputs.caption_overlay = Some(&self.caption),
            "chat" => inputs.chat_overlay = Some(&self.chat),
            "sidekick" => inputs.buddy_leg = Some(&self.sidekick),
            "bubble" => inputs.buddy_overlay = Some(&self.bubble),
            "comment" => inputs.highlight_overlay = Some(&self.comment),
            _ => panic!("nothing called {kind}"),
        }
        inputs
    }

    fn all<'a>(&'a self, inputs: CompositorRenderInputs<'a>) -> CompositorRenderInputs<'a> {
        KINDS
            .iter()
            .fold(inputs, |inputs, kind| self.add(kind, inputs))
    }
}

fn layers_of(inputs: CompositorRenderInputs<'_>) -> Option<Vec<GpuLayer>> {
    linux_scene_layers(inputs, &[])
}

fn pixels(layer: &GpuLayer) -> *const u8 {
    layer.source.pixels.as_ref().as_ref().as_ptr()
}

#[test]
fn nothing_on_top_takes_the_scene_from_the_chip() {
    let mut scene = test_scene_snapshot(LayoutPreset::ScreenCamera, Some(SCREEN), Some(FIRST));
    green_screen(&mut scene.layout);
    let sources = Sources::small();
    let on_top = OnTop::new((320, 180));
    let base = sources.inputs(&scene, (320, 180));
    let what_is_drawn = |inputs| -> Vec<_> {
        let layers = layers_of(inputs).expect("a scene for the chip");
        let of = |layer: &GpuLayer| {
            let source = &layer.source;
            let place = (layer.dest_rect, layer.chroma_key.is_some());
            (source.source_key, source.frame_id, place)
        };
        layers.iter().map(of).collect()
    };
    let without = what_is_drawn(base);
    assert_eq!(without.len(), 2);
    for kind in KINDS {
        assert_eq!(what_is_drawn(on_top.add(kind, base)), without, "{kind}");
    }
    assert_eq!(what_is_drawn(on_top.all(base)), without);
}

#[test]
fn what_the_chip_was_never_measured_with_stays_the_processors() {
    let canvas = (320, 180);
    let sources = Sources::small();
    let scene = test_scene_snapshot(LayoutPreset::ScreenCamera, Some(SCREEN), Some(FIRST));
    assert!(layers_of(sources.inputs(&scene, canvas)).is_some());

    let mut two_screens = scene.clone();
    let boxes = &mut two_screens.scene.as_mut().unwrap().sources;
    let mut second = boxes[0].clone();
    second.device_id = Some("screen-2".into());
    boxes.push(second);
    assert!(layers_of(sources.inputs(&two_screens, canvas)).is_none());

    let mut moving = scene.clone();
    moving.scene.as_mut().unwrap().background = Some(EffectiveSceneBackground {
        live: Some(serde_json::from_str(r#"{"id":"silk","look":"lava"}"#).unwrap()),
        ..graded_test_background(0.0)
    });
    let wallpaper = image();
    let inputs = CompositorRenderInputs {
        background_image_source: Some(&wallpaper),
        ..sources.inputs(&moving, canvas)
    };
    assert!(layers_of(inputs).is_none());
}

/// What counts is the memory a scene needs, not how many cameras it has.
#[test]
fn many_cameras_are_the_chips_while_its_memory_holds_them_all() {
    const FULL_HD: Size = (1920, 1080);
    const UHD: Size = (3840, 2160);
    let small = Sources::many(4, (64, 36));
    let sized = |size: Size, screen: Size| {
        let blank = |size: Size| vec![0; (size.0 * size.1 * 4) as usize];
        let picture = camera(size, blank(size));
        let mut sources = Sources::many(4, (64, 36));
        sources.main_frame = picture.clone();
        for other in &mut sources.others {
            other.frame = picture.clone();
        }
        sources.screen = FrameStore::new(0).publish(
            1,
            screen.0,
            screen.1,
            PreviewScreenPixelFormat::Bgra8,
            Instant::now(),
            blank(screen),
        );
        sources
    };
    let full_hd = sized(FULL_HD, UHD);
    let uhd = sized(UHD, UHD);
    for (sources, count, the_chips) in [
        (&small, 4, true),
        (&full_hd, 3, true),
        (&full_hd, 4, true),
        // Four pictures in 4K fit, five do not.
        (&uhd, 2, true),
        (&uhd, 3, true),
        (&uhd, 4, false),
    ] {
        let scene = arranged(count, UHD, |_| {});
        let layers = layers_of(sources.inputs(&scene, UHD));
        assert_eq!(layers.is_some(), the_chips, "{count} cameras");
    }
    // One camera over a very large screen stays where it always was.
    let large = sized(UHD, (7680, 4320));
    let scene = test_scene_snapshot(LayoutPreset::ScreenCamera, Some(SCREEN), Some(FIRST));
    assert!(layers_of(large.inputs(&scene, UHD)).is_some());
    assert!(layers_of(large.inputs(&arranged(2, UHD, |_| {}), UHD)).is_none());
}

/// Three and four cameras, arranged by hand, as two are in the test below.
#[test]
fn three_and_four_cameras_each_have_a_place_and_a_box_of_their_own() {
    let canvas = (320, 180);
    for count in [3, 4] {
        let sources = Sources::many(count, (64, 36));
        let scene = arranged(count, canvas, |_| {});
        let cameras = |scene: &CompositorSceneSnapshot| {
            let layers = layers_of(sources.inputs(scene, canvas)).expect("the chip's");
            let boxes = &scene.scene.as_ref().unwrap().sources;
            let shown: Vec<_> = boxes.iter().filter(|source| source.visible).collect();
            assert_eq!(layers.len(), shown.len());
            let mut places = Vec::new();
            for (layer, source) in layers.iter().zip(shown) {
                if source.kind == SceneSourceKind::Camera {
                    let camera_id = source.device_id.as_deref().unwrap();
                    assert_eq!(pixels(layer), sources.pixels_of(camera_id));
                    places.push(layer.source.source_key);
                }
            }
            places.sort_unstable();
            places.dedup();
            places.len()
        };
        assert_eq!(cameras(&scene), count);
        // Every box one camera further: the picture goes with its camera.
        let mut turned = scene.clone();
        for source in &mut turned.scene.as_mut().unwrap().sources {
            if let Some(number) = (1..=count).find(|n| source.device_id == Some(id(*n))) {
                source.device_id = Some(id(number % count + 1));
            }
        }
        assert_eq!(cameras(&turned), count);
        for number in 1..=count {
            // Switched off: the others only.
            let mut off = scene.clone();
            for source in &mut off.scene.as_mut().unwrap().sources {
                source.visible = source.device_id != Some(id(number));
            }
            assert_eq!(cameras(&off), count - 1);
        }
        // One is gone: the processor's, as with two.
        let mut gone = Sources::many(count, (64, 36));
        gone.others.pop();
        assert!(layers_of(gone.inputs(&scene, canvas)).is_none());
    }
}

#[test]
fn each_camera_has_its_own_place_and_its_own_box() {
    let mut sources = Sources::small();
    for preset in TWO_CAMERA_LAYOUTS {
        let canvas = canvas_of(&preset, (320, 180));
        let mut places = Vec::new();
        // As it is, and with the two cameras changed over.
        for (main, other) in [(FIRST, SECOND), (SECOND, FIRST)] {
            if sources.main.id != main {
                let was_main = sources.main_frame.clone();
                sources.main_frame = sources.others[0].frame.clone();
                sources.main = SourceKey::camera(main);
                sources.others = vec![Sources::other(other, 1, was_main)];
            }
            let scene = two_cameras(preset.clone(), canvas, main, other, |_| {});
            let layers = layers_of(sources.inputs(&scene, canvas))
                .unwrap_or_else(|| panic!("{preset:?} is for the chip"));
            let boxes = &scene.scene.as_ref().unwrap().sources;
            assert_eq!((layers.len(), boxes.len()), (2, 2), "{preset:?}");
            for (layer, source) in layers.iter().zip(boxes) {
                let camera_id = source.device_id.as_deref().unwrap();
                assert_eq!(pixels(layer), sources.pixels_of(camera_id), "{preset:?}");
                places.push((camera_id.to_string(), layer.source.source_key));
            }
        }
        // A camera keeps its place in either box, and shares it with nobody.
        places.sort();
        places.dedup();
        assert_eq!(places.len(), 2, "{preset:?}: {places:?}");
        assert!(places.iter().all(|(_, place)| *place > 4));
    }

    // One camera in two boxes needs one place.
    let canvas = (320, 180);
    let mut scene = two_cameras(LayoutPreset::DualSplit, canvas, FIRST, SECOND, |_| {});
    let boxes = &mut scene.scene.as_mut().unwrap().sources;
    let again = boxes[1].clone();
    boxes.push(again);
    let layers = layers_of(Sources::small().inputs(&scene, canvas)).unwrap();
    let place = |layer: usize| layers[layer].source.source_key;
    assert_eq!((layers.len(), place(1)), (3, place(2)));
    assert_ne!(place(0), place(1));
}

#[test]
fn a_camera_that_is_gone_or_off_is_in_no_box() {
    let canvas = (320, 180);
    let scene = two_cameras(LayoutPreset::DualSplit, canvas, FIRST, SECOND, |_| {});
    let live = Sources::small();
    // Gone, or without a picture for too long: the processor's, as ever.
    let gone = Sources {
        others: Vec::new(),
        ..Sources::small()
    };
    let mut frozen = Sources::small();
    frozen.others[0].frame = FrameStore::new(0).publish(
        1,
        64,
        36,
        PreviewCameraPixelFormat::Bgra8,
        Instant::now() - COMPOSITOR_MISSING_SOURCE_PLACEHOLDER_AFTER,
        desktop(64, 36, 7),
    );
    for sources in [&gone, &frozen] {
        assert!(layers_of(sources.inputs(&scene, canvas)).is_none());
    }
    // Switched off: only the other camera is handed to the chip.
    for off in [FIRST, SECOND] {
        let mut scene = scene.clone();
        for source in &mut scene.scene.as_mut().unwrap().sources {
            source.visible = source.device_id.as_deref() != Some(off);
        }
        let layers = layers_of(live.inputs(&scene, canvas)).unwrap();
        assert_eq!(layers.len(), 1);
        assert_ne!(pixels(&layers[0]), live.pixels_of(off));
    }
}

/// The cover of Hide screen and of a camera's background, and the picture a
/// capture keeps up while Notes is on it, are all put in before the
/// compositor. So the chip must be handed the pictures of this tick and no
/// others, also with everything on top of them.
#[test]
fn the_chip_is_handed_only_the_pictures_of_this_tick() {
    let canvas = (320, 180);
    let mut scene = two_cameras(LayoutPreset::DualSplit, canvas, FIRST, SECOND, |_| {});
    let with_screen = test_scene_snapshot(LayoutPreset::ScreenOnly, Some(SCREEN), None);
    let screen = with_screen.scene.unwrap().sources.remove(0);
    scene.scene.as_mut().unwrap().sources.insert(0, screen);
    let on_top = OnTop::new(canvas);
    let mut sources = Sources::small();
    // Kept to the end: a picture let go could lend its address to a cover.
    let screen_before = sources.screen.clone();
    let cameras_before = [sources.main_frame.clone(), sources.others[0].frame.clone()];

    // Hide screen, as the render loop covers what it holds.
    let mut held = CompositorLiveSources {
        last_screen_frame: Some(sources.screen.clone()),
        ..CompositorLiveSources::default()
    };
    held.observe_privacy(crate::screen_privacy::ScreenPrivacyView {
        hidden: true,
        span: 1,
        shown_at: None,
    });
    sources.screen = held.last_screen_frame.clone().unwrap();
    // A background on each camera: its cover, before its first good picture.
    let ground = crate::preview_camera::effect_stage::NEUTRAL_GROUND_BGRA;
    let cover = || camera((64, 36), ground.repeat(64 * 36));
    sources.main_frame = cover();
    sources.others[0].frame = cover();

    let layers = layers_of(on_top.all(sources.inputs(&scene, canvas))).unwrap();
    let handed: Vec<_> = layers.iter().map(pixels).collect();
    let [first, second] = [FIRST, SECOND].map(|camera_id| sources.pixels_of(camera_id));
    assert_eq!(handed, [sources.screen.bytes.as_ptr(), first, second]);
    assert!(!handed.contains(&screen_before.bytes.as_ptr()));
    for camera in &cameras_before {
        assert!(!handed.contains(&camera.bytes.as_ptr()));
    }
    let still = crate::screen_privacy::hidden_still_bgra(64, 36);
    assert_eq!(layers[0].source.pixels.as_ref().as_ref(), still);
}

// ---- On a real graphics chip -------------------------------------------------

/// How far two pictures are apart: the worst byte, and how many are over 3.
fn apart(one: &[u8], other: &[u8]) -> (u8, usize) {
    assert_eq!(one.len(), other.len());
    let steps = one.iter().zip(other).map(|(a, b)| a.abs_diff(*b));
    let over = steps.clone().filter(|step| *step > 3).count();
    (steps.max().unwrap_or(0), over)
}

/// The scene as the chip draws it, with nothing on top. `None`: no chip here.
fn chip_scene(
    slot: &mut LinuxGlCompositorSlot,
    inputs: CompositorRenderInputs<'_>,
) -> Option<GpuCompositeOutput> {
    let mut bytes = vec![0; raw_yuv420p_len(inputs.width, inputs.height)];
    hardware_output(slot, inputs, &mut bytes)
}

/// What one tick uploads. `None` where other work kept the chip busy for so
/// long that it was lost: the next worker begins with nothing.
fn uploads_of(
    slot: &mut LinuxGlCompositorSlot,
    inputs: CompositorRenderInputs<'_>,
) -> Option<usize> {
    let mut bytes = vec![0; raw_yuv420p_len(inputs.width, inputs.height)];
    let interval = Duration::from_secs(1);
    match try_linux_gl_compose(slot, Instant::now(), interval, inputs, &[], &mut bytes) {
        LinuxGlComposeOutcome::Composed(output) => return Some(output.cache_misses),
        LinuxGlComposeOutcome::Fallback(reason) if reason.contains("in time") => {}
        _ => panic!("the chip draws already: {slot:?}"),
    }
    eprintln!("the chip was lost, that tick does not count");
    chip_scene(slot, inputs).expect("the chip is there");
    None
}

/// Ten ticks that count.
fn ten(tick: impl FnMut() -> Option<usize>) -> Vec<usize> {
    std::iter::repeat_with(tick)
        .take(40)
        .flatten()
        .take(10)
        .collect()
}

fn processor_scene(inputs: CompositorRenderInputs<'_>) -> Vec<u8> {
    let mut bytes = vec![0xee; raw_yuv420p_len(inputs.width, inputs.height)];
    render_compositor_yuv420p_scene(inputs, &mut bytes);
    bytes
}

/// A plain scene differs by at most 3 of 219 steps, which no eye sees. A green
/// screen may, on one byte of 2000, take the other side of a hard edge.
fn assert_alike(chip: &[u8], processor: &[u8], keyed: bool, what: &str) {
    let (worst, over) = apart(chip, processor);
    eprintln!("{what}: worst {worst}, over 3: {over} of {}", chip.len());
    let allowed = if keyed { chip.len() / 2000 } else { 0 };
    assert!(over <= allowed, "{what}: a change shows");
}

#[test]
fn everything_on_top_looks_the_same_on_the_chip_and_the_processor() {
    let Some(guard) = hardware_test_guard() else {
        return;
    };
    let mut slot = LinuxGlCompositorSlot::default();
    let sized = |size| {
        let mut sources = Sources::new(size);
        sources.main_frame = camera(size, green_cloth(size));
        sources
    };
    let (full_hd, uhd) = (sized((1920, 1080)), sized((3840, 2160)));
    // The first and the last have a screen the processor only copies: one
    // column or row read from its neighbour shows there at once.
    for (canvas, sources) in [
        ((1920, 1080), &full_hd),
        ((1080, 1920), &full_hd),
        ((3840, 2160), &full_hd),
        ((3840, 2160), &uhd),
    ] {
        for keyed in [false, true] {
            let mut scene =
                test_scene_snapshot(LayoutPreset::ScreenCamera, Some(SCREEN), Some(FIRST));
            if keyed {
                green_screen(&mut scene.layout);
            }
            let base = sources.inputs(&scene, canvas);
            let Some(output) = chip_scene(&mut slot, base) else {
                return;
            };
            let (chip, processor) = (output.i420, processor_scene(base));
            let on_top = OnTop::new(canvas);
            let from = (sources.screen.width, sources.screen.height);
            let name = format!("{canvas:?} from {from:?}, green screen {keyed}");
            assert_alike(&chip, &processor, keyed, &name);
            let mut shown = |inputs: CompositorRenderInputs<'_>, kind: &str| {
                let mut wanted = chip.clone();
                composite_overlays(&inputs, &mut wanted);
                assert_ne!(wanted, chip, "{kind} shows");
                let mut bytes = vec![0; chip.len()];
                let outcome = render_linux_program(
                    &mut slot,
                    Instant::now(),
                    Duration::from_secs(1),
                    inputs,
                    &[],
                    &mut bytes,
                );
                assert!(matches!(outcome, LinuxGlComposeOutcome::Composed(_)));
                // Outside of it, that is the chip's picture without it.
                assert!(bytes == wanted, "{name}, {kind}: more than it changed");
                let mut alone = processor.clone();
                composite_overlays(&inputs, &mut alone);
                assert_alike(&bytes, &alone, keyed, &format!("{name}, {kind}"));
            };
            for kind in KINDS {
                shown(on_top.add(kind, base), kind);
            }
            shown(on_top.all(base), "all six");
        }
    }
    drop(slot);
    drop(guard);
}

#[test]
fn many_cameras_look_the_same_on_the_chip_and_the_processor() {
    let Some(guard) = hardware_test_guard() else {
        return;
    };
    fn green() -> CameraKey {
        CameraKey {
            color: "#00FF00".into(),
            ..CameraKey::default()
        }
    }
    fn plain(_: &mut LayoutSettings) {}
    fn dressed(layout: &mut LayoutSettings) {
        layout.camera_shape = CameraShape::Rounded;
        layout.camera_corner_radius_pct = 25;
        layout.camera_mirror = true;
        layout.camera_zoom = 130;
        layout.camera_offset_x = 40;
        layout.camera_look.contrast = 1.15;
        let second = CameraOptions {
            shape: Some(CameraShape::Circle),
            mirror: true,
            zoom: 150,
            offset_x: -30,
            offset_y: 20,
            look: crate::protocol::CameraLook {
                brightness: 0.05,
                saturation: 0.7,
                ..Default::default()
            },
            ..CameraOptions::default()
        };
        layout.camera_options.insert(SECOND.into(), second);
    }
    fn one_keyed(layout: &mut LayoutSettings) {
        let options = CameraOptions {
            key: Some(green()),
            ..CameraOptions::default()
        };
        layout.camera_options.insert(SECOND.into(), options);
    }
    /// Mirror turns a crop around, and a green screen is drawn by a way of its
    /// own: both at once, on both cameras.
    fn dressed_and_keyed(layout: &mut LayoutSettings) {
        dressed(layout);
        green_screen(layout);
        let second = layout.camera_options.get_mut(SECOND).unwrap();
        second.key = Some(green());
    }
    type Look = fn(&mut LayoutSettings);
    let looks: [(Look, bool, Option<f64>); 7] = [
        (plain, false, None),
        (dressed, false, None),
        (dressed, false, Some(100.0)),
        (one_keyed, true, None),
        (one_keyed, true, Some(100.0)),
        (dressed_and_keyed, true, None),
        (dressed_and_keyed, true, Some(100.0)),
    ];
    let mut slot = LinuxGlCompositorSlot::default();
    let wallpaper = CompositorImageSource {
        width: Some(2880),
        height: Some(1800),
        rgba: Some(Arc::new(desktop(2880, 1800, 3))),
        content_revision: 7,
        ..image()
    };
    let mut on_the_chip = 0;
    for size in [(1280, 720), (1920, 1080)] {
        let sources = Sources::many(COUNTS.into_iter().max().unwrap(), size);
        for long_side in [(1920, 1080), (2560, 1440), (3840, 2160)] {
            for (look, keyed, background) in looks {
                let presets = TWO_CAMERA_LAYOUTS.into_iter().map(|preset| {
                    let canvas = canvas_of(&preset, long_side);
                    let name = format!("{preset:?}");
                    let scene = two_cameras(preset, canvas, FIRST, SECOND, look);
                    (name, canvas, scene)
                });
                let by_hand = COUNTS.into_iter().map(|count| {
                    let name = format!("{count} cameras over a screen");
                    (name, long_side, arranged(count, long_side, look))
                });
                for (name, canvas, mut scene) in presets.chain(by_hand) {
                    let name = format!(
                        "{name} {canvas:?} from {size:?}, green screen {keyed}, \
                         background {background:?}"
                    );
                    scene.scene.as_mut().unwrap().background =
                        background.map(|scale| EffectiveSceneBackground {
                            scale,
                            ..graded_test_background(0.0)
                        });
                    let inputs = CompositorRenderInputs {
                        background_image_source: Some(&wallpaper),
                        ..sources.inputs(&scene, canvas)
                    };
                    if layers_of(inputs).is_none() {
                        eprintln!("{name}: always the processor's");
                        continue;
                    }
                    let Some(output) = chip_scene(&mut slot, inputs) else {
                        return;
                    };
                    on_the_chip += 1;
                    assert_alike(&output.i420, &processor_scene(inputs), keyed, &name);
                }
            }
        }
    }
    assert!(on_the_chip >= 60, "only {on_the_chip} were the chip's");
    drop(slot);
    drop(guard);
}

/// 4K, and everything the chip's memory has to hold at once: a background, the
/// screen and two cameras. Only what is new is uploaded.
#[test]
fn cameras_do_not_push_each_other_out_of_the_chips_memory() {
    let Some(guard) = hardware_test_guard() else {
        return;
    };
    const SIZE: Size = (3840, 2160);
    let mut scene = two_cameras(LayoutPreset::CameraPip, SIZE, FIRST, SECOND, |_| {});
    let with_screen = test_scene_snapshot(LayoutPreset::ScreenOnly, Some(SCREEN), None);
    let screen = with_screen.scene.unwrap().sources.remove(0);
    let composition = scene.scene.as_mut().unwrap();
    composition.sources.insert(0, screen);
    composition.background = Some(graded_test_background(0.0));
    let wallpaper = CompositorImageSource {
        width: Some(SIZE.0),
        height: Some(SIZE.1),
        rgba: Some(Arc::new(desktop(SIZE.0, SIZE.1, 3))),
        ..image()
    };
    let mut sources = Sources::new(SIZE);
    let mut slot = LinuxGlCompositorSlot::default();
    fn inputs<'a>(
        sources: &'a Sources,
        scene: &'a CompositorSceneSnapshot,
        wallpaper: &'a CompositorImageSource,
        layers: usize,
    ) -> CompositorRenderInputs<'a> {
        let inputs = CompositorRenderInputs {
            background_image_source: Some(wallpaper),
            ..sources.inputs(scene, SIZE)
        };
        assert_eq!(layers_of(inputs).map(|layers| layers.len()), Some(layers));
        inputs
    }
    if chip_scene(&mut slot, inputs(&sources, &scene, &wallpaper, 4)).is_none() {
        return;
    }
    let still = ten(|| uploads_of(&mut slot, inputs(&sources, &scene, &wallpaper, 4)));
    // Then a new picture of the second camera only, ten times.
    let second = green_cloth(SIZE);
    let moving = ten(|| {
        sources.others[0].frame = camera(SIZE, second.clone());
        uploads_of(&mut slot, inputs(&sources, &scene, &wallpaper, 4))
    });
    eprintln!("uploads a picture, all still: {still:?}, one camera moving: {moving:?}");
    assert_eq!((still, moving), (vec![0; 10], vec![1; 10]));

    // Four cameras in full HD, over the same background and a screen.
    const FULL_HD: Size = (1920, 1080);
    let mut scene = arranged(4, SIZE, |_| {});
    scene.scene.as_mut().unwrap().background = Some(graded_test_background(0.0));
    let mut sources = Sources::many(4, FULL_HD);
    chip_scene(&mut slot, inputs(&sources, &scene, &wallpaper, 6)).expect("the chip is there");
    let still = ten(|| uploads_of(&mut slot, inputs(&sources, &scene, &wallpaper, 6)));
    let fourth = green_cloth(FULL_HD);
    let moving = ten(|| {
        sources.others[2].frame = camera(FULL_HD, fourth.clone());
        uploads_of(&mut slot, inputs(&sources, &scene, &wallpaper, 6))
    });
    assert_eq!((still, moving), (vec![0; 10], vec![1; 10]));
    drop(slot);
    drop(guard);
}

/// One that was lost on a busy machine is back after 10 s, or 20 more.
const CHIP_BACK: Duration = Duration::from_secs(90);

/// The render loop itself, on the chip.
struct Program<'a> {
    state: &'a AppState,
    size: Size,
    comment_on_top: bool,
    sources: CompositorLiveSources,
    cache: CompositorRenderCache,
    sequence: u64,
}

impl<'a> Program<'a> {
    async fn new(state: &'a AppState, size: Size, comment_on_top: bool) -> Self {
        Self {
            state,
            size,
            comment_on_top,
            sources: CompositorLiveSources::default(),
            cache: CompositorRenderCache::refresh_initial(state).await,
            sequence: 0,
        }
    }

    /// One tick of a slow run, so practice pictures are judged leniently.
    fn tick(&mut self) -> CompositorBackend {
        self.sequence += 1;
        let mut renderer = None;
        let live = LiveBackgroundLeg {
            tick: crate::live_background::LiveBackgroundTick::new(
                Instant::now(),
                Duration::from_secs(1),
                false,
            ),
            renderer: &mut renderer,
            at: None,
        };
        publish_compositor_frame(
            self.state,
            "linux-gl-program-test",
            self.sequence,
            self.size.0,
            self.size.1,
            &mut self.sources,
            &mut self.cache,
            None,
            CompositorFrameConsumer::RawYuvEncoder,
            None,
            None,
            None,
            None,
            &mut [],
            false,
            false,
            self.comment_on_top,
            false,
            false,
            false,
            ChatOverlayLegs::OFF,
            live,
            ProgramLeg::off(&mut ProgramLegState::default()),
        )
        .compositor_backend
    }

    /// Tick until the chip draws. False where there is none.
    fn until_on_the_chip(&mut self) -> bool {
        let given_up_at = Instant::now() + CHIP_BACK;
        while self.tick() != CompositorBackend::Gles {
            if let Some(reason) = self.sources.linux_gl.off_reason() {
                eprintln!("SKIP the program on the chip: {reason:?}");
                return false;
            }
            assert!(Instant::now() < given_up_at, "{:?}", self.sources.linux_gl);
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    fn store(&self) -> &CompositorFrameStore {
        &self.cache.frame_store
    }

    fn picture(&self) -> Vec<u8> {
        self.store()
            .lock()
            .unwrap()
            .latest()
            .unwrap()
            .bytes
            .to_vec()
    }

    /// Which numbered camera is in each quarter of the picture, as [`arrange`]
    /// fills them.
    fn boxes(&self, count: usize) -> Boxes {
        let picture = self.picture();
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let camera_at = |across: f64, down: f64| {
            let x = (across * width as f64) as usize;
            let y = (down * height as f64) as usize;
            let chroma = width * height + (y / 2) * (width / 2) + x / 2;
            let seen = [
                picture[y * width + x],
                picture[chroma],
                picture[chroma + (width / 2) * (height / 2)],
            ];
            let mut colours = crate::camera_fixture::NUMBERED_FIXTURE_COLOURS.iter();
            let found = colours.position(|[r, g, b]| {
                let (y, u, v) = rgb_to_yuv(*r, *g, *b);
                [y, u, v].iter().zip(seen).all(|(a, b)| a.abs_diff(b) <= 8)
            });
            found.map(|place| place + 1)
        };
        (0..count)
            .map(|place| {
                camera_at(
                    0.25 + 0.5 * (place % 2) as f64,
                    0.2 + 0.5 * (place / 2) as f64,
                )
            })
            .collect()
    }
}

type Boxes = Vec<Option<usize>>;

/// Running cameras in boxes of their own, through changes of place, a
/// background put on each, one unplugged and started again, and all of them
/// switched off. On no tick is a camera in another one's box, and none comes
/// back that is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(
    clippy::await_holding_lock,
    reason = "the std lock also serializes the sync chip tests; this test owns its runtime, and no task on it takes the lock"
)]
async fn no_camera_is_ever_seen_in_another_ones_box() {
    let Some(guard) = hardware_test_guard() else {
        return;
    };
    for count in COUNTS {
        if !each_camera_stays_in_its_box(count).await {
            break;
        }
    }
    drop(guard);
}

/// `count` numbered cameras, open and running. The first is the main one.
async fn cameras_on_air(count: usize) -> (AppState, Vec<String>) {
    use videorc_protocol::cameras::{CamerasReadySetParams, PoolCameraState, ReadyCamera};
    let (state, first, _) = crate::camera_cut::tests::two_cameras_on_air().await;
    state.cameras.test_run_effects_here();
    let cameras: Vec<String> = (1..=count)
        .map(crate::camera_fixture::numbered_fixture_device_id)
        .collect();
    assert_eq!(cameras[0], first);
    let ready = |camera_id: &String| ReadyCamera {
        camera_id: camera_id.clone(),
        ..ReadyCamera::default()
    };
    let config = two_camera_config(LayoutPreset::DualSplit, &first, &[]).config;
    let params = CamerasReadySetParams {
        cameras: cameras.iter().map(ready).collect(),
        video: config.video.unwrap(),
        ffmpeg_path: Some("ffmpeg".into()),
        camera_off: false,
    };
    crate::camera_pool::set_ready_cameras(&state, params)
        .await
        .unwrap();
    for _ in 0..400 {
        let status = crate::camera_pool::cameras_status(&state).await;
        let running = |state: &PoolCameraState| *state == PoolCameraState::Running;
        if status.cameras.iter().filter(|c| running(&c.state)).count() == count {
            return (state, cameras);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{count} cameras never ran");
}

/// False where there is no chip.
async fn each_camera_stays_in_its_box(count: usize) -> bool {
    let (state, cameras) = cameras_on_air(count).await;
    let show = async |order: &[usize], on: bool| {
        let ids: Vec<&str> = order.iter().map(|at| cameras[at - 1].as_str()).collect();
        let mut scene = two_camera_config(LayoutPreset::DualSplit, ids[0], &ids[1..]);
        if count > 2 {
            arrange(&mut scene.config.layout, &ids, 0.0);
        }
        scene.config.layout.source_visibility.camera = on;
        crate::live_layout::apply_layout_preview(&state, scene)
            .await
            .unwrap();
    };
    let order: Vec<usize> = (1..=count).collect();
    let all: Boxes = order.iter().copied().map(Some).collect();
    let without = |number: usize| -> Boxes {
        let seen = |at: &usize| (*at != number).then_some(*at);
        order.iter().map(seen).collect()
    };
    show(&order, true).await;
    let mut program = Program::new(&state, (WIDTH, HEIGHT), false).await;
    if !program.until_on_the_chip() {
        crate::preview_camera::shutdown_preview_camera(&state).await;
        return false;
    }
    // Every tick shows one of `allowed`, until the last of them has come and
    // has been drawn ten times.
    let until = |program: &mut Program<'_>, allowed: &[&Boxes], what: &str| {
        let wanted = *allowed.last().unwrap();
        let (mut good, given_up_at) = (0, Instant::now() + CHIP_BACK);
        while good < 10 {
            let backend = program.tick();
            let boxes = program.boxes(count);
            let what = format!("{count} cameras, {what}: {boxes:?} by {backend:?}");
            assert!(allowed.contains(&&boxes), "{what}");
            assert!(good == 0 || boxes == *wanted, "{what} came back");
            // A box without its camera is the processor's to draw.
            let chip = backend == CompositorBackend::Gles || wanted.contains(&None);
            good += usize::from(boxes == *wanted && chip);
            assert!(Instant::now() < given_up_at, "{what}, and no more");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    until(&mut program, &[&all], "at rest");

    // Everybody one box further, twice, and back.
    let mut before = all.clone();
    let mut turned = order.clone();
    for _ in 0..2 {
        turned.rotate_left(1);
        let after: Boxes = turned.iter().copied().map(Some).collect();
        show(&turned, true).await;
        until(&mut program, &[&before, &after], "changed over");
        before = after;
    }
    show(&order, true).await;
    until(&mut program, &[&before, &all], "and back");

    // A background on one at a time, by whatever fault not drawn: that one is
    // covered from the next picture on, and only that one.
    let mut layout = crate::protocol::default_layout_settings();
    for number in 1..=count {
        let (camera, covered) = (&cameras[number - 1], without(number));
        layout.camera_background = Some(crate::protocol::CameraBackground {
            mode: crate::protocol::CameraBackgroundMode::Blur,
            blur_pct: 70,
            edges: crate::protocol::CameraBackgroundEdges::Balanced,
            asset_id: None,
            key: None,
        });
        state.cameras.note_background(camera, &layout);
        until(&mut program, &[&covered], "covered");
        layout.camera_background = None;
        state.cameras.note_background(camera, &layout);
        until(&mut program, &[&covered, &all], "uncovered");
    }

    // Unplugged; without the hold it is back before a slow tick has looked.
    let gone = state.cameras.test_hold_keeper().await;
    let lost = state.cameras.entry_showing(Some(&cameras[count - 1]));
    crate::preview_camera::close_ready_camera(&state, &lost).await;
    let missing = without(count);
    until(&mut program, &[&all, &missing], "unplugged");
    drop(gone);
    until(&mut program, &[&missing, &all], "started again");

    show(&order, false).await;
    until(&mut program, &[&all, &vec![None; count]], "switched off");
    crate::preview_camera::shutdown_preview_camera(&state).await;
    true
}

/// Hide screen with a comment on top, which used to be the processor's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(
    clippy::await_holding_lock,
    reason = "the std lock also serializes the sync chip tests; this test owns its runtime, and no task on it takes the lock"
)]
async fn hide_screen_holds_on_the_chip_with_a_comment_on_top() {
    const SIZE: Size = (64, 36);
    let Some(guard) = hardware_test_guard() else {
        return;
    };
    let (events, _) = tokio::sync::broadcast::channel(16);
    let state = AppState::new(
        "test-token".into(),
        1234,
        events,
        crate::storage::Database::open_in_memory_for_tests(),
    );
    let video = VideoSettings {
        width: SIZE.0,
        height: SIZE.1,
        ..two_camera_config(LayoutPreset::DualSplit, FIRST, &[])
            .config
            .video
            .unwrap()
    };
    let stripes = |phase: usize| -> Vec<u8> {
        let stripe = |x: usize| {
            if (x / 2 + phase).is_multiple_of(2) {
                255
            } else {
                0
            }
        };
        (0..(SIZE.0 * SIZE.1) as usize)
            .map(|at| stripe(at % SIZE.0 as usize))
            .flat_map(|value| [value, value, value, 255])
            .collect()
    };
    // Live stripes change every two pixels; the still is smooth.
    let steps = |picture: &[u8]| {
        let row = &picture[(4 * SIZE.0 + 8) as usize..(5 * SIZE.0 - 8) as usize];
        row.windows(2).map(|pair| pair[0].abs_diff(pair[1])).max()
    };
    state.compositor.lock().await.scene = Some(test_scene_snapshot(
        LayoutPreset::ScreenOnly,
        Some(SCREEN),
        None,
    ));
    crate::preview_screen::test_install_live_screen_generation(&state, SCREEN, 1, 1, &video).await;
    let publish = async |sequence, phase| {
        let pixels = stripes(phase);
        let at = Instant::now();
        assert!(
            crate::preview_screen::test_publish_screen_bgra(&state, sequence, pixels, at).await
        );
    };
    publish(2, 0).await;
    *state.highlight_overlay.lock().unwrap() = Some(OnTop::new(SIZE).comment);
    let mut program = Program::new(&state, SIZE, true).await;
    if !program.until_on_the_chip() {
        return;
    }
    let live = program.picture();
    assert!(steps(&live) > Some(100));

    // The chip fails: the processor has the same picture, comment and all.
    program.sources.linux_gl.lose_the_driver(Instant::now());
    assert_ne!(program.tick(), CompositorBackend::Gles);
    assert_alike(&program.picture(), &live, false, "the chip fails");
    program.sources.linux_gl = LinuxGlCompositorSlot::default();
    assert!(program.until_on_the_chip());

    state
        .screen_privacy
        .hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
    assert!(crate::preview_screen::hold_screen_now(&state));
    for round in 0..20 {
        // The capture goes on under it, and none of that gets out.
        publish(3 + round, round as usize).await;
        assert_eq!(program.tick(), CompositorBackend::Gles);
        assert!(steps(&program.picture()) < Some(40), "round {round}");
    }
    state.screen_privacy.show();
    crate::preview_screen::release_screen_now(&state);
    publish(40, 1).await;
    let shown = (0..200).any(|_| {
        program.tick();
        std::thread::sleep(Duration::from_millis(5));
        steps(&program.picture()) > Some(100)
    });
    assert!(shown, "the screen never came back");
    drop(program);
    drop(guard);
}
