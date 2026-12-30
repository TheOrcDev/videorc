//! W211: the green screen on the processor does less work and draws the same
//! bytes. Everything here is compared bit for bit with
//! `keyed_plane_reference`, the code as it was.
use super::keyed_plane_reference as before;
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

    fn unit(&mut self) -> f32 {
        (self.next() % 1024) as f32 / 1023.0
    }
}

/// A person in front of a lit screen: camera noise everywhere, a shadow, a
/// dark mark on the screen (a speck), some see-through capture pixels.
fn camera(width: u32, height: u32, screen: [u8; 3], seed: u32) -> Vec<u8> {
    let mut noise = Noise(seed);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (
                f64::from(x) / f64::from(width),
                f64::from(y) / f64::from(height),
            );
            let edge = 0.3 + 0.05 * (v * 20.0).sin();
            let person = u > edge && u < 1.0 - edge && v > 0.2;
            let mark = (0.1..0.103).contains(&u) && (0.5..0.505).contains(&v);
            let colour = if mark {
                [49, 60, 171]
            } else if person {
                [200, 140, 90]
            } else {
                screen
            };
            let shade = if u < 0.15 { 40 } else { 100 };
            for channel in colour {
                let wobble = (noise.next() % 25) as i32 - 12;
                pixels.push((i32::from(channel) * shade / 100 + wobble).clamp(0, 255) as u8);
            }
            pixels.push(if noise.next().is_multiple_of(997) {
                3
            } else {
                255
            });
        }
    }
    pixels
}

fn spec(key_rgb: [u8; 3], edges: crate::scene_geometry::ChromaKeyEdges) -> ChromaKeySpec {
    ChromaKeySpec {
        key_rgb,
        max_angle_deg: 24.0,
        band_deg: 4.8,
        spill: 0.25,
        edges,
    }
}

const SOME_EDGES: crate::scene_geometry::ChromaKeyEdges = crate::scene_geometry::ChromaKeyEdges {
    left: 0.05,
    top: 0.0,
    right: 0.03,
    bottom: 0.1,
};

fn bits(texels: &[[f32; 4]]) -> Vec<[u32; 4]> {
    texels.iter().map(|t| t.map(f32::to_bits)).collect()
}

fn assert_same_plane(name: &str, now: &KeyedLevelPlane, was: &before::KeyedLevelPlane) {
    assert_eq!((now.width, now.height), (was.width, was.height), "{name}");
    let first = bits(&now.texels)
        .into_iter()
        .zip(bits(&was.texels))
        .position(|(now, was)| now != was);
    assert_eq!(first, None, "{name}: first texel that differs");
}

fn on_threads<T: Send>(threads: usize, run: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
        .install(run)
}

#[test]
fn the_keyed_picture_is_the_same_bit_for_bit() {
    use crate::scene_geometry::ChromaKeyEdges;
    let look = crate::protocol::CameraLook {
        brightness: 0.04,
        contrast: 1.1,
        saturation: 0.85,
    };
    // 1279x719 is the smallest camera shape here that gets the matte.
    for (width, height, levels) in [
        (1279u32, 719u32, 0..=0u32),
        (641, 363, 1..=2),
        (130, 67, 0..=2),
        (5, 3, 0..=2),
        (1, 1, 0..=2),
    ] {
        for (screen, key, edges) in [
            ([35u8, 128, 52], [0u8, 255, 0], ChromaKeyEdges::NONE),
            ([15, 25, 235], [0, 0, 255], SOME_EDGES),
        ] {
            let pixels = camera(width, height, screen, 0x2545_f491);
            let spec = spec(key, edges);
            for format in [SourcePixelFormat::Rgba, SourcePixelFormat::Bgra] {
                if width > 1000 && matches!(format, SourcePixelFormat::Bgra) {
                    continue;
                }
                let source = RgbaSource {
                    bytes: &pixels,
                    width,
                    height,
                    format,
                };
                for level in levels.clone() {
                    let (was, _) =
                        before::KeyedLevelPlane::build_after(&source, &spec, look, level, None);
                    for threads in [1, 4] {
                        let now = on_threads(threads, || {
                            KeyedLevelPlane::build(&source, &spec, look, level)
                        });
                        let name = format!("{width}x{height} level {level}, {threads} threads");
                        assert_same_plane(&name, &now, &was);
                    }
                }
            }
        }
    }
}

