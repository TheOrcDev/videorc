//! Input (`components/ui/input.tsx`): gpui-base's text input for the
//! behaviour (editing, selection, IME, undo, copy and paste, the AccessKit
//! text role), the desktop control look: 28 px, 14 px text at every width,
//! a recessed fill and a 3 px focus ring.
//!
//! The text lives in an `InputState` entity the screen owns
//! (`cx.new(|cx| InputState::new(window, cx).placeholder("Name"))`), which
//! emits `InputEvent::Change`, `PressEnter`, `Focus` and `Blur`.
//!
//! [`Input::revert_on_escape`] snapshots the value on focus and restores it
//! (then blurs) when Escape is pressed — Scene transform fields (P549).

use gpui::{
    App, ElementId, Entity, Focusable, IntoElement, SharedString, Window, div, prelude::*, px,
};
pub use gpui_base::input::InputState;
use gpui_base::input::{Escape, InputAccessibility, InputEditorStyle};

use crate::{
    chrome::ring_outline,
    icon::{IconName, icon},
    theme::{Appearance, FONT, faded_over, ground, hsla, resolve, with_alpha},
    tokens::{Color, radius, size},
};

#[derive(IntoElement)]
pub struct Input {
    id: ElementId,
    state: Entity<InputState>,
    disabled: bool,
    /// Selectable and copyable, never editable (`readOnly`): Guests' invite link.
    readonly: bool,
    invalid: bool,
    /// No own rim, fill or focus ring: an [`crate::input_group::InputGroup`] owns them.
    plain: bool,
    /// Escape restores the value from when the field gained focus (P549).
    revert_on_escape: bool,
    /// Show Electron-style number steppers; `None` hides them.
    step: Option<f64>,
    /// `text-right`: the value reads from the right edge (a number box).
    align_right: bool,
    /// A call site's `text-base font-medium` (Avatar's name: 16 / 500).
    text_size: Option<f32>,
    font_weight: Option<gpui::FontWeight>,
    ground: Option<Color>,
    accessibility_label: Option<SharedString>,
    appearance: Option<Appearance>,
}

impl Input {
    pub fn new(id: impl Into<ElementId>, state: &Entity<InputState>) -> Self {
        Input {
            id: id.into(),
            state: state.clone(),
            disabled: false,
            readonly: false,
            invalid: false,
            plain: false,
            revert_on_escape: false,
            step: None,
            align_right: false,
            text_size: None,
            font_weight: None,
            ground: None,
            accessibility_label: None,
            appearance: None,
        }
    }

    /// Number steppers (Output Width/Height/FPS/Bitrate). Step defaults to 1.
    pub fn stepper(mut self, step: f64) -> Self {
        self.step = Some(step.max(0.000_001));
        self
    }

