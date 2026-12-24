//! Sources' Camera sync (plan 279 M8), under Ready cameras with two or more
//! of them: how late each camera is, a trim by hand, and the Sync check's
//! dialog. The rules and the words are the core's
//! (`videorc_app_core::cameras::sync`).

use std::collections::{BTreeMap, HashSet};

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ObjectFit, SharedString, Styled,
    Subscription, Window, div, img, prelude::*, px,
};
use videorc_app_core::cameras::sync::{
    CheckAction, CheckButton, CheckCamera, CheckFailure, CheckStage, MAX_TRIM_MS, SyncRow,
    check_view, rows,
};
use videorc_app_core::cameras::sync_copy as copy;
use videorc_app_core::studio::sources_audio::copy::SYNC_SESSION;
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::{static_text, static_text_with_id};
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::slider::{Slider, SliderEvent, SliderState};
use videorc_kit::spinner::Spinner;
use videorc_kit::status_dot::{StatusDot, StatusTone};
use videorc_kit::theme::{TypeScale, hsla, with_alpha};
use videorc_kit::tokens::{Theme, radius, text};

use super::{CamerasController, CamerasGlobal, now_ms};
use crate::screens::dialogs::after_open_change;
use crate::screens::sources::{
    ITEM_INDENT, header_control, item_header_more, item_more, more_button, value_text,
};

/// The dialog's body (md) and the gap between its pictures.
const BODY_WIDTH: f32 = 408.;
const PICTURE_GAP: f32 = 12.;
/// Two pictures never grow past three's size, or the dialog is all picture.
const PICTURE_MAX: f32 = 198.;
/// The trim moves in the steps Microphone sync does.
const TRIM_STEP: f32 = 10.;

struct Trim {
    slider: Entity<SliderState>,
    /// Under the finger now: what is saved doesn't move it.
    held: bool,
    _changes: Subscription,
}

pub struct SyncPanel {
    controller: Entity<CamerasController>,
    /// The rows opened to Fine-tune.
    open: HashSet<String>,
    trims: BTreeMap<String, Trim>,
    dialog: DialogHandle,
    /// ⌘K asked for the dialog; the page opens it as it draws.
    asked: bool,
    stage: CheckStage,
    /// The dialog's own check, once the backend named it.
    check: Option<u64>,
    /// Counts the starts and ends: an answer to an earlier one changes
    /// nothing.
    run: u64,
    _observe: Subscription,
}

