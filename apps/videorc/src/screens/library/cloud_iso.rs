//! Library -> Cloud -> Separate files (P1371-P1372, from Electron's
//! `library-cloud-iso.tsx`): per-guest ISO files under a cloud take row,
//! with "Import separate files"/"Import again", "Cancel", badges
//! ("Partial", "Overlaps", "Layout unknown"), "Open in Library", and a
//! status dot per file.

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use videorc_app_core::format::format_bytes;
use videorc_app_core::guests::iso::{
    ISO_FOLDER_UNAVAILABLE, ISO_LAYOUT_UNKNOWN_NOTE, ISO_OVERLAP_NOTE, IsoImports, iso_file_word,
    iso_take_import, iso_take_import_summary,
};
use videorc_app_core::guests::view::Tone;
use videorc_app_core::library::cloud_iso::{
    CloudIsoTake, cancel_refusal_text, import_refusal_text, import_sentence,
};
use videorc_kit::{
    badge::{Badge, BadgeVariant},
    button::{Button, ButtonSize, ButtonVariant},
    label::static_text_with_id,
    list_row::{GroupedList, ListRow},
    status_dot::{StatusDot, StatusTone},
    theme::{TypeScale, hsla},
    tokens::text,
};
use videorc_protocol::cloud_source_iso::IsoDownloadState;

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
    /// The show the take belongs to: `cloud.iso.import` names it.
    pub show_id: String,
    pub take_id: String,
    pub running: bool,
    pub job_id: Option<String>,
    /// The Import button's words; None once every file is here.
    pub action_label: Option<String>,
    pub rows: Option<Vec<IsoFileRow>>,
}

/// `StatusDot`'s tone for a file's word.
fn status_tone(tone: Tone) -> StatusTone {
    match tone {
        Tone::Good => StatusTone::Good,
        Tone::Warn => StatusTone::Warn,
        Tone::Error => StatusTone::Error,
        Tone::Live => StatusTone::Live,
        Tone::Neutral => StatusTone::Neutral,
    }
}

/// `LibraryCloudIsoTake`: a take's rows with each file's local state, the
/// Import button's words and the running job (`isoTakeImportSummary`).
pub fn take_view(take: &CloudIsoTake, imports: &IsoImports) -> IsoTakeView {
    let state = iso_take_import(imports, &take.take_id);
    let summary = take
        .rows
        .as_ref()
        .map(|rows| iso_take_import_summary(rows, &state));
    let rows = take.rows.as_ref().map(|rows| {
        rows.iter()
            .map(|row| {
                let file = state.files.get(&row.entry_id);
                let word = iso_file_word(file, row.bytes);
                let imported = file.is_some_and(|file| file.state == IsoDownloadState::Complete);
                // A layout-unknown file is never opened as a picture.
                let local_session_id = (imported && !row.layout_unknown).then(|| {
                    file.and_then(|file| file.local_session_id.clone())
                        .unwrap_or_else(|| row.local_session_id.clone())
                });
                IsoFileRow {
                    entry_id: row.entry_id.clone(),
                    title: row.title.clone(),
                    context: row.context.clone().unwrap_or_default(),
                    bytes: row.bytes.map(|bytes| bytes as f64),
                    partial: row.partial,
                    overlap: row.overlap,
                    layout_unknown: row.layout_unknown,
                    status_label: word.as_ref().map(|word| word.label.clone()),
                    status_tone: word.map_or(StatusTone::Neutral, |word| status_tone(word.tone)),
                    local_session_id,
                    unavailable: row.unavailable.clone(),
                }
            })
            .collect()
    });
    IsoTakeView {
        show_id: take.show_id.clone(),
        take_id: take.take_id.clone(),
        running: summary.as_ref().is_some_and(|summary| summary.running),
        job_id: state.job_id.clone(),
        action_label: summary.and_then(|summary| summary.action.map(str::to_string)),
        rows,
    }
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
        show_id: String::new(),
        take_id: seed.take_id.clone(),
        running: seed.running,
        job_id: seed.job_id.clone(),
        action_label: Some(
            seed.action_label
                .clone()
                .unwrap_or_else(|| iso_action_label(has_imported).to_string()),
        ),
        rows,
    }
}

