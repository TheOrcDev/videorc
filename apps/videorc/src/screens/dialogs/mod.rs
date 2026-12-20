//! Shell-hosted dialogs (plan 260 Phase 3, L3): End livestream, ConfirmDialog
//! delete/remove questions, and start-blocked refusals. Built on the kit's
//! Dialog. Go Live stays with Destinations (G23h6).
//!
//! Mounted by the shell over every page, as Electron's `EndLivestreamDialog`
//! and the confirm recipe are.

mod confirm;
#[allow(
    dead_code,
    reason = "Confirmation copy recipes retained for pending screen parity wiring"
)]
pub mod copy;
mod end_livestream;
mod start_blocked;
mod whats_new;

use std::sync::Arc;

use gpui::{Context, Entity, EventEmitter, Window, div, prelude::*};
use videorc_app_core::nav::PageId;
use videorc_kit::dialog::DialogHandle;

use crate::app::bridge::Mirror;
use crate::screens::studio::transport::{AppStudio, SessionControls};

/// Opens a page from a dialog jump (start-blocked → Destinations).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenPage(pub PageId);

impl EventEmitter<OpenPage> for DialogsHost {}

/// Runs a Dialog's `on_open_change` work on its owner once the current
/// update ends. The handle's `close()` calls `on_open_change` synchronously,
/// and an owner usually closes its own dialog from inside its own update (a
/// Cancel listener, a spawned job's `update_in`): updating the owner there
/// again is gpui's double-lease panic (the owner's screen-picker crash,
/// 2026-11-27). Every `on_open_change` that touches its owner goes through
/// here; `on_open_change_defers_its_owner_update` guards it.
pub fn after_open_change<T: 'static>(
    owner: &gpui::WeakEntity<T>,
    window: &Window,
    cx: &mut gpui::App,
    change: impl FnOnce(&mut T, &mut Window, &mut Context<T>) + 'static,
) {
    let owner = owner.clone();
    window.defer(cx, move |window, cx| {
        let _ = owner.update(cx, |owner, cx| change(owner, window, cx));
    });
}

/// Enter submits here (Win11 VM grind B1): `child` answers the kit Dialog's
/// `Confirm` with `submit` and stops it. Left to the Dialog, `Confirm` (its
/// `enter` binding, on key down) goes on to the focused control: from a
/// single-line field, which hands Enter on, it does nothing (it closed the
/// dialog with nothing submitted until the bug hunt of 2026-12-19), and a
/// focused footer button presses itself on key up.
///
/// Wrap a dialog's text field and its primary footer button with the same
/// `submit`, never Cancel. `submit` keeps the dialog open while it waits for
/// a save, and returns early while one is in flight, so Enter never closes a
/// dialog under a write. Answered here, the button's key-down arming never
/// runs (an action stops the key's dispatch), so one Enter submits once.
/// Pair with `Dialog::initial_focus(field)`, so typing reaches the field as
/// the dialog opens (B2); `dialogs_with_a_field_submit_on_enter` guards both.
pub fn submit_on_enter(
    submit: impl Fn(&gpui_base::actions::Confirm, &mut Window, &mut gpui::App) + 'static,
    child: impl IntoElement,
) -> gpui::Div {
    div()
        .on_action(move |action: &gpui_base::actions::Confirm, window, cx| {
            submit(action, window, cx);
            cx.stop_propagation();
        })
        .child(child)
}

/// A field in a dialog whose Enter has no one action (a long form that
/// submits on Ctrl+Enter): Enter in it does nothing, rather than the Dialog's
/// `Confirm` closing the form with everything typed lost.
pub fn hold_on_enter(child: impl IntoElement) -> gpui::Div {
    submit_on_enter(|_, _, _| {}, child)
}

/// ConfirmDialog's destructive vs consequential (replace) answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmVariant {
    Destructive,
    #[allow(
        dead_code,
        reason = "Consequential confirmation style retained beside destructive dialogs"
    )]
    Default,
}