/// The matte on its own, at every cell size and with the picture before:
/// small pictures, so the edges matter most.
#[test]
fn the_matte_is_the_same_bit_for_bit_with_and_without_a_picture_before() {
    for (width, height, cell) in [
        (1usize, 1usize, 1usize),
        (5, 3, 1),
        (7, 200, 1),
        (33, 131, 1),
        (64, 65, 2),
        (50, 70, 3),
    ] {
        let mut noise = Noise(7 + width as u32);
        let mut picture = || {
            let count = width * height;
            let luma: Vec<f32> = (0..count).map(|_| noise.unit()).collect();
            let chroma: Vec<[f32; 2]> = (0..count)
                .map(|_| [noise.unit() * 0.1, noise.unit() * 0.1])
                .collect();
            // Mostly screen or person, as a key gives it.
            let alpha: Vec<f32> = (0..count)
                .map(|_| match noise.next() % 4 {
                    0 => noise.unit(),
                    1 => 1.0,
                    _ => 0.0,
                })
                .collect();
            (luma, chroma, alpha)
        };
        let mut was_before: Option<before::ChromaKeyMatte> = None;
        let mut now_before: Option<ChromaKeyMatte> = None;
        for frame in 0..3 {
            let (luma, chroma, alpha) = picture();
            let was = before::ChromaKeyMatte::find_after(
                width,
                height,
                cell,
                |x, y| luma[y * width + x],
                |x, y| chroma[y * width + x],
                |x, y| alpha[y * width + x],
                was_before.as_ref(),
            );
            let now = ChromaKeyMatte::find_after(
                width,
                height,
                cell,
                |x, y| luma[y * width + x],
                |x, y| chroma[y * width + x],
                |x, y| alpha[y * width + x],
                now_before.as_ref(),
                true,
            );
            for y in 0..height {
                for x in 0..width {
                    let guide = luma[y * width + x];
                    assert_eq!(
                        now.alpha_at(x, y, guide).to_bits(),
                        was.alpha_at(x, y, guide).to_bits(),
                        "{width}x{height} cell {cell} frame {frame} at {x},{y}"
                    );
                }
            }
            // On its own, the matte keeps no history and is the same too.
            if frame == 0 {
                let alone = ChromaKeyMatte::find(
                    width,
                    height,
                    cell,
                    |x, y| luma[y * width + x],
                    |x, y| alpha[y * width + x],
                );
                for (index, &guide) in luma.iter().enumerate() {
                    let (x, y) = (index % width, index / width);
                    assert_eq!(
                        alone.alpha_at(x, y, guide).to_bits(),
                        was.alpha_at(x, y, guide).to_bits()
                    );
                }
            }
            (was_before, now_before) = (Some(was), Some(now));
        }
    }
}