impl LibraryScreen {
    pub(super) fn iso_import_take(
        &mut self,
        show_id: String,
        take_id: String,
        cx: &mut Context<Self>,
    ) {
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
        if !self.core.data().online || show_id.is_empty() || take_id.is_empty() {
            return;
        }
        let core = self.core.clone();
        let files = self.files.clone();
        // Output's folder, as the capability the admin credential issues
        // (never a path), as Download on a cloud recording sends it.
        let folder = self
            .studio
            .snapshot()
            .recordings_folder
            .folder
            .map(|folder| folder.path);
        self.task(
            async move {
                let capability = match folder {
                    Some(folder) => {
                        let issued = match files.bootstrap() {
                            Ok(bootstrap) => videorc_app_core::resources::issue_capability(
                                &bootstrap,
                                &folder,
                                videorc_app_core::resources::capability::ResourceKind::OutputDirectory,
                                Default::default(),
                            )
                            .await
                            .ok(),
                            Err(_) => None,
                        };
                        let Some((_, issued)) = issued else {
                            core.cloud_iso_import_not_started(&take_id);
                            return Err(import_sentence(ISO_FOLDER_UNAVAILABLE));
                        };
                        Some(issued.capability_id)
                    }
                    None => None,
                };
                core.start_cloud_iso_import(&show_id, &take_id, capability.as_deref())
                    .await
                    .map_err(|error| import_refusal_text(&error))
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
        let core = self.core.clone();
        self.task(
            async move {
                core.cancel_cloud_iso_import(&job_id)
                    .await
                    .map_err(|error| cancel_refusal_text(&error))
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
        // Cancel while a job this window knows runs; Import (its words say
        // Starting… / Importing… while it runs) until every file is here.
        let mut actions = div().flex().items_center().gap(px(8.));
        if take.running
            && let Some(job_id) = take.job_id.clone()
        {
            let take_id = take_id.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("cloud-iso-cancel-{take_id}")))
                    .label(CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .disabled(!online)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.iso_cancel_import(take_id.clone(), job_id.clone(), cx);
                    })),
            );
        }
        if let Some(label) = take.action_label.clone() {
            let show_id = take.show_id.clone();
            let take_id = take_id.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("cloud-iso-import-{take_id}")))
                    .label(label)
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .disabled(!online || take.running || take.rows.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.iso_import_take(show_id.clone(), take_id.clone(), cx);
                    })),
            );
        }
        let action_btn = actions;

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
                let notes = [
                    (
                        rows.iter().any(|row| row.layout_unknown),
                        "layout",
                        ISO_LAYOUT_UNKNOWN_NOTE,
                    ),
                    (
                        rows.iter().any(|row| row.overlap),
                        "overlap",
                        ISO_OVERLAP_NOTE,
                    ),
                ];
                for (shown, key, note) in notes {
                    if shown {
                        block = block.child(
                            div()
                                .type_scale(text::META)
                                .text_color(hsla(t.muted_foreground))
                                .child(static_text_with_id(
                                    SharedString::from(format!(
                                        "cloud-iso-{key}-note-{}",
                                        take.take_id
                                    )),
                                    note,
                                )),
                        );
                    }
                }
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

    /// Bug hunt 2026-12-19 record 3.1: a take from the Library's data
    /// carries its show for the import, each file's local state, and the
    /// Cancel's job while it runs.
    #[test]
    fn take_view_reads_the_rows_the_import_and_the_show() {
        use videorc_app_core::guests::iso::{IsoFileImport, IsoLibraryRow, IsoTakeImport};
        let row = |entry: &str, layout_unknown: bool| IsoLibraryRow {
            entry_id: entry.into(),
            title: "Host microphone".into(),
            context: None,
            role: "host-microphone".into(),
            importable: true,
            partial: false,
            overlap: false,
            layout_unknown,
            bytes: Some(100),
            duration_ms: None,
            unavailable: None,
            local_session_id: format!("cloud-iso-tk-{entry}"),
        };
        let take = CloudIsoTake {
            show_id: "sh_1".into(),
            take_id: "tk_1".into(),
            rows: Some(vec![row("a", false), row("b", true)]),
        };

        let idle = take_view(&take, &IsoImports::new());
        assert_eq!(idle.show_id, "sh_1");
        assert!(!idle.running);
        assert_eq!(idle.action_label.as_deref(), Some(IMPORT));
        assert!(
            idle.rows
                .as_ref()
                .unwrap()
                .iter()
                .all(|r| r.status_label.is_none())
        );

        let file = |state, bytes| IsoFileImport {
            state,
            bytes,
            expected_bytes: None,
            error: None,
            local_session_id: None,
        };
        let mut imports = IsoImports::new();
        imports.insert(
            "tk_1".into(),
            IsoTakeImport {
                job_id: Some("job_1".into()),
                starting: false,
                failed: false,
                files: [
                    ("a".to_string(), file(IsoDownloadState::Complete, Some(100))),
                    (
                        "b".to_string(),
                        file(IsoDownloadState::Downloading, Some(50)),
                    ),
                ]
                .into(),
            },
        );
        let running = take_view(&take, &imports);
        assert!(running.running);
        assert_eq!(running.job_id.as_deref(), Some("job_1"));
        let rows = running.rows.unwrap();
        assert_eq!(rows[0].local_session_id.as_deref(), Some("cloud-iso-tk-a"));
        assert_eq!(rows[0].status_label.as_deref(), Some("Imported"));
        assert_eq!(rows[1].local_session_id, None, "layout unknown never opens");
        assert_eq!(rows[1].status_label.as_deref(), Some("Downloading 50%"));

        let unreadable = take_view(&CloudIsoTake { rows: None, ..take }, &IsoImports::new());
        assert_eq!(unreadable.rows, None);
        assert_eq!(unreadable.action_label, None);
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
