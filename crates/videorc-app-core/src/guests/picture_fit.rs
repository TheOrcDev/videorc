//! Plan 249 S6 / plan 254 S2: how a picture fills a stage tile
//! (`shared/cloud-presentation-views.ts`'s `fitBox`, `isPortrait`,
//! `personFit`, `portraitCoverBox`, `personPicture`, held to the shared
//! vectors in `protocol-fixtures/cloud-parity-views.json`), and the blurred
//! fill a portrait camera is drawn over (`lib/portrait-fill.ts`).
//!
//! A person's camera covers its tile. A phone held upright sends a portrait
//! camera: it is drawn whole, over a blurred, darkened copy of itself taken
//! from its upper third (where a selfie's face is), as the program page
//! draws it, so the host sees what viewers see.

/// A size in pixels (or canvas units).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

/// A box: a window of the source (`cover`) or a box in the tile (`contain`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileFit {
    Cover,
    Contain,
}

/// `fitBox`: where a `source`-sized picture goes in a `tile`-sized box.
/// `Contain`: the drawn box inside the tile (letterboxed, centred).
/// `Cover`: the window of the source that fills the tile (centred crop).
pub fn fit_box(source: Size, tile: Size, fit: TileFit) -> Option<PictureBox> {
    if source.w <= 0. || source.h <= 0. || tile.w <= 0. || tile.h <= 0. {
        return None;
    }
    if fit == TileFit::Contain {
        let scale = (tile.w / source.w).min(tile.h / source.h);
        let (w, h) = (source.w * scale, source.h * scale);
        return Some(PictureBox {
            x: (tile.w - w) / 2.,
            y: (tile.h - h) / 2.,
            w,
            h,
        });
    }
    if source.w * tile.h > tile.w * source.h {
        let w = (source.h * tile.w) / tile.h;
        return Some(PictureBox {
            x: (source.w - w) / 2.,
            y: 0.,
            w,
            h: source.h,
        });
    }
    let h = (source.w * tile.h) / tile.w;
    Some(PictureBox {
        x: 0.,
        y: (source.h - h) / 2.,
        w: source.w,
        h,
    })
}

/// A picture turns portrait once it is this much taller than wide, and
/// back only when it is square or wider: near square never flickers.
pub const PORTRAIT_ENTER_RATIO: f64 = 1.1;
/// A portrait cover window is centred on this share of the source's height.
pub const PORTRAIT_COVER_CENTRE: f64 = 1. / 3.;

/// `isPortrait`: whether a source of this decoded size is portrait, given
/// what it `was`. A size that is no picture (a track's 2×2 end) changes
/// nothing.
pub fn is_portrait(source: Size, was: bool) -> bool {
    if source.w <= 2. || source.h <= 2. {
        return was;
    }
    if source.h >= source.w * PORTRAIT_ENTER_RATIO {
        return true;
    }
    if source.h <= source.w {
        return false;
    }
    was
}

/// `personFit`: landscape covers, as ever; portrait is drawn whole
/// (`Contain`) over a fill of itself. Returns (fill, fit).
pub fn person_fit(portrait: bool) -> (bool, TileFit) {
    if portrait {
        (true, TileFit::Contain)
    } else {
        (false, TileFit::Cover)
    }
}

/// `portraitCoverBox`: `fit_box`'s cover window, moved up so its centre is
/// on the source's upper third (clamped inside the source).
pub fn portrait_cover_box(source: Size, tile: Size) -> Option<PictureBox> {
    let mut window = fit_box(source, tile, TileFit::Cover)?;
    let top = source.h * PORTRAIT_COVER_CENTRE - window.h / 2.;
    window.y = top.max(0.).min(source.h - window.h);
    Some(window)
}

/// `personPicture`: the fill window (stretched over the tile, blurred and
/// darkened by the caller) or none, the fit, and the picture's box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PersonPicture {
    pub fill: Option<PictureBox>,
    pub fit: TileFit,
    pub picture: PictureBox,
}

pub fn person_picture(source: Size, tile: Size, portrait: bool) -> Option<PersonPicture> {
    let (fill, fit) = person_fit(portrait);
    let picture = fit_box(source, tile, fit)?;
    Some(PersonPicture {
        fill: if fill {
            portrait_cover_box(source, tile)
        } else {
            None
        },
        fit,
        picture,
    })
}

// --- The fill's pixels (`lib/portrait-fill.ts`) ------------------------------

