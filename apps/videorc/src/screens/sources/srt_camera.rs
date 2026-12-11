//! The SRT Camera's own settings on its row in Sources → Video → Camera
//! (plan 255, `components/sources/srt-camera-fields.tsx`): the port, the
//! passphrase every sender needs, the Connection and the lip-sync note.
//! The words come from `srt_input::copy`; the values and the lock from
//! `sources_page::SrtCameraFieldsView`.

use std::future::Future;
use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, Focusable, SharedString, TextStyleRefinement,
    Window, div, prelude::*, px,
};
use gpui_base::input::{Escape, InputEvent};
use videorc_app_core::protocol::SrtInputSetParams;
use videorc_app_core::studio::sources_page::SrtCameraFieldsView;
use videorc_app_core::studio::srt_input::{self, CONNECTION_OPTIONS, copy};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle};
use videorc_kit::field::{Field, FieldError};
use videorc_kit::icon::IconName;
use videorc_kit::input::{Input, InputState};
use videorc_kit::label::static_text;
use videorc_kit::select::Select;
use videorc_kit::settings_row::SettingsRow;
use videorc_kit::theme::{TypeScale, hsla};
use videorc_kit::tokens::{Theme, radius, text};

use super::SourcesPanel;
use crate::screens::dialogs::after_open_change;

/// `COPIED_FEEDBACK_MS`.
const COPIED_FOR: Duration = Duration::from_millis(1_500);

/// What the fields keep between frames.
pub(super) struct SrtUi {
    /// Built by the first frame that shows the fields (it needs a window).
    port: Option<Entity<InputState>>,
    /// The saved port the field shows; `None` puts it back at the next frame.
    port_shown: Option<u16>,
    /// A refused port stays in the field, beside its reason, until it is
    /// corrected or Escape puts the saved one back.
    port_refused: Option<&'static str>,
    /// The last change's refusal (`change.problem`).
    problem: Option<String>,
    /// Counts copies, so only the last copy's timer turns "Copied" back to
    /// "Copy".
    copied: u32,
    /// Counts changes, so only the last change's answer shows.
    changes: u32,
    renew: DialogHandle,
    /// The renewal that runs, by its change count.
    renewing: Option<u32>,
}

impl Default for SrtUi {
    fn default() -> Self {
        Self {
            port: None,
            port_shown: None,
            port_refused: None,
            problem: None,
            copied: 0,
            changes: 0,
            renew: DialogHandle::new(false),
            renewing: None,
        }
    }
}

impl SourcesPanel {
    /// The port field follows the saved port while nobody edits it
    /// (`value={draft ?? String(port)}`).
    pub(super) fn sync_srt_port(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self
            .model
            .page
            .camera
            .srt
            .as_ref()
            .map(|fields| fields.port)
        else {
            // Hidden, the fields forget their draft and refusals, as
            // Electron's unmount does.
            self.srt.port_shown = None;
            self.srt.port_refused = None;
            self.srt.problem = None;
            return;
        };
        let input = match self.srt.port.clone() {
            Some(input) => input,
            None => self.new_srt_port_input(window, cx),
        };
        let editing =
            input.read(cx).focus_handle(cx).is_focused(window) || self.srt.port_refused.is_some();
        if !editing && self.srt.port_shown != Some(port) {
            input.update(cx, |state, cx| {
                state.set_value(port.to_string(), window, cx)
            });
            self.srt.port_shown = Some(port);
        }
    }

