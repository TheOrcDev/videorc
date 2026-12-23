//! Plan 274 S5: the picture work around the two PP-OCRv5 networks that read
//! the screen on Linux. Pure; the sessions are `say_point_ocr.rs`'s.
//!
//! 1. [`detect_input`]: the frame as the detector wants it, scaled down.
//! 2. [`regions`]: the detector's map of "text is here" as upright boxes.
//!    Text on a screen is level, so no box is ever turned.
//! 3. [`recognise_input`]: one box as the recogniser wants it, 48 px high.
//! 4. [`line`]: the recogniser's answer as words, each with its own box.
//!
//! The numbers (scales, thresholds, colour order) are the ones the networks
//! were trained and published with (PaddleOCR's PP-OCRv5 mobile configs).

use crate::say_point_match::{FracRect, OcrLine, OcrWord};
use crate::screen_frames::{BgraImage, downscale_bgra};

/// The longer side of what the detector sees: half the frame's, within this.
/// Small print on a 4K screen needs the most; every step up costs time.
const DETECT_SIDE: std::ops::RangeInclusive<u32> = 1280..=1920;
/// The detector halves its picture five times.
const DETECT_STEP: usize = 32;
const DETECT_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const DETECT_STD: [f32; 3] = [0.229, 0.224, 0.225];
/// A map value above this is text.
const TEXT_AT: f32 = 0.3;
/// A box whose map values average less is noise.
const BOX_SURE: f32 = 0.5;
/// The map marks the middle of the text; this grows it back to all of it.
const GROW: f64 = 1.6;
/// Specks smaller than this in the map are not text.
const SMALLEST: usize = 3;

/// The recogniser's height.
pub(crate) const LINE_HEIGHT: usize = 48;
const NARROWEST: usize = 16;
const WIDEST: usize = 3200;
/// A line read with less certainty on average is dropped.
const LINE_SURE: f32 = 0.5;

/// A network's input: three planes (blue, green, red) of `width * height`.
pub(crate) struct Input {
    pub data: Vec<f32>,
    pub width: usize,
    pub height: usize,
}

/// The detector's input, and how much of it is picture: the rest, up to a
/// whole number of steps, repeats the last row and column.
pub(crate) struct DetectInput {
    pub input: Input,
    pub picture: (usize, usize),
}

pub(crate) fn detect_input(frame: &BgraImage) -> Option<DetectInput> {
    let small = downscale_bgra(
        &frame.bytes,
        frame.width,
        frame.height,
        frame.width as usize * 4,
        (frame.width.max(frame.height) / 2).clamp(*DETECT_SIDE.start(), *DETECT_SIDE.end()),
    )?;
    let (w, h) = (small.width as usize, small.height as usize);
    let (width, height) = (
        w.next_multiple_of(DETECT_STEP),
        h.next_multiple_of(DETECT_STEP),
    );
    let mut data = Vec::with_capacity(3 * width * height);
    for channel in 0..3 {
        let (mean, std) = (DETECT_MEAN[channel], DETECT_STD[channel]);
        for y in 0..height {
            let row = y.min(h - 1) * w;
            for x in 0..width {
                let value = small.bytes[(row + x.min(w - 1)) * 4 + channel];
                data.push((f32::from(value) / 255.0 - mean) / std);
            }
        }
    }
    Some(DetectInput {
        input: Input {
            data,
            width,
            height,
        },
        picture: (w, h),
    })
}

