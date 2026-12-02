//! Drawing the stage (`scene-stage.tsx`'s SVG): the schematic canvas and
//! its sources (without the live canvas), the overlay items and banners as
//! dashed outlines with their label chips, the selection's frame and
//! handles, the snap guides, and the cursors. Rects are placed in canvas
//! fractions (`relative`), so a resize redraws nothing by hand; the pixel
//! size (the camera's mask, which handles show, the cursors' hit squares)
//! is the one the layer measured last.

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Div, Hitbox, HitboxBehavior,
    Hsla, ImageSource, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, PathBuilder, Pixels, Window, canvas, div, img, point, prelude::*, px, relative,
    size,
};
use videorc_app_core::editor::stage::{
    Axis, GestureKind, HandleId, ITEM_CHIP_HIT_WIDTH, PixelSize, SourceShape, StageItemBadge,
    StageRect, stage_handle_offset, stage_handle_points, stage_source_shape,
};
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{Theme, radius, text};
use videorc_protocol::{SceneSource, SceneSourceKind};

use super::super::ScenePage;
use super::{Entry, GUTTER, PictureFile, StageView, Target};
use crate::screens::avatar::pictures;
use videorc_preview::LayerRect;
use videorc_preview::chrome::{ChromeScene, ChromeShape, Rgba};

/// The handle's drawn square and its hit square (points).
const HANDLE_SIZE: f32 = 6.0;
const HANDLE_HIT: f32 = 24.0;
/// The label chip's height and padding (points): 11 px type, 4 px in.
const CHIP_HEIGHT: f32 = 16.0;
const CHIP_PADDING: f32 = 4.0;
/// Dimmed: a hidden source, an item no output shows (`opacity-40`).
const OFF_SHARE: f32 = 0.4;
/// Edge tolerance (points) for treating a selection corner as flush with the
/// rounded live canvas boundary.
const FLUSH_CORNER_TOLERANCE_PX: f64 = 1.0;

/// Per-corner border radii (points) for the stage selection outline.
/// On the live canvas, any corner flush with the rounded canvas boundary
/// follows `preview::SLOT_RADIUS` so the outline never protrudes outside the
/// 12 px rounded video corners (#2733); schematic mode stays square.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SelectionCornerRadii {
    top_left: f32,
    top_right: f32,
    bottom_right: f32,
    bottom_left: f32,
}

impl SelectionCornerRadii {
    const SQUARE: Self = Self {
        top_left: 0.0,
        top_right: 0.0,
        bottom_right: 0.0,
        bottom_left: 0.0,
    };
}

fn selection_corner_radii(live: bool, rect: StageRect, pixels: PixelSize) -> SelectionCornerRadii {
    if !live || pixels.width <= 0.0 || pixels.height <= 0.0 {
        return SelectionCornerRadii::SQUARE;
    }
    let left = rect.x * pixels.width;
    let top = rect.y * pixels.height;
    let right = (rect.x + rect.width) * pixels.width;
    let bottom = (rect.y + rect.height) * pixels.height;
    let width_px = (rect.width * pixels.width).max(0.0) as f32;
    let height_px = (rect.height * pixels.height).max(0.0) as f32;
    let radius = (crate::preview::SLOT_RADIUS as f32)
        .min(width_px / 2.0)
        .min(height_px / 2.0)
        .max(0.0);
    let flush_left = left.abs() <= FLUSH_CORNER_TOLERANCE_PX;
    let flush_top = top.abs() <= FLUSH_CORNER_TOLERANCE_PX;
    let flush_right = (right - pixels.width).abs() <= FLUSH_CORNER_TOLERANCE_PX;
    let flush_bottom = (bottom - pixels.height).abs() <= FLUSH_CORNER_TOLERANCE_PX;
    SelectionCornerRadii {
        top_left: if flush_left && flush_top { radius } else { 0.0 },
        top_right: if flush_right && flush_top {
            radius
        } else {
            0.0
        },
        bottom_right: if flush_right && flush_bottom {
            radius
        } else {
            0.0
        },
        bottom_left: if flush_left && flush_bottom {
            radius
        } else {
            0.0
        },
    }
}

/// A token colour at a share of its alpha (`fill-foreground/10`).
fn faded(mut color: Hsla, share: f32) -> Hsla {
    color.a *= share;
    color
}

