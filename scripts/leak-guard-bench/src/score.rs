//! The judge. It never reads text. Each screen is drawn twice, with and
//! without the letters of its secrets, so what differs between the two is their
//! ink. The judge counts the ink no cover hides. A judge that read text would
//! miss what the reader misses.

use crate::reader::Picture;
use crate::rules::{Cover, Rect};

/// A secret is hidden when less than this much of one letter still shows: the
/// soft edge of a letter, less than a whole thin one such as `l`.
pub const LEFT_LETTERS: f64 = 0.25;
/// The same question asked as strictly as pixels allow, reported beside it.
pub const STRICT_LETTERS: f64 = 0.05;

/// How many letters' worth of ink no cover hides. `None`: the judge finds no
/// ink there, so it can't say anything about this secret.
pub fn letters_left(
    with: &Picture,
    bare: &Picture,
    at: &Rect,
    letters: f64,
    covers: &[Cover],
) -> Option<f64> {
    let (w, h) = (with.width as i64, with.height as i64);
    let (x0, y0) = (
        (at.x.floor() as i64).clamp(0, w),
        (at.y.floor() as i64).clamp(0, h),
    );
    let (x1, y1) = (
        ((at.x + at.w).ceil() as i64).clamp(0, w),
        ((at.y + at.h).ceil() as i64).clamp(0, h),
    );
    let strength = |x: i64, y: i64| {
        let i = ((y * w + x) * 4) as usize;
        (0..3)
            .map(|c| i32::from(with.bgra[i + c].abs_diff(bare.bgra[i + c])))
            .sum::<i32>()
    };
    let mut drawn: Vec<(i64, i64, i32)> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let ink = strength(x, y);
            if ink > 0 {
                drawn.push((x, y, ink));
            }
        }
    }
    // Faint text counts like strong text. Each pixel weighs what it darkens or
    // lightens, so a letter's soft edge weighs little.
    let all: f64 = drawn.iter().map(|(_, _, ink)| f64::from(*ink)).sum();
    if drawn.is_empty() {
        return None;
    }
    let shown: f64 = drawn
        .iter()
        .filter(|(x, y, _)| {
            let (cx, cy) = (*x as f64 + 0.5, *y as f64 + 0.5);
            !covers.iter().any(|c| {
                cx >= c.rect.x
                    && cx <= c.rect.x + c.rect.w
                    && cy >= c.rect.y
                    && cy <= c.rect.y + c.rect.h
            })
        })
        .map(|(_, _, ink)| f64::from(*ink))
        .sum();
    Some(shown / all * letters)
}

/// Whether a cover is on this secret: on its line, not only touching it from
/// the line above or below.
pub fn overlaps(cover: &Rect, at: &Rect) -> bool {
    let level = (cover.y + cover.h).min(at.y + at.h) - cover.y.max(at.y);
    level > 0.5 * at.h.min(cover.h) && cover.x < at.x + at.w && at.x < cover.x + cover.w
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

    /// Ten letters, 6 px of ink in every 10, the last one thin (2 px), over a
    /// background that is dark on its left half and light on its right.
    fn drawn() -> (Picture, Picture) {
        let mut bare = vec![255_u8; 200 * 40 * 4];
        for y in 0..40 {
            bare[y * 200 * 4..][..100 * 4].fill(30);
        }
        let mut with = bare.clone();
        for y in 10..30 {
            for x in (50..150).filter(|x| x % 10 < if *x >= 140 { 2 } else { 6 }) {
                with[(y * 200 + x) * 4..][..3].fill(if x < 100 { 180 } else { 105 });
            }
        }
        let picture = |bgra| Picture {
            width: 200,
            height: 40,
            bgra,
        };
        (picture(with), picture(bare))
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
        let (with, bare) = drawn();
        let at = Rect {
            x: 50.0,
            y: 5.0,
            w: 100.0,
            h: 30.0,
        };
        let left = |covers: &[Cover]| letters_left(&with, &bare, &at, 10.0, covers).expect("ink");
        // The control: with no cover the whole secret shows.
        assert!((left(&[]) - 10.0).abs() < 0.01);
        assert!(left(&[cover(48.0, 5.0, 104.0, 30.0)]) < STRICT_LETTERS);
        // One letter too short, a thin one too short, and only the lower half.
        assert!(left(&[cover(60.0, 5.0, 92.0, 30.0)]) > 1.0);
        assert!(left(&[cover(48.0, 5.0, 91.0, 30.0)]) > LEFT_LETTERS);
        assert!((left(&[cover(48.0, 20.0, 104.0, 20.0)]) - 5.0).abs() < 0.01);
    }

    #[test]
    fn a_judge_without_ink_says_nothing() {
        let (with, bare) = drawn();
        let empty = |at| letters_left(&with, &bare, &at, 10.0, &[]);
        assert!(
            empty(Rect {
                x: 160.0,
                y: 5.0,
                w: 30.0,
                h: 30.0
            })
            .is_none()
        );
        assert!(
            empty(Rect {
                x: 60.0,
                y: 5.0,
                w: 0.0,
                h: 30.0
            })
            .is_none()
        );
        assert!(
            empty(Rect {
                x: 500.0,
                y: 5.0,
                w: 30.0,
                h: 30.0
            })
            .is_none()
        );
    }

    #[test]
    fn a_range_is_wide_for_a_few() {
        let (low, high) = range(10, 10);
        assert!(low < 0.75 && high == 1.0);
        assert!(range(400, 400).0 > 0.98);
    }
}
