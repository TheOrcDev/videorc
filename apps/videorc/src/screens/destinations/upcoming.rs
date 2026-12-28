//! Upcoming (`components/scheduled-streams.tsx`, P841-P859): the page header
//! (title, description, Last checked, Refresh and the Upcoming/Past tabs),
//! one section per platform, and each saved stream's row with its primary
//! action and its ⋯ menu. Edit opens the schedule dialog; the cancel,
//! recover and Use for Go Live questions are `upcoming_dialogs.rs`.

use std::collections::BTreeMap;

use gpui::{
    AnyElement, Context, FontWeight, ObjectFit, SharedString, Window, div, img, prelude::*, px,
};
use videorc_app_core::captions::SESSION_LOCK_REASON;
use videorc_app_core::livestream::go_live_copy::USE_FOR_GO_LIVE_LABEL;
use videorc_app_core::livestream::scheduled::{
    self, Chip, Event, RepairAction, Section, StartRepair,
};
use videorc_app_core::livestream::scheduled_copy as copy;
use videorc_app_core::studio::scheduled::ScheduledState;
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::kebab_menu::{KebabMenu, KebabMenuItem};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::GroupedList;
use videorc_kit::skeleton::Skeleton;
use videorc_kit::spinner::Spinner;
use videorc_kit::tabs::Tabs;
use videorc_kit::theme::{TypeScale, hsla, with_alpha};
use videorc_kit::tokens::{Theme, radius, size, text};
use videorc_kit::tooltip::tooltip;

use super::DestinationsPanel;
use crate::app::thumbnails::thumbnail;

/// A row's thumbnail is drawn at 80×45: the copy the app keeps still fills
/// that at 2x when the picture is upright.
const THUMB_EDGE: u32 = 320;

/// Upcoming and Past are two views of one list (plan 174 S3.5b, D-34).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum UpcomingView {
    #[default]
    Upcoming,
    Past,
}

impl UpcomingView {
    fn from_index(index: usize) -> Self {
        if index == 1 {
            Self::Past
        } else {
            Self::Upcoming
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Upcoming => 0,
            Self::Past => 1,
        }
    }

    fn past(self) -> bool {
        self == Self::Past
    }
}

/// One event's "Fix time" run and its refusal (`StartRepairLine`).
#[derive(Debug, Default, Clone)]
pub(super) struct RepairUi {
    pub fixing: bool,
    pub error: Option<String>,
}

pub(super) type Repairs = BTreeMap<String, RepairUi>;