impl SyncPanel {
    pub(super) fn new(controller: Entity<CamerasController>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&controller, |this, _, cx| this.follow(cx));
        Self {
            controller,
            open: HashSet::new(),
            trims: BTreeMap::new(),
            dialog: DialogHandle::new(false),
            asked: false,
            stage: CheckStage::Start,
            check: None,
            run: 0,
            _observe: observe,
        }
    }

    /// The running check, as the backend tells it. What it found is saved
    /// once, as it ends.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.stage.is_running() {
            let controller = self.controller.read(cx);
            let next = if !controller.sync_needs.connected {
                Some(CheckStage::Failed(CheckFailure::Reconnecting))
            } else {
                controller
                    .sync_check
                    .as_ref()
                    .filter(|status| Some(status.check) == self.check)
                    .map(|status| CheckStage::of(status, &controller.sync_needs))
            };
            if let Some(next) = next {
                if let CheckStage::Done(results) = &next {
                    let (studio, results) = (controller.studio.clone(), results.clone());
                    controller
                        .runtime
                        .spawn(async move { studio.use_sync_results(&results).await });
                }
                self.stage = next;
            }
        }
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let controller = self.controller.read(cx);
        let Some(microphone) = controller.sync_needs.microphone.clone() else {
            return;
        };
        let studio = controller.studio.clone();
        let started = controller
            .runtime
            .spawn(async move { studio.start_sync_check(&microphone.id).await });
        self.run += 1;
        let run = self.run;
        self.check = None;
        self.stage = CheckStage::Listening { claps: 0 };
        cx.spawn(async move |this, cx| {
            let answer = started.await;
            let _ = this.update(cx, |this, cx| {
                let answer = match answer {
                    Ok(answer) => answer,
                    Err(_) => return,
                };
                if this.run != run {
                    // Closed before the backend had it.
                    if answer.is_ok() {
                        this.cancel(cx);
                    }
                    return;
                }
                match answer {
                    Ok(status) => this.check = Some(status.check),
                    Err(error) => this.stage = CheckStage::refused(&error.code),
                }
                // Its events may have come before this.
                this.follow(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel(&self, cx: &App) {
        let controller = self.controller.read(cx);
        let studio = controller.studio.clone();
        controller
            .runtime
            .spawn(async move { studio.cancel_sync_check().await });
    }

    /// The dialog closed: by its button, Escape or the backdrop.
    fn closed(&mut self, cx: &mut Context<Self>) {
        self.run += 1;
        if self.stage.is_running() && self.check.is_some() {
            self.cancel(cx);
        }
        self.stage = CheckStage::Start;
        self.check = None;
        cx.notify();
    }

    fn open_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog.open(window, cx);
        cx.notify();
    }

    /// `cameras-parity-seed`: a check to show opens the dialog.
    #[cfg(debug_assertions)]
    pub(super) fn seed(
        &mut self,
        check: Option<videorc_app_core::cameras::sync::CameraSyncCheckStatus>,
        fine_tune: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open = fine_tune.into_iter().collect();
        if let Some(check) = check {
            self.asked = !self.dialog.is_open();
            self.stage = CheckStage::of(&check, &self.controller.read(cx).sync_needs);
        }
        cx.notify();
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.open.remove(id) {
            self.open.insert(id.to_string());
        }
        cx.notify();
    }

    fn save_trim(&self, id: &str, trim_ms: i32, cx: &App) {
        let controller = self.controller.read(cx);
        let (studio, id) = (controller.studio.clone(), id.to_string());
        controller
            .runtime
            .spawn(async move { studio.set_camera_trim(&id, trim_ms).await });
    }

    /// Each open row's slider, at what is saved unless it is being moved.
    fn sync_trims(&mut self, rows: &[SyncRow], window: &mut Window, cx: &mut Context<Self>) {
        self.trims
            .retain(|id, _| rows.iter().any(|row| &row.id == id));
        for row in rows.iter().filter(|row| self.open.contains(&row.id)) {
            let saved = row.trim_ms as f32;
            if let Some(trim) = self.trims.get(&row.id) {
                if !trim.held {
                    trim.slider.update(cx, |slider, cx| {
                        if (slider.value().end() - saved).abs() >= 1.0 {
                            slider.set_value(saved, window, cx);
                        }
                    });
                }
                continue;
            }
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(-MAX_TRIM_MS as f32)
                    .max(MAX_TRIM_MS as f32)
                    .step(TRIM_STEP)
                    .default_value(saved)
            });
            let id = row.id.clone();
            let changes = cx.subscribe(&slider, move |this, _, event: &SliderEvent, cx| {
                if let Some(trim) = this.trims.get_mut(&id) {
                    trim.held = matches!(event, SliderEvent::Change(_));
                }
                if let SliderEvent::Release(value) = event {
                    this.save_trim(&id, value.end() as i32, cx);
                }
                cx.notify();
            });
            self.trims.insert(
                row.id.clone(),
                Trim {
                    slider,
                    held: false,
                    _changes: changes,
                },
            );
        }
    }
}

fn fine_tune(panel: &Entity<SyncPanel>, row: &SyncRow, t: &Theme, cx: &App) -> Option<AnyElement> {
    let state = panel.read(cx);
    let trim = state.trims.get(&row.id)?;
    let shown = if trim.held {
        trim.slider.read(cx).value().end() as i32
    } else {
        row.trim_ms
    };
    let in_session = state.controller.read(cx).sync_needs.recording_or_live;
    let id = |part: &str| SharedString::from(format!("camera-trim-{part}-{}", row.id));
    let reset = (shown != 0).then(|| {
        let (panel, camera) = (panel.clone(), row.id.clone());
        Button::new(id("reset"))
            .label(copy::RESET)
            .accessibility_label(format!("{} {}", copy::RESET, row.name))
            .size(ButtonSize::Xs)
            .variant(ButtonVariant::Outline)
            .on_click(move |_, _, cx| panel.read(cx).save_trim(&camera, 0, cx))
    });
    let heading = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(copy::FINE_TUNE),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .children(reset)
                .child(value_text(t, copy::signed_ms(shown))),
        );
    let line = if in_session {
        format!("{}{SYNC_SESSION}", copy::FINE_TUNE_LINE)
    } else {
        copy::FINE_TUNE_LINE.to_string()
    };
    Some(
        item_more(t)
            .gap(px(8.))
            .child(heading)
            .child(Slider::new(&trim.slider).accessibility_label(copy::fine_tune_name(&row.name)))
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(id("line"), line)),
            )
            .into_any_element(),
    )
}

