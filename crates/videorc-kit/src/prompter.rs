//! Prompter: a script that moves up past a fixed reading line, read-only.
//!
//! The screen owns the clock, the pace and the controls; this owns the text on
//! the page: wrapping, where the reader is, the reading marks, and the dimmed
//! part that was read.
//!
//! **What it costs.** GPUI puts glyphs on whole device pixels up and down
//! (`SUBPIXEL_VARIANTS_Y`), so a move of less than one looks like no move.
//! [`PrompterState::advance`] says whether the picture changed, and the caller
//! notifies only then. The line height is a whole number of device pixels too,
//! or the rows would step at different moments and their gaps would shimmer.
//! Only the paragraphs near the view are wrapped, once, and kept: a move
//! shapes nothing.
//!
//! **Where the reader is** is a place in the text (a paragraph and how far
//! into it), never a distance from the top: a new width, size or display scale
//! wraps again and keeps the same words on the reading line.

use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ContentMask, Context, Hsla, IntoElement, Pixels, Point, Render, ShapedLine,
    SharedString, TextAlign, TextRun, TransformationMatrix, Window, WrappedLine, canvas, div, fill,
    linear_color_stop, linear_gradient, point, prelude::*, px, size,
};

use crate::{
    icon::IconName,
    theme::{Appearance, FONT, hsla, resolve},
};

/// Line height over the text size.
const LEADING: f32 = 1.45;
/// Where the reading line sits, from the top.
const READING_LINE: f32 = 0.3;
/// Room for the reading marks at both sides.
pub const MARK_GUTTER: f32 = 28.0;
const MARK: f32 = 14.0;
/// A paragraph longer than this is wrapped in parts: one of a whole book would
/// hold the window up.
const PART_BYTES: usize = 3_000;
/// Wrapped paragraphs kept on each side of the place.
const KEEP: usize = 48;

/// One paragraph (a line of the text), or a part of a very long one.
#[derive(Debug, Clone, PartialEq)]
struct Block {
    range: Range<usize>,
    chars: u32,
    rtl: bool,
    /// Rows it wraps into, once measured.
    rows: Option<u32>,
}

impl Block {
    fn is_blank(&self) -> bool {
        self.chars == 0
    }
}

/// A paragraph's rows.
enum Wrapped {
    Flow(WrappedLine),
    /// A right-to-left paragraph, one shaped line a row, each with its first
    /// byte. GPUI breaks a paragraph along the letters as they stand on the
    /// line, left to right, which cuts this one at its end instead of where a
    /// reader gets to: its rows are filled word by word here.
    Rows(Vec<(usize, ShapedLine)>),
}

impl Wrapped {
    fn rows(&self) -> u32 {
        match self {
            Self::Flow(line) => line.wrap_boundaries().len() as u32 + 1,
            Self::Rows(rows) => rows.len().max(1) as u32,
        }
    }

    /// The first byte of a row.
    fn row_start(&self, row: u32, line_height: Pixels) -> usize {
        match self {
            Self::Flow(line) => {
                let middle = point(px(0.0), line_height * (row as f32 + 0.5));
                match line.closest_index_for_position(middle, line_height) {
                    Ok(index) | Err(index) => index,
                }
            }
            Self::Rows(rows) => rows.get(row as usize).map_or(0, |(start, _)| *start),
        }
    }

    /// The row that holds a byte.
    fn row_of(&self, index: usize, line_height: Pixels) -> u32 {
        match self {
            Self::Flow(line) => line
                .position_for_index(index, line_height)
                .map_or(0, |at| (at.y / line_height).round() as u32),
            Self::Rows(rows) => rows
                .partition_point(|(start, _)| *start <= index)
                .saturating_sub(1) as u32,
        }
    }

    fn paint(
        &self,
        origin: Point<Pixels>,
        width: Pixels,
        line_height: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self {
            Self::Flow(line) => {
                let row = Bounds::new(origin, size(width, line_height));
                let _ = line.paint(origin, line_height, TextAlign::Left, Some(row), window, cx);
            }
            Self::Rows(rows) => {
                for (row, (_, line)) in rows.iter().enumerate() {
                    let at = origin + point(px(0.0), line_height * row as f32);
                    let _ = line.paint(at, line_height, TextAlign::Right, Some(width), window, cx);
                }
            }
        }
    }
}

/// How the text is laid out: anything here changing wraps it again.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    width: f32,
    line_height: f32,
    text_size: f32,
    scale: f32,
    ink: Hsla,
    /// A letter's average width in this text.
    letter: f32,
}