impl DestinationsPanel {
    pub(super) fn upcoming_body(
        &self,
        state: &ScheduledState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = videorc_kit::theme::current(window, cx).theme();
        let now = chrono::Utc::now();
        let view = self.upcoming_view;
        let entity = cx.entity();

        // `PageHeader`: the title and its line, Last checked, Refresh and the
        // tabs at the end.
        let (title, description) = if view.past() {
            (copy::PAST_TITLE, copy::PAST_DESCRIPTION)
        } else {
            (copy::UPCOMING_TITLE, copy::UPCOMING_DESCRIPTION)
        };
        let busy = !state.pending.is_empty();
        let mut actions = div().flex().flex_none().items_center().gap(px(8.));
        if let Some(line) = scheduled::last_checked_label(state.last_checked_at.as_deref(), now) {
            actions = actions.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id("upcoming-last-checked", line)),
            );
        }
        let refresh_button = if state.refreshing {
            Button::new("upcoming-refresh")
                .variant(ButtonVariant::Outline)
                .accessibility_label(copy::REFRESHING)
                .disabled(true)
                .child(Spinner::new("upcoming-refreshing").size(16.).hidden(true))
                .child(copy::REFRESHING)
        } else {
            Button::new("upcoming-refresh")
                .variant(ButtonVariant::Outline)
                .label(copy::REFRESH)
                .icon(IconName::ArrowClockwise)
                .disabled(busy)
        }
        .on_click({
            let entity = entity.clone();
            move |_, _, cx| entity.update(cx, |this, cx| this.refresh_scheduled(cx))
        });
        actions = actions.child(refresh_button).child(
            Tabs::new("upcoming-views")
                .tab(copy::UPCOMING)
                .tab(copy::PAST)
                .selected(view.index())
                .on_select({
                    let entity = entity.clone();
                    move |index, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.upcoming_view = UpcomingView::from_index(index);
                            cx.notify();
                        })
                    }
                }),
        );
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .min_w(px(0.))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .id("upcoming-header-title")
                            .role(gpui::Role::Heading)
                            .aria_label(title)
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(t.foreground))
                            .child(title),
                    )
                    .child(
                        div()
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child(static_text_with_id(
                                "upcoming-description-text",
                                description,
                            )),
                    ),
            )
            .child(actions);

        let mut page = div().flex().flex_col().gap(px(16.)).child(header);
        if let Some(error) = &state.error {
            page = page.child(
                Alert::new("upcoming-error")
                    .variant(AlertVariant::Destructive)
                    .title(error.clone()),
            );
        }
        if !state.loaded {
            return page
                .child(
                    div()
                        .id("upcoming-loading-status")
                        .role(gpui::Role::Status)
                        .aria_label("Loading upcoming streams…")
                        .w_full()
                        .child(Skeleton::new("upcoming-loading").w_full().h(px(80.))),
                )
                .into_any_element();
        }
        let sections = scheduled::sections(&state.events, state.capabilities.as_ref(), view.past());
        for section in &sections {
            page = page.child(self.provider_section(section, state, t, cx));
        }
        page.into_any_element()
    }

    pub(super) fn refresh_scheduled(&mut self, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if let Some(ov) = self.smoke_upcoming.as_mut() {
            ov.actions.push("refresh".to_string());
            ov.state.last_checked_at = Some(chrono::Utc::now().to_rfc3339());
            cx.notify();
            return;
        }
        let _ = cx;
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.refresh_scheduled().await;
        });
    }

    /// One platform's streams (`ProviderSection`): its mark, name, count and
    /// Schedule button; why scheduling is off; the rows or the empty line.
    fn provider_section(
        &self,
        section: &Section,
        state: &ScheduledState,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let past = self.upcoming_view.past();
        let label = scheduled::provider_label(&section.provider);
        let noun = scheduled::provider_noun(&section.provider);
        let entity = cx.entity();
        let mut head = div()
            .flex()
            .min_h(px(28.))
            .items_center()
            .gap(px(8.))
            .child(crate::screens::platform_glyph(&section.provider))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "scheduled-{}-heading",
                        section.provider
                    )))
                    .role(gpui::Role::Heading)
                    .aria_label(label)
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hsla(t.foreground))
                    .child(label),
            );
        if !section.events.is_empty() {
            head = head.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("scheduled-{}-count", section.provider)),
                        section.events.len().to_string(),
                    )),
            );
        }
        if !past {
            let provider = section.provider.clone();
            let trigger_focus = if section.provider == "x" {
                self.schedule_x_focus.clone()
            } else {
                self.schedule_youtube_focus.clone()
            };
            head = head.child(div().flex_1()).child(
                Button::new(format!("schedule-on-{}", section.provider))
                    .label(copy::schedule_on(label))
                    .variant(ButtonVariant::Outline)
                    .track_focus(&trigger_focus)
                    .on_click(move |_, window, cx| {
                        let trigger_focus = trigger_focus.clone();
                        entity.update(cx, |this, cx| {
                            this.open_schedule(
                                provider.clone(),
                                None,
                                Some(trigger_focus),
                                window,
                                cx,
                            );
                        });
                    }),
            );
        }
        let mut column = div()
            .id(SharedString::from(format!(
                "scheduled-{}-section",
                section.provider
            )))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(head);
        if !past
            && !section.available
            && let Some(reason) = &section.reason
        {
            column = column.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("scheduled-{}-unavailable", section.provider)),
                        copy::drafts_stay(reason),
                    )),
            );
        }
        if section.events.is_empty() {
            let line = if past {
                copy::none_past(label, noun)
            } else {
                copy::none_upcoming(label, noun)
            };
            return column
                .child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("scheduled-{}-empty", section.provider)),
                            line,
                        )),
                )
                .into_any_element();
        }
        let mut list = GroupedList::new().padded_rows(true);
        for event in &section.events {
            let pending = state.pending.contains(&event.id);
            list = list.item(self.event_row(event, pending, section.available, t, cx));
        }
        column.child(list).into_any_element()
    }

    /// One saved stream (`EventRow`): its picture tile, title and state,
    /// where and when it airs, the repair line, the pending line and its
    /// actions: the one primary, Retry thumbnail, and the rest behind ⋯.
    fn event_row(
        &self,
        event: &Event,
        pending: bool,
        provider_available: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let provider = event.provider().to_string();
        let label = scheduled::provider_label(&provider);
        let noun = scheduled::provider_noun(&provider);
        let title = event.requested.title.clone();
        #[cfg(debug_assertions)]
        let session_active = self.studio.scheduled_go_live_locked()
            || self
                .smoke_upcoming
                .as_ref()
                .is_some_and(|ov| ov.session_active);
        #[cfg(not(debug_assertions))]
        let session_active = self.studio.scheduled_go_live_locked();
        let repair = scheduled::start_repair(event);

        // The tile: the event's managed thumbnail when present on disk,
        // otherwise the platform's mark (P849).
        let thumb_path = event
            .requested
            .thumbnail_asset_id
            .as_deref()
            .and_then(|asset_id| {
                #[cfg(debug_assertions)]
                super::thumbnail::ensure_smoke_thumbnail_fixture(&self.user_data_dir, asset_id);
                super::thumbnail::scheduled_thumbnail_path(&self.user_data_dir, asset_id)
            });
        let tile = if let Some(path) = thumb_path {
            div()
                .id(SharedString::from(format!("event-thumb-{}", event.id)))
                .role(gpui::Role::Image)
                .aria_label(copy::THUMBNAIL_ALT)
                .flex_none()
                .w(px(80.))
                .h(px(45.))
                .overflow_hidden()
                .rounded(px(radius::CHIP))
                .bg(hsla(with_alpha(t.foreground, 0.05)))
                .child(
                    img(thumbnail(path, THUMB_EDGE))
                        .w(px(80.))
                        .h(px(45.))
                        .object_fit(ObjectFit::Cover),
                )
        } else {
            div()
                .id(SharedString::from(format!("event-thumb-{}", event.id)))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(80.))
                .h(px(45.))
                .rounded(px(radius::CHIP))
                .bg(hsla(with_alpha(t.foreground, 0.05)))
                .child(crate::screens::platform_glyph(&provider))
        };

        let chip = match scheduled::lifecycle_chip(event) {
            Chip::Tag(text) => Badge::new(text).variant(BadgeVariant::Outline),
            Chip::Live(text) => Badge::new(text).variant(BadgeVariant::Live),
            Chip::Status(text, "good") => Badge::new(text).variant(BadgeVariant::Success),
            Chip::Status(text, "warn") => Badge::new(text).variant(BadgeVariant::Warning),
            Chip::Status(text, _) => Badge::new(text).variant(BadgeVariant::Neutral),
        };
        let mut headline = div()
            .flex()
            .min_w(px(0.))
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(t.foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("event-title-{}", event.id)),
                        title.clone(),
                    )),
            )
            .child(chip);
        if let Some(privacy) = scheduled::privacy_label(event) {
            headline = headline.child(Badge::new(privacy).variant(BadgeVariant::Outline));
        }

        // The account and the time; the last platform check on hover.
        // The time is what the row is for: a long account name gives way to
        // it (Electron truncates the whole line, the time included).
        let mut meta = div()
            .id(SharedString::from(format!("event-meta-{}", event.id)))
            .role(gpui::Role::Group)
            .flex()
            .min_w(px(0.))
            .items_center()
            .type_scale(text::META)
            .text_color(hsla(t.muted_foreground))
            .child(div().min_w(px(0.)).truncate().child(static_text_with_id(
                SharedString::from(format!("event-account-{}", event.id)),
                event.account_label.clone(),
            )))
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .child(static_text_with_id(
                        SharedString::from(format!("event-when-{}", event.id)),
                        format!(" · {}", scheduled::when_label(event)),
                    )),
            );
        if let Some(synced) = event.last_synced_at.as_deref() {
            let checked = copy::last_checked_at(&scheduled::local_date_time(synced));
            meta = meta
                .aria_description(checked.clone())
                .tooltip(tooltip(checked));
        }

        let mut body = div()
            .min_w(px(0.))
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(headline)
            .child(meta);
        let saved_error = event.error.as_ref().map(|error| error.message.clone());
        if let (Some(error), None) = (&saved_error, &repair) {
            let prefix = if event.thumbnail_state.as_deref() == Some("error") {
                copy::THUMBNAIL_UPLOAD_FAILED
            } else {
                ""
            };
            body = body.child(
                Alert::new(SharedString::from(format!("event-error-{}", event.id)))
                    .variant(AlertVariant::Destructive)
                    .title(format!("{prefix}{error}")),
            );
        }
        if let Some(repair) = &repair {
            body = body.child(self.repair_line(event, repair, saved_error, pending, t, cx));
        } else if let Some(error) = self.repairs.get(&event.id).and_then(|ui| ui.error.clone()) {
            // A Recover that could not even list its candidates.
            body = body.child(
                Alert::new(SharedString::from(format!(
                    "event-action-error-{}",
                    event.id
                )))
                .variant(AlertVariant::Destructive)
                .title(error),
            );
        }
        if event.operation_state.as_deref() == Some("pending") {
            let updating = copy::updating(noun);
            body = body.child(
                div()
                    .id(SharedString::from(format!("event-updating-{}", event.id)))
                    .role(gpui::Role::Status)
                    .aria_label(updating.clone())
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("event-updating-text-{}", event.id)),
                        updating,
                    )),
            );
        }

        let mut actions = div().flex().flex_none().items_center().gap(px(4.));
        if event.thumbnail_state.as_deref() == Some("error") {
            let event = event.clone();
            let entity = entity.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("retry-thumbnail-{}", event.id)))
                    .label(copy::RETRY_THUMBNAIL)
                    .variant(ButtonVariant::Outline)
                    .disabled(pending)
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| this.event_action("schedule", &event, cx))
                    }),
            );
        }
        if scheduled::needs_recovery(event) {
            let event = event.clone();
            let entity = entity.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("recover-{}", event.id)))
                    .label(copy::RECOVER)
                    .variant(ButtonVariant::Outline)
                    .disabled(pending)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.recover_event(event.clone(), window, cx))
                    }),
            );
        } else if event.lifecycle == "scheduled" {
            // The session lock covers Upcoming too (D-13), and says so.
            let locked = session_active || pending || event.preparation.is_some();
            let event = event.clone();
            let entity = entity.clone();
            let mut button =
                Button::new(SharedString::from(format!("use-for-go-live-{}", event.id)))
                    .label(USE_FOR_GO_LIVE_LABEL)
                    .variant(ButtonVariant::Secondary)
                    .disabled(locked)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.start_event(event.clone(), window, cx))
                    });
            if session_active {
                button = button
                    .accessibility_description(SESSION_LOCK_REASON)
                    .tooltip(SESSION_LOCK_REASON);
            }
            actions = actions.child(button);
        } else if event.lifecycle == "draft" {
            let event = event.clone();
            let entity = entity.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("schedule-draft-{}", event.id)))
                    .label(copy::SCHEDULE)
                    .accessibility_label(copy::schedule_draft_on(label))
                    .variant(ButtonVariant::Outline)
                    .disabled(!provider_available || pending)
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| this.event_action("schedule", &event, cx))
                    }),
            );
        }
        let items = self.event_menu(event, pending, label, noun, cx);
        if !items.is_empty() {
            actions = actions.child(
                KebabMenu::new(
                    SharedString::from(format!("event-menu-{}", event.id)),
                    items,
                )
                .label(copy::more_actions(&title)),
            );
        }

        div()
            .id(SharedString::from(format!("event-{}", event.id)))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(size::GUTTER - 4.))
            .py(px(10.))
            .child(tile)
            .child(body)
            .child(actions)
            .into_any_element()
    }

    /// The ⋯ menu (`EventRow`'s `menu`): Edit…, Duplicate, Copy link, Open on
    /// the platform, then Cancel (an event) or Move to Past (a draft).
    fn event_menu(
        &self,
        event: &Event,
        pending: bool,
        label: &str,
        noun: &str,
        cx: &mut Context<Self>,
    ) -> Vec<KebabMenuItem> {
        let entity = cx.entity();
        let editable = scheduled::can_edit(event);
        let mut items = Vec::new();
        if editable {
            let (edit_event, edit_entity) = (event.clone(), entity.clone());
            items.push(
                KebabMenuItem::new("edit", copy::EDIT, move |window, cx| {
                    let provider = edit_event.provider().to_string();
                    edit_entity.update(cx, |this, cx| {
                        this.open_schedule(provider, Some(edit_event.clone()), None, window, cx)
                    });
                })
                .icon(|c| icon(IconName::PencilSimple, 16., c))
                .disabled(pending),
            );
            let (event, entity) = (event.clone(), entity.clone());
            items.push(
                KebabMenuItem::new("duplicate", copy::DUPLICATE, move |_, cx| {
                    entity.update(cx, |this, cx| this.event_action("duplicate", &event, cx));
                })
                .icon(|c| icon(IconName::Copy, 16., c))
                .disabled(pending),
            );
        }
        if let Some(url) = event.watch_url.clone() {
            let copied = url.clone();
            items.push(
                KebabMenuItem::new("copy-link", copy::COPY_LINK, move |_, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()));
                })
                .icon(|c| icon(IconName::LinkSimple, 16., c)),
            );
            items.push(
                KebabMenuItem::new("open", copy::open_on(label), move |_, cx| {
                    crate::app::menus::open_url_or_capture(&url, cx);
                })
                .icon(|c| icon(IconName::ArrowSquareOut, 16., c)),
            );
        }
        if editable {
            // A draft only moves to Past (nothing is deleted), so it says so.
            let words = if event.provider_event_id.is_some() {
                copy::cancel_noun(noun)
            } else {
                copy::MOVE_TO_PAST.to_string()
            };
            let destructive = event.provider_event_id.is_some();
            let (event, entity) = (event.clone(), entity.clone());
            let mut item = KebabMenuItem::new("cancel", words, move |window, cx| {
                entity.update(cx, |this, cx| this.ask_cancel(event.clone(), window, cx))
            })
            .destructive(destructive)
            .disabled(pending);
            if destructive {
                item = item.icon(|c| icon(IconName::Trash, 16., c));
            }
            items.push(item);
        }
        items
    }

    /// `StartRepairLine`: the warning line, its button ("Fix time" or
    /// "Edit…"), and the refusal of the last Fix time.
    fn repair_line(
        &self,
        event: &Event,
        repair: &StartRepair,
        saved_error: Option<String>,
        pending: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let ui = self.repairs.get(&event.id).cloned().unwrap_or_default();
        let error = ui.error.clone().or(saved_error);
        let action = repair.action;
        let button_id = SharedString::from(format!("repair-{}", event.id));
        let event_id = event.id.clone();
        let event = event.clone();
        let button_label = match action {
            RepairAction::Fix => "Fix time",
            RepairAction::Edit => copy::EDIT,
        };
        let mut button = Button::new(button_id)
            .size(ButtonSize::Xs)
            .variant(ButtonVariant::Outline)
            .disabled(pending || ui.fixing)
            .on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| match action {
                    RepairAction::Edit => this.open_schedule(
                        event.provider().to_string(),
                        Some(event.clone()),
                        None,
                        window,
                        cx,
                    ),
                    RepairAction::Fix => this.fix_time(event.clone(), cx),
                })
            });
        if ui.fixing && matches!(action, RepairAction::Fix) {
            button = button
                .accessibility_label(button_label)
                .child(
                    Spinner::new(SharedString::from(format!("repair-fixing-{event_id}")))
                        .size(12.)
                        .hidden(true),
                )
                .child(button_label);
        } else {
            button = button.label(button_label);
        }
        let line = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(IconName::WarningFill, 14., hsla(t.warning)))
            .child(
                div()
                    .min_w(px(0.))
                    .flex_1()
                    .type_scale(text::META)
                    .text_color(hsla(t.foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("repair-line-{event_id}")),
                        repair.line.clone(),
                    )),
            )
            .child(button);
        let mut column = div().flex().flex_col().gap(px(4.)).child(line);
        if let Some(error) = error {
            column = column.child(
                div()
                    .id(SharedString::from(format!("repair-error-{event_id}")))
                    .role(gpui::Role::Alert)
                    .aria_label(error.clone())
                    .type_scale(text::META)
                    .text_color(hsla(t.destructive))
                    .child(static_text_with_id(
                        SharedString::from(format!("repair-error-text-{event_id}")),
                        error,
                    )),
            );
        }
        column.into_any_element()
    }

    /// An action on one event at its saved revision (`perform`).
    pub(super) fn event_action(&mut self, action: &str, event: &Event, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if let Some(ov) = self.smoke_upcoming.as_mut() {
            ov.actions.push(format!("{action}:{}", event.id));
            match action {
                "schedule" => {
                    if let Some(row) = ov.state.events.iter_mut().find(|e| e.id == event.id) {
                        if row.thumbnail_state.as_deref() == Some("error") {
                            row.thumbnail_state = Some("uploaded".to_string());
                            row.error = None;
                        } else if row.lifecycle == "draft" {
                            row.lifecycle = "scheduled".to_string();
                            if row.provider_event_id.is_none() {
                                row.provider_event_id = Some(format!("prov-{}", row.id));
                            }
                            if row.watch_url.is_none() {
                                row.watch_url = Some(format!(
                                    "https://studio.youtube.com/video/prov-{}/livestreaming",
                                    row.id
                                ));
                            }
                        }
                    }
                }
                "duplicate" => {
                    if let Some(source) = ov.state.events.iter().find(|e| e.id == event.id).cloned()
                    {
                        let mut copy = source;
                        copy.id = format!("{}-copy", copy.id);
                        copy.lifecycle = "draft".to_string();
                        copy.provider_event_id = None;
                        copy.watch_url = None;
                        copy.create_uncertain = false;
                        copy.preparation = None;
                        copy.operation_state = Some("idle".to_string());
                        copy.error = None;
                        copy.requested.title = format!("{} (Copy)", copy.requested.title);
                        ov.state.events.push(copy);
                    }
                }
                "recover" => {
                    if let Some(row) = ov.state.events.iter_mut().find(|e| e.id == event.id) {
                        row.create_uncertain = false;
                        row.preparation = None;
                        row.operation_state = Some("idle".to_string());
                        row.error = None;
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        let _ = cx;
        let studio = self.studio.clone();
        let action = action.to_string();
        let params = serde_json::json!({
            "eventId": event.id,
            "expectedRevision": event.revision,
        });
        self.runtime.spawn(async move {
            let _ = studio.scheduled_mutate(&action, params).await;
        });
    }

    /// Fix time: the saved metadata sent again, through the scheduled update.
    fn fix_time(&mut self, event: Event, cx: &mut Context<Self>) {
        let id = event.id.clone();
        #[cfg(debug_assertions)]
        if let Some(ov) = self.smoke_upcoming.as_mut() {
            ov.actions.push(format!("fix-time:{id}"));
            if let Some(row) = ov.state.events.iter_mut().find(|e| e.id == id) {
                row.times = None;
                row.error = None;
            }
            self.repairs.remove(&id);
            cx.notify();
            return;
        }
        if self.repairs.get(&id).is_some_and(|ui| ui.fixing) {
            return;
        }
        self.repairs.insert(
            id.clone(),
            RepairUi {
                fixing: true,
                error: None,
            },
        );
        cx.notify();
        let studio = self.studio.clone();
        let params = scheduled::start_repair_params(&event);
        // Inline: the row shows the failure, in the streamer's words, and the
        // page's alert stays clear.
        let job = self.runtime.spawn(async move {
            studio
                .scheduled_mutate_inline("update", params, "fix", "the time")
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let error = match result {
                Ok(Ok(_)) => None,
                Ok(Err(words)) => Some(words),
                Err(_) => Some("Couldn't fix the time.".to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.repairs.insert(
                    id,
                    RepairUi {
                        fixing: false,
                        error,
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }
}