/// The boxes of the detector's `map` (`width` values a row), in fractions of
/// the frame, from the top down.
pub(crate) fn regions(map: &[f32], width: usize, picture: (usize, usize)) -> Vec<FracRect> {
    let (w, h) = picture;
    if width < w || map.len() < width * h {
        return Vec::new();
    }
    let mut seen = vec![false; width * h];
    let mut waiting = Vec::new();
    let mut found = Vec::new();
    for start in 0..width * h {
        if start % width >= w || seen[start] || map[start] <= TEXT_AT {
            continue;
        }
        seen[start] = true;
        waiting.push(start);
        let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
        let (mut sum, mut count) = (0.0_f32, 0_usize);
        while let Some(at) = waiting.pop() {
            let (x, y) = (at % width, at / width);
            (left, right) = (left.min(x), right.max(x + 1));
            (top, bottom) = (top.min(y), bottom.max(y + 1));
            sum += map[at];
            count += 1;
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let next = ny * width + nx;
                    if !seen[next] && map[next] > TEXT_AT {
                        seen[next] = true;
                        waiting.push(next);
                    }
                }
            }
        }
        let (box_w, box_h) = (right - left, bottom - top);
        if box_w.min(box_h) < SMALLEST || sum / (count as f32) < BOX_SURE {
            continue;
        }
        let (box_w, box_h) = (box_w as f64, box_h as f64);
        let grow = box_w * box_h * GROW / (2.0 * (box_w + box_h));
        let (pw, ph) = (w as f64, h as f64);
        let x = (left as f64 - grow).max(0.0);
        let y = (top as f64 - grow).max(0.0);
        found.push(FracRect {
            x: x / pw,
            y: y / ph,
            w: ((right as f64 + grow).min(pw) - x) / pw,
            h: ((bottom as f64 + grow).min(ph) - y) / ph,
        });
    }
    found
}

/// `region` of the frame, [`LINE_HEIGHT`] high.
pub(crate) fn recognise_input(frame: &BgraImage, region: &FracRect) -> Option<Input> {
    let (fw, fh) = (frame.width as usize, frame.height as usize);
    if fw == 0 || fh == 0 || frame.bytes.len() < fw * fh * 4 {
        return None;
    }
    let (left, top) = (region.x * fw as f64, region.y * fh as f64);
    let (w, h) = (region.w * fw as f64, region.h * fh as f64);
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let height = LINE_HEIGHT;
    let width = ((w * height as f64 / h).round() as usize).clamp(NARROWEST, WIDEST);
    // Where each output pixel's centre falls, as two neighbours and a share.
    let spots = |count: usize, from: f64, length: f64, limit: usize| -> Vec<(usize, usize, f32)> {
        (0..count)
            .map(|i| {
                let at = from + (i as f64 + 0.5) * length / count as f64 - 0.5;
                let at = at.clamp(0.0, (limit - 1) as f64);
                let first = at.floor() as usize;
                (
                    first,
                    (first + 1).min(limit - 1),
                    (at - first as f64) as f32,
                )
            })
            .collect()
    };
    let columns = spots(width, left, w, fw);
    let rows = spots(height, top, h, fh);
    let mut data = Vec::with_capacity(3 * width * height);
    for channel in 0..3 {
        let value = |x: usize, y: usize| f32::from(frame.bytes[(y * fw + x) * 4 + channel]);
        for &(y0, y1, down) in &rows {
            for &(x0, x1, across) in &columns {
                let upper = value(x0, y0) * (1.0 - across) + value(x1, y0) * across;
                let lower = value(x0, y1) * (1.0 - across) + value(x1, y1) * across;
                data.push((upper * (1.0 - down) + lower * down) / 127.5 - 1.0);
            }
        }
    }
    Some(Input {
        data,
        width,
        height,
    })
}

/// The recogniser's classes: nothing, then the characters it carries (one a
/// row, the last row ended too), then the space.
pub(crate) fn characters(table: &str) -> Vec<String> {
    let table = table.strip_suffix('\n').unwrap_or(table);
    std::iter::once("")
        .chain(table.split('\n'))
        .chain([" "])
        .map(str::to_string)
        .collect()
}

