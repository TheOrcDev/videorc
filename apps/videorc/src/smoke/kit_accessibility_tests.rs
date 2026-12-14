use std::{cell::Cell, rc::Rc};

use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke,
    Modifiers, Render, Subscription, TestAppContext, VisualTestContext, Window, WindowAppearance,
    div, point, prelude::*, px,
};
use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};
use videorc_kit::{
    button::{Button, ButtonSize},
    command::{CommandInput, InputState},
    field::Field,
    kbd::{Kbd, kbd_group},
    kebab_menu::{KebabMenu, KebabMenuItem},
    power_slider::{PowerSlider, PowerSliderMark},
    settings_row::SettingsRow,
    shortcut_keys::ShortcutKeys,
    slider::SliderState,
    status_bar::{StatusBar, StatusBarHint},
    status_dot::StatusDot,
    theme::AppearanceOverride,
    toast::{ToastData, ToastKind, Toaster},
};

use crate::app::tab_focus::{self, TabRoot};

struct KitFields {
    search: Entity<InputState>,
    slider: Entity<SliderState>,
}

impl Render for KitFields {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(StatusDot::new("source").label("Camera"))
            .child(Kbd::new("M"))
            .child(Field::new("schedule").description("The time is in your local zone."))
            .child(SettingsRow::new("options", "Options").error("Could not save your settings."))
            .child(
                PowerSlider::new("blur", "Blur strength", &self.slider).marks(vec![
                    PowerSliderMark {
                        value: 10.0,
                        label: Some("Slight".into()),
                    },
                    PowerSliderMark {
                        value: 100.0,
                        label: Some("Strong".into()),
                    },
                ]),
            )
            .child(CommandInput::new(&self.search))
    }
}

fn tree(window: &mut VisualTestContext) -> videorc_app_core::smoke::ui_tree::UiNode {
    window.run_until_parked();
    window.update(|window, _| parse_gpui_tree(&window.debug_a11y_tree_json().unwrap()).unwrap())
}

#[gpui::test]
fn kit_fields_expose_their_words_in_both_themes(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
        cx.update(|cx| cx.set_global(AppearanceOverride(Some(appearance))));
        let (_, window) = cx.add_window_view(|window, cx| KitFields {
            search: cx.new(|cx| InputState::new(window, cx)),
            slider: cx.new(|_| SliderState::new().min(10.0).max(100.0)),
        });
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let dump: serde_json::Value = serde_json::from_str(&dump).unwrap();
        let nodes = dump["nodes"].as_object().unwrap();
        for (role, property, words) in [
            ("Label", "value", "Camera"),
            ("Label", "value", "M"),
            ("Label", "value", "The time is in your local zone."),
            ("Alert", "label", "Could not save your settings."),
            ("Label", "value", "Slight"),
            ("Label", "value", "Strong"),
            ("TextInput", "label", "Search"),
        ] {
            assert!(
                nodes.values().any(|node| {
                    node["aria"]["role"] == role && node["aria"][property] == words
                }),
                "{appearance:?}: missing {role} with {words:?}"
            );
        }
    }
}

/// The same key twice under one parent: the status bar's ⌘ chips, a group's
/// repeated key. Each chip's words are a `Label` whose id is made from them,
/// so they collided into one node (a debug panic on the first Studio frame,
/// 2026-12-03) until each chip took an id of its own.
struct RepeatedKeys;

impl Render for RepeatedKeys {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("status-bar")
            .child(Kbd::new("⌘K").id(("hint", 0usize)))
            .child(Kbd::new("⌘K").id(("hint", 1usize)))
            .child(kbd_group([Kbd::new("⌘"), Kbd::new("⌘")]))
    }
}

#[gpui::test]
fn repeated_key_chips_are_each_their_own_node_and_keep_their_words(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (_, window) = cx.add_window_view(|_, _| RepeatedKeys);
    window.update(|window, _| window.activate_a11y_in_process());
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    let dump: serde_json::Value = serde_json::from_str(&dump).unwrap();
    let labels = |words: &str| {
        dump["nodes"]
            .as_object()
            .unwrap()
            .values()
            .filter(|node| node["aria"]["role"] == "Label" && node["aria"]["value"] == words)
            .count()
    };
    assert_eq!(labels("⌘K"), 2, "both ⌘K chips are named nodes");
    assert_eq!(labels("⌘"), 2, "both chips of the group are named nodes");
}

struct RetryToast {
    toaster: Entity<Toaster>,
    _tab_from_unfocused: Subscription,
}

impl Render for RetryToast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .tab_root(cx)
            .child(Button::new("before-retry").label("Previous control"))
            .child(self.toaster.clone())
    }
}

