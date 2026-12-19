//! Stream details thumbnail field (`ThumbnailField`, P758-P763).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, Context, ObjectFit, PathPromptOptions, Window, div, img, prelude::*, px};
use tokio::sync::watch;
use videorc_app_core::BackendState;
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::details::{self, ThumbnailField};
use videorc_app_core::livestream::scheduled_copy;
use videorc_app_core::resources::{
    capability::{IssueOptions, ResourceKind},
    issue_capability,
};
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::field::Field as KitField;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{radius, text};

use super::{AppStudio, DestinationsPanel};

/// Managed subdirectory holding imported livestream thumbnails
/// (`VIDEORC_MANAGED_THUMBNAIL_ROOT`).
const MANAGED_THUMBNAIL_DIR: &str = "scheduled-thumbnails";

/// Choose thumbnail… for Stream details and Schedule: the picked file's
/// single-use `input-file` capability, issued on the admin credential of the
/// backend that is ready now, then `scheduledThumbnail.import` with it (the
/// backend refuses a raw path on the Studio's credential, plan 260 S1.5b),
/// as Images, Sounds and the Library import theirs. Answers the stored
/// asset id, or the words the field shows under Thumbnail. Runs on the
/// tokio runtime (the admin request is a socket).
pub(super) async fn import_thumbnail_file(
    studio: Arc<AppStudio>,
    backend: watch::Receiver<BackendState>,
    path: PathBuf,
) -> Result<String, String> {
    let bootstrap = backend
        .borrow()
        .bootstrap()
        .cloned()
        .ok_or_else(|| scheduled_copy::RECONNECTING.to_string())?;
    let (_, issued) = issue_capability(
        &bootstrap,
        &path,
        ResourceKind::InputFile,
        IssueOptions::default(),
    )
    .await
    .map_err(|error| {
        eprintln!("[videorc-app] Choose thumbnail: no file capability ({error})");
        page_copy::THUMBNAIL_IMPORT_FAILED.to_string()
    })?;
    studio
        .import_scheduled_thumbnail_result(&issued.capability_id)
        .await
}

/// Cached disk probe for the currently selected thumbnail asset id so paint
/// frames never stat or decode headers repeatedly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ThumbnailProbe {
    pub asset_id: String,
    pub loaded: Option<(PathBuf, u32, u32)>,
}