/// A row to come back to after the text was wrapped again.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Anchor {
    /// A byte in the text, the row's first.
    index: usize,
    /// How far past the row's top, in rows.
    into: f32,
}

/// What a move did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Moved {
    /// The picture changed: draw it.
    pub redraw: bool,
    /// The last line is on the reading line.
    pub at_end: bool,
}

pub struct PrompterState {
    text: SharedString,
    blocks: Vec<Block>,
    text_size: f32,
    appearance: Option<Appearance>,
    layout: Option<Layout>,
    /// The paragraph on the reading line, and how far into it, in px.
    block: usize,
    y: f64,
    anchor: Option<Anchor>,
    wrapped: BTreeMap<usize, Rc<Wrapped>>,
    view_top: f32,
    view_height: f32,
    draws: u64,
}

impl PrompterState {
    pub fn new(text: impl Into<SharedString>) -> Self {
        let text = text.into();
        PrompterState {
            blocks: split(&text),
            text,
            text_size: 32.0,
            appearance: None,
            layout: None,
            block: 0,
            y: 0.0,
            anchor: None,
            wrapped: BTreeMap::new(),
            view_top: 0.0,
            view_height: 0.0,
            draws: 0,
        }
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }

    pub fn text(&self) -> &SharedString {
        &self.text
    }

    /// Other words. `keep` stays at the same byte (text added at the end);
    /// otherwise it goes to the top.
    pub fn set_text(
        &mut self,
        text: impl Into<SharedString>,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = keep.then(|| self.anchor_now(window)).flatten();
        self.text = text.into();
        self.blocks = split(&self.text);
        self.wrapped.clear();
        self.block = 0;
        self.y = 0.0;
        self.anchor = anchor;
        self.settle(window);
        cx.notify();
    }

    pub fn text_size(&self) -> f32 {
        self.text_size
    }

    /// The same words stay on the reading line.
    pub fn set_text_size(&mut self, text_size: f32, cx: &mut Context<Self>) {
        self.text_size = text_size;
        cx.notify();
    }

    /// How often the text was drawn, for the checks that count redraws.
    pub fn draws(&self) -> u64 {
        self.draws
    }

    /// The view's top in the window, for the pointer.
    pub fn top(&self) -> f32 {
        self.view_top
    }

    /// Nothing to read.
    pub fn is_empty(&self) -> bool {
        self.last_block().is_none()
    }

    /// How many of this text's words (`words` in all) fill one row, for the
    /// pace. `None` until the text was laid out once.
    pub fn words_per_line(&self, words: f32) -> Option<f32> {
        let layout = self.layout?;
        let chars: u32 = self.blocks.iter().map(|block| block.chars).sum();
        if chars == 0 || words <= 0.0 {
            return None;
        }
        let word = layout.letter * (chars as f32 + words) / words;
        Some((layout.width / word).max(1.0))
    }

    pub fn line_height(&self) -> Option<f32> {
        self.layout.map(|layout| layout.line_height)
    }

    /// The smallest move that changes the picture, in px.
    pub fn step(&self) -> Option<f32> {
        self.layout.map(|layout| 1.0 / layout.scale)
    }

    /// How far to the next step from here, going down the text.
    pub fn to_next_step(&self) -> Option<f32> {
        let scale = f64::from(self.layout?.scale);
        let at = self.y * scale;
        Some((((at + 1e-6).floor() + 1.0 - at) / scale) as f32)
    }

    /// Moves on by `dy` px (back when negative), never past either end.
    pub fn advance(&mut self, dy: f32, window: &mut Window) -> Moved {
        let Some(layout) = self.layout else {
            return Moved::default();
        };
        let before = self.drawn_at();
        let (last, end) = self.end(window);
        self.y += f64::from(dy);
        while self.y < 0.0 {
            if self.block == 0 {
                self.y = 0.0;
                break;
            }
            self.block -= 1;
            self.y += self.height(self.block, window);
        }
        while self.block < last {
            let height = self.height(self.block, window);
            if self.y < height {
                break;
            }
            self.y -= height;
            self.block += 1;
        }
        // The last row's top at the reading line, on a whole pixel.
        let tolerance = 0.25 / f64::from(layout.scale);
        let at_end = self.block > last || (self.block == last && self.y >= end - tolerance);
        if at_end {
            self.block = last;
            self.y = end;
        }
        Moved {
            redraw: self.drawn_at() != before,
            at_end,
        }
    }

