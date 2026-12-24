//! Sources' Ready cameras (plan 279 M2b): every connected camera, whether it
//! stays open, what it runs at, and why one runs lower or can't open. A ready
//! camera's close-up (M11) sits right under it, with its framing.

use gpui::{
    AnyElement, App, Entity, IntoElement, ObjectFit, SharedString, Styled, Window, div, img,
    prelude::*, px,
};
use videorc_app_core::cameras::close_up::{
    self, CameraCloseUp, Framing, Height, Place, with_framing, with_height, with_place,
};
use videorc_app_core::cameras::{ReadyCloseUp, ReadyRow, copy, view::Tone};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::segmented_control::{Segment, SegmentedControl};
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::status_dot::{StatusDot, StatusTone};
use videorc_kit::switch::Switch;
use videorc_kit::theme::{TypeScale, hsla, with_alpha};
use videorc_kit::tokens::{Theme, radius, text};

use super::{CamerasController, CamerasGlobal};

/// Under the row's title, past its icon (as `SourceItem`'s body).
const BODY_INDENT: f32 = 42.;
/// A close-up's framing over the whole camera, 16:9.
const FRAMING_WIDTH: f32 = 160.;
const FRAMING_HEIGHT: f32 = 90.;
/// The names of the framing controls, in one column.
const CHOICE_LABEL: f32 = 64.;

fn tone(tone: Tone) -> StatusTone {
    match tone {
        Tone::Good => StatusTone::Good,
        Tone::Warn => StatusTone::Warn,
        Tone::Neutral => StatusTone::Neutral,
    }
}

fn row(
    entity: &Entity<CamerasController>,
    controller: &CamerasController,
    row: &ReadyRow,
    t: &Theme,
) -> AnyElement {
    let id = |part: &str| SharedString::from(format!("ready-camera-{part}-{}", row.id));
    let key = row.position.and_then(|position| controller.key(position));
    let mut switch = Switch::new(id("switch"))
        .small(true)
        .accessibility_label(copy::keep_ready_name(&row.name))
        .checked(row.ready)
        .disabled(row.locked.is_some())
        .on_change({
            let (entity, camera) = (entity.clone(), row.id.clone());
            move |on, _, cx| entity.read(cx).set_ready(&camera, on)
        });
    if let Some(reason) = row.locked {
        switch = switch.tooltip(reason);
    }
    let head = ListRow::new(id("row"), row.name.clone())
        .auto_height(true)
        .min_height(40.)
        .icon(icon(
            IconName::VideoCameraDuotone,
            16.,
            hsla(t.muted_foreground),
        ))
        .children(key.map(|key| ShortcutKeys::accelerator(key.to_string())))
        .child(switch);
    // What it is doing and at what size, on one quiet line under the name, so
    // a narrow column never cuts the name for them.
    let now = row.ready.then(|| {
        let words = match row.facts.as_deref() {
            Some(facts) => format!("{} · {facts}", row.status),
            None => row.status.to_string(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .type_scale(text::META)
            .text_color(hsla(t.muted_foreground))
            .child(StatusDot::new(id("dot")).tone(tone(row.tone)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(static_text_with_id(id("status"), words)),
            )
            .children(row.can_add_close_up.then(|| {
                let (entity, camera) = (entity.clone(), row.id.clone());
                div().flex_none().child(
                    Button::new(id("add-close-up"))
                        .label(copy::ADD_CLOSE_UP)
                        .accessibility_label(copy::add_close_up(&row.name))
                        .size(ButtonSize::Xs)
                        .variant(ButtonVariant::Outline)
                        .on_click(move |_, _, cx| {
                            entity
                                .read(cx)
                                .set_close_up(&camera, Some(close_up::first()));
                        }),
                )
            }))
    });
    let why = row.line.clone().map(|line| {
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .type_scale(text::META)
            .text_color(hsla(t.foreground))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(static_text_with_id(id("line"), line)),
            )
            .children(row.can_retry.then(|| {
                div().flex_none().mt(px(-4.)).child(
                    Button::new(id("retry"))
                        .label(copy::TRY_AGAIN)
                        .size(ButtonSize::Xs)
                        .variant(ButtonVariant::Outline)
                        .on_click({
                            let (entity, camera) = (entity.clone(), row.id.clone());
                            move |_, _, cx| entity.read(cx).set_ready(&camera, true)
                        }),
                )
            }))
    });
    div()
        .flex()
        .flex_col()
        .child(head)
        .when(row.ready, |item| {
            item.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .mt(px(-6.))
                    .pl(px(BODY_INDENT))
                    .pr(px(12.))
                    .pb(px(10.))
                    .children(now)
                    .children(why),
            )
        })
        .into_any_element()
}

/// The whole camera with the part its close-up shows; the rest is dimmed.
fn framing_picture(
    controller: &CamerasController,
    row: &ReadyRow,
    close: &CameraCloseUp,
    t: &Theme,
) -> AnyElement {
    let (left, top, part) = close_up::view(close);
    let (x, y) = (left * FRAMING_WIDTH, top * FRAMING_HEIGHT);
    let (width, height) = (part * FRAMING_WIDTH, part * FRAMING_HEIGHT);
    let still = controller.pictures.get(&row.id).filter(|_| row.running);
    let dim = |x: f32, y: f32, width: f32, height: f32| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .h(px(height))
            .bg(hsla(with_alpha(t.video_ground, 0.6)))
    };
    div()
        .relative()
        .flex_none()
        .w(px(FRAMING_WIDTH))
        .h(px(FRAMING_HEIGHT))
        .overflow_hidden()
        .bg(hsla(t.video_ground))
        .children(
            still
                .cloned()
                .map(|still| img(still).size_full().object_fit(ObjectFit::Cover)),
        )
        .child(dim(0., 0., FRAMING_WIDTH, y))
        .child(dim(0., y, x, height))
        .child(dim(x + width, y, FRAMING_WIDTH - x - width, height))
        .child(dim(
            0.,
            y + height,
            FRAMING_WIDTH,
            FRAMING_HEIGHT - y - height,
        ))
        .child(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(width))
                .h(px(height))
                .rounded(px(radius::CHIP))
                .border_2()
                .border_color(hsla(t.foreground)),
        )
        .into_any_element()
}