/// A GPUI colour as the chrome bitmap's (straight alpha).
fn chrome_rgba(color: Hsla) -> Rgba {
    let rgba = gpui::Rgba::from(color);
    Rgba::new(rgba.r, rgba.g, rgba.b, rgba.a)
}

/// A div on `rect`, in fractions of its parent (the canvas).
fn placed(rect: StageRect) -> Div {
    div()
        .absolute()
        .left(relative(rect.x as f32))
        .top(relative(rect.y as f32))
        .w(relative(rect.width as f32))
        .h(relative(rect.height as f32))
}

/// `handleCursor` as GPUI's cursor.
fn cursor_of(handle: HandleId) -> CursorStyle {
    match handle.cursor() {
        "nwse-resize" => CursorStyle::ResizeUpLeftDownRight,
        "nesw-resize" => CursorStyle::ResizeUpRightDownLeft,
        "ns-resize" => CursorStyle::ResizeUpDown,
        _ => CursorStyle::ResizeLeftRight,
    }
}

/// A label chip at a box's top-left: the name, then a badge's raw word.
fn chip(label: &str, badge: Option<String>, color: Hsla, badge_color: Hsla) -> Div {
    div()
        .absolute()
        .top(px(CHIP_PADDING))
        .left(px(CHIP_PADDING * 2.0))
        .h(px(CHIP_HEIGHT))
        .flex()
        .items_center()
        .gap(px(CHIP_PADDING))
        .whitespace_nowrap()
        .type_scale(text::LABEL)
        .text_color(color)
        .child(label.to_string())
        .when_some(badge, |chip, word| {
            chip.child(div().text_color(badge_color).child(word))
        })
}

/// One cursor square, in points from the layer's top-left.
struct CursorArea {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    style: CursorStyle,
}

impl CursorArea {
    /// `rect` (canvas fractions) on a canvas of `pixels`, in the layer.
    fn over(rect: StageRect, pixels: PixelSize, style: CursorStyle) -> Self {
        Self {
            x: GUTTER + (rect.x * pixels.width) as f32,
            y: GUTTER + (rect.y * pixels.height) as f32,
            width: (rect.width * pixels.width) as f32,
            height: (rect.height * pixels.height) as f32,
            style,
        }
    }
}

