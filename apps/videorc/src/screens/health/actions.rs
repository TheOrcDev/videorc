use super::*;
use gpui::Window;
use videorc_app_core::desktop::{
    permissions::SystemPermissionPane, system_access::SystemAccessAction,
};

impl HealthScreen {
    pub(super) fn permission_action(
        &mut self,
        pane: SystemPermissionPane,
        action: SystemAccessAction,
        cx: &mut Context<Self>,
    ) {
        if self.permission_pending.is_some() {
            return;
        }
        if action == SystemAccessAction::OpenSettings {
            self.error = self.permissions.open_settings(cx, pane).err();
            cx.notify();
            return;
        }
        self.permission_pending = Some(pane);
        let task = match action {
            SystemAccessAction::RequestMediaAccess => self.permissions.request(cx, pane),
            SystemAccessAction::Relaunch => self.permissions.relaunch(cx),
            SystemAccessAction::OpenSettings => unreachable!(),
        };
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                this.permission_pending = None;
                this.error = result.err();
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn export(&mut self, cx: &mut Context<Self>) {
        if self.export_pending || !self.studio.is_connected() {
            return;
        }
        self.export_pending = true;
        self.error = None;
        let studio = self.studio.clone();
        let logger = self.logger.clone();
        let crash_path = self.paths.backend_crash_log_file();
        let app_crash_path = self.paths.app_crash_log_file();
        let telemetry = self.studio.telemetry_now();
        let job = self.runtime.spawn(async move {
            let runtime_info = tokio::task::spawn_blocking(move || {
                crate::app::runtime_info::runtime_info(&crash_path, &app_crash_path)
            })
            .await
            .unwrap_or_default();
            let logs: Vec<_> = logger.recent().iter().map(|line| json!({"level":line.level.as_str(),"message":line.message,"timestamp":line.timestamp})).collect();
            // The backend owns both the managed destination and recursive
            // redaction. Never export directly from the app or choose an
            // arbitrary output directory.
            match studio.export_support_bundle(json!({"runtimeInfo":runtime_info,"nativePreviewSurfaceStatus":telemetry.preview_surface,"logs":logs})).await {
                Some(Ok(path)) => Ok(PathBuf::from(path)),
                _ => Err(()),
            }
        });
        cx.spawn(async move |entity, cx| {
            let answer = job.await;
            let _ = entity.update(cx, |this, cx| {
                this.export_pending = false;
                match answer {
                    Ok(Ok(path)) => this.exported = Some(path),
                    _ => this.error = Some("Couldn't export a support bundle".into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn reveal_bundle(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.exported.clone() else {
            return;
        };
        // Where the backend wrote it: beside its database, which on Linux is
        // not the app's data folder (`revealSupportBundle` reads
        // `dirname(databasePath)`).
        let root = self.folders.support_bundles();
        let job = self
            .runtime
            .spawn_blocking(move || checked_bundle_path(&path, &root));
        cx.spawn(async move |entity, cx| {
            let path = job.await.ok().flatten();
            let _ = entity.update(cx, |this, cx| {
                if let Some(path) = path {
                    cx.reveal_path(&path);
                } else {
                    this.error = Some("Only an exported support bundle can be revealed.".into());
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn try_graphics_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trying_graphics_card || !self.studio.is_connected() {
            return;
        }
        self.confirm_graphics_card.close(window, cx);
        self.trying_graphics_card = true;
        let client = self.studio.backend().clone();
        let job = self.runtime.spawn(async move {
            client
                .request("graphicsCard.tryAgain", Value::Null)
                .await
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |entity, cx| {
            let result = job.await;
            let _ = entity.update(cx, |this, cx| {
                this.trying_graphics_card = false;
                this.error = Some(
                    match result {
                        Ok(Ok(answer)) if answer["works"] == true => graphics_card_copy::WORKS,
                        Ok(Ok(_)) => graphics_card_copy::STILL_OUT,
                        Ok(Err(error)) if error.contains(graphics_card_copy::SESSION_RUNS) => {
                            graphics_card_copy::SESSION_RUNS
                        }
                        _ => graphics_card_copy::FAILED,
                    }
                    .into(),
                );
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        self.rebuild(cx);
    }
    pub(super) fn remove_camera(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.removing || !self.studio.is_connected() {
            return;
        }
        self.confirm.close(window, cx);
        self.removing = true;
        let client = self.studio.backend().clone();
        let camera = self.camera.clone();
        let job = self.runtime.spawn(async move {
            // Off first: the switch watcher must not reinstall while removal
            // is in flight, exactly as Electron's action orders it.
            client
                .request("virtualCamera.set", json!({"on":false}))
                .await
                .map_err(|_| ())?;
            let state = camera.deactivate().await;
            let (ok, message) = videorc_app_core::desktop::camera_extension::removal_result(&state);
            Ok::<_, ()>((ok, message))
        });
        cx.spawn(async move |entity, cx| {
            let result = job.await;
            let _ = entity.update(cx, |this, cx| {
                this.removing = false;
                this.error = Some(match result {
                    Ok(Ok((true, message))) => message
                        .unwrap_or(videorc_app_core::studio::virtual_camera::camera_copy::REMOVED)
                        .into(),
                    Ok(Ok((false, message))) => {
                        message.unwrap_or("Couldn't remove Videorc Camera").into()
                    }
                    _ => "Couldn't remove Videorc Camera".into(),
                });
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        self.rebuild(cx);
    }
}

fn checked_bundle_path(path: &std::path::Path, root: &std::path::Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.parent()? != root {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let stamp = name
        .strip_prefix("videorc-support-bundle-")?
        .strip_suffix("Z.json")?;
    let (date, time) = stamp.split_once('-')?;
    if date.len() != 8
        || time.len() != 6
        || !date.bytes().chain(time.bytes()).all(|c| c.is_ascii_digit())
    {
        return None;
    }
    if !std::fs::symlink_metadata(path).ok()?.file_type().is_file()
        || std::fs::symlink_metadata(root)
            .ok()?
            .file_type()
            .is_symlink()
    {
        return None;
    }
    let canonical = std::fs::canonicalize(path).ok()?;
    (canonical.parent()? == std::fs::canonicalize(root).ok()?).then_some(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::managed_folders::ManagedFolders;

    /// A scratch folder of this test's own, removed after.
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// On Linux the backend writes its bundle under `~/.videorc`, while the
    /// app's data folder is `~/.config/Videorc`: Show in folder must check
    /// against the backend's folder, or every bundle is refused.
    #[test]
    fn a_bundle_in_the_backends_folder_is_revealed_not_the_apps() {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "videorc-health-reveal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        )));
        let backend_data = scratch.0.join("dot-videorc");
        let app_data = scratch.0.join("config-Videorc");
        let bundles = backend_data.join("support-bundles");
        std::fs::create_dir_all(&bundles).unwrap();
        std::fs::create_dir_all(app_data.join("support-bundles")).unwrap();
        let bundle = bundles.join("videorc-support-bundle-20261219-101500Z.json");
        std::fs::write(&bundle, "{}").unwrap();

        // The old root (the app's folder) refuses the backend's bundle.
        assert_eq!(
            checked_bundle_path(&bundle, &app_data.join("support-bundles")),
            None
        );
        // The backend's folder, as the managed roots give it, reveals it.
        let roots = videorc_app_core::process::ManagedAssetRoots {
            screens: backend_data.join("Screens"),
            banners: backend_data.join("Banners"),
            sounds: None,
        };
        let (tx, rx) = tokio::sync::watch::channel(videorc_app_core::BackendState::Ready {
            generation: 1,
            bootstrap: videorc_app_core::BackendBootstrap {
                host: "127.0.0.1".into(),
                port: 1,
                token: "t".into(),
                admin_token: "a".into(),
                pid: 2,
                start: None,
                parent_pid: None,
                managed_asset_roots: Some(roots),
            },
        });
        let folders = ManagedFolders::new(rx, app_data.clone());
        let root = folders.support_bundles();
        assert_eq!(root, bundles);
        assert_eq!(
            checked_bundle_path(&bundle, &root),
            std::fs::canonicalize(&bundle).ok()
        );
        drop(tx);
    }
}
