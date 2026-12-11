//! Ready to go live checklist (`ReadyToGoLive`, P766–P776).

use gpui::{AnyElement, Context, Role, SharedString, Window, div, prelude::*, px};
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::plan;
use videorc_app_core::livestream::ready::{
    self, LiveInput, ReadyInput, ReadyRow, ReadyView, RowState,
};
use videorc_app_core::livestream::targets;
use videorc_app_core::nav::PageId;
use videorc_app_core::studio::health_page;
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::navigable_row::NavigableRow;
use videorc_kit::panel_section::PanelSection;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{size, text};

use super::{DestinationsPanel, OpenPage};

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
        // `liveOutputActive` (`isSessionActive && streamEnabled`): on air,
        // the check row becomes the stream's, quiet while healthy (P772).
        let telemetry = self.studio.telemetry_now();
        let no_stats = serde_json::Value::Null;
        let live = (snapshot.session.is_session_active() && stream_enabled).then(|| LiveInput {
            stats: telemetry.diagnostics.as_ref().unwrap_or(&no_stats),
            stream_health: telemetry.stream_health.as_ref(),
            stream_targets: &telemetry.stream_targets,
            drops: telemetry.recent_drops(std::time::Instant::now()),
            now: chrono::Utc::now(),
        });
        ready::ready_view(&ReadyInput {
            targets: &targets,
            platforms: &platforms,
            plan: &stream_plan,
            record_enabled,
            stream_enabled,
            recording: &recording,
            ffmpeg_ready: ready::ffmpeg_ready(snapshot.health.backend.as_ref()),
            topology: &details.topology,
            profile_blocking: None,
            captions: ready::captions_input(capture, health_page::current_platform()),
            recording_matches_stream: false,
            live,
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
        for row in &view.rows {
            list = if row.state == RowState::Nav {
                // `NavigableRow` (FFmpeg · Missing): the row is the button
                // that goes where FFmpeg is fixed, Health (D-24). A grouped
                // row, flush in the list as Captions' rows are.
                let entity = entity.clone();
                list.row(
                    NavigableRow::new(
                        ready_row_id(&row.label),
                        row.label.clone(),
                        row.detail.clone(),
                    )
                    .icon(icon(IconName::WarningCircle, 16., hsla(t.muted_foreground)))
                    .on_navigate(move |_, _, cx| {
                        entity.update(cx, |_, cx| cx.emit(OpenPage(PageId::Diagnostics)))
                    }),
                )
            } else {
                list.item(ready_row(row, t))
            };
        }
        for (target_id, line) in &view.not_ready {
            let id = target_id.clone();
            let entity = entity.clone();
            list = list.item(
                // Indented under Destinations (`pl-6`), past the glyph column.
                ListRow::new(format!("ready-nav-{target_id}"), line.clone())
                    .leading(div().size(px(16.)))
                    .child(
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
                ListRow::new("ready-retry", "Output check failed")
                    .leading(div().size(px(16.)))
                    .child(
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

/// A checklist row's stable id, from its label: `ready-row-captions`,
/// `ready-row-ffmpeg` (the ui-driver finds a row by it).
fn ready_row_id(label: &str) -> String {
    format!("ready-row-{}", label.to_lowercase().replace(' ', "-"))
}

/// What a screen reader says for a checklist row: its label and its words,
/// as `NavigableRow` speaks them ("Captions, Need 30 fps or less").
fn ready_row_name(row: &ReadyRow) -> String {
    if row.detail.is_empty() {
        row.label.clone()
    } else {
        format!("{}, {}", row.label, row.detail)
    }
}

/// The widest a row's detail grows before it wraps, so a long one ("Not
/// checked yet. Go Live checks it first.") never cuts its label short.
const DETAIL_MAX_WIDTH: f32 = 200.;

fn ready_row(row: &ReadyRow, t: &videorc_kit::tokens::Theme) -> impl IntoElement {
    let id = ready_row_id(&row.label);
    // `ChecklistRow` / `InfoRow`: the state glyph (or the same 16 px of room)
    // leads, the label keeps its width, and the detail sits on the right in
    // small secondary words, wrapping rather than cutting the label short.
    // The glyph goes in the leading slot (no 20 px tile), so the label lines
    // up with the FFmpeg row's (`NavigableRow`: 16 px icon, 10 px gap).
    let glyph = match row.state {
        RowState::Ok => icon(IconName::CheckCircleFill, 16., hsla(t.primary)).into_any_element(),
        RowState::Pending | RowState::Nav => {
            icon(IconName::WarningCircle, 16., hsla(t.muted_foreground)).into_any_element()
        }
        RowState::Info => div().size(px(16.)).into_any_element(),
    };
    let list_row = ListRow::new(id.clone(), row.label.clone())
        .auto_height(true)
        .leading(glyph)
        .meta_element(
            div()
                .max_w(px(DETAIL_MAX_WIDTH))
                .text_right()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(row.detail.clone()),
        );
    let mut block = div()
        .id(SharedString::from(format!("{id}/group")))
        .role(gpui::Role::Group)
        .aria_label(SharedString::from(ready_row_name(row)))
        .child(list_row);
    if !row.hint.is_empty() || !row.lines.is_empty() {
        // `checklist-row-description`: each sentence is its own node, so a
        // screen reader (and the ui-driver) reads it.
        // Under the label, past the glyph column (Electron's `pl-6`): the
        // row's 12 px inset, the 16 px glyph and its 10 px gap.
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .pl(px(12. + 16. + 10.))
            .pr(px(12.))
            .pb(px(8.));
        for (index, line) in std::iter::once(&row.hint)
            .filter(|hint| !hint.is_empty())
            .chain(row.lines.iter())
            .enumerate()
        {
            body = body.child(
                div()
                    .id(SharedString::from(format!("{id}/line-{index}")))
                    .role(gpui::Role::Label)
                    .aria_label(SharedString::from(line.clone()))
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

    fn row(label: &str, detail: &str, state: RowState) -> ReadyRow {
        ReadyRow {
            label: label.into(),
            detail: detail.into(),
            hint: String::new(),
            lines: Vec::new(),
            state,
        }
    }

    /// P774/P776: the rows the ui-driver proves are found by a stable id and
    /// a spoken name that carries their words.
    #[test]
    fn the_captions_and_ffmpeg_rows_have_stable_ids_and_names() {
        assert_eq!(ready_row_id("Captions"), "ready-row-captions");
        assert_eq!(ready_row_id("FFmpeg"), "ready-row-ffmpeg");
        assert_eq!(ready_row_id("Upload needed"), "ready-row-upload-needed");
        assert_eq!(
            ready_row_name(&row("Captions", "Need 30 fps or less", RowState::Pending)),
            "Captions, Need 30 fps or less"
        );
        assert_eq!(
            ready_row_name(&row("Captions", "", RowState::Ok)),
            "Captions"
        );
    }
}