    /// Escape restores the text from when the field gained focus, then blurs
    /// (Electron transform fields: Enter commits, Escape reverts).
    pub fn revert_on_escape(mut self, enabled: bool) -> Self {
        self.revert_on_escape = enabled;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// `aria-invalid`: the destructive rim and ring.
    /// The value's size instead of 14 px (`text-base`: 16, with a 24 px line).
    pub fn text_size(mut self, size: f32) -> Self {
        self.text_size = Some(size);
        self
    }

    /// The value's weight (`font-medium`).
    pub fn font_weight(mut self, weight: gpui::FontWeight) -> Self {
        self.font_weight = Some(weight);
        self
    }

    /// `text-right`: the value sits at the right edge, as a number box's
    /// does (PowerSlider's typed value, Electron's `w-20 text-right`).
    pub fn align_right(mut self, right: bool) -> Self {
        self.align_right = right;
        self
    }

    /// `readOnly`: the value can be selected and copied but not edited. The
    /// field keeps its full colours and focus ring, as Electron's does.
    pub fn readonly(mut self, readonly: bool) -> Self {
        self.readonly = readonly;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// Transparent control for an [`crate::input_group::InputGroup`] shell.
    pub fn plain(mut self, plain: bool) -> Self {
        self.plain = plain;
        self
    }

    /// The colour the field sits on, for the disabled pre-blend.
    pub fn ground(mut self, ground: Color) -> Self {
        self.ground = Some(ground);
        self
    }

    /// The name a screen reader reads when no label names the field.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for Input {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let ground = ground(self.ground, t);
        let disabled = self.disabled;
        let readonly = self.readonly;
        // Inside an InputGroup the group fades as one (`opacity-50`), so a
        // plain control keeps its colours rather than fading twice.
        let fades = disabled && !self.plain;
        let fade = |color: Color| {
            if fades {
                faded_over(color, ground, 0.5)
            } else {
                color
            }
        };
        let focused = {
            let state = self.state.read(cx);
            state.focus_handle(cx).is_focused(window) || state.has_selection_focus(window, cx)
        };
        // Escape-revert: snapshot on focus edge; restore when Escape propagates.
        let revert = self.revert_on_escape;
        let snap_key = SharedString::from(format!("{}/escape-snap", self.id));
        let focus_key = SharedString::from(format!("{}/escape-focus", self.id));
        let snap = window.use_keyed_state(snap_key, cx, |_, _| SharedString::default());
        let had_focus = window.use_keyed_state(focus_key, cx, |_, _| false);
        if revert {
            let was = *had_focus.read(cx);
            if focused && !was {
                let value = self.state.read(cx).value();
                snap.update(cx, |s, _| *s = value);
            }
            had_focus.update(cx, |s, _| *s = focused);
        }
        // The text paints in what it inherits; the editor's own colours
        // (placeholder, caret, selection) come from the tokens, never from
        // gpui-base's fallback theme.
        self.state.update(cx, |state, cx| {
            // Only on a change: setting it notifies the editor.
            if state.presentation().is_disabled() != disabled {
                state.set_disabled(disabled, cx);
            }
            if state.presentation().is_readonly() != readonly {
                state.set_readonly(readonly, cx);
            }
            let align = if self.align_right {
                gpui::TextAlign::Right
            } else {
                gpui::TextAlign::Left
            };
            if state.presentation().text_align() != align {
                state.set_text_align(align, cx);
            }
            state.set_editor_style(InputEditorStyle {
                foreground: hsla(fade(t.foreground)),
                muted_foreground: hsla(fade(t.muted_foreground)),
                background: gpui::transparent_black(),
                border: gpui::transparent_black(),
                selection: hsla(with_alpha(t.foreground, 0.2)),
                caret: hsla(t.foreground),
                ..Default::default()
            });
        });
        let (rim, focus_rim, focus_ring) = if self.invalid {
            (t.destructive, t.destructive, with_alpha(t.destructive, 0.2))
        } else {
            (with_alpha(t.border, 0.0), t.ring, with_alpha(t.ring, 0.3))
        };
        let mut frame = gpui_base::InputBase::new(self.id.clone())
            .semantic_owner(self.state.entity_id())
            .focused(focused && !self.plain)
            .disabled(disabled)
            .role(gpui_base::RoleOverride::Presentational)
            .flex()
            .items_center()
            .w_full()
            .min_w(px(0.0))
            .h(px(size::CONTROL))
            .px(if self.plain { px(4.0) } else { px(10.0) })
            .py(px(4.0))
            .relative()
            .rounded(px(radius::CHIP))
            .font_family(FONT)
            .text_size(px(self.text_size.unwrap_or(14.0)))
            .line_height(px(if self.text_size.is_some_and(|size| size >= 16.0) {
                24.0
            } else {
                20.0
            }))
            .when_some(self.font_weight, |frame, weight| frame.font_weight(weight))
            .text_color(hsla(fade(t.foreground)));
        if self.plain {
            frame = frame
                .border_0()
                .border_color(gpui::transparent_black())
                .bg(gpui::transparent_black());
        } else {
            frame = frame
                .border_1()
                .border_color(hsla(rim))
                .bg(hsla(fade(with_alpha(t.input, 0.5))))
                .styles(|styles| styles.focused(|style| style.border_color(hsla(focus_rim))));
        }
        // The editor only reaches the accessibility tree once it is given
        // its semantics: without this the field has no node, no name and no
        // text for a screen reader or the UI driver (P304, P312, P477, P487).
        // The label is the field's own, set by the call site.
        // A masked field keeps its text out of the tree itself (the editor
        // checks its own mask), so one role serves every field.
        let semantics = InputAccessibility::new(Some(gpui::Role::TextInput))
            .with_label(self.accessibility_label.clone());
        self.state
            .update(cx, |state, _| state.set_accessibility(semantics));
        if let Some(label) = self.accessibility_label {
            frame = frame.accessibility_label(label);
        }
        if revert {
            let state = self.state.clone();
            let snap = snap.clone();
            frame = frame.on_action(move |_: &Escape, window, cx| {
                let restore = snap.read(cx).clone();
                state.update(cx, |state, cx| {
                    state.set_value(restore, window, cx);
                });
                window.blur(cx);
                cx.stop_propagation();
            });
        }
        if focused && !self.plain {
            frame = frame.child(ring_outline(focus_ring, radius::CHIP));
        }
        // The field's right-click menu (`text_menu`), when it has something
        // to offer: an editable field, or selected
        // text in a read-only one. A right-click focuses the field first,
        // so the menu's rows act on it and focus comes back to it.
        let offers_menu = !disabled && {
            let state = self.state.read(cx);
            !readonly || !state.selected_range().is_empty()
        };
        if offers_menu {
            let focus = self.state.read(cx).focus_handle(cx);
            frame = frame.on_mouse_down(gpui::MouseButton::Right, move |_, window, cx| {
                focus.focus(window, cx);
            });
            let state = self.state.clone();
            frame = crate::context_menu::attach(
                frame,
                SharedString::from(format!("{}/text-menu", self.id)),
                move |window, cx| build_text_menu(&state, window, cx),
                window,
                cx,
            );
        }
        let editor = frame.child(self.state.clone());
        let Some(step) = self.step.filter(|_| !self.plain) else {
            return editor.into_any_element();
        };
        let state_up = self.state.clone();
        let state_down = self.state.clone();
        // Two stepped fields under one parent must not share the buttons'
        // keyed state.
        let up_id = SharedString::from(format!("{}/step-up", self.id));
        let down_id = SharedString::from(format!("{}/step-down", self.id));
        let disabled = self.disabled || readonly;
        // A native number field shows its spin buttons only while it is
        // hovered or focused (Output's shot: only the focused Width's).
        let group = SharedString::from(format!("{}/stepper", self.id));
        div()
            .relative()
            .w_full()
            .min_w(px(0.0))
            .group(group.clone())
            .child(editor)
            .child(
                div()
                    .absolute()
                    .right(px(2.0))
                    .top(px(2.0))
                    .bottom(px(2.0))
                    .flex()
                    .flex_col()
                    .w(px(16.0))
                    .justify_between()
                    .when(!focused, |steppers| {
                        steppers
                            .invisible()
                            .group_hover(group, |style| style.visible())
                    })
                    .child(stepper_btn(
                        up_id,
                        IconName::CaretUp,
                        disabled,
                        t.muted_foreground,
                        move |window, cx| nudge_number(&state_up, step, window, cx),
                    ))
                    .child(stepper_btn(
                        down_id,
                        IconName::CaretDown,
                        disabled,
                        t.muted_foreground,
                        move |window, cx| nudge_number(&state_down, -step, window, cx),
                    )),
            )
            .into_any_element()
    }
}

fn stepper_btn(
    id: SharedString,
    name: IconName,
    disabled: bool,
    ink: Color,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    gpui_base::Button::new(id)
        .disabled(disabled)
        // The field keeps focus: a press neither moves the focus ring nor
        // blurs the field (which reset an unfocused Output field's value on
        // the next redraw). The field's own arrow keys stay the keyboard path.
        .focusable(false)
        .flex_none()
        .h(px(11.0))
        .w(px(16.0))
        .items_center()
        .justify_center()
        .child(icon(name, 10.0, hsla(ink)))
        .on_click(move |_, window, cx| on_click(window, cx))
}

fn nudge_number(state: &Entity<InputState>, delta: f64, window: &mut Window, cx: &mut App) {
    let raw = state.read(cx).value().to_string();
    let next = match raw.trim().parse::<f64>() {
        Ok(n) => {
            let n = n + delta;
            if delta.fract().abs() < f64::EPSILON && n.fract().abs() < f64::EPSILON {
                format!("{}", n as i64)
            } else {
                format!("{n}")
            }
        }
        Err(_) => {
            if delta > 0.0 {
                "1".into()
            } else {
                "0".into()
            }
        }
    };
    state.update(cx, |state, cx| {
        state.set_value(SharedString::from(next), window, cx);
    });
}

/// The field's right-click menu: `text_menu::entries` for what the field
/// holds now, each row acting on the field as its key would. One builder for
/// the single-line [`Input`] and the multi-line `Textarea`, which share
/// gpui-base's editor state.
pub(crate) fn build_text_menu<M: gpui_base::input::InputModeKind>(
    state: &Entity<gpui_base::input::InputBaseState<M>>,
    _window: &mut Window,
    cx: &mut App,
) -> crate::dropdown_menu::Menu {
    use crate::dropdown_menu::{Menu, MenuItem, MenuShortcut};
    use text_menu::{Entry, Facts, NO_GUESSES, entries, spelling, spelling_word};
    let (facts, word, focus) = {
        let field = state.read(cx);
        let presentation = field.presentation();
        let editable = presentation.is_editable();
        // A secret field (a stream key) never hands its text out.
        let exposed = !presentation.is_masked();
        let value = field.value().to_string();
        let range = field.selected_range();
        let selection_text = value.get(range.clone()).unwrap_or_default().to_string();
        let selected = !range.is_empty();
        let word = (editable && exposed)
            .then(|| spelling_word(&value, range.clone()))
            .flatten();
        let misspelled = word
            .as_ref()
            .and_then(|word| spelling(cx).and_then(|speller| speller.check(&value[word.clone()])));
        let can_paste = editable
            && cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .is_some_and(|text| !text.is_empty());
        let facts = Facts {
            editable,
            selection_text: if exposed {
                selection_text
            } else {
                String::new()
            },
            misspelled,
            can_cut: editable && exposed && selected,
            can_copy: exposed && selected,
            can_paste,
            can_select_all: !value.is_empty(),
        };
        (facts, word, field.focus_handle(cx))
    };
    let edit =
        |label: &'static str, keys: &'static str, enabled: bool, action: Box<dyn gpui::Action>| {
            let focus = focus.clone();
            MenuItem::new(label)
                .shortcut(MenuShortcut::Keys(keys))
                .disabled(!enabled)
                .on_select(move |window, cx| {
                    focus.focus(window, cx);
                    window.dispatch_action(action.boxed_clone(), cx);
                })
        };
    let secondary = |mac: &'static str, other: &'static str| {
        if cfg!(target_os = "macos") {
            mac
        } else {
            other
        }
    };
    let mut menu = Menu::new();
    for entry in entries(&facts) {
        menu = match entry {
            Entry::Suggestion(suggestion) => {
                let state = state.clone();
                let focus = focus.clone();
                let word = word.clone();
                menu.item(
                    MenuItem::new(suggestion.clone()).on_select(move |window, cx| {
                        focus.focus(window, cx);
                        if let Some(word) = word.clone() {
                            let suggestion = suggestion.clone();
                            state.update(cx, |field, cx| {
                                field.set_selected_range(word, cx);
                                field.replace(suggestion, window, cx);
                            });
                        }
                    }),
                )
            }
            Entry::NoGuesses => menu.item(MenuItem::new(NO_GUESSES).disabled(true)),
            Entry::Cut { enabled } => menu.item(edit(
                "Cut",
                secondary("cmd-x", "ctrl-x"),
                enabled,
                Box::new(gpui_base::input::Cut),
            )),
            Entry::Copy { enabled } => menu.item(edit(
                "Copy",
                secondary("cmd-c", "ctrl-c"),
                enabled,
                Box::new(gpui_base::input::Copy),
            )),
            Entry::Paste { enabled } => menu.item(edit(
                "Paste",
                secondary("cmd-v", "ctrl-v"),
                enabled,
                Box::new(gpui_base::input::Paste),
            )),
            Entry::SelectAll { enabled } => menu.item(edit(
                "Select All",
                secondary("cmd-a", "ctrl-a"),
                enabled,
                Box::new(gpui_base::input::SelectAll),
            )),
            Entry::Separator => menu.separator(),
        };
    }
    menu
}

/// A text field's right-click menu, as the platform's native edit menu: an
/// editable field gets spelling suggestions first (up to five, or "No
/// Guesses Found"), then Cut, Copy, Paste, a separator and Select All, each
/// enabled as its key would act; selected text in a read-only field gets
/// Copy alone; anything else gets no menu.
///
/// Spelling comes from the platform: the app installs a [`Spelling`]
/// provider (`set_spelling`; macOS's `NSSpellChecker`). Without one there
/// are no suggestions.
///
/// Pure here: [`entries`] lists the rows, [`spelling_word`] picks the word
/// the suggestions are for. `input.rs` reads the field and builds the menu.
pub mod text_menu {
    use std::ops::Range;
    use std::rc::Rc;

