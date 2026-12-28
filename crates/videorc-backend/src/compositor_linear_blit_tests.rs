//! W211 (engine plan 9): a resized camera is drawn in whole rows and gets the
//! same bytes. Everything here is compared with `linear_blit_reference`, the
//! code as it was.
use super::linear_blit_reference as before;
use super::*;

/// xorshift: the same noise on every machine.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// Lines one pixel wide in both directions, at every place of a 2 x 2
/// pattern, single dots, noise, and pixels on both sides of the alpha limit.
fn camera(width: u32, height: u32, see_through: bool) -> Vec<u8> {
    let mut noise = Noise(0x2545_f491);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            // 7 and 5 are odd, so the lines visit odd and even places.
            let line = x % 7 == 3 || y % 5 == 2;
            let dot = x % 11 == 4 && y % 9 == 4;
            let base: [u32; 3] = match (line, dot) {
                (_, true) => [250, 20, 240],
                (true, _) => [20, 230, 60],
                _ => [120, 60, 30],
            };
            for channel in base {
                pixels.push((channel + noise.next() % 6) as u8);
            }
            pixels.push(match noise.next() % 8 {
                0 if see_through => 0,
                1 if see_through => 15,
                2 if see_through => 16,
                _ => 255,
            });
        }
    }
    pixels
}

fn on_threads<T: Send>(threads: usize, run: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
        .install(run)
}

fn options(mask: SceneMask, mirror_x: bool, look: bool) -> SourceRenderOptions {
    SourceRenderOptions {
        crop: SceneCrop::none(),
        pan: (0.0, 0.0),
        contain: false,
        mirror_x,
        mask,
        chroma_key: None,
        camera_look: if look {
            crate::protocol::CameraLook {
                brightness: 0.08,
                contrast: 1.24,
                saturation: 0.71,
            }
        } else {
            crate::protocol::CameraLook::default()
        },
        linear: true,
    }
}

/// Both draws over the same canvas full of noise, so that a byte neither may
/// touch is compared too. Returns the old draw's picture.
fn assert_same(
    name: &str,
    source: &RgbaSource<'_>,
    (canvas_w, canvas_h): (u32, u32),
    rect: SignedPixelRect,
    options: SourceRenderOptions,
    write_black: bool,
    threads: usize,
) -> Option<Vec<u8>> {
    let fit = source_fit(
        source.width,
        source.height,
        rect,
        options.contain,
        options.crop,
        options.pan,
    )?;
    let cut = fit.rect().intersect_canvas(canvas_w, canvas_h)?.visible;
    let draw = (
        cut.x as usize,
        cut.y as usize,
        (cut.x + cut.width) as usize,
        (cut.y + cut.height) as usize,
    );
    let canvas = (canvas_w as usize, canvas_h as usize);
    let mut noise = Noise(0x9e37_79b9);
    let blank: Vec<u8> = (0..raw_yuv420p_len(canvas_w, canvas_h))
        .map(|_| noise.next() as u8)
        .collect();
    let (mut was, mut now) = (blank.clone(), blank);
    on_threads(threads, || {
        before::blit_linear_rgba_to_yuv420p(
            source,
            &mut was,
            canvas,
            &fit,
            options,
            draw,
            write_black,
        );
        blit_linear_rgba_to_yuv420p(source, &mut now, canvas, &fit, options, draw, write_black);
    });
    let first = was.iter().zip(&now).position(|(was, now)| was != now);
    assert_eq!(
        first, None,
        "{name}: first byte that differs (canvas {canvas_w}x{canvas_h}, drawn {draw:?})"
    );
    Some(was)
}

fn rect(x: i64, y: i64, width: u32, height: u32) -> SignedPixelRect {
    SignedPixelRect {
        x,
        y,
        width,
        height,
    }
}

fn covers(at: SignedPixelRect, (width, height): (u32, u32)) -> bool {
    at.intersect_canvas(width, height)
        .is_some_and(|cut| (cut.visible.width, cut.visible.height) == (width, height))
}

/// Edges in the finished brightness that lie on (even, odd) columns and rows.
fn edges(picture: &[u8], width: usize, height: usize) -> [usize; 4] {
    let mut found = [0; 4];
    for y in 1..height {
        for x in 1..width {
            let here = picture[y * width + x];
            found[x % 2] += usize::from(here.abs_diff(picture[y * width + x - 1]) > 24);
            found[2 + y % 2] += usize::from(here.abs_diff(picture[(y - 1) * width + x]) > 24);
        }
    }
    found
}

