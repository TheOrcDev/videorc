//! DropdownMenu (`components/ui/dropdown-menu.tsx`): a trigger and its menu
//! on the popup tier of the float glass. gpui-base's Popover owns the
//! trigger (pointer, Enter and Space), Escape, the outside press and focus
//! coming back; the menu's own keys are here: Up and Down move the
//! highlight past labels, separators and disabled items, wrapping; Home and
//! End jump; Enter and Space choose; Right opens a submenu and Left closes
//! it. Choosing an item closes the menu; a checkbox or radio item stays
//! open, as Base UI's do.
//!
//! The menu is data ([`Menu`]), built while it shows, so the panel knows
//! which rows it can move to. The same panel draws [`ContextMenu`]
//! (`context_menu.rs`) at the pointer.
//!
//! [`ContextMenu`]: crate::context_menu::ContextMenu

use std::{cell::Cell, rc::Rc};

use gpui::{
    Action, Anchor, AnyElement, App, Bounds, ClickEvent, ElementId, Entity, FocusHandle, Hsla,
    IntoElement, KeyDownEvent, Pixels, Role, ScrollHandle, SharedString, Size, Stateful, Toggled,
    Window, div, prelude::*, px,
};
use gpui_base::ElementExt;

use crate::{
    a11y_disabled::A11yDisabledExt,
    icon::{IconName, icon},
    motion::{floating, presence, reveal_row},
    popover::popup_glass,
    shortcut_keys::{ShortcutKeys, ShortcutStyle},
    tabular_nums::TabularNums,
    theme::{Appearance, hsla, is_dark, resolve, with_alpha},
    tokens::{Theme, radius},
    tooltip::tooltip,
};

/// The key context on every open menu's panel, a dropdown's and a context
/// menu's alike. A context menu draws outside any `PopoverContent`, so the
/// shell's chords (`!Menu` in its gate) and the Studio's soundboard digits
/// (Electron's `soundKeyBlocked` yields to `role="menu"`) read this to stay
/// out of an open menu.
pub const MENU_CONTEXT: &str = "Menu";

pub type MenuHandler = Rc<dyn Fn(&mut Window, &mut App)>;
/// Draws an item's 16 px icon in the colour its row gives it.
pub type MenuIcon = Rc<dyn Fn(Hsla) -> AnyElement>;

/// An item's tone: destructive items read in the destructive colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuItemTone {
    #[default]
    Default,
    Destructive,
}

/// Which edge of the trigger the menu lines up with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuAlign {
    #[default]
    Start,
    End,
}

