//! Tab and Shift-Tab move the focus in every window (parity issue #2649; in
//! Electron Tab works everywhere).
//!
//! GPUI moves focus along tab stops (`Window::focus_next` / `focus_prev`) but
//! binds no key to them. gpui-base ships the binding in its `Root` view, which
//! this app does not use: its windows' root views are typed (`WindowHandle`
//! of `Shell`, `Notes`, …), so each root view carries the same two actions
//! instead:
//!
//! - [`TabRoot::tab_root`] on the root element: the `TabRoot` key context and
//!   the two actions, so a Tab from any focused control reaches them;
//! - [`install`] in the root view's constructor: Tab while *nothing* has focus
//!   (GPUI dispatches such a key from above every key context, so the
//!   bindings above match nothing there), as gpui-base's `Root` does.
//!
//! A modal (a Dialog's focus trap) keeps the focus inside, by the same walk
//! gpui-base's `Root` makes: advance until the focus is inside the trap.
//! Text fields and the strips' own arrow keys are untouched: a key a focused
//! control binds is taken by it before it bubbles here.

use gpui::{
    Action, App, Context, FocusHandle, InteractiveElement, KeyBinding, Subscription, Window,
    actions,
};

actions!(videorc_tab_focus, [FocusNextControl, FocusPrevControl]);

const CONTEXT: &str = "TabRoot";
/// gpui-base's key context for its text inputs.
const INPUT_CONTEXT: &str = "Input";

/// The keys, in the order they are bound.
pub(crate) fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("tab", FocusNextControl, Some(CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevControl, Some(CONTEXT)),
        // A text field is a Tab stop, not a trap (WCAG 2.1.2): gpui-base binds
        // Tab to indent inside a multiline input, which would keep the focus
        // (and insert a tab) where Electron's textarea lets it leave. Bound
        // after the kit's own keys, so this one wins in the same context.
        KeyBinding::new("tab", FocusNextControl, Some(INPUT_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevControl, Some(INPUT_CONTEXT)),
    ]
}

/// Binds the keys; once, before a window opens, after the kit's `init`.
pub fn init(cx: &mut App) {
    cx.bind_keys(bindings());
}

/// Moves the focus one tab stop, keeping it inside an open focus trap.
fn advance(window: &mut Window, cx: &mut App, forward: bool) {
    let step: fn(&mut Window, &mut App) = if forward {
        Window::focus_next
    } else {
        Window::focus_prev
    };
    let Some(trap) = gpui_base::active_focus_trap(window, cx) else {
        step(window, cx);
        return;
    };
    step(window, cx);
    // GPUI's tab order can cycle short of the whole window, so the walk ends
    // at the first repeated stop, not only on a return to where it began.
    let mut seen = Vec::new();
    while !trap.contains_focused(window, cx) {
        let focused = window.focused(cx);
        if seen.contains(&focused) {
            trap.focus(window, cx);
            break;
        }
        seen.push(focused);
        step(window, cx);
    }
}

/// Tab and Shift-Tab with nothing focused. Keep the subscription for the
/// life of the root view.
pub fn install<V: 'static>(window: &Window, cx: &mut Context<V>) -> Subscription {
    let handle = window.window_handle();
    cx.observe_keystrokes(move |_, event, window, cx| {
        // Only a key no binding took, in this window, with nothing focused.
        if event.action.is_some()
            || window.window_handle() != handle
            || window.focused(cx).is_some()
        {
            return;
        }
        let bound_to = |action: &dyn Action, cx: &App| {
            cx.key_bindings()
                .borrow()
                .bindings_for_action(action)
                .any(|binding| {
                    binding.match_keystrokes(std::slice::from_ref(&event.keystroke)) == Some(false)
                })
        };
        if bound_to(&FocusNextControl, cx) {
            advance(window, cx, true);
        } else if bound_to(&FocusPrevControl, cx) {
            advance(window, cx, false);
        }
    })
}