/// The speck cleanup alone: widths around 64 cells, where its words end, and
/// patches of every size near every edge.
#[test]
fn the_speck_cleanup_drops_the_same_texels() {
    let mut dropped = 0;
    for (width, height, cell) in [
        (1usize, 1usize, 1usize),
        (6, 40, 1),
        (7, 7, 1),
        // With 3 cells more on each side, 58 fill one word to its last bit.
        (57, 30, 1),
        (58, 30, 1),
        (59, 30, 1),
        (63, 30, 1),
        (64, 30, 1),
        (65, 30, 1),
        (130, 41, 2),
        (200, 90, 1),
        (255, 77, 3),
        (400, 60, 2),
    ] {
        for density in [0u32, 3, 40, 400] {
            let mut noise = Noise(11 + density + width as u32);
            let mut alpha = vec![0.0f32; width * height];
            for _ in 0..(width * height) as u32 * density / 10_000 {
                let (x, y) = (
                    noise.next() as usize % width,
                    noise.next() as usize % height,
                );
                let size = 1 + noise.next() as usize % 8;
                for dy in 0..size.min(height - y) {
                    for dx in 0..size.min(width - x) {
                        alpha[(y + dy) * width + x + dx] = noise.unit();
                    }
                }
            }
            let at = |x: usize, y: usize| alpha[y * width + x];
            let was = before::ChromaKeySpecks::find(width, height, cell, at);
            let now = on_threads(2, || ChromaKeySpecks::find(width, height, cell, at));
            for y in 0..height {
                for x in 0..width {
                    dropped += usize::from(was.drops(x, y));
                    assert_eq!(
                        now.drops(x, y),
                        was.drops(x, y),
                        "{width}x{height} cell {cell} density {density} at {x},{y}"
                    );
                }
            }
        }
    }
    assert!(dropped > 1_000, "the pictures had specks: {dropped}");
}

#[test]
fn the_spill_zone_is_the_same_bit_for_bit() {
    for (width, height, cell) in [
        (1usize, 1usize, 1usize),
        (64, 8, 1),
        (90, 61, 15),
        (131, 77, 7),
    ] {
        let mut noise = Noise(5);
        let alpha: Vec<f32> = (0..width * height).map(|_| noise.unit()).collect();
        let at = |x: usize, y: usize| alpha[y * width + x];
        let was = before::ChromaKeySpillZone::find(width, height, cell, at);
        let now = on_threads(4, || ChromaKeySpillZone::find(width, height, cell, at));
        for y in 0..height {
            for x in 0..width {
                assert_eq!(now.proximity(x, y).to_bits(), was.proximity(x, y).to_bits());
            }
        }
    }
}

/// Every key a streamer can set, a few they can't, against every 8-bit
/// colour on a grid of 5 (with 254 and 255) and neighbourhood means between.
#[test]
fn the_key_judges_every_colour_the_same() {
    let steps: Vec<f64> = (0..=255u32)
        .step_by(5)
        .chain([1, 254])
        .map(f64::from)
        .collect();
    let mut on_the_ramp = 0u32;
    for key_rgb in [
        [0u8, 255, 0],
        [0, 0, 255],
        [35, 128, 52],
        [255, 0, 255],
        [90, 90, 90],
    ] {
        for (max_angle_deg, band_deg) in [
            (0.0, 0.0),
            (24.0, 0.0),
            (24.0, 4.8),
            (60.0, 60.0),
            (150.0, 30.0),
            (170.0, 40.0),
            (200.0, 5.0),
            (-1.0, 3.0),
        ] {
            let spec = ChromaKeySpec {
                max_angle_deg,
                band_deg,
                ..spec(key_rgb, crate::scene_geometry::ChromaKeyEdges::NONE)
            };
            let judge = ChromaKeyJudge::new(&spec);
            for &r in &steps {
                for &g in &steps {
                    for &b in &steps {
                        for rgb in [[r, g, b], [r + 0.38671875, g, b + 0.00390625]] {
                            let was = crate::scene_geometry::chroma_key_alpha_rgb(&spec, rgb);
                            on_the_ramp += u32::from(was > 0 && was < 255);
                            assert_eq!(judge.alpha(rgb), was, "{spec:?} {rgb:?}");
                        }
                    }
                }
            }
        }
    }
    assert!(on_the_ramp > 10_000, "{on_the_ramp}");
}

