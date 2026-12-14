//! ListRow and GroupedList (`components/list-row.tsx`): the one row for
//! every icon, title and meta list, and the inset grouped list it sits in.
//!
//! A row is 32 px (28 px compact): an optional leading control, a 20 px
//! icon tile on the chip radius, the title, inline secondary context, then
//! right-aligned status icons and a secondary meta label. A row is a fact
//! unless it says otherwise: [`ListRow::interactive`] adds the hover, and
//! [`ListRow::on_click`] makes the whole row one button (pointer, Enter and
//! Space, focus) with the inset focus ring. Selection is the accent block.
//!
//! A grouped list (macOS Settings style) puts like things in one inset
//! group split by hairlines, under an optional [`SectionLabel`]. Its rows
//! lose their own rounding, as the React rows do inside `grouped-list`.
//!
//! A [`ListRadioGroup`] makes a grouped list's rows one radio group, as
//! Electron's `<div role="radiogroup">` around `<ListRow role="radio">`
//! rows (Videorc's Alive "Moves", `buddy-avatar-section.tsx`): each
//! [`ListRow::radio`] row is a radio with its checked state and its
//! "n of m", the group has one tab stop (the checked row, else the first
//! enabled one), and the arrows and Home / End move the focus between
//! enabled rows, wrapping, without choosing (Electron's rows move focus
//! only; Enter, Space or a click chooses, through the row's `on_click`).

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Axis, ClickEvent, ElementId, FocusHandle, FontWeight, IntoElement, KeyBinding,
    SharedString, Window, div, prelude::*, px,
};
use gpui_base::actions::{SelectDown, SelectFirst, SelectLast, SelectLeft, SelectRight, SelectUp};
use smallvec::SmallVec;

use crate::{
    chrome::focus_ring,
    section_label::SectionLabel,
    segmented_control::{tab_stop, target_index},
    tabular_nums::TabularNums,
    theme::{Appearance, TypeScale, hsla, resolve},
    tokens::{radius, size, text},
};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Moves a [`ListRadioGroup`]'s focus: by `Some(±1)`, or to the first
/// (`None`) or last (`Some(0)`) enabled row.
type MoveFocus = Rc<dyn Fn(Option<isize>, &mut Window, &mut App)>;

const RADIO_GROUP_CONTEXT: &str = "ListRadioGroup";

/// Bind the arrow and Home / End keys for every [`ListRadioGroup`]. Call
/// once from [`crate::init`].
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", SelectLeft, Some(RADIO_GROUP_CONTEXT)),
        KeyBinding::new("right", SelectRight, Some(RADIO_GROUP_CONTEXT)),
        KeyBinding::new("up", SelectUp, Some(RADIO_GROUP_CONTEXT)),
        KeyBinding::new("down", SelectDown, Some(RADIO_GROUP_CONTEXT)),
        KeyBinding::new("home", SelectFirst, Some(RADIO_GROUP_CONTEXT)),
        KeyBinding::new("end", SelectLast, Some(RADIO_GROUP_CONTEXT)),
    ]);
}

/// Where a radio row sits in its [`ListRadioGroup`] (set by the group).
struct RadioPlace {
    position: usize,
    size: usize,
    tab_stop: bool,
    focus: FocusHandle,
}

/// A row a [`GroupedList`] can hold flush: it drops its own rounding.
pub trait GroupedRow: IntoElement {
    fn grouped(self) -> Self;
}

#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    title: SharedString,
    /// Normal-weight count after the semibold title ("Moments · 1"), its
    /// digits at one width (`font-normal tabular-nums`).
    title_count: Option<SharedString>,
    leading: Option<AnyElement>,
    icon: Option<AnyElement>,
    context: Option<SharedString>,
    alias: Option<AnyElement>,
    status_icons: SmallVec<[AnyElement; 2]>,
    meta: Option<SharedString>,
    /// An element in the meta slot (a Switch, a StatusBadge).
    meta_element: Option<AnyElement>,
    children: SmallVec<[AnyElement; 2]>,
    selected: bool,
    interactive: Option<bool>,
    compact: bool,
    /// `h-auto`: the row grows with its content (a poster, two lines) from
    /// `min_height`, padded `py`.
    auto_height: bool,
    min_height: Option<f32>,
    py: Option<f32>,
    /// The gap between the row's parts (10 px; Clean cut's recordings `gap-3`).
    gap: Option<f32>,
    /// No horizontal padding (Electron `px-0` flush rows).
    flush: bool,
    disabled: bool,
    grouped: bool,
    on_click: Option<ClickHandler>,
    appearance: Option<Appearance>,
    /// Digits of one width in the context ([`ListRow::tabular_context`]).
    tabular_context: bool,
    /// ... and in the meta ([`ListRow::tabular_meta`]).
    tabular_meta: bool,
    /// A radio row, checked or not ([`ListRow::radio`]).
    radio: Option<bool>,
    /// Its place in a [`ListRadioGroup`].
    radio_place: Option<RadioPlace>,
}