/// Resolves `<user_data_dir>/scheduled-thumbnails/<asset_id>.{png,jpg}`,
/// rejecting empty or unsafe ids and symlinks.
pub(crate) fn scheduled_thumbnail_path(user_data_dir: &Path, asset_id: &str) -> Option<PathBuf> {
    let id = asset_id.trim();
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let root = user_data_dir.join(MANAGED_THUMBNAIL_DIR);
    for ext in ["png", "jpg"] {
        let candidate = root.join(format!("{id}.{ext}"));
        let Ok(meta) = std::fs::symlink_metadata(&candidate) else {
            continue;
        };
        if !meta.file_type().is_symlink() && meta.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Debug-only smoke helper: materializes deterministic 16:9 and 1:1 PNG
/// fixtures inside the isolated smoke profile's managed thumbnail directory so
/// `P758` and `P762` exercise the real file-resolution, `image_dimensions`,
/// and `gpui::img` preview pipeline.
#[cfg(debug_assertions)]
pub(super) fn ensure_smoke_thumbnail_fixture(user_data_dir: &Path, asset_id: &str) {
    if std::env::var_os("VIDEORC_SMOKE_STATE_DIR").is_none() {
        return;
    }
    let (width, height, color) = match asset_id {
        "smoke-thumb-16x9" => (160u32, 90u32, [46u8, 108, 214, 255]),
        "smoke-thumb-square" => (100u32, 100u32, [196u8, 126, 48, 255]),
        _ => return,
    };
    let root = user_data_dir.join(MANAGED_THUMBNAIL_DIR);
    let path = root.join(format!("{asset_id}.png"));
    if path.is_file() {
        return;
    }
    if std::fs::create_dir_all(&root).is_err() {
        return;
    }
    let mut canvas = image::RgbaImage::new(width, height);
    for (x, y, pixel) in canvas.enumerate_pixels_mut() {
        let accent = ((x + y) % 24 < 12) as u8 * 18;
        *pixel = image::Rgba([
            color[0].saturating_add(accent),
            color[1].saturating_add(accent / 2),
            color[2],
            color[3],
        ]);
    }
    let _ = canvas.save_with_format(&path, image::ImageFormat::Png);
}

impl DestinationsPanel {
    pub(super) fn sync_thumbnail_preview(&mut self, asset_id: Option<&str>) {
        let Some(id) = asset_id.filter(|id| !id.is_empty()) else {
            self.thumbnail_probe = None;
            return;
        };
        if self
            .thumbnail_probe
            .as_ref()
            .is_some_and(|probe| probe.asset_id == id)
        {
            return;
        }
        #[cfg(debug_assertions)]
        ensure_smoke_thumbnail_fixture(&self.user_data_dir, id);

        let loaded = scheduled_thumbnail_path(&self.user_data_dir, id).and_then(|path| {
            let (width, height) = image::image_dimensions(&path).ok()?;
            Some((path, width, height))
        });
        match &loaded {
            Some((_, width, height)) => {
                self.thumbnail_field.picked();
                self.thumbnail_field.preview_loaded(id, *width, *height);
            }
            None => {
                self.thumbnail_field.preview_failed(id);
            }
        }
        self.thumbnail_probe = Some(ThumbnailProbe {
            asset_id: id.to_string(),
            loaded,
        });
    }

    pub(super) fn thumbnail_row(
        &self,
        asset_id: Option<&str>,
        youtube_signed_in: bool,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::current(window, cx).theme();
        let view = self.thumbnail_field.view(asset_id, true);
        let hint = details::thumbnail_hint(youtube_signed_in);
        let entity = cx.entity();

        let preview_loaded = self
            .thumbnail_probe
            .as_ref()
            .filter(|probe| Some(probe.asset_id.as_str()) == asset_id)
            .and_then(|probe| probe.loaded.clone());

        #[cfg(debug_assertions)]
        let error_text = view
            .error
            .clone()
            .or_else(|| self.details.smoke_thumbnail_error.clone());
        #[cfg(not(debug_assertions))]
        let error_text = view.error.clone();

        let mut body = div().flex().flex_col().gap(px(6.));
        if view.preview
            && let Some((path, width, height)) = preview_loaded
        {
            let (draw_w, draw_h) = fit_preview_box(width, height, 284., 160.);
            body = body.child(
                div()
                    .id("thumbnail-preview")
                    .role(gpui::Role::Image)
                    .aria_label(page_copy::THUMBNAIL_ALT)
                    .w(px(284.))
                    .h(px(160.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .rounded(px(radius::ROW))
                    .border_1()
                    .border_color(hsla(t.border))
                    .bg(hsla(t.inset))
                    .child(
                        img(path)
                            .w(px(draw_w))
                            .h(px(draw_h))
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        }
        if view.missing {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(IconName::ImageBroken, 16., hsla(t.muted_foreground)))
                    .child(
                        div()
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child(static_text_with_id(
                                "thumbnail-missing",
                                page_copy::THUMBNAIL_MISSING,
                            )),
                    ),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    Button::new("thumbnail-choose")
                        .label(view.choose_label)
                        .variant(ButtonVariant::Outline)
                        .disabled(disabled)
                        .on_click({
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| this.choose_thumbnail(window, cx));
                            }
                        }),
                )
                .when(view.remove, |row| {
                    row.child(
                        Button::new("thumbnail-remove")
                            .label(page_copy::REMOVE_THUMBNAIL)
                            .variant(ButtonVariant::Outline)
                            .disabled(disabled)
                            .on_click({
                                let entity = entity.clone();
                                move |_, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.remove_thumbnail();
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                }),
        );
        if let Some(error) = error_text {
            body = body.child(
                div()
                    .id("thumbnail-error")
                    .role(gpui::Role::Alert)
                    .aria_label(error.clone())
                    .type_scale(text::META)
                    .text_color(hsla(t.destructive))
                    .child(static_text_with_id("thumbnail-error-text", error)),
            );
        }
        if view.not_sixteen_nine {
            body = body.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        "thumbnail-aspect-warning",
                        page_copy::NOT_SIXTEEN_NINE,
                    )),
            );
        }
        body = body.child(
            div()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id("thumbnail-hint", hint)),
        );

        // Electron's `ThumbnailField` is a plain Field: the label over the
        // buttons and the hint, like Title and Description above it. A
        // SettingsRow put the label beside the body, where the hint's width
        // crushed it to one letter a line.
        KitField::new("stream-thumbnail")
            .label(page_copy::THUMBNAIL)
            .child(body)
            .into_any_element()
    }

    fn choose_thumbnail(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.thumbnail_field.choose_started();
        cx.notify();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(page_copy::CHOOSE_THUMBNAIL.into()),
        });
        let studio = self.studio.clone();
        let backend = self.backend.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let paths = picked.await;
            let Ok(Ok(Some(paths))) = paths else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let result = runtime
                .spawn(import_thumbnail_file(studio, backend, path))
                .await
                .unwrap_or_else(|_| Err(scheduled_copy::RECONNECTING.to_string()));
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(id) => {
                        this.thumbnail_field.picked();
                        this.thumbnail_probe = None;
                        this.studio.patch_metadata_draft(|draft| {
                            draft.thumbnail_asset_id = Some(id);
                        });
                        this.details_dirty = true;
                    }
                    Err(message) => {
                        this.thumbnail_field.import_failed(&message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_thumbnail(&mut self) {
        self.thumbnail_field.removed();
        self.thumbnail_probe = None;
        self.studio.patch_metadata_draft(|draft| {
            draft.thumbnail_asset_id = None;
        });
        self.details_dirty = true;
    }
}

/// Re-export so DestinationsPanel can hold the field.
pub(super) type Field = ThumbnailField;

/// Scales `(width, height)` to fit inside `(max_w, max_h)` while preserving
/// the image's natural aspect ratio (so non-16:9 thumbnails letterbox cleanly).
pub(super) fn fit_preview_box(width: u32, height: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    if width == 0 || height == 0 {
        return (max_w, max_h);
    }
    let scale = (max_w / width as f32).min(max_h / height as f32);
    (
        (width as f32 * scale).round(),
        (height as f32 * scale).round(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_preview_box_preserves_aspect_ratio() {
        assert_eq!(fit_preview_box(160, 90, 284., 160.), (284., 160.));
        assert_eq!(fit_preview_box(100, 100, 284., 160.), (160., 160.));
        assert_eq!(fit_preview_box(0, 0, 284., 160.), (284., 160.));
    }

    #[test]
    fn scheduled_thumbnail_path_resolves_png_and_jpg_and_rejects_traversal() {
        let dir =
            std::env::temp_dir().join(format!("videorc-thumb-path-test-{}", uuid::Uuid::new_v4()));
        let root = dir.join(MANAGED_THUMBNAIL_DIR);
        std::fs::create_dir_all(&root).unwrap();
        let png = root.join("abc123.png");
        let jpg = root.join("def_456-7.jpg");
        std::fs::write(&png, b"png").unwrap();
        std::fs::write(&jpg, b"jpg").unwrap();

        assert_eq!(scheduled_thumbnail_path(&dir, "abc123"), Some(png));
        assert_eq!(scheduled_thumbnail_path(&dir, "def_456-7"), Some(jpg));
        assert_eq!(scheduled_thumbnail_path(&dir, "missing"), None);
        assert_eq!(scheduled_thumbnail_path(&dir, ""), None);
        assert_eq!(scheduled_thumbnail_path(&dir, "../abc123"), None);
        assert_eq!(scheduled_thumbnail_path(&dir, "sub/abc123"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