/// How often the fill is drawn again while the camera flows.
pub const PORTRAIT_FILL_INTERVAL_MS: u64 = 1000;
/// The fill is drawn this small, then stretched: that is its blur.
const FILL_LONG_SIDE: f64 = 64.;
const FILL_BLUR_PX: usize = 2;
/// Black over the fill: the picture in front stays the brightest thing.
const FILL_SHADE: f64 = 0.45;

/// A small 4-byte-per-pixel picture (the source's channel order kept).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillPixels {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// `drawPortraitFill`: the fill for a `source_w`×`source_h` picture (4 bytes
/// a pixel, any channel order; alpha is kept opaque) in a tile of this
/// shape: its upper-third cover window, drawn about 64 px on the long side,
/// blurred and shaded. Stretch it over the tile to draw it. `None` while
/// there is no picture.
pub fn portrait_fill(
    pixels: &[u8],
    source_w: u32,
    source_h: u32,
    tile: Size,
) -> Option<FillPixels> {
    let (sw, sh) = (source_w as usize, source_h as usize);
    if sw == 0 || sh == 0 || pixels.len() < sw * sh * 4 {
        return None;
    }
    let window = portrait_cover_box(
        Size {
            w: f64::from(source_w),
            h: f64::from(source_h),
        },
        tile,
    )?;
    let long = tile.w.max(tile.h);
    let width = ((tile.w / long) * FILL_LONG_SIDE).round().max(1.) as usize;
    let height = ((tile.h / long) * FILL_LONG_SIDE).round().max(1.) as usize;
    // Area-average each output pixel over its share of the window: the
    // smoothing the canvas's high-quality scale gives.
    let mut small = vec![0f64; width * height * 3];
    for oy in 0..height {
        let y0 = window.y + window.h * oy as f64 / height as f64;
        let y1 = window.y + window.h * (oy + 1) as f64 / height as f64;
        let (ya, yb) = (y0.floor() as usize, (y1.ceil() as usize).clamp(1, sh));
        for ox in 0..width {
            let x0 = window.x + window.w * ox as f64 / width as f64;
            let x1 = window.x + window.w * (ox + 1) as f64 / width as f64;
            let (xa, xb) = (x0.floor() as usize, (x1.ceil() as usize).clamp(1, sw));
            // Sample at most 8×8 points of a large area: plenty for a blur.
            let ystep = ((yb - ya.min(yb - 1)) / 8).max(1);
            let xstep = ((xb - xa.min(xb - 1)) / 8).max(1);
            let mut sum = [0f64; 3];
            let mut count = 0f64;
            let mut y = ya.min(yb - 1);
            while y < yb {
                let mut x = xa.min(xb - 1);
                while x < xb {
                    let at = (y * sw + x) * 4;
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += f64::from(pixels[at + channel]);
                    }
                    count += 1.;
                    x += xstep;
                }
                y += ystep;
            }
            let at = (oy * width + ox) * 3;
            for channel in 0..3 {
                small[at + channel] = sum[channel] / count.max(1.);
            }
        }
    }
    let blurred = box_blur(&small, width, height, FILL_BLUR_PX);
    let mut out = Vec::with_capacity(width * height * 4);
    for pixel in blurred.as_chunks::<3>().0 {
        for value in pixel {
            out.push((value * (1. - FILL_SHADE)).round().clamp(0., 255.) as u8);
        }
        out.push(255);
    }
    Some(FillPixels {
        width: width as u32,
        height: height as u32,
        pixels: out,
    })
}