impl ScenePage {
    /// The stage layer: see [`ScenePage::stage_layer`].
    pub(super) fn draw_stage(
        &mut self,
        live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.stage.live = live;
        let focus = self.ensure_stage_focus(window, cx);
        let view = self.stage_view(cx);
        self.sync_selection_hold(&view, cx);
        self.stage.facts = view.facts(self.stage.snap);
        let t = theme::resolve(None, window, cx);
        let pixels = self.stage.canvas_pixels();
        let gesture = self
            .stage
            .gesture
            .as_ref()
            .map(|active| (active.motion.kind, active.ghost.guides.clone()));
        // Linux on Wayland: the video sits above the window's drawing, so the
        // chrome goes in a surface of its own over it (the shapes below, in
        // this layer's points), not in GPUI's drawing.
        let separate = live && self.preview.read(cx).stage_chrome_separate();
        let mut shapes: Vec<ChromeShape> = Vec::new();

        // The canvas: the schematic's ground, and every source and item,
        // clipped to it (a box may hang three canvases off).
        let mut canvas_box = div()
            .absolute()
            .top(px(GUTTER))
            .left(px(GUTTER))
            .right(px(GUTTER))
            .bottom(px(GUTTER))
            .overflow_hidden();
        if !live {
            canvas_box = canvas_box
                .rounded(px(radius::PANEL))
                .border_1()
                .border_color(hsla(t.border))
                .bg(faded(hsla(t.background), 0.4));
        }
        let mut cursors = Vec::new();
        for entry in &view.entries {
            let selected = view.selected.as_deref() == Some(entry.id.as_str());
            match &entry.target {
                Target::Source(source) => {
                    // On the live canvas the picture is the video itself.
                    if !live {
                        canvas_box =
                            canvas_box.child(source_paint(entry, source, &view, pixels, t));
                    }
                    if let Some(pixels) = pixels
                        && view.drag_enabled
                        && entry.editable
                    {
                        cursors.push(CursorArea::over(entry.rect, pixels, CursorStyle::OpenHand));
                    }
                }
                _ => {
                    // Under the live canvas the compositor draws the real
                    // thing.
                    if !live {
                        canvas_box =
                            canvas_box.children(item_picture(entry, self.editor.canvas_aspect));
                    }
                    canvas_box = canvas_box.child(item_paint(entry, selected, t));
                    if let Some(pixels) = pixels
                        && entry.editable
                    {
                        let area = if selected || entry.grabs_body {
                            entry.rect
                        } else {
                            // Unselected, only the label chip takes the pointer.
                            StageRect {
                                width: entry
                                    .rect
                                    .width
                                    .min(ITEM_CHIP_HIT_WIDTH / pixels.width.max(1.0)),
                                height: entry.rect.height.min(
                                    f64::from(CHIP_HEIGHT + 2.0 * CHIP_PADDING)
                                        / pixels.height.max(1.0),
                                ),
                                ..entry.rect
                            }
                        };
                        cursors.push(CursorArea::over(area, pixels, CursorStyle::OpenHand));
                    }
                }
            }
        }
        // P522: one dashed line per snapped axis.
        if let (true, Some((_, guides)), Some(pixels)) = (separate, &gesture, pixels) {
            let (width, height) = (pixels.width as f32, pixels.height as f32);
            for guide in guides {
                let at = guide.position as f32;
                let (from, to) = match guide.axis {
                    Axis::X => (
                        (GUTTER + at * width, GUTTER),
                        (GUTTER + at * width, GUTTER + height),
                    ),
                    Axis::Y => (
                        (GUTTER, GUTTER + at * height),
                        (GUTTER + width, GUTTER + at * height),
                    ),
                };
                shapes.push(ChromeShape::Dashed {
                    from,
                    to,
                    color: chrome_rgba(hsla(t.ring)),
                });
            }
        } else if let Some((_, guides)) = &gesture {
            for guide in guides {
                let line = match guide.axis {
                    Axis::X => div()
                        .absolute()
                        .left(relative(guide.position as f32))
                        .top_0()
                        .h_full()
                        .w(px(0.))
                        .border_l_1(),
                    Axis::Y => div()
                        .absolute()
                        .top(relative(guide.position as f32))
                        .left_0()
                        .w_full()
                        .h(px(0.))
                        .border_t_1(),
                };
                canvas_box = canvas_box.child(line.border_dashed().border_color(hsla(t.ring)));
            }
        }

        // The selection's frame and handles, over the canvas and into the
        // gutter (P518).
        let mut chrome = div()
            .absolute()
            .top(px(GUTTER))
            .left(px(GUTTER))
            .right(px(GUTTER))
            .bottom(px(GUTTER));
        if let (Some(entry), Some(pixels)) = (view.selected_entry(), pixels) {
            // In the layer's points: the canvas starts a gutter in.
            let at = |x: f64, y: f64| {
                (
                    GUTTER + (x * pixels.width) as f32,
                    GUTTER + (y * pixels.height) as f32,
                )
            };
            if separate {
                let (x, y) = at(entry.rect.x, entry.rect.y);
                shapes.push(ChromeShape::Frame {
                    x,
                    y,
                    width: (entry.rect.width * pixels.width) as f32,
                    height: (entry.rect.height * pixels.height) as f32,
                    color: chrome_rgba(faded(hsla(t.foreground), 0.7)),
                });
            } else {
                let corners = selection_corner_radii(live, entry.rect, pixels);
                chrome = chrome.child(
                    placed(entry.rect)
                        .rounded_tl(px(corners.top_left))
                        .rounded_tr(px(corners.top_right))
                        .rounded_br(px(corners.bottom_right))
                        .rounded_bl(px(corners.bottom_left))
                        .border_1()
                        .border_color(faded(hsla(t.foreground), 0.7)),
                );
            }
            let mut handles = view.handles(entry, pixels);
            // During a resize only the handle that pulls shows.
            if let Some((GestureKind::Handle(active), _)) = &gesture {
                handles.retain(|handle| handle == active);
            }
            let offset = stage_handle_offset(
                entry.rect.width * pixels.width,
                entry.rect.height * pixels.height,
            ) as f32;
            let line = faded(hsla(t.foreground), 0.7);
            for (handle, ax, ay) in stage_handle_points(entry.rect) {
                if !handles.contains(&handle) {
                    continue;
                }
                if separate {
                    let (x, y) = at(ax, ay);
                    if offset > 0.0 {
                        shapes.push(ChromeShape::Line {
                            from: (x, y),
                            to: (x + offset, y + offset),
                            color: chrome_rgba(line),
                        });
                    }
                    shapes.push(ChromeShape::Square {
                        x: x + offset - HANDLE_SIZE / 2.0,
                        y: y + offset - HANDLE_SIZE / 2.0,
                        size: HANDLE_SIZE,
                        fill: chrome_rgba(hsla(t.background)),
                        border: chrome_rgba(faded(hsla(t.foreground), 0.8)),
                    });
                    cursors.push(CursorArea {
                        x: GUTTER + (ax * pixels.width) as f32 + offset - HANDLE_HIT / 2.0,
                        y: GUTTER + (ay * pixels.height) as f32 + offset - HANDLE_HIT / 2.0,
                        width: HANDLE_HIT,
                        height: HANDLE_HIT,
                        style: cursor_of(handle),
                    });
                    continue;
                }
                // A box too small for its handles has them pushed out: a
                // line ties each to its corner (`offset > 0`).
                if offset > 0.0 {
                    chrome = chrome.child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let mut path = PathBuilder::stroke(px(1.));
                                path.move_to(bounds.origin);
                                path.line_to(bounds.bottom_right());
                                if let Ok(path) = path.build() {
                                    window.paint_path(path, line);
                                }
                            },
                        )
                        .absolute()
                        .left(relative(ax as f32))
                        .top(relative(ay as f32))
                        .size(px(offset)),
                    );
                }
                chrome = chrome.child(
                    div()
                        .id(gpui::SharedString::from(format!(
                            "scene-stage-handle-{}",
                            handle.as_str()
                        )))
                        .role(gpui::Role::Button)
                        .aria_label(gpui::SharedString::from(format!(
                            "Resize {}",
                            handle.as_str()
                        )))
                        .absolute()
                        .left(relative(ax as f32))
                        .top(relative(ay as f32))
                        .ml(px(offset - HANDLE_SIZE / 2.0))
                        .mt(px(offset - HANDLE_SIZE / 2.0))
                        .size(px(HANDLE_SIZE))
                        .bg(hsla(t.background))
                        .border_1()
                        .border_color(faded(hsla(t.foreground), 0.8)),
                );
                cursors.push(CursorArea {
                    x: GUTTER + (ax * pixels.width) as f32 + offset - HANDLE_HIT / 2.0,
                    y: GUTTER + (ay * pixels.height) as f32 + offset - HANDLE_HIT / 2.0,
                    width: HANDLE_HIT,
                    height: HANDLE_HIT,
                    style: cursor_of(handle),
                });
            }
        }

        // The layer's place in the window (for the hit test and a gesture's
        // mapping), the cursors, and the pointer while a gesture runs.
        let gesture_cursor = gesture.as_ref().map(|(kind, _)| match kind {
            GestureKind::Move => CursorStyle::ClosedHand,
            GestureKind::Handle(handle) => cursor_of(*handle),
        });
        let cell = self.stage.bounds.clone();
        let measured = cx.entity().downgrade();
        let pointer = measured.clone();
        // The chrome goes to its surface with the layer's place in the
        // window, once the layer is laid out; elsewhere it comes down.
        let preview = self.preview.downgrade();
        if !separate {
            self.preview
                .update(cx, |preview, _| preview.set_stage_chrome(None));
        }
        let measure = canvas(
            move |bounds, window, cx: &mut App| {
                if separate {
                    let scene = ChromeScene {
                        rect: LayerRect::new(
                            f64::from(bounds.origin.x),
                            f64::from(bounds.origin.y),
                            f64::from(bounds.size.width),
                            f64::from(bounds.size.height),
                        ),
                        scale: window.scale_factor(),
                        shapes,
                    };
                    let _ = preview.update(cx, |preview, _| preview.set_stage_chrome(Some(scene)));
                }
                let before = cell.replace(Some(bounds));
                let size_changed = before.map(|before| before.size) != Some(bounds.size);
                let moved = before.is_some_and(|before| before != bounds);
                if size_changed || (moved && gesture_cursor.is_some()) {
                    // The pixel-sized parts (the camera's mask, the handles)
                    // follow the new size on the next frame; a scroll or resize
                    // moving the layer under an active gesture cancels it (P527).
                    window.on_next_frame(move |_, cx| {
                        let _ = measured.update(cx, |page, cx| {
                            if moved {
                                page.cancel_if_layer_moved(cx);
                            }
                            cx.notify();
                        });
                    });
                }
                if gesture_cursor.is_some() {
                    return Vec::new();
                }
                cursors
                    .into_iter()
                    .map(|area| {
                        let hitbox = window.insert_hitbox(
                            Bounds {
                                origin: point(
                                    bounds.origin.x + px(area.x),
                                    bounds.origin.y + px(area.y),
                                ),
                                size: size(px(area.width), px(area.height)),
                            },
                            HitboxBehavior::Normal,
                        );
                        (hitbox, area.style)
                    })
                    .collect::<Vec<(Hitbox, CursorStyle)>>()
            },
            move |_: Bounds<Pixels>, hitboxes, window, _: &mut App| {
                for (hitbox, style) in &hitboxes {
                    window.set_cursor_style(*style, hitbox);
                }
                let Some(style) = gesture_cursor else {
                    return;
                };
                // The pointer is the gesture's until it lets go, wherever it
                // goes in the window (`setPointerCapture`).
                window.set_window_cursor_style(style);
                let moves = pointer.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let pressed = event.pressed_button == Some(MouseButton::Left);
                    let _ = moves.update(cx, |page, cx| {
                        page.stage_drag(event.position, event.modifiers, pressed, cx)
                    });
                });
                let releases = pointer;
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                        return;
                    }
                    let _ = releases.update(cx, |page, cx| {
                        page.stage_release(event.position, event.modifiers, cx)
                    });
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        // The layer takes the pointer over the whole canvas and its gutter
        // (over the live canvas's native view too), and the keys while
        // focused.
        div()
            .id("scene-stage-layer")
            .role(gpui::Role::Group)
            .aria_label("Scene canvas")
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|page, event: &MouseDownEvent, window, cx| {
                    page.stage_press(event, window, cx)
                }),
            )
            .on_scroll(cx.listener(|page, _, _, cx| page.cancel_stage_gesture(cx)))
            .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                page.stage_key(event, window, cx)
            }))
            .child(canvas_box)
            .child(chrome)
            .child(measure)
            .into_any_element()
    }
}