/// The colour with this CbCr and luma: `key_chroma_and_luma` solved for r, g
/// and b (Cramer's rule).
fn colour_of(cb: f64, cr: f64, luma: f64) -> [f64; 3] {
    let rows = [
        [-43.0, -85.0, 128.0],
        [128.0, -107.0, -21.0],
        [77.0, 150.0, 29.0],
    ];
    let wanted = [cb * 256.0, cr * 256.0, luma * 256.0];
    let determinant = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    std::array::from_fn(|channel| {
        let mut with = rows;
        for (row, value) in with.iter_mut().zip(wanted) {
            row[channel] = value;
        }
        determinant(with) / determinant(rows)
    })
}

/// Colours right at the two limits, where the cosine alone must not decide.
#[test]
fn the_key_judges_the_cones_edge_the_same() {
    for (max_angle_deg, band_deg) in [(24.0f64, 4.8f64), (24.0, 0.0), (0.6, 0.6), (60.0, 60.0)] {
        let spec = ChromaKeySpec {
            max_angle_deg,
            band_deg,
            ..spec([0, 255, 0], crate::scene_geometry::ChromaKeyEdges::NONE)
        };
        let judge = ChromaKeyJudge::new(&spec);
        let (dir_cb, dir_cr) = spec.key_direction().unwrap();
        // 40 units strong at luma 120: past the saturation ramp, so the
        // angle alone decides.
        let at_angle = |angle_deg: f64| {
            let (sin, cos) = angle_deg.to_radians().sin_cos();
            let (cb, cr) = (dir_cb * cos - dir_cr * sin, dir_cb * sin + dir_cr * cos);
            colour_of(cb * 40.0, cr * 40.0, 120.0)
        };
        assert_eq!(judge.alpha(at_angle(max_angle_deg - 1e-3)), 0);
        assert_eq!(judge.alpha(at_angle(max_angle_deg + band_deg + 1e-3)), 255);
        for limit in [max_angle_deg, max_angle_deg + band_deg] {
            for off in [0.0, 1e-15, 1e-12, 1e-10, 1e-9, 1e-8, 1e-7, 1e-6, 1e-3, 0.1] {
                for sign in [-1.0, 1.0] {
                    let rgb = at_angle(limit + sign * off);
                    assert_eq!(
                        judge.alpha(rgb),
                        crate::scene_geometry::chroma_key_alpha_rgb(&spec, rgb),
                        "{max_angle_deg}+{band_deg} at {limit} {sign}{off}"
                    );
                }
            }
        }
    }
}

/// The tap the draw reads the keyed picture with: at 1:1 it skips the mix of
/// four texels, and gives what the mix gave.
#[test]
fn a_tap_on_one_texel_is_that_texel() {
    let (width, height) = (161u32, 91u32);
    let pixels = camera(width, height, [35, 128, 52], 99);
    let source = RgbaSource {
        bytes: &pixels,
        width,
        height,
        format: SourcePixelFormat::Bgra,
    };
    let spec = spec([0, 255, 0], SOME_EDGES);
    let look = crate::protocol::CameraLook::default();
    let plane = KeyedLevelPlane::build(&source, &spec, look, 0);
    let mut one_to_one = 0;
    for weights in [(0u16, 0u16), (0, 77), (128, 0), (255, 255), (1, 1)] {
        for y in 0..height {
            for x in 0..width {
                let tap = |at: u32, len: u32, weight| LinearTap {
                    first: at,
                    second: (at + 1).min(len - 1),
                    weight,
                };
                let (column, row) = (tap(x, width, weights.0), tap(y, height, weights.1));
                let texel = |x: u32, y: u32| plane.texel(x, y);
                let (wx, wy) = (
                    f32::from(column.weight) / 256.0,
                    f32::from(row.weight) / 256.0,
                );
                let mixed: [f32; 4] = std::array::from_fn(|channel| {
                    let top = texel(column.first, row.first)[channel] * (1.0 - wx)
                        + texel(column.second, row.first)[channel] * wx;
                    let bottom = texel(column.first, row.second)[channel] * (1.0 - wx)
                        + texel(column.second, row.second)[channel] * wx;
                    top * (1.0 - wy) + bottom * wy
                });
                let now = plane.sample(column, row);
                one_to_one += u32::from(weights == (0, 0) && now[3] > 0.0);
                assert_eq!(now, mixed, "{x},{y} {weights:?}");
            }
        }
    }
    assert!(one_to_one > 1_000);
}

