//! The page vocabulary (`components/page.tsx`). There is no page column:
//! every page fills its pane edge to edge, and pages compose these pieces
//! instead of hand-rolling grids.
//!
//! - [`ConfigGrid`]: flush sections in one column, two from 940 px of page
//!   (`@min-[940px]/page`), with a hairline between the columns.
//! - [`Gallery`]: picture cards that fill by width
//!   (`repeat(auto-fill, minmax(180px, 1fr))`, gap 12).
//! - [`PageStack`]: one column of flush sections.
//!
//! CSS answers `auto-fill` and the container query in layout; GPUI's grid
//! takes a fixed track count, so the grid and the gallery measure their own
//! width (the page's, as they are flush) and redraw once when it changes.

use gpui::{
    AnyElement, App, Bounds, ElementId, Entity, IntoElement, Pixels, ScrollHandle, SharedString,
    Window, div, prelude::*, px,
};
use gpui_base::ElementExt as _;
use smallvec::SmallVec;

use crate::{
    scroll_area::ScrollArea,
    theme::{Appearance, hsla, resolve},
};

/// The one page breakpoint: two config columns from here.
pub const CONFIG_GRID_TWO_COLUMNS: f32 = 940.0;
/// The shell's sidebar (`w-52`): the page is the window less it, the width
/// Electron's `@container/page` queries.
pub const SHELL_SIDEBAR: f32 = 208.0;

/// The page's width: the window less the shell's sidebar, known before any
/// layout, so a page's breakpoint never waits for a measured frame.
pub fn page_width(window: &Window) -> f32 {
    f32::from(window.viewport_size().width) - SHELL_SIDEBAR
}
/// The gallery's gap (`gap-3`).
pub const GALLERY_GAP: f32 = 12.0;

/// The width an element had in its last frame, kept between frames.
pub(crate) fn measured_width(id: &ElementId, window: &mut Window, cx: &mut App) -> Entity<f32> {
    window.use_keyed_state(
        gpui::SharedString::from(format!("{id}/measured-width")),
        cx,
        |_, _| 0.0_f32,
    )
}

/// Records `bounds`' width; when it changed, the window draws again so the
/// layout that depends on it follows on the next frame.
pub(crate) fn record_width(
    state: &Entity<f32>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let width = f32::from(bounds.size.width);
    if (state.read(cx) - width).abs() > 0.5 {
        state.update(cx, |w, _| *w = width);
        // Notify the view that drew it as well: a next-frame callback alone
        // can wait while the window is inactive and frame-limited.
        cx.notify(window.current_view());
        // `refresh` is a no-op while the window draws, and prepaint
        // is drawing: ask for it from the next frame, where it
        // re-renders every view with the new width.
        window.on_next_frame(|window, _| window.refresh());
    }
}

type SectionsFor = Box<dyn FnOnce(bool) -> Vec<AnyElement>>;

/// One column of a two-column grid: CSS `minmax(min, <fr>fr)`. The columns
/// share the row by their `fr`, and one never narrows under its `min`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track {
    pub fr: f32,
    pub min: f32,
}

impl Track {
    /// `minmax(0, <fr>fr)`.
    pub const fn fr(fr: f32) -> Self {
        Track { fr, min: 0.0 }
    }

    /// `minmax(<min>px, <fr>fr)`.
    pub const fn min(self, min: f32) -> Self {
        Track { fr: self.fr, min }
    }
}

/// `grid-cols-2`: equal halves (`ConfigGrid`'s default).
pub const CONFIG_GRID_TRACKS: [Track; 2] = [Track::fr(1.0), Track::fr(1.0)];
/// `SCENE_GRID`: the canvas and its sources | the overlays.
pub const SCENE_GRID: [Track; 2] = [Track::fr(1.3), Track::fr(1.0)];
/// `CAPTIONS_GRID`: the preview | the controls, never under 380 px.
pub const CAPTIONS_GRID: [Track; 2] = [Track::fr(1.2), Track::fr(0.8).min(380.0)];
/// `LIVESTREAM_SETUP_GRID`: destinations and details | output and health.
pub const LIVESTREAM_SETUP_GRID: [Track; 2] = [Track::fr(1.5), Track::fr(1.0)];
/// `CLEAN_CUT_REVIEW_GRID`: the player | the transcript.
pub const CLEAN_CUT_REVIEW_GRID: [Track; 2] = [Track::fr(1.0), Track::fr(1.15)];

