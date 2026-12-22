use gpui::{
    AnyElement, Context, Div, Role, SharedString, Window, div, linear_color_stop, linear_gradient,
    prelude::*, px,
};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::error::RecvError;
use videorc_app_core::BackendEvent;
use videorc_app_core::desktop::accelerator::{accelerator_display_keys, accelerator_label};
use videorc_app_core::desktop::permissions::SystemPermissionPane;
use videorc_app_core::scenes::thumb::{
    ThumbPart, ThumbSize, row_frame, thumb_areas, thumb_is_vertical,
};
use videorc_app_core::studio::live_sources::copy as live_copy;
use videorc_app_core::studio::scene_on_stream::{
    FramingView, SCREEN_PRIVACY_CHANGED_EVENT, SCREEN_PRIVACY_GET_METHOD, ScreenPrivacyView, copy,
    screen_privacy_outcome, vertical_framing_line, vertical_stream_pick,
};
use videorc_app_core::studio::screen_privacy_press::ScreenPrivacyPress;
use videorc_app_core::studio::sources_page::GrantAction;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::{static_text, static_text_with_id};
use videorc_kit::section_label::SectionLabel;
use videorc_kit::select::{Select, SelectOption};
use videorc_kit::theme::{TypeScale, faded_over, hsla, with_alpha};
use videorc_kit::tokens::{Theme, text};
use videorc_kit::tooltip::{tooltip, tooltip_with_accelerator};
use videorc_kit::{
    Alert, AlertVariant, Badge, BadgeVariant, Button, ButtonVariant, Kbd, Segment,
    SegmentedControl, kbd_group,
};
use videorc_protocol::ScreenPrivacy;

use super::{ScenesSection, corner_px};
use crate::app::hotkeys::node_platform;

/// The Layout select's width (`w-48`).
const LAYOUT_SELECT_PX: f32 = 192.;
/// From this width the fields' Hide screen carries its key
/// (`@lg/scene-fields`, 32 rem).
const KEY_IN_BUTTON_PX: f32 = 512.;
const FILL: &str = "fill";
const FIT: &str = "fit";

/// Where a layout's icon-size diagram stands (`LayoutChoice`'s `inTrigger`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThumbPlace {
    /// Beside the select's trigger (`w-7`; a 9:16 one `h-5`).
    Trigger,
    /// In a list row (`w-9`; a 9:16 one `w-3/5` of it, upright).
    List,
}

impl ThumbPlace {
    /// The diagram's well width.
    fn well(self) -> f32 {
        match self {
            ThumbPlace::Trigger => 28.,
            ThumbPlace::List => 36.,
        }
    }

    /// The frame's height for `row_frame`: a 16:9 one fills the well's
    /// width; a 9:16 one is 20 px tall by the trigger, `w-3/5` of the well
    /// wide in a list.
    fn frame_height(self, vertical: bool) -> f32 {
        match (self, vertical) {
            (ThumbPlace::Trigger, true) => 20.,
            (ThumbPlace::List, true) => self.well() * 3. / 5. * 16. / 9.,
            (_, false) => self.well() * 9. / 16.,
        }
    }
}