/// The window's keys work with nothing clicked (W192): a key pressed while
/// nothing has focus is dispatched from above every key context, where no
/// context-gated binding matches (the shell's page and window chords, ⌘K,
/// the Preview key…). Electron listens on the document, so its keys always
/// work.
///
/// So the root view's own `root` focus (the handle its root element tracks)
/// takes the focus when the window opens, and again whenever the focus is
/// lost (a focused element stopped drawing, or a `blur`): first to the
/// closest focusable ancestor of what had it, still drawn (an open dialog
/// keeps it, so its gate still holds), else to `root`. Focusing `root` moves
/// no Tab stop: it is the first node in the window's tab order and not a
/// stop itself, so Tab still lands where it did from nothing. Keep the
/// subscription for the life of the root view.
pub fn keep_focus<V: 'static>(
    root: &FocusHandle,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Subscription {
    if window.focused(cx).is_none() {
        window.focus(root, cx);
    }
    let root = root.clone();
    cx.on_focus_lost(window, move |_, window, cx| {
        let target = window
            .focus_lost_restore_target(cx)
            .unwrap_or_else(|| root.clone());
        window.focus(&target, cx);
        // The drawn frame must learn the new focus, or the next loss goes
        // unseen (a dialog that kept the focus, then closed). GPUI draws no
        // frame for a focus moved here, and ignores a refresh asked for
        // inside the draw, so it is asked for after. A target that is not
        // drawn leaves the focus path empty before and after: no loop.
        cx.defer_in(window, |_, window, _| window.refresh());
    })
}

/// A window's root element takes Tab and Shift-Tab.
pub trait TabRoot: InteractiveElement + Sized {
    fn tab_root<V: 'static>(self, cx: &mut Context<V>) -> Self {
        self.key_context(CONTEXT)
            .on_action(cx.listener(|_, _: &FocusNextControl, window, cx| {
                advance(window, cx, true);
            }))
            .on_action(cx.listener(|_, _: &FocusPrevControl, window, cx| {
                advance(window, cx, false);
            }))
    }
}

