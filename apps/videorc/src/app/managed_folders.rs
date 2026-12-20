//! Where the backend keeps the files it hands over by name: the takeover
//! pictures (`Screens`), the banners (`Banners`) and the support bundles.
//!
//! The backend keeps them beside its database. On macOS and Windows that is
//! the app's data folder, but on Linux the app's data folder is
//! `~/.config/Videorc` and the backend's is `~/.videorc`, so a path joined
//! onto the app's folder points at nothing (release test 146 plan 0005 in
//! Electron; bug hunt 12-19 record 2.1). The backend says where its folders
//! are in its READY line (`managedAssetRoots`); this reads them, and falls
//! back to the app's data folder only when a backend never said (a test's
//! fake backend, an older backend).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;
use videorc_app_core::BackendState;
use videorc_app_core::process::ManagedAssetRoots;

const SCREENS: &str = "Screens";
const BANNERS: &str = "Banners";
const SUPPORT_BUNDLES: &str = "support-bundles";

/// The backend's folders, read from its latest READY line.
#[derive(Clone)]
pub struct ManagedFolders {
    backend: Option<watch::Receiver<BackendState>>,
    user_data_dir: PathBuf,
    /// The roots the last ready backend gave, kept while it reconnects.
    last: Arc<Mutex<Option<ManagedAssetRoots>>>,
}

impl ManagedFolders {
    pub fn new(backend: watch::Receiver<BackendState>, user_data_dir: PathBuf) -> Self {
        Self {
            backend: Some(backend),
            user_data_dir,
            last: Arc::new(Mutex::new(None)),
        }
    }

    /// No backend to ask: every folder is under `user_data_dir` (tests).
    #[cfg(test)]
    pub fn fixed(user_data_dir: PathBuf) -> Self {
        Self {
            backend: None,
            user_data_dir,
            last: Arc::new(Mutex::new(None)),
        }
    }

    fn roots(&self) -> Option<ManagedAssetRoots> {
        let mut last = self.last.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(roots) = self
            .backend
            .as_ref()
            .and_then(|backend| backend.borrow().bootstrap()?.managed_asset_roots.clone())
        {
            *last = Some(roots);
        }
        last.clone()
    }

    /// The app's own data folder (the avatar's pictures, the app's files).
    pub fn user_data_dir(&self) -> &Path {
        &self.user_data_dir
    }

    /// The takeover pictures' folder.
    pub fn screens(&self) -> PathBuf {
        screens_dir(self.roots().as_ref(), &self.user_data_dir)
    }

    /// The banners' folder.
    pub fn banners(&self) -> PathBuf {
        banners_dir(self.roots().as_ref(), &self.user_data_dir)
    }

    /// The support bundles' folder: `support-bundles` beside the database.
    pub fn support_bundles(&self) -> PathBuf {
        support_bundles_dir(self.roots().as_ref(), &self.user_data_dir)
    }
}

fn screens_dir(roots: Option<&ManagedAssetRoots>, user_data_dir: &Path) -> PathBuf {
    roots.map_or_else(
        || user_data_dir.join(SCREENS),
        |roots| roots.screens.clone(),
    )
}

fn banners_dir(roots: Option<&ManagedAssetRoots>, user_data_dir: &Path) -> PathBuf {
    roots.map_or_else(
        || user_data_dir.join(BANNERS),
        |roots| roots.banners.clone(),
    )
}

/// The backend writes `support-bundles` beside its database
/// (`default_support_bundle_directory`), the folder `Screens` sits in too
/// (`screen_assets_dir`); Electron reads it as `dirname(databasePath)`.
fn support_bundles_dir(roots: Option<&ManagedAssetRoots>, user_data_dir: &Path) -> PathBuf {
    roots
        .and_then(|roots| roots.screens.parent())
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(user_data_dir)
        .join(SUPPORT_BUNDLES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux_roots() -> ManagedAssetRoots {
        ManagedAssetRoots {
            screens: PathBuf::from("/home/streamer/.videorc/Screens"),
            banners: PathBuf::from("/home/streamer/.videorc/Banners"),
            sounds: Some(PathBuf::from("/home/streamer/.videorc/Sounds")),
        }
    }

    #[test]
    fn linux_reads_the_backends_folders_not_the_apps() {
        let app = Path::new("/home/streamer/.config/Videorc");
        let roots = linux_roots();
        assert_eq!(
            screens_dir(Some(&roots), app),
            Path::new("/home/streamer/.videorc/Screens")
        );
        assert_eq!(
            banners_dir(Some(&roots), app),
            Path::new("/home/streamer/.videorc/Banners")
        );
        assert_eq!(
            support_bundles_dir(Some(&roots), app),
            Path::new("/home/streamer/.videorc/support-bundles")
        );
    }

    #[test]
    fn without_roots_every_folder_is_in_the_apps_data_folder() {
        let app = Path::new("/Users/streamer/Library/Application Support/Videorc");
        assert_eq!(screens_dir(None, app), app.join("Screens"));
        assert_eq!(banners_dir(None, app), app.join("Banners"));
        assert_eq!(support_bundles_dir(None, app), app.join("support-bundles"));
    }

    fn ready(roots: Option<ManagedAssetRoots>) -> BackendState {
        BackendState::Ready {
            generation: 1,
            bootstrap: videorc_app_core::BackendBootstrap {
                host: "127.0.0.1".into(),
                port: 1,
                token: "t".into(),
                admin_token: "a".into(),
                pid: 2,
                start: None,
                parent_pid: None,
                managed_asset_roots: roots,
            },
        }
    }

    #[test]
    fn the_ready_backends_roots_win_and_outlast_a_reconnect() {
        let (tx, rx) = watch::channel(BackendState::Starting {
            generation: 1,
            attempt: None,
        });
        let folders = ManagedFolders::new(rx, PathBuf::from("/home/streamer/.config/Videorc"));
        // Before READY: the app's folder.
        assert_eq!(
            folders.banners(),
            Path::new("/home/streamer/.config/Videorc/Banners")
        );
        tx.send(ready(Some(linux_roots()))).unwrap();
        assert_eq!(
            folders.banners(),
            Path::new("/home/streamer/.videorc/Banners")
        );
        // Reconnecting: still where the backend said.
        tx.send(BackendState::Starting {
            generation: 2,
            attempt: Some(1),
        })
        .unwrap();
        assert_eq!(
            folders.screens(),
            Path::new("/home/streamer/.videorc/Screens")
        );
        assert_eq!(
            folders.support_bundles(),
            Path::new("/home/streamer/.videorc/support-bundles")
        );
    }

    #[test]
    fn a_fixed_folder_set_has_no_backend_to_ask() {
        let folders = ManagedFolders::fixed(PathBuf::from("/data"));
        assert_eq!(folders.banners(), Path::new("/data/Banners"));
        assert_eq!(folders.screens(), Path::new("/data/Screens"));
        assert_eq!(
            folders.support_bundles(),
            Path::new("/data/support-bundles")
        );
    }
}