    /// Back (negative) or forward by whole rows, blank ones not counted. The
    /// row lands on the reading line.
    pub fn step_rows(&mut self, rows: i32, window: &mut Window) -> Moved {
        let Some(layout) = self.layout else {
            return Moved::default();
        };
        let before = self.drawn_at();
        let row = self.row_now();
        let (mut block, mut row) = (self.block, i64::from(row));
        for _ in 0..rows.unsigned_abs() {
            loop {
                row += i64::from(rows.signum());
                if row < 0 {
                    if block == 0 {
                        row = 0;
                        break;
                    }
                    block -= 1;
                    row = i64::from(self.rows(block, window)) - 1;
                } else if row >= i64::from(self.rows(block, window)) {
                    if block + 1 >= self.blocks.len() {
                        row -= 1;
                        break;
                    }
                    block += 1;
                    row = 0;
                }
                if !self.blocks[block].is_blank() {
                    break;
                }
            }
        }
        self.block = block;
        self.y = row as f64 * f64::from(layout.line_height);
        self.moved_from(before, window)
    }

    /// Back to the start of this paragraph, or of the one before when already
    /// there; or forward to the next.
    pub fn step_paragraph(&mut self, forward: bool, window: &mut Window) -> Moved {
        if self.layout.is_none() {
            return Moved::default();
        }
        let before = self.drawn_at();
        if forward {
            if let Some(next) =
                (self.block + 1..self.blocks.len()).find(|index| !self.blocks[*index].is_blank())
            {
                self.block = next;
                self.y = 0.0;
            }
        } else {
            if self.row_now() == 0 {
                self.block = (0..self.block)
                    .rev()
                    .find(|index| !self.blocks[*index].is_blank())
                    .unwrap_or(0);
            }
            self.y = 0.0;
        }
        self.moved_from(before, window)
    }

    pub fn to_top(&mut self, window: &mut Window) -> Moved {
        let before = self.drawn_at();
        self.block = 0;
        self.y = 0.0;
        self.moved_from(before, window)
    }

    /// The row at `y` px from the top of the view goes to the reading line.
    pub fn jump_to(&mut self, y: f32, window: &mut Window) -> Moved {
        let Some(layout) = self.layout else {
            return Moved::default();
        };
        let before = self.drawn_at();
        self.advance(y - self.line_top(&layout), window);
        self.y =
            f64::from(layout.line_height) * (self.y / f64::from(layout.line_height) + 1e-6).floor();
        // A blank line has nothing to read: the next one that has.
        if self.blocks[self.block].is_blank()
            && let Some(next) =
                (self.block..self.blocks.len()).find(|index| !self.blocks[*index].is_blank())
        {
            self.block = next;
            self.y = 0.0;
        }
        self.moved_from(before, window)
    }

    /// The first byte of the row being read.
    pub fn place(&mut self, window: &mut Window) -> usize {
        self.anchor_now(window).map_or(0, |anchor| anchor.index)
    }

    /// Puts the row that holds byte `index` on the reading line.
    pub fn set_place(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.anchor = Some(Anchor {
            index: index.min(self.text.len()),
            into: 0.0,
        });
        self.settle(window);
        cx.notify();
    }

    /// What is left to move, in px. Paragraphs not wrapped yet are estimated.
    pub fn remaining(&mut self, window: &mut Window) -> f32 {
        let Some(layout) = self.layout else {
            return 0.0;
        };
        let (last, end) = self.end(window);
        if self.block >= last {
            return (end - self.y).max(0.0) as f32;
        }
        let between: f64 = (self.block..last)
            .map(|index| f64::from(self.estimated_rows(index, &layout)))
            .sum();
        (between * f64::from(layout.line_height) - self.y + end).max(0.0) as f32
    }

    // --- layout ---

    fn moved_from(&mut self, before: (usize, i64), window: &mut Window) -> Moved {
        let at_end = self.advance(0.0, window).at_end;
        Moved {
            redraw: self.drawn_at() != before,
            at_end,
        }
    }

    /// Where the text is drawn: the paragraph and whole device pixels.
    fn drawn_at(&self) -> (usize, i64) {
        let scale = self.layout.map_or(1.0, |layout| f64::from(layout.scale));
        (self.block, (self.y * scale + 1e-6).floor() as i64)
    }

    fn line_top(&self, layout: &Layout) -> f32 {
        (self.view_height * READING_LINE * layout.scale).round() / layout.scale
    }

    /// The row nearest the reading marks.
    fn row_now(&self) -> u32 {
        let line = self
            .layout
            .map_or(1.0, |layout| f64::from(layout.line_height));
        (self.y / line + 0.5).floor().max(0.0) as u32
    }