/// An item's keys, right-aligned in the secondary tier.
#[derive(Clone)]
pub enum MenuShortcut {
    /// The binding the keymap gives an action (screens).
    Action(Rc<dyn Action>),
    /// A fixed keystroke sequence in GPUI's syntax (the docs, the gallery).
    Keys(&'static str),
}

impl MenuShortcut {
    fn keys(&self) -> ShortcutKeys {
        match self {
            MenuShortcut::Action(action) => ShortcutKeys::for_action(action.as_ref()),
            MenuShortcut::Keys(keys) => ShortcutKeys::keystrokes(keys),
        }
        .style(ShortcutStyle::Text)
    }
}

/// One item: a word, optionally its icon and keys, and what choosing it
/// does.
#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    icon: Option<MenuIcon>,
    /// Trailing mark on the right (Health's status dot), before a shortcut.
    end: Option<MenuIcon>,
    shortcut: Option<MenuShortcut>,
    tone: MenuItemTone,
    disabled: bool,
    disabled_reason: Option<SharedString>,
    on_select: Option<MenuHandler>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        MenuItem {
            label: label.into(),
            icon: None,
            end: None,
            shortcut: None,
            tone: MenuItemTone::Default,
            disabled: false,
            disabled_reason: None,
            on_select: None,
        }
    }

    /// A 16 px icon before the word, drawn in the row's colour.
    pub fn icon<E: IntoElement>(mut self, icon: impl Fn(Hsla) -> E + 'static) -> Self {
        self.icon = Some(Rc::new(move |color| icon(color).into_any_element()));
        self
    }

    /// A trailing mark after the label (ml-auto), drawn in the row's colour.
    /// Health's status dot sits here; a shortcut, if any, follows it.
    pub fn end<E: IntoElement>(mut self, end: impl Fn(Hsla) -> E + 'static) -> Self {
        self.end = Some(Rc::new(move |color| end(color).into_any_element()));
        self
    }

    pub fn shortcut(mut self, shortcut: MenuShortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    pub fn tone(mut self, tone: MenuItemTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Why a disabled item is off, on hover: one sentence.
    pub fn disabled_reason(mut self, reason: impl Into<SharedString>) -> Self {
        self.disabled_reason = Some(reason.into());
        self
    }

    /// Runs when the item is chosen, by click or by key. The menu closes.
    pub fn on_select(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

#[derive(Clone)]
enum Entry {
    Item(MenuItem),
    /// A checkbox item, or a radio item: the check shows on the right.
    Check {
        label: SharedString,
        checked: bool,
        radio: bool,
        disabled: bool,
        on_select: MenuHandler,
    },
    Label(SharedString),
    /// A heading row with the menu's subject (Electron's account menu:
    /// `DropdownMenuLabel` as `flex justify-between`), not a quiet label.
    Header(MenuHeader),
    Separator,
    Submenu {
        label: SharedString,
        icon: Option<MenuIcon>,
        menu: Rc<Menu>,
    },
}

/// Builds an element for a header's slot each time the menu draws.
type MenuSlot = Rc<dyn Fn() -> AnyElement>;

/// A menu's heading row: the subject at 14 px medium in the foreground
/// (truncating), an optional mark before it (a 20 px avatar) and an element
/// at its right end (a tier badge). Electron's account menu header:
/// `DropdownMenuLabel className="flex items-center justify-between gap-2
/// py-1.5"`.
#[derive(Clone)]
pub struct MenuHeader {
    title: SharedString,
    leading: Option<MenuSlot>,
    end: Option<MenuSlot>,
}

impl MenuHeader {
    pub fn new(title: impl Into<SharedString>) -> Self {
        MenuHeader {
            title: title.into(),
            leading: None,
            end: None,
        }
    }

    /// A mark before the title (`gap-2`), such as a 20 px avatar.
    pub fn leading<E: IntoElement>(mut self, leading: impl Fn() -> E + 'static) -> Self {
        self.leading = Some(Rc::new(move || leading().into_any_element()));
        self
    }

    /// An element at the row's right end, such as a `Badge`.
    pub fn end<E: IntoElement>(mut self, end: impl Fn() -> E + 'static) -> Self {
        self.end = Some(Rc::new(move || end().into_any_element()));
        self
    }
}

/// A menu's rows, in order.
#[derive(Clone, Default)]
pub struct Menu {
    entries: Vec<Entry>,
    /// A fixed panel width (Electron's `w-56`, 224 px); else at least 128 px.
    width: Option<f32>,
    /// Digits of one width in every row ([`Menu::tabular_nums`]).
    tabular_nums: bool,
}

impl Menu {
    pub fn new() -> Self {
        Menu::default()
    }

    /// A heading row with the menu's subject and an element at its right
    /// end (the account menu's name and tier badge).
    pub fn header(mut self, header: MenuHeader) -> Self {
        self.entries.push(Entry::Header(header));
        self
    }

    /// A fixed panel width in px (Electron's `w-56` is 224).
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// The rows' digits at one width (`tabular-nums`): a menu of counts or
    /// times (the Activity pane's narrow "Show" menu, a stacked marker's
    /// times) lines its numbers up.
    pub fn tabular_nums(mut self) -> Self {
        self.tabular_nums = true;
        self
    }

    /// A quiet heading row ("Send to"); it labels the rows under it.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Label(label.into()));
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }

    /// A checkbox item: `on_change` gets the value it turns to.
    pub fn checkbox(
        mut self,
        label: impl Into<SharedString>,
        checked: bool,
        on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.entries.push(Entry::Check {
            label: label.into(),
            checked,
            radio: false,
            disabled: false,
            on_select: Rc::new(move |window, cx| on_change(!checked, window, cx)),
        });
        self
    }

    /// A radio item: one of a group, `checked` when it is the group's value.
    pub fn radio(
        mut self,
        label: impl Into<SharedString>,
        checked: bool,
        on_select: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.entries.push(Entry::Check {
            label: label.into(),
            checked,
            radio: true,
            disabled: false,
            on_select: Rc::new(on_select),
        });
        self
    }

    /// Turns the last checkbox or radio item off.
    pub fn disabled(mut self, disabled: bool) -> Self {
        if let Some(Entry::Check { disabled: last, .. }) = self.entries.last_mut() {
            *last = disabled;
        }
        self
    }

    /// The hairline between groups.
    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    /// A row that opens `menu` beside it.
    pub fn submenu(mut self, label: impl Into<SharedString>, menu: Menu) -> Self {
        self.entries.push(Entry::Submenu {
            label: label.into(),
            icon: None,
            menu: Rc::new(menu),
        });
        self
    }

    /// A submenu row with its 16 px icon.
    pub fn submenu_with_icon<E: IntoElement>(
        mut self,
        label: impl Into<SharedString>,
        icon: impl Fn(Hsla) -> E + 'static,
        menu: Menu,
    ) -> Self {
        self.entries.push(Entry::Submenu {
            label: label.into(),
            icon: Some(Rc::new(move |color| icon(color).into_any_element())),
            menu: Rc::new(menu),
        });
        self
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether the highlight can rest on row `index`.
    pub fn can_highlight(&self, index: usize) -> bool {
        match self.entries.get(index) {
            Some(Entry::Item(item)) => !item.disabled,
            Some(Entry::Check { disabled, .. }) => !disabled,
            Some(Entry::Submenu { .. }) => true,
            _ => false,
        }
    }

    fn is_submenu(&self, index: usize) -> bool {
        matches!(self.entries.get(index), Some(Entry::Submenu { .. }))
    }

    /// The row the highlight moves to from `from`, forward or back, past
    /// the rows it cannot rest on and wrapping at the ends. With nothing
    /// highlighted, forward starts at the first row and back at the last.
    pub fn step(&self, from: Option<usize>, forward: bool) -> Option<usize> {
        let rows: Vec<usize> = (0..self.len()).filter(|&i| self.can_highlight(i)).collect();
        let (first, last) = (*rows.first()?, *rows.last()?);
        let Some(at) = from.and_then(|from| rows.iter().position(|&row| row == from)) else {
            return Some(if forward { first } else { last });
        };
        let next = if forward {
            (at + 1) % rows.len()
        } else {
            (at + rows.len() - 1) % rows.len()
        };
        Some(rows[next])
    }

    /// The first row the highlight can rest on (Home).
    pub fn first(&self) -> Option<usize> {
        self.step(None, true)
    }

    /// The last row the highlight can rest on (End).
    pub fn last(&self) -> Option<usize> {
        self.step(None, false)
    }
}

/// What a menu keeps between frames: its focus, per-row focus handles for
/// AccessKit and arrow navigation, the highlighted row and the open submenu.
pub(crate) struct MenuNav {
    pub(crate) focus: FocusHandle,
    item_focuses: Vec<FocusHandle>,
    highlighted: Option<usize>,
    submenu: Option<usize>,
    /// Opened from the keyboard: the panel's next draw highlights the first
    /// row that acts and focuses it (see [`MenuNav::open_from_keyboard`]).
    keyboard_open: bool,
    /// The rows scroll here.
    scroll: ScrollHandle,
    /// The focused row scrolls into view as it next draws (an arrow moved
    /// it past the rows a tall menu shows).
    reveal: bool,
    /// Where the menu's trigger stood as it last drew open (its popover
    /// reports it; a context menu has none).
    trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The panel's size with all its rows showing, as it last drew.
    natural: Option<Size<Pixels>>,
    /// The panel's height cap on the side it opens to.
    max_height: Option<Pixels>,
    /// The side its owner opened it to, as it last rendered.
    side: Option<Side>,
}

/// The side a menu opened to from its trigger.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    /// A DropdownMenu: below its trigger or above it, capped to that room.
    Vertical { below: bool, room: Option<Pixels> },
    /// A submenu: right of its row or left of it.
    Horizontal { right: bool },
}

/// Between the window's edge and a menu: gpui-base's popup margin.
const EDGE: f32 = 8.0;

/// Between a menu and its trigger (a submenu and its row).
const OFFSET: f32 = 4.0;

impl MenuNav {
    pub(crate) fn reset(&mut self) {
        self.highlighted = None;
        self.submenu = None;
        self.keyboard_open = false;
    }

    /// A menu opened from the keyboard (Enter, Space or Down on its trigger)
    /// highlights its first row that acts and focuses it, so a screen reader
    /// reads it and the next Enter runs it, as Radix's `DropdownMenu` does. A
    /// pointer open highlights nothing. The panel picks the row as it draws,
    /// from the menu it builds anyway.
    pub(crate) fn open_from_keyboard(&mut self) {
        self.highlighted = None;
        self.submenu = None;
        self.keyboard_open = true;
    }

    pub(crate) fn has_submenu(&self) -> bool {
        self.submenu.is_some()
    }

    /// Ensures each entry index has a non-tab-stop focus handle so enabled
    /// menu items expose AccessKit's `focus` action and hold real focus as
    /// arrow keys move through the menu (WAI-ARIA menu pattern).
    fn ensure_items(&mut self, count: usize, cx: &mut gpui::Context<Self>) -> Vec<FocusHandle> {
        while self.item_focuses.len() < count {
            self.item_focuses.push(cx.focus_handle().tab_stop(false));
        }
        self.item_focuses[..count].to_vec()
    }

    fn focused_index(&self, menu: &Menu, window: &Window) -> Option<usize> {
        self.item_focuses
            .iter()
            .take(menu.len())
            .enumerate()
            .find_map(|(index, handle)| {
                (menu.can_highlight(index) && handle.is_focused(window)).then_some(index)
            })
    }

    fn focus_for(&self, index: Option<usize>) -> Option<FocusHandle> {
        index.and_then(|index| self.item_focuses.get(index).cloned())
    }

    /// Records where the trigger stands, from the popover's placement.
    fn trigger_recorder(&self) -> impl Fn(gpui_base::ResolvedPosition, Bounds<Pixels>) + use<> {
        let trigger = self.trigger.clone();
        move |_, bounds| trigger.set(Some(bounds))
    }

    /// The side a menu opens to from its trigger (`below` or above it, the
    /// first menu draw of all opens below), and its height cap there.
    /// gpui-base's popover never flips, it only clamps: a menu at the
    /// window's bottom (the narrow Stream Manager's `⋯`) slid up over its own
    /// trigger. A menu opens below when it fits there or has more room there.
    fn vertical(&self, viewport: Size<Pixels>, offset: Pixels) -> (bool, Option<Pixels>) {
        let (Some(trigger), Some(natural)) = (self.trigger.get(), self.natural) else {
            return (true, None);
        };
        let below = viewport.height - px(EDGE) - trigger.bottom() - offset;
        let above = trigger.top() - px(EDGE) - offset;
        let opens_below = natural.height <= below || below >= above;
        let room = if opens_below { below } else { above };
        (opens_below, Some(room.max(px(96.0))))
    }

    /// Whether a submenu opens to its row's right (or its left): a submenu
    /// in a narrow window opened right, hit the edge and clamped back over
    /// its own menu. It opens right when it fits there or has more room.
    fn opens_right(&self, viewport: Size<Pixels>, offset: Pixels) -> bool {
        let (Some(trigger), Some(natural)) = (self.trigger.get(), self.natural) else {
            return true;
        };
        let right = viewport.width - px(EDGE) - trigger.right() - offset;
        let left = trigger.left() - px(EDGE) - offset;
        natural.width <= right || right >= left
    }

    /// The side its owner would pick now, from this frame's trigger and
    /// size: a menu reopened after its trigger moved (a scrolled list)
    /// first drew where the trigger stood before.
    fn side_now(&self, viewport: Size<Pixels>) -> Option<Side> {
        self.side.map(|side| match side {
            Side::Vertical { .. } => {
                let (below, room) = self.vertical(viewport, px(OFFSET));
                Side::Vertical { below, room }
            }
            Side::Horizontal { .. } => Side::Horizontal {
                right: self.opens_right(viewport, px(OFFSET)),
            },
        })
    }
}

pub(crate) fn menu_nav(key: SharedString, window: &mut Window, cx: &mut App) -> Entity<MenuNav> {
    window.use_keyed_state(key, cx, |_, cx| MenuNav {
        focus: cx.focus_handle(),
        item_focuses: Vec::new(),
        highlighted: None,
        submenu: None,
        keyboard_open: false,
        scroll: ScrollHandle::new(),
        reveal: false,
        trigger: Rc::new(Cell::new(None)),
        natural: None,
        max_height: None,
        side: None,
    })
}

/// How a panel closes: the whole menu (an item was chosen), on Escape (a
/// context menu; gpui-base's Popover owns Escape for the rest), and itself
/// on Left (a submenu).
#[derive(Clone)]
pub(crate) struct PanelExits {
    pub(crate) close_all: MenuHandler,
    pub(crate) on_escape: Option<MenuHandler>,
    pub(crate) close_self: Option<MenuHandler>,
}

fn activate(
    menu: &Menu,
    index: usize,
    nav: &Entity<MenuNav>,
    exits: &PanelExits,
    window: &mut Window,
    cx: &mut App,
) {
    match &menu.entries[index] {
        Entry::Item(item) if !item.disabled => {
            if let Some(on_select) = &item.on_select {
                on_select(window, cx);
            }
            (exits.close_all)(window, cx);
        }
        Entry::Check {
            disabled: false,
            on_select,
            ..
        } => on_select(window, cx),
        Entry::Submenu { .. } => nav.update(cx, |nav, cx| {
            nav.highlighted = Some(index);
            nav.submenu = Some(index);
            cx.notify();
        }),
        _ => {}
    }
}

/// A row's click: the pointer, or assistive technology's Click (GPUI answers
/// it with a pointer press). Enter and Space belong to the panel's keys, which
/// activate the focused row on key down; GPUI's own keyboard click on the
/// focused row (on key up) would run it a second time, and a checkbox or radio
/// row, which keeps the menu open, flipped straight back (#2946 review).
fn activate_on_click(
    event: &ClickEvent,
    menu: &Menu,
    index: usize,
    nav: &Entity<MenuNav>,
    exits: &PanelExits,
    window: &mut Window,
    cx: &mut App,
) {
    if !matches!(event, ClickEvent::Keyboard(_)) {
        activate(menu, index, nav, exits, window, cx);
    }
}

/// A row's colours: its text, and its fill while highlighted.
fn row_colors(t: &Theme, highlighted: bool, tone: MenuItemTone) -> (Hsla, Hsla) {
    match tone {
        MenuItemTone::Destructive => {
            let fill = with_alpha(t.destructive, if is_dark(t) { 0.2 } else { 0.1 });
            (hsla(t.destructive), hsla(fill))
        }
        MenuItemTone::Default => {
            let text = if highlighted {
                t.accent_foreground
            } else {
                t.popover_foreground
            };
            (hsla(text), hsla(t.accent))
        }
    }
}

/// 28 px rows on the chip radius, concentric inside the menu's 4 px inset.
fn row(
    id: impl Into<ElementId>,
    text: Hsla,
    fill: Option<Hsla>,
    disabled: bool,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_h(px(28.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(radius::CHIP))
        .whitespace_nowrap()
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(text)
        .when_some(fill, |row, fill| row.bg(fill))
        .when(disabled, |row| row.opacity(0.5))
}

/// A row's words: they end in an ellipsis in a menu the window caps (a
/// fixed 224 px account menu, a narrow Stream Manager's "Send to").
fn row_label(label: SharedString) -> gpui::Div {
    div().min_w(px(0.0)).truncate().child(label)
}

/// Scrolls `nav`'s list to the row at `bounds` once an arrow moved there.
fn reveal_on_prepaint(
    nav: &Entity<MenuNav>,
) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static {
    let nav = nav.clone();
    move |bounds, window, cx| {
        let (reveal, scroll) = nav.update(cx, |nav, _| {
            (std::mem::take(&mut nav.reveal), nav.scroll.clone())
        });
        if reveal {
            reveal_row(&scroll, bounds, px(4.0), window);
        }
    }
}

/// One menu panel to draw: its key (the root of its rows' ids), its rows,
/// what it keeps between frames, how it closes, and how far it has faded in.
pub(crate) struct Panel {
    pub(crate) key: SharedString,
    pub(crate) theme: &'static Theme,
    pub(crate) menu: Rc<Menu>,
    pub(crate) nav: Entity<MenuNav>,
    pub(crate) exits: PanelExits,
    pub(crate) progress: f32,
}

/// The menu panel: its rows, its keys, and its submenus.
pub(crate) fn menu_panel(panel: Panel, window: &mut Window, cx: &mut App) -> Stateful<gpui::Div> {
    let Panel {
        key,
        theme: t,
        menu,
        nav,
        exits,
        progress,
    } = panel;
    let viewport = window.viewport_size();
    let width = menu.width;
    let tabular = menu.tabular_nums;
    let (focus, item_focuses, highlighted, open_submenu, keyboard_open) =
        nav.update(cx, |state, cx| {
            let items = state.ensure_items(menu.len(), cx);
            let keyboard_open = std::mem::take(&mut state.keyboard_open);
            if keyboard_open {
                // `first` only lands on a row that `can_highlight`; it
                // shows, though the menu was left scrolled.
                state.highlighted = menu.first();
                state.reveal = true;
            }
            (
                state.focus.clone(),
                items,
                state.highlighted,
                state.submenu,
                keyboard_open,
            )
        });
    // A keyboard open: the first row takes the focus after the popover's own
    // focus lands on the panel.
    if keyboard_open
        && let Some(handle) = highlighted
            .and_then(|index| item_focuses.get(index))
            .cloned()
    {
        window.defer(cx, move |window, cx| handle.focus(window, cx));
    }
    let focused_index = item_focuses.iter().enumerate().find_map(|(index, handle)| {
        (menu.can_highlight(index) && handle.is_focused(window)).then_some(index)
    });
    let active = focused_index.or(highlighted);
    let hover = |index: usize, opens: bool, can_focus: bool| {
        let nav = nav.clone();
        move |hovered: &bool, window: &mut Window, cx: &mut App| {
            if *hovered {
                let next_focus = nav.update(cx, |nav, cx| {
                    nav.highlighted = Some(index);
                    nav.submenu = opens.then_some(index);
                    cx.notify();
                    if can_focus && nav.focus.contains_focused(window, cx) {
                        nav.focus_for(Some(index))
                    } else {
                        None
                    }
                });
                if let Some(handle) = next_focus {
                    handle.focus(window, cx);
                }
            }
        }
    };

    let mut rows: Vec<AnyElement> = Vec::with_capacity(menu.len());
    for (index, entry) in menu.entries.iter().enumerate() {
        let lit = active == Some(index);
        let row_focus = &item_focuses[index];
        let row_id = ElementId::from(SharedString::from(format!("{key}/row/{index}")));
        match entry {
            Entry::Label(label) => rows.push(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(hsla(t.muted_foreground))
                    // A text node, so a screen reader reads it (the reason
                    // under a locked item, as Electron's `<p>`).
                    .child(crate::label::static_text_with_id(
                        SharedString::from(format!("{key}/row/{index}/label")),
                        label.clone(),
                    ))
                    .into_any_element(),
            ),
            Entry::Header(header) => rows.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .child(
                        div()
                            .flex()
                            .min_w(px(0.0))
                            .items_center()
                            .gap(px(8.0))
                            .children(header.leading.as_ref().map(|leading| leading()))
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(14.0))
                                    .line_height(px(20.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(hsla(t.foreground))
                                    .child(crate::label::static_text_with_id(
                                        SharedString::from(format!("{key}/row/{index}/title")),
                                        header.title.clone(),
                                    )),
                            ),
                    )
                    .children(
                        header
                            .end
                            .as_ref()
                            .map(|end| div().flex_none().child(end())),
                    )
                    .into_any_element(),
            ),
            Entry::Separator => rows.push(
                div()
                    .debug_selector(|| "menu-separator".into())
                    .h(px(1.0))
                    .mx(px(-4.0))
                    .my(px(4.0))
                    .bg(hsla(t.border))
                    .into_any_element(),
            ),
            Entry::Item(item) => {
                let (text, fill) = row_colors(t, lit, item.tone);
                let disabled = item.disabled;
                let shortcut_color = if lit && item.tone == MenuItemTone::Default {
                    t.accent_foreground
                } else {
                    t.muted_foreground
                };
                let reason = item.disabled_reason.clone().filter(|_| disabled);
                rows.push(
                    row(row_id, text, (lit && !disabled).then_some(fill), disabled)
                        .role(Role::MenuItem)
                        // The item's words are its accessible name: GPUI
                        // names no node from its child text, so without this
                        // a screen reader heard an unnamed item.
                        .aria_label(item.label.clone())
                        .when(!disabled, |row| row.track_focus(row_focus))
                        .on_hover(hover(index, false, !disabled))
                        .when(!disabled, |row| {
                            let menu = menu.clone();
                            let nav = nav.clone();
                            let exits = exits.clone();
                            row.on_click(move |event, window, cx| {
                                activate_on_click(event, &menu, index, &nav, &exits, window, cx)
                            })
                        })
                        .when_some(reason, |row, reason| {
                            row.aria_description(reason.clone())
                                .tooltip(tooltip(reason))
                        })
                        .when(lit, |row| row.on_prepaint(reveal_on_prepaint(&nav)))
                        .children(item.icon.as_ref().map(|icon| icon(text)))
                        .child(row_label(item.label.clone()))
                        .children(item.end.as_ref().map(|end| {
                            div()
                                .ml_auto()
                                .pl(px(16.0))
                                .flex()
                                .items_center()
                                .child(end(text))
                        }))
                        .children(item.shortcut.as_ref().map(|shortcut| {
                            div()
                                .when(item.end.is_none(), |slot| slot.ml_auto())
                                .pl(px(16.0))
                                .text_size(px(12.0))
                                .text_color(hsla(shortcut_color))
                                .child(shortcut.keys())
                        }))
                        // Radix's `aria-disabled` on a disabled item.
                        .a11y_disabled(disabled)
                        .into_any_element(),
                );
            }
            Entry::Check {
                label,
                checked,
                radio,
                disabled,
                ..
            } => {
                let (text, fill) = row_colors(t, lit, MenuItemTone::Default);
                let disabled = *disabled;
                rows.push(
                    row(row_id, text, (lit && !disabled).then_some(fill), disabled)
                        .pr(px(32.0))
                        .role(if *radio {
                            Role::MenuItemRadio
                        } else {
                            Role::MenuItemCheckBox
                        })
                        .aria_label(label.clone())
                        .aria_toggled(if *checked {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .when(!disabled, |row| row.track_focus(row_focus))
                        .on_hover(hover(index, false, !disabled))
                        .when(!disabled, |row| {
                            let menu = menu.clone();
                            let nav = nav.clone();
                            let exits = exits.clone();
                            row.on_click(move |event, window, cx| {
                                activate_on_click(event, &menu, index, &nav, &exits, window, cx)
                            })
                        })
                        .when(lit, |row| row.on_prepaint(reveal_on_prepaint(&nav)))
                        .child(row_label(label.clone()))
                        .when(*checked, |row| {
                            row.child(
                                div()
                                    .absolute()
                                    .right(px(8.0))
                                    .top_0()
                                    .bottom_0()
                                    .flex()
                                    .items_center()
                                    .child(icon(IconName::Check, 16.0, text)),
                            )
                        })
                        .a11y_disabled(disabled)
                        .into_any_element(),
                );
            }
            Entry::Submenu {
                label,
                icon: glyph,
                menu: submenu,
            } => {
                let open = open_submenu == Some(index);
                let (text, fill) = row_colors(t, lit || open, MenuItemTone::Default);
                let sub_key = SharedString::from(format!("{key}/sub/{index}"));
                let sub_nav = menu_nav(SharedString::from(format!("{sub_key}/menu")), window, cx);
                let sub_focus = sub_nav.read(cx).focus.clone();
                let close_self: MenuHandler = {
                    let nav = nav.clone();
                    Rc::new(move |window, cx| {
                        let return_focus = nav.update(cx, |nav, cx| {
                            nav.submenu = None;
                            cx.notify();
                            nav.focus_for(nav.highlighted)
                                .unwrap_or_else(|| nav.focus.clone())
                        });
                        return_focus.focus(window, cx);
                    })
                };
                let sub_exits = PanelExits {
                    close_all: exits.close_all.clone(),
                    on_escape: None,
                    close_self: Some(close_self),
                };
                let submenu = submenu.clone();
                let trigger = gpui_base::Button::new(row_id)
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .tab_stop(false)
                    .track_focus(row_focus)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_h(px(28.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(radius::CHIP))
                    .whitespace_nowrap()
                    .text_size(px(14.0))
                    .line_height(px(20.0))
                    .text_color(text)
                    .when(lit || open, |row| row.bg(fill))
                    .on_hover(hover(index, true, true))
                    .when(lit, |row| row.on_prepaint(reveal_on_prepaint(&nav)))
                    .children(glyph.as_ref().map(|icon| icon(text)))
                    .child(row_label(label.clone()))
                    .child(div().ml_auto().pl(px(16.0)).child(icon(
                        IconName::CaretRight,
                        16.0,
                        text,
                    )));
                let (opens_right, record_row) = sub_nav.update(cx, |sub, _| {
                    let right = sub.opens_right(viewport, px(OFFSET));
                    sub.side = Some(Side::Horizontal { right });
                    (right, sub.trigger_recorder())
                });
                rows.push(
                    gpui_base::Popover::new(ElementId::from(sub_key.clone()))
                        .anchor(if opens_right {
                            Anchor::LeftCenter
                        } else {
                            Anchor::RightCenter
                        })
                        .offset(px(OFFSET))
                        .on_position(record_row)
                        .open(open)
                        .track_focus(&sub_focus)
                        .on_open_change({
                            let nav = nav.clone();
                            let sub_nav = sub_nav.clone();
                            move |now_open, _, cx| {
                                let now_open = *now_open;
                                sub_nav.update(cx, |sub, _| sub.reset());
                                nav.update(cx, |nav, cx| {
                                    if now_open {
                                        nav.submenu = Some(index);
                                    } else if nav.submenu == Some(index) {
                                        nav.submenu = None;
                                    }
                                    cx.notify();
                                });
                            }
                        })
                        .trigger(trigger)
                        .content(move |_, window, cx| {
                            let panel = Panel {
                                key: sub_key,
                                theme: t,
                                menu: submenu,
                                nav: sub_nav,
                                exits: sub_exits,
                                progress: 1.0,
                            };
                            menu_panel(panel, window, cx)
                        })
                        .w_full()
                        .into_any_element(),
                );
            }
        }
    }

    let window_height = viewport.height - px(2.0 * EDGE);
    let max_height = nav
        .read(cx)
        .max_height
        .map_or(window_height, |room| room.min(window_height));
    // Never wider than the window less 8 px each side.
    let max_width = (viewport.width - px(2.0 * EDGE)).max(px(128.0));
    let scroll = nav.read(cx).scroll.clone();
    // The rows' full height, for the side the menu opens to next draw.
    let measure = {
        let nav = nav.clone();
        move |rows: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            // The scrolling box's 4 px inset, top and bottom, and each side.
            let natural = Size {
                width: rows.size.width + px(8.0),
                height: rows.size.height + px(8.0),
            };
            let changed = nav.update(cx, |nav, _| {
                let changed = nav.natural != Some(natural);
                nav.natural = Some(natural);
                changed || nav.side_now(window.viewport_size()) != nav.side
            });
            // The owner picks the side from it as it renders: one more
            // frame (`refresh` does nothing mid-draw).
            if changed {
                window.request_animation_frame();
            }
        }
    };
    let keys = {
        let menu = menu.clone();
        let nav = nav.clone();
        move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
            let current = {
                let state = nav.read(cx);
                state.focused_index(&menu, window).or(state.highlighted)
            };
            let next = match event.keystroke.key.as_str() {
                "down" => menu.step(current, true),
                "up" => menu.step(current, false),
                "home" => menu.first(),
                "end" => menu.last(),
                "enter" | "space" => {
                    if let Some(index) = current {
                        activate(&menu, index, &nav, &exits, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    if let Some(index) = current.filter(|&index| menu.is_submenu(index)) {
                        activate(&menu, index, &nav, &exits, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    if let Some(close_self) = &exits.close_self {
                        close_self(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                "escape" => {
                    if let Some(on_escape) = &exits.on_escape {
                        on_escape(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                _ => return,
            };
            let next_focus = nav.update(cx, |nav, cx| {
                nav.highlighted = next;
                nav.reveal = true;
                cx.notify();
                nav.focus_for(next)
            });
            if let Some(handle) = next_focus {
                handle.focus(window, cx);
            }
            cx.stop_propagation();
        }
    };

    div()
        .id(ElementId::from(SharedString::from(format!("{key}/panel"))))
        .role(Role::Menu)
        .key_context(MENU_CONTEXT)
        .track_focus(&focus)
        .on_key_down(keys)
        .occlude()
        .child(
            floating(
                popup_glass(t),
                progress,
                // The rows scroll inside the glass, not the glass itself: a
                // scrolling box moves all its children, fill included, so a
                // scrolled long menu would draw see-through. The scrolling
                // box is a block, not a flex column, so a long menu never
                // shrinks its rows (or its 1 px separators) to fit; and it
                // holds the 4 px inset, so a separator's -4 px margin still
                // reaches the rim inside the box's clip.
                div()
                    .id("menu-scroll")
                    .debug_selector(|| "menu-scroll".into())
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .p(px(4.0))
                    .child(div().flex().flex_col().children(rows).on_prepaint(measure)),
            )
            .min_w(px(128.0))
            .max_w(max_width)
            .when_some(width, |panel, width| panel.w(px(width).min(max_width)))
            .when(tabular, |panel| panel.tabular_nums())
            .max_h(max_height)
            .flex()
            .flex_col()
            .text_color(hsla(t.popover_foreground)),
        )
}

type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type TriggerSetter = Box<dyn FnOnce(gpui_base::Popover) -> gpui_base::Popover>;

#[derive(IntoElement)]
pub struct DropdownMenu {
    id: ElementId,
    trigger: Option<TriggerSetter>,
    menu: Option<MenuBuilder>,
    align: MenuAlign,
    appearance: Option<Appearance>,
}

impl DropdownMenu {
    pub fn new(id: impl Into<ElementId>) -> Self {
        DropdownMenu {
            id: id.into(),
            trigger: None,
            menu: None,
            align: MenuAlign::Start,
            appearance: None,
        }
    }

    /// The control that opens it: a kit `Button`, or anything gpui-base can
    /// mark open while the menu shows.
    pub fn trigger<T>(mut self, trigger: T) -> Self
    where
        T: gpui_base::Selectable + IntoElement + 'static,
    {
        self.trigger = Some(Box::new(move |popover| popover.trigger(trigger)));
        self
    }

    /// The menu, built while it shows.
    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    /// Lines the menu up with the trigger's start (the default) or end edge.
    pub fn align(mut self, align: MenuAlign) -> Self {
        self.align = align;
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let key = SharedString::from(self.id.to_string());
        let nav = menu_nav(SharedString::from(format!("{key}/menu")), window, cx);
        let open_key = SharedString::from(format!("{key}/open"));
        let open = window.use_keyed_state(open_key.clone(), cx, |_, _| false);
        let progress = presence(open_key, *open.read(cx), window, cx).progress;
        let focus = nav.read(cx).focus.clone();
        let build = self.menu;
        // Below the trigger, or above it when it fits only there (a status
        // bar's menu); the panel's height is capped to that side.
        let offset = px(OFFSET);
        let viewport = window.viewport_size();
        let (opens_below, record_trigger) = nav.update(cx, |nav, _| {
            let (below, room) = nav.vertical(viewport, offset);
            nav.max_height = room;
            nav.side = Some(Side::Vertical { below, room });
            (below, nav.trigger_recorder())
        });
        let mut popover = gpui_base::Popover::new(self.id)
            .anchor(match (self.align, opens_below) {
                (MenuAlign::Start, true) => Anchor::TopLeft,
                (MenuAlign::End, true) => Anchor::TopRight,
                (MenuAlign::Start, false) => Anchor::BottomLeft,
                (MenuAlign::End, false) => Anchor::BottomRight,
            })
            .offset(offset)
            .on_position(record_trigger)
            .track_focus(&focus)
            .on_open_change({
                let nav = nav.clone();
                let open = open.clone();
                move |now_open, window, cx| {
                    let now_open = *now_open;
                    open.update(cx, |open, cx| {
                        *open = now_open;
                        cx.notify();
                    });
                    let keyboard = now_open && window.last_input_was_keyboard();
                    nav.update(cx, |nav, cx| {
                        nav.reset();
                        if keyboard {
                            nav.open_from_keyboard();
                        }
                        cx.notify();
                    });
                }
            })
            .content(move |_, window, cx| {
                let state = cx.entity();
                let close_all: MenuHandler = Rc::new(move |window, cx| {
                    state.update(cx, |state, cx| state.dismiss(window, cx));
                });
                let menu = Rc::new(
                    build
                        .as_ref()
                        .map(|build| build(window, cx))
                        .unwrap_or_default(),
                );
                let exits = PanelExits {
                    close_all,
                    on_escape: None,
                    close_self: None,
                };
                let panel = Panel {
                    key,
                    theme: t,
                    menu,
                    nav,
                    exits,
                    progress,
                };
                menu_panel(panel, window, cx)
            });
        if let Some(trigger) = self.trigger {
            popover = trigger(popover);
        }
        // Down on the closed menu's trigger opens it as Enter and Space do
        // (Radix's `DropdownMenu`), through the popover's own Confirm, so it
        // counts as a keyboard open. The open panel takes Down itself.
        div()
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "down"
                    && !event.keystroke.modifiers.modified()
                    && !*open.read(cx)
                {
                    window.dispatch_action(
                        Box::new(gpui_base::actions::Confirm { secondary: false }),
                        cx,
                    );
                    cx.stop_propagation();
                }
            })
            .child(popover)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Menu {
        Menu::new()
            .label("Send to")
            .item(MenuItem::new("Clip"))
            .item(MenuItem::new("Copy").disabled(true))
            .separator()
            .checkbox("Banners", true, |_, _, _| {})
            .submenu(
                "Highlight position",
                Menu::new().item(MenuItem::new("Top left")),
            )
    }

    #[test]
    fn the_highlight_rests_only_on_rows_that_act() {
        let menu = menu();
        let rows: Vec<usize> = (0..menu.len()).filter(|&i| menu.can_highlight(i)).collect();
        assert_eq!(rows, vec![1, 4, 5]);
    }

    #[test]
    fn up_and_down_skip_and_wrap() {
        let menu = menu();
        assert_eq!(menu.step(None, true), Some(1));
        assert_eq!(menu.step(None, false), Some(5));
        assert_eq!(menu.step(Some(1), true), Some(4));
        assert_eq!(menu.step(Some(5), true), Some(1));
        assert_eq!(menu.step(Some(1), false), Some(5));
        assert_eq!((menu.first(), menu.last()), (Some(1), Some(5)));
    }

    #[test]
    fn a_menu_with_nothing_to_choose_has_no_highlight() {
        let menu = Menu::new().label("Nothing yet").separator();
        assert_eq!(menu.step(None, true), None);
        assert_eq!(Menu::new().first(), None);
    }

    /// A menu panel longer than its window: one separator, then 30 rows.
    struct LongMenu;

    impl gpui::Render for LongMenu {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let mut menu = Menu::new().item(MenuItem::new("First")).separator();
            for i in 0..30 {
                menu = menu.item(MenuItem::new(format!("Item {i}")));
            }
            let panel = Panel {
                key: "long".into(),
                theme: resolve(None, window, cx),
                menu: Rc::new(menu),
                nav: menu_nav("long/menu".into(), window, cx),
                exits: PanelExits {
                    close_all: Rc::new(|_, _| {}),
                    on_escape: None,
                    close_self: None,
                },
                progress: 1.0,
            };
            div()
                .size_full()
                .p(px(8.0))
                .child(menu_panel(panel, window, cx))
        }
    }

    /// Review of #3230: a long menu's scrolling box was a flex column, so it
    /// shrank its 1 px separator to nothing, and its clip cut the separator's
    /// -4 px margin, so every separator stopped 4 px short of the rim.
    #[gpui::test]
    fn a_long_menu_keeps_its_separator_and_its_glass(cx: &mut gpui::TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, point, size};

        let (_, window) = cx.add_window_view(|_, _| LongMenu);
        window.simulate_resize(size(px(400.0), px(400.0)));
        window.run_until_parked();

        let glass = window.debug_bounds("floating-glass").expect("the glass");
        let separator = window
            .debug_bounds("menu-separator")
            .expect("the separator");
        assert_eq!(
            separator.size.height,
            px(1.0),
            "the separator keeps its 1 px: {separator:?}"
        );
        assert!(
            (separator.left() - glass.left()).abs() < px(0.5)
                && (separator.right() - glass.right()).abs() < px(0.5),
            "the separator runs rim to rim: separator {separator:?}, glass {glass:?}"
        );
        assert!(
            glass.size.height <= px(400.0 - 16.0 + 0.5),
            "the menu stays inside its window: {glass:?}"
        );

        let scroll = window.debug_bounds("menu-scroll").expect("the rows' box");
        window.simulate_event(ScrollEvent {
            position: scroll.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-200.0))),
            ..Default::default()
        });
        window.run_until_parked();
        let scrolled = window
            .debug_bounds("menu-separator")
            .expect("the separator");
        assert!(
            scrolled.top() < separator.top() - px(100.0),
            "the rows scrolled: {separator:?} -> {scrolled:?}"
        );
        let after = window.debug_bounds("floating-glass").expect("the glass");
        assert_eq!(after, glass, "the glass stays put behind the rows");
    }

    /// A DropdownMenu whose trigger sits at a corner of the window: the
    /// bottom right (a status bar's `⋯`) or the top left.
    struct Corner {
        at_bottom: bool,
        /// One item with a long label (a narrow Stream Manager's "Send to").
        long: bool,
        trigger: FocusHandle,
    }

    impl gpui::Render for Corner {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let long = self.long;
            let menu = DropdownMenu::new("more")
                .align(if self.at_bottom {
                    MenuAlign::End
                } else {
                    MenuAlign::Start
                })
                .trigger(
                    gpui_base::Button::new("more-trigger")
                        .track_focus(&self.trigger)
                        .w(px(60.0))
                        .h(px(28.0))
                        .child("More"),
                )
                .menu(move |_, _| {
                    let submenu = Menu::new().item(
                        MenuItem::new("Top left")
                            .icon(|_| div().size(px(16.0)).debug_selector(|| "sub-item".into())),
                    );
                    let mut menu = Menu::new().submenu("Highlight position", submenu);
                    for i in 0..40_usize {
                        menu = menu.item(MenuItem::new(format!("Item {i}")).icon(move |_| {
                            let mark = div().size(px(16.0));
                            if i == 39 {
                                mark.debug_selector(|| "last-item".into())
                            } else {
                                mark
                            }
                        }));
                    }
                    if long {
                        menu.item(
                            MenuItem::new(
                                "Send to the highlight card on every connected destination",
                            )
                            .end(|_| div().size(px(8.0)).debug_selector(|| "end-mark".into())),
                        )
                    } else {
                        menu
                    }
                });
            let corner = div()
                .debug_selector(|| "trigger-box".into())
                .absolute()
                .w(px(60.0))
                .h(px(28.0));
            let corner = if self.at_bottom {
                corner.bottom(px(8.0)).right(px(8.0))
            } else {
                corner.top(px(8.0)).left(px(8.0))
            };
            div().size_full().relative().child(corner.child(menu))
        }
    }

    fn corner(
        cx: &mut gpui::TestAppContext,
        at_bottom: bool,
        long: bool,
        window_size: (f32, f32),
    ) -> (gpui::Entity<Corner>, &mut gpui::VisualTestContext) {
        use gpui::size;

        cx.update(gpui_base::init);
        let (page, window) = cx.add_window_view(|_, cx| Corner {
            at_bottom,
            long,
            trigger: cx.focus_handle(),
        });
        window.simulate_resize(size(px(window_size.0), px(window_size.1)));
        window.run_until_parked();
        (page, window)
    }

    /// The frames a reveal or a placement asks for, which a test window
    /// never draws on its own.
    fn settle(page: &gpui::Entity<Corner>, window: &mut gpui::VisualTestContext) {
        for _ in 0..3 {
            page.update(window, |_, cx| cx.notify());
            window.run_until_parked();
        }
    }

    fn open_by_click(page: &gpui::Entity<Corner>, window: &mut gpui::VisualTestContext) {
        let trigger = window.debug_bounds("trigger-box").expect("the trigger");
        window.simulate_click(trigger.center(), gpui::Modifiers::none());
        window.run_until_parked();
        settle(page, window);
    }

    /// The bug hunt (visual #10): a status-bar menu opened down, ran off
    /// the window and clamped back up over its own `⋯`.
    #[gpui::test]
    fn a_menu_at_the_bottom_opens_above_its_trigger(cx: &mut gpui::TestAppContext) {
        let (page, window) = corner(cx, true, false, (400.0, 400.0));
        open_by_click(&page, window);
        let trigger = window.debug_bounds("trigger-box").expect("the trigger");
        let menu = window.debug_bounds("menu-scroll").expect("the open menu");
        assert!(
            menu.bottom() <= trigger.top(),
            "the menu stands clear above its trigger: menu {menu:?}, trigger {trigger:?}"
        );
        assert!(
            menu.top() >= px(8.0 - 0.5),
            "and inside the window: {menu:?}"
        );
    }

    /// The bug hunt (visual #10): in a narrow Stream Manager a submenu
    /// opened right, hit the edge and clamped back over its own menu.
    #[gpui::test]
    fn a_submenu_at_the_right_edge_opens_to_the_left(cx: &mut gpui::TestAppContext) {
        let (page, window) = corner(cx, true, false, (400.0, 400.0));
        open_by_click(&page, window);
        let menu = window.debug_bounds("menu-scroll").expect("the open menu");
        // Rest on the submenu row, the menu's first.
        window.simulate_mouse_move(
            gpui::point(menu.center().x, menu.top() + px(18.0)),
            None,
            gpui::Modifiers::none(),
        );
        window.run_until_parked();
        settle(&page, window);
        let item = window
            .debug_bounds("sub-item")
            .expect("the open submenu's item");
        assert!(
            item.right() < menu.left(),
            "the submenu stands left of its menu: item {item:?}, menu {menu:?}"
        );
    }

    /// The bug hunt (visual #10): End (or Down past the rows a tall menu
    /// shows) moved the focus out of sight.
    #[gpui::test]
    fn the_focused_row_scrolls_into_view(cx: &mut gpui::TestAppContext) {
        let (page, window) = corner(cx, false, false, (400.0, 300.0));
        let trigger = page.read_with(window, |page, _| page.trigger.clone());
        window.update(|window, cx| trigger.focus(window, cx));
        window.run_until_parked();
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        settle(&page, window);
        window.simulate_keystrokes("end");
        window.run_until_parked();
        settle(&page, window);
        let menu = window.debug_bounds("menu-scroll").expect("the open menu");
        let last = window.debug_bounds("last-item").expect("the last row");
        assert!(
            last.top() >= menu.top() && last.bottom() <= menu.bottom(),
            "the focused last row shows: row {last:?}, menu {menu:?}"
        );
    }

    /// The bug hunt (visual #10): a long item label never wraps or ends in
    /// an ellipsis, so in a narrow window it ran under the menu's edge and
    /// pushed its row's mark (a status dot, a shortcut) out of sight.
    #[gpui::test]
    fn a_menu_fits_a_narrow_window(cx: &mut gpui::TestAppContext) {
        let (page, window) = corner(cx, false, true, (240.0, 400.0));
        open_by_click(&page, window);
        let menu = window.debug_bounds("menu-scroll").expect("the open menu");
        assert!(
            menu.left() >= px(8.0 - 0.5) && menu.right() <= px(240.0 - 8.0 + 0.5),
            "the menu keeps 8 px from each side: {menu:?}"
        );
        let mark = window.debug_bounds("end-mark").expect("the row's mark");
        assert!(
            mark.right() <= menu.right(),
            "the long row keeps its mark in the menu: mark {mark:?}, menu {menu:?}"
        );
    }
}
