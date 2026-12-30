//! The bundled pictures, registered with the backend at every READY, as
//! Electron's main does for the renderer (`bundledBackgroundAssets`,
//! `livePosterAssets`): each preset under its `builtin-bg-NN` id and each
//! live look's poster under `live-<id>-<look>`, so a scene or the camera's
//! background naming one resolves on the backend
//! (`resource.capability.register_background`, a path check; nothing is
//! read until it is shown).
//!
//! The files are [`videorc_app_core::bundled`]'s: the checkout's in a dev
//! build, the package's resources once there is one.
//!
//! Plan 264 C1: the streamer's imported pictures (`userData/background-assets`)
//! are registered too, as Electron's `rehydrateManagedBackgrounds` did, so a
//! camera background naming one still resolves after a relaunch; and
//! [`camera_images`] is the one list every camera picker shows: the Images
//! library, imports included.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::json;
use tokio::runtime::Handle;
use tokio::sync::watch;
use videorc_app_core::assets::BackgroundAssetRegistry;
use videorc_app_core::desktop::camera_extension::admin_request;
use videorc_app_core::scenes::background::BUNDLED_BACKGROUNDS;
use videorc_app_core::studio::camera_background_view::{
    Image, PICTURE_EXTENSIONS, bundled_images, library_images,
};
use videorc_app_core::studio::room_background::MANAGED_BACKGROUND_DIR;
use videorc_app_core::{BackendState, Logger};

const ADMIN_TIMEOUT: Duration = Duration::from_secs(10);

/// Where `backgrounds.import` copies a picture: the user data folder's
/// `background-assets`, set once at launch by [`install`].
static IMPORTED_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The imported pictures' folder, once [`install`] has run.
pub fn imported_dir() -> Option<&'static Path> {
    IMPORTED_DIR.get().map(PathBuf::as_path)
}

/// Plan 264 C1: the pictures a camera's Background can use, from the Images
/// library (`library_images`): each ready slot's picture under its own name,
/// the streamer's imports included. Before [`install`] (unit tests) it is
/// the bundled list, as before.
pub fn camera_images(registry: &BackgroundAssetRegistry) -> Vec<Image> {
    let bundled = &videorc_app_core::bundled::current().backgrounds;
    match imported_dir() {
        Some(imported) => library_images(registry, bundled, imported),
        None => bundled_images(bundled),
    }
}

/// Every imported picture in `dir` as `(assetId, path)`, the asset id being
/// the file's stem (`collectManagedBackgroundRecords`): only supported
/// regular files whose stem is a valid asset id, so a thumbnail
/// (`<id>.thumb.jpg`) never registers; an id already in `taken` (a bundled
/// picture or a poster) keeps its first owner, and an id with several files
/// takes the first in name order. A missing folder (a fresh profile) is
/// none.
pub fn imported_pictures(dir: &Path, taken: &HashSet<String>) -> Vec<(String, PathBuf)> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    let mut seen = taken.clone();
    let mut pictures = Vec::new();
    for path in entries {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some((stem, extension)) = name.rsplit_once('.') else {
            continue;
        };
        let supported = PICTURE_EXTENSIONS
            .iter()
            .any(|ext| extension.eq_ignore_ascii_case(ext));
        let valid_id = !stem.is_empty()
            && stem.len() <= 128
            && stem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        let regular = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file());
        if supported && valid_id && regular && seen.insert(stem.to_string()) {
            pictures.push((stem.to_string(), path));
        }
    }
    pictures
}