/// One of the close-up's choices: its name, and three to pick from.
fn choice<T: Copy + PartialEq + 'static>(
    id: SharedString,
    label: &'static str,
    all: [T; 3],
    chosen: Option<T>,
    word: fn(T) -> &'static str,
    pick: impl Fn(T, &mut App) + 'static,
    t: &Theme,
) -> AnyElement {
    let mut control = SegmentedControl::new(id)
        .small(true)
        .accessibility_label(label)
        .value(chosen.map(word));
    for value in all {
        control = control.option(Segment::new(word(value), word(value)));
    }
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .w(px(CHOICE_LABEL))
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(label),
        )
        .child(control.on_change(move |value, _, cx| {
            if let Some(value) = all.into_iter().find(|known| word(*known) == value.as_ref()) {
                pick(value, cx);
            }
        }))
        .into_any_element()
}

fn close_up_row(
    entity: &Entity<CamerasController>,
    controller: &CamerasController,
    row: &ReadyRow,
    close: &ReadyCloseUp,
    t: &Theme,
) -> AnyElement {
    let id = |part: &str| SharedString::from(format!("close-up-{part}-{}", row.id));
    let framed = close.close_up;
    let setter = || {
        let (entity, camera) = (entity.clone(), row.id.clone());
        move |next: Option<CameraCloseUp>, cx: &mut App| {
            entity.read(cx).set_close_up(&camera, next);
        }
    };
    let remove = setter();
    let head = ListRow::new(id("row"), close.name.clone())
        .auto_height(true)
        .min_height(40.)
        .icon(icon(IconName::FrameCorners, 16., hsla(t.muted_foreground)))
        .children(
            controller
                .key(close.position)
                .map(|key| ShortcutKeys::accelerator(key.to_string())),
        )
        .child(
            Button::new(id("remove"))
                .icon(IconName::Trash)
                .tooltip(copy::remove_close_up(&row.name))
                .accessibility_label(copy::remove_close_up(&row.name))
                .size(ButtonSize::IconXs)
                .variant(ButtonVariant::Ghost)
                .on_click(move |_, _, cx| remove(None, cx)),
        );
    let (frame, place, height) = (setter(), setter(), setter());
    let choices = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(choice(
            id("framing"),
            copy::FRAMING,
            Framing::ALL,
            Framing::of(&framed),
            copy::framing,
            move |value, cx| frame(Some(with_framing(framed, value)), cx),
            t,
        ))
        .child(choice(
            id("place"),
            copy::PLACE_YOU,
            Place::ALL,
            Place::of(&framed),
            copy::place,
            move |value, cx| place(Some(with_place(framed, value)), cx),
            t,
        ))
        .child(choice(
            id("height"),
            copy::HEIGHT,
            Height::ALL,
            Height::of(&framed),
            copy::height,
            move |value, cx| height(Some(with_height(framed, value)), cx),
            t,
        ));
    div()
        .flex()
        .flex_col()
        .child(head)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .pl(px(BODY_INDENT))
                .pr(px(12.))
                .pb(px(12.))
                .child(framing_picture(controller, row, &framed, t))
                .child(choices),
        )
        .into_any_element()
}

/// The section, or none without a camera to keep ready.
/// `set_keys` opens Settings → Shortcuts from the page it sits on.
pub fn section(
    set_keys: impl Fn(&mut Window, &mut App) + 'static,
    t: &Theme,
    cx: &mut App,
) -> Option<AnyElement> {
    let entity = super::controller(cx)?;
    let view = entity.read(cx).ready();
    if !view.rows.iter().any(|camera| camera.ready) {
        return None;
    }
    if view.rows.iter().any(|camera| camera.close_up.is_some()) {
        let strip = cx.global::<CamerasGlobal>().strip.clone();
        strip.update(cx, |strip, cx| strip.feed(cx));
    }
    let controller = entity.read(cx);
    let mut list = GroupedList::new();
    for camera in &view.rows {
        list = list.item(row(&entity, controller, camera, t));
        if let Some(close) = &camera.close_up {
            list = list.item(close_up_row(&entity, controller, camera, close, t));
        }
    }
    Some(
        PanelSection::new("ready-cameras")
            .title(copy::READY_TITLE)
            .description_text(copy::READY_DESCRIPTION)
            .last(true)
            .action(
                Button::new("ready-cameras-set-keys")
                    .label(copy::SET_KEYS)
                    .variant(ButtonVariant::Outline)
                    .on_click(move |_, window, cx| set_keys(window, cx)),
            )
            .child(list)
            .into_any_element(),
    )
}