/// A column of a two-column grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigColumn {
    Lead,
    Trail,
}

impl ConfigColumn {
    const fn index(self) -> usize {
        match self {
            ConfigColumn::Lead => 0,
            ConfigColumn::Trail => 1,
        }
    }

    const fn scroll_suffix(self) -> &'static str {
        match self {
            ConfigColumn::Lead => "lead-scroll",
            ConfigColumn::Trail => "trail-scroll",
        }
    }
}

#[derive(Clone, Default)]
struct ColumnScroll {
    enabled: bool,
    handle: Option<ScrollHandle>,
}

/// Flush sections in one column, two from 940 px of page with a hairline
/// between the columns. Rows stretch: a short section leaves the pane's
/// background below it. [`ConfigGrid::pair`] is `CONFIG_GRID_PAIR`: two
/// sections that fill the visible height side by side, so the column
/// hairline runs to the foot however short the page is.
#[derive(IntoElement)]
pub struct ConfigGrid {
    id: ElementId,
    two_columns: Option<bool>,
    pair: bool,
    children: SmallVec<[AnyElement; 4]>,
    /// Sections built once the grid knows its column count.
    sections_for: Option<SectionsFor>,
    tracks: [Track; 2],
    scroll: [ColumnScroll; 2],
    appearance: Option<Appearance>,
}

impl ConfigGrid {
    pub fn new(id: impl Into<ElementId>) -> Self {
        ConfigGrid {
            id: id.into(),
            two_columns: None,
            pair: false,
            children: SmallVec::new(),
            sections_for: None,
            tracks: CONFIG_GRID_TRACKS,
            scroll: [ColumnScroll::default(), ColumnScroll::default()],
            appearance: None,
        }
    }

    /// The two columns' widths, as Electron's page grids set them
    /// (`grid-cols-[minmax(0,1.3fr)_minmax(0,1fr)]`): [`SCENE_GRID`],
    /// [`CAPTIONS_GRID`], [`LIVESTREAM_SETUP_GRID`], [`CLEAN_CUT_REVIEW_GRID`].
    pub fn tracks(mut self, tracks: [Track; 2]) -> Self {
        self.tracks = tracks;
        self
    }

    /// In two columns, this column scrolls on its own while the other stays
    /// in view (Captions: the controls scroll beside the pinned preview,
    /// Electron's `CAPTIONS_PREVIEW_PIN`). Can be called for both columns
    /// when each side scrolls independently (Scene). The grid then takes the
    /// rest of the page's height, as [`Self::pair`] does, so put it in a pane
    /// that does not scroll itself; stacked, nothing scrolls inside the grid.
    /// For a grid of two sections.
    pub fn scroll_column(mut self, column: ConfigColumn) -> Self {
        self.scroll[column.index()].enabled = true;
        self
    }

    /// Like [`Self::scroll_column`], wired to a caller-owned [`ScrollHandle`]
    /// so the screen can scroll a section into view or reset scroll position.
    pub fn scroll_column_with_handle(mut self, column: ConfigColumn, handle: ScrollHandle) -> Self {
        self.scroll[column.index()] = ColumnScroll {
            enabled: true,
            handle: Some(handle),
        };
        self
    }

    /// Forces the column count when the screen already knows the page's
    /// width; otherwise the grid measures its own (flush, so the page's).
    pub fn two_columns(mut self, two: bool) -> Self {
        self.two_columns = Some(two);
        self
    }

    /// `CONFIG_GRID_PAIR`: the grid takes the rest of the page's height
    /// (`flex-1`), and in two columns its row stretches to fill it.
    pub fn pair(mut self, pair: bool) -> Self {
        self.pair = pair;
        self
    }