/// One ConfirmDialog question (exact Electron props).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmRequest {
    pub title: String,
    pub description: String,
    pub cancel_label: String,
    pub confirm_label: String,
    pub confirm_variant: ConfirmVariant,
    /// While the action runs (`"Deleting…"`); falls back to `confirm_label`.
    pub pending_label: Option<String>,
}

/// A jump beside OK on a start-blocked dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartBlockedJump {
    pub label: &'static str,
    pub page: PageId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartBlocked {
    pub title: String,
    pub description: Option<String>,
    pub jump: Option<StartBlockedJump>,
}

type ConfirmAction = Box<dyn FnOnce(&mut DialogsHost, &mut Window, &mut Context<DialogsHost>)>;

/// The shell's dialog host: End livestream, Confirm, start-blocked, What's New.
pub struct DialogsHost {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    controls: Entity<Mirror<SessionControls>>,
    end: DialogHandle,
    end_was_open: bool,
    #[cfg(debug_assertions)]
    seeded_end: Option<end_livestream::SeededEndLivestream>,
    confirm: DialogHandle,
    confirm_was_open: bool,
    confirm_question: Option<ConfirmRequest>,
    confirm_pending: bool,
    confirm_action: Option<ConfirmAction>,
    blocked: DialogHandle,
    blocked_was_open: bool,
    start_blocked: Option<StartBlocked>,
    /// Set from an async refusal; [`sync_start_blocked`] opens it with a window.
    pending_start_blocked: Option<String>,
    whats_new: whats_new::WhatsNewState,
}

impl DialogsHost {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        controls: Entity<Mirror<SessionControls>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&controls, |_, _, cx| cx.notify()).detach();
        Self {
            studio,
            runtime,
            controls,
            end: DialogHandle::new(false),
            end_was_open: false,
            #[cfg(debug_assertions)]
            seeded_end: None,
            confirm: DialogHandle::new(false),
            confirm_was_open: false,
            confirm_question: None,
            confirm_pending: false,
            confirm_action: None,
            blocked: DialogHandle::new(false),
            blocked_was_open: false,
            start_blocked: None,
            pending_start_blocked: None,
            whats_new: whats_new::WhatsNewState::default(),
        }
    }

    /// Whether the End livestream confirmation dialog is open.
    pub fn end_livestream_open(&self) -> bool {
        self.end.is_open()
    }
}

impl Render for DialogsHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_end_livestream(window, cx);
        self.sync_confirm(window, cx);
        self.sync_start_blocked(window, cx);
        self.sync_whats_new(window, cx);
        div()
            .child(self.end_livestream_dialog(cx))
            .child(self.confirm_dialog(cx))
            .child(self.start_blocked_dialog(cx))
            .child(self.whats_new_dialog(window, cx))
    }
}

#[cfg(test)]
mod open_change_guard {
    use std::path::{Path, PathBuf};

    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    /// The Dialog callback: `on_open_change(` up to the first `})` that
    /// closes it, at most 16 lines.
    fn callback(lines: &[&str], start: usize) -> String {
        let indent = lines[start].len() - lines[start].trim_start().len();
        let mut body = String::new();
        for line in lines.iter().skip(start).take(16) {
            body.push_str(line);
            body.push('\n');
            let trimmed = line.trim_start();
            if body.lines().count() > 1
                && line.len() - trimmed.len() == indent
                && trimmed.starts_with("})")
            {
                break;
            }
        }
        body
    }