#[gpui::test]
fn retry_toast_keeps_usable_focus_for_pointer_and_keyboard(cx: &mut TestAppContext) {
    cx.update(|cx| {
        videorc_kit::init(cx);
        tab_focus::init(cx);
    });
    for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
        cx.update(|cx| cx.set_global(AppearanceOverride(Some(appearance))));
        let retried = Rc::new(Cell::new(false));
        let data = ToastData::new(ToastKind::Error, "Could not connect").action("Retry", {
            let retried = retried.clone();
            move |_, _| retried.set(true)
        });
        let (view, window) = cx.add_window_view(|window, cx| RetryToast {
            toaster: cx.new(Toaster::new),
            _tab_from_unfocused: tab_focus::install(window, cx),
        });
        let toaster = view.read_with(window, |view, _| view.toaster.clone());
        window.update(|window, cx| {
            window.activate_a11y_in_process();
            toaster.update(cx, |toaster, cx| {
                toaster.show("retry-toast", data.clone(), window, cx);
            });
        });
        window.run_until_parked();

        let previous = UiSelector::label("Previous control");
        let selector = UiSelector::label("Retry");
        window.simulate_keystrokes("tab");
        let initial = tree(window);
        assert!(previous.find(&initial).unwrap().focused);
        let retry = selector.find(&initial).unwrap();
        assert_eq!(retry.role, "button");
        assert!(retry.actions.iter().any(|action| action == "focus"));

        let bounds = retry.bounds.as_ref().unwrap();
        window.simulate_click(
            point(
                px((bounds.x + bounds.width / 2.0) as f32),
                px((bounds.y + bounds.height / 2.0) as f32),
            ),
            Modifiers::default(),
        );
        assert!(retried.replace(false), "{appearance:?}: pointer activation");
        assert!(previous.find(&tree(window)).unwrap().focused);

        window.update(|window, cx| {
            toaster.update(cx, |toaster, cx| {
                toaster.show("retry-toast", data, window, cx);
            });
        });
        window.run_until_parked();
        window.simulate_keystrokes("tab");
        assert!(selector.find(&tree(window)).unwrap().focused);
        let enter = window
            .update(|_, cx| Keystroke::parse_with_os("enter", cx.platform_info().os).unwrap());
        window.simulate_event(KeyDownEvent {
            keystroke: enter.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        window.simulate_event(KeyUpEvent { keystroke: enter });
        assert!(retried.get(), "{appearance:?}: keyboard activation");
        assert!(previous.find(&tree(window)).unwrap().focused);
    }
}

/// The command palette's results (the Linux Orca run, 2026-12-05): the
/// search field keeps the focus while the selected row is the tree's active
/// descendant, so a screen reader reads each row as the arrows reach it.
struct PaletteResults {
    search: Entity<InputState>,
    selected: usize,
}

impl Render for PaletteResults {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.search.read(cx).focus_handle(cx);
        div().child(CommandInput::new(&self.search)).children(
            ["Start recording", "Go live…"]
                .into_iter()
                .enumerate()
                .map(|(index, label)| {
                    crate::screens::command_palette::result_option(
                        index,
                        label.into(),
                        index == self.selected,
                        None,
                        None,
                        &focus,
                        Button::new(("row", index)).label(label),
                    )
                }),
        )
    }
}

fn active_descendant_label(window: &mut VisualTestContext) -> Option<String> {
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    let dump: serde_json::Value = serde_json::from_str(&dump).unwrap();
    let id = dump["active_descendant_focus"].as_str()?.to_string();
    let node = &dump["nodes"][&id]["aria"];
    assert_eq!(
        node["role"], "ListBoxOption",
        "the active descendant is an option"
    );
    node["label"].as_str().map(str::to_string)
}

#[gpui::test]
fn the_palettes_selected_row_is_the_search_fields_active_descendant(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (view, window) = cx.add_window_view(|window, cx| PaletteResults {
        search: cx.new(|cx| InputState::new(window, cx)),
        selected: 0,
    });
    window.update(|window, _| window.activate_a11y_in_process());
    // Nothing focused: no row claims the focus.
    assert_eq!(active_descendant_label(window), None);
    window.update(|window, cx| {
        let focus = view.read(cx).search.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    assert_eq!(
        active_descendant_label(window).as_deref(),
        Some("Start recording")
    );
    // An arrow moves the selection: the next row is read, the field keeps
    // the keyboard focus.
    view.update(window, |view, cx| {
        view.selected = 1;
        cx.notify();
    });
    assert_eq!(active_descendant_label(window).as_deref(), Some("Go live…"));
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });
}

/// A result that is off: Linux can't hide a window from capture (P100).
struct OffResult {
    search: Entity<InputState>,
}

