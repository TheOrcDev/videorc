//! Select (`components/ui/select.tsx`): gpui-base's Select for the
//! behaviour (the combobox role, the arrows open it and move the highlight,
//! Enter and Space choose, Escape closes and focus returns), the trigger and
//! the popup of the float glass from the tokens: a 28 px `input/50` trigger
//! with its chevron, and a list at least as wide as the trigger, whose
//! highlighted row is the accent block and whose chosen row has a check.
//!
//! Options may carry a rich body ([`SelectOption::child`], L7) or a group
//! label ([`SelectOption::group`], L1 P482). [`Select::searchable`] adds a
//! search field that filters by label and group.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ElementId, Entity, FocusHandle, FontWeight, IntoElement, Pixels, Role,
    ScrollHandle, SharedString, Size, Subscription, Window, deferred, div, prelude::*, px,
};
use gpui_base::{
    Align, DeferredPopover, ElementExt, GlobalState, POPUP_PRIORITY, Placement, Positioner,
    actions::{SelectDown, SelectUp},
    input::{InputEvent, InputState, MoveDown, MoveUp},
};

use crate::{
    icon::{IconName, icon},
    input::Input,
    motion::{floating, presence, reveal_row},
    popover::popup_glass,
    theme::{Appearance, FONT, faded_over, ground, hsla, resolve, with_alpha},
    tokens::{Color, Theme, radius, size},
};

type ChangeHandler = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// One choice in a [`Select`].
pub struct SelectOption {
    value: SharedString,
    label: SharedString,
    /// Rich row body (icon + title + description). The label stays the
    /// trigger text and AccessKit name when no body is set.
    child: Option<AnyElement>,
    /// Group heading; the first option of each group paints the label (P482).
    group: Option<SharedString>,
    /// Hairline row (Electron `SelectSeparator`); not selectable.
    separator: bool,
    disabled: bool,
}