/// A source on the schematic: its painted shape (the camera's mask) and
/// its name, dimmed and dashed while hidden.
fn source_paint(
    entry: &Entry,
    source: &SceneSource,
    view: &StageView,
    pixels: Option<PixelSize>,
    t: &Theme,
) -> Div {
    let camera = source.kind == SceneSourceKind::Camera;
    let share = if entry.off { OFF_SHARE } else { 1.0 };
    let fill = if camera {
        faded(hsla(t.foreground), 0.1 * share)
    } else {
        faded(hsla(t.muted_foreground), 0.05 * share)
    };
    let stroke = faded(hsla(t.muted_foreground), 0.4 * share);
    let shape = if camera {
        view.camera_shape.as_str()
    } else {
        "rectangle"
    };
    let painted = match pixels.map(|pixels| {
        stage_source_shape(
            entry.rect,
            pixels.width,
            pixels.height,
            shape,
            view.corner_radius_pct,
        )
    }) {
        Some(SourceShape::Circle { r, .. }) => {
            let diameter = (r * 2.0) as f32;
            div()
                .absolute()
                .left(relative(0.5))
                .top(relative(0.5))
                .ml(px(-diameter / 2.0))
                .mt(px(-diameter / 2.0))
                .size(px(diameter))
                .rounded_full()
        }
        Some(SourceShape::Rect { rx, .. }) => div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(px(rx as f32)),
        None => div().absolute().top_0().left_0().size_full(),
    };
    let mut painted = painted.bg(fill).border_1().border_color(stroke);
    if entry.off {
        painted = painted.border_dashed();
    }
    let mut body = placed(entry.rect).child(painted);
    // A box too short for the chip has no name.
    let labelled = pixels.is_some_and(|pixels| {
        entry.rect.height * pixels.height >= f64::from(CHIP_HEIGHT + 2.0 * CHIP_PADDING)
    });
    if labelled {
        body = body.overflow_hidden().child(chip(
            &entry.label,
            None,
            faded(hsla(t.foreground), 0.8 * share),
            hsla(t.muted_foreground),
        ));
    }
    body
}