/// Every bundled picture as `(assetId, path)`: the presets in manifest
/// order, then the live posters (`live-*.webp` beside them) by name. Only
/// files that exist, as Electron's `existsSync` filter.
pub fn bundled_pictures(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut pictures: Vec<(String, PathBuf)> = BUNDLED_BACKGROUNDS
        .iter()
        .map(|(id, file)| (id.to_string(), dir.join(file)))
        .filter(|(_, path)| path.is_file())
        .collect();
    let mut posters: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let stem = path.file_stem()?.to_str()?.to_string();
            let poster = stem.starts_with("live-")
                && path.extension().and_then(|ext| ext.to_str()) == Some("webp")
                && path.is_file();
            poster.then_some((stem, path))
        })
        .collect();
    posters.sort();
    pictures.extend(posters);
    pictures
}

/// Registers the bundled and imported pictures at each backend READY (once
/// per generation). A refusal is logged, never fatal. `in_use` names the
/// scene's background once the Studio knows it: its picture goes next.
pub fn install(
    runtime: &Handle,
    mut backend: watch::Receiver<BackendState>,
    logger: Logger,
    user_data_dir: &Path,
    in_use: impl Fn() -> Option<String> + Clone + Send + Sync + 'static,
) {
    let _ = IMPORTED_DIR.set(user_data_dir.join(MANAGED_BACKGROUND_DIR));
    runtime.spawn(async move {
        let mut seen = None;
        loop {
            let ready = match &*backend.borrow_and_update() {
                BackendState::Ready { generation, .. } => Some(*generation),
                _ => None,
            };
            if let Some(generation) = ready
                && seen != Some(generation)
            {
                seen = Some(generation);
                let bootstrap = backend.borrow().bootstrap().cloned();
                if let Some(bootstrap) = bootstrap {
                    let logger = logger.clone();
                    let in_use = in_use.clone();
                    tokio::spawn(async move { register(&bootstrap, &logger, in_use).await });
                }
            }
            if backend.changed().await.is_err() {
                break;
            }
        }
    });
}

/// Plan 264 C1: what one READY registers, in order: the streamer's imported
/// pictures first (a camera background naming one is what a launch can be
/// waiting on; the backend hands a late one to a camera that armed without
/// it), then the bundled presets and posters. A bundled id still wins over
/// an import with the same stem, and imports register even when the bundled
/// folder is empty or missing.
pub fn pictures_to_register(
    bundled: Vec<(String, PathBuf)>,
    imported_dir: Option<&Path>,
) -> Vec<(String, PathBuf)> {
    let taken: HashSet<String> = bundled.iter().map(|(id, _)| id.clone()).collect();
    let mut pictures = imported_dir
        .map(|dir| imported_pictures(dir, &taken))
        .unwrap_or_default();
    pictures.extend(bundled);
    pictures
}

/// The picture to register next: the one the scene uses, while it is still
/// to come (a start waits for it, issue #3626), else the first.
fn next_picture(
    left: &mut VecDeque<(String, PathBuf)>,
    in_use: Option<&str>,
) -> Option<(String, PathBuf)> {
    let index = in_use
        .and_then(|in_use| left.iter().position(|(id, _)| id == in_use))
        .unwrap_or(0);
    left.remove(index)
}

