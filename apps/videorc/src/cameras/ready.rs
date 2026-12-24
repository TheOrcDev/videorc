//! Sources' Ready cameras (plan 279 M2b): every connected camera, whether it
//! stays open, what it runs at, and why one runs lower or can't open.

use gpui::{
    AnyElement, App, Entity, IntoElement, SharedString, Styled, Window, div, prelude::*, px,
};
use videorc_app_core::cameras::{ReadyRow, copy, view::Tone};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::status_dot::{StatusDot, StatusTone};
use videorc_kit::switch::Switch;
use videorc_kit::theme::{TypeScale, hsla};
use videorc_kit::tokens::{Theme, text};

use super::CamerasController;

/// Under the row's title, past its icon (as `SourceItem`'s body).
const BODY_INDENT: f32 = 42.;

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
            .child(static_text_with_id(id("status"), words))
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

/// The section, or none with fewer than two cameras: there is nothing to cut
/// to, and nothing about several cameras shows.
/// `set_keys` opens Settings → Shortcuts from the page it sits on.
pub fn section(
    set_keys: impl Fn(&mut Window, &mut App) + 'static,
    t: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let entity = super::controller(cx)?;
    let controller = entity.read(cx);
    let view = controller.ready();
    if view.rows.len() < 2 {
        return None;
    }
    let mut list = GroupedList::new();
    for camera in &view.rows {
        list = list.item(row(&entity, controller, camera, t));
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