    fn last_block(&self) -> Option<usize> {
        self.blocks.iter().rposition(|block| !block.is_blank())
    }

    /// The end of the script: half-way through its last row, so the last line
    /// gets its time on the reading line too.
    fn end(&mut self, window: &mut Window) -> (usize, f64) {
        let Some(last) = self.last_block() else {
            return (0, 0.0);
        };
        let line = self.layout.map_or(0.0, |layout| layout.line_height);
        let rows = self.rows(last, window);
        let scale = self.layout.map_or(1.0, |layout| f64::from(layout.scale));
        let end = (f64::from(rows) - 0.5) * f64::from(line);
        (last, (end * scale).floor() / scale)
    }

    fn height(&mut self, block: usize, window: &mut Window) -> f64 {
        let line = self.layout.map_or(0.0, |layout| layout.line_height);
        f64::from(self.rows(block, window)) * f64::from(line)
    }

    fn rows(&mut self, block: usize, window: &mut Window) -> u32 {
        if let Some(rows) = self.blocks.get(block).and_then(|block| block.rows) {
            return rows;
        }
        self.wrap(block, window);
        self.blocks
            .get(block)
            .and_then(|block| block.rows)
            .unwrap_or(1)
    }

    fn estimated_rows(&self, block: usize, layout: &Layout) -> u32 {
        let block = &self.blocks[block];
        block.rows.unwrap_or_else(|| {
            let width = block.chars as f32 * layout.letter;
            ((width / layout.width).ceil() as u32).max(1)
        })
    }

    /// Wraps one paragraph, once per layout.
    fn wrap(&mut self, index: usize, window: &mut Window) -> Option<Rc<Wrapped>> {
        let layout = self.layout?;
        if let Some(line) = self.wrapped.get(&index) {
            return Some(line.clone());
        }
        let block = self.blocks.get(index)?.clone();
        let words = &self.text[block.range];
        let wrapped = if block.rtl {
            Wrapped::Rows(rows_by_word(words, &layout, window))
        } else {
            let run = text_run(words.len(), layout.ink);
            let line = window
                .text_system()
                .shape_text(
                    SharedString::from(words.to_string()),
                    px(layout.text_size),
                    &[run],
                    Some(px(layout.width)),
                    None,
                )
                .ok()?
                .into_iter()
                .next()
                .unwrap_or_default();
            Wrapped::Flow(line)
        };
        self.blocks[index].rows = Some(wrapped.rows());
        let wrapped = Rc::new(wrapped);
        self.wrapped.insert(index, wrapped.clone());
        Some(wrapped)
    }

    fn anchor_now(&mut self, window: &mut Window) -> Option<Anchor> {
        if self.anchor.is_some() {
            return self.anchor;
        }
        let layout = self.layout?;
        let line = f64::from(layout.line_height);
        let row = self.row_now();
        let start = self.blocks.get(self.block)?.range.start;
        let wrapped = self.wrap(self.block, window)?;
        Some(Anchor {
            index: start + wrapped.row_start(row, px(layout.line_height)),
            into: (self.y / line - f64::from(row)) as f32,
        })
    }

    /// Goes to the anchored row, if one waits and the text is laid out.
    fn settle(&mut self, window: &mut Window) {
        let (Some(layout), Some(anchor)) = (self.layout, self.anchor) else {
            return;
        };
        self.anchor = None;
        let index = self
            .blocks
            .partition_point(|block| block.range.start <= anchor.index)
            .saturating_sub(1);
        self.block = index;
        let within = anchor
            .index
            .min(self.blocks[index].range.end)
            .saturating_sub(self.blocks[index].range.start);
        let row = self
            .wrap(index, window)
            .map_or(0, |wrapped| wrapped.row_of(within, px(layout.line_height)))
            as f32;
        self.y = f64::from((row + anchor.into).max(0.0)) * f64::from(layout.line_height);
        self.advance(0.0, window);
    }

    /// Lays the text out for this view, keeping the place.
    fn prepare(&mut self, bounds: Bounds<Pixels>, ink: Hsla, window: &mut Window) {
        let scale = window.scale_factor();
        let width = (f32::from(bounds.size.width) - MARK_GUTTER * 2.0).max(40.0);
        let line_height = (self.text_size * LEADING * scale).round() / scale;
        self.view_top = f32::from(bounds.origin.y);
        self.view_height = f32::from(bounds.size.height);
        let same = self.layout.is_some_and(|layout| {
            layout.width == width
                && layout.text_size == self.text_size
                && layout.scale == scale
                && layout.ink == ink
        });
        if !same {
            let anchor = self.anchor_now(window);
            let letter = self.letter(window);
            self.layout = Some(Layout {
                width,
                line_height,
                text_size: self.text_size,
                scale,
                ink,
                letter,
            });
            self.wrapped.clear();
            for block in &mut self.blocks {
                block.rows = None;
            }
            self.anchor = anchor;
        }
        self.settle(window);
    }

