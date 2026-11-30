//! Library -> Cloud -> Separate files (P1371-P1372, from Electron's
//! `library-cloud-iso.tsx`): per-guest ISO files under a cloud take row,
//! with "Import separate files"/"Import again", "Cancel", badges
//! ("Partial", "Overlaps", "Layout unknown"), "Open in Library", and a
//! status dot per file.

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use videorc_app_core::format::format_bytes;
use videorc_kit::{
    badge::{Badge, BadgeVariant},
    button::{Button, ButtonSize, ButtonVariant},
    label::static_text_with_id,
    list_row::{GroupedList, ListRow},
    status_dot::{StatusDot, StatusTone},
    theme::{TypeScale, hsla},
    tokens::text,
};

use super::LibraryScreen;

pub const TITLE: &str = "Separate files";
#[cfg(any(test, debug_assertions))]
pub const IMPORT: &str = "Import separate files";
#[cfg(any(test, debug_assertions))]
pub const IMPORT_AGAIN: &str = "Import again";
pub const CANCEL: &str = "Cancel";
pub const OPEN_IN_LIBRARY: &str = "Open in Library";
pub const PARTIAL: &str = "Partial";
pub const OVERLAPS: &str = "Overlaps";
pub const LAYOUT_UNKNOWN: &str = "Layout unknown";
pub const UNAVAILABLE: &str = "Separate files couldn't be listed. Refresh to try again.";

/// One guest/host ISO file row under a cloud take.
#[derive(Debug, Clone, PartialEq)]
pub struct IsoFileRow {
    pub entry_id: String,
    pub title: String,
    pub context: String,
    pub bytes: Option<f64>,
    pub partial: bool,
    pub overlap: bool,
    pub layout_unknown: bool,
    pub status_label: Option<String>,
    pub status_tone: StatusTone,
    pub local_session_id: Option<String>,
    pub unavailable: Option<String>,
}

/// One cloud take's separate-files block.
#[derive(Debug, Clone, PartialEq)]
pub struct IsoTakeView {
    pub take_id: String,
    pub running: bool,
    pub job_id: Option<String>,
    pub action_label: String,
    pub rows: Option<Vec<IsoFileRow>>,
}

#[cfg(any(test, debug_assertions))]
pub fn parse_status_tone(tone: Option<&str>) -> StatusTone {
    match tone {
        Some("ok" | "good") => StatusTone::Good,
        Some("warn" | "warning") => StatusTone::Warn,
        Some("error" | "bad") => StatusTone::Error,
        Some("active" | "live") => StatusTone::Live,
        _ => StatusTone::Neutral,
    }
}

#[cfg(any(test, debug_assertions))]
pub fn iso_action_label(has_imported: bool) -> &'static str {
    if has_imported { IMPORT_AGAIN } else { IMPORT }
}

/// A host camera file with `layout_unknown` never links to Library.
pub fn iso_openable_session(row: &IsoFileRow) -> Option<&str> {
    if row.layout_unknown {
        return None;
    }
    row.local_session_id.as_deref().filter(|id| !id.is_empty())
}

#[cfg(debug_assertions)]
pub fn from_seed(seed: &videorc_app_core::studio::cloud_clips::SmokeIsoTakeSeed) -> IsoTakeView {
    let rows = seed.rows.as_ref().map(|rows| {
        rows.iter()
            .map(|row| IsoFileRow {
                entry_id: row.entry_id.clone(),
                title: row.title.clone(),
                context: row.context.clone(),
                bytes: row.bytes,
                partial: row.partial,
                overlap: row.overlap,
                layout_unknown: row.layout_unknown,
                status_label: row.status_label.clone(),
                status_tone: parse_status_tone(row.status_tone.as_deref()),
                local_session_id: row.local_session_id.clone(),
                unavailable: row.unavailable.clone(),
            })
            .collect::<Vec<_>>()
    });
    let has_imported = rows
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|r| r.local_session_id.is_some()));
    IsoTakeView {
        take_id: seed.take_id.clone(),
        running: seed.running,
        job_id: seed.job_id.clone(),
        action_label: seed
            .action_label
            .clone()
            .unwrap_or_else(|| iso_action_label(has_imported).to_string()),
        rows,
    }
}