impl ListRow {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        ListRow {
            id: id.into(),
            title: title.into(),
            title_count: None,
            leading: None,
            icon: None,
            context: None,
            alias: None,
            status_icons: SmallVec::new(),
            meta: None,
            meta_element: None,
            children: SmallVec::new(),
            selected: false,
            interactive: None,
            compact: false,
            auto_height: false,
            min_height: None,
            py: None,
            gap: None,
            flush: false,
            disabled: false,
            grouped: false,
            on_click: None,
            appearance: None,
            tabular_context: false,
            tabular_meta: false,
            radio: None,
            radio_place: None,
        }
    }

    /// Count in normal weight beside the semibold title (" · 1").
    pub fn title_count(mut self, count: impl Into<SharedString>) -> Self {
        self.title_count = Some(count.into());
        self
    }

    /// Drop horizontal padding (`px-0`).
    pub fn flush(mut self, flush: bool) -> Self {
        self.flush = flush;
        self
    }

    /// A control before the title (a sound's play button), never clipped
    /// like the icon tile.
    pub fn leading(mut self, leading: impl IntoElement) -> Self {
        self.leading = Some(leading.into_any_element());
        self
    }

    /// The icon tile's content: an app or source icon, the colourful slot.
    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    /// Inline secondary context after the title (platform, owner, kind).
    pub fn context(mut self, context: impl Into<SharedString>) -> Self {
        self.context = Some(context.into());
        self
    }

    /// Key chips right after the context (an alias).
    pub fn alias(mut self, alias: impl IntoElement) -> Self {
        self.alias = Some(alias.into_any_element());
        self
    }

    /// A small status icon just before the meta label.
    pub fn status_icon(mut self, icon: impl IntoElement) -> Self {
        self.status_icons.push(icon.into_any_element());
        self
    }

    /// Right-aligned secondary metadata ("Command", "Connected").
    pub fn meta(mut self, meta: impl Into<SharedString>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    /// The context's digits at one width, as Electron's `<span
    /// className="tabular-nums">` around a duration or a recording's facts.
    pub fn tabular_context(mut self) -> Self {
        self.tabular_context = true;
        self
    }

    /// The meta's digits at one width, as Electron's
    /// `<span className="tabular-nums">` around a time, a size or a count.
    pub fn tabular_meta(mut self) -> Self {
        self.tabular_meta = true;
        self
    }

    /// An element in the right-aligned meta slot, after any meta text:
    /// Electron's ListRowButton puts a Switch there (Avatar Profile).
    pub fn meta_element(mut self, meta: impl IntoElement) -> Self {
        self.meta_element = Some(meta.into_any_element());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// The hover affordance. Off for a fact row; on by default for a row
    /// that is one button.
    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = Some(interactive);
        self
    }

    /// 28 px instead of 32 px.
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// `h-auto py-1.5`: the row grows with its content (Clean cut's 64×36
    /// poster makes a 48 px row) and never falls under its usual height or
    /// [`Self::min_height`].
    pub fn auto_height(mut self, auto: bool) -> Self {
        self.auto_height = auto;
        self
    }

    /// The least height of an [`Self::auto_height`] row (Sources' device rows: 40).
    pub fn min_height(mut self, height: f32) -> Self {
        self.min_height = Some(height);
        self
    }

    /// Vertical padding of an [`Self::auto_height`] row (6 px by default).
    pub fn py(mut self, py: f32) -> Self {
        self.py = Some(py);
        self
    }

    /// The gap between the leading control, icon, words and end cluster.
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = Some(gap);
        self
    }

    /// A row that is a button, disabled: faded, its title in muted ink.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Makes the row a radio (role radio, checked or not) instead of a
    /// button: Electron's `<ListRow role="radio" aria-checked>`. Its
    /// [`Self::on_click`] chooses it (a click, Enter or Space on an
    /// unchecked row; a checked one stays as it is). Put radio rows in a
    /// [`ListRadioGroup`], which gives them one tab stop and the arrows. A
    /// radio row has no stretched meta control. The look is the caller's:
    /// Electron's worn row is also `selected` with the meta "Wearing".
    pub fn radio(mut self, checked: bool) -> Self {
        self.radio = Some(checked);
        self
    }

    /// Makes the whole row one button.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl ParentElement for ListRow {
    /// Controls in the row's right cluster, before the status icons.
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl GroupedRow for ListRow {
    fn grouped(mut self) -> Self {
        self.grouped = true;
        self
    }
}