    /// A letter's average width in the first words of this text.
    fn letter(&self, window: &mut Window) -> f32 {
        let sample: String = self
            .text
            .chars()
            .filter(|letter| *letter != '\n')
            .take(600)
            .collect();
        let count = sample.chars().count();
        if count == 0 {
            return self.text_size * 0.5;
        }
        let run = text_run(sample.len(), gpui::black());
        let line = window
            .text_system()
            .shape_line(sample.into(), px(self.text_size), &[run], None);
        (f32::from(line.width()) / count as f32).max(1.0)
    }

    /// The paragraphs in view, and where each is drawn.
    fn visible(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) -> Vec<(Rc<Wrapped>, Point<Pixels>)> {
        let Some(layout) = self.layout else {
            return Vec::new();
        };
        let (_, pixels) = self.drawn_at();
        let top = self.line_top(&layout) - pixels as f32 / layout.scale;
        let mut lines = Vec::new();
        let mut place = |state: &mut Self, index: usize, y: f32, window: &mut Window| {
            if state.blocks[index].is_blank() {
                return;
            }
            if let Some(line) = state.wrap(index, window) {
                let origin = bounds.origin + point(px(MARK_GUTTER), px(y));
                lines.push((line, origin));
            }
        };
        let (mut index, mut y) = (self.block, top);
        while index < self.blocks.len() && y < self.view_height {
            place(self, index, y, window);
            y += self.height(index, window) as f32;
            index += 1;
        }
        let (mut index, mut y) = (self.block, top);
        while index > 0 && y > 0.0 {
            index -= 1;
            y -= self.height(index, window) as f32;
            place(self, index, y, window);
        }
        let keep = self.block.saturating_sub(KEEP)..self.block + KEEP;
        if self.wrapped.len() > KEEP * 2 {
            self.wrapped.retain(|index, _| keep.contains(index));
        }
        lines
    }
}

impl Render for PrompterState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let ink = hsla(t.foreground);
        let ground = hsla(t.glass_solid);
        let mark = hsla(t.muted_foreground);
        let read = read_veil(t.foreground, t.muted_foreground, t.glass_solid);
        let state = cx.entity();
        div().size_full().overflow_hidden().font_family(FONT).child(
            canvas(
                {
                    let state = state.clone();
                    move |bounds, window, cx| {
                        state.update(cx, |state, _| {
                            state.prepare(bounds, ink, window);
                            let layout = state.layout.expect("just laid out");
                            let line_top = state.line_top(&layout);
                            (state.visible(bounds, window), layout, line_top)
                        })
                    }
                },
                move |bounds, (lines, layout, line_top), window, cx| {
                    state.update(cx, |state, _| state.draws += 1);
                    let line = layout.line_height;
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        for (text, origin) in &lines {
                            text.paint(*origin, px(layout.width), px(line), window, cx);
                        }
                        // What was read fades to the muted ink, over half a row, so a
                        // row dims as it passes and no letter needs another colour.
                        let edge = (line_top - line * 0.75).max(0.0);
                        let veil = ground.alpha(read);
                        let clear = ground.alpha(0.0);
                        let above = Bounds::new(bounds.origin, size(bounds.size.width, px(edge)));
                        window.paint_quad(fill(above, veil));
                        let fade = Bounds::new(
                            bounds.origin + point(px(0.0), px(edge)),
                            size(bounds.size.width, px(line * 0.5)),
                        );
                        window.paint_quad(fill(
                            fade,
                            linear_gradient(
                                180.0,
                                linear_color_stop(veil, 0.0),
                                linear_color_stop(clear, 1.0),
                            ),
                        ));
                        paint_marks(bounds, line_top + line / 2.0, mark, window, cx);
                    });
                },
            )
            .size_full(),
        )
    }
}