impl SelectOption {
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        SelectOption {
            value: value.into(),
            label: label.into(),
            child: None,
            group: None,
            separator: false,
            disabled: false,
        }
    }

    /// A non-selectable hairline between options (Output presets).
    pub fn separator() -> Self {
        SelectOption {
            value: SharedString::from("__separator__"),
            label: SharedString::default(),
            child: None,
            group: None,
            separator: true,
            disabled: true,
        }
    }

    /// Custom row body instead of the plain label text.
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.child = Some(child.into_any_element());
        self
    }

    /// Group heading shown above this option's block (first of each group).
    pub fn group(mut self, group: impl Into<SharedString>) -> Self {
        self.group = Some(group.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Trigger height: default 28 px, xs 24 px (Electron `size="xs"`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectSize {
    #[default]
    Default,
    /// 24 px trigger (`h-6`).
    Xs,
}

#[derive(IntoElement)]
pub struct Select {
    id: ElementId,
    options: Vec<SelectOption>,
    value: Option<SharedString>,
    placeholder: SharedString,
    disabled: bool,
    /// A search field filters options by label and group (P482).
    searchable: bool,
    /// The search field's placeholder (`devicePickerCopy(kind).search`,
    /// P422); "Search…" without one.
    search_placeholder: Option<SharedString>,
    size: SelectSize,
    width: Option<f32>,
    max_width: Option<f32>,
    ground: Option<Color>,
    accessibility_label: Option<SharedString>,
    /// A caller-owned handle for the trigger (first run's autofocus).
    track_focus: Option<FocusHandle>,
    /// The trigger fills its column (`w-full min-w-0`).
    full_width: bool,
    /// A row's right-aligned value (`device-picker.tsx` INLINE_TRIGGER).
    inline: bool,
    trigger_with: Option<TriggerBuilder>,
    on_change: Option<ChangeHandler>,
    appearance: Option<Appearance>,
}

impl Select {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Select {
            id: id.into(),
            options: Vec::new(),
            value: None,
            placeholder: SharedString::default(),
            disabled: false,
            searchable: false,
            search_placeholder: None,
            size: SelectSize::Default,
            width: None,
            max_width: None,
            ground: None,
            accessibility_label: None,
            track_focus: None,
            full_width: false,
            inline: false,
            trigger_with: None,
            on_change: None,
            appearance: None,
        }
    }

    /// One option: the value reported and the words shown.
    pub fn option(
        mut self,
        value: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        self.options.push(SelectOption::new(value, label));
        self
    }

    /// One option that may be disabled, grouped, or carry a rich body.
    pub fn option_item(mut self, option: SelectOption) -> Self {
        self.options.push(option);
        self
    }

    pub fn value(mut self, value: Option<SharedString>) -> Self {
        self.value = value;
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Show a search field; options are filtered by their label and group.
    pub fn searchable(mut self, searchable: bool) -> Self {
        self.searchable = searchable;
        self
    }

    /// The search field's placeholder, its kind's words ("Search screens
    /// and windows…", P422) instead of "Search…". The field is named
    /// "Search <accessibility label>", as `device-picker.tsx`'s.
    pub fn search_placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.search_placeholder = Some(placeholder.into());
        self
    }

    pub fn size(mut self, size: SelectSize) -> Self {
        self.size = size;
        self
    }

    /// The trigger's width; it fits its words otherwise (`w-fit`).
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// The trigger fills its column (`w-full min-w-0`): Sources' device
    /// pickers.
    pub fn full_width(mut self, full: bool) -> Self {
        self.full_width = full;
        self
    }

    /// A row's value instead of a field: borderless and transparent, 8 px
    /// sides, medium words, right-aligned, the hover block (and while open),
    /// and a 288 px list aligned to the trigger's end (`device-picker.tsx`
    /// INLINE_TRIGGER / INLINE_POPUP: Studio's Camera "Off ⌄").
    pub fn inline(mut self, inline: bool) -> Self {
        self.inline = inline;
        self
    }

    /// Draws the trigger's content yourself (the Retro LCD's lit value and
    /// pixel chevron). The kit keeps the button, focus, keys and the list;
    /// the trigger has no rim, fill or padding of its own.
    pub fn trigger_with(
        mut self,
        build: impl FnOnce(SelectTriggerState) -> AnyElement + 'static,
    ) -> Self {
        self.trigger_with = Some(Box::new(build));
        self
    }

    /// Cap the trigger width (Electron `max-w-56` = 224).
    pub fn max_width(mut self, max_width: f32) -> Self {
        self.max_width = Some(max_width);
        self
    }

    /// The colour the trigger sits on, for the disabled pre-blend.
    pub fn ground(mut self, ground: Color) -> Self {
        self.ground = Some(ground);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// The trigger takes this focus handle instead of its own, so a page can
    /// focus it (`autoFocus`) or ask whether it holds focus.
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.track_focus = Some(handle.clone());
        self
    }

    /// Called with the chosen option's value.
    pub fn on_change(
        mut self,
        handler: impl Fn(SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

type TriggerBuilder = Box<dyn FnOnce(SelectTriggerState) -> AnyElement>;

/// What a custom trigger ([`Select::trigger_with`]) draws from.
#[derive(Clone, Debug)]
pub struct SelectTriggerState {
    /// The chosen option's words, if any.
    pub label: Option<SharedString>,
    pub placeholder: SharedString,
    pub open: bool,
    pub disabled: bool,
}

/// What a select keeps between frames.
struct SelectOpen {
    open: bool,
    /// Highlight index into the *visible* (filtered) list.
    highlighted: usize,
    bounds: Bounds<Pixels>,
    trigger_focus: FocusHandle,
    content_focus: FocusHandle,
    popup: Option<DeferredPopover>,
    search: Entity<InputState>,
    query: SharedString,
    _search_sub: Option<Subscription>,
    /// The list's rows scroll here.
    scroll: ScrollHandle,
    /// The highlighted row scrolls into view as it next draws: it opened, or
    /// an arrow moved the highlight.
    reveal: bool,
    #[cfg(test)]
    _live: tests::Live,
}

impl SelectOpen {
    fn set_open(&mut self, open: bool, highlighted: usize, cx: &mut App) {
        self.open = open;
        self.highlighted = highlighted;
        self.reveal = open;
        self.popup = open.then(|| GlobalState::register_deferred_popover(cx));
    }
}

fn matches_query(option: &SelectOption, query: &str) -> bool {
    if option.separator {
        return query.is_empty();
    }
    if query.is_empty() {
        return true;
    }
    let q = query.to_ascii_lowercase();
    option.label.to_ascii_lowercase().contains(&q)
        || option
            .group
            .as_ref()
            .is_some_and(|g| g.to_ascii_lowercase().contains(&q))
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let ground = ground(self.ground, t);
        let disabled = self.disabled;
        let searchable = self.searchable;
        let appearance = self.appearance;
        let search_label: Option<SharedString> = self
            .accessibility_label
            .as_ref()
            .map(|label| format!("Search {label}").into());
        let state = window.use_keyed_state(self.id.clone(), cx, |window, cx| {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_PLACEHOLDER));
            SelectOpen {
                open: false,
                highlighted: 0,
                bounds: Bounds::default(),
                trigger_focus: cx.focus_handle(),
                content_focus: cx.focus_handle(),
                popup: None,
                search,
                query: SharedString::default(),
                _search_sub: None,
                scroll: ScrollHandle::new(),
                reveal: false,
                #[cfg(test)]
                _live: tests::Live::new(),
            }
        });
        // Live filter: InputState Change notifies this keyed state so the
        // parent view redraws with a fresh option list. The callback holds
        // the state weakly: the state owns the subscription, and a strong
        // handle made a cycle that kept every Select's state and search
        // field alive after its page closed.
        if state.read(cx)._search_sub.is_none() {
            let listen = state.downgrade();
            let search = state.read(cx).search.clone();
            let sub = window.subscribe(&search, cx, move |_, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let _ = listen.update(cx, |s, cx| {
                        s.query = s.search.read(cx).value();
                        s.highlighted = 0;
                        // The first match shows, though the list was scrolled.
                        s.reveal = true;
                        cx.notify();
                    });
                }
            });
            state.update(cx, |s, _| s._search_sub = Some(sub));
        }
        // The kind's placeholder (P422); a Select that changes its kind keeps
        // one field and takes the new words.
        if searchable {
            let placeholder = self
                .search_placeholder
                .clone()
                .unwrap_or_else(|| SEARCH_PLACEHOLDER.into());
            let search = state.read(cx).search.clone();
            if search.read(cx).presentation().placeholder() != &placeholder {
                search.update(cx, |search, cx| {
                    search.set_placeholder(placeholder, window, cx)
                });
            }
        }
        if let Some(handle) = self.track_focus.as_ref()
            && state.read(cx).trigger_focus != *handle
        {
            // Closing the popup hands focus back through the state's handle.
            state.update(cx, |s, _| s.trigger_focus = handle.clone());
        }
        let (open, highlighted, bounds, trigger_focus, content_focus, search, query) = {
            let s = state.read(cx);
            (
                s.open,
                s.highlighted,
                s.bounds,
                s.trigger_focus.clone(),
                s.content_focus.clone(),
                s.search.clone(),
                s.query.clone(),
            )
        };
        let sample = presence(
            SharedString::from(format!("{}/motion", self.id)),
            open,
            window,
            cx,
        );
        let progress = sample.progress;

        let mut options = self.options;
        let chosen = self
            .value
            .as_ref()
            .and_then(|value| options.iter().position(|option| &option.value == value));
        let shown = chosen.map(|index| options[index].label.clone());
        let on_change = self.on_change;

        let query_str = if searchable {
            query.to_string()
        } else {
            String::new()
        };
        let visible: Vec<usize> = options
            .iter()
            .enumerate()
            .filter(|(_, option)| matches_query(option, &query_str))
            .map(|(index, _)| index)
            .collect();
        let visible_enabled: Vec<bool> = visible
            .iter()
            .map(|&index| !options[index].disabled)
            .collect();
        let visible_count = visible.len();

        let open_at_abs = chosen
            .filter(|&index| !options[index].disabled)
            .or_else(|| options.iter().position(|o| !o.disabled))
            .unwrap_or(0);
        let open_at = visible
            .iter()
            .position(|&index| index == open_at_abs)
            .or_else(|| visible_enabled.iter().position(|on| *on))
            .unwrap_or(0);

        let toggle = {
            let state = state.clone();
            move |window: &mut Window, cx: &mut App| {
                let content_focus = state.read(cx).content_focus.clone();
                let search = state.read(cx).search.clone();
                let now_open = !state.read(cx).open;
                state.update(cx, |s, cx| {
                    if now_open {
                        let search = s.search.clone();
                        search.update(cx, |search, cx| {
                            search.set_value("", window, cx);
                        });
                        s.query = SharedString::default();
                    }
                    s.set_open(now_open, open_at, cx);
                });
                if now_open {
                    if searchable {
                        search.update(cx, |search, cx| search.focus(window, cx));
                    } else {
                        content_focus.focus(window, cx);
                    }
                }
            }
        };
        let choose = {
            let state = state.clone();
            let values: Vec<(SharedString, bool)> = options
                .iter()
                .map(|o| (o.value.clone(), o.disabled))
                .collect();
            let on_change = on_change.clone();
            Rc::new(move |index: usize, window: &mut Window, cx: &mut App| {
                let Some((value, disabled)) = values.get(index).cloned() else {
                    return;
                };
                if disabled {
                    return;
                }
                let (trigger_focus, content_focus) = {
                    let s = state.read(cx);
                    (s.trigger_focus.clone(), s.content_focus.clone())
                };
                state.update(cx, |s, cx| s.set_open(false, index, cx));
                // Focus is on the trigger while the owner hears the pick, so
                // a dialog it opens returns focus there as it closes.
                trigger_focus.focus(window, cx);
                if let Some(on_change) = on_change.as_ref() {
                    on_change(value, window, cx);
                }
                // gpui-base's Confirm focuses the list once `on_confirm`
                // returns: focus went back into the closing list, and Tab,
                // the arrows and Escape went nowhere. Undo only that, to
                // wherever the pick left focus (the trigger, or what the
                // owner focused: a dialog, a field).
                let after_pick = window.focused(cx);
                window.defer(cx, move |window, cx| {
                    if content_focus.is_focused(window)
                        && let Some(after_pick) = after_pick
                    {
                        after_pick.focus(window, cx);
                    }
                });
            })
        };
        let fade = |color: Color| {
            if disabled {
                faded_over(color, ground, 0.5)
            } else {
                color
            }
        };

        let trigger_h = match self.size {
            SelectSize::Default => size::CONTROL,
            SelectSize::Xs => 24.0,
        };
        let full_width = self.full_width || self.inline;
        let inline = self.inline;
        let trigger = match self.trigger_with {
            Some(build) => div()
                .id("select-trigger")
                .flex()
                .items_center()
                .when(full_width, |trigger| trigger.w_full().min_w(px(0.0)))
                .child(build(SelectTriggerState {
                    label: shown.clone(),
                    placeholder: self.placeholder.clone(),
                    open,
                    disabled,
                })),
            None => div()
                .id("select-trigger")
                .flex()
                .items_center()
                .when(inline, |trigger| trigger.justify_end())
                .when(!inline, |trigger| trigger.justify_between())
                .gap(px(6.0))
                .h(px(trigger_h))
                .px(px(if inline { 8.0 } else { 10.0 }))
                .when_some(self.width, |trigger, width| trigger.w(px(width)))
                .when(full_width, |trigger| trigger.w_full().min_w(px(0.0)))
                .when_some(self.max_width, |trigger, max_width| {
                    trigger.max_w(px(max_width))
                })
                .rounded(px(radius::CHIP))
                .border_1()
                .map(|trigger| {
                    if inline {
                        trigger
                            .border_color(gpui::transparent_black())
                            .when(open, |trigger| trigger.bg(hsla(t.accent)))
                            .when(!disabled, |trigger| {
                                trigger.hover(|style| style.bg(hsla(t.accent)))
                            })
                    } else {
                        trigger
                            .border_color(hsla(if open {
                                t.ring
                            } else {
                                with_alpha(t.border, 0.0)
                            }))
                            // Keep the fill translucent over the actual parent.
                            // Pre-blending against the window ground can erase
                            // a disabled trigger when it sits on a card.
                            .bg(hsla(with_alpha(t.input, if disabled { 0.25 } else { 0.5 })))
                    }
                })
                .whitespace_nowrap()
                .child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .when(inline, |words| words.font_weight(FontWeight::MEDIUM))
                        .text_color(hsla(fade(if shown.is_some() {
                            t.foreground
                        } else {
                            t.muted_foreground
                        })))
                        .child(shown.clone().unwrap_or(self.placeholder.clone())),
                )
                .child(icon(
                    IconName::CaretDown,
                    16.0,
                    hsla(fade(t.muted_foreground)),
                )),
        };
        let trigger = trigger
            .when(!disabled, |trigger| {
                let toggle = toggle.clone();
                trigger.on_click(move |_, window, cx| toggle(window, cx))
            })
            .on_prepaint({
                let state = state.clone();
                move |bounds, _, cx| state.update(cx, |s, _| s.bounds = bounds)
            });

        let popup = sample.should_render().then(|| {
            popup_list(PopupList {
                open,
                searchable,
                search_label: search_label.clone(),
                progress,
                bounds,
                content_focus: content_focus.clone(),
                state: state.clone(),
                options: &mut options,
                visible: &visible,
                visible_enabled: &visible_enabled,
                visible_count,
                chosen,
                highlighted,
                choose: choose.clone(),
                toggle: Rc::new(toggle.clone()),
                search: search.clone(),
                appearance,
                inline,
                viewport: window.viewport_size(),
                scroll: state.read(cx).scroll.clone(),
                t,
            })
        });

        let mut select = gpui_base::Select::new(self.id)
            .open(open)
            .disabled(disabled)
            .focus_handle(&trigger_focus)
            .content_focus_handle(&content_focus)
            .on_open_change({
                let state = state.clone();
                move |now_open, window, cx| {
                    let search = state.read(cx).search.clone();
                    let content_focus = state.read(cx).content_focus.clone();
                    state.update(cx, |s, cx| {
                        if now_open {
                            let search = s.search.clone();
                            search.update(cx, |search, cx| {
                                search.set_value("", window, cx);
                            });
                            s.query = SharedString::default();
                        }
                        s.set_open(now_open, open_at, cx);
                    });
                    if now_open {
                        if searchable {
                            // After gpui-base's open key (Enter, Space, the
                            // arrows), which focuses the list once this
                            // returns: typing went nowhere.
                            window.defer(cx, move |window, cx| {
                                search.update(cx, |search, cx| search.focus(window, cx))
                            });
                        } else {
                            content_focus.focus(window, cx);
                        }
                    }
                }
            })
            .on_confirm({
                let state = state.clone();
                let choose = choose.clone();
                let visible = visible.clone();
                move |window, cx| {
                    let hi = state.read(cx).highlighted;
                    let absolute = visible.get(hi).copied().unwrap_or(hi);
                    choose(absolute, window, cx);
                }
            });
        if let Some(value) = shown {
            select = select.accessibility_value(value);
        }
        if let Some(label) = self.accessibility_label {
            select = select.accessibility_label(label);
        }
        select
            .when(full_width, |select| select.w_full().min_w(px(0.0)))
            .font_family(FONT)
            .text_size(px(14.0))
            .child(trigger)
            .children(popup)
    }
}