/// A key's alphas: whole areas of screen and of subject, outlines between
/// them, and some in-between texels and small patches here and there.
fn patchy_alphas(width: usize, height: usize, noise: &mut Noise) -> Vec<f32> {
    let mut alpha = vec![0.0f32; width * height];
    for patch in 0..14 {
        let small = patch % 3 == 2;
        let side = |len: usize, noise: &mut Noise| {
            let most = if small { 4 } else { len };
            let from = noise.next() as usize % len;
            from..(from + 1 + noise.next() as usize % most).min(len)
        };
        let (columns, rows) = (side(width, noise), side(height, noise));
        let value = match patch % 4 {
            3 => 0.0,
            2 => noise.unit(),
            _ => 1.0,
        };
        for y in rows {
            alpha[y * width..][columns.clone()].fill(value);
        }
    }
    alpha
}

/// Where a picture is all screen or all subject the matte skips its sums:
/// the refined alpha is still what they gave, on both sides of every border
/// between the two, for frames on their own and one after another.
#[test]
fn the_matte_skips_only_what_it_knows() {
    let mut known = [0u32; 2];
    for (width, height, cell) in [
        (200usize, 131usize, 1usize),
        (50, 163, 1),
        (97, 17, 1),
        (230, 187, 2),
        (331, 290, 3),
    ] {
        for seed in 1..=12 {
            let mut noise = Noise(seed * 7919);
            let mut was_before: Option<before::ChromaKeyMatte> = None;
            let mut now_before: Option<ChromaKeyMatte> = None;
            for frame in 0..2 {
                let count = width * height;
                let luma: Vec<f32> = (0..count).map(|_| noise.unit()).collect();
                let chroma = vec![[0.05f32, 0.02]; count];
                let alpha = patchy_alphas(width, height, &mut noise);
                let was = before::ChromaKeyMatte::find_after(
                    width,
                    height,
                    cell,
                    |x, y| luma[y * width + x],
                    |x, y| chroma[y * width + x],
                    |x, y| alpha[y * width + x],
                    was_before.as_ref(),
                );
                let alone = ChromaKeyMatte::find(
                    width,
                    height,
                    cell,
                    |x, y| luma[y * width + x],
                    |x, y| alpha[y * width + x],
                );
                let now = ChromaKeyMatte::find_after(
                    width,
                    height,
                    cell,
                    |x, y| luma[y * width + x],
                    |x, y| chroma[y * width + x],
                    |x, y| alpha[y * width + x],
                    now_before.as_ref(),
                    true,
                );
                let mattes: &[&ChromaKeyMatte] = if frame == 0 { &[&now, &alone] } else { &[&now] };
                for matte in mattes {
                    for y in 0..height {
                        let mut covered = 0;
                        for (tile, columns) in matte.runs(y) {
                            assert_eq!(columns.start, covered);
                            covered = columns.end;
                            for x in columns {
                                let guide = luma[y * width + x];
                                let is = matte.alpha_at(x, y, guide);
                                let name =
                                    format!("{width}x{height} cell {cell} seed {seed} at {x},{y}");
                                assert_eq!(
                                    is.to_bits(),
                                    was.alpha_at(x, y, guide).to_bits(),
                                    "{name}"
                                );
                                match tile {
                                    MatteTile::KeyedOut => {
                                        assert_eq!(is, 0.0, "{name}");
                                        known[0] += 1;
                                    }
                                    MatteTile::Kept => {
                                        assert_eq!(is, 1.0, "{name}");
                                        known[1] += 1;
                                    }
                                    MatteTile::Mixed => {}
                                }
                            }
                        }
                        assert_eq!(covered, width);
                    }
                }
                (was_before, now_before) = (Some(was), Some(now));
            }
        }
    }
    assert!(known.iter().all(|&texels| texels > 50_000), "{known:?}");
}

