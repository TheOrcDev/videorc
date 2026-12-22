//! Hide screen on the Show stage (`StageScreenPrivacy`, plan 254 D4): the
//! same backend state as the scene's Screen field, which steps aside with
//! the Scenes while the room is open — a mirror, never a second state. It
//! sits in the Screens header beside Stop sharing: a 24 px outline button
//! with EyeSlash, its key beside it while shown (else in its tooltip, never
//! both), its reason on hover while refused. No toast: the chip says it.

use gpui::{AnyElement, Context, div, prelude::*, px};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use videorc_app_core::BackendEvent;
use videorc_app_core::studio::Connection;
use videorc_app_core::studio::scene_on_stream::{
    SCREEN_PRIVACY_CHANGED_EVENT, SCREEN_PRIVACY_GET_METHOD, ScreenPrivacyView,
    screen_privacy_outcome, screen_privacy_view,
};
use videorc_app_core::studio::screen_privacy_press::ScreenPrivacyPress;
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::theme::hsla;
use videorc_kit::tokens::Theme;
use videorc_kit::tooltip::{tooltip, tooltip_with_accelerator};
use videorc_protocol::ScreenPrivacy;

use super::ShowStage;

impl ShowStage {
    /// The state, read now and on every connection, heard on every change
    /// (`useScreenPrivacy`).
    pub(super) fn watch_privacy(&mut self, cx: &mut Context<Self>) {
        let mut events = self.studio.backend().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => Some(event),
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                // Only what the match below reads hops to the UI thread.
                if let Some(event) = &event
                    && !crate::app::backend_events::wants(event, &[SCREEN_PRIVACY_CHANGED_EVENT])
                {
                    continue;
                }
                let alive = this.update(cx, |stage, cx| match event {
                    None
                    | Some(BackendEvent::Ready(_))
                    | Some(BackendEvent::EventsLagged(_))
                    | Some(BackendEvent::ClientLagged { .. }) => stage.read_privacy(cx),
                    Some(BackendEvent::Untyped { event, payload })
                        if event == SCREEN_PRIVACY_CHANGED_EVENT =>
                    {
                        if let Ok(privacy) = serde_json::from_value::<ScreenPrivacy>(payload) {
                            stage.privacy_changed(privacy, cx);
                        }
                        stage.read_privacy(cx);
                    }
                    Some(_) => {}
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        self.read_privacy(cx);
    }

    /// `screen.privacy.get`; a change heard meanwhile wins over the answer.
    fn read_privacy(&mut self, cx: &mut Context<Self>) {
        self.privacy_revision += 1;
        let expected = self.privacy_revision;
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            studio
                .backend()
                .request(SCREEN_PRIVACY_GET_METHOD, Value::Null)
                .await
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(value)) = job.await else {
                return;
            };
            let Ok(privacy) = serde_json::from_value::<ScreenPrivacy>(value) else {
                return;
            };
            this.update(cx, |stage, cx| {
                if stage.privacy_revision == expected {
                    stage.privacy = privacy;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn privacy_changed(&mut self, privacy: ScreenPrivacy, cx: &mut Context<Self>) {
        self.privacy_revision += 1;
        self.privacy = privacy;
        cx.notify();
    }

    pub(super) fn privacy_view(&self) -> ScreenPrivacyView {
        let snapshot = self.studio.snapshot();
        let shortcuts = snapshot.settings.studio.global_shortcuts();
        screen_privacy_view(
            &self.privacy,
            None,
            &shortcuts,
            matches!(snapshot.connection, Connection::Connected { .. }),
        )
    }

    fn toggle_privacy(&mut self, cx: &mut Context<Self>) {
        let view = self.privacy_view();
        if view.disabled_reason.is_some() {
            return;
        }
        let hidden = view.hidden;
        let press = ScreenPrivacyPress::hidden(!hidden);
        let studio = self.studio.clone();
        let turn = studio.screen_privacy_turn();
        let job = self
            .runtime
            .spawn(async move { studio.press_screen_privacy(turn, press).await });
        cx.spawn(async move |this, cx| {
            let Ok(answer) = job.await else {
                return;
            };
            this.update(cx, |stage, cx| {
                let outcome = screen_privacy_outcome(!hidden, answer);
                if let Some(notice) = outcome.notice {
                    stage.studio.post_press_answers(vec![notice]);
                }
                if let Some(privacy) = outcome.privacy {
                    stage.privacy_changed(privacy, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `ScreenHiddenChip`: a warn badge with EyeSlash while the hide holds.
    pub(super) fn privacy_chip(view: &ScreenPrivacyView, t: &Theme) -> Option<AnyElement> {
        view.chip.clone().map(|chip| {
            let accessible = match &view.chip_detail {
                Some(detail) => format!("{chip}. {detail}"),
                None => chip.clone(),
            };
            div()
                .id("show-stage-screen-hidden")
                .role(gpui::Role::Status)
                .aria_label(accessible)
                .child(Badge::new(chip).variant(BadgeVariant::Warning).icon(icon(
                    IconName::EyeSlash,
                    14.,
                    hsla(t.warning),
                )))
                .when_some(view.chip_detail.clone(), |chip, detail| {
                    chip.tooltip(tooltip(detail))
                })
                .into_any_element()
        })
    }

    /// The key (while shown) and the Hide screen / Show screen button.
    pub(super) fn privacy_control(
        &self,
        view: &ScreenPrivacyView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        privacy_control(view, move |_, _, cx| {
            entity.update(cx, |stage, cx| stage.toggle_privacy(cx))
        })
    }
}

/// The key beside the button while there is room for it (hidden, the chip
/// takes the room), and the Hide screen / Show screen button. The key shows
/// beside it or in its tooltip, never both: GPUI opens a tooltip at the
/// pointer, and near the window's right edge it opens to the pointer's left,
/// over the keycaps that already said it (the keycap sweep after the Scene
/// section's Hide screen, 2026-12-20). With the key beside it the button has
/// no tooltip: its words are on it; refused, its reason still shows.
fn privacy_control(
    view: &ScreenPrivacyView,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let button = Button::new("show-stage-screen-privacy")
        .icon(IconName::EyeSlash)
        .label(view.action_label)
        .variant(ButtonVariant::Outline)
        .size(ButtonSize::Xs)
        .disabled(view.disabled_reason.is_some())
        .on_click(on_click);
    let keys_beside = view.accelerator.clone().filter(|_| !view.hidden);
    let button: AnyElement = match (
        view.disabled_reason.clone(),
        keys_beside.is_some(),
        view.accelerator.clone(),
    ) {
        (Some(reason), ..) => div()
            .id("show-stage-screen-privacy-reason")
            .child(button)
            .tooltip(tooltip(reason))
            .into_any_element(),
        // The words on the button and the keys beside it say it all.
        (None, true, _) => button.into_any_element(),
        (None, false, Some(accelerator)) => div()
            .id("show-stage-screen-privacy-tip")
            .child(button)
            .tooltip(tooltip_with_accelerator(view.action_label, accelerator))
            .into_any_element(),
        (None, false, None) => button.tooltip(view.action_label).into_any_element(),
    };
    let keys = keys_beside.map(|accelerator| {
        div()
            .flex_none()
            .debug_selector(|| "show-stage-screen-privacy-keys".into())
            .child(ShortcutKeys::accelerator(accelerator).id("show-stage-screen-privacy-keys"))
    });
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .children(keys)
        .child(button)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::privacy_control;
    use gpui::{
        Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window, div,
        point, prelude::*, px,
    };
    use videorc_app_core::smoke::{
        gpui_tree::parse_gpui_tree,
        ui_tree::{UiNode, UiSelector},
    };
    use videorc_app_core::studio::scene_on_stream::ScreenPrivacyView;

    fn view(hidden: bool) -> ScreenPrivacyView {
        ScreenPrivacyView {
            hidden,
            action_label: if hidden { "Show screen" } else { "Hide screen" },
            chip: None,
            chip_detail: None,
            accelerator: Some("Control+Alt+H".to_string()),
            disabled_reason: None,
        }
    }

    /// The control at the right edge of its window, as in the Screens
    /// header: a tooltip there opens to the pointer's left.
    struct Header {
        view: ScreenPrivacyView,
    }

    impl Render for Header {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .justify_end()
                .items_start()
                .pt(px(8.))
                .pr(px(4.))
                .child(privacy_control(&self.view, |_, _, _| {}))
        }
    }

    fn header(cx: &mut TestAppContext, view: ScreenPrivacyView) -> &mut VisualTestContext {
        cx.update(videorc_kit::init);
        let (_, window) = cx.add_window_view(|_, _| Header { view });
        window.update(|window, _| window.activate_a11y_in_process());
        window
    }

    fn tree(window: &mut VisualTestContext) -> UiNode {
        window.run_until_parked();
        window.update(|window, _| parse_gpui_tree(&window.debug_a11y_tree_json().unwrap()).unwrap())
    }

    fn bounds(node: &UiNode) -> (f64, f64, f64, f64) {
        let b = node.bounds.as_ref().expect("laid out");
        (b.x, b.y, b.x + b.width, b.y + b.height)
    }

    fn overlaps(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
        a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
    }

    /// An element's bounds by its debug selector, as `bounds` gives them.
    fn debug_bounds(
        window: &mut VisualTestContext,
        selector: &'static str,
    ) -> Option<(f64, f64, f64, f64)> {
        window.debug_bounds(selector).map(|b| {
            (
                f64::from(f32::from(b.left())),
                f64::from(f32::from(b.top())),
                f64::from(f32::from(b.right())),
                f64::from(f32::from(b.bottom())),
            )
        })
    }

    fn button(label: &str) -> UiSelector {
        UiSelector {
            role: Some("button".to_string()),
            label: Some(label.to_string()),
            ..UiSelector::default()
        }
    }

    fn hover(window: &mut VisualTestContext, at: (f64, f64)) {
        window.simulate_mouse_move(
            point(px(at.0 as f32), px(at.1 as f32)),
            None,
            Modifiers::none(),
        );
        window
            .executor()
            .advance_clock(std::time::Duration::from_secs(2));
        window.run_until_parked();
    }

    fn tooltips(root: &UiNode) -> Vec<&UiNode> {
        UiSelector {
            role: Some("tooltip".to_string()),
            ..UiSelector::default()
        }
        .find_all(root)
    }

    fn center(b: (f64, f64, f64, f64)) -> (f64, f64) {
        ((b.0 + b.2) / 2., (b.1 + b.3) / 2.)
    }

    /// The key beside the button and the button side by side, and hovering
    /// either opens nothing over the keycaps.
    #[gpui::test]
    fn the_key_beside_hide_screen_is_never_covered_by_its_hint(cx: &mut TestAppContext) {
        let window = header(cx, view(false));
        let root = tree(window);
        let keys = debug_bounds(window, "show-stage-screen-privacy-keys")
            .expect("the key beside the button");
        let hide = button("Hide screen")
            .find(&root)
            .map(bounds)
            .expect("the button");
        assert!(
            keys.2 <= hide.0 && !overlaps(keys, hide),
            "the key {keys:?} sits before the button {hide:?}"
        );
        for at in [center(hide), center(keys)] {
            hover(window, at);
            let root = tree(window);
            let covering: Vec<_> = tooltips(&root)
                .into_iter()
                .filter(|tip| tip.bounds.is_some() && overlaps(bounds(tip), keys))
                .map(|tip| tip.label.clone())
                .collect();
            assert!(
                covering.is_empty(),
                "nothing opens over the keycaps when hovering {at:?}: {covering:?}"
            );
        }
    }

    /// Hidden, the chip takes the room: no key beside the button, and its
    /// tooltip carries the words and the key.
    #[gpui::test]
    fn hidden_the_key_moves_into_the_tooltip(cx: &mut TestAppContext) {
        let window = header(cx, view(true));
        let root = tree(window);
        assert!(debug_bounds(window, "show-stage-screen-privacy-keys").is_none());
        let show = button("Show screen")
            .find(&root)
            .map(bounds)
            .expect("the button");
        hover(window, center(show));
        let root = tree(window);
        assert_eq!(
            tooltips(&root)
                .iter()
                .map(|tip| tip.label.as_str())
                .collect::<Vec<_>>(),
            ["Show screen"]
        );
    }
}