/// A layout's icon-size diagram (`LayoutChoice`, `compact`), never a
/// picture: by the trigger a 16:9 one 28 px wide and a 9:16 one 20 px tall,
/// in a list a 16:9 one 36 px wide and a 9:16 one about 22 px wide.
fn compact_thumb(preset: &str, fit: bool, place: ThumbPlace, t: &Theme) -> AnyElement {
    let vertical = thumb_is_vertical(preset);
    let frame = row_frame(vertical, place.frame_height(vertical));
    let areas = thumb_areas(
        preset,
        fit,
        ThumbSize::Compact,
        frame.width - 2.,
        frame.height - 2.,
    );
    // The stronger fills at icon size: screen foreground/25, the camera's
    // plate foreground/55 over the solid.
    let screen = hsla(with_alpha(t.foreground, 0.25));
    let camera = hsla(faded_over(t.foreground, t.glass_solid, 0.55));
    div()
        .flex_none()
        .w(px(place.well()))
        .flex()
        .justify_center()
        .child(
            div()
                .relative()
                .w(px(frame.width))
                .h(px(frame.height))
                .overflow_hidden()
                .rounded(px(corner_px(frame.corner)))
                .border_1()
                .border_color(hsla(with_alpha(t.foreground, 0.25)))
                .bg(linear_gradient(
                    135.,
                    linear_color_stop(hsla(with_alpha(t.muted, 0.4)), 0.),
                    linear_color_stop(hsla(with_alpha(t.muted, 0.7)), 1.),
                ))
                .children(areas.into_iter().map(|area| {
                    div()
                        .absolute()
                        .left(px(area.left))
                        .top(px(area.top))
                        .w(px(area.width))
                        .h(px(area.height))
                        .rounded(px(corner_px(area.corner)))
                        .bg(match area.part {
                            ThumbPart::Screen => screen,
                            ThumbPart::Camera => camera,
                        })
                })),
        )
        .into_any_element()
}

/// The Hide screen key as a screen reader says it: the one way a shortcut
/// reads ("Ctrl+Alt+H"; "⌃⌥H" on macOS), not its keycaps run together
/// ("CtrlAltH").
/// Where Hide screen's key shows (P330–P332).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HideScreenKey {
    /// Inside the button, beside its words, while the row has room. The
    /// button then has no key tooltip: GPUI opens a tooltip at the pointer,
    /// so over the button it covered the button's own keycaps (bug hunt
    /// smoke, 2026-12-20).
    InButton,
    /// In the tooltip, for a row too narrow to carry it.
    InTooltip,
    /// No key bound: the tooltip names the action.
    Unbound,
}

fn hide_screen_key(width: f32, bound: bool) -> HideScreenKey {
    match (bound, width >= KEY_IN_BUTTON_PX) {
        (false, _) => HideScreenKey::Unbound,
        (true, true) => HideScreenKey::InButton,
        (true, false) => HideScreenKey::InTooltip,
    }
}

/// Hide screen / Show screen (P320, P330–P332): its key beside its words
/// while the row has room, else in its tooltip, never both; its reason on
/// hover while it can't run.
fn hide_screen_control(
    privacy: &ScreenPrivacyView,
    width: f32,
    platform: Option<&str>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let key = hide_screen_key(width, privacy.accelerator.is_some());
    let mut hide = Button::new("scene-hide-screen")
        .variant(ButtonVariant::Outline)
        .label(privacy.action_label)
        .disabled(privacy.disabled_reason.is_some())
        .on_click(on_click);
    let spoken_keys = privacy
        .accelerator
        .as_deref()
        .map(|accelerator| spoken_shortcut(accelerator, platform));
    if let Some(reason) = privacy.disabled_reason.clone() {
        hide = hide.accessibility_description(reason);
    } else if let Some(spoken) = &spoken_keys {
        hide = hide.accessibility_description(format!("Shortcut: {spoken}"));
    }
    if key == HideScreenKey::InButton
        && let Some(keys) = privacy
            .accelerator
            .as_deref()
            .map(|accelerator| accelerator_display_keys(Some(accelerator), platform))
    {
        hide = hide.child(
            div()
                .id("scene-hide-screen-shortcut")
                .role(Role::Label)
                .aria_label(spoken_keys.unwrap_or_default())
                .ml(px(4.))
                .child(kbd_group(keys.into_iter().map(Kbd::new))),
        );
    }
    match (
        privacy.disabled_reason.clone(),
        key,
        privacy.accelerator.clone(),
    ) {
        (Some(reason), ..) => div()
            .id("scene-hide-screen-reason")
            .role(Role::Group)
            .aria_label(reason.clone())
            .child(hide)
            .tooltip(tooltip(reason))
            .into_any_element(),
        // Its words and keys are on the button: a tooltip would only say
        // them again, on top of them.
        (None, HideScreenKey::InButton, _) => hide.into_any_element(),
        // Keyed by the label: a tooltip already showing under the pointer is
        // not rebuilt, so after the press it kept saying "Hide screen" while
        // the button read "Show screen".
        (None, HideScreenKey::InTooltip, Some(accelerator)) => div()
            .id(SharedString::from(format!(
                "scene-hide-screen-tip-{}",
                privacy.action_label
            )))
            .child(hide)
            .tooltip(tooltip_with_accelerator(privacy.action_label, accelerator))
            .into_any_element(),
        (None, ..) => hide.tooltip(privacy.action_label).into_any_element(),
    }
}