const OFF_ROW: &str = "Hide Stream Manager from stream";
const OFF_REASON: &str = "This system cannot hide a window from screen capture.";

impl Render for OffResult {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.search.read(cx).focus_handle(cx);
        div()
            .child(CommandInput::new(&self.search))
            .child(crate::screens::command_palette::result_option(
                0,
                "Start recording".into(),
                false,
                None,
                None,
                &focus,
                Button::new(("row", 0usize)).label("Start recording"),
            ))
            .child(crate::screens::command_palette::result_option(
                1,
                OFF_ROW.into(),
                true,
                Some(Some(OFF_REASON)),
                None,
                &focus,
                Button::new(("row", 1usize)).label(OFF_ROW).disabled(true),
            ))
            // Off with no reason to give (a row that needs a connection, say).
            .child(crate::screens::command_palette::result_option(
                2,
                OFF_NO_REASON_ROW.into(),
                false,
                Some(None),
                None,
                &focus,
                Button::new(("row", 2usize))
                    .label(OFF_NO_REASON_ROW)
                    .disabled(true),
            ))
    }
}

const OFF_NO_REASON_ROW: &str = "Go live…";

/// The option a screen reader reads for a row that is off says so, and why
/// (cmdk's `aria-disabled` item with its context): before, the option node
/// around the row read as a working option with no reason (P100, after #2934).
#[gpui::test]
fn a_palette_result_that_is_off_is_an_option_that_is_off_with_its_reason(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (_, window) = cx.add_window_view(|window, cx| OffResult {
        search: cx.new(|cx| InputState::new(window, cx)),
    });
    window.update(|window, _| window.activate_a11y_in_process());
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    let tree = parse_gpui_tree(&dump).unwrap();
    let options: Vec<_> = UiSelector::label(OFF_ROW)
        .find_all(&tree)
        .into_iter()
        .filter(|node| node.role == "list-box-option")
        .collect();
    assert_eq!(options.len(), 1, "{dump}");
    assert!(!options[0].enabled, "the option is off");
    assert_eq!(options[0].description.as_deref(), Some(OFF_REASON));
    let on = UiSelector::label("Start recording")
        .find_all(&tree)
        .into_iter()
        .find(|node| node.role == "list-box-option")
        .unwrap();
    assert!(on.enabled);
    assert_eq!(on.description, None);
    // Off with no reason: disabled, and nothing made up to say why.
    let off_no_reason = UiSelector::label(OFF_NO_REASON_ROW)
        .find_all(&tree)
        .into_iter()
        .find(|node| node.role == "list-box-option")
        .unwrap();
    assert!(!off_no_reason.enabled);
    assert_eq!(off_no_reason.description, None);
}

/// Every page's title is a level-1 heading named by the page (Electron's
/// toolbar `h1`), the node the shell focuses after keyboard navigation, so
/// Health announces "Health" as the other pages announce theirs.
struct PageTitle {
    focus: gpui::FocusHandle,
}

impl Render for PageTitle {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = videorc_kit::theme::current(window, cx).theme();
        crate::app::shell::toolbar("Health", &self.focus, t)
    }
}