    use gpui::{App, Global};

    /// At most this many suggestions.
    pub const MAX_SUGGESTIONS: usize = 5;
    pub const NO_GUESSES: &str = "No Guesses Found";

    /// The platform's spell checker.
    pub trait Spelling: 'static {
        /// `None` when `word` is spelled right (or can't be checked); else the
        /// guesses for it, best first, possibly none.
        fn check(&self, word: &str) -> Option<Vec<String>>;
    }

    struct SpellingProvider(Rc<dyn Spelling>);
    impl Global for SpellingProvider {}

    /// The app's spell checker for every field's menu.
    pub fn set_spelling(provider: Rc<dyn Spelling>, cx: &mut App) {
        cx.set_global(SpellingProvider(provider));
    }

    pub(crate) fn spelling(cx: &App) -> Option<Rc<dyn Spelling>> {
        cx.try_global::<SpellingProvider>()
            .map(|provider| provider.0.clone())
    }

    /// What the menu reads off the field.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Facts {
        pub editable: bool,
        pub selection_text: String,
        /// The misspelled word and its guesses, when the field is editable and
        /// the word at the caret (or the one selected word) is misspelled.
        pub misspelled: Option<Vec<String>>,
        pub can_cut: bool,
        pub can_copy: bool,
        pub can_paste: bool,
        pub can_select_all: bool,
    }

    /// One row of the menu.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Entry {
        Suggestion(String),
        NoGuesses,
        Cut { enabled: bool },
        Copy { enabled: bool },
        Paste { enabled: bool },
        SelectAll { enabled: bool },
        Separator,
    }

    /// The menu's rows for what the field holds. Empty: no menu.
    pub fn entries(facts: &Facts) -> Vec<Entry> {
        if facts.editable {
            let mut rows = Vec::new();
            if let Some(guesses) = &facts.misspelled {
                if guesses.is_empty() {
                    rows.push(Entry::NoGuesses);
                } else {
                    rows.extend(
                        guesses
                            .iter()
                            .take(MAX_SUGGESTIONS)
                            .map(|word| Entry::Suggestion(word.clone())),
                    );
                }
                rows.push(Entry::Separator);
            }
            rows.extend([
                Entry::Cut {
                    enabled: facts.can_cut,
                },
                Entry::Copy {
                    enabled: facts.can_copy,
                },
                Entry::Paste {
                    enabled: facts.can_paste,
                },
                Entry::Separator,
                Entry::SelectAll {
                    enabled: facts.can_select_all,
                },
            ]);
            return rows;
        }
        if !facts.selection_text.trim().is_empty() {
            return vec![Entry::Copy {
                enabled: facts.can_copy,
            }];
        }
        Vec::new()
    }

    fn word_char(ch: char) -> bool {
        ch.is_alphanumeric() || ch == '\'' || ch == '’'
    }

    /// The word the suggestions are for, as a byte range of `text`: the
    /// selection when it is exactly one word, else (with nothing selected) the
    /// word around the caret. A GPUI field doesn't move the caret on a
    /// right-click, so this is the word being typed or selected rather than the
    /// one under the pointer.
    pub fn spelling_word(text: &str, selection: Range<usize>) -> Option<Range<usize>> {
        let Range { start, end } = selection;
        if start > end
            || end > text.len()
            || !text.is_char_boundary(start)
            || !text.is_char_boundary(end)
        {
            return None;
        }
        if start < end {
            let selected = &text[start..end];
            return (selected.chars().all(word_char) && selected.chars().any(char::is_alphabetic))
                .then_some(start..end);
        }
        let before = text[..start]
            .char_indices()
            .rev()
            .take_while(|(_, ch)| word_char(*ch))
            .last()
            .map_or(start, |(index, _)| index);
        let after = text[start..]
            .char_indices()
            .find(|(_, ch)| !word_char(*ch))
            .map_or(text.len(), |(index, _)| start + index);
        let word = &text[before..after];
        // Trailing or leading apostrophes are quotes, not part of the word.
        let trimmed_start = before + (word.len() - word.trim_start_matches(['\'', '’']).len());
        let trimmed_end = after - (word.len() - word.trim_end_matches(['\'', '’']).len());
        (trimmed_start < trimmed_end
            && text[trimmed_start..trimmed_end]
                .chars()
                .any(char::is_alphabetic))
        .then_some(trimmed_start..trimmed_end)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn editable() -> Facts {
            Facts {
                editable: true,
                can_paste: true,
                can_select_all: true,
                ..Facts::default()
            }
        }

        #[test]
        fn an_editable_field_gets_the_edit_rows_in_order() {
            assert_eq!(
                entries(&editable()),
                vec![
                    Entry::Cut { enabled: false },
                    Entry::Copy { enabled: false },
                    Entry::Paste { enabled: true },
                    Entry::Separator,
                    Entry::SelectAll { enabled: true },
                ]
            );
        }

        #[test]
        fn a_misspelled_word_puts_up_to_five_guesses_first_or_no_guesses() {
            let guesses: Vec<String> = ["a", "b", "c", "d", "e", "f"].map(String::from).to_vec();
            let rows = entries(&Facts {
                misspelled: Some(guesses),
                ..editable()
            });
            assert_eq!(
                rows[..6],
                [
                    Entry::Suggestion("a".into()),
                    Entry::Suggestion("b".into()),
                    Entry::Suggestion("c".into()),
                    Entry::Suggestion("d".into()),
                    Entry::Suggestion("e".into()),
                    Entry::Separator,
                ]
            );
            let none = entries(&Facts {
                misspelled: Some(Vec::new()),
                ..editable()
            });
            assert_eq!(none[..2], [Entry::NoGuesses, Entry::Separator]);
        }

        #[test]
        fn read_only_text_gets_copy_when_selected_and_otherwise_no_menu() {
            let selected = Facts {
                selection_text: "words".into(),
                can_copy: true,
                ..Facts::default()
            };
            assert_eq!(entries(&selected), vec![Entry::Copy { enabled: true }]);
            assert!(entries(&Facts::default()).is_empty());
            let blank = Facts {
                selection_text: "  ".into(),
                ..Facts::default()
            };
            assert!(entries(&blank).is_empty());
        }

        #[test]
        fn the_word_is_the_selected_word_or_the_one_at_the_caret() {
            let text = "Helo wrold, it's 2026";
            assert_eq!(spelling_word(text, 0..4), Some(0..4));
            // Two words selected: no single word to spell.
            assert_eq!(spelling_word(text, 0..10), None);
            // The caret inside, before and after a word.
            assert_eq!(spelling_word(text, 7..7), Some(5..10));
            assert_eq!(spelling_word(text, 5..5), Some(5..10));
            assert_eq!(spelling_word(text, 10..10), Some(5..10));
            // An apostrophe inside a word belongs to it.
            assert_eq!(spelling_word(text, 13..13), Some(12..16));
            // Numbers are not spelled.
            assert_eq!(spelling_word(text, 18..18), None);
            // Quotes around a word are not part of it.
            assert_eq!(spelling_word("say 'teh'", 6..6), Some(5..8));
            // Not on a char boundary or out of range: nothing.
            assert_eq!(spelling_word("café", 4..4), None);
            assert_eq!(spelling_word("abc", 2..9), None);
        }
    }
}