#[test]
fn a_resized_camera_gets_the_same_bytes_in_every_box() {
    // Larger, smaller and squeezed; at odd and even places; one to three
    // pixels wide and high; hanging off each side of the canvas.
    let boxes = [
        rect(0, 0, 61, 43),
        rect(0, 0, 60, 42),
        rect(3, 5, 31, 21),
        rect(4, 5, 30, 22),
        rect(5, 4, 32, 21),
        rect(7, 3, 1, 9),
        rect(8, 3, 1, 1),
        rect(7, 6, 2, 3),
        rect(6, 7, 3, 2),
        rect(-9, 4, 40, 20),
        rect(4, -7, 40, 30),
        rect(33, 9, 50, 21),
        rect(9, 27, 21, 40),
        rect(-11, -13, 90, 80),
    ];
    let mut odd_and_even = [0; 4];
    let mut compared = 0;
    for (source_w, source_h) in [(23, 17), (127, 90), (1, 1), (2, 1), (1, 3)] {
        let pixels = camera(source_w, source_h, source_w == 23);
        for canvas in [(61, 43), (60, 42)] {
            for at in boxes {
                for mask in [
                    SceneMask::None,
                    SceneMask::Circle,
                    SceneMask::Rounded { radius_pct: 24 },
                    SceneMask::Rounded { radius_pct: 0 },
                ] {
                    for case in 0..4 {
                        let format = if case % 2 == 0 {
                            SourcePixelFormat::Bgra
                        } else {
                            SourcePixelFormat::Rgba
                        };
                        let source = RgbaSource {
                            bytes: &pixels,
                            width: source_w,
                            height: source_h,
                            format,
                        };
                        let mut options = options(mask, case >= 2, case == 1 || case == 2);
                        if case == 3 {
                            options.crop = SceneCrop {
                                left: 0.1,
                                top: 0.2,
                                right: 0.05,
                                bottom: 0.0,
                            };
                            options.pan = (0.4, -0.3);
                        }
                        // A black base is only written for a whole canvas.
                        for write_black in [false, true] {
                            if write_black && (mask != SceneMask::None || at.x != 0) {
                                continue;
                            }
                            let name = format!("{source_w}x{source_h} {at:?} {mask:?} case {case}");
                            if let Some(picture) =
                                assert_same(&name, &source, canvas, at, options, write_black, 1)
                            {
                                compared += 1;
                                let found = edges(&picture, canvas.0 as usize, canvas.1 as usize);
                                if source_w == 127 && mask == SceneMask::None && covers(at, canvas)
                                {
                                    for (sum, found) in odd_and_even.iter_mut().zip(found) {
                                        *sum += found;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(compared > 1800, "{compared}");
    // Counted where a camera without see-through pixels covers the canvas.
    assert!(
        odd_and_even.iter().all(|found| *found > 1000),
        "edges on even and odd columns, even and odd rows: {odd_and_even:?}"
    );
}

/// Full camera sizes, split over several tasks. The rows a task keeps belong
/// to it alone, also when the box starts on an odd row.
#[test]
fn a_full_size_camera_gets_the_same_bytes_over_several_tasks() {
    for (source_w, source_h, canvas, at, see_through) in [
        (1280, 720, (1920, 1080), rect(0, 0, 1920, 1080), false),
        (1279, 719, (1001, 701), rect(7, 11, 803, 601), true),
        (1920, 1080, (1280, 720), rect(-31, 5, 643, 701), false),
        (3840, 2160, (961, 541), rect(0, 1, 960, 540), false),
    ] {
        let pixels = camera(source_w, source_h, see_through);
        let source = RgbaSource {
            bytes: &pixels,
            width: source_w,
            height: source_h,
            format: SourcePixelFormat::Bgra,
        };
        for (mask, mirror_x, threads) in [
            (SceneMask::None, false, 4),
            (SceneMask::None, true, 1),
            (SceneMask::Rounded { radius_pct: 24 }, true, 4),
        ] {
            let name = format!("{source_w}x{source_h} {at:?} {mask:?} threads {threads}");
            let options = options(mask, mirror_x, false);
            let picture = assert_same(&name, &source, canvas, at, options, false, threads).unwrap();
            if at.width == 1920 && mask == SceneMask::None {
                let found = edges(&picture, 1920, 1080);
                assert!(
                    found.iter().all(|found| *found > 10_000),
                    "edges on even and odd columns, even and odd rows: {found:?}"
                );
            }
        }
    }
}

/// Every pair of weights, 256 included, against the mix of four texels.
#[test]
fn across_then_down_rounds_like_the_mix_of_four_texels() {
    let quads: [[u8; 16]; 3] = [
        [
            0, 255, 1, 254, 255, 0, 254, 1, 255, 255, 0, 0, 0, 0, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            13, 77, 128, 16, 14, 200, 127, 15, 90, 3, 129, 17, 201, 64, 126, 0,
        ],
    ];
    let tap = |weight| LinearTap {
        first: 0,
        second: 1,
        weight,
    };
    for quad in quads {
        let source = RgbaSource {
            bytes: &quad,
            width: 2,
            height: 2,
            format: SourcePixelFormat::Rgba,
        };
        let texels = quad.as_chunks::<4>().0;
        for across in 0..=256 {
            // Five of the same: four go through the vector loop, one is over.
            let (mut top, mut bottom) = ([0; 20], [0; 20]);
            mix_across(&mut top, &texels[..2], &[tap(across); 5]);
            mix_across(&mut bottom, &texels[2..], &[tap(across); 5]);
            for row in [&top, &bottom] {
                assert!(row.chunks(4).all(|pixel| *pixel == row[..4]), "{across}");
            }
            let (top, bottom) = (&top[..4], &bottom[..4]);
            for down in 0..=256 {
                let mut mixed = [0; 4];
                mix_down(&mut mixed, top, bottom, down);
                let (r, g, b, a) = before::read_source_rgba_linear(&source, tap(across), tap(down));
                assert_eq!(mixed, [r, g, b, a], "weights {across} and {down}");
            }
        }
    }
}

/// The plain loops and the ones the CPU picks give the same rows.
#[test]
fn the_plain_row_loops_match_the_ones_in_use() {
    let camera = camera(301, 2, true);
    let texels = camera.as_chunks::<4>().0;
    let columns: Vec<LinearTap> = (0..517)
        .map(|x| linear_source_tap(x, 0, 517, 0.0, 301.0, 301, x.is_multiple_of(2)).unwrap())
        .collect();
    let mut rows = [(); 4].map(|()| vec![0_u16; columns.len() * 4]);
    mix_across(&mut rows[0], &texels[..301], &columns);
    mix_across_portable(&mut rows[1], &texels[..301], &columns);
    mix_across(&mut rows[2], &texels[301..], &columns);
    mix_across_portable(&mut rows[3], &texels[301..], &columns);
    assert_eq!(rows[0], rows[1]);
    assert_eq!(rows[2], rows[3]);
    for weight in [0, 1, 85, 128, 171, 255, 256] {
        let mut finished = [(); 2].map(|()| vec![0_u8; columns.len() * 4]);
        mix_down(&mut finished[0], &rows[0], &rows[2], weight);
        mix_down_portable(&mut finished[1], &rows[0], &rows[2], weight);
        assert_eq!(finished[0], finished[1], "weight {weight}");
    }
}

/// Every length around the vector loop's four pixels, each pixel with its own
/// texels and weight.
#[test]
fn a_row_of_any_width_mixes_like_the_plain_loop() {
    let camera = camera(97, 1, true);
    let texels = camera.as_chunks::<4>().0;
    for width in 0..=19_u32 {
        for mirror in [false, true] {
            let columns: Vec<LinearTap> = (0..width)
                .map(|x| linear_source_tap(x, 0, width, 0.0, 97.0, 97, mirror).unwrap())
                .collect();
            let mut used = vec![0_u16; columns.len() * 4];
            let mut plain = used.clone();
            mix_across(&mut used, texels, &columns);
            mix_across_portable(&mut plain, texels, &columns);
            assert_eq!(used, plain, "{width} wide, mirrored {mirror}");
        }
    }
}

/// `cargo test --release -p videorc-backend --bins linear_camera_cost -- --ignored --nocapture`
#[test]
#[ignore = "timing probe, run by hand"]
fn linear_camera_cost() {
    let pixels = camera(1920, 1080, false);
    let source = RgbaSource {
        bytes: &pixels,
        width: 1920,
        height: 1080,
        format: SourcePixelFormat::Bgra,
    };
    let mut bytes = vec![0; raw_yuv420p_len(1920, 1080)];
    for (width, height) in [(480, 270), (960, 540), (1280, 720)] {
        let mut frames = Vec::new();
        on_threads(1, || {
            let at = rect(20, 20, width, height);
            let options = options(SceneMask::None, true, false);
            let fit = source_fit(1920, 1080, at, false, options.crop, options.pan).unwrap();
            let draw = (20, 20, 20 + width as usize, 20 + height as usize);
            for _ in 0..200 {
                let started = Instant::now();
                blit_linear_rgba_to_yuv420p(
                    &source,
                    &mut bytes,
                    (1920, 1080),
                    &fit,
                    options,
                    draw,
                    false,
                );
                frames.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        });
        frames.sort_by(f64::total_cmp);
        eprintln!("{width}x{height}: {:.3} ms/frame, one thread", frames[100]);
    }
}