#[gpui::test]
fn a_page_title_is_a_focusable_level_one_heading(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (view, window) = cx.add_window_view(|_, cx| PageTitle {
        focus: cx.focus_handle(),
    });
    window.update(|window, _| window.activate_a11y_in_process());
    window.update(|window, cx| {
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    let dump: serde_json::Value = serde_json::from_str(&dump).unwrap();
    let id = dump["gpui_focus"]
        .as_str()
        .expect("the title holds the focus");
    let node = &dump["nodes"][id]["aria"];
    assert_eq!(node["role"], "Heading");
    assert_eq!(node["label"], "Health");
    assert_eq!(node["level"], 1);
}

/// Narrator and VoiceOver gaps (#2786, #2542): the Library row's "Session
/// actions" opened its menu on a press with no click listener, so its node had
/// no default action; the status bar's Notes and Stream Manager are pressed
/// toggles with one. Each must be a named button that offers Click (GPUI
/// answers it with a pointer press at the button).
struct ActionButtons;

impl Render for ActionButtons {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(
                KebabMenu::new(
                    "actions-session",
                    vec![KebabMenuItem::new("markers", "Markers", |_, _| {})],
                )
                .label("Session actions"),
            )
            .child(
                StatusBar::new()
                    .child(
                        StatusBarHint::new(
                            "notes",
                            "Notes",
                            ShortcutKeys::keystrokes("cmd-shift-n"),
                        )
                        .pressed(false)
                        .on_click(|_, _, _| {}),
                    )
                    .child(
                        StatusBarHint::new(
                            "stream-manager",
                            "Stream Manager",
                            ShortcutKeys::keystrokes("cmd-shift-j"),
                        )
                        .pressed(true)
                        .on_click(|_, _, _| {}),
                    ),
            )
    }
}

fn assert_button_offers_click(window: &mut VisualTestContext, label: &str) {
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    let dump: serde_json::Value = serde_json::from_str(&dump).unwrap();
    let nodes = dump["nodes"].as_object().unwrap();
    let node = nodes
        .values()
        .map(|node| &node["aria"])
        .find(|aria| aria["label"] == label)
        .unwrap_or_else(|| panic!("no node named {label:?}"));
    assert_eq!(node["role"], "Button", "{label} is a button");
    let actions = node["on_action"].as_array().cloned().unwrap_or_default();
    assert!(
        actions.iter().any(|action| action == "Click"),
        "{label} offers Click, has {actions:?}"
    );
}

#[gpui::test]
fn session_actions_notes_stream_manager_and_the_bell_offer_a_default_action(
    cx: &mut TestAppContext,
) {
    cx.update(videorc_kit::init);
    let (_, window) = cx.add_window_view(|_, _| ActionButtons);
    window.update(|window, _| window.activate_a11y_in_process());
    for label in ["Session actions", "Notes", "Stream Manager"] {
        assert_button_offers_click(window, label);
    }
    let (_runtime, _, window) = notification_centre(cx);
    assert_button_offers_click(window, "Notifications");
}

/// The real notification centre (`screens::notifications::Centre`), whose bell
/// is the status bar's (#2944 review: a hand-copied bell left the real one
/// untested). Its Hub reads a Studio whose backend never starts, and the
/// window isn't "main", so it posts no system notifications. The runtime must
/// outlive the window.
fn notification_centre(
    cx: &mut TestAppContext,
) -> (
    tokio::runtime::Runtime,
    Entity<crate::screens::notifications::Centre>,
    &mut VisualTestContext,
) {
    use videorc_app_core::{BackendClient, BackendState, ClientConfig, Studio, StudioConfig};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let hub = {
        let _entered = runtime.enter();
        let (_, backend) = tokio::sync::watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(backend.clone(), ClientConfig::default());
        let studio = std::sync::Arc::new(Studio::new(
            std::sync::Arc::new(client),
            StudioConfig::default(),
        ));
        let handle = runtime.handle().clone();
        cx.new(|cx| crate::screens::notifications::Hub::new(studio, handle, backend, None, cx))
    };
    let (centre, window) = cx.add_window_view(|window, cx| {
        crate::screens::notifications::Centre::new(hub, "stream-manager", window, cx)
    });
    window.update(|window, _| window.activate_a11y_in_process());
    window.run_until_parked();
    (runtime, centre, window)
}

fn centre_open(
    window: &mut VisualTestContext,
    centre: &Entity<crate::screens::notifications::Centre>,
) -> bool {
    window.run_until_parked();
    window.update(|_, cx| centre.read(cx).is_open())
}

fn labels_with_role(window: &mut VisualTestContext, role: &str) -> Vec<String> {
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    let dump: serde_json::Value = serde_json::from_str(&dump).unwrap();
    dump["nodes"]
        .as_object()
        .unwrap()
        .values()
        .filter(|node| node["aria"]["role"] == role)
        .filter_map(|node| node["aria"]["label"].as_str().map(str::to_string))
        .collect()
}

/// VoiceOver's press and Narrator's Invoke send AccessKit's Click action; the
/// harness sends the same request through GPUI's own handling (no pointer
/// event from the test), and the menu and the bell's list must open.
#[gpui::test]
fn the_default_action_opens_session_actions_and_the_bell(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (_, window) = cx.add_window_view(|_, _| ActionButtons);
    window.update(|window, _| window.activate_a11y_in_process());
    window.run_until_parked();
    assert!(
        !labels_with_role(window, "MenuItem").contains(&"Markers".to_string()),
        "the menu starts closed"
    );
    assert!(window.update(|window, cx| {
        window.simulate_a11y_action("Session actions", gpui::AccessibleAction::Click, cx)
    }));
    assert!(
        labels_with_role(window, "MenuItem").contains(&"Markers".to_string()),
        "Click opened Session actions: {:?}",
        labels_with_role(window, "MenuItem")
    );

    // A node that doesn't offer the action gets nothing (as assistive
    // technology only offers a node's supported actions), so these tests
    // fail when a listener is removed.
    assert!(!window.update(|window, cx| {
        window.simulate_a11y_action("Session actions", gpui::AccessibleAction::Decrement, cx)
    }));

    let (_runtime, centre, window) = notification_centre(cx);
    assert!(!centre_open(window, &centre), "the list starts closed");
    assert!(window.update(|window, cx| {
        window.simulate_a11y_action("Notifications", gpui::AccessibleAction::Click, cx)
    }));
    assert!(centre_open(window, &centre), "Click opened the bell's list");
}

fn press_key(window: &mut VisualTestContext, key: &str) {
    let keystroke =
        window.update(|_, cx| Keystroke::parse_with_os(key, cx.platform_info().os).unwrap());
    window.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(KeyUpEvent { keystroke });
    window.run_until_parked();
}

/// Moves the focus along the Tab order until the control named `label` holds it.
fn focus_named(window: &mut VisualTestContext, label: &str) {
    let selector = UiSelector::label(label);
    for _ in 0..12 {
        if selector
            .find(&tree(window))
            .is_some_and(|node| node.focused)
        {
            return;
        }
        window.update(|window, cx| window.focus_next(cx));
    }
    panic!("{label} never took the focus");
}

fn session_menu_open(window: &mut VisualTestContext) -> bool {
    labels_with_role(window, "MenuItem").contains(&"Markers".to_string())
}

/// The empty click listener gives the trigger GPUI's own keyboard click on
/// Enter and Space, beside the popover's Confirm binding that opened it from
/// the keyboard before (#2944 review): one key must open it once (not open it
/// and shut it again), Escape closes it, and the same key opens it again from
/// the trigger. (A second Enter then runs the menu's first row, which a
/// keyboard open highlights, as Radix: see
/// `a_menu_opened_from_the_keyboard_highlights_its_first_row`.)
#[gpui::test]
fn enter_and_space_open_session_actions_and_the_bell_once(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    for key in ["enter", "space"] {
        let (_, window) = cx.add_window_view(|_, _| ActionButtons);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        focus_named(window, "Session actions");
        press_key(window, key);
        assert!(
            session_menu_open(window),
            "{key} opened Session actions once"
        );
        press_key(window, "escape");
        assert!(!session_menu_open(window), "Escape closed Session actions");
        focus_named(window, "Session actions");
        press_key(window, key);
        assert!(
            session_menu_open(window),
            "{key} opened Session actions again"
        );

        let (_runtime, centre, window) = notification_centre(cx);
        focus_named(window, "Notifications");
        press_key(window, key);
        assert!(
            centre_open(window, &centre),
            "{key} opened the bell's list once"
        );
        press_key(window, "escape");
        assert!(
            !centre_open(window, &centre),
            "Escape closed the bell's list"
        );
        focus_named(window, "Notifications");
        press_key(window, key);
        assert!(
            centre_open(window, &centre),
            "{key} opened the bell's list again"
        );
    }
}

/// A kit menu as the Library row builds it (a KebabMenu over DropdownMenu):
/// its first row is off, so the first row that acts is the second.
struct KeyboardMenu {
    ran: Rc<Cell<bool>>,
}

impl Render for KeyboardMenu {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ran = self.ran.clone();
        div().size_full().child(
            videorc_kit::kebab_menu::KebabMenu::new(
                "actions-keyboard",
                vec![
                    videorc_kit::kebab_menu::KebabMenuItem::new("export", "Export MP4", |_, _| {})
                        .disabled(true),
                    videorc_kit::kebab_menu::KebabMenuItem::new(
                        "markers",
                        "Markers",
                        move |_, _| ran.set(true),
                    ),
                ],
            )
            .label("Session actions"),
        )
    }
}