/// An overlay item or a banner: a dashed hairline (stronger when
/// selected) and its label chip with the badge's raw word; dimmed when no
/// output shows it.
/// The item itself on the schematic: a banner's image, the avatar's still
/// in its pet's square; dimmed when no output shows it.
fn item_picture(entry: &Entry, canvas_aspect: f64) -> Option<AnyElement> {
    let picture = entry.picture.as_ref()?;
    let rect = entry.picture_rect(canvas_aspect)?;
    let source: ImageSource = match &picture.file {
        PictureFile::File(path) => path.clone().into(),
        PictureFile::Golem => pictures::default_idle()?.into(),
    };
    let share = if entry.off { OFF_SHARE } else { 1.0 };
    Some(
        placed(rect)
            .child(
                img(source)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .opacity(picture.opacity * share),
            )
            .into_any_element(),
    )
}

fn item_paint(entry: &Entry, selected: bool, t: &Theme) -> Div {
    let share = if entry.off { OFF_SHARE } else { 1.0 };
    let stroke = faded(
        hsla(t.foreground),
        (if selected { 0.6 } else { 0.3 }) * share,
    );
    placed(entry.rect)
        .border_1()
        .border_dashed()
        .border_color(stroke)
        .child(chip(
            &entry.label,
            entry.badge.map(StageItemBadge::word),
            faded(hsla(t.foreground), 0.8 * share),
            faded(hsla(t.muted_foreground), share),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: PixelSize = PixelSize {
        width: 960.0,
        height: 540.0,
    };

    #[test]
    fn full_canvas_selection_rounds_all_four_corners_on_live_canvas() {
        let r = crate::preview::SLOT_RADIUS as f32;
        let full = StageRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        assert_eq!(
            selection_corner_radii(true, full, CANVAS),
            SelectionCornerRadii {
                top_left: r,
                top_right: r,
                bottom_right: r,
                bottom_left: r,
            }
        );
    }

    #[test]
    fn schematic_mode_keeps_selection_corners_square() {
        let full = StageRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        assert_eq!(
            selection_corner_radii(false, full, CANVAS),
            SelectionCornerRadii::SQUARE
        );
    }

    #[test]
    fn partial_flush_selection_rounds_only_corners_meeting_the_canvas() {
        let r = crate::preview::SLOT_RADIUS as f32;
        let left_half = StageRect {
            x: 0.0,
            y: 0.0,
            width: 0.7,
            height: 1.0,
        };
        assert_eq!(
            selection_corner_radii(true, left_half, CANVAS),
            SelectionCornerRadii {
                top_left: r,
                top_right: 0.0,
                bottom_right: 0.0,
                bottom_left: r,
            }
        );

        let right_half = StageRect {
            x: 0.7,
            y: 0.0,
            width: 0.3,
            height: 1.0,
        };
        assert_eq!(
            selection_corner_radii(true, right_half, CANVAS),
            SelectionCornerRadii {
                top_left: 0.0,
                top_right: r,
                bottom_right: r,
                bottom_left: 0.0,
            }
        );

        let inset_pip = StageRect {
            x: 0.65,
            y: 0.65,
            width: 0.3,
            height: 0.3,
        };
        assert_eq!(
            selection_corner_radii(true, inset_pip, CANVAS),
            SelectionCornerRadii::SQUARE
        );

        let overhanging = StageRect {
            x: -0.1,
            y: -0.1,
            width: 1.2,
            height: 1.2,
        };
        assert_eq!(
            selection_corner_radii(true, overhanging, CANVAS),
            SelectionCornerRadii::SQUARE
        );
    }

    #[test]
    fn tiny_flush_selection_clamps_radius_to_half_its_shorter_side() {
        let tiny = StageRect {
            x: 0.0,
            y: 0.0,
            width: 10.0 / 960.0,
            height: 8.0 / 540.0,
        };
        assert_eq!(
            selection_corner_radii(true, tiny, CANVAS),
            SelectionCornerRadii {
                top_left: 4.0,
                top_right: 0.0,
                bottom_right: 0.0,
                bottom_left: 0.0,
            }
        );
    }
}