/// A camera with no see-through pixels, as real ones are: the subject's
/// inside is copied and the screen skipped, bit for bit as before.
#[test]
fn an_opaque_cameras_keyed_picture_is_the_same_bit_for_bit() {
    use crate::scene_geometry::ChromaKeyEdges;
    let (width, height) = (1280u32, 720u32);
    let mut pixels = camera(width, height, [35, 128, 52], 0x0bad_cafe);
    for texel in pixels.as_chunks_mut::<4>().0 {
        texel[3] = 255;
    }
    let source = RgbaSource {
        bytes: &pixels,
        width,
        height,
        format: SourcePixelFormat::Bgra,
    };
    let red_first = RgbaSource {
        format: SourcePixelFormat::Rgba,
        ..source
    };
    let plain = crate::protocol::CameraLook::default();
    let graded = crate::protocol::CameraLook {
        brightness: -0.03,
        contrast: 1.2,
        saturation: 1.1,
    };
    for (source, edges, look) in [
        (&red_first, ChromaKeyEdges::NONE, plain),
        (&red_first, SOME_EDGES, graded),
        (&source, ChromaKeyEdges::NONE, plain),
    ] {
        let spec = spec([0, 255, 0], edges);
        for level in [0, 2] {
            let (was, _) = before::KeyedLevelPlane::build_after(source, &spec, look, level, None);
            let now = on_threads(4, || KeyedLevelPlane::build(source, &spec, look, level));
            assert_same_plane(&format!("level {level} {edges:?}"), &now, &was);
        }
    }
}

/// The rows the keyed picture judges are the whole picture's, wherever a band
/// of rows starts.
#[test]
fn a_row_of_judged_colours_is_the_whole_pictures() {
    for (width, height) in [(1u32, 1u32), (2, 7), (3, 4), (67, 41)] {
        let mut noise = Noise(11 + width);
        let bytes: Vec<u8> = (0..width * height * 4)
            .map(|_| match noise.next() % 4 {
                0 => 255,
                _ => noise.next() as u8,
            })
            .collect();
        for format in [SourcePixelFormat::Rgba, SourcePixelFormat::Bgra] {
            let source = RgbaSource {
                bytes: &bytes,
                width,
                height,
                format,
            };
            let whole = KeyJudgedPlane::build(&source);
            for first in 0..height as usize {
                let mut rows = keyed_rows::JudgedRows::starting_at(&source, first);
                for y in first..height as usize {
                    for (x, sum) in rows.row(y).as_chunks::<4>().0.iter().enumerate() {
                        let rgb = match format {
                            SourcePixelFormat::Rgba => [sum[0], sum[1], sum[2]],
                            SourcePixelFormat::Bgra => [sum[2], sum[1], sum[0]],
                        };
                        assert_eq!(
                            rgb.map(|sum| f64::from(sum) / 256.0),
                            whole.rgb(x as u32, y as u32),
                            "{width}x{height} from row {first} at {x},{y}"
                        );
                    }
                }
            }
        }
    }
}