fn menu_key(window: &mut VisualTestContext, key: &str) {
    let keystroke =
        window.update(|_, cx| Keystroke::parse_with_os(key, cx.platform_info().os).unwrap());
    window.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(KeyUpEvent { keystroke });
    window.run_until_parked();
}

/// The node the tree reports focused (GPUI's focus), as role and name.
fn focused_node(window: &mut VisualTestContext) -> Option<(String, String)> {
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    let dump: serde_json::Value = serde_json::from_str(&dump).unwrap();
    let id = dump["gpui_focus"].as_str()?.to_string();
    let aria = &dump["nodes"][&id]["aria"];
    Some((
        aria["role"].as_str().unwrap_or_default().to_string(),
        aria["label"].as_str().unwrap_or_default().to_string(),
    ))
}

fn open_keyboard_menu(cx: &mut TestAppContext) -> (Rc<Cell<bool>>, &mut VisualTestContext) {
    let ran = Rc::new(Cell::new(false));
    let (_, window) = cx.add_window_view({
        let ran = ran.clone();
        move |_, _| KeyboardMenu { ran }
    });
    window.update(|window, _| window.activate_a11y_in_process());
    window.run_until_parked();
    let trigger = UiSelector::label("Session actions");
    for _ in 0..6 {
        if trigger.find(&tree(window)).is_some_and(|node| node.focused) {
            break;
        }
        window.update(|window, cx| window.focus_next(cx));
    }
    assert!(
        trigger.find(&tree(window)).unwrap().focused,
        "the trigger holds the focus"
    );
    (ran, window)
}