impl<E: InteractiveElement + Sized> TabRoot for E {}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyContext, Keymap, Keystroke};

    // Stand-in for gpui-base's Tab and Shift-Tab in a text input (indent).
    actions!(tab_focus_test, [Indent, Outdent]);

    fn first_action(keymap: &Keymap, key: &'static str, contexts: &str) -> String {
        let (found, _) = keymap.bindings_for_input(
            &[Keystroke::parse(key).unwrap()],
            &[KeyContext::parse(contexts).unwrap()],
        );
        found
            .first()
            .expect("a binding")
            .action()
            .name()
            .to_string()
    }

    fn keymap_with_input_indent() -> Keymap {
        let mut keymap = Keymap::default();
        keymap.add_bindings([
            KeyBinding::new("tab", Indent, Some(INPUT_CONTEXT)),
            KeyBinding::new("shift-tab", Outdent, Some(INPUT_CONTEXT)),
        ]);
        keymap.add_bindings(bindings());
        keymap
    }

    #[test]
    fn tab_leaves_a_multiline_input_and_shift_tab_goes_back() {
        let keymap = keymap_with_input_indent();
        // A focused text input under the window's root.
        assert_eq!(
            first_action(&keymap, "tab", "TabRoot Input"),
            FocusNextControl.name()
        );
        assert_eq!(
            first_action(&keymap, "shift-tab", "TabRoot Input"),
            FocusPrevControl.name()
        );
    }

    /// W192: the shell's shape where keys meet it. The root element tracks
    /// the window's own focus and carries `tab_root` and ⌘K's handler, as
    /// `Shell::render` does; a page holds a control (a tab stop), and a
    /// dialog (`Dialog`, the key context gpui-base's dialogs carry) can be
    /// open with a control of its own. The Preview key's handler is the
    /// app's, as in `main.rs`; the bindings are the shell's real ones.
    mod shell_keys {
        use std::{cell::Cell, rc::Rc};

        use gpui::{
            Context, FocusHandle, IntoElement, Render, Subscription, TestAppContext,
            VisualTestContext, Window, div, prelude::*, px,
        };

        use crate::app::menus::{self, TogglePreview, ToggleSearch};
        use crate::app::tab_focus::{self, TabRoot as _};

        struct ShellLike {
            root: FocusHandle,
            control: FocusHandle,
            dialog: FocusHandle,
            dialog_control: FocusHandle,
            control_shown: bool,
            dialog_open: bool,
            dialog_control_shown: bool,
            searches: Rc<Cell<usize>>,
            _tab_focus: Subscription,
            _keep_focus: Option<Subscription>,
        }

        impl ShellLike {
            fn new(keep_focus: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
                let root = cx.focus_handle();
                Self {
                    _tab_focus: tab_focus::install(window, cx),
                    _keep_focus: keep_focus.then(|| tab_focus::keep_focus(&root, window, cx)),
                    root,
                    control: cx.focus_handle().tab_stop(true),
                    dialog: cx.focus_handle(),
                    dialog_control: cx.focus_handle().tab_stop(true),
                    control_shown: true,
                    dialog_open: false,
                    dialog_control_shown: true,
                    searches: Rc::default(),
                }
            }
        }

        impl Render for ShellLike {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .track_focus(&self.root)
                    .tab_root(cx)
                    .on_action(cx.listener(|this, _: &ToggleSearch, _, _| {
                        this.searches.set(this.searches.get() + 1)
                    }))
                    .child(div().key_context("Page").when(self.control_shown, |page| {
                        page.child(div().w(px(40.)).h(px(20.)).track_focus(&self.control))
                    }))
                    .when(self.dialog_open, |root| {
                        root.child(div().key_context("Dialog").track_focus(&self.dialog).when(
                            self.dialog_control_shown,
                            |dialog| {
                                dialog.child(
                                    div()
                                        .w(px(40.))
                                        .h(px(20.))
                                        .track_focus(&self.dialog_control),
                                )
                            },
                        ))
                    })
            }
        }

        struct Rig<'a> {
            view: gpui::Entity<ShellLike>,
            window: &'a mut VisualTestContext,
            previews: Rc<Cell<usize>>,
        }

        impl<'a> Rig<'a> {
            fn open(keep_focus: bool, cx: &'a mut TestAppContext) -> Self {
                let previews = Rc::new(Cell::new(0));
                cx.update(|cx| {
                    videorc_kit::init(cx);
                    tab_focus::init(cx);
                    cx.bind_keys(menus::shell_bindings());
                    let bindings = menus::menu_less_bindings(cx, &menus::windows(), true);
                    cx.bind_keys(bindings);
                    let previews = previews.clone();
                    cx.on_action(move |_: &TogglePreview, _| previews.set(previews.get() + 1));
                });
                let (view, window) =
                    cx.add_window_view(|window, cx| ShellLike::new(keep_focus, window, cx));
                window.run_until_parked();
                Self {
                    view,
                    window,
                    previews,
                }
            }

            /// The Preview key and ⌘K (a chord with no menu item): how many
            /// of the two ran.
            fn press_shell_keys(&mut self) -> usize {
                let (previews, searches) = (self.previews.get(), self.searches());
                self.window.simulate_keystrokes("secondary-p");
                self.window.simulate_keystrokes("secondary-k");
                self.window.run_until_parked();
                (self.previews.get() - previews) + (self.searches() - searches)
            }

            fn searches(&mut self) -> usize {
                self.view
                    .read_with(self.window, |view, _| view.searches.get())
            }

            fn update(
                &mut self,
                f: impl FnOnce(&mut ShellLike, &mut Window, &mut Context<ShellLike>),
            ) {
                let view = self.view.clone();
                self.window.update(|window, cx| {
                    view.update(cx, |view, cx| {
                        f(view, window, cx);
                        cx.notify();
                    })
                });
                self.window.run_until_parked();
            }

            fn focused(&mut self, handle: impl Fn(&ShellLike) -> FocusHandle) -> bool {
                let view = self.view.clone();
                self.window.update(|window, cx| {
                    let handle = handle(view.read(cx));
                    handle.is_focused(window)
                })
            }
        }

        /// What the bug was: with nothing focused, no shell key runs.
        #[gpui::test]
        fn without_it_a_fresh_window_ignores_the_shell_keys(cx: &mut TestAppContext) {
            let mut rig = Rig::open(false, cx);
            assert_eq!(rig.press_shell_keys(), 0);
        }

        #[gpui::test]
        fn a_fresh_window_runs_the_preview_key_and_a_shell_chord(cx: &mut TestAppContext) {
            let mut rig = Rig::open(true, cx);
            assert!(rig.focused(|view| view.root.clone()));
            assert_eq!(rig.previews.get(), 0);
            rig.window.simulate_keystrokes("secondary-p");
            assert_eq!(rig.previews.get(), 1, "the Preview key ran");
            rig.window.simulate_keystrokes("secondary-k");
            assert_eq!(rig.searches(), 1, "⌘K (no menu item) ran");
        }

        /// The window's focus moves no Tab stop: the first Tab lands where
        /// it does from nothing.
        #[gpui::test]
        fn tab_from_a_fresh_window_lands_on_the_first_stop(cx: &mut TestAppContext) {
            let mut rig = Rig::open(true, cx);
            rig.window.simulate_keystrokes("tab");
            assert!(rig.focused(|view| view.control.clone()));
        }

        #[gpui::test]
        fn the_shell_keys_survive_the_focus_going_away(cx: &mut TestAppContext) {
            let mut rig = Rig::open(true, cx);
            // A blur (a field's Escape, a menu closing with nothing to give
            // the focus back to).
            rig.update(|_, window, cx| window.blur(cx));
            assert_eq!(rig.press_shell_keys(), 2, "after a blur");
            // The focused control stops drawing.
            rig.update(|view, window, cx| window.focus(&view.control, cx));
            rig.update(|view, _, _| view.control_shown = false);
            assert!(!rig.focused(|view| view.control.clone()));
            assert_eq!(rig.press_shell_keys(), 2, "after the focused control went");
            // A dialog closes without handing the focus back.
            rig.update(|view, window, cx| {
                view.dialog_open = true;
                window.focus(&view.dialog_control, cx);
            });
            rig.update(|view, _, _| view.dialog_open = false);
            assert_eq!(rig.press_shell_keys(), 2, "after a dialog closed");
        }

        /// An open dialog still holds the shell's keys (`SHELL_GATE`, P061),
        /// and a focus lost inside it stays inside it.
        #[gpui::test]
        fn an_open_dialog_still_holds_the_shell_keys(cx: &mut TestAppContext) {
            let mut rig = Rig::open(true, cx);
            rig.update(|view, window, cx| {
                view.dialog_open = true;
                window.focus(&view.dialog_control, cx);
            });
            assert_eq!(rig.press_shell_keys(), 0, "a dialog holds them");
            rig.update(|view, _, _| view.dialog_control_shown = false);
            assert!(
                rig.focused(|view| view.dialog.clone()),
                "the focus stays in the dialog"
            );
            assert_eq!(rig.press_shell_keys(), 0, "and the dialog still holds them");
            rig.update(|view, _, _| view.dialog_open = false);
            assert_eq!(rig.press_shell_keys(), 2, "closed, they run again");
        }
    }

    /// #3063: Tab and Shift-Tab scroll the newly focused control into view,
    /// as a browser does on a focus move (GPUI's `Window::focus_reveal`,
    /// patched in `patches/gpui-pre`), so focus never disappears below the
    /// fold of a long page.
    mod reveal {
        use gpui::{
            Context, FocusHandle, IntoElement, Render, ScrollHandle, Subscription, TestAppContext,
            Window, div, point, prelude::*, px, red,
        };

        use crate::app::tab_focus::{self, TabRoot as _};

        /// What the 100 by 50 px page holds.
        #[derive(Clone, Copy)]
        enum Layout {
            /// Ten 20 px stops, scrolling down.
            Plain,
            /// The same inside a 2 px opaque border: what it shows (its
            /// `Style::overflow_mask`) is the 46 px inside, on both axes.
            Bordered,
            /// Ten stops 150 px in from the left, past a 300 px wide row, so
            /// the content is wider than the page; `both` scrolls it
            /// sideways too.
            FarRight { both: bool },
            /// A 40 px list that scrolls between two 100 px blocks, its three
            /// stops below a 20 px top margin (GPUI measures a scroll range
            /// from the first child, so this list's ends 20 px short).
            Nested,
            /// One stop under a 100 px block.
            Lone,
        }

        struct Page {
            scroll: ScrollHandle,
            inner: ScrollHandle,
            stops: Vec<FocusHandle>,
            layout: Layout,
            _tab_focus: Subscription,
        }

        impl Page {
            fn stop(&self, index: usize) -> gpui::Stateful<gpui::Div> {
                div()
                    .id(index)
                    .flex_none()
                    .h(px(20.))
                    .w_full()
                    .track_focus(&self.stops[index])
            }

            fn block(height: f32) -> gpui::Div {
                div().flex_none().h(px(height)).w_full()
            }
        }

        impl Render for Page {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let page = div()
                    .id("page")
                    .flex()
                    .flex_col()
                    .h(px(50.))
                    .w(px(100.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll);
                let stops = 0..self.stops.len();
                let page = match self.layout {
                    Layout::Plain => page.children(stops.map(|index| self.stop(index))),
                    Layout::Bordered => page
                        .border_2()
                        .border_color(red())
                        .children(stops.map(|index| self.stop(index))),
                    Layout::FarRight { both } => page
                        .when(both, |page| page.overflow_scroll())
                        .child(div().flex_none().h(px(0.)).w(px(300.)))
                        .children(stops.map(|index| self.stop(index).ml(px(150.)).w(px(20.)))),
                    Layout::Nested => page
                        .child(Page::block(100.))
                        .child(
                            div()
                                .id("list")
                                .flex()
                                .flex_col()
                                .flex_none()
                                .h(px(40.))
                                .w_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.inner)
                                .children(stops.map(|index| {
                                    self.stop(index).when(index == 0, |stop| stop.mt(px(20.)))
                                })),
                        )
                        .child(Page::block(100.)),
                    Layout::Lone => page
                        .child(Page::block(100.))
                        .children(stops.map(|index| self.stop(index))),
                };
                div().size_full().tab_root(cx).child(page)
            }
        }

        type Opened<'a> = (
            ScrollHandle,
            ScrollHandle,
            gpui::Entity<Page>,
            &'a mut gpui::VisualTestContext,
        );

        fn open_page(layout: Layout, cx: &mut TestAppContext) -> Opened<'_> {
            cx.update(|cx| {
                videorc_kit::init(cx);
                tab_focus::init(cx);
            });
            let count = match layout {
                Layout::Nested => 3,
                Layout::Lone => 1,
                _ => 10,
            };
            let scroll = ScrollHandle::new();
            let inner = ScrollHandle::new();
            let (view, window) = cx.add_window_view({
                let (scroll, inner) = (scroll.clone(), inner.clone());
                move |window, cx| Page {
                    scroll,
                    inner,
                    stops: (0..count)
                        .map(|_| cx.focus_handle().tab_stop(true))
                        .collect(),
                    layout,
                    _tab_focus: tab_focus::install(window, cx),
                }
            });
            window.run_until_parked();
            (scroll, inner, view, window)
        }

        fn press(window: &mut gpui::VisualTestContext, keys: &str) {
            window.simulate_keystrokes(keys);
            window.run_until_parked();
        }

        fn focused(
            view: &gpui::Entity<Page>,
            window: &mut gpui::VisualTestContext,
            index: usize,
        ) -> bool {
            window.update(|window, cx| view.read(cx).stops[index].is_focused(window))
        }

        #[gpui::test]
        fn tab_scrolls_the_focused_control_into_view(cx: &mut TestAppContext) {
            let (scroll, _, view, window) = open_page(Layout::Plain, cx);

            // Five Tabs: the fifth stop (80 to 100 px) in the 50 px page. Its
            // bottom edge comes up to the page's.
            press(window, "tab tab tab tab tab");
            assert!(focused(&view, window, 4));
            assert_eq!(scroll.offset().y, px(-50.));

            // One Shift-Tab: the fourth is in view already, nothing moves.
            press(window, "shift-tab");
            assert!(focused(&view, window, 3));
            assert_eq!(scroll.offset().y, px(-50.));

            // Back to the first: the page is at its top again.
            press(window, "shift-tab shift-tab shift-tab");
            assert!(focused(&view, window, 0));
            assert_eq!(scroll.offset().y, px(0.));

            // Focus that didn't come from Tab (a click, a page's own focus)
            // leaves the scroll alone, as before.
            window.update(|window, cx| {
                let last = view.read(cx).stops[9].clone();
                window.focus(&last, cx);
            });
            window.run_until_parked();
            assert_eq!(scroll.offset().y, px(0.));
        }

        #[gpui::test]
        fn tab_reveals_a_control_inside_the_page_border(cx: &mut TestAppContext) {
            let (scroll, _, view, window) = open_page(Layout::Bordered, cx);
            // The fifth stop sits at 82 to 102 px (inside the 2 px border);
            // the page shows 2 to 48 px, so its bottom comes up to 48, not to
            // the border's outer edge at 50, though the page scrolls only
            // down.
            press(window, "tab tab tab tab tab");
            assert!(focused(&view, window, 4));
            assert_eq!(scroll.offset().y, px(-54.));

            // The last one (182 to 202 px) too: the range counts the border,
            // so it reaches -154 px and nothing of the stop stays under it.
            press(window, "tab tab tab tab tab");
            assert!(focused(&view, window, 9));
            assert_eq!(scroll.offset().y, px(-154.));
            assert_eq!(scroll.max_offset().y, px(154.));
        }

        #[gpui::test]
        fn tab_leaves_an_axis_the_page_does_not_scroll(cx: &mut TestAppContext) {
            // The stop is out of view to the right, but the page scrolls
            // only down: Tab must not slide the content sideways, where no
            // wheel or scrollbar could bring it back.
            let (scroll, _, view, window) = open_page(Layout::FarRight { both: false }, cx);
            press(window, "tab");
            assert!(focused(&view, window, 0));
            assert_eq!(scroll.offset(), point(px(0.), px(0.)));
        }

        #[gpui::test]
        fn tab_reveals_sideways_in_a_page_that_scrolls_both_ways(cx: &mut TestAppContext) {
            // The same stop, in a page that scrolls both ways: it comes in
            // from the right.
            let (scroll, _, view, window) = open_page(Layout::FarRight { both: true }, cx);
            press(window, "tab");
            assert!(focused(&view, window, 0));
            assert_eq!(scroll.offset(), point(px(-70.), px(0.)));
        }

        #[gpui::test]
        fn tab_scrolls_the_page_by_where_an_inner_list_moved_the_control(cx: &mut TestAppContext) {
            let (scroll, inner, view, window) = open_page(Layout::Nested, cx);
            // The first stop: the list shows it, the page scrolls the list's
            // bottom (140 px) up to its own (50 px).
            press(window, "tab");
            assert!(focused(&view, window, 0));
            assert_eq!((inner.offset().y, scroll.offset().y), (px(0.), px(-90.)));

            // The second: the list scrolls it in, the page stays.
            press(window, "tab");
            assert!(focused(&view, window, 1));
            assert_eq!((inner.offset().y, scroll.offset().y), (px(-20.), px(-90.)));

            // The third: the list is at the end of its range and can't move
            // it, so the page reveals it where it is (50 to 70 px), not
            // where the list was asked to put it (30 to 50 px, which would
            // move the page nothing).
            press(window, "tab");
            assert!(focused(&view, window, 2));
            assert_eq!((inner.offset().y, scroll.offset().y), (px(-20.), px(-110.)));
        }

        #[gpui::test]
        fn a_tab_back_to_the_same_control_reveals_it_at_once(cx: &mut TestAppContext) {
            let (scroll, _, view, window) = open_page(Layout::Lone, cx);
            press(window, "tab");
            assert!(focused(&view, window, 0));
            assert_eq!(scroll.offset().y, px(-70.));

            // Scrolled back to the top, the one stop still focused: Tab wraps
            // to it, which moves no focus, and still brings it into view in
            // the same frame, not on some later input.
            scroll.set_offset(point(px(0.), px(0.)));
            window.update(|window, _| window.refresh());
            window.run_until_parked();
            assert_eq!(scroll.offset().y, px(0.));
            press(window, "tab");
            assert!(focused(&view, window, 0));
            assert_eq!(scroll.offset().y, px(-70.));
        }
    }

    #[test]
    fn tab_still_moves_the_focus_outside_a_text_input() {
        let keymap = keymap_with_input_indent();
        assert_eq!(
            first_action(&keymap, "tab", "TabRoot"),
            FocusNextControl.name()
        );
        assert_eq!(
            first_action(&keymap, "shift-tab", "TabRoot"),
            FocusPrevControl.name()
        );
    }
}