/// The two reading marks, one in each gutter, pointing at the row to read.
fn paint_marks(bounds: Bounds<Pixels>, y: f32, ink: Hsla, window: &mut Window, cx: &App) {
    let left = bounds.origin.x + px((MARK_GUTTER - MARK) / 2.0);
    let right = bounds.origin.x + bounds.size.width - px((MARK_GUTTER + MARK) / 2.0);
    let top = bounds.origin.y + px(y - MARK / 2.0);
    let scale = window.scale_factor();
    for (x, mirrored) in [(left, false), (right, true)] {
        let at = Bounds::new(point(x, top), size(px(MARK), px(MARK)));
        let turn = if mirrored {
            let middle = at.center().scale(scale);
            TransformationMatrix::unit()
                .translate(middle)
                .scale(size(-1.0, 1.0))
                .translate(point(middle.x * -1.0, middle.y * -1.0))
        } else {
            TransformationMatrix::unit()
        };
        let _ = window.paint_svg(
            at,
            SharedString::new_static("prompter-mark"),
            Some(IconName::PlayFill.bytes()),
            turn,
            ink,
            cx,
        );
    }
}

/// The rows of a right-to-left paragraph, filled word by word.
fn rows_by_word(text: &str, layout: &Layout, window: &Window) -> Vec<(usize, ShapedLine)> {
    let shape = |words: &str| {
        let run = text_run(words.len(), layout.ink);
        let words = SharedString::from(words.to_string());
        window
            .text_system()
            .shape_line(words, px(layout.text_size), &[run], None)
    };
    let space = f32::from(shape(" ").width());
    let mut rows = Vec::new();
    let (mut start, mut end, mut width) = (0, 0, 0.0);
    let mut at = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let bare = word.trim_end();
        let wide = f32::from(shape(bare).width());
        if width > 0.0 && width + space + wide > layout.width {
            rows.push((start, shape(text[start..end].trim_end())));
            (start, width) = (at, 0.0);
        }
        width += if width > 0.0 { space + wide } else { wide };
        at += word.len();
        end = at;
    }
    rows.push((start, shape(text[start..end].trim_end())));
    rows
}