/// Radix's `DropdownMenu` from the keyboard: Enter, Space or Down on the
/// trigger opens the menu with its first row that acts highlighted and
/// focused (a screen reader reads it), and the next Enter runs it.
#[gpui::test]
fn a_menu_opened_from_the_keyboard_highlights_its_first_row(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    for key in ["enter", "space", "down"] {
        let (ran, window) = open_keyboard_menu(cx);
        menu_key(window, key);
        assert_eq!(
            focused_node(window),
            Some(("MenuItem".to_string(), "Markers".to_string())),
            "{key}: the first row that acts is focused (the off row is skipped)"
        );
        menu_key(window, "enter");
        assert!(ran.get(), "{key}: the next Enter ran Markers");
        assert!(
            UiSelector::label("Markers").find(&tree(window)).is_none(),
            "{key}: the menu closed after running it"
        );
    }
}

/// A pointer open highlights nothing, as Radix: the panel holds the focus.
#[gpui::test]
fn a_menu_opened_with_the_pointer_highlights_nothing(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (ran, window) = open_keyboard_menu(cx);
    let snapshot = tree(window);
    let trigger = UiSelector::label("Session actions")
        .find(&snapshot)
        .unwrap();
    let bounds = trigger.bounds.unwrap();
    window.simulate_click(
        point(
            px((bounds.x + bounds.width / 2.0) as f32),
            px((bounds.y + bounds.height / 2.0) as f32),
        ),
        Modifiers::default(),
    );
    let focused = focused_node(window);
    assert_ne!(
        focused.as_ref().map(|(role, _)| role.as_str()),
        Some("MenuItem"),
        "no row is focused after a pointer open: {focused:?}"
    );
    assert!(
        UiSelector::label("Markers").find(&tree(window)).is_some(),
        "the menu is open"
    );
    assert!(!ran.get());
}

/// A checkbox menu as Stream Manager's Filters builds it: the menu stays open
/// when a row toggles. `changes` counts the row's runs.
struct CheckMenu {
    checked: Rc<Cell<bool>>,
    changes: Rc<Cell<u32>>,
}

impl Render for CheckMenu {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (checked, changes) = (self.checked.clone(), self.changes.clone());
        div().size_full().child(
            videorc_kit::dropdown_menu::DropdownMenu::new("filters-keyboard")
                .trigger(Button::new("filters").label("Filters"))
                .menu(move |_, _| {
                    let (set, changes) = (checked.clone(), changes.clone());
                    videorc_kit::dropdown_menu::Menu::new().checkbox(
                        "Chat",
                        checked.get(),
                        move |value, window, _| {
                            set.set(value);
                            changes.set(changes.get() + 1);
                            // The open menu rebuilds with the new value, as
                            // the app's own state change redraws it.
                            window.refresh();
                        },
                    )
                }),
        )
    }
}

fn check_menu(cx: &mut TestAppContext) -> (Rc<Cell<bool>>, Rc<Cell<u32>>, &mut VisualTestContext) {
    let (checked, changes) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
    let (_, window) = cx.add_window_view({
        let (checked, changes) = (checked.clone(), changes.clone());
        move |_, _| CheckMenu { checked, changes }
    });
    window.update(|window, _| window.activate_a11y_in_process());
    window.run_until_parked();
    let trigger = UiSelector::label("Filters");
    for _ in 0..6 {
        if trigger.find(&tree(window)).is_some_and(|node| node.focused) {
            break;
        }
        window.update(|window, cx| window.focus_next(cx));
    }
    assert!(trigger.find(&tree(window)).unwrap().focused);
    (checked, changes, window)
}

/// One Enter or Space on a checkbox row toggles it once (#2946 review): the
/// panel ran the row on key down, and GPUI's keyboard click on the focused row
/// ran it again on key up, so a row in a menu that stays open flipped back.
#[gpui::test]
fn one_key_on_a_checkbox_row_opened_from_the_keyboard_toggles_it_once(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    for key in ["enter", "space"] {
        let (checked, changes, window) = check_menu(cx);
        menu_key(window, "enter");
        assert_eq!(
            focused_node(window),
            Some(("MenuItemCheckBox".to_string(), "Chat".to_string()))
        );
        menu_key(window, key);
        assert_eq!(changes.get(), 1, "{key} ran the row once");
        assert!(checked.get(), "{key} checked Chat");
        assert!(
            UiSelector::label("Chat").find(&tree(window)).is_some(),
            "the menu stays open"
        );
        menu_key(window, key);
        assert_eq!(changes.get(), 2, "a second {key} ran it once more");
        assert!(!checked.get(), "a second {key} unchecked Chat");
    }
}

