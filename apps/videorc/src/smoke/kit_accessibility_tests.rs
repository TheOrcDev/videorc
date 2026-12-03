use std::{cell::Cell, rc::Rc};

use gpui::{
    AppContext, Context, Entity, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Render,
    Subscription, TestAppContext, VisualTestContext, Window, WindowAppearance, div, prelude::*,
};
use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};
use videorc_kit::{
    command::{CommandInput, InputState},
    field::Field,
    kbd::Kbd,
    power_slider::{PowerSlider, PowerSliderMark},
    settings_row::SettingsRow,
    slider::SliderState,
    status_dot::StatusDot,
    theme::{AppearanceOverride, current},
    toast::{ToastData, ToastKind, toast_card},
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

struct RetryToast {
    data: ToastData,
    _tab_from_unfocused: Subscription,
}

impl Render for RetryToast {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().tab_root(cx).child(toast_card(
            current(window, cx).theme(),
            "retry-toast".into(),
            &self.data,
            None,
            None,
        ))
    }
}

#[gpui::test]
fn retry_toast_is_reachable_by_tab_and_activated_by_enter(cx: &mut TestAppContext) {
    cx.update(|cx| {
        videorc_kit::init(cx);
        tab_focus::init(cx);
    });
    for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
        cx.update(|cx| cx.set_global(AppearanceOverride(Some(appearance))));
        let retried = Rc::new(Cell::new(false));
        let (_, window) = cx.add_window_view(|window, cx| RetryToast {
            data: ToastData::new(ToastKind::Error, "Could not connect").action("Retry", {
                let retried = retried.clone();
                move |_, _| retried.set(true)
            }),
            _tab_from_unfocused: tab_focus::install(window, cx),
        });
        window.update(|window, _| window.activate_a11y_in_process());
        let selector = UiSelector::label("Retry");
        let before = tree(window);
        let retry = selector.find(&before).unwrap();
        assert_eq!(retry.role, "button");
        assert!(retry.actions.iter().any(|action| action == "focus"));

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
        assert!(retried.get(), "{appearance:?}");
    }
}