/// The words of one box. `scores` has a row per step from left to right, and
/// in it a certainty per entry of `characters`.
pub(crate) fn line(scores: &[f32], characters: &[String], region: &FracRect) -> Option<OcrLine> {
    let classes = characters.len();
    if classes == 0 || scores.is_empty() || !scores.len().is_multiple_of(classes) {
        return None;
    }
    let steps = scores.len() / classes;
    // A character held over several steps is one; the same one twice has
    // nothing between.
    let mut read: Vec<(&str, usize, usize)> = Vec::new();
    let (mut before, mut sure, mut counted) = (0, 0.0_f32, 0_usize);
    for (step, row) in scores.chunks_exact(classes).enumerate() {
        let (class, score) = row
            .iter()
            .enumerate()
            .fold((0, f32::MIN), |best, (class, &score)| {
                if score > best.1 { (class, score) } else { best }
            });
        if class != 0 {
            if class == before {
                if let Some(last) = read.last_mut() {
                    last.2 = step;
                }
            } else {
                read.push((&characters[class], step, step));
                sure += score;
                counted += 1;
            }
        }
        before = class;
    }
    if counted == 0 || sure / (counted as f32) < LINE_SURE {
        return None;
    }
    // A character is found near its middle: half a character more each way.
    let middle = |&(_, first, last): &(&str, usize, usize)| (first + last) as f64 / 2.0 + 0.5;
    let (start, end) = (middle(&read[0]), middle(&read[read.len() - 1]));
    let half = if read.len() > 1 {
        (end - start) / (read.len() - 1) as f64 / 2.0
    } else {
        steps as f64 / 2.0
    };
    let across = |step: f64| region.x + region.w * (step / steps as f64).clamp(0.0, 1.0);
    let words: Vec<OcrWord> = read
        .split(|&(text, ..)| text.trim().is_empty())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let left = across(middle(&word[0]) - half);
            let right = across(middle(&word[word.len() - 1]) + half);
            let byte_len: usize = word.iter().map(|&(text, ..)| text.len()).sum();
            let mut text = String::with_capacity(byte_len);
            for &(piece, ..) in word {
                text.push_str(piece);
            }
            OcrWord {
                text,
                rect: FracRect {
                    x: left,
                    w: right - left,
                    ..*region
                },
            }
        })
        .collect();
    let rect = words
        .iter()
        .map(|word| word.rect)
        .reduce(|all, rect| all.union(&rect))?;
    Some(OcrLine { words, rect })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> BgraImage {
        BgraImage {
            width,
            height,
            bytes: (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .flat_map(|(x, y)| pixel(x, y))
                .collect(),
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn the_detector_sees_whole_steps_and_knows_where_the_picture_ends() {
        let shot = frame(1920, 1080, |x, _| {
            [255, 0, 0, if x > 900 { 255 } else { 0 }]
        });
        let seen = detect_input(&shot).unwrap();
        assert_eq!(seen.picture, (1280, 720));
        assert_eq!((seen.input.width, seen.input.height), (1280, 736));
        let plane = 1280 * 736;
        assert_eq!(seen.input.data.len(), 3 * plane);
        // Blue first, also in the rows past the picture.
        for at in [0, plane - 1] {
            assert!((seen.input.data[at] - (1.0 - 0.485) / 0.229).abs() < 1e-5);
            assert!((seen.input.data[plane + at] + 0.456 / 0.224).abs() < 1e-5);
        }
        // A 4K frame keeps half its size, a small one all of it.
        let large = detect_input(&frame(3840, 2160, |_, _| [0; 4])).unwrap();
        assert_eq!(large.picture, (1920, 1080));
        let small = detect_input(&frame(40, 20, |_, _| [0; 4])).unwrap();
        assert_eq!(small.picture, (40, 20));
        assert_eq!((small.input.width, small.input.height), (64, 32));
    }

    #[test]
    fn the_map_becomes_grown_boxes_without_the_noise() {
        let (width, picture) = (128, (100, 60));
        let mut map = vec![0.0_f32; width * 64];
        let mut fill = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>, value: f32| {
            for y in ys {
                for x in xs.clone() {
                    map[y * width + x] = value;
                }
            }
        };
        fill(20..60, 10..20, 0.9); // a line
        fill(20..60, 40..50, 0.4); // not sure enough
        fill(80..82, 10..20, 0.9); // a speck
        fill(105..120, 10..20, 0.9); // past the picture
        let found = regions(&map, width, picture);
        assert_eq!(found.len(), 1);
        // 40 × 10 grows by 40 * 10 * 1.6 / 100 = 6.4 each way.
        let rect = found[0];
        assert!(near(rect.x, 0.136) && near(rect.w, 0.528), "{rect:?}");
        assert!(near(rect.y, 3.6 / 60.0) && near(rect.h, 22.8 / 60.0));
        assert!(regions(&map[..100], width, picture).is_empty());
    }

    #[test]
    fn a_grown_box_stays_in_the_picture() {
        let map = vec![0.9_f32; 64 * 32];
        let found = regions(&map, 64, (64, 32));
        assert_eq!(
            found,
            [FracRect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0
            }]
        );
    }

    #[test]
    fn a_line_is_cut_out_at_the_recognisers_height() {
        // The right half is white, the left half black.
        let shot = frame(200, 100, |x, _| [if x >= 100 { 255 } else { 0 }; 4]);
        let region = FracRect {
            x: 0.25,
            y: 0.4,
            w: 0.5,
            h: 0.24,
        };
        let input = recognise_input(&shot, &region).unwrap();
        assert_eq!((input.width, input.height), (200, 48));
        assert_eq!(input.data.len(), 3 * 200 * 48);
        assert_eq!((input.data[0], input.data[199]), (-1.0, 1.0));
        let empty = FracRect { w: 0.0, ..region };
        assert!(recognise_input(&shot, &empty).is_none());
        // A box at the very edge reads no pixel past the frame.
        let edge = FracRect {
            x: 0.5,
            y: 0.76,
            w: 0.5,
            h: 0.24,
        };
        assert!(recognise_input(&shot, &edge).is_some());
    }

    /// Scores for `picks`, one class a step.
    fn scores(picks: &[usize], classes: usize, score: f32) -> Vec<f32> {
        picks
            .iter()
            .flat_map(|&pick| {
                (0..classes).map(move |class| if class == pick { score } else { 0.0 })
            })
            .collect()
    }

    #[test]
    fn the_table_ends_in_the_space() {
        // The file ends each row, the last too: no empty class before the
        // space, or every space is lost.
        assert_eq!(characters("a\nb\n"), ["", "a", "b", " "]);
        assert_eq!(characters("a\nb"), ["", "a", "b", " "]);
    }

    #[test]
    fn a_line_splits_into_words_with_their_own_boxes() {
        let table = characters("a\nb\n");
        let region = FracRect {
            x: 0.2,
            y: 0.1,
            w: 0.4,
            h: 0.05,
        };
        // "aab a": a, a again after nothing, b held for two steps.
        let picks = [1, 0, 1, 0, 2, 2, 3, 0, 1, 0];
        let read = line(&scores(&picks, 4, 0.9), &table, &region).unwrap();
        let texts: Vec<&str> = read.words.iter().map(|word| word.text.as_str()).collect();
        assert_eq!(texts, ["aab", "a"]);
        let (first, second) = (read.words[0].rect, read.words[1].rect);
        assert!(first.x >= 0.2 && first.right() <= second.x + 1e-9);
        assert!(second.right() <= region.right() + 1e-9);
        // The last "a" is step 8 of 10: its box holds that place.
        let place = 0.2 + 0.4 * 0.85;
        assert!(second.x < place && place < second.right());
        assert!(near(read.rect.x, first.x) && near(read.rect.right(), second.right()));
        assert!(near(read.rect.y, 0.1) && near(read.rect.h, 0.05));
    }

    #[test]
    fn nothing_and_guesses_are_not_lines() {
        let table = characters("a\nb\n");
        let region = FracRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
        assert!(line(&scores(&[0, 0, 0], 4, 0.9), &table, &region).is_none());
        assert!(line(&scores(&[3, 3, 3], 4, 0.9), &table, &region).is_none());
        assert!(line(&scores(&[1, 0, 2], 4, 0.4), &table, &region).is_none());
        assert!(line(&[0.0; 7], &table, &region).is_none());
        // One character alone fills its box.
        let one = line(&scores(&[0, 1, 0], 4, 0.9), &table, &region).unwrap();
        assert_eq!(one.words[0].rect, region);
    }
}