impl RenderOnce for ListRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (tabular_context, tabular_meta) = (self.tabular_context, self.tabular_meta);
        let t = resolve(self.appearance, window, cx);
        let is_button = self.on_click.is_some() || self.radio.is_some();
        let interactive = self.interactive.unwrap_or(is_button) && !self.disabled;
        let height = if self.compact {
            size::ROW_COMPACT
        } else {
            size::ROW
        };
        let corner = if self.grouped { 0.0 } else { radius::ROW };
        let tile = self.icon.map(|icon| {
            div()
                .flex_none()
                .min_w(px(20.0))
                .min_h(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(radius::CHIP))
                .overflow_hidden()
                .child(icon)
        });
        let row_name = self.title.clone();
        let words = div()
            .min_w(px(0.0))
            .flex()
            .items_baseline()
            .gap(px(8.0))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(hsla(if self.disabled {
                        t.muted_foreground
                    } else {
                        t.foreground
                    }))
                    .font_weight(FontWeight::MEDIUM)
                    // Words a screen reader reads (GPUI puts no bare string in
                    // the accessibility tree); a clickable row's button is
                    // named for the title too.
                    .child(crate::label::static_text_with_id(
                        SharedString::from(format!("{}/title", self.id)),
                        self.title.clone(),
                    ))
                    .children(self.title_count.map(|count| {
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .tabular_nums()
                            .child(format!(" · {count}"))
                    })),
            )
            .children(self.context.map(|context| {
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(hsla(t.muted_foreground))
                    .when(tabular_context, |context| context.tabular_nums())
                    .child(crate::label::static_text_with_id(
                        SharedString::from(format!("{}/context", self.id)),
                        context,
                    ))
            }))
            .children(self.alias);
        let has_status = !self.status_icons.is_empty();
        // Electron's end cluster (`ml-auto flex shrink-0 items-center
        // gap-2`) is there only when it holds something.
        let has_end = !self.children.is_empty()
            || has_status
            || self.meta.is_some()
            || self.meta_element.is_some();
        // A row button with a control in it (a Switch in the meta slot) is
        // Electron's ListRowButton: the button is stretched over the row
        // (`after:absolute after:inset-0`) and the control sits on top of
        // it, never inside it.
        let stretched =
            self.radio.is_none() && self.on_click.is_some() && self.meta_element.is_some();
        let end = div()
            .flex_none()
            .ml_auto()
            .flex()
            .items_center()
            .gap(px(8.0))
            .children(self.children)
            .when(has_status, |end| {
                end.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(hsla(t.muted_foreground))
                        .children(self.status_icons),
                )
            })
            .children(self.meta.map(|meta| {
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .when(tabular_meta, |meta| meta.tabular_nums())
                    .child(crate::label::static_text_with_id(
                        SharedString::from(format!("{}/meta", self.id)),
                        meta,
                    ))
            }))
            .children(self.meta_element);
        let pad_x = if self.flush { 0.0 } else { 12.0 };
        let auto_height = self.auto_height;
        let min_height = self.min_height.unwrap_or(height);
        let pad_y = self.py.unwrap_or(6.0);
        let gap = self.gap.unwrap_or(10.0);
        let content = |row: gpui::Div, overlay: Option<AnyElement>| {
            row.w_full()
                .relative()
                .when(!auto_height, |row| row.h(px(height)))
                .when(auto_height, |row| row.min_h(px(min_height)).py(px(pad_y)))
                .flex()
                .items_center()
                .gap(px(gap))
                .px(px(pad_x))
                .rounded(px(corner))
                .text_size(px(14.0))
                .line_height(px(20.0))
                .when(self.selected, |row| row.bg(hsla(t.accent)))
                // Painted first, so everything after it (the words pass
                // clicks through; a control takes its own) is on top.
                .children(overlay)
                .children(self.leading)
                .children(tile)
                // No spacer: `ml-auto` pushes the end cluster right, so the
                // words pay one gap, not two (a spacer cost them 10 px: G5f2e,
                // the Show stage's backstage names cut short).
                .child(words)
                .when(has_end, |row| row.child(end))
        };
        if let Some(checked) = self.radio {
            let ring = focus_ring(t);
            let place = self.radio_place;
            let on_click = self.on_click;
            // As the button row below: the content paints the selected
            // accent once, and hovering a selected row adds no second layer.
            return gpui_base::Radio::new(self.id)
                .checked(checked)
                .disabled(self.disabled)
                .accessibility_label(row_name)
                .when_some(place, |radio, place| {
                    radio
                        .set_position(place.position, place.size)
                        .tab_stop(place.tab_stop)
                        .track_focus(&place.focus)
                })
                .when_some(on_click, |radio, on_click| {
                    radio.on_change(move |_, event, window, cx| on_click(event, window, cx))
                })
                .w_full()
                .rounded(px(corner))
                .when(interactive && !self.selected, |row| {
                    row.hover(|style| style.bg(hsla(t.accent)))
                })
                .when(self.disabled, |row| row.opacity(0.5))
                .focus_visible(move |style| style.shadow(vec![ring]))
                .child(content(div(), None))
                .into_any_element();
        }
        match self.on_click {
            Some(on_click) if stretched => {
                let ring = focus_ring(t);
                let overlay = gpui_base::Button::new(self.id.clone())
                    .disabled(self.disabled)
                    .accessibility_label(row_name)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .rounded(px(corner))
                    .focus_visible(move |style| style.shadow(vec![ring]))
                    .on_click(move |event, window, cx| on_click(event, window, cx))
                    .into_any_element();
                content(div(), Some(overlay))
                    .id(SharedString::from(format!("{}/row", self.id)))
                    .when(interactive, |row| {
                        row.hover(|style| style.bg(hsla(t.accent)))
                    })
                    .when(self.disabled, |row| row.opacity(0.5))
                    .into_any_element()
            }
            Some(on_click) => {
                let ring = focus_ring(t);
                // The content paints the selected accent; the button must
                // not paint it again (two layers read darker / lighter than
                // Electron's single `bg-accent`).
                gpui_base::Button::new(self.id)
                    .disabled(self.disabled)
                    // The row's own name: without it the accessibility tree
                    // holds an unnamed button around the words (P596).
                    .accessibility_label(row_name)
                    .w_full()
                    .rounded(px(corner))
                    // A selected row's content already wears the accent;
                    // hovering it must not add a second layer.
                    .when(interactive && !self.selected, |row| {
                        row.hover(|style| style.bg(hsla(t.accent)))
                    })
                    .when(self.disabled, |row| row.opacity(0.5))
                    .focus_visible(move |style| style.shadow(vec![ring]))
                    .on_click(move |event, window, cx| on_click(event, window, cx))
                    .child(content(div(), None))
                    .into_any_element()
            }
            None => content(div(), None)
                .id(self.id)
                .when(interactive, |row| {
                    row.hover(|style| style.bg(hsla(t.accent)))
                })
                .into_any_element(),
        }
    }
}