impl LibraryScreen {
    pub(super) fn iso_import_take(&mut self, take_id: String, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if let Some(seed) = self.smoke_cloud_seed.as_mut() {
            if let Some(take) = seed
                .iso_takes
                .iter_mut()
                .find(|take| take.take_id == take_id)
            {
                take.running = true;
                take.job_id = Some(format!("smoke-iso-job-{take_id}"));
            }
            cx.notify();
            return;
        }
        if !self.core.data().online {
            return;
        }
        let backend = self.studio.backend().clone();
        self.task(
            async move {
                backend
                    .request("cloud.iso.import", serde_json::json!({ "takeId": take_id }))
                    .await
                    .map(drop)
                    .map_err(|_| "Couldn't import the separate files.".into())
            },
            |this, result, _| {
                this.message = result.err();
            },
            cx,
        );
    }

    pub(super) fn iso_cancel_import(
        &mut self,
        take_id: String,
        job_id: String,
        cx: &mut Context<Self>,
    ) {
        #[cfg(debug_assertions)]
        if let Some(seed) = self.smoke_cloud_seed.as_mut() {
            if let Some(take) = seed
                .iso_takes
                .iter_mut()
                .find(|take| take.take_id == take_id)
            {
                take.running = false;
                take.action_label = Some(IMPORT_AGAIN.to_string());
            }
            cx.notify();
            return;
        }
        let _ = take_id;
        if !self.core.data().online {
            return;
        }
        let backend = self.studio.backend().clone();
        self.task(
            async move {
                backend
                    .request(
                        "cloud.iso.import.cancel",
                        serde_json::json!({ "jobId": job_id }),
                    )
                    .await
                    .map(drop)
                    .map_err(|_| "Couldn't cancel the import.".into())
            },
            |this, result, _| {
                this.message = result.err();
            },
            cx,
        );
    }