fn spoken_shortcut(accelerator: &str, platform: Option<&str>) -> String {
    accelerator_label(Some(accelerator), platform)
}

/// A layout in the select's list (`LayoutChoice`, P325, P328): its
/// icon-size diagram, then its name, truncated. The label stays the
/// trigger's words.
fn layout_choice(preset: &str, label: SharedString, fit: bool, t: &Theme) -> AnyElement {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(8.))
        .child(compact_thumb(preset, fit, ThumbPlace::List, t))
        .child(div().min_w_0().truncate().child(label))
        .into_any_element()
}

/// One field (`SceneField`): its name, a status chip, its value and note on
/// the left, its control on the right.
fn field(
    id: &'static str,
    label: &'static str,
    status: Option<AnyElement>,
    description: impl Into<SharedString>,
    note: Option<String>,
    control: AnyElement,
    t: &Theme,
) -> Div {
    let muted = hsla(t.muted_foreground);
    div().flex().flex_col().gap(px(8.)).child(
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .type_scale(text::LABEL)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(hsla(t.foreground))
                                    .child(static_text_with_id(
                                        SharedString::from(format!("{id}-label")),
                                        label,
                                    )),
                            )
                            .children(status),
                    )
                    .child(
                        div()
                            .type_scale(text::META)
                            .text_color(muted)
                            .line_clamp(2)
                            .child(static_text_with_id(
                                SharedString::from(format!("{id}-description")),
                                description,
                            )),
                    )
                    .children(note.map(|note| {
                        div()
                            .type_scale(text::META)
                            .text_color(muted)
                            .child(static_text_with_id(
                                SharedString::from(format!("{id}-note")),
                                note,
                            ))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(control),
            ),
    )
}

/// A quiet line under a field (`text-xs text-muted-foreground`).
fn quiet_line(words: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .type_scale(text::META)
        .text_color(hsla(t.muted_foreground))
        .child(static_text(words))
}

/// Fill or Fit (`ScreenFramingControl`): its name and line, the two
/// segments; a reason disables it.
fn framing_row(
    id: &'static str,
    view: FramingView,
    reason: Option<&'static str>,
    on_change: impl Fn(bool, &mut gpui::App) + 'static,
    t: &Theme,
) -> AnyElement {
    let mut control = SegmentedControl::new(id)
        .accessibility_label(copy::SCREEN_FRAMING)
        .option(Segment::new(FILL, copy::FILL))
        .option(Segment::new(FIT, copy::FIT))
        .value(Some(if view.fit { FIT } else { FILL }))
        .on_change(move |value, _, cx| on_change(value.as_ref() == FIT, cx));
    if let Some(reason) = reason {
        control = control.disabled(true).disabled_reason(reason);
    }
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(
                    div()
                        .type_scale(text::LABEL)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(hsla(t.foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("{id}-label")),
                            copy::FRAMING,
                        )),
                )
                .child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("{id}-line")),
                            view.line,
                        )),
                ),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