/// Several texels judged at once get the alpha each gets on its own: every
/// key a streamer can set and a few they can't, over colours from the whole
/// cube and close to the key, the floor and grey, in rows of every width.
#[test]
fn a_judged_row_is_every_texel_judged_alone() {
    let mut noise = Noise(0x1234_5678);
    let mut colours: Vec<[u16; 3]> = Vec::new();
    for _ in 0..60_000 {
        colours.push(std::array::from_fn(|_| (noise.next() % 65281) as u16));
    }
    // Around greens, blues and greys of every brightness: where the limits are.
    for _ in 0..140_000 {
        let level = noise.next() % 60_000;
        let reach = 1 + noise.next() % 9_000;
        let lift = noise.next() % 3;
        colours.push(std::array::from_fn(|channel| {
            let lifted = if channel as u32 == lift { reach } else { 0 };
            (level + lifted + noise.next() % 700).min(65_280) as u16
        }));
    }
    let (mut in_between, mut decided) = (0u32, 0u32);
    for key_rgb in [
        [0u8, 255, 0],
        [0, 0, 255],
        [35, 128, 52],
        [255, 0, 255],
        [90, 90, 90],
    ] {
        for (max_angle_deg, band_deg) in [
            (0.0, 0.0),
            (24.0, 0.0),
            (24.0, 4.8),
            (60.0, 60.0),
            (150.0, 30.0),
            (170.0, 40.0),
            (200.0, 5.0),
            (-1.0, 3.0),
        ] {
            let spec = ChromaKeySpec {
                max_angle_deg,
                band_deg,
                ..spec(key_rgb, crate::scene_geometry::ChromaKeyEdges::NONE)
            };
            let judge = ChromaKeyJudge::new(&spec);
            for format in [SourcePixelFormat::Rgba, SourcePixelFormat::Bgra] {
                let mut widths = (1usize..40).cycle();
                let mut left = colours.as_slice();
                while !left.is_empty() {
                    let (row, rest) = left.split_at(widths.next().unwrap().min(left.len()));
                    left = rest;
                    let sums: Vec<u16> = row
                        .iter()
                        .flat_map(|&[r, g, b]| match format {
                            SourcePixelFormat::Rgba => [r, g, b, 65_280],
                            SourcePixelFormat::Bgra => [b, g, r, 65_280],
                        })
                        .collect();
                    let mut alphas = vec![77u8; row.len()];
                    keyed_rows::judge_row(&judge, format, &sums, &mut alphas);
                    for (sums, alpha) in row.iter().zip(alphas) {
                        let rgb = sums.map(|sum| f64::from(sum) / 256.0);
                        let was = crate::scene_geometry::chroma_key_alpha_rgb(&spec, rgb);
                        assert_eq!(alpha, was, "{spec:?} {sums:?}");
                        in_between += u32::from(was > 0 && was < 255);
                        decided += u32::from(was == 0);
                    }
                }
            }
        }
    }
    assert!(
        in_between > 10_000 && decided > 10_000,
        "{in_between} {decided}"
    );
}

/// The rounding of a drawn channel, at and around every half.
#[test]
fn a_channel_rounds_as_the_library_rounds() {
    for whole in -2..=258 {
        for off in [0.0f32, 0.25, 0.5, 0.75] {
            let value = whole as f32 + off;
            for value in [value.next_down(), value, value.next_up()] {
                assert_eq!(
                    round_to_u8(value),
                    value.round().clamp(0.0, 255.0) as u8,
                    "{value}"
                );
            }
        }
    }
    assert_eq!(round_to_u8(f32::NAN), 0);
}

/// `cargo test -p videorc-backend keyed_camera_cost -- --ignored --nocapture`
#[test]
#[ignore = "a timing, not a check"]
fn keyed_camera_cost() {
    let (width, height) = (1920u32, 1080u32);
    let pixels = camera(width, height, [35, 128, 52], 3);
    let source = RgbaSource {
        bytes: &pixels,
        width,
        height,
        format: SourcePixelFormat::Bgra,
    };
    let spec = spec([0, 255, 0], crate::scene_geometry::ChromaKeyEdges::NONE);
    for level in [2, 0] {
        for threads in [1, 4] {
            on_threads(threads, || {
                let mut best = std::time::Duration::MAX;
                for _ in 0..25 {
                    let start = std::time::Instant::now();
                    std::hint::black_box(KeyedLevelPlane::build(
                        &source,
                        &spec,
                        crate::protocol::CameraLook::default(),
                        level,
                    ));
                    best = best.min(start.elapsed());
                }
                println!("level {level}, {threads} threads: {best:?}");
            });
        }
    }
}