    fn new_srt_port_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(
            &input,
            window,
            |panel, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if panel.srt.port_refused.take().is_some() {
                        cx.notify();
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    panel.commit_srt_port(window, cx);
                }
                InputEvent::Focus => {}
            },
        )
        .detach();
        self.srt.port = Some(input.clone());
        input
    }

    /// Blur or Enter: a good port saves when it changed; a bad one stays
    /// with its reason.
    fn commit_srt_port(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(fields), Some(input)) = (self.model.page.camera.srt.as_ref(), &self.srt.port)
        else {
            return;
        };
        let saved = fields.port;
        match srt_input::parse_port(&input.read(cx).value()) {
            Err(refused) => self.srt.port_refused = Some(refused),
            Ok(port) => {
                self.srt.port_refused = None;
                self.srt.port_shown = None;
                if port != saved {
                    let studio = self.studio.clone();
                    let params = SrtInputSetParams {
                        port: Some(port),
                        ..Default::default()
                    };
                    // A new port renames the camera entry.
                    self.run_srt_change(
                        async move { studio.set_srt_input(params).await },
                        true,
                        window,
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    fn restore_srt_port(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(fields), Some(input)) = (self.model.page.camera.srt.as_ref(), &self.srt.port)
        else {
            return;
        };
        let port = fields.port.to_string();
        input.update(cx, |state, cx| state.set_value(port, window, cx));
        self.srt.port_refused = None;
        cx.notify();
    }

    /// `useSrtInputChange.run`: one change, its refusal kept to show. A
    /// change that renames the camera entry reads the camera list again.
    /// A renewal's dialog closes once it goes through. Gives the change's
    /// number.
    fn run_srt_change(
        &mut self,
        change: impl Future<Output = Result<(), String>> + Send + 'static,
        camera_list_changes: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u32 {
        self.srt.problem = None;
        self.srt.changes += 1;
        let number = self.srt.changes;
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            let result = change.await;
            if result.is_ok() && camera_list_changes {
                let _ = studio.refresh_sources().await;
            }
            result
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update_in(cx, |panel, window, cx| {
                if panel.srt.renewing == Some(number) {
                    panel.srt.renewing = None;
                    if result.is_ok() {
                        panel.srt.renew.close(window, cx);
                    }
                }
                if panel.srt.changes == number {
                    panel.srt.problem = result.err();
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        number
    }

    fn copy_srt_passphrase(&mut self, passphrase: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(passphrase));
        self.srt.copied += 1;
        let copied = self.srt.copied;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |panel, cx| {
                if panel.srt.copied == copied {
                    panel.srt.copied = 0;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_srt_renew(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locked = self
            .model
            .page
            .camera
            .srt
            .as_ref()
            .is_none_or(|fields| fields.locked);
        if self.srt.renewing.is_some() || locked {
            return;
        }
        let studio = self.studio.clone();
        self.srt.renewing = Some(self.run_srt_change(
            async move { studio.renew_srt_passphrase().await },
            false,
            window,
            cx,
        ));
    }

    /// Cancel, Escape or the backdrop: the dialog stays up while the save
    /// runs, and forgets its refusal once it closes.
    fn srt_renew_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.srt.renewing.is_some() {
            self.srt.renew.open(window, cx);
        } else {
            self.srt.problem = None;
        }
        cx.notify();
    }

    /// `SrtCameraFieldsView`'s body, under the Camera row's other lines.
    pub(super) fn render_srt_fields(
        &self,
        fields: &SrtCameraFieldsView,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let problem = self
            .srt
            .problem
            .clone()
            .filter(|_| !self.srt.renew.is_open());
        let connection = Select::new("srt-input-connection")
            .accessibility_label(copy::CONNECTION)
            .width(256.)
            .disabled(fields.locked)
            .value(Some(SharedString::from(fields.connection)));
        let connection = CONNECTION_OPTIONS
            .iter()
            .fold(connection, |select, (_, id, label)| {
                select.option(*id, *label)
            })
            .on_change(move |id, window, cx| {
                let Some(connection) = srt_input::parse_connection(&id) else {
                    return;
                };
                entity.update(cx, |panel, cx| {
                    let studio = panel.studio.clone();
                    let params = SrtInputSetParams {
                        connection: Some(connection),
                        ..Default::default()
                    };
                    panel.run_srt_change(
                        async move { studio.set_srt_input(params).await },
                        false,
                        window,
                        cx,
                    );
                });
            });
        div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .gap(px(12.))
            .children(problem.map(FieldError::new))
            .children(self.render_srt_port(fields, cx))
            .child(self.render_srt_passphrase(fields, t, cx))
            .child(
                SettingsRow::new("srt-input-connection-row", copy::CONNECTION)
                    .flush(true)
                    .description_balanced(copy::CONNECTION_DESCRIPTION)
                    .child(div().flex_none().child(connection)),
            )
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text(copy::LIP_SYNC_NOTE)),
            )
            .into_any_element()
    }

    fn render_srt_port(
        &self,
        fields: &SrtCameraFieldsView,
        cx: &mut Context<Self>,
    ) -> Option<SettingsRow> {
        let input = self.srt.port.as_ref()?;
        let mut row = SettingsRow::new("srt-input-port-row", copy::PORT)
            .flush(true)
            .description_balanced(copy::PORT_DESCRIPTION)
            .child(
                div()
                    .id("srt-input-port")
                    .flex_none()
                    .w(px(96.))
                    .on_action(cx.listener(|panel, _: &Escape, window, cx| {
                        panel.restore_srt_port(window, cx);
                    }))
                    .child(
                        Input::new("srt-input-port-field", input)
                            .accessibility_label(copy::PORT)
                            .invalid(self.srt.port_refused.is_some())
                            .disabled(fields.locked),
                    ),
            );
        if let Some(refused) = self.srt.port_refused {
            row = row.error(refused);
        }
        Some(row)
    }

    /// The passphrase and its two buttons sit on their own line under the
    /// label and wrap, so the row's width never cuts "New passphrase" off.
    fn render_srt_passphrase(
        &self,
        fields: &SrtCameraFieldsView,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Field {
        let passphrase: AnyElement = match fields.passphrase.clone() {
            Some(passphrase) => div()
                .min_w(px(0.))
                .max_w_full()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(radius::CHIP))
                .bg(hsla(t.inset))
                .child(
                    gpui_base::SelectableText::new("srt-input-passphrase", passphrase).text_style(
                        TextStyleRefinement {
                            font_family: Some(videorc_kit::FONT_MONO.into()),
                            font_size: Some(px(12.).into()),
                            color: Some(hsla(t.foreground)),
                            ..Default::default()
                        },
                    ),
                )
                .into_any_element(),
            None => FieldError::new(copy::PASSPHRASE_NOT_LOADED).into_any_element(),
        };
        let copy_passphrase = fields.passphrase.clone();
        Field::new("srt-input-passphrase-field")
            .label(copy::PASSPHRASE)
            .description(copy::PASSPHRASE_DESCRIPTION)
            .description_above(true)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .min_w(px(0.))
                    .items_center()
                    .gap(px(8.))
                    .child(passphrase)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("srt-input-copy")
                                    .size(ButtonSize::Xs)
                                    .variant(ButtonVariant::Ghost)
                                    .icon(IconName::Copy)
                                    .label(if self.srt.copied > 0 {
                                        copy::COPIED
                                    } else {
                                        copy::COPY
                                    })
                                    .disabled(copy_passphrase.is_none())
                                    .on_click(cx.listener(move |panel, _, _, cx| {
                                        if let Some(passphrase) = copy_passphrase.clone() {
                                            panel.copy_srt_passphrase(passphrase, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("srt-input-renew-open")
                                    .size(ButtonSize::Xs)
                                    .variant(ButtonVariant::Outline)
                                    .icon(IconName::ArrowClockwise)
                                    .label(copy::NEW_PASSPHRASE)
                                    .disabled(fields.locked)
                                    .on_click(cx.listener(|panel, _, window, cx| {
                                        panel.srt.renew.open(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// "Make a new passphrase?": it stays up until the save settles, and a
    /// failed save stays up with its reason.
    pub(super) fn render_srt_renew_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let renewing = self.srt.renewing.is_some();
        let locked = self
            .model
            .page
            .camera
            .srt
            .as_ref()
            .is_none_or(|fields| fields.locked);
        let owner = cx.entity().downgrade();
        Dialog::new("srt-input-renew", &self.srt.renew, copy::RENEW_TITLE)
            .description(copy::RENEW_DESCRIPTION)
            .close_button(false)
            .on_open_change(move |open, _, window, cx| {
                if !open {
                    after_open_change(&owner, window, cx, |panel, window, cx| {
                        panel.srt_renew_closed(window, cx);
                    });
                }
            })
            .children(self.srt.problem.clone().map(FieldError::new))
            .footer(
                Button::new("srt-input-renew-cancel")
                    .label(copy::KEEP_PASSPHRASE)
                    .variant(ButtonVariant::Ghost)
                    .disabled(renewing)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        if panel.srt.renewing.is_none() {
                            panel.srt.renew.close(window, cx);
                        }
                    })),
            )
            .footer(
                Button::new("srt-input-renew-confirm")
                    .label(if renewing {
                        copy::SAVING
                    } else {
                        copy::NEW_PASSPHRASE
                    })
                    .variant(ButtonVariant::Default)
                    .disabled(renewing || locked)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        panel.confirm_srt_renew(window, cx);
                    })),
            )
            .into_any_element()
    }
}
