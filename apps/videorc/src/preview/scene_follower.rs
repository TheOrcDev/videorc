//! The Studio's scene where no preview element commits it: a Windows
//! preview that failed to start (plan 260 S2.3b gave Windows its element).
//!
//! Wherever the preview runs, its feed commits the Studio's scene
//! (`scene::follow_studio`); Electron's `reloadSceneFromCaptureConfig`
//! effect does the same on every platform. Without a preview element
//! nothing commits it, so the backend held no scene: the Scene page listed
//! no sources, the Clips ring waited for a camera preview that never
//! started (`replay-sources-not-ready`), and a "Screen + camera" Record was
//! refused for a camera with no frames. [`follow`] commits the scene on the
//! feed's triggers instead, with no picture.
//!
//! What is sent is the feed's own rule
//! (`videorc_app_core::studio::preview_scene::SceneFollow`).

use std::time::Duration;

/// Electron's reload waits 250 ms after the change that asks for it, so a
/// burst of settings writes commits once.
const SETTLE: Duration = Duration::from_millis(250);

/// Commits the Studio's scene on every change the preview feed would
/// commit, for as long as the Studio runs. Once a scene is committed and
/// first-run setup is closed, the scene's captures start, as Electron's
/// `refreshPreview` starts them at launch (never while setup is open).
pub(crate) fn follow(
    studio: &std::sync::Arc<videorc_app_core::Studio<videorc_app_core::BackendClient>>,
    runtime: &tokio::runtime::Handle,
    logger: videorc_app_core::Logger,
    mut surface: tokio::sync::watch::Receiver<crate::screens::first_run::ShellSurface>,
) {
    use crate::screens::first_run::ShellSurface;
    use videorc_app_core::Level;
    use videorc_app_core::studio::preview_scene::{FollowStep, SceneFollow, preview_scene_request};
    use videorc_app_core::studio::scene_switch::{
        is_scene_reload_superseded, scene_reload_retry_delay,
    };

    let studio = studio.clone();
    runtime.spawn(async move {
        let mut snapshots = studio.watch();
        let mut follower = SceneFollow::new(studio.layout_commit_revision(), None);
        let mut superseded = 0u32;
        let mut committed = false;
        // A smoke that drives the preview itself starts no capture here.
        let mut captures_started =
            !super::auto_preview_captures_enabled(|name| std::env::var(name).ok());
        loop {
            // Before the snapshot (`SceneFollow::next`).
            let commit = studio.layout_commit_after(follower.seen());
            let (request, pending) = {
                let snapshot = snapshots.borrow_and_update();
                (
                    preview_scene_request(&snapshot, false),
                    snapshot.scenes.transaction_pending,
                )
            };
            let step = follower.next(commit, request.as_ref(), pending);
            if matches!(step, FollowStep::Send { .. }) {
                tokio::time::sleep(SETTLE).await;
                if snapshots.has_changed().unwrap_or(false) {
                    // A newer change came in the wait: decide on that one.
                    follower.forget();
                    continue;
                }
                match studio.reload_scene_from_capture_config().await {
                    Ok(()) => {
                        superseded = 0;
                        committed = true;
                    }
                    Err(error) if is_scene_reload_superseded(&error) => {
                        // A session took the scene first: nothing failed,
                        // and the scene still follows the settings after.
                        tokio::time::sleep(scene_reload_retry_delay(superseded)).await;
                        superseded = superseded.saturating_add(1);
                        follower.forget();
                        continue;
                    }
                    Err(error) => {
                        logger.log(
                            Level::Warn,
                            &format!("[preview] the scene could not load: {error}"),
                        );
                        follower.forget();
                    }
                }
            }
            if committed
                && !captures_started
                && *surface.borrow_and_update() == ShellSurface::Workspace
            {
                captures_started = true;
                studio.start_scene_captures().await;
            }
            tokio::select! {
                changed = snapshots.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                changed = surface.changed(), if !captures_started => {
                    if changed.is_err() {
                        // The window is gone; the scene still follows.
                        captures_started = true;
                    }
                }
            }
        }
    });
}