fn text_run(len: usize, color: Hsla) -> TextRun {
    TextRun {
        len,
        font: gpui::font(FONT),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// How much of the ground to lay over the ink so it reads as the muted ink.
fn read_veil(ink: u32, muted: u32, ground: u32) -> f32 {
    let channel = |color: u32| ((color >> 24) & 0xff) as f32;
    let span = channel(ink) - channel(ground);
    if span.abs() < 1.0 {
        return 0.0;
    }
    ((channel(ink) - channel(muted)) / span).clamp(0.0, 1.0)
}

/// The paragraphs of a text: its lines, the very long ones in parts.
fn split(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        let rtl = starts_right_to_left(line);
        let mut from = start;
        while end - from > PART_BYTES {
            let cut = part_end(&text[from..end]);
            push_block(&mut blocks, text, from..from + cut, rtl);
            from += cut;
        }
        push_block(&mut blocks, text, from..end, rtl);
        start = end + 1;
    }
    blocks
}

fn push_block(blocks: &mut Vec<Block>, text: &str, range: Range<usize>, rtl: bool) {
    // Spaces at the end draw nothing; a line of only spaces is blank.
    let words = text[range.clone()].trim_end();
    blocks.push(Block {
        chars: words.chars().count() as u32,
        range: range.start..range.start + words.len(),
        rtl,
        rows: words.is_empty().then_some(1),
    });
}

/// Where to cut a very long paragraph: after the last space before the limit.
fn part_end(text: &str) -> usize {
    let mut limit = PART_BYTES;
    while !text.is_char_boundary(limit) {
        limit -= 1;
    }
    text[..limit]
        .rfind(char::is_whitespace)
        .map(|space| space + text[space..].chars().next().map_or(1, char::len_utf8))
        .filter(|cut| *cut > PART_BYTES / 2)
        .unwrap_or(limit)
}

/// Whether the first letter with a direction runs right to left (Hebrew,
/// Arabic and their neighbours).
fn starts_right_to_left(line: &str) -> bool {
    line.chars()
        .find(|letter| letter.is_alphabetic())
        .is_some_and(|letter| {
            matches!(
                letter as u32,
                0x0590..=0x08ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff
            )
        })
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::tokens::{DARK, LIGHT};

    const TEXT: &str = "One two three four five six seven eight nine ten eleven twelve thirteen \
        fourteen fifteen sixteen seventeen eighteen.\n\nSecond one.\n\n\nThe last \
        one has a few more words in it than the second one had, so it wraps.\n\n";

    struct Host {
        page: Entity<PrompterState>,
        width: f32,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(self.width))
                .h(px(300.0))
                .child(self.page.clone())
        }
    }

    fn mount<'a>(
        cx: &'a mut TestAppContext,
        text: &str,
    ) -> (
        Entity<Host>,
        Entity<PrompterState>,
        &'a mut VisualTestContext,
    ) {
        let text = text.to_string();
        let (host, window) = cx.add_window_view(|_, cx| Host {
            page: cx.new(|_| PrompterState::new(text)),
            width: 500.0,
        });
        window.run_until_parked();
        let page = host.read_with(window, |host, _| host.page.clone());
        (host, page, window)
    }

    fn act<R>(
        page: &Entity<PrompterState>,
        window: &mut VisualTestContext,
        act: impl FnOnce(&mut PrompterState, &mut Window, &mut Context<PrompterState>) -> R,
    ) -> R {
        let answer = window.update(|window, cx| page.update(cx, |page, cx| act(page, window, cx)));
        window.run_until_parked();
        answer
    }

    fn word_at(page: &Entity<PrompterState>, window: &mut VisualTestContext) -> String {
        act(page, window, |page, window, _| {
            let place = page.place(window);
            page.text()[place..]
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_string()
        })
    }

    #[gpui::test]
    fn it_draws_once_a_device_pixel_and_never_while_still(cx: &mut TestAppContext) {
        let (_, page, window) = mount(cx, TEXT);
        let (step, before) = act(&page, window, |page, _, _| {
            (page.step().unwrap(), page.draws())
        });
        // Fifty moves of a fifth of a pixel: ten pixels.
        for _ in 0..50 {
            act(&page, window, |page, window, cx| {
                if page.advance(step / 5.0, window).redraw {
                    cx.notify();
                }
            });
        }
        let after = page.read_with(window, |page, _| page.draws());
        assert_eq!(after - before, 10);
        window.run_until_parked();
        assert_eq!(page.read_with(window, |page, _| page.draws()), after);
    }

    #[gpui::test]
    fn a_new_size_or_width_keeps_the_words_on_the_line(cx: &mut TestAppContext) {
        let (host, page, window) = mount(cx, TEXT);
        act(&page, window, |page, window, cx| {
            page.step_paragraph(true, window);
            page.step_paragraph(true, window);
            page.step_rows(1, window);
            cx.notify();
        });
        let place = act(&page, window, |page, window, _| page.place(window));
        for (size, width) in [(48.0, 500.0), (18.0, 500.0), (32.0, 300.0), (32.0, 500.0)] {
            act(&page, window, |page, _, cx| page.set_text_size(size, cx));
            host.update(window, |host, cx| {
                host.width = width;
                cx.notify();
            });
            window.run_until_parked();
            act(&page, window, |page, window, _| {
                let row = page.place(window);
                assert!(
                    row <= place,
                    "at {size} px in {width}: {row} is past {place}"
                );
                let line = &page.text()[row..place];
                assert!(line.len() < 60, "still on that row: {line:?}");
            });
        }
    }

    #[gpui::test]
    fn lines_and_paragraphs_skip_the_blank_ones(cx: &mut TestAppContext) {
        let (_, page, window) = mount(cx, TEXT);
        act(&page, window, |page, window, _| {
            page.step_paragraph(true, window);
        });
        assert_eq!(word_at(&page, window), "Second");
        act(&page, window, |page, window, _| page.step_rows(1, window));
        assert_eq!(word_at(&page, window), "The");
        act(&page, window, |page, window, _| page.step_rows(1, window));
        act(&page, window, |page, window, _| {
            page.step_paragraph(false, window)
        });
        assert_eq!(word_at(&page, window), "The", "its own start first");
        act(&page, window, |page, window, _| {
            page.step_paragraph(false, window)
        });
        assert_eq!(word_at(&page, window), "Second");
        act(&page, window, |page, window, _| page.to_top(window));
        act(&page, window, |page, window, _| page.step_rows(-3, window));
        assert_eq!(word_at(&page, window), "One", "never above the top");
    }

    #[gpui::test]
    fn the_last_line_gets_its_time_and_then_it_ends(cx: &mut TestAppContext) {
        let (_, page, window) = mount(cx, "One line.\n\n");
        act(&page, window, |page, window, _| {
            let line = page.line_height().unwrap();
            assert!(!page.advance(line * 0.4, window).at_end);
            assert!(page.remaining(window) > 0.0);
            assert!(page.advance(line, window).at_end);
            assert_eq!(page.remaining(window), 0.0);
            assert!(!page.to_top(window).at_end);
        });
        let (_, page, window) = mount(cx, "\n \n");
        assert!(page.read_with(window, |page, _| page.is_empty()));
    }

    #[gpui::test]
    fn time_goes_by_the_distance_left(cx: &mut TestAppContext) {
        let (_, page, window) = mount(cx, TEXT);
        act(&page, window, |page, window, _| {
            let mut last = page.remaining(window);
            loop {
                let moved = page.advance(7.0, window);
                let left = page.remaining(window);
                assert!(left <= last, "{left} after {last}");
                if moved.at_end {
                    break;
                }
                // Measured rows replace estimated ones along the way; near the
                // end every one is measured.
                last = left;
            }
        });
    }

    #[gpui::test]
    fn added_text_keeps_the_place_and_new_text_starts_at_the_top(cx: &mut TestAppContext) {
        let (_, page, window) = mount(cx, TEXT);
        act(&page, window, |page, window, _| {
            page.step_paragraph(true, window)
        });
        act(&page, window, |page, window, cx| {
            page.set_text(format!("{TEXT}More."), true, window, cx);
        });
        assert_eq!(word_at(&page, window), "Second");
        act(&page, window, |page, window, cx| {
            page.set_text("Something else.", false, window, cx);
        });
        assert_eq!(word_at(&page, window), "Something");
    }

    #[gpui::test]
    fn a_click_on_a_blank_line_goes_to_the_next_words(cx: &mut TestAppContext) {
        let (_, page, window) = mount(cx, "First.\n\nSecond.\n\nThird.");
        act(&page, window, |page, window, _| {
            let line = page.line_height().unwrap();
            // The first row's top is the reading line's: 30 % of 300 px.
            page.jump_to(90.0 + line * 1.5, window);
        });
        assert_eq!(word_at(&page, window), "Second.");
    }

    #[gpui::test]
    fn right_to_left_rows_start_with_the_first_words(cx: &mut TestAppContext) {
        let text = "\u{5d0}\u{5d1}\u{5d2} \u{5d3}\u{5d4}\u{5d5} ".repeat(20);
        let (_, page, window) = mount(cx, &text);
        act(&page, window, |page, window, _| {
            assert!(page.blocks[0].rtl);
            let Some(wrapped) = page.wrap(0, window) else {
                panic!("nothing wrapped")
            };
            let Wrapped::Rows(rows) = &*wrapped else {
                panic!("wrapped by position")
            };
            assert!(rows.len() > 1);
            assert_eq!(rows[0].0, 0);
            let words = page.text();
            for pair in rows.windows(2) {
                assert!(pair[0].0 < pair[1].0);
                assert!(words[..pair[1].0].ends_with(' '), "cut inside a word");
            }
            let width = page.layout.unwrap().width;
            assert!(
                rows.iter()
                    .all(|(_, line)| f32::from(line.width()) <= width)
            );
            for row in 0..rows.len() as u32 {
                let start = wrapped.row_start(row, px(46.0));
                assert_eq!(wrapped.row_of(start, px(46.0)), row);
            }
        });
        assert!(starts_right_to_left(
            "1. \u{645}\u{631}\u{62d}\u{628}\u{627}"
        ));
        assert!(!starts_right_to_left("Hello \u{5d0}"));
    }

    #[test]
    fn a_very_long_paragraph_is_cut_between_words() {
        let text = "word ".repeat(5_000) + "\nnext";
        let blocks = split(&text);
        assert!(blocks.len() > 8);
        for block in &blocks[..blocks.len() - 2] {
            assert!(block.range.len() <= PART_BYTES);
            assert!(text[block.range.clone()].ends_with("word"));
        }
        // No space to cut at, in letters of several bytes.
        let dense = "\u{6f22}".repeat(4_000);
        let blocks = split(&dense);
        assert_eq!(
            blocks.iter().map(|block| block.chars).sum::<u32>(),
            4_000,
            "no letter is lost"
        );
    }

    /// The veil over the read part leaves the muted ink, whose contrast the
    /// themes keep.
    #[test]
    fn what_was_read_has_the_muted_ink() {
        for theme in [&DARK, &LIGHT] {
            let channel = |color: u32| ((color >> 24) & 0xff) as f32;
            let veil = read_veil(theme.foreground, theme.muted_foreground, theme.glass_solid);
            let seen = channel(theme.foreground) * (1.0 - veil) + channel(theme.glass_solid) * veil;
            assert!(
                (seen - channel(theme.muted_foreground)).abs() < 2.0,
                "{seen}"
            );
        }
    }
}