    /// The owner's screen-picker crash (2026-11-27): a Dialog's
    /// `on_open_change` that updates its owner in place panics with gpui's
    /// double lease when the owner closes the dialog from its own update.
    /// Each Dialog callback (four arguments: open, reason, window, cx) that
    /// updates an entity defers it ([`super::after_open_change`] or a
    /// `defer`). Popover callbacks take three and are not Dialogs.
    #[test]
    fn on_open_change_defers_its_owner_update() {
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let dialog_callback = |text: &str| {
            text.lines().take(3).any(|line| {
                line.split('|')
                    .nth(1)
                    .is_some_and(|args| args.split(',').count() == 4)
            })
        };
        let mut checked = 0;
        let mut offenders = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (index, line) in lines.iter().enumerate() {
                if !line.trim_start().starts_with(".on_open_change(") {
                    continue;
                }
                let body = callback(&lines, index);
                if !dialog_callback(&body) {
                    continue;
                }
                checked += 1;
                if body.contains(".update(cx")
                    && !body.contains("after_open_change(")
                    && !body.contains("defer(")
                {
                    offenders.push(format!("{}:{}", file.display(), index + 1));
                }
            }
        }
        assert!(checked >= 13, "found only {checked} Dialog callbacks");
        assert!(
            offenders.is_empty(),
            "Dialog on_open_change updates its owner in place (double lease): {offenders:?}"
        );
    }

    /// Win11 VM grind (2026-12-17): a field's Enter is the Dialog's Confirm,
    /// which closes the dialog before the field's `PressEnter` is heard, so a
    /// `PressEnter` handler gated on the dialog being open never runs (Enter
    /// closed Rename scene and Rename recording without renaming). A dialog
    /// field submits by answering Confirm around the field instead.
    #[test]
    fn no_enter_submit_waits_for_an_open_dialog() {
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        // Split, so this test's own lines never match.
        let (enter, open) = (concat!("Press", "Enter"), concat!("is_", "open()"));
        let offenders: Vec<String> = files
            .iter()
            .flat_map(|file| {
                let text = std::fs::read_to_string(file).unwrap();
                text.lines()
                    .enumerate()
                    .filter(|(_, line)| line.contains(enter) && line.contains(open))
                    .map(|(index, _)| format!("{}:{}", file.display(), index + 1))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(
            offenders.is_empty(),
            "PressEnter gated on an open dialog never fires: {offenders:?}"
        );
    }

    /// Files with a Dialog and a single-line field whose Enter needs nothing
    /// from the dialog, and why.
    const ENTER_NOT_NEEDED: &[(&str, &str)] = &[
        (
            "screens/destinations/discord.rs",
            "fields on the page; the dialog is a confirm",
        ),
        (
            "screens/destinations/mod.rs",
            "fields on the page; the dialog is a confirm",
        ),
        (
            "screens/avatar/persona.rs",
            "the name is on the page; the dialogs are confirms",
        ),
        (
            "screens/avatar/creator.rs",
            "the name is on the page; the dialog is a confirm",
        ),
        (
            "screens/sources/srt_camera.rs",
            "the port is on the page; the dialog is a confirm",
        ),
        (
            "screens/sidekick/clean_cut.rs",
            "the search is on the page; the dialog is a confirm",
        ),
        (
            "screens/scene/dialogs/picker.rs",
            "a search: Enter in it does nothing; Escape closes the picker",
        ),
    ];

    /// Files that submit on Enter whose dialog starts somewhere other than
    /// the field, and why.
    const FOCUS_NOT_ON_THE_FIELD: &[(&str, &str)] = &[
        (
            "screens/settings/connect_agent.rs",
            "the app choice comes before the name",
        ),
        (
            "screens/destinations/schedule.rs",
            "only its buttons submit; its fields hold Enter",
        ),
    ];

    /// Review of #3162: a dialog with a single-line field and no Enter
    /// handling at all closed on Enter with nothing saved (Sound, Guest and
    /// Avatar rename had no `PressEnter`, so the guard above passed them).
    /// Every file with a Dialog and a single-line field answers the Dialog's
    /// `Confirm` ([`super::submit_on_enter`], [`super::hold_on_enter`], or its
    /// own handler), and a file that submits on Enter starts its dialog on
    /// the field (`initial_focus`), unless listed with a reason.
    #[test]
    fn dialogs_with_a_field_submit_on_enter() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&src, &mut files);
        // Split, so this file's own lines never count.
        let dialog = concat!("Dialog::", "new(");
        let fields = [concat!("Input::", "new("), concat!("InputGroup::", "new(")];
        let submits = concat!("submit_on_", "enter(");
        let answers = [
            submits,
            concat!("hold_on_", "enter("),
            concat!("actions::", "Confirm"),
            concat!("&", "Confirm"),
        ];
        let focus = concat!("initial_", "focus(");
        let listed = |list: &[(&str, &str)], name: &str| list.iter().any(|(file, _)| *file == name);
        let (mut checked, mut no_enter, mut no_focus) = (0, Vec::new(), Vec::new());
        for file in files {
            let name = file
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if name == "screens/dialogs/mod.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            if !text.contains(dialog) || !fields.iter().any(|field| text.contains(field)) {
                continue;
            }
            checked += 1;
            if !answers.iter().any(|answer| text.contains(answer))
                && !listed(ENTER_NOT_NEEDED, &name)
            {
                no_enter.push(name.clone());
            }
            if text.contains(submits)
                && !text.contains(focus)
                && !listed(FOCUS_NOT_ON_THE_FIELD, &name)
            {
                no_focus.push(name);
            }
        }
        assert!(
            checked >= 15,
            "found only {checked} files with a dialog and a field"
        );
        assert!(
            no_enter.is_empty(),
            "a dialog field's Enter does nothing: {no_enter:?}"
        );
        assert!(
            no_focus.is_empty(),
            "a dialog that submits on Enter doesn't start on its field: {no_focus:?}"
        );
    }
}

