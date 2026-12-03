use std::{cell::Cell, rc::Rc};

use gpui::{
    AppContext, Context, Entity, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers,
    Render, Subscription, TestAppContext, VisualTestContext, Window, WindowAppearance, div, point,
    prelude::*, px,
};
use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};
use videorc_kit::{
    button::Button,
    command::{CommandInput, InputState},
    field::Field,
    kbd::{Kbd, kbd_group},
    power_slider::{PowerSlider, PowerSliderMark},
    settings_row::SettingsRow,
    slider::SliderState,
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