/// The same after a pointer open, then Down to the row and Enter (the arrow
/// path, which had the double run on main before the keyboard open existed).
#[gpui::test]
fn down_then_enter_on_a_checkbox_row_toggles_it_once(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (checked, changes, window) = check_menu(cx);
    let snapshot = tree(window);
    let bounds = UiSelector::label("Filters")
        .find(&snapshot)
        .unwrap()
        .bounds
        .unwrap();
    window.simulate_click(
        point(
            px((bounds.x + bounds.width / 2.0) as f32),
            px((bounds.y + bounds.height / 2.0) as f32),
        ),
        Modifiers::default(),
    );
    menu_key(window, "down");
    menu_key(window, "enter");
    assert_eq!(changes.get(), 1, "Down then Enter ran the row once");
    assert!(checked.get());
}

/// #2542's patterns, built as the pages build them: a segmented choice
/// (Settings' Theme), page tabs (Destinations), tabs (Library's Local and
/// Cloud), a device select (Sources), a number stepper (Output's Width), a
/// chevron row (Studio, Settings → Elsewhere) and an icon-and-words button
/// (Import image…).
struct UnnamedOnWindows {
    width: Entity<InputState>,
}

impl Render for UnnamedOnWindows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use videorc_kit::{
            icon::IconName,
            input::Input,
            navigable_row::NavigableRow,
            page_tabs::PageTabs,
            segmented_control::{Segment, SegmentedControl},
            select::Select,
            tabs::Tabs,
        };
        div()
            .child(
                SegmentedControl::new("theme")
                    .accessibility_label("Theme")
                    .option(Segment::new("light", "Light"))
                    .option(Segment::new("dark", "Dark"))
                    .option(Segment::new("system", "System"))
                    .value(Some("dark")),
            )
            .child(
                PageTabs::new("destinations-tabs", "Destinations")
                    .tab("Platforms")
                    .tab("Schedule")
                    .selected(0),
            )
            .child(
                Tabs::new("library-tabs")
                    .tab("Local")
                    .tab("Cloud")
                    .selected(0),
            )
            .child(
                Select::new("camera")
                    .accessibility_label("Camera")
                    .option("cam-1", "FaceTime HD Camera")
                    .value(Some("cam-1".into())),
            )
            .child(
                Input::new("output-field-width", &self.width)
                    .accessibility_label("Width")
                    .stepper(1.0),
            )
            .child(
                NavigableRow::new("studio-livestream", "Livestream", "Off")
                    .on_navigate(|_, _, _| {}),
            )
            .child(
                Button::new("import-image")
                    .icon(IconName::UploadSimple)
                    .label("Import image…"),
            )
    }
}

/// Every control a screen reader can land on has a name in the app's
/// AccessKit tree, which is what Windows UI Automation's `Name` reads
/// (`accesskit_windows`: the node's label, else its `labelled_by` nodes').
/// #2542 found these patterns unnamed under Narrator on 2026-11-28; on
/// `main` `230c3d7b8` all of them are named but the number stepper's buttons.
#[gpui::test]
fn the_controls_2542_found_unnamed_have_names(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (_, window) = cx.add_window_view(|window, cx| UnnamedOnWindows {
        width: cx.new(|cx| InputState::new(window, cx)),
    });
    window.update(|window, _| window.activate_a11y_in_process());
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    let dump: serde_json::Value = serde_json::from_str(&dump).unwrap();
    let nodes = dump["nodes"].as_object().unwrap();
    let interactive = [
        "Button",
        "Tab",
        "RadioButton",
        "ComboBox",
        "TextInput",
        "SpinButton",
        "ListItem",
        "MenuItem",
        "Link",
        "CheckBox",
        "Switch",
        "Slider",
    ];
    let labels_of = |ids: &serde_json::Value| -> bool {
        ids.as_array().is_some_and(|ids| {
            ids.iter().any(|id| {
                id.as_str()
                    .and_then(|id| nodes.get(id))
                    .is_some_and(|node| {
                        node["aria"]["label"]
                            .as_str()
                            .is_some_and(|l| !l.is_empty())
                    })
            })
        })
    };
    let mut unnamed = Vec::new();
    let mut named = Vec::new();
    for node in nodes.values() {
        let aria = &node["aria"];
        let Some(role) = aria["role"].as_str() else {
            continue;
        };
        if !interactive.contains(&role) {
            continue;
        }
        let label = aria["label"].as_str().unwrap_or_default();
        if label.is_empty() && !labels_of(&aria["labelled_by"]) {
            unnamed.push(format!(
                "{role} {}",
                node["element_id"].as_str().unwrap_or("(no element id)")
            ));
        } else {
            named.push(format!("{role} {label}"));
        }
    }
    named.sort();
    unnamed.sort();
    assert_eq!(
        named,
        [
            "Button Import image…",
            "Button Livestream, Off",
            "ComboBox Camera",
            "RadioButton Dark",
            "RadioButton Light",
            "RadioButton System",
            "Tab Cloud",
            "Tab Local",
            "Tab Platforms",
            "Tab Schedule",
            "TextInput Width",
        ]
    );
    // Still unnamed on 2026-12-09: the number field's spin buttons. They come
    // from the synced kit (`videorc-kit/src/input.rs`, `stepper_btn`), so the
    // fix is videorc-ui's `input` item, then `pnpm ui:sync`. Electron's
    // native number field keeps its spin buttons out of the tree. When the
    // sync names them or takes them out, this fails: empty this list.
    assert_eq!(
        unnamed,
        [
            r#"Button Name("output-field-width/step-down")"#,
            r#"Button Name("output-field-width/step-up")"#,
        ],
        "the stepper's buttons changed: if they are named or gone now, empty this list"
    );
}

