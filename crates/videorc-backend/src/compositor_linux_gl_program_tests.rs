//! The program on Linux with something on top of the scene: which scenes go to
//! the graphics chip, and that nobody can see who drew it.
//!
//! The first half needs no graphics chip. The second half draws on a real one
//! where a test run is allowed to (`hardware_test_guard`), and skips elsewhere.
use super::camera_cut_tests::two_camera_config;
use super::tests::linux_gl_tests::{desktop, hardware_output, image};
use super::tests::{graded_test_background, screen_crop_inputs, test_scene_snapshot};
use super::*;
use crate::buddy_sprite::{
    BUDDY_SPRITE_DEFAULT_PIVOT, BuddyLegFrame, BuddySpriteDraw, BuddySpriteLayer,
};
use crate::linux_gl_compositor::{GpuCompositeOutput, hardware_test_guard};
use crate::overlay_layout::OverlayRect;
use crate::protocol::VideoSettings;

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
        let given_up_at = Instant::now() + Duration::from_secs(20);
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