    /// Builds the sections once the grid has chosen its columns: `build`
    /// gets `true` for two. CONFIG_GRID_PAIR's sections drop their bottom
    /// hairline in two columns (`[&>*]:border-b-0`, the column rule divides
    /// them) and keep it stacked, where it separates the halves; a screen
    /// draws that from the flag instead of measuring the page itself. Runs
    /// after any `child`ren.
    pub fn children_for(mut self, build: impl FnOnce(bool) -> Vec<AnyElement> + 'static) -> Self {
        self.sections_for = Some(Box::new(build));
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl ParentElement for ConfigGrid {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ConfigGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        // The page's width, from the window: a measured width chained
        // through a second measured layout (Chat's segments inside it) kept
        // the first frame's choice.
        let two = self
            .two_columns
            .unwrap_or_else(|| page_width(window) >= CONFIG_GRID_TWO_COLUMNS);
        let any_scroll = two && (self.scroll[0].enabled || self.scroll[1].enabled);
        let both_scroll = two && self.scroll[0].enabled && self.scroll[1].enabled;
        // A column that scrolls on its own needs the grid to have a height.
        let fill = self.pair || any_scroll;
        let tracks = self.tracks;
        let id = self.id.clone();
        let scroll = self.scroll;
        let appearance = self.appearance;
        let mut children = self.children;
        if let Some(build) = self.sections_for {
            children.extend(build(two));
        }
        let grid = div()
            .id(self.id)
            .w_full()
            .flex()
            .flex_col()
            .when(fill, |grid| grid.flex_1().min_h(px(0.0)));
        if !two {
            return grid.children(children);
        }
        // One column: `minmax(min, fr)` as a flex item (basis 0, grows by
        // its fr, never under its min); a column that scrolls wraps its
        // section in a ScrollArea of the row's height.
        let cell =
            |track: Track, column: ConfigColumn, content: Option<AnyElement>, first: bool| {
                let mut cell = div()
                    .flex()
                    .flex_col()
                    .flex_basis(px(0.0))
                    .min_w(px(track.min))
                    .min_h(px(0.0));
                cell.style().flex_grow = Some(track.fr);
                cell.style().flex_shrink = Some(1.0);
                let cell = cell.when(column == ConfigColumn::Lead, |cell| {
                    // `[&>*:nth-child(odd)]:border-r`: the column hairline.
                    cell.border_r_1().border_color(hsla(t.border))
                });
                let column_scroll = &scroll[column.index()];
                if first && column_scroll.enabled {
                    let scroll_id = if both_scroll {
                        SharedString::from(format!("{}/{}", id, column.scroll_suffix()))
                    } else {
                        SharedString::from(format!("{}/scroll", id))
                    };
                    let mut area = ScrollArea::new(scroll_id).children(content);
                    if let Some(handle) = column_scroll.handle.clone() {
                        area = area.handle(handle);
                    }
                    if let Some(appearance) = appearance {
                        area = area.appearance(appearance);
                    }
                    cell.child(area.into_any_element())
                } else {
                    cell.children(content)
                }
            };
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut cells = children.into_iter().peekable();
        while let Some(left) = cells.next() {
            let right = cells.next();
            let first = rows.is_empty();
            rows.push(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .when(fill && first, |row| row.flex_1().min_h(px(0.0)))
                    .child(cell(tracks[0], ConfigColumn::Lead, Some(left), first))
                    .child(cell(tracks[1], ConfigColumn::Trail, right, first))
                    .into_any_element(),
            );
        }
        grid.children(rows)
    }
}

/// Picture cards that fill by width: 180 px tracks, 160 when `dense`, at
/// most five a row with `rows_of_five`; the cards share the row's spare
/// width (`1fr`), 12 px apart.
#[derive(IntoElement)]
pub struct Gallery {
    id: ElementId,
    dense: bool,
    rows_of_five: bool,
    children: SmallVec<[AnyElement; 8]>,
}

impl Gallery {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Gallery {
            id: id.into(),
            dense: false,
            rows_of_five: false,
            children: SmallVec::new(),
        }
    }

    /// Smaller cards (10 rem), for a picker inside a dialog.
    pub fn dense(mut self, dense: bool) -> Self {
        self.dense = dense;
        self
    }

    /// At most five cards a row, shrinking to 11 rem so five fit the default
    /// window: ten cards read as two rows of five.
    pub fn rows_of_five(mut self, rows_of_five: bool) -> Self {
        self.rows_of_five = rows_of_five;
        self
    }
}

impl ParentElement for Gallery {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// How many `auto-fill` tracks of at least `min` fit `width` with `gap`.
pub fn gallery_columns(width: f32, dense: bool, rows_of_five: bool) -> u16 {
    let min = if dense {
        160.0
    } else if rows_of_five {
        // `minmax(max(11rem, (100% - 3rem) / 5 - 1px), 1fr)`.
        (176.0_f32).max((width - 4.0 * GALLERY_GAP) / 5.0 - 1.0)
    } else {
        180.0
    };
    let fit = ((width + GALLERY_GAP) / (min + GALLERY_GAP)).floor();
    fit.clamp(1.0, u16::MAX as f32) as u16
}

impl RenderOnce for Gallery {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let width = measured_width(&self.id, window, cx);
        let columns = gallery_columns(*width.read(cx), self.dense, self.rows_of_five);
        div()
            .id(self.id)
            .w_full()
            .grid()
            .grid_cols(columns)
            .gap(px(GALLERY_GAP))
            .on_prepaint(move |bounds, window, cx| record_width(&width, bounds, window, cx))
            .children(self.children)
    }
}

