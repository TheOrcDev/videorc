//! The judge. It never reads text: it knows where each secret was drawn, finds
//! the ink there in the picture, and counts what no cover hides. A judge that
//! read text would miss what the reader misses.

use crate::reader::Picture;
use crate::rules::{Cover, Rect};

/// A secret is hidden when less than this much of one letter still shows.
pub const LEFT_LETTERS: f64 = 0.5;

/// How many letters' worth of ink no cover hides.
pub fn letters_left(picture: &Picture, at: &Rect, letters: f64, covers: &[Cover]) -> f64 {
    let (w, h) = (picture.width as i64, picture.height as i64);
    let (x0, y0) = (
        (at.x.floor() as i64).clamp(0, w),
        (at.y.floor() as i64).clamp(0, h),
    );
    let (x1, y1) = (
        ((at.x + at.w).ceil() as i64).clamp(0, w),
        ((at.y + at.h).ceil() as i64).clamp(0, h),
    );
    let px = |x: i64, y: i64| {
        let i = ((y * w + x) * 4) as usize;
        [picture.bgra[i], picture.bgra[i + 1], picture.bgra[i + 2]].map(i32::from)
    };
    // The background is the colour there is most of.
    let mut seen = std::collections::HashMap::new();
    for y in y0..y1 {
        for x in x0..x1 {
            *seen.entry(px(x, y).map(|v| v / 8)).or_insert(0_u32) += 1;
        }
    }
    let Some((back, _)) = seen.into_iter().max_by_key(|(_, n)| *n) else {
        return 0.0;
    };
    let back = back.map(|v| v * 8 + 4);
    let far = |x: i64, y: i64| {
        px(x, y)
            .iter()
            .zip(back)
            .map(|(a, b)| (a - b).abs())
            .sum::<i32>()
    };
    let most = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .map(|(x, y)| far(x, y))
        .max()
        .unwrap_or(0);
    let (mut ink, mut shown) = (0.0, 0.0);
    for y in y0..y1 {
        for x in x0..x1 {
            let strength = far(x, y);
            // Faint text counts like strong text: a third of the strongest.
            if strength * 3 < most || strength < 24 {
                continue;
            }
            ink += 1.0;
            let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
            let hidden = covers.iter().any(|c| {
                cx >= c.rect.x
                    && cx <= c.rect.x + c.rect.w
                    && cy >= c.rect.y
                    && cy <= c.rect.y + c.rect.h
            });
            if !hidden {
                shown += 1.0;
            }
        }
    }
    if ink == 0.0 {
        letters
    } else {
        shown / ink * letters
    }
}

pub fn overlaps(cover: &Rect, at: &Rect) -> bool {
    cover.x < at.x + at.w
        && at.x < cover.x + cover.w
        && cover.y < at.y + at.h
        && at.y < cover.y + cover.h
}

/// The 95 % range for `hits` of `of` (Wilson).
pub fn range(hits: usize, of: usize) -> (f64, f64) {
    if of == 0 {
        return (0.0, 1.0);
    }
    let (n, p, z) = (of as f64, hits as f64 / of as f64, 1.96_f64);
    let middle = p + z * z / (2.0 * n);
    let side = z * (p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt();
    let scale = 1.0 + z * z / n;
    (
        ((middle - side) / scale).max(0.0),
        ((middle + side) / scale).min(1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Rule;

    /// Ten letters: 6 px of ink in every 10, on white.
    fn drawn() -> Picture {
        let mut bgra = vec![255_u8; 200 * 40 * 4];
        for y in 10..30 {
            for x in (50..150).filter(|x| x % 10 < 6) {
                bgra[(y * 200 + x) * 4..][..3].fill(20);
            }
        }
        Picture {
            width: 200,
            height: 40,
            bgra,
        }
    }

    fn cover(x: f64, y: f64, w: f64, h: f64) -> Cover {
        Cover {
            rect: Rect { x, y, w, h },
            rule: Rule::Shape,
            text: String::new(),
        }
    }

    #[test]
    fn the_judge_sees_what_is_left() {
        let at = Rect {
            x: 50.0,
            y: 5.0,
            w: 100.0,
            h: 30.0,
        };
        let left = |covers: &[Cover]| letters_left(&drawn(), &at, 10.0, covers);
        // The control: with no cover the whole secret shows.
        assert!((left(&[]) - 10.0).abs() < 0.01);
        assert!(left(&[cover(48.0, 5.0, 104.0, 30.0)]) < LEFT_LETTERS);
        // One letter too short, and one that hides only the lower half.
        assert!((left(&[cover(60.0, 5.0, 92.0, 30.0)]) - 1.0).abs() < 0.01);
        assert!((left(&[cover(48.0, 20.0, 104.0, 20.0)]) - 5.0).abs() < 0.01);
    }

    #[test]
    fn a_range_is_wide_for_a_few() {
        let (low, high) = range(10, 10);
        assert!(low < 0.75 && high == 1.0);
        assert!(range(400, 400).0 > 0.98);
    }
}