async fn register(
    bootstrap: &videorc_app_core::BackendBootstrap,
    logger: &Logger,
    in_use: impl Fn() -> Option<String>,
) {
    let dir = &videorc_app_core::bundled::current().backgrounds;
    let bundled = bundled_pictures(dir);
    if bundled.is_empty() {
        logger.warn(format!(
            "No bundled background pictures in {}; presets and live posters won't resolve.",
            dir.display()
        ));
    }
    let mut left = VecDeque::from(pictures_to_register(bundled, imported_dir()));
    let count = left.len();
    let mut refused = 0usize;
    while let Some((asset_id, path)) = next_picture(&mut left, in_use().as_deref()) {
        let params = json!({ "assetId": asset_id, "path": path.to_string_lossy() });
        if let Err(error) = admin_request(
            bootstrap,
            "resource.capability.register_background",
            params,
            ADMIN_TIMEOUT,
        )
        .await
        {
            refused += 1;
            if refused == 1 {
                logger.warn(format!(
                    "The backend refused the background picture {asset_id}: {error}"
                ));
            }
        }
    }
    if refused > 0 {
        logger.warn(format!(
            "{refused} of {count} background pictures were refused."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::assets::{live_background_looks, live_backgrounds_offered};

    #[test]
    fn the_checkout_has_the_ten_presets_then_every_live_poster() {
        let pictures = bundled_pictures(&videorc_app_core::bundled::current().backgrounds);
        let ids: Vec<&str> = pictures.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids[0], "builtin-bg-01");
        assert_eq!(ids[9], "builtin-bg-10");
        assert!(ids.contains(&"live-silk-satin"));
        assert!(ids[10..].iter().all(|id| id.starts_with("live-")));
        let looks: usize = live_backgrounds_offered()
            .iter()
            .map(|id| live_background_looks(id).len())
            .sum();
        assert_eq!(ids.len(), 10 + looks);
    }

    /// Issue #3626: the scene's background is known a moment after READY; its
    /// picture is then the next one, once, and the others keep their order.
    #[test]
    fn the_picture_in_use_goes_next_and_the_others_keep_their_order() {
        let mut left: VecDeque<(String, PathBuf)> = ["a", "b", "c", "d"]
            .into_iter()
            .map(|id| (id.to_string(), PathBuf::from(id)))
            .collect();
        let mut order = Vec::new();
        for in_use in [None, Some("c"), Some("c"), Some("gone"), Some("d")] {
            order.extend(next_picture(&mut left, in_use).map(|(id, _)| id));
        }
        assert_eq!(order, vec!["a", "c", "b", "d"]);
    }

    /// Plan 264 C1: imports register under their stem; thumbnails, bad
    /// stems, other types and ids a bundled picture owns are skipped.
    #[test]
    fn imported_pictures_register_by_stem_and_skip_thumbnails() {
        let root = std::env::temp_dir().join(format!(
            "videorc-imported-pictures-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = &root;
        let office = "7d0f3c2a-1b2c-4d5e-8f90-123456789abc";
        for name in [
            format!("{office}.jpg"),
            format!("{office}.thumb.jpg"),
            "second_pic.PNG".to_string(),
            "bad id.webp".to_string(),
            "notes.txt".to_string(),
            "builtin-bg-01.webp".to_string(),
            "noextension".to_string(),
        ] {
            std::fs::write(dir.as_path().join(name), b"fixture").unwrap();
        }
        std::fs::create_dir(dir.as_path().join("folder.png")).unwrap();
        let taken: HashSet<String> = ["builtin-bg-01".to_string()].into_iter().collect();
        let pictures = imported_pictures(dir.as_path(), &taken);
        let ids: Vec<&str> = pictures.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec![office, "second_pic"]);
        assert_eq!(pictures[0].1, dir.as_path().join(format!("{office}.jpg")));
        assert!(imported_pictures(&dir.as_path().join("missing"), &taken).is_empty());

        // One READY registers the imports first, then the bundled pictures;
        // a bundled id keeps its file; imports register with no bundled
        // pictures at all.
        let bundled = vec![
            (
                "builtin-bg-01".to_string(),
                PathBuf::from("/bundled/code-demo.webp"),
            ),
            (
                "live-silk-satin".to_string(),
                PathBuf::from("/bundled/live-silk-satin.webp"),
            ),
        ];
        let order = pictures_to_register(bundled.clone(), Some(dir.as_path()));
        let ids: Vec<&str> = order.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec![office, "second_pic", "builtin-bg-01", "live-silk-satin"]
        );
        assert_eq!(order[2].1, PathBuf::from("/bundled/code-demo.webp"));
        let alone = pictures_to_register(Vec::new(), Some(dir.as_path()));
        let ids: Vec<&str> = alone.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec![office, "builtin-bg-01", "second_pic"]);
        assert_eq!(pictures_to_register(bundled, None).len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }
}