/// A separable box blur of `radius`, edges clamped (the canvas's overscan:
/// no faded rim).
fn box_blur(rgb: &[f64], width: usize, height: usize, radius: usize) -> Vec<f64> {
    let pass = |input: &[f64], horizontal: bool| {
        let mut output = vec![0f64; input.len()];
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0f64; 3];
                for d in -(radius as isize)..=(radius as isize) {
                    let (sx, sy) = if horizontal {
                        ((x as isize + d).clamp(0, width as isize - 1) as usize, y)
                    } else {
                        (x, (y as isize + d).clamp(0, height as isize - 1) as usize)
                    };
                    let at = (sy * width + sx) * 3;
                    for channel in 0..3 {
                        sum[channel] += input[at + channel];
                    }
                }
                let at = (y * width + x) * 3;
                for channel in 0..3 {
                    output[at + channel] = sum[channel] / (2 * radius + 1) as f64;
                }
            }
        }
        output
    };
    pass(&pass(rgb, true), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn size(value: &Value) -> Size {
        Size {
            w: value["w"].as_f64().unwrap(),
            h: value["h"].as_f64().unwrap(),
        }
    }

    fn picture_box(value: &Value) -> Option<PictureBox> {
        value.as_object().map(|_| PictureBox {
            x: value["x"].as_f64().unwrap(),
            y: value["y"].as_f64().unwrap(),
            w: value["w"].as_f64().unwrap(),
            h: value["h"].as_f64().unwrap(),
        })
    }

    fn fit(value: &Value) -> TileFit {
        match value.as_str().unwrap() {
            "cover" => TileFit::Cover,
            _ => TileFit::Contain,
        }
    }

    fn close(a: Option<PictureBox>, b: Option<PictureBox>, name: &str) {
        match (a, b) {
            (Some(a), Some(b)) => {
                for (x, y) in [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)] {
                    assert!((x - y).abs() < 1e-9, "{name}: {a:?} != {b:?}");
                }
            }
            (None, None) => {}
            _ => panic!("{name}: {a:?} != {b:?}"),
        }
    }

    fn vectors() -> Value {
        let path = format!(
            "{}/../../protocol-fixtures/cloud-parity-views.json",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn the_fit_matches_the_shared_vectors() {
        let vectors = vectors();
        let fits = vectors["fit"].as_array().unwrap();
        assert!(!fits.is_empty());
        for one in fits {
            let name = one["name"].as_str().unwrap();
            close(
                fit_box(size(&one["source"]), size(&one["tile"]), fit(&one["fit"])),
                picture_box(&one["box"]),
                name,
            );
        }
    }

    #[test]
    fn people_match_the_shared_vectors() {
        let vectors = vectors();
        let people = vectors["person"].as_array().unwrap();
        assert!(!people.is_empty());
        for one in people {
            let name = one["name"].as_str().unwrap();
            let portrait = is_portrait(size(&one["source"]), one["was"].as_bool().unwrap());
            assert_eq!(portrait, one["portrait"].as_bool().unwrap(), "{name}");
            let picture = person_picture(size(&one["source"]), size(&one["tile"]), portrait)
                .expect("a picture");
            assert_eq!(picture.fit, fit(&one["fit"]), "{name}");
            close(picture.fill, picture_box(&one["fill"]), name);
            close(Some(picture.picture), picture_box(&one["picture"]), name);
        }
    }

    /// Ported from `cloud-presentation-views.test.ts`'s plan 254 S2 cases.
    #[test]
    fn a_portrait_camera_is_drawn_whole_and_a_near_square_one_keeps_its_fit() {
        let phone = Size { w: 720., h: 1280. };
        let solo = Size { w: 1920., h: 1080. };
        assert_eq!(person_fit(false), (false, TileFit::Cover));
        assert_eq!(person_fit(true), (true, TileFit::Contain));
        close(
            person_picture(phone, solo, true).map(|p| p.picture),
            Some(PictureBox {
                x: 656.25,
                y: 0.,
                w: 607.5,
                h: 1080.,
            }),
            "phone",
        );
        let window = portrait_cover_box(phone, solo).unwrap();
        assert_eq!(window.h, 405.);
        assert!((window.y + 405. / 2. - 1280. / 3.).abs() < 1e-9);
        assert!(is_portrait(Size { w: 720., h: 1280. }, false));
        assert!(!is_portrait(Size { w: 1280., h: 720. }, true));
        assert!(!is_portrait(Size { w: 480., h: 500. }, false));
        assert!(is_portrait(Size { w: 480., h: 500. }, true));
        assert!(!is_portrait(Size { w: 480., h: 480. }, true));
        assert!(is_portrait(Size { w: 2., h: 2. }, true));
    }

    #[test]
    fn the_fill_is_small_shaded_and_taken_from_the_upper_third() {
        // A 90×160 portrait picture: white on its top half, black below.
        let (w, h) = (90u32, 160u32);
        let mut pixels = Vec::new();
        for y in 0..h {
            for _ in 0..w {
                let v = if y < h / 2 { 255 } else { 0 };
                pixels.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let tile = Size { w: 1920., h: 1080. };
        let fill = portrait_fill(&pixels, w, h, tile).expect("a fill");
        assert_eq!((fill.width, fill.height), (64, 36));
        assert_eq!(fill.pixels.len(), 64 * 36 * 4);
        // The window (90×50.6, centred on y≈53) is mostly white: the top
        // row is the white shaded to 55%, never brighter.
        let top = fill.pixels[0];
        assert_eq!(top, (255. * 0.55f64).round() as u8);
        assert!(
            fill.pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[0] <= 141 && p[3] == 255)
        );
        // No picture: no fill.
        assert_eq!(portrait_fill(&[], 0, 0, tile), None);
        assert_eq!(portrait_fill(&pixels[..10], w, h, tile), None);
    }
}
