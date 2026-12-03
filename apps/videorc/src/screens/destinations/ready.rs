//! Ready to go live checklist (`ReadyToGoLive`, P766–P776).

use gpui::{AnyElement, Context, Role, SharedString, Window, div, prelude::*, px};
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::plan;
use videorc_app_core::livestream::ready::{self, ReadyInput, ReadyRow, ReadyView, RowState};
use videorc_app_core::livestream::targets;
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{size, text};

use super::DestinationsPanel;

impl DestinationsPanel {
    pub(super) fn build_ready(&self) -> ReadyView {
        let snapshot = self.studio.snapshot();
        let capture = &snapshot.settings.capture_doc;
        let platforms = self.studio.platforms_now();
        let details = self.studio.details_now();
        let targets = targets::targets(capture);
        let recording = plan::recording_video(capture);
        let stream_plan = plan::go_live_plan(capture, &recording, false);
        let stream_enabled = capture
            .get("streamEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let record_enabled = capture
            .get("recordEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        ready::ready_view(&ReadyInput {
            targets: &targets,
            platforms: &platforms,
            plan: &stream_plan,
            record_enabled,
            stream_enabled,
            recording: &recording,
            ffmpeg_ready: true,
            topology: &details.topology,
            profile_blocking: None,
            captions: None,
            recording_matches_stream: false,
            live: None,
            cloud: None,
        })
    }

    /// `videoProfileCompatibility`'s refusal or warning: a warning Alert in
    /// its own block above Output quality (`go-live-panel.tsx`), never
    /// coloured words.
    pub(super) fn compatibility_alert(
        &self,
        view: &ReadyView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let warning = view.warning.clone()?;
        let t = theme::current(window, cx).theme();
        Some(
            div()
                .p(px(size::GUTTER))
                .border_b_1()
                .border_color(hsla(t.border))
                .child(compatibility_warning(warning))
                .into_any_element(),
        )
    }

    pub(super) fn ready_section(
        &self,
        view: &ReadyView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::current(window, cx).theme();
        let entity = cx.entity();
        let section = PanelSection::new("destinations-ready")
            .title(page_copy::READY_TO_GO_LIVE)
            .last(true);

        let mut list = GroupedList::new();
        for (index, row) in view.rows.iter().enumerate() {
            list = list.item(ready_row(index, row, t));
        }
        for (target_id, line) in &view.not_ready {
            let id = target_id.clone();
            let entity = entity.clone();
            list = list.item(
                ListRow::new(format!("ready-nav-{target_id}"), line.clone()).child(
                    Button::new(format!("ready-open-{target_id}"))
                        .label("Open")
                        .variant(ButtonVariant::Outline)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |this, cx| this.open_destination(id.clone(), cx))
                        }),
                ),
            );
        }
        if view.retry {
            let entity = entity.clone();
            list = list.item(
                ListRow::new("ready-retry", "Output check failed").child(
                    Button::new("ready-retry-check")
                        .label("Retry")
                        .variant(ButtonVariant::Outline)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |this, _| this.retry_output_check())
                        }),
                ),
            );
        }

        section.child(list).into_any_element()
    }

    /// The readiness list's Open and a destination named by the Stream
    /// Manager (P691): its card opens, scrolls into view and takes focus.
    pub(crate) fn open_destination(&mut self, id: String, cx: &mut Context<Self>) {
        *self.reveal.borrow_mut() = Some(super::destination_card_id(&id).to_string());
        self.memory.expanded.insert(id, true);
        self.tab = super::DestinationsTab::Setup;
        self.rebuild(cx);
        cx.notify();
    }

    fn retry_output_check(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let snapshot = studio.snapshot();
            let capture = &snapshot.settings.capture_doc;
            let recording = plan::recording_video(capture);
            let stream_plan = plan::go_live_plan(capture, &recording, false);
            let params = ready::probe_params(&stream_plan, &recording, true, false);
            let _ = studio.check_stream_output(params, true).await;
        });
    }
}

fn compatibility_warning(warning: impl Into<SharedString>) -> Alert {
    Alert::new("destinations-compatibility")
        .variant(AlertVariant::Warning)
        .role(Role::Alert)
        .description(static_text_with_id(
            "destinations-compatibility-text",
            warning,
        ))
}

fn ready_row(index: usize, row: &ReadyRow, t: &videorc_kit::tokens::Theme) -> impl IntoElement {
    let badge = match row.state {
        RowState::Ok => Badge::new("Ready").variant(BadgeVariant::Success),
        RowState::Pending => Badge::new("Checking…").variant(BadgeVariant::Outline),
        RowState::Info => Badge::new(row.detail.clone()).variant(BadgeVariant::Outline),
        RowState::Nav => Badge::new("Needs attention").variant(BadgeVariant::Warning),
    };
    let mut block = div().child(
        ListRow::new(format!("ready-row-{index}"), row.label.clone())
            .context(if matches!(row.state, RowState::Info) {
                String::new()
            } else {
                row.detail.clone()
            })
            .child(badge),
    );
    if !row.hint.is_empty() || !row.lines.is_empty() {
        let mut body = div().flex().flex_col().gap(px(2.)).px(px(12.)).pb(px(8.));
        if !row.hint.is_empty() {
            body = body.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(row.hint.clone()),
            );
        }
        for line in &row.lines {
            body = body.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(line.clone()),
            );
        }
        block = block.child(body);
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};

    const WARNING: &str = "One destination needs a different video profile.";

    struct CompatibilityWarning;

    impl Render for CompatibilityWarning {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            compatibility_warning(WARNING)
        }
    }

    #[gpui::test]
    fn the_compatibility_alert_exposes_its_description(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let (_, window) = cx.add_window_view(|_, _| CompatibilityWarning);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree = parse_gpui_tree(&dump).unwrap();
        let alert = UiSelector {
            id: Some("destinations-compatibility".into()),
            ..Default::default()
        }
        .find(&tree)
        .unwrap();
        assert_eq!(alert.role, "alert");
        assert!(alert.label.is_empty());
        let words = UiSelector::label(WARNING).find(alert).unwrap();
        assert_eq!(words.role, "label");
    }
}