/// Chooses the option at an index.
type ChooseHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// Opens or closes the list.
type ToggleHandler = Rc<dyn Fn(&mut Window, &mut App)>;

struct PopupList<'a> {
    open: bool,
    searchable: bool,
    /// "Search <the Select's name>" (`device-picker.tsx`).
    search_label: Option<SharedString>,
    progress: f32,
    bounds: Bounds<Pixels>,
    content_focus: FocusHandle,
    state: Entity<SelectOpen>,
    options: &'a mut Vec<SelectOption>,
    visible: &'a [usize],
    visible_enabled: &'a [bool],
    visible_count: usize,
    chosen: Option<usize>,
    highlighted: usize,
    choose: ChooseHandler,
    toggle: ToggleHandler,
    search: Entity<InputState>,
    appearance: Option<Appearance>,
    /// INLINE_POPUP: 288 px wide, aligned to the trigger's end.
    inline: bool,
    /// The window's size: the list never runs past it.
    viewport: Size<Pixels>,
    scroll: ScrollHandle,
    t: &'static Theme,
}

/// The list's width cap in a window this wide: 8 px clear of each side, and
/// never under the 144 px a list has at least.
fn list_max_width(viewport: Size<Pixels>) -> f32 {
    (f32::from(viewport.width) - 16.0).max(144.0)
}