/// The sidebar's theme button as the shell builds it: its tooltip says what
/// a press does, so a press changes the words.
struct ThemeToggle {
    dark: bool,
}

impl ThemeToggle {
    fn flip(&mut self, cx: &mut Context<Self>) {
        self.dark = !self.dark;
        cx.notify();
    }
}

impl Render for ThemeToggle {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = if self.dark {
            "Switch to light theme"
        } else {
            "Switch to dark theme"
        };
        div().size_full().child(
            Button::new("theme-toggle")
                .size(ButtonSize::Icon)
                .accessibility_label("Toggle color theme")
                .tooltip(words)
                .child("T")
                .on_click(cx.listener(|this, _, _, cx| this.flip(cx))),
        )
    }
}

/// 2026-12-14: after a press on the theme button its tooltip still said
/// "Switch to light theme" while the pointer stayed on it. GPUI keeps the
/// tooltip it built (or is about to build, from a pointer that came in
/// before the press) until the pointer leaves; the tooltip now reads the
/// button's words as they are.
#[gpui::test]
fn a_tooltip_says_what_the_next_press_does(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let (view, window) = cx.add_window_view(|_, _| ThemeToggle { dark: true });
    window.update(|window, _| window.activate_a11y_in_process());
    let snapshot = tree(window);
    let bounds = UiSelector::label("Toggle color theme")
        .find(&snapshot)
        .and_then(|node| node.bounds)
        .expect("the theme button has bounds");
    let center = point(
        px((bounds.x + bounds.width / 2.0) as f32),
        px((bounds.y + bounds.height / 2.0) as f32),
    );
    let says = |window: &mut VisualTestContext, words: &str| {
        UiSelector::label(words).find(&tree(window)).is_some()
    };

    // The pointer comes in and presses before the hover delay is up: the
    // tooltip that then shows names the press after this one.
    window.simulate_mouse_move(center, None, Modifiers::none());
    window.simulate_click(center, Modifiers::none());
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(2));
    window.run_until_parked();
    assert!(says(window, "Switch to dark theme"), "the tooltip shows");
    assert!(!says(window, "Switch to light theme"), "not the old words");

    // A tooltip on screen follows a change with the pointer still (the D
    // key flips the theme too).
    view.update(window, |this, cx| this.flip(cx));
    assert!(says(window, "Switch to light theme"));
    assert!(!says(window, "Switch to dark theme"));

    // Neon on #3084: nothing a shown tooltip makes outlives it. Show and
    // hide it again and again: each view goes when it hides. (The last
    // drawn frame still lists the tooltip it showed, so hiding takes the
    // frame that clears it and the next one.)
    let away = point(px(400.0), px(400.0));
    let hide = |window: &mut VisualTestContext| {
        window.simulate_mouse_move(away, None, Modifiers::none());
        window.run_until_parked();
        for _ in 0..2 {
            view.update(window, |_, cx| cx.notify());
            window.run_until_parked();
        }
    };
    hide(window);
    assert_eq!(
        videorc_kit::tooltip::live_views(),
        0,
        "hidden: no view left"
    );
    for round in 0..5 {
        window.simulate_mouse_move(center, None, Modifiers::none());
        window
            .executor()
            .advance_clock(std::time::Duration::from_secs(2));
        window.run_until_parked();
        assert!(says(window, "Switch to light theme"), "round {round} shows");
        assert_eq!(videorc_kit::tooltip::live_views(), 1, "round {round}");
        hide(window);
        assert_eq!(videorc_kit::tooltip::live_views(), 0, "round {round} hid");
    }
}