impl ScenesSection {
    /// Hide screen's state: read now and on every connection, heard on
    /// every change (`useScreenPrivacy`).
    pub(super) fn watch_privacy(&mut self, cx: &mut Context<Self>) {
        let mut events = self.studio.backend().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => Some(event),
                    // Fell behind: read the state again.
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                // Only what the match below reads hops to the UI thread.
                if let Some(event) = &event
                    && !crate::app::backend_events::wants(event, &[SCREEN_PRIVACY_CHANGED_EVENT])
                {
                    continue;
                }
                let alive = this.update(cx, |section, cx| match event {
                    None
                    | Some(BackendEvent::Ready(_))
                    | Some(BackendEvent::EventsLagged(_))
                    | Some(BackendEvent::ClientLagged { .. }) => section.read_privacy(cx),
                    Some(BackendEvent::Untyped { event, payload })
                        if event == SCREEN_PRIVACY_CHANGED_EVENT =>
                    {
                        if let Ok(privacy) = serde_json::from_value::<ScreenPrivacy>(payload) {
                            section.privacy_changed(privacy, cx);
                        }
                        section.read_privacy(cx);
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
            this.update(cx, |section, cx| {
                if section.privacy_revision == expected {
                    section.privacy = privacy;
                    section.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn privacy_changed(&mut self, privacy: ScreenPrivacy, cx: &mut Context<Self>) {
        self.privacy_revision += 1;
        self.privacy = privacy;
        self.refresh(cx);
    }

    /// Hide screen / Show screen (P320, P330): a refused hide warns, a
    /// failure says what failed, success is silent (the chip says it).
    fn toggle_privacy(&mut self, cx: &mut Context<Self>) {
        let Some(view) = &self.on_stream else {
            return;
        };
        if view.privacy.disabled_reason.is_some() {
            return;
        }
        let hidden = view.privacy.hidden;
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
            this.update(cx, |section, cx| {
                let outcome = screen_privacy_outcome(!hidden, answer);
                if let Some(notice) = outcome.notice {
                    section.studio.post_press_answers(vec![notice]);
                }
                if let Some(privacy) = outcome.privacy {
                    section.privacy_changed(privacy, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The Layout field's pick (`chooseLayout`): D19 first (a layout that
    /// draws a screen, on a scene that shows none, opens Change screen…
    /// with it; Cancel keeps the old one), else the layout goes on.
    fn choose_layout(&mut self, preset: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.on_stream.as_ref() else {
            return;
        };
        if let Some(asked) = view.layout.asks_for_screen(preset) {
            let id = view.id.clone();
            self.open_change_screen(&id, Some(asked.to_string()), window, cx);
            return;
        }
        let Some(preset) = view.layout.pick(preset) else {
            return;
        };
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if !studio.apply_layout_preset(preset).await {
                eprintln!("[videorc-app] Scenes: the layout didn't change");
            }
        });
    }

    /// Fill or Fit (`applyCameraPreset({verticalScreenFraming})` or its
    /// landscape twin).
    fn set_framing(&mut self, vertical: bool, fit: bool) {
        let mut patch = Map::new();
        let key = if vertical {
            "verticalScreenFraming"
        } else {
            "horizontalScreenFraming"
        };
        patch.insert(key.into(), json!(if fit { FIT } else { FILL }));
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if !studio.apply_camera_preset(patch, false).await {
                eprintln!("[videorc-app] Scenes: the framing didn't change");
            }
        });
    }

    /// The Vertical stream's pick, saved into the scene on stream's 9:16
    /// layout (`editVerticalStreamLayout`).
    fn edit_vertical_stream(&mut self, key: &'static str, value: &'static str) {
        let mut patch = Map::new();
        patch.insert(key.into(), json!(value));
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if !studio.edit_vertical_stream_layout(patch).await {
                eprintln!("[videorc-app] Scenes: the vertical stream's layout wasn't saved");
            }
        });
    }

    /// Change screen… for the scene on stream (P322).
    fn change_screen_on_stream(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.on_stream.as_ref() else {
            return;
        };
        if view.change_screen_reason.is_some() {
            return;
        }
        let id = view.id.clone();
        self.open_change_screen(&id, None, window, cx);
    }

    /// The capture line's Check again.
    fn retry_capture_status(&mut self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.retry_source_status().await;
        });
    }

    /// The Screen Recording alert's one action (as the Sources page runs it).
    fn run_screen_alert(&mut self, cx: &mut Context<Self>) {
        let Some(alert) = &self.screen_alert else {
            return;
        };
        let pane = SystemPermissionPane::ScreenRecording;
        match alert.action {
            GrantAction::RequestMediaAccess | GrantAction::Relaunch => {
                let task = if alert.action == GrantAction::Relaunch {
                    self.permissions.relaunch(cx)
                } else {
                    self.permissions.request(cx, pane)
                };
                self.alert_pending = true;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    if let Err(error) = &result {
                        eprintln!("[videorc-app] Scenes: Screen Recording: {error}");
                    }
                    this.update(cx, |section, cx| {
                        section.alert_pending = false;
                        section.refresh(cx);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            GrantAction::OpenSettings => {
                if let Err(error) = self.permissions.open_settings(cx, pane) {
                    eprintln!("[videorc-app] Scenes: Screen Recording: {error}");
                }
            }
        }
    }

    /// The fields (`SceneOnStreamFields`), or none while no scene is on
    /// stream.
    pub(super) fn on_stream_fields(
        &mut self,
        t: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.on_stream.clone()?;

        let entity = cx.entity();
        let muted = hsla(t.muted_foreground);
        let platform = Some(node_platform());

        // P318: the header, a nested section's heading.
        let header = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(
                div()
                    .id("scene-on-stream-name")
                    .role(Role::Heading)
                    .aria_level(3)
                    .aria_label(format!("{} {}", copy::ON_STREAM, view.name))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .min_w_0()
                    .type_scale(text::SECTION)
                    .text_color(hsla(t.foreground))
                    .child(div().flex_none().text_color(muted).child(copy::ON_STREAM))
                    .child(div().min_w_0().truncate().child(view.name.clone())),
            )
            .child(quiet_line(copy::SAVES_HERE, t));

        // P320, P330–P332: Hide screen / Show screen.
        let privacy = &view.privacy;
        let hide = hide_screen_control(privacy, self.width, platform, {
            let entity = entity.clone();
            move |_, _, cx| entity.update(cx, |section, cx| section.toggle_privacy(cx))
        });
        // P322: Change screen… beside Hide screen, off with its reason.
        let change_screen = Button::new("scene-change-screen")
            .variant(ButtonVariant::Outline)
            .label(copy::CHANGE_SCREEN)
            .disabled(view.change_screen_reason.is_some())
            .on_click(
                cx.listener(|section, _, window, cx| section.change_screen_on_stream(window, cx)),
            );
        let change_screen: AnyElement = match view.change_screen_reason.clone() {
            Some(reason) => div()
                .id("scene-change-screen-reason")
                .child(change_screen)
                .tooltip(tooltip(reason))
                .into_any_element(),
            None => change_screen.into_any_element(),
        };
        let screen_controls = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(hide)
            .child(change_screen)
            .into_any_element();
        // P321, P333: the chip while it holds; a room's confirmation on hover.
        // `ScreenHiddenChip` (`screen-privacy-control.tsx:87`): a warn
        // StatusBadge whose HiddenIcon (EyeSlash, `size-3.5`) takes the dot's
        // place in the chip's tone.
        let chip = privacy.chip.clone().map(|chip| {
            let accessible = match &privacy.chip_detail {
                Some(detail) => format!("{chip}. {detail}"),
                None => chip.clone(),
            };
            div()
                .id("scene-screen-hidden")
                .role(Role::Status)
                .aria_label(accessible)
                .child(Badge::new(chip).variant(BadgeVariant::Warning).icon(icon(
                    IconName::EyeSlash,
                    14.,
                    hsla(t.warning),
                )))
                .when_some(privacy.chip_detail.clone(), |chip, detail| {
                    chip.tooltip(tooltip(detail))
                })
                .into_any_element()
        });
        // P323: the capture switch's line and Check again, a stand-in's line.
        let status = view.switch_status.clone().map(|line| {
            div()
                .id("scene-capture-status")
                .role(Role::Status)
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .type_scale(text::META)
                .text_color(muted)
                .child(static_text_with_id(
                    "scene-capture-status-text",
                    line.message,
                ))
                .when(line.check_again, |status| {
                    status.child(
                        Button::new("scene-capture-check-again")
                            .variant(ButtonVariant::Outline)
                            .label(live_copy::CHECK_AGAIN)
                            .on_click(
                                cx.listener(|section, _, _, _| section.retry_capture_status()),
                            ),
                    )
                })
        });
        // P324: Screen Recording's alert, in the Sources page's words.
        let alert = self.screen_alert.clone().map(|alert| {
            Alert::new("scene-screen-recording-alert")
                .variant(AlertVariant::Warning)
                .title(alert.alert.title)
                .description(static_text_with_id(
                    "scene-screen-recording-description",
                    alert.alert.description,
                ))
                .action(
                    Button::new("scene-screen-recording-action")
                        .variant(ButtonVariant::Outline)
                        .label(alert.alert.action_label)
                        .disabled(self.alert_pending)
                        .on_click(cx.listener(|section, _, _, cx| section.run_screen_alert(cx))),
                )
        });
        let screen = field(
            "scene-screen-field",
            copy::SCREEN,
            chip,
            view.screen_words.clone(),
            view.screen_note.clone(),
            screen_controls,
            t,
        )
        .children(status)
        .children(view.stand_in.clone().map(|line| quiet_line(line, t)))
        .children(alert);

        // P325, P326: the studio's layouts (the kit's Select lists words, so
        // the chosen one's diagram stands before it). A layout that is off is
        // greyed (the camera's line says why); one that asks for a screen
        // first (D19) is offered and opens Change screen….
        let layout = &view.layout;
        let mut select = Select::new("scene-layout")
            .accessibility_label(copy::LAYOUT)
            .width(LAYOUT_SELECT_PX)
            .value((!layout.freeform).then(|| SharedString::from(layout.preset.clone())))
            .placeholder(layout.trigger.clone())
            .on_change({
                let entity = entity.clone();
                move |value, window, cx| {
                    entity.update(cx, |section, cx| {
                        section.choose_layout(value.as_ref(), window, cx)
                    })
                }
            });
        for choice in &layout.choices {
            select = select.option_item(
                SelectOption::new(choice.value, choice.label.clone())
                    .disabled(choice.disabled)
                    .child(layout_choice(
                        choice.value,
                        choice.label.clone().into(),
                        layout.fit,
                        t,
                    )),
            );
        }
        let layout_control = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(!layout.freeform, |control| {
                control.child(compact_thumb(
                    &layout.preset,
                    layout.fit,
                    ThumbPlace::Trigger,
                    t,
                ))
            })
            .child(select)
            .into_any_element();
        let layout_field = field(
            "scene-layout-field",
            copy::LAYOUT,
            None,
            layout.description.clone(),
            None,
            layout_control,
            t,
        )
        .children(layout.camera_line.clone().map(|line| quiet_line(line, t)));

        // P327: Fill or Fit.
        let framing = view.framing.map(|framing| {
            let entity = entity.clone();
            framing_row(
                "scene-screen-framing",
                framing,
                None,
                move |fit, cx| {
                    entity.update(cx, |section, _| section.set_framing(framing.vertical, fit))
                },
                t,
            )
        });

        // P328: the scene's 9:16 layout beside a 16:9 studio.
        let vertical = view.vertical_stream.clone().map(|vertical| {
            let read_only = vertical.read_only_reason;
            let mut select = Select::new("scene-vertical-stream-layout")
                .accessibility_label(copy::VERTICAL_STREAM_LAYOUT)
                .width(LAYOUT_SELECT_PX)
                .value(Some(SharedString::from(vertical.preset.clone())))
                .disabled(read_only.is_some())
                .on_change({
                    let entity = entity.clone();
                    let view = vertical.clone();
                    move |value, _, cx| {
                        if let Some(preset) = vertical_stream_pick(&view, value.as_ref()) {
                            entity.update(cx, |section, _| {
                                section.edit_vertical_stream("layoutPreset", preset)
                            });
                        }
                    }
                });
            // A layout with gaps is greyed, as in Electron; its reason is the
            // line under the field.
            for choice in &vertical.choices {
                select = select.option_item(
                    SelectOption::new(choice.preset, choice.label.clone())
                        .disabled(choice.disabled)
                        .child(layout_choice(
                            choice.preset,
                            choice.label.clone().into(),
                            vertical.fit,
                            t,
                        )),
                );
            }
            let control = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(compact_thumb(
                    &vertical.preset,
                    vertical.fit,
                    ThumbPlace::Trigger,
                    t,
                ))
                .child(select);
            let control: AnyElement = match read_only {
                Some(reason) => div()
                    .id("scene-vertical-stream-reason")
                    .child(control)
                    .tooltip(tooltip(reason))
                    .into_any_element(),
                None => control.into_any_element(),
            };
            let framing = FramingView {
                fit: vertical.fit,
                line: vertical_framing_line(vertical.fit),
                vertical: true,
            };
            let framing_entity = entity.clone();
            div()
                .mt(px(4.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .border_t_1()
                .border_color(hsla(t.border))
                .pt(px(16.))
                .child(
                    div()
                        .id("scene-vertical-stream-heading")
                        .role(Role::Heading)
                        .aria_level(4)
                        .aria_label(copy::VERTICAL_STREAM)
                        .child(SectionLabel::new(copy::VERTICAL_STREAM)),
                )
                .child(
                    field(
                        "scene-vertical-stream-field",
                        copy::LAYOUT,
                        None,
                        vertical.description.clone(),
                        None,
                        control,
                        t,
                    )
                    .children(vertical.reason.clone().map(|reason| quiet_line(reason, t))),
                )
                .child(framing_row(
                    "scene-vertical-stream-framing",
                    framing,
                    read_only,
                    move |fit, cx| {
                        framing_entity.update(cx, |section, _| {
                            section.edit_vertical_stream(
                                "verticalScreenFraming",
                                if fit { FIT } else { FILL },
                            )
                        })
                    },
                    t,
                ))
        });

        // A nested section under the cards: a hairline, 16 px, the heading,
        // then the fields.
        Some(
            div()
                .id("scene-on-stream")
                .mt(px(4.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .border_t_1()
                .border_color(hsla(t.border))
                .pt(px(16.))
                .child(header)
                .child(screen)
                .child(layout_field)
                .children(framing)
                .children(vertical)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HideScreenKey, KEY_IN_BUTTON_PX, ScreenPrivacyView, hide_screen_control, hide_screen_key,
        spoken_shortcut,
    };
    use gpui::{
        Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window, div,
        point, prelude::*, px,
    };
    use videorc_app_core::smoke::{
        gpui_tree::parse_gpui_tree,
        ui_tree::{UiNode, UiSelector},
    };

    fn privacy() -> ScreenPrivacyView {
        ScreenPrivacyView {
            hidden: false,
            action_label: "Hide screen",
            chip: None,
            chip_detail: None,
            accelerator: Some("Control+Alt+H".to_string()),
            disabled_reason: None,
        }
    }

    /// The Hide screen control alone, laid out in a row `width` wide.
    struct Row {
        width: f32,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().p(px(16.)).flex().child(hide_screen_control(
                &privacy(),
                self.width,
                Some("darwin"),
                |_, _, _| {},
            ))
        }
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

    fn row(cx: &mut TestAppContext, width: f32) -> &mut VisualTestContext {
        cx.update(videorc_kit::init);
        let (_, window) = cx.add_window_view(|_, _| Row { width });
        window.update(|window, _| window.activate_a11y_in_process());
        window
    }

    /// Hovers `at` past the tooltip delay.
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

    #[test]
    fn the_key_shows_in_the_button_or_its_tooltip_never_both() {
        assert_eq!(
            hide_screen_key(KEY_IN_BUTTON_PX, true),
            HideScreenKey::InButton
        );
        assert_eq!(
            hide_screen_key(KEY_IN_BUTTON_PX - 1., true),
            HideScreenKey::InTooltip
        );
        assert_eq!(hide_screen_key(900., false), HideScreenKey::Unbound);
    }

    /// Smoke on main 0e7c75072 (2026-12-20): the Hide screen hint opened at
    /// the pointer over the button and covered the button's own keycaps.
    /// With room, the words and keycaps sit side by side inside the button,
    /// and hovering them (the keycaps included) opens nothing over them.
    #[gpui::test]
    fn the_button_keeps_its_words_and_keycaps_side_by_side_and_uncovered(cx: &mut TestAppContext) {
        let window = row(cx, 600.);
        let root = tree(window);
        let button = UiSelector {
            role: Some("button".to_string()),
            label: Some("Hide screen".to_string()),
            ..UiSelector::default()
        }
        .find(&root)
        .map(bounds)
        .expect("the button");
        let keys = UiSelector {
            id: Some("scene-hide-screen-shortcut".to_string()),
            ..UiSelector::default()
        }
        .find(&root)
        .map(bounds)
        .expect("the keycaps in the button");
        // Inside the button, on its right, within its height.
        assert!(
            keys.0 >= button.0 && keys.2 <= button.2 && keys.1 >= button.1 && keys.3 <= button.3,
            "keycaps {keys:?} inside the button {button:?}"
        );
        assert!(
            keys.0 - button.0 > (button.2 - button.0) / 3.,
            "the words come first: keycaps {keys:?} in {button:?}"
        );

        for at in [
            ((keys.0 + keys.2) / 2., (keys.1 + keys.3) / 2.),
            ((button.0 + keys.0) / 2., (button.1 + button.3) / 2.),
        ] {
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

    /// Too narrow for the keycaps: the tooltip carries the words and key.
    #[gpui::test]
    fn a_narrow_row_puts_the_key_in_the_tooltip(cx: &mut TestAppContext) {
        let window = row(cx, KEY_IN_BUTTON_PX - 100.);
        let root = tree(window);
        assert!(
            UiSelector {
                id: Some("scene-hide-screen-shortcut".to_string()),
                ..UiSelector::default()
            }
            .find(&root)
            .is_none(),
            "no keycaps in a narrow button"
        );
        let button = UiSelector {
            role: Some("button".to_string()),
            label: Some("Hide screen".to_string()),
            ..UiSelector::default()
        }
        .find(&root)
        .map(bounds)
        .expect("the button");
        hover(
            window,
            ((button.0 + button.2) / 2., (button.1 + button.3) / 2.),
        );
        let root = tree(window);
        assert_eq!(
            tooltips(&root)
                .iter()
                .map(|tip| tip.label.as_str())
                .collect::<Vec<_>>(),
            ["Hide screen"]
        );
    }

    #[test]
    fn the_hide_screen_key_is_spoken_with_its_separators() {
        assert_eq!(
            spoken_shortcut("Control+Alt+H", Some("linux")),
            "Ctrl+Alt+H"
        );
        assert_eq!(
            spoken_shortcut("Control+Alt+H", Some("win32")),
            "Ctrl+Alt+H"
        );
        assert_eq!(spoken_shortcut("Control+Alt+H", Some("darwin")), "⌃⌥H");
    }
}