/// A single column of flush sections (`flex flex-col`).
#[derive(IntoElement, Default)]
pub struct PageStack {
    children: SmallVec<[AnyElement; 4]>,
}

impl PageStack {
    pub fn new() -> Self {
        PageStack::default()
    }
}

impl ParentElement for PageStack {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for PageStack {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().w_full().flex().flex_col().children(self.children)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Modifiers, PlatformInput, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext,
        TouchPhase, point, size,
    };

    #[test]
    fn gallery_fills_by_width() {
        assert_eq!(gallery_columns(0.0, false, false), 1);
        assert_eq!(gallery_columns(179.0, false, false), 1);
        // 4 × 180 + 3 × 12 = 756.
        assert_eq!(gallery_columns(756.0, false, false), 4);
        assert_eq!(gallery_columns(755.0, false, false), 3);
        assert_eq!(gallery_columns(756.0, true, false), 4);
        // Five a row at most, however wide.
        assert_eq!(gallery_columns(2400.0, false, true), 5);
        assert_eq!(gallery_columns(940.0, false, true), 5);
    }

    struct DualScrollHost {
        two_columns: bool,
        page_scroll: ScrollHandle,
        lead_scroll: ScrollHandle,
        trail_scroll: ScrollHandle,
    }

    impl gpui::Render for DualScrollHost {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let lead = div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(200.0))
                        .w_full()
                        .debug_selector(|| "lead-canvas".into()),
                )
                .child(div().h(px(1200.0)).w_full());
            let trail = div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(200.0))
                        .w_full()
                        .debug_selector(|| "trail-top".into()),
                )
                .child(div().h(px(1400.0)).w_full());
            let grid = ConfigGrid::new("test-scene-grid")
                .tracks(SCENE_GRID)
                .two_columns(self.two_columns)
                .scroll_column_with_handle(ConfigColumn::Lead, self.lead_scroll.clone())
                .scroll_column_with_handle(ConfigColumn::Trail, self.trail_scroll.clone())
                .child(lead)
                .child(trail);
            let body = if self.two_columns {
                grid.into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .child(
                        ScrollArea::new("test-page-scroll")
                            .handle(self.page_scroll.clone())
                            .child(grid),
                    )
                    .into_any_element()
            };
            div()
                .flex()
                .flex_col()
                .size_full()
                .min_h(px(0.0))
                .child(body)
        }
    }

    fn wheel(window: &mut gpui::VisualTestContext, at: gpui::Point<Pixels>, dy: f32) {
        window.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: at,
                    delta: ScrollDelta::Pixels(point(px(0.0), px(-dy))),
                    modifiers: Modifiers::none(),
                    touch_phase: TouchPhase::Moved,
                    source: ScrollSource::Pointer,
                }),
                cx,
            );
        });
        window.run_until_parked();
    }

    #[gpui::test]
    fn dual_scroll_columns_move_independently_in_wide_mode(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let page_scroll = ScrollHandle::new();
        let lead_scroll = ScrollHandle::new();
        let trail_scroll = ScrollHandle::new();
        let handle = cx.open_window(size(px(1200.0), px(600.0)), |_, _| DualScrollHost {
            two_columns: true,
            page_scroll: page_scroll.clone(),
            lead_scroll: lead_scroll.clone(),
            trail_scroll: trail_scroll.clone(),
        });
        let mut window = gpui::VisualTestContext::from_window(handle.into(), cx);
        window.run_until_parked();

        assert!(
            lead_scroll.max_offset().y > px(400.0),
            "lead column should overflow vertically: {:?}",
            lead_scroll.max_offset()
        );
        assert!(
            trail_scroll.max_offset().y > px(600.0),
            "trail column should overflow vertically: {:?}",
            trail_scroll.max_offset()
        );

        let lead_before = window.debug_bounds("lead-canvas").expect("lead-canvas");
        let trail_before = window.debug_bounds("trail-top").expect("trail-top");

        // Scrolling over the right column moves only the right column; the left
        // canvas stays pinned at the exact same screen position.
        wheel(&mut window, trail_before.center(), 240.0);
        let lead_after_trail_scroll = window.debug_bounds("lead-canvas").expect("lead-canvas");
        let trail_after_trail_scroll = window.debug_bounds("trail-top").expect("trail-top");
        assert!(
            trail_scroll.offset().y < px(-100.0),
            "trail scroll offset should move down: {:?}",
            trail_scroll.offset()
        );
        assert_eq!(
            lead_scroll.offset().y,
            px(0.0),
            "lead scroll offset must not move when scrolling trail"
        );
        assert_eq!(
            lead_after_trail_scroll, lead_before,
            "lead canvas bounds must stay fixed while scrolling trail"
        );
        assert!(
            trail_after_trail_scroll.origin.y < trail_before.origin.y - px(100.0),
            "trail content must move up as trail scrolls down"
        );

        // Scrolling over the left column moves only the left column so tall
        // lead content stays reachable without losing the right pane's offset.
        let trail_offset_before_lead_scroll = trail_scroll.offset().y;
        wheel(&mut window, lead_before.center(), 180.0);
        assert!(
            lead_scroll.offset().y < px(-100.0),
            "lead scroll offset should move down: {:?}",
            lead_scroll.offset()
        );
        assert_eq!(
            trail_scroll.offset().y,
            trail_offset_before_lead_scroll,
            "trail scroll offset must not move when scrolling lead"
        );
    }

    #[gpui::test]
    fn narrow_mode_falls_back_to_single_page_scroll(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let page_scroll = ScrollHandle::new();
        let lead_scroll = ScrollHandle::new();
        let trail_scroll = ScrollHandle::new();
        let handle = cx.open_window(size(px(800.0), px(600.0)), |_, _| DualScrollHost {
            two_columns: false,
            page_scroll: page_scroll.clone(),
            lead_scroll: lead_scroll.clone(),
            trail_scroll: trail_scroll.clone(),
        });
        let mut window = gpui::VisualTestContext::from_window(handle.into(), cx);
        window.run_until_parked();

        assert!(
            page_scroll.max_offset().y > px(1000.0),
            "stacked page should scroll as one: {:?}",
            page_scroll.max_offset()
        );
        assert_eq!(
            lead_scroll.max_offset().y,
            px(0.0),
            "lead column must not nest a scroll view when stacked"
        );
        assert_eq!(
            trail_scroll.max_offset().y,
            px(0.0),
            "trail column must not nest a scroll view when stacked"
        );

        let lead_before = window.debug_bounds("lead-canvas").expect("lead-canvas");
        wheel(&mut window, lead_before.center(), 200.0);
        assert!(
            page_scroll.offset().y < px(-100.0),
            "outer page scroll should move in narrow stacked mode: {:?}",
            page_scroll.offset()
        );
    }

    struct SingleScrollHost;

    impl gpui::Render for SingleScrollHost {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let lead = div()
                .h(px(220.0))
                .w_full()
                .debug_selector(|| "pinned-lead".into());
            let trail = div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(200.0))
                        .w_full()
                        .debug_selector(|| "scrolling-trail".into()),
                )
                .child(div().h(px(1200.0)).w_full());
            div().flex().flex_col().size_full().min_h(px(0.0)).child(
                ConfigGrid::new("test-single-scroll-grid")
                    .tracks(CAPTIONS_GRID)
                    .two_columns(true)
                    .scroll_column(ConfigColumn::Trail)
                    .child(lead)
                    .child(trail),
            )
        }
    }

    #[gpui::test]
    fn single_scroll_column_keeps_other_column_pinned(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let handle = cx.open_window(size(px(1200.0), px(600.0)), |_, _| SingleScrollHost);
        let mut window = gpui::VisualTestContext::from_window(handle.into(), cx);
        window.run_until_parked();

        let lead_before = window.debug_bounds("pinned-lead").expect("pinned-lead");
        let trail_before = window
            .debug_bounds("scrolling-trail")
            .expect("scrolling-trail");

        wheel(&mut window, trail_before.center(), 240.0);

        let lead_after = window.debug_bounds("pinned-lead").expect("pinned-lead");
        let trail_after = window
            .debug_bounds("scrolling-trail")
            .expect("scrolling-trail");
        assert_eq!(lead_after, lead_before);
        assert!(trail_after.origin.y < trail_before.origin.y - px(100.0));
    }
}