#[derive(IntoElement)]
pub struct GroupedList {
    id: Option<ElementId>,
    label: Option<SharedString>,
    /// " · n" after the label at normal weight.
    label_count: Option<SharedString>,
    /// Screen-reader name when there is no visible section label.
    accessibility_label: Option<SharedString>,
    rows: SmallVec<[AnyElement; 4]>,
    appearance: Option<Appearance>,
    /// Each divider adds its 1 px instead of overlaying the row's top.
    padded_rows: bool,
}

impl GroupedList {
    pub fn new() -> Self {
        GroupedList {
            id: None,
            label: None,
            label_count: None,
            accessibility_label: None,
            rows: SmallVec::new(),
            appearance: None,
            padded_rows: false,
        }
    }

    /// The rows are padded blocks that size to their content (a setting's
    /// row with `py`, a min height or a description), so each divider adds
    /// its 1 px above the row, as Electron's `divide-y` border does on an
    /// auto-height row. Off by default: a fixed-height row (a 32 px
    /// `ListRow`, `h-8`) keeps its height with the divider inside it.
    pub fn padded_rows(mut self, padded: bool) -> Self {
        self.padded_rows = padded;
        self
    }

    /// Stable ID for an unnamed group, or repeated groups with the same label.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// A count after the label at normal weight (Sidekick Reports'
    /// "Moments · 1", `font-normal tabular-nums`).
    pub fn label_count(mut self, count: impl Into<SharedString>) -> Self {
        self.label_count = Some(count.into());
        self
    }