fn camera_row(panel: &Entity<SyncPanel>, row: &SyncRow, t: &Theme, cx: &App) -> AnyElement {
    let id = |part: &str| SharedString::from(format!("camera-sync-{part}-{}", row.id));
    let open = panel.read(cx).open.contains(&row.id);
    let toggle = || {
        let (panel, camera) = (panel.clone(), row.id.clone());
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            panel.update(cx, |panel, cx| panel.toggle(&camera, cx));
        }
    };
    let mut head = ListRow::new(id("row"), row.name.clone()).icon(icon(
        IconName::VideoCameraDuotone,
        16.,
        hsla(t.muted_foreground),
    ));
    if row.trim_ms != 0 && !open {
        head = head.child(Badge::new(copy::signed_ms(row.trim_ms)).variant(BadgeVariant::Outline));
    }
    let head = head.child(header_control(
        id("more-slot"),
        more_button(id("more"), copy::FINE_TUNE, open, t, toggle())
            .accessibility_label(copy::fine_tune_name(&row.name)),
    ));
    let line = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .type_scale(text::META)
        .text_color(hsla(t.muted_foreground))
        .children(
            row.too_slow
                .is_some()
                .then(|| StatusDot::new(id("dot")).tone(StatusTone::Warn)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(static_text_with_id(id("line"), row.line.clone())),
        );
    let why = row.too_slow.clone().map(|why| {
        div()
            .type_scale(text::META)
            .text_color(hsla(t.foreground))
            .child(static_text_with_id(id("why"), why))
    });
    div()
        .flex()
        .flex_col()
        .child(item_header_more(head, id("header"), toggle()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .mt(px(-6.))
                .pl(px(ITEM_INDENT))
                .pr(px(12.))
                .pb(px(10.))
                .child(line)
                .children(why),
        )
        .children(open.then(|| fine_tune(panel, row, t, cx)).flatten())
        .into_any_element()
}

/// The section under Ready cameras; none with fewer than two of them.
pub fn section(t: &Theme, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let panel = cx.try_global::<CamerasGlobal>()?.sync.clone();
    let controller = panel.read(cx).controller.clone();
    let (rows, locked) = {
        let controller = controller.read(cx);
        let rows = rows(
            &controller.entries,
            &controller.syncs,
            &controller.devices,
            now_ms(),
        );
        (rows, controller.sync_needs.locked())
    };
    if rows.is_empty() {
        return None;
    }
    panel.update(cx, |panel, cx| {
        panel.sync_trims(&rows, window, cx);
        if std::mem::take(&mut panel.asked) && locked.is_none() {
            panel.open_dialog(window, cx);
        }
    });
    let mut check = Button::new("camera-sync-check")
        .label(copy::CHECK)
        .variant(ButtonVariant::Outline)
        .disabled(locked.is_some())
        .on_click({
            let panel = panel.clone();
            move |_, window, cx| panel.update(cx, |panel, cx| panel.open_dialog(window, cx))
        });
    if let Some(reason) = locked {
        check = check.tooltip(reason).accessibility_description(reason);
    }
    let mut list = GroupedList::new();
    for row in &rows {
        list = list.item(camera_row(&panel, row, t, cx));
    }
    Some(
        PanelSection::new("camera-sync")
            .title(copy::TITLE)
            .description_text(copy::DESCRIPTION)
            .last(true)
            .action(check)
            .child(list)
            .into_any_element(),
    )
}

/// One camera in the dialog: its live picture, its name and its line.
fn picture(
    controller: &CamerasController,
    camera: &CheckCamera,
    width: f32,
    t: &Theme,
) -> AnyElement {
    let id = |part: &str| SharedString::from(format!("camera-check-{part}-{}", camera.id));
    let still = controller
        .pictures
        .get(&camera.id)
        .filter(|_| camera.running)
        .cloned();
    let height = (width * 9. / 16.).round();
    let well = div()
        .w(px(width))
        .h(px(height))
        .rounded(px(radius::CHIP))
        .overflow_hidden()
        .bg(hsla(with_alpha(t.foreground, 0.06)))
        .flex()
        .items_center()
        .justify_center()
        .map(|well| match still {
            Some(still) => well.child(
                img(still)
                    .size_full()
                    .rounded(px(radius::CHIP))
                    .object_fit(ObjectFit::Cover),
            ),
            None => well.child(icon(IconName::VideoCamera, 16., hsla(t.muted_foreground))),
        });
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .child(well)
        .child(
            div()
                .mt(px(8.))
                .truncate()
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(static_text_with_id(id("name"), camera.name.clone())),
        )
        .children(camera.line.clone().map(|line| {
            div()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id(id("line"), line))
        }))
        .into_any_element()
}