/// The list's height cap: 320 px, or the window less 8 px each side.
fn list_max_height(viewport: Size<Pixels>) -> f32 {
    320.0_f32.min((f32::from(viewport.height) - 16.0).max(120.0))
}

/// The search field's placeholder when the caller gives none.
pub const SEARCH_PLACEHOLDER: &str = "Search…";

/// The key context of an open Select's list (and its search field).
pub const SELECT_CONTENT_CONTEXT: &str = "SelectContent";

fn popup_list(p: PopupList<'_>) -> AnyElement {
    let highlight = p.highlighted.min(p.visible_count.saturating_sub(1));
    let mut last_group: Option<SharedString> = None;
    let mut rows: Vec<AnyElement> = Vec::new();

    // The search field stays above the rows as they scroll (it scrolled
    // away with them). The same 8 px sides and gaps as when it was a row.
    let search_field = p.searchable.then(|| {
        let mut search_field = Input::new("select-search", &p.search).plain(true);
        if let Some(label) = p.search_label.clone() {
            search_field = search_field.accessibility_label(label);
        }
        if let Some(appearance) = p.appearance {
            search_field = search_field.appearance(appearance);
        }
        div().flex_none().pt(px(4.0)).px(px(8.0)).child(
            div()
                .debug_selector(|| "select-search-field".into())
                .flex()
                .items_center()
                .h(px(size::CONTROL))
                .px(px(6.0))
                .rounded(px(radius::CHIP))
                .bg(hsla(with_alpha(p.t.input, 0.5)))
                .child(search_field),
        )
    });

    for (filter_i, &index) in p.visible.iter().enumerate() {
        let group = p.options[index].group.clone();
        if let Some(group) = group.as_ref()
            && last_group.as_ref() != Some(group)
        {
            last_group = Some(group.clone());
            rows.push(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(2.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(p.t.muted_foreground))
                    .child(group.clone())
                    .into_any_element(),
            );
        }
        if p.options[index].separator {
            rows.push(
                div()
                    .flex_none()
                    .my(px(4.0))
                    .mx(px(8.0))
                    .h(px(1.0))
                    .bg(hsla(p.t.border))
                    .into_any_element(),
            );
            continue;
        }
        let option_disabled = p.options[index].disabled;
        let label = p.options[index].label.clone();
        let name = label.clone();
        // A plain label ends in an ellipsis in a list the window caps (a
        // long window title in Sources ran past the window's edge).
        let body = p.options[index].child.take().unwrap_or_else(|| {
            div()
                .min_w(px(0.0))
                .truncate()
                .child(label)
                .into_any_element()
        });
        let choose = p.choose.clone();
        let hover_state = p.state.clone();
        let reveal_state = p.state.clone();
        let open = p.open;
        rows.push(
            div()
                .id(index)
                .when(filter_i == highlight, |row| {
                    row.on_prepaint(move |bounds, window, cx| {
                        let (reveal, scroll) = reveal_state
                            .update(cx, |s, _| (std::mem::take(&mut s.reveal), s.scroll.clone()));
                        if reveal {
                            reveal_row(&scroll, bounds, px(4.0), window);
                        }
                    })
                })
                // An option is a named node: GPUI names no node from its
                // child text, so without the role and the name a screen
                // reader (and the UI driver) found an open list empty.
                .role(Role::ListBoxOption)
                .aria_label(name)
                .relative()
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_h(px(28.0))
                .py(px(4.0))
                .pl(px(8.0))
                .pr(px(32.0))
                .rounded(px(radius::CHIP))
                .when(option_disabled, |row| {
                    row.opacity(0.5).text_color(hsla(p.t.muted_foreground))
                })
                .when(filter_i == highlight && !option_disabled, |row| {
                    row.bg(hsla(p.t.accent))
                        .text_color(hsla(p.t.accent_foreground))
                })
                .on_hover(move |hovered, _, cx| {
                    if *hovered && !option_disabled {
                        hover_state.update(cx, |s, cx| {
                            s.highlighted = filter_i;
                            cx.notify();
                        });
                    }
                })
                .on_click(move |_, window, cx| {
                    if open {
                        choose(index, window, cx);
                    }
                })
                .child(body)
                .when(Some(index) == p.chosen, |row| {
                    row.child(div().absolute().right(px(8.0)).child(icon(
                        IconName::Check,
                        16.0,
                        hsla(p.t.foreground),
                    )))
                })
                .into_any_element(),
        );
    }

    if p.visible_count == 0 {
        rows.push(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_color(hsla(p.t.muted_foreground))
                .child("No matches")
                .into_any_element(),
        );
    }

    let enabled = p.visible_enabled.to_vec();
    let count = p.visible_count;
    let step = {
        let state = p.state.clone();
        move |delta: isize| {
            let state = state.clone();
            let enabled = enabled.clone();
            move |_: &mut Window, cx: &mut App| {
                state.update(cx, |s, cx| {
                    if !enabled.iter().any(|on| *on) {
                        return;
                    }
                    let last = count.saturating_sub(1) as isize;
                    let mut next = s.highlighted as isize;
                    for _ in 0..count.max(1) {
                        next = (next + delta).rem_euclid(last + 1);
                        if enabled.get(next as usize).copied().unwrap_or(false) {
                            s.highlighted = next as usize;
                            break;
                        }
                    }
                    s.reveal = true;
                    cx.notify();
                });
            }
        }
    };
    let down = step(1);
    let up = step(-1);
    // The search field's own Up and Down (the Input's bindings are deeper
    // than the list's): a single-line field ends them without handing them
    // on, so the highlight never moved while it held focus. Caught on the
    // way down to the field, they move the highlight instead.
    let field_down = down.clone();
    let field_up = up.clone();
    let close = p.toggle.clone();
    let open = p.open;
    let scroll = p.scroll.clone();
    let max_width = list_max_width(p.viewport);
    let max_height = list_max_height(p.viewport);

    deferred(
        Positioner::side(p.bounds)
            .placement(Placement::Bottom)
            .align(if p.inline { Align::End } else { Align::Start })
            .offset(px(6.0))
            .margin(px(8.0))
            .child(
                floating(
                    popup_glass(p.t),
                    p.progress,
                    div()
                        .flex_1()
                        .min_h(px(0.0))
                        .flex()
                        .flex_col()
                        .children(search_field)
                        // The rows scroll here, inside the glass: a scrolling
                        // box moves all its children, so had the box itself
                        // scrolled, the fill would scroll away with the rows
                        // and a long list would draw see-through. The
                        // scrolling box is a block, not a flex column, so a
                        // long list never shrinks its rows to fit; it holds
                        // the 4 px inset, so the rows clip at the rim as they
                        // always did.
                        .child(
                            div()
                                .id("select-scroll")
                                .flex_1()
                                .min_h(px(0.0))
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .p(px(4.0))
                                .child(div().flex().flex_col().children(rows)),
                        ),
                )
                .id("select-content")
                .debug_selector(|| "select-content".into())
                .role(Role::ListBox)
                // Only an open list has this context (gpui-base keys the
                // trigger `Select` open or closed): the app's shell chords
                // hold while it is open, not while a closed select is focused.
                .key_context(SELECT_CONTENT_CONTEXT)
                .occlude()
                .track_focus(&p.content_focus)
                .map(|list| {
                    if p.inline {
                        list.w(px(288.0_f32.min(max_width)))
                    } else {
                        list.min_w(px(f32::from(p.bounds.size.width).max(144.0).min(max_width)))
                            .max_w(px(max_width))
                    }
                })
                .max_h(px(max_height))
                .flex()
                .flex_col()
                .font_family(FONT)
                .text_size(px(14.0))
                .text_color(hsla(p.t.popover_foreground))
                .on_action(move |_: &SelectDown, window, cx| down(window, cx))
                .on_action(move |_: &SelectUp, window, cx| up(window, cx))
                .capture_action(move |_: &MoveDown, window, cx| {
                    field_down(window, cx);
                    cx.stop_propagation();
                })
                .capture_action(move |_: &MoveUp, window, cx| {
                    field_up(window, cx);
                    cx.stop_propagation();
                })
                .on_mouse_down_out(move |_, window, cx| {
                    if open {
                        close(window, cx);
                    }
                }),
            ),
    )
    .with_priority(POPUP_PRIORITY)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use gpui::{
        Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
        Window, div, px,
    };

    use super::Select;

    /// How many `SelectOpen` states are alive (test builds only).
    static LIVE: AtomicUsize = AtomicUsize::new(0);

    /// Tests that make Selects run one at a time, so the leak count sees
    /// only its own page's.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) struct Live;

    impl Live {
        pub(super) fn new() -> Self {
            LIVE.fetch_add(1, Ordering::SeqCst);
            Live
        }
    }

    impl Drop for Live {
        fn drop(&mut self) {
            LIVE.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// A page that shows three Selects or nothing, as the shell renders
    /// only the page that is open.
    struct Page {
        shown: bool,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(self.shown.then(|| {
                div().children((0..3_usize).map(|i| {
                    Select::new(("leak-select", i))
                        .option("a", "A")
                        .option("b", "B")
                        .value(Some("a".into()))
                }))
            }))
        }
    }

    #[gpui::test]
    fn a_closed_page_frees_its_selects(cx: &mut TestAppContext) {
        let _serial = one_at_a_time();
        let (page, window) = cx.add_window_view(|_, _| Page { shown: true });
        window.run_until_parked();
        let before = LIVE.load(Ordering::SeqCst);
        assert!(before >= 3, "the Selects made their state: {before}");
        // Leave the page and come back, many times.
        for _ in 0..5 {
            page.update(window, |page, cx| {
                page.shown = false;
                cx.notify();
            });
            window.run_until_parked();
            page.update(window, |page, cx| {
                page.shown = true;
                cx.notify();
            });
            window.run_until_parked();
        }
        page.update(window, |page, cx| {
            page.shown = false;
            cx.notify();
        });
        window.run_until_parked();
        // Element state nobody read is dropped a frame later (GPUI keeps
        // the last frame's): one more frame.
        page.update(window, |_, cx| cx.notify());
        window.run_until_parked();
        // A strong handle in the search field's callback kept each visit's
        // state (and its search field) alive: 3 more per visit.
        assert_eq!(LIVE.load(Ordering::SeqCst), 0);
    }

    /// One Select with more options than its 320 px list shows (X's live
    /// categories in Go Live), its first row marked.
    struct LongList;

    impl Render for LongList {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut select = Select::new("long-select");
            for i in 0..40_usize {
                let label = format!("Category {i}");
                let mut option = super::SelectOption::new(format!("c{i}"), label.clone());
                if i == 0 {
                    option =
                        option.child(div().debug_selector(|| "first-option".into()).child(label));
                } else if i == 2 {
                    // A two-line option (a rich child taller than a row).
                    option = option.child(
                        div()
                            .debug_selector(|| "tall-option".into())
                            .h(px(48.0))
                            .child(label),
                    );
                } else if i == 3 {
                    option =
                        option.child(div().debug_selector(|| "after-tall".into()).child(label));
                }
                select = select.option_item(option);
            }
            div()
                .size_full()
                .p(px(8.0))
                .child(div().w(px(240.0)).child(select))
        }
    }

    /// The user report on 0.39.5: a scrolled category list drew its rows
    /// over Destinations with nothing behind them. The list box itself
    /// scrolled, and a scrolling box moves every child, so its glass fill
    /// scrolled up with the rows.
    #[gpui::test]
    fn a_scrolled_list_keeps_its_fill_behind_every_row(cx: &mut TestAppContext) {
        use gpui::{Modifiers, ScrollDelta, ScrollEvent, point, size};

        let _serial = one_at_a_time();
        cx.update(gpui_base::init);
        let (_, window) = cx.add_window_view(|_, _| LongList);
        window.simulate_resize(size(px(600.0), px(800.0)));
        window.run_until_parked();
        // Open it (the trigger is 28 px tall at 8, 8).
        window.simulate_click(point(px(40.0), px(22.0)), Modifiers::none());
        window.run_until_parked();
        let list = window
            .debug_bounds("select-content")
            .expect("the open list");
        let first_before = window.debug_bounds("first-option").expect("the first row");
        // Review of #3230: a long list's flex scroller shrank a tall option
        // to a 28 px row, so it ran into the next one.
        let tall = window.debug_bounds("tall-option").expect("the tall option");
        let next = window.debug_bounds("after-tall").expect("the row after it");
        assert!(
            next.top() >= tall.bottom(),
            "a tall option keeps its height: tall {tall:?}, next {next:?}"
        );
        assert!(
            list.size.height <= px(320.0),
            "the list holds its 320 px cap: {list:?}"
        );

        window.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-200.0))),
            ..Default::default()
        });
        window.run_until_parked();

        let list = window
            .debug_bounds("select-content")
            .expect("the open list");
        let glass = window
            .debug_bounds("floating-glass")
            .expect("the list's glass");
        let first_after = window.debug_bounds("first-option").expect("the first row");
        assert!(
            first_after.top() < first_before.top() - px(100.0),
            "the rows scrolled: {first_before:?} -> {first_after:?}"
        );
        // The glass grows from 98 % as it enters: allow its 1 % inset.
        let slack = px(8.0);
        assert!(
            glass.top() <= list.top() + slack && glass.bottom() >= list.bottom() - slack,
            "the glass stays behind the whole list: glass {glass:?}, list {list:?}"
        );

        // Leave no Select alive for the leak count.
        window.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }

    /// A Select of `count` options ("Option 0"…, each row marked `row-<i>`),
    /// searchable or not, its trigger on the page's handle, recording what
    /// it picks.
    struct Picker {
        count: usize,
        searchable: bool,
        label: &'static str,
        trigger: gpui::FocusHandle,
        picked: Option<gpui::SharedString>,
        /// The owner moves focus to its own field as it hears the pick (a
        /// dialog it opens does the same).
        steal: bool,
        field: gpui::FocusHandle,
        /// Whether the trigger held focus while the owner heard the pick.
        trigger_focused_at_change: Option<bool>,
    }

    impl Render for Picker {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = cx.entity().downgrade();
            let mut select = Select::new("picker")
                .searchable(self.searchable)
                .track_focus(&self.trigger)
                .on_change(move |value, window, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.picked = Some(value);
                        page.trigger_focused_at_change = Some(page.trigger.is_focused(window));
                        if page.steal {
                            page.field.focus(window, cx);
                        }
                        cx.notify();
                    });
                });
            for i in 0..self.count {
                let label = format!("{} {i}", self.label);
                select = select.option_item(
                    super::SelectOption::new(format!("v{i}"), label.clone()).child(
                        div()
                            .debug_selector(move || format!("row-{i}"))
                            .child(label),
                    ),
                );
            }
            div()
                .size_full()
                .p(px(8.0))
                .child(div().w(px(200.0)).child(select))
                .child(div().track_focus(&self.field).size(px(10.0)))
        }
    }

    fn picker<'a>(
        cx: &'a mut TestAppContext,
        count: usize,
        searchable: bool,
        label: &'static str,
        window_size: (f32, f32),
    ) -> (gpui::Entity<Picker>, &'a mut gpui::VisualTestContext) {
        use gpui::size;

        cx.update(gpui_base::init);
        let (page, window) = cx.add_window_view(|_, cx| Picker {
            count,
            searchable,
            label,
            trigger: cx.focus_handle(),
            picked: None,
            steal: false,
            field: cx.focus_handle(),
            trigger_focused_at_change: None,
        });
        window.simulate_resize(size(px(window_size.0), px(window_size.1)));
        window.run_until_parked();
        (page, window)
    }

    fn open_by_click(window: &mut gpui::VisualTestContext) {
        use gpui::{Modifiers, point};

        // The trigger is 28 px tall at 8, 8.
        window.simulate_click(point(px(40.0), px(22.0)), Modifiers::none());
        window.run_until_parked();
    }

    fn picked(page: &gpui::Entity<Picker>, window: &mut gpui::VisualTestContext) -> Option<String> {
        page.read_with(window, |page, _| {
            page.picked.as_ref().map(|v| v.to_string())
        })
    }

    fn close(window: &mut gpui::VisualTestContext) {
        // Leave no Select alive for the leak count.
        window.update(|window, _| window.remove_window());
        window.run_until_parked();
    }

    /// The bug hunt (visual #6, #7): in a searchable Select (Sources' Screen
    /// / Window) Down and Up never moved the highlight while the search held
    /// focus, and after Enter picked, focus stayed in the closed list.
    #[gpui::test]
    fn arrows_move_the_highlight_from_the_search_field(cx: &mut TestAppContext) {
        let _serial = one_at_a_time();
        let (page, window) = picker(cx, 5, true, "Window", (600.0, 600.0));
        open_by_click(window);
        window.simulate_keystrokes("down down down up");
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        assert_eq!(picked(&page, window).as_deref(), Some("v2"));
        let trigger = page.read_with(window, |page, _| page.trigger.clone());
        assert!(
            window.update(|window, _| trigger.is_focused(window)),
            "focus came back to the trigger"
        );
        close(window);
    }

    fn focus_state(
        page: &gpui::Entity<Picker>,
        window: &mut gpui::VisualTestContext,
    ) -> (Option<bool>, bool) {
        let (field, at_change) = page.read_with(window, |page, _| {
            (page.field.clone(), page.trigger_focused_at_change)
        });
        (
            at_change,
            window.update(|window, _| field.is_focused(window)),
        )
    }

    /// Review of #3250: a keyboard pick heard by an owner that moves focus
    /// (opens a dialog, focuses a field): the trigger held focus while it
    /// heard it (a dialog returns focus there), and the move stood.
    #[gpui::test]
    fn a_keyboard_pick_keeps_the_owners_focus_move(cx: &mut TestAppContext) {
        let _serial = one_at_a_time();
        let (page, window) = picker(cx, 5, false, "Layout", (600.0, 600.0));
        page.update(window, |page, _| page.steal = true);
        let trigger = page.read_with(window, |page, _| page.trigger.clone());
        window.update(|window, cx| trigger.focus(window, cx));
        window.run_until_parked();
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        window.simulate_keystrokes("down enter");
        window.run_until_parked();
        assert_eq!(picked(&page, window).as_deref(), Some("v1"));
        assert_eq!(
            focus_state(&page, window),
            (Some(true), true),
            "(trigger focused as the owner heard it, the owner's field focused after)"
        );
        close(window);
    }

    /// Review of #3250: a pointer pick whose owner moves focus lost it to
    /// the trigger a moment later.
    #[gpui::test]
    fn a_pointer_pick_keeps_the_owners_focus_move(cx: &mut TestAppContext) {
        let _serial = one_at_a_time();
        let (page, window) = picker(cx, 5, false, "Layout", (600.0, 600.0));
        page.update(window, |page, _| page.steal = true);
        open_by_click(window);
        let row = window.debug_bounds("row-2").expect("the third option");
        window.simulate_click(row.center(), gpui::Modifiers::none());
        window.run_until_parked();
        assert_eq!(picked(&page, window).as_deref(), Some("v2"));
        assert_eq!(focus_state(&page, window), (Some(true), true));
        close(window);
    }

    /// The bug hunt (visual #6): opened from the keyboard, focus landed on
    /// the list, not the search, and typing went nowhere.
    #[gpui::test]
    fn a_keyboard_open_types_into_the_search(cx: &mut TestAppContext) {
        let _serial = one_at_a_time();
        let (page, window) = picker(cx, 5, true, "Window", (600.0, 600.0));
        let trigger = page.read_with(window, |page, _| page.trigger.clone());
        window.update(|window, cx| trigger.focus(window, cx));
        window.run_until_parked();
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        window.simulate_input("3");
        window.run_until_parked();
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        assert_eq!(picked(&page, window).as_deref(), Some("v3"));
        close(window);
    }

    /// The search field scrolled away with a long list's rows: it stays at
    /// the top, over none of them.
    #[gpui::test]
    fn the_search_stays_at_the_top_as_the_rows_scroll(cx: &mut TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, point};

        let _serial = one_at_a_time();
        let (_, window) = picker(cx, 40, true, "Window", (600.0, 800.0));
        open_by_click(window);
        let field = |window: &mut gpui::VisualTestContext| {
            window
                .debug_bounds("select-search-field")
                .expect("the search field")
        };
        let list = window
            .debug_bounds("select-content")
            .expect("the open list");
        let (before, row_before) = (field(window), window.debug_bounds("row-0").unwrap());
        assert!(
            row_before.top() >= before.bottom(),
            "the rows start under it"
        );
        window.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-200.0))),
            ..Default::default()
        });
        window.run_until_parked();
        let row_after = window.debug_bounds("row-0").unwrap();
        assert!(
            row_after.top() < row_before.top() - px(100.0),
            "the rows scrolled: {row_before:?} -> {row_after:?}"
        );
        assert_eq!(field(window), before);
        close(window);
    }

    /// The bug hunt (visual #8): Down past the rows a list shows moved the
    /// highlight out of sight.
    #[gpui::test]
    fn the_highlight_scrolls_into_view(cx: &mut TestAppContext) {
        let _serial = one_at_a_time();
        let (page, window) = picker(cx, 40, false, "Category", (600.0, 800.0));
        open_by_click(window);
        for _ in 0..15 {
            window.simulate_keystrokes("down");
        }
        window.run_until_parked();
        // The reveal asks for one animation frame, which a test window never
        // draws on its own: draw it.
        page.update(window, |_, cx| cx.notify());
        window.run_until_parked();
        let list = window
            .debug_bounds("select-content")
            .expect("the open list");
        let row = window.debug_bounds("row-15").expect("the highlighted row");
        assert!(
            row.top() >= list.top() && row.bottom() <= list.bottom(),
            "the highlighted row shows: row {row:?}, list {list:?}"
        );
        close(window);
    }

    /// The bug hunt (visual #8): a long label stretched the list past a
    /// narrow window, and 320 px of rows ran past a short one.
    #[gpui::test]
    fn the_list_stays_inside_a_small_window(cx: &mut TestAppContext) {
        let _serial = one_at_a_time();
        let label = "A browser window with a very long title that runs on and on — Videorc";
        let (_, window) = picker(cx, 12, false, label, (300.0, 240.0));
        open_by_click(window);
        let list = window
            .debug_bounds("select-content")
            .expect("the open list");
        assert!(
            list.right() <= px(300.0) && list.left() >= px(0.0),
            "the list fits the window's width: {list:?}"
        );
        assert!(
            list.top() >= px(0.0) && list.bottom() <= px(240.0),
            "the list fits the window's height: {list:?}"
        );
        close(window);
    }
}