    pub(super) fn separate_files_section(
        &self,
        take: &IsoTakeView,
        online: bool,
        t: &videorc_kit::tokens::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let take_id = take.take_id.clone();
        let action_btn = if take.running {
            let job_id = take.job_id.clone().unwrap_or_else(|| take_id.clone());
            Button::new(SharedString::from(format!("cloud-iso-cancel-{take_id}")))
                .label(CANCEL)
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Xs)
                .disabled(!online)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.iso_cancel_import(take_id.clone(), job_id.clone(), cx);
                }))
        } else {
            Button::new(SharedString::from(format!("cloud-iso-import-{take_id}")))
                .label(take.action_label.clone())
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Xs)
                .disabled(!online || take.rows.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.iso_import_take(take_id.clone(), cx);
                }))
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("cloud-iso-heading-{}", take.take_id)),
                        TITLE,
                    )),
            )
            .child(action_btn);

        let mut block = div()
            .id(SharedString::from(format!("cloud-iso-{}", take.take_id)))
            .role(gpui::Role::Group)
            .aria_label(TITLE)
            .flex()
            .flex_col()
            .gap(px(6.))
            .pl(px(16.))
            .pr(px(12.))
            .pt(px(6.))
            .pb(px(8.))
            .child(header);

        match &take.rows {
            None => {
                block = block.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("cloud-iso-unavailable-{}", take.take_id)),
                            UNAVAILABLE,
                        )),
                );
            }
            Some(rows) => {
                let mut list = GroupedList::new().accessibility_label(TITLE);
                for row in rows {
                    let meta = row
                        .bytes
                        .map(|bytes| format_bytes(Some(bytes)))
                        .unwrap_or_default();
                    let mut line = ListRow::new(
                        SharedString::from(format!(
                            "cloud-iso-file-{}-{}",
                            take.take_id, row.entry_id
                        )),
                        row.title.clone(),
                    )
                    .context(row.context.clone());
                    if !meta.is_empty() {
                        line = line.meta(meta);
                    }
                    if row.partial {
                        line = line.child(Badge::new(PARTIAL).variant(BadgeVariant::Outline));
                    }
                    if row.overlap {
                        line = line.child(Badge::new(OVERLAPS).variant(BadgeVariant::Outline));
                    }
                    if row.layout_unknown {
                        line =
                            line.child(Badge::new(LAYOUT_UNKNOWN).variant(BadgeVariant::Outline));
                    }
                    if let Some(session_id) = iso_openable_session(row) {
                        let session_id = session_id.to_string();
                        line = line.child(
                            Button::new(SharedString::from(format!(
                                "cloud-iso-open-{}-{}",
                                take.take_id, row.entry_id
                            )))
                            .label(OPEN_IN_LIBRARY)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.cloud_shown = false;
                                    this.core.cloud_view_shown(false);
                                    this.focus_session(Some(&session_id), window, cx);
                                },
                            )),
                        );
                    } else if let Some(status) = &row.status_label {
                        line = line.child(
                            div()
                                .id(SharedString::from(format!(
                                    "cloud-iso-status-{}-{}",
                                    take.take_id, row.entry_id
                                )))
                                .role(gpui::Role::Group)
                                .aria_label(status.clone())
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .type_scale(text::META)
                                .text_color(hsla(t.muted_foreground))
                                .child(
                                    StatusDot::new(SharedString::from(format!(
                                        "cloud-iso-dot-{}-{}",
                                        take.take_id, row.entry_id
                                    )))
                                    .tone(row.status_tone),
                                )
                                .child(static_text_with_id(
                                    SharedString::from(format!(
                                        "cloud-iso-status-text-{}-{}",
                                        take.take_id, row.entry_id
                                    )),
                                    status.clone(),
                                )),
                        );
                    } else if let Some(note) = &row.unavailable {
                        line = line.child(
                            div()
                                .type_scale(text::META)
                                .text_color(hsla(t.muted_foreground))
                                .child(static_text_with_id(
                                    SharedString::from(format!(
                                        "cloud-iso-note-{}-{}",
                                        take.take_id, row.entry_id
                                    )),
                                    note.clone(),
                                )),
                        );
                    }
                    list = list.row(line);
                }
                block = block.child(list);
            }
        }

        block.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_unknown_never_opens_in_library() {
        let row = IsoFileRow {
            entry_id: "host-cam".into(),
            title: "Host camera".into(),
            context: "Camera".into(),
            bytes: Some(12_000_000.0),
            partial: false,
            overlap: false,
            layout_unknown: true,
            status_label: Some("Saved".into()),
            status_tone: StatusTone::Good,
            local_session_id: Some("session-1".into()),
            unavailable: None,
        };
        assert_eq!(iso_openable_session(&row), None);
    }

    #[test]
    fn guest_row_opens_local_session() {
        let row = IsoFileRow {
            entry_id: "guest-1".into(),
            title: "Guest camera".into(),
            context: "Camera".into(),
            bytes: Some(24_000_000.0),
            partial: true,
            overlap: false,
            layout_unknown: false,
            status_label: Some("Saved".into()),
            status_tone: StatusTone::Good,
            local_session_id: Some("session-2".into()),
            unavailable: None,
        };
        assert_eq!(iso_openable_session(&row), Some("session-2"));
        assert_eq!(iso_action_label(true), IMPORT_AGAIN);
        assert_eq!(iso_action_label(false), IMPORT);
    }

    #[test]
    fn tone_parser_maps_expected_values() {
        assert_eq!(parse_status_tone(Some("ok")), StatusTone::Good);
        assert_eq!(parse_status_tone(Some("warn")), StatusTone::Warn);
        assert_eq!(parse_status_tone(Some("error")), StatusTone::Error);
        assert_eq!(parse_status_tone(Some("active")), StatusTone::Live);
        assert_eq!(parse_status_tone(None), StatusTone::Neutral);
    }
}