fn dialog_button(
    panel: &Entity<SyncPanel>,
    id: &'static str,
    button: CheckButton,
    variant: ButtonVariant,
) -> Button {
    let panel = panel.clone();
    let mut drawn = Button::new(id)
        .label(button.label)
        .variant(variant)
        .disabled(button.disabled.is_some())
        .on_click(move |_, window, cx| {
            panel.update(cx, |panel, cx| match button.action {
                CheckAction::Start => panel.start(cx),
                CheckAction::Close => panel.dialog.close(window, cx),
            });
        });
    if let Some(reason) = button.disabled {
        drawn = drawn.tooltip(reason).accessibility_description(reason);
    }
    drawn
}

/// The Sync check. It sits beside the page's other dialogs, outside its
/// scroll area.
pub fn dialog(t: &Theme, cx: &mut App) -> Option<AnyElement> {
    let global = cx.try_global::<CamerasGlobal>()?;
    let (panel, strip) = (global.sync.clone(), global.strip.clone());
    if panel.read(cx).dialog.is_open() {
        strip.update(cx, |strip, cx| strip.feed(cx));
    }
    let state = panel.read(cx);
    let controller = state.controller.read(cx);
    let view = check_view(
        &state.stage,
        &controller.sync_needs,
        &controller.entries,
        &controller.syncs,
        &controller.devices,
    );
    let quiet = |id: &'static str, words: String| {
        div()
            .type_scale(text::META)
            .text_color(hsla(t.muted_foreground))
            .child(static_text_with_id(id, words))
    };
    let count = view.cameras.len().max(1) as f32;
    let width = ((BODY_WIDTH - PICTURE_GAP * (count - 1.)) / count)
        .floor()
        .min(PICTURE_MAX);
    let pictures = div().flex().gap(px(PICTURE_GAP)).children(
        view.cameras
            .iter()
            .map(|camera| picture(controller, camera, width, t)),
    );
    let measuring = view.measuring.then(|| {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Spinner::new("camera-check-measuring")
                    .size(14.)
                    .hidden(true),
            )
            .child(static_text(copy::MEASURING))
    });
    let counts = matches!(state.stage, CheckStage::Listening { .. });
    let note = view.note.map(|note| {
        if counts {
            // What to do now, not a remark.
            div().child(static_text_with_id("camera-check-clap", note))
        } else {
            quiet("camera-check-note", note)
        }
    });
    let alerts = view.alerts.into_iter().enumerate().map(|(index, words)| {
        Alert::new(("camera-check-alert", index))
            .variant(AlertVariant::Warning)
            .title(words)
    });
    let owner = panel.downgrade();
    let mut dialog = Dialog::new("camera-sync-check-dialog", &state.dialog, view.title)
        .on_open_change(move |open, _, window, cx| {
            if !open {
                after_open_change(&owner, window, cx, |panel, _, cx| panel.closed(cx));
            }
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .text_color(hsla(t.foreground))
                .child(pictures)
                .children(note)
                .children(measuring)
                .children(alerts),
        );
    if let Some(text) = view.text {
        dialog = dialog.description(text);
    }
    if let Some(button) = view.secondary {
        dialog = dialog.footer(dialog_button(
            &panel,
            "camera-check-secondary",
            button,
            ButtonVariant::Ghost,
        ));
    }
    if let Some(button) = view.primary {
        dialog = dialog.footer(dialog_button(
            &panel,
            "camera-check-primary",
            button,
            ButtonVariant::Default,
        ));
    }
    Some(dialog.into_any_element())
}

/// Whether ⌘K has "Check camera sync…", and whether it can run now.
pub(super) fn palette_check(controller: &CamerasController) -> Option<bool> {
    let ready = controller.entries.iter().filter(|camera| camera.ready);
    (ready.count() >= 2).then(|| controller.sync_needs.locked().is_none())
}

/// ⌘K's "Check camera sync…", once Sources is the page.
pub fn request_check(cx: &mut App) {
    if let Some(panel) = cx
        .try_global::<CamerasGlobal>()
        .map(|global| global.sync.clone())
    {
        panel.update(cx, |panel, cx| {
            panel.asked = true;
            cx.notify();
        });
    }
}
