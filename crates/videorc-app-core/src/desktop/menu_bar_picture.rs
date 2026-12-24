//! What the menu bar item draws (plan 265 D5): Videorc's mark, the same in
//! every state, with a red dot beside it while recording and red waves around
//! it while on air. Points with the origin at the top left; AppKit's side is
//! `apps/videorc/src/platform/macos/status_item.rs`.

use super::status_item::StatusItemIcon;

/// The brand file the mark is drawn from.
const MARK_SVG: &str = include_str!("../../../../assets/brand/menu-bar/videorc-mark.svg");

/// The mark's own size, and every picture's height.
pub const MARK_SIZE: f64 = 18.0;

pub type Point = (f64, f64);

/// One step of the mark's outline. Fill it even-odd: the eyes and the tusks
/// are holes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathStep {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

/// What is drawn in red beside the mark. The shapes differ, so the state is
/// never colour alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RedShape {
    Dot {
        center: Point,
        radius: f64,
    },
    /// A round-ended line along a circle, from one angle to the other
    /// (degrees).
    Wave {
        center: Point,
        radius: f64,
        from: f64,
        to: f64,
        width: f64,
    },
}

/// One state's picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuBarPicture {
    pub width: f64,
    /// How far from the left the mark starts.
    pub mark_x: f64,
    /// Empty while nothing runs: the picture is a template then.
    pub red: &'static [RedShape],
}

pub fn picture(icon: StatusItemIcon) -> MenuBarPicture {
    match icon {
        StatusItemIcon::Idle => MenuBarPicture {
            width: MARK_SIZE,
            mark_x: 0.0,
            red: &[],
        },
        // The free corner under the right ear.
        StatusItemIcon::Recording => MenuBarPicture {
            width: 20.0,
            mark_x: 0.0,
            red: &[RedShape::Dot {
                center: (17.0, 14.5),
                radius: 2.5,
            }],
        },
        StatusItemIcon::OnAir => MenuBarPicture {
            width: 26.0,
            mark_x: 4.0,
            red: &WAVES,
        },
    }
}

const WAVES: [RedShape; 2] = [wave(-32.0, 32.0), wave(148.0, 212.0)];

const fn wave(from: f64, to: f64) -> RedShape {
    RedShape::Wave {
        center: (13.0, 8.5),
        radius: 11.2,
        from,
        to,
        width: 1.5,
    }
}

/// The mark's outline, read from the brand file.
pub fn mark() -> Vec<PathStep> {
    let path = MARK_SVG
        .split_once(" d=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map_or("", |(path, _)| path);
    parse(path).expect("the brand file's path is checked by this module's tests")
}

/// An SVG path of absolute `M`, `L`, `C` and `Z` commands; `None` for
/// anything else.
fn parse(path: &str) -> Option<Vec<PathStep>> {
    let mut steps = Vec::new();
    let mut rest = path.trim();
    while let Some(command) = rest.chars().next() {
        let after = rest.get(1..)?;
        let end = after
            .find(|c: char| c.is_ascii_alphabetic())
            .unwrap_or(after.len());
        let numbers = after[..end]
            .split_ascii_whitespace()
            .map(|number| number.parse().ok())
            .collect::<Option<Vec<f64>>>()?;
        steps.push(match (command, numbers.as_slice()) {
            ('M', &[x, y]) => PathStep::Move((x, y)),
            ('L', &[x, y]) => PathStep::Line((x, y)),
            ('C', &[ax, ay, bx, by, x, y]) => PathStep::Curve((ax, ay), (bx, by), (x, y)),
            ('Z', &[]) => PathStep::Close,
            _ => return None,
        });
        rest = &after[end..];
    }
    Some(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICONS: [StatusItemIcon; 3] = [
        StatusItemIcon::Idle,
        StatusItemIcon::Recording,
        StatusItemIcon::OnAir,
    ];

    fn mark_points() -> Vec<Point> {
        mark()
            .into_iter()
            .flat_map(|step| match step {
                PathStep::Move(to) | PathStep::Line(to) => vec![to],
                PathStep::Curve(a, b, to) => vec![a, b, to],
                PathStep::Close => vec![],
            })
            .collect()
    }

    #[test]
    fn the_brand_file_reads_as_a_head_two_eyes_and_a_mouth() {
        let steps = mark();
        let moves = steps
            .iter()
            .filter(|step| matches!(step, PathStep::Move(_)))
            .count();
        let closes = steps
            .iter()
            .filter(|step| matches!(step, PathStep::Close))
            .count();
        assert_eq!((moves, closes), (4, 4));
        for (x, y) in mark_points() {
            assert!((0.0..=MARK_SIZE).contains(&x), "x {x}");
            assert!((0.0..=MARK_SIZE).contains(&y), "y {y}");
        }
    }

    #[test]
    fn only_absolute_commands_are_read() {
        assert_eq!(
            parse("M1 2L3 4\n  C1 1 2 2 3 3Z"),
            Some(vec![
                PathStep::Move((1.0, 2.0)),
                PathStep::Line((3.0, 4.0)),
                PathStep::Curve((1.0, 1.0), (2.0, 2.0), (3.0, 3.0)),
                PathStep::Close,
            ])
        );
        for unknown in ["m1 2", "M1", "M1 2L3", "A1 1 0 0 1 2 2", "M1 x"] {
            assert_eq!(parse(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn each_state_reads_without_its_colour() {
        let [idle, recording, on_air] = ICONS.map(|icon| picture(icon).red);
        assert!(idle.is_empty());
        assert!(matches!(recording, [RedShape::Dot { .. }]));
        assert!(matches!(
            on_air,
            [RedShape::Wave { .. }, RedShape::Wave { .. }]
        ));
    }

    /// The red shapes stay inside the picture and never touch the mark, so
    /// the logo has the same shape in every state.
    #[test]
    fn the_red_stays_beside_the_mark() {
        for icon in ICONS {
            let picture = picture(icon);
            assert!(picture.mark_x + MARK_SIZE <= picture.width);
            for shape in picture.red {
                // The band of distances from the centre that is painted, and
                // the shape's outermost points.
                let (center, inner, outer, ends) = match *shape {
                    RedShape::Dot { center, radius } => {
                        (center, 0.0, radius, vec![0.0, 90.0, 180.0, 270.0])
                    }
                    RedShape::Wave {
                        center,
                        radius,
                        from,
                        to,
                        width,
                    } => (
                        center,
                        radius - width / 2.0,
                        radius + width / 2.0,
                        vec![from, (from + to) / 2.0, to],
                    ),
                };
                for angle in ends {
                    let angle: f64 = angle;
                    let x = center.0 + outer * angle.to_radians().cos();
                    let y = center.1 + outer * angle.to_radians().sin();
                    assert!((0.0..=picture.width).contains(&x), "{icon:?} x {x}");
                    assert!((0.0..=MARK_SIZE).contains(&y), "{icon:?} y {y}");
                }
                for (x, y) in mark_points() {
                    let away = (x + picture.mark_x - center.0).hypot(y - center.1);
                    assert!(away < inner - 0.5 || away > outer + 0.5, "{icon:?} {x} {y}");
                }
            }
        }
    }
}