    /// The group's name, as a section label over it.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Accessible name only (Electron `aria-label` with no visible label).
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// A row, flush in the group.
    pub fn row(mut self, row: impl GroupedRow) -> Self {
        self.rows.push(row.grouped().into_any_element());
        self
    }

    /// Anything else between the hairlines (a setting's own block).
    pub fn item(mut self, item: impl IntoElement) -> Self {
        self.rows.push(item.into_any_element());
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl Default for GroupedList {
    fn default() -> Self {
        GroupedList::new()
    }
}

impl RenderOnce for GroupedList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let appearance = self.appearance;
        let a11y = self.accessibility_label.clone().or(self.label.clone());
        let id = self.id.or_else(|| a11y.clone().map(ElementId::from));
        // Divider is painted inside each following row so the row stays 32 px
        // (Electron), not 33 with an external border; padded rows take it as
        // a border on top instead (`divide-y` on an auto-height row).
        let padded = self.padded_rows;
        let rows = self.rows.into_iter().enumerate().map(|(index, row)| {
            if padded {
                return div()
                    .when(index > 0, |wrap| {
                        wrap.border_t_1().border_color(hsla(t.border))
                    })
                    .child(row);
            }
            div().relative().child(row).when(index > 0, |wrap| {
                wrap.child(
                    div()
                        .absolute()
                        .top(px(0.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .h(px(1.0))
                        .bg(hsla(t.border)),
                )
            })
        });
        let label_count = self.label_count;
        let root = div().flex().flex_col().gap(px(6.0));
        let root = root
            .children(self.label.map(|label| {
                let label = match label_count {
                    Some(count) => SectionLabel::new(label).count(count),
                    None => SectionLabel::new(label),
                };
                div().px(px(4.0)).child(match appearance {
                    Some(appearance) => label.appearance(appearance),
                    None => label,
                })
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded(px(radius::ROW))
                    .border_1()
                    .border_color(hsla(t.border))
                    .bg(hsla(t.inset))
                    .children(rows),
            );
        // GPUI accessibility needs a stable element ID. Do not give every
        // anonymous group one shared ID: sibling groups would collide.
        match id {
            Some(id) => root
                .id(id)
                .role(gpui::Role::List)
                .when_some(a11y, |root, name| root.aria_label(name))
                .into_any_element(),
            None => root.into_any_element(),
        }
    }
}

/// A grouped list whose rows are one radio group (Electron's
/// `<div role="radiogroup" aria-label>` around a `GroupedList` of
/// `role="radio"` rows): give it [`ListRow::radio`] rows. It names the
/// group, numbers the rows ("2 of 5"), gives the group one tab stop (the
/// checked row, else the first enabled one) and moves the focus with the
/// arrows and Home / End between enabled rows, wrapping. A move only
/// focuses, as Electron's rows do; Enter, Space or a click chooses.
#[derive(IntoElement)]
pub struct ListRadioGroup {
    id: ElementId,
    accessibility_label: SharedString,
    list: GroupedList,
    rows: Vec<ListRow>,
    /// The group's appearance, given to every row at render, so a row added
    /// after [`Self::appearance`] takes it too.
    appearance: Option<Appearance>,
}

impl ListRadioGroup {
    /// `accessibility_label` names the radio group ("Your moves").
    pub fn new(id: impl Into<ElementId>, accessibility_label: impl Into<SharedString>) -> Self {
        ListRadioGroup {
            id: id.into(),
            accessibility_label: accessibility_label.into(),
            list: GroupedList::new(),
            rows: Vec::new(),
            appearance: None,
        }
    }

    /// The grouped list's section label over the rows ("Moves").
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.list = self.list.label(label);
        self
    }

    /// One option: a [`ListRow::radio`] row. A row given without
    /// `.radio(..)` becomes an unchecked radio, so every row the group counts
    /// and focuses is mounted as one.
    pub fn row(mut self, row: ListRow) -> Self {
        let row = if row.radio.is_some() {
            row
        } else {
            row.radio(false)
        };
        self.rows.push(row);
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.list = self.list.appearance(appearance);
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for ListRadioGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = self.rows.len();
        let enabled: Vec<bool> = self.rows.iter().map(|row| !row.disabled).collect();
        let checked = self.rows.iter().position(|row| row.radio == Some(true));
        let stop = radio_tab_stop(&enabled, checked);
        // Keyed by the row's own id, not its place, so a row inserted or
        // removed above the focused one leaves the focus on the same row. The
        // ids stay typed (`("row", 1)` and `"row-1"` print alike), under the
        // group's own namespace.
        let namespace = ElementId::NamedChild(Arc::new(self.id.clone()), "focus".into());
        let handles: Vec<FocusHandle> = window.with_element_namespace(namespace, |window| {
            self.rows
                .iter()
                .map(|row| {
                    window
                        .use_keyed_state(row.id.clone(), cx, |_, cx| cx.focus_handle())
                        .read(cx)
                        .clone()
                })
                .collect()
        });
        let move_focus: MoveFocus = {
            let handles = handles.clone();
            let enabled = enabled.clone();
            Rc::new(move |delta, window, cx| {
                let from = handles
                    .iter()
                    .position(|handle| handle.is_focused(window))
                    .unwrap_or(stop);
                if let Some(target) = target_index(&enabled, from, delta) {
                    handles[target].focus(window, cx);
                }
            })
        };
        let mut list = self.list;
        for (index, mut row) in self.rows.into_iter().enumerate() {
            if let Some(appearance) = self.appearance {
                row = row.appearance(appearance);
            }
            row.radio_place = Some(RadioPlace {
                position: index + 1,
                size,
                tab_stop: index == stop,
                focus: handles[index].clone(),
            });
            list = list.row(row);
        }
        let [right, down, left, up, first, last] = std::array::from_fn(|_| move_focus.clone());
        gpui_base::RadioGroup::new(self.id)
            .axis(Axis::Vertical)
            .key_context(RADIO_GROUP_CONTEXT)
            .aria_label(self.accessibility_label)
            .on_action(move |_: &SelectRight, window, cx| right(Some(1), window, cx))
            .on_action(move |_: &SelectDown, window, cx| down(Some(1), window, cx))
            .on_action(move |_: &SelectLeft, window, cx| left(Some(-1), window, cx))
            .on_action(move |_: &SelectUp, window, cx| up(Some(-1), window, cx))
            .on_action(move |_: &SelectFirst, window, cx| first(None, window, cx))
            .on_action(move |_: &SelectLast, window, cx| last(Some(0), window, cx))
            .child(list)
    }
}

/// The row Tab reaches in a [`ListRadioGroup`]: the checked one when it is
/// enabled, else the first enabled one, else the first (Electron's
/// `segmentedTabStop`).
fn radio_tab_stop(enabled: &[bool], checked: Option<usize>) -> usize {
    tab_stop(enabled, checked).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{radio_tab_stop, target_index};

    /// Electron's `segmentedTabStop`: the worn pack, else the first.
    #[test]
    fn the_tab_stop_is_the_checked_row_else_the_first_enabled() {
        assert_eq!(radio_tab_stop(&[true, true, true], Some(2)), 2);
        assert_eq!(radio_tab_stop(&[true, true, true], None), 0);
        assert_eq!(radio_tab_stop(&[false, true, true], None), 1);
        assert_eq!(radio_tab_stop(&[true, false, true], Some(1)), 0);
        assert_eq!(radio_tab_stop(&[], None), 0);
    }

    /// Electron's `segmentedTargetIndex` on the rows: Down / Right forward,
    /// Up / Left back, both wrapping and skipping disabled rows; Home and
    /// End the first and last enabled row.
    #[test]
    fn the_arrows_move_between_enabled_rows_and_wrap() {
        let enabled = [true, false, true, true];
        assert_eq!(target_index(&enabled, 0, Some(1)), Some(2));
        assert_eq!(target_index(&enabled, 3, Some(1)), Some(0));
        assert_eq!(target_index(&enabled, 0, Some(-1)), Some(3));
        assert_eq!(target_index(&enabled, 2, Some(-1)), Some(0));
        assert_eq!(target_index(&enabled, 2, None), Some(0));
        assert_eq!(target_index(&enabled, 0, Some(0)), Some(3));
        assert_eq!(target_index(&[false, false], 0, Some(1)), None);
    }
}