/// Enter in a dialog's field, and on its primary button, driven through
/// gpui's keymap.
#[cfg(test)]
mod enter_in_a_field {
    use gpui::{Entity, FocusHandle, Focusable, Render, TestAppContext, div, prelude::*};
    use videorc_kit::button::Button;
    use videorc_kit::dialog::{Dialog, DialogHandle};
    use videorc_kit::input::{Input, InputState};

    use super::submit_on_enter;

    struct RenameDialog {
        name: Entity<InputState>,
        /// The Rename button's focus (Tab's stop after the field).
        button: FocusHandle,
        handle: DialogHandle,
        /// Answer Confirm with `submit_on_enter` (the fix), or leave Enter to
        /// the Dialog.
        answers_confirm: bool,
        /// Each submit, by where it came from, and the name it took.
        submits: Vec<&'static str>,
        submitted: Option<String>,
    }

    impl RenameDialog {
        fn submit(&mut self, from: &'static str, cx: &mut gpui::Context<Self>) {
            self.submits.push(from);
            self.submitted = Some(self.name.read(cx).value().to_string());
        }
    }

    impl Render for RenameDialog {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let field = Input::new("name", &self.name).accessibility_label("Name");
            let rename = Button::new("rename")
                .label("Rename")
                .track_focus(&self.button)
                .on_click(cx.listener(|this, _, _, cx| this.submit("click", cx)));
            let (field, rename) = if self.answers_confirm {
                (
                    submit_on_enter(
                        cx.listener(|this, _, _, cx| this.submit("field", cx)),
                        field,
                    ),
                    submit_on_enter(
                        cx.listener(|this, _, _, cx| this.submit("button", cx)),
                        rename,
                    ),
                )
            } else {
                (div().child(field), div().child(rename))
            };
            let focus: FocusHandle = self.name.focus_handle(cx);
            div().size_full().child(
                Dialog::new("rename", &self.handle, "Rename")
                    .initial_focus(focus)
                    .child(field)
                    .footer(rename),
            )
        }
    }

    fn open(
        cx: &mut TestAppContext,
        answers_confirm: bool,
    ) -> (Entity<RenameDialog>, &mut gpui::VisualTestContext) {
        cx.update(videorc_kit::init);
        let (view, window) = cx.add_window_view(|window, cx| RenameDialog {
            name: cx.new(|cx| InputState::new(window, cx)),
            button: cx.focus_handle().tab_stop(true),
            handle: DialogHandle::new(false),
            answers_confirm,
            submits: Vec::new(),
            submitted: None,
        });
        window.run_until_parked();
        let handle = view.read_with(window, |view, _| view.handle.clone());
        window.update(|window, cx| handle.open(window, cx));
        window.run_until_parked();
        (view, window)
    }

    fn state(
        view: &Entity<RenameDialog>,
        window: &mut gpui::VisualTestContext,
    ) -> (Vec<&'static str>, Option<String>, bool) {
        view.read_with(window, |view, _| {
            (
                view.submits.clone(),
                view.submitted.clone(),
                view.handle.is_open(),
            )
        })
    }

    /// A whole Enter press: key down (where the Dialog's `enter` binding
    /// runs) and key up (where a focused button's keyboard click fires).
    fn press_enter(window: &mut gpui::VisualTestContext) {
        window.simulate_keystrokes("enter");
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        window.run_until_parked();
    }

    /// The focus moves from the name field to the Rename button, as Tab
    /// takes it in the app (the test window has no Tab binding).
    fn focus_the_button(view: &Entity<RenameDialog>, window: &mut gpui::VisualTestContext) {
        let button = view.read_with(window, |view, _| view.button.clone());
        window.update(|window, cx| button.focus(window, cx));
        window.run_until_parked();
        let (on_button, on_field) = window.update(|window, cx| {
            (
                button.is_focused(window),
                view.read(cx).name.focus_handle(cx).is_focused(window),
            )
        });
        assert!(on_button && !on_field, "the Rename button holds the focus");
    }

    #[gpui::test]
    fn enter_submits_once_and_the_dialog_stays_for_its_answer(cx: &mut TestAppContext) {
        let (view, window) = open(cx, true);
        // The field took focus as the dialog opened: typing reaches it.
        window.simulate_input("Grind");
        press_enter(window);
        let (submits, submitted, open) = state(&view, window);
        assert_eq!(submits, ["field"], "one Enter submits exactly once");
        assert_eq!(submitted.as_deref(), Some("Grind"));
        assert!(open, "the owner closes the dialog once the write lands");
    }

    /// Left to the Dialog, Enter in a field does nothing: the VM saw it
    /// close the dialog with nothing submitted, until the kit Dialog left
    /// Enter to the focused control (bug hunt 2026-12-19, visual #2).
    #[gpui::test]
    fn unanswered_enter_in_the_field_keeps_the_dialog(cx: &mut TestAppContext) {
        let (view, window) = open(cx, false);
        window.simulate_input("Grind");
        press_enter(window);
        let (submits, _, open) = state(&view, window);
        assert!(submits.is_empty());
        assert!(open, "Enter no longer throws the typed name away");
    }

    /// Review of #3162: Tab to Rename, then Enter. The Dialog's Confirm runs
    /// on key down; answered around the button it renames once (the
    /// button's own key-up click never arms, since the action stopped the
    /// key), and the dialog stays.
    #[gpui::test]
    fn enter_on_the_focused_rename_button_renames_once(cx: &mut TestAppContext) {
        let (view, window) = open(cx, true);
        window.simulate_input("Grind");
        focus_the_button(&view, window);
        press_enter(window);
        let (submits, submitted, open) = state(&view, window);
        // Only the button's Confirm: no second submit from its key-up click.
        assert_eq!(
            submits,
            ["button"],
            "Enter on the button submits exactly once"
        );
        assert_eq!(submitted.as_deref(), Some("Grind"));
        assert!(open);
    }

    /// Left to the Dialog, Enter on the focused button presses it, once:
    /// it closed the dialog on key down, and the button's key-up click found
    /// the focus gone, until the kit Dialog left Enter to the focused control
    /// (bug hunt 2026-12-19, visual #2: "End livestream" cancelled).
    #[gpui::test]
    fn unanswered_enter_on_the_button_presses_it(cx: &mut TestAppContext) {
        let (view, window) = open(cx, false);
        window.simulate_input("Grind");
        focus_the_button(&view, window);
        press_enter(window);
        let (submits, submitted, open) = state(&view, window);
        assert_eq!(submits, ["click"], "the button's own click, once");
        assert_eq!(submitted.as_deref(), Some("Grind"));
        assert!(open);
    }
}
