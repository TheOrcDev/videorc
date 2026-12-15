//! Studio-owned persistence and live application of the 10-slot background
//! registry (`videorc.backgroundAssets`, `hooks/use-background-assets.tsx` and
//! `hooks/use-studio.tsx`).

use std::sync::Arc;

use serde_json::{Value, json};

use crate::client::RpcError;

use super::camera_background_view::{backgrounds_without_pictures, pictures_leaving_library};
use super::js_value::string;
use super::scene_switch::{SwitchRefusal, TransactionOptions};
use super::settings::{SettingWrite, StudioSettings, keys};
use super::{Inner, Studio, StudioBackend};
use crate::assets::background_registry::{
    BackgroundAsset, BackgroundAssetRegistry, BackgroundStylePatch, LiveBackgroundSettingsPatch,
    apply_slot, import_into_slot, load_background_registry, mark_slot_missing_if_asset_matches,
    registry_for_committed_background, remove_slot_asset, rename_asset, reset_asset_style,
    restore_slot_default, saved_background_for_asset, saved_background_for_live,
    saved_background_for_slot, set_asset_style, set_live_background_settings,
};
use crate::scenes::background::snapshot_background;
use crate::settings_page::obs_import::{BackgroundLibrary, ManagedBackground};
use crate::studio::js_value::number_value;

impl Inner {
    /// Returns the reconciled background registry cached for the current
    /// `UiSettingsCache` generation.
    pub(super) fn background_registry(&mut self) -> BackgroundAssetRegistry {
        let generation = self.settings.generation();
        if let Some((seen, cached)) = &self.backgrounds
            && *seen == generation
        {
            return cached.clone();
        }
        let loaded = load_background_registry(self.settings.get(keys::BACKGROUND_ASSETS));
        self.backgrounds = Some((generation, loaded.clone()));
        loaded
    }

    /// Syncs `activeSlotId` and `live` to match a committed scene background
    /// and stages the update quietly when anything changed.
    pub(super) fn sync_background_registry_for_commit(&mut self, background: Option<&Value>) {
        if !self.settings.hydrated() {
            return;
        }
        let current = self.background_registry();
        let Some(next) = registry_for_committed_background(&current, background) else {
            return;
        };
        let write = SettingWrite::json(keys::BACKGROUND_ASSETS, &next.to_json());
        let _ = self.stage_quietly(&[write]);
    }
}

impl<B: StudioBackend> Studio<B> {
    /// Current reconciled background-slot registry.
    pub fn background_registry(&self) -> BackgroundAssetRegistry {
        self.lock().background_registry()
    }

    async fn persist_background_registry(
        &self,
        next: &BackgroundAssetRegistry,
    ) -> Result<(), RpcError> {
        self.write_settings(vec![SettingWrite::json(
            keys::BACKGROUND_ASSETS,
            &next.to_json(),
        )])
        .await
    }

    /// Applies `slot_id` (or clears the background when `None`) to the working
    /// scene and keeps the persisted registry in sync (`applyBackgroundSlot`).
    pub async fn apply_background_slot(
        self: &Arc<Self>,
        slot_id: Option<&str>,
    ) -> Result<(), SwitchRefusal> {
        let (saved, recovered) = {
            let mut guard = self.lock();
            let registry = guard.background_registry();
            match slot_id {
                Some(id) => {
                    let saved = saved_background_for_slot(&registry, id);
                    let next = apply_slot(&registry, id);
                    let recovered = (next != registry).then_some(next);
                    (saved, recovered)
                }
                None => (None, None),
            }
        };
        if slot_id.is_some() && saved.is_none() {
            return Ok(());
        }
        self.apply_working_background(saved.as_ref()).await?;
        if let Some(next) = recovered {
            let _ = self.persist_background_registry(&next).await;
        }
        Ok(())
    }

    /// Applies a live background (or clears when `None`) using its stored look,
    /// motion and style choices (`applyLiveBackground`).
    pub async fn apply_live_background(
        self: &Arc<Self>,
        live_id: Option<&str>,
    ) -> Result<(), SwitchRefusal> {
        let saved = match live_id {
            Some(id) => {
                let registry = self.background_registry();
                let Some(saved) = saved_background_for_live(&registry, id) else {
                    return Ok(());
                };
                Some(saved)
            }
            None => None,
        };
        self.apply_working_background(saved.as_ref()).await
    }

    /// Removes the asset from `slot_id` (leaving the slot empty) and persists
    /// `videorc.backgroundAssets`. If the removed slot or its asset is active
    /// on the working scene, clears the working background too.
    pub async fn remove_background_slot(
        self: &Arc<Self>,
        slot_id: &str,
    ) -> Result<BackgroundAssetRegistry, RpcError> {
        let (current, next, clear_scene) = {
            let mut guard = self.lock();
            let current = guard.background_registry();
            let removed_asset_id = current.slot(slot_id).and_then(|slot| slot.asset_id.clone());
            let scene_asset_id = guard
                .scenes
                .switch
                .working_background
                .as_ref()
                .and_then(|bg| bg.get("assetId"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let clear_scene = current.active_slot_id.as_deref() == Some(slot_id)
                || (removed_asset_id.is_some() && removed_asset_id == scene_asset_id);
            let next = remove_slot_asset(&current, slot_id);
            (current, next, clear_scene)
        };
        self.persist_background_registry(&next).await?;
        self.turn_off_camera_pictures(&current, &next).await;
        if clear_scene {
            let _ = self.apply_working_background(None).await;
        }
        Ok(next)
    }

    /// Plan 264 C2: every camera whose Background is a picture that just left
    /// the library (`before` to `after`) turns Off. The managed file stays on
    /// disk and registers again at the next launch, so without this the
    /// camera would keep showing a picture that is gone from Images and from
    /// every picker, across relaunches. The selected camera's commit carries
    /// it to the live stage at once, as a pick does (no toast: Images'
    /// confirmation said so first). Any camera that is not selected is
    /// written only and takes it when it renders.
    async fn turn_off_camera_pictures(
        self: &Arc<Self>,
        before: &BackgroundAssetRegistry,
        after: &BackgroundAssetRegistry,
    ) {
        let gone = pictures_leaving_library(before, after);
        if gone.is_empty() {
            return;
        }
        let layout = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let mut settings = StudioSettings::load(inner.settings.get(keys::SETTINGS));
            let Some(next) = backgrounds_without_pictures(settings.get("cameraBackgrounds"), &gone)
            else {
                return;
            };
            settings.set("cameraBackgrounds", next);
            let write = SettingWrite::Put {
                key: keys::SETTINGS.to_string(),
                value: settings.stored(),
            };
            if let Err(error) = inner.stage_writes(&[write], &self.config.logger) {
                self.config.logger.warn(format!(
                    "[backgrounds] a camera's background was not turned off: {}",
                    error.message
                ));
                return;
            }
            string(inner.capture.config["sources"].get("cameraId"))
                .filter(|id| !id.is_empty())
                .map(|camera| {
                    super::camera_background::camera_output_layout(
                        &inner.capture.config["layout"],
                        Some(camera),
                        &settings,
                    )
                })
        };
        self.publish();
        let _ = self.flush_settings().await;
        if let Some(layout) = layout {
            let _ = self
                .request_layout_transaction(
                    layout,
                    TransactionOptions {
                        quiet: true,
                        ..TransactionOptions::default()
                    },
                )
                .await;
        }
    }

    /// Restores an empty slot's curated built-in picture (`restoreSlotDefault`).
    pub async fn restore_background_slot_default(
        self: &Arc<Self>,
        slot_id: &str,
    ) -> Result<BackgroundAssetRegistry, RpcError> {
        let next = {
            let current = self.background_registry();
            restore_slot_default(&current, slot_id)
        };
        self.persist_background_registry(&next).await?;
        Ok(next)
    }

    /// Links an imported asset into `slot_id` and persists the registry
    /// (`importIntoSlot`).
    pub async fn import_background_into_slot(
        self: &Arc<Self>,
        slot_id: &str,
        asset: BackgroundAsset,
    ) -> Result<BackgroundAssetRegistry, RpcError> {
        let (current, next, reapply) = {
            let mut guard = self.lock();
            let current = guard.background_registry();
            let was_active = current.active_slot_id.as_deref() == Some(slot_id);
            let next = import_into_slot(&current, slot_id, asset);
            let reapply = was_active
                .then(|| saved_background_for_slot(&next, slot_id))
                .flatten();
            (current, next, reapply)
        };
        self.persist_background_registry(&next).await?;
        self.turn_off_camera_pictures(&current, &next).await;
        if let Some(saved) = reapply {
            let _ = self.apply_working_background(Some(&saved)).await;
        }
        Ok(next)
    }

    /// Imports an OBS background into `slot_id`, persists the updated registry,
    /// and applies that slot to the working scene (`withObsBackground`).
    pub async fn import_and_apply_background_slot(
        self: &Arc<Self>,
        slot_id: &str,
        picture: &ManagedBackground,
        now: &str,
    ) -> Result<bool, RpcError> {
        let current = self.background_registry();
        let mut next = current.clone();
        if !BackgroundLibrary::import_and_apply(&mut next, slot_id, picture, now) {
            return Ok(false);
        }
        self.persist_background_registry(&next).await?;
        self.turn_off_camera_pictures(&current, &next).await;
        if let Some(saved) = saved_background_for_slot(&next, slot_id) {
            let _ = self.apply_working_background(Some(&saved)).await;
        }
        Ok(true)
    }

    /// Renames an asset in the background registry (`renameAsset`).
    pub async fn rename_background_asset(
        self: &Arc<Self>,
        asset_id: &str,
        name: &str,
    ) -> Result<BackgroundAssetRegistry, RpcError> {
        let current = self.background_registry();
        let next = rename_asset(&current, asset_id, name);
        if next != current {
            self.persist_background_registry(&next).await?;
        }
        Ok(next)
    }

    /// Updates an asset's style defaults and re-applies live when that asset
    /// is currently on the working scene (`setAssetStyle`).
    pub async fn set_background_asset_style(
        self: &Arc<Self>,
        asset_id: &str,
        patch: &BackgroundStylePatch,
    ) -> Result<BackgroundAssetRegistry, RpcError> {
        let (next, changed, live_saved) = {
            let mut guard = self.lock();
            let current = guard.background_registry();
            let next = set_asset_style(&current, asset_id, patch);
            let changed = next != current;
            let on_scene = guard
                .scenes
                .switch
                .working_background
                .as_ref()
                .and_then(|bg| bg.get("assetId"))
                .and_then(Value::as_str)
                == Some(asset_id);
            let live_saved = on_scene
                .then(|| {
                    next.assets
                        .get(asset_id)
                        .and_then(saved_background_for_asset)
                })
                .flatten();
            (next, changed, live_saved)
        };
        if changed {
            self.persist_background_registry(&next).await?;
            if let Some(saved) = live_saved {
                let _ = self.apply_working_background(Some(&saved)).await;
            }
        }
        Ok(next)
    }

    /// Resets an asset's style defaults and re-applies live when active.
    pub async fn reset_background_asset_style(
        self: &Arc<Self>,
        asset_id: &str,
    ) -> Result<BackgroundAssetRegistry, RpcError> {
        let (next, changed, live_saved) = {
            let mut guard = self.lock();
            let current = guard.background_registry();
            let next = reset_asset_style(&current, asset_id);
            let changed = next != current;
            let on_scene = guard
                .scenes
                .switch
                .working_background
                .as_ref()
                .and_then(|bg| bg.get("assetId"))
                .and_then(Value::as_str)
                == Some(asset_id);
            let live_saved = on_scene
                .then(|| {
                    next.assets
                        .get(asset_id)
                        .and_then(saved_background_for_asset)
                })
                .flatten();
            (next, changed, live_saved)
        };
        if changed {
            self.persist_background_registry(&next).await?;
            if let Some(saved) = live_saved {
                let _ = self.apply_working_background(Some(&saved)).await;
            }
        }
        Ok(next)
    }

    /// Edits style fields directly on the working scene's current background
    /// (used by the "In this scene" row even when its slot was removed,
    /// matching `applyWorkingBackgroundStyle`).
    pub async fn apply_working_background_style(
        self: &Arc<Self>,
        patch: &BackgroundStylePatch,
    ) -> Result<(), SwitchRefusal> {
        let Some(mut saved) = ({
            let guard = self.lock();
            snapshot_background(guard.scenes.switch.working_background.as_ref())
        }) else {
            return Ok(());
        };
        if let Some(obj) = saved.as_object_mut() {
            if let Some(fit) = patch.fit {
                obj.insert("fit".into(), json!(fit.as_str()));
            }
            if let Some(v) = patch.scale {
                obj.insert("scale".into(), number_value(v));
            }
            if let Some(v) = patch.offset_x {
                obj.insert("offsetX".into(), number_value(v));
            }
            if let Some(v) = patch.offset_y {
                obj.insert("offsetY".into(), number_value(v));
            }
            if let Some(v) = patch.blur_px {
                obj.insert("blurPx".into(), number_value(v));
            }
            if let Some(v) = patch.dim_percent {
                obj.insert("dimPercent".into(), number_value(v));
            }
            if let Some(v) = patch.saturation_percent {
                obj.insert("saturationPercent".into(), number_value(v));
            }
            if let Some(v) = patch.vignette_percent {
                obj.insert("vignettePercent".into(), number_value(v));
            }
            if let Some(v) = patch.visibility_percent {
                obj.insert("visibilityPercent".into(), number_value(v));
            }
        }
        self.apply_working_background(Some(&saved)).await
    }

    /// Updates a live background's stored choices and re-applies live when it
    /// is currently active.
    pub async fn set_live_background_settings(
        self: &Arc<Self>,
        live_id: &str,
        patch: &LiveBackgroundSettingsPatch,
    ) -> Result<BackgroundAssetRegistry, RpcError> {
        let (next, changed, live_saved) = {
            let mut guard = self.lock();
            let current = guard.background_registry();
            let next = set_live_background_settings(&current, live_id, patch);
            let changed = next != current;
            let on_scene = guard
                .scenes
                .switch
                .working_background
                .as_ref()
                .and_then(|bg| bg.get("live"))
                .and_then(|live| live.get("id"))
                .and_then(Value::as_str)
                == Some(live_id);
            let live_saved = on_scene
                .then(|| saved_background_for_live(&next, live_id))
                .flatten();
            (next, changed, live_saved)
        };
        if changed {
            self.persist_background_registry(&next).await?;
            if let Some(saved) = live_saved {
                let _ = self.apply_working_background(Some(&saved)).await;
            }
        }
        Ok(next)
    }

    /// Marks an imported slot as `missing-file` when its file is gone and the
    /// slot still points at that asset (`markSlotMissingIfAssetMatches`).
    pub async fn mark_background_slot_missing(
        self: &Arc<Self>,
        slot_id: &str,
        asset_id: &str,
        asset_path: &str,
    ) -> Result<BackgroundAssetRegistry, RpcError> {
        let current = self.background_registry();
        let next = mark_slot_missing_if_asset_matches(&current, slot_id, asset_id, asset_path);
        if next != current {
            self.persist_background_registry(&next).await?;
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use serde_json::json;
    use videorc_protocol::ui_settings::{
        UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
    };
    use videorc_protocol::{
        AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendHealth, DeviceList,
        PreviewScreenStartParams, PreviewScreenStatus, RecordingStatus, Scene, SessionStopParams,
        StartSessionParams,
    };

    use super::*;
    use crate::assets::background_registry::{
        BackgroundFit, IntrinsicSlotStatus, NumericStyleField, create_imported_asset,
    };
    use crate::client::methods::RemoteIntentAckParams;
    use crate::studio::{StudioBackend, StudioConfig};

    struct StoreBackend {
        entries: Mutex<BTreeMap<String, Value>>,
        revision: Mutex<u64>,
    }

    impl StoreBackend {
        fn with_entries(entries: BTreeMap<String, Value>) -> Self {
            Self {
                entries: Mutex::new(entries),
                revision: Mutex::new(1),
            }
        }

        fn stored_value(&self, key: &str) -> Option<Value> {
            self.entries.lock().unwrap().get(key).cloned()
        }
    }

    impl StudioBackend for StoreBackend {
        async fn health(&self) -> Result<BackendHealth, RpcError> {
            Err(RpcError::not_connected("health.ping"))
        }

        async fn devices(&self) -> Result<DeviceList, RpcError> {
            Err(RpcError::not_connected("devices.list"))
        }

        async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
            Err(RpcError::not_connected("recording.status"))
        }

        async fn scene(&self) -> Result<Scene, RpcError> {
            Err(RpcError::not_connected("scene.get"))
        }

        async fn settings_get(
            &self,
            _params: UiSettingsGetParams,
        ) -> Result<UiSettingsSnapshot, RpcError> {
            Ok(UiSettingsSnapshot {
                revision: *self.revision.lock().unwrap(),
                local_storage_migrated: true,
                entries: self.entries.lock().unwrap().clone(),
            })
        }

        async fn settings_set(
            &self,
            params: UiSettingsSetParams,
        ) -> Result<UiSettingsChange, RpcError> {
            let mut entries = self.entries.lock().unwrap();
            for (key, value) in &params.put {
                entries.insert(key.clone(), value.clone());
            }
            for key in &params.delete {
                entries.remove(key);
            }
            let mut revision = self.revision.lock().unwrap();
            *revision += 1;
            Ok(UiSettingsChange {
                revision: *revision,
                put: params.put,
                delete: params.delete,
                writer: params.writer,
            })
        }

        async fn session_start(
            &self,
            _params: StartSessionParams,
        ) -> Result<RecordingStatus, RpcError> {
            Err(RpcError::not_connected("session.start"))
        }

        async fn session_stop(
            &self,
            _params: SessionStopParams,
        ) -> Result<RecordingStatus, RpcError> {
            Err(RpcError::not_connected("session.stop"))
        }

        async fn audio_processing_update(
            &self,
            _params: AudioProcessingUpdateParams,
        ) -> Result<AudioProcessingUpdateResult, RpcError> {
            Err(RpcError::not_connected("audio.processing.update"))
        }

        async fn remote_intent_ack(&self, _params: RemoteIntentAckParams) -> Result<(), RpcError> {
            Err(RpcError::not_connected("remote.intent.ack"))
        }

        async fn remote_surface_publish(&self, _snapshot: Value) -> Result<(), RpcError> {
            Err(RpcError::not_connected("remote.surface.publish"))
        }

        async fn preview_screen_start(
            &self,
            _params: PreviewScreenStartParams,
        ) -> Result<PreviewScreenStatus, RpcError> {
            Err(RpcError::not_connected("preview.screen.start"))
        }
    }

    async fn hydrated_studio(backend: Arc<StoreBackend>) -> Arc<Studio<StoreBackend>> {
        let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
        let snapshot = backend
            .settings_get(UiSettingsGetParams::default())
            .await
            .unwrap();
        {
            let mut guard = studio.lock();
            guard.connection = crate::studio::Connection::Connected { pid: 1 };
            guard.settings.hydrate(snapshot);
        }
        studio.publish();
        studio
    }

    #[tokio::test]
    async fn studio_hydrates_electron_registry_and_persists_slot_mutations() {
        let electron_fixture = json!({
            "version": 2,
            "slots": [
                { "id": "bg-01", "defaultLabel": "Code Demo", "assetId": "builtin-bg-01", "status": "ready" },
                { "id": "bg-02", "defaultLabel": "Product Launch", "assetId": "builtin-bg-02", "status": "ready" },
                { "id": "bg-03", "defaultLabel": "Tutorial", "assetId": null, "status": "empty" },
                { "id": "bg-04", "defaultLabel": "Livestream", "assetId": "builtin-bg-04", "status": "ready" },
                { "id": "bg-05", "defaultLabel": "Minimal Desk", "assetId": "builtin-bg-05", "status": "ready" },
                { "id": "bg-06", "defaultLabel": "Podcast", "assetId": "builtin-bg-06", "status": "ready" },
                { "id": "bg-07", "defaultLabel": "Webinar", "assetId": "builtin-bg-07", "status": "ready" },
                { "id": "bg-08", "defaultLabel": "Dark Mode", "assetId": "builtin-bg-08", "status": "ready" },
                { "id": "bg-09", "defaultLabel": "Light Mode", "assetId": "builtin-bg-09", "status": "ready" },
                { "id": "bg-10", "defaultLabel": "Focus", "assetId": "builtin-bg-10", "status": "ready" }
            ],
            "assets": {
                "builtin-bg-01": {
                    "id": "builtin-bg-01",
                    "name": "Dev Desk",
                    "kind": "builtin",
                    "assetPath": "/assets/code-demo-HASH.webp",
                    "thumbnailPath": "/assets/code-demo-HASH.webp",
                    "status": "ready",
                    "styleDefaults": { "fit": "fill", "scale": 100, "offsetX": 0, "offsetY": 0, "blurPx": 0, "dimPercent": 0, "saturationPercent": 100, "vignettePercent": 0, "visibilityPercent": 20 },
                    "createdAt": "2026-06-15T00:00:00.000Z",
                    "updatedAt": "2026-06-15T00:00:00.000Z"
                }
            },
            "activeSlotId": null,
            "bundledPresetVersion": 1,
            "live": { "activeId": null, "settings": {} }
        });
        let mut initial = BTreeMap::new();
        initial.insert(
            keys::BACKGROUND_ASSETS.to_string(),
            Value::String(serde_json::to_string(&electron_fixture).unwrap()),
        );
        let backend = Arc::new(StoreBackend::with_entries(initial));
        let studio = hydrated_studio(backend.clone()).await;

        let loaded = studio.snapshot().background_registry;
        assert_eq!(loaded.slot("bg-03").unwrap().asset_id, None);
        assert_eq!(loaded.assets.get("builtin-bg-01").unwrap().name, "Dev Desk");

        // Restore bg-03, remove bg-04, import into bg-04, rename & edit style.
        let restored = studio
            .restore_background_slot_default("bg-03")
            .await
            .unwrap();
        assert_eq!(
            restored.slot("bg-03").unwrap().asset_id.as_deref(),
            Some("builtin-bg-03")
        );

        let removed = studio.remove_background_slot("bg-04").await.unwrap();
        assert_eq!(removed.slot("bg-04").unwrap().asset_id, None);
        assert_eq!(
            removed.slot("bg-04").unwrap().status,
            IntrinsicSlotStatus::Empty
        );

        let custom = create_imported_asset(
            "custom-wall",
            "Brick Wall",
            "videorc-asset://background/custom-wall.png",
            None,
            "2026-11-29T09:00:00Z",
        );
        studio
            .import_background_into_slot("bg-04", custom)
            .await
            .unwrap();
        studio
            .rename_background_asset("custom-wall", "Warm Brick")
            .await
            .unwrap();
        studio
            .set_background_asset_style(
                "custom-wall",
                &BackgroundStylePatch {
                    fit: Some(BackgroundFit::Fit),
                    ..BackgroundStylePatch::field(NumericStyleField::BlurPx, 8.0)
                },
            )
            .await
            .unwrap();

        // Reload a fresh Studio from the persisted backend store and verify Electron v2 parity.
        let stored_raw = backend
            .stored_value(keys::BACKGROUND_ASSETS)
            .expect("persisted videorc.backgroundAssets");
        assert!(stored_raw.is_string(), "stored as JSON text like Electron");
        let studio2 = hydrated_studio(backend.clone()).await;
        let reloaded = studio2.snapshot().background_registry;
        assert_eq!(
            reloaded.slot("bg-03").unwrap().asset_id.as_deref(),
            Some("builtin-bg-03")
        );
        assert_eq!(
            reloaded.slot("bg-04").unwrap().asset_id.as_deref(),
            Some("custom-wall")
        );
        let asset = reloaded.assets.get("custom-wall").unwrap();
        assert_eq!(asset.name, "Warm Brick");
        assert_eq!(asset.style_defaults.fit, BackgroundFit::Fit);
        assert_eq!(asset.style_defaults.blur_px, 8.0);
    }

    /// Plan 264 C2: Replace image… and Remove on a picture cameras show
    /// turn those cameras' backgrounds Off in the stored settings (so no
    /// relaunch brings the gone picture back), and leave the rest alone.
    #[tokio::test]
    async fn removing_or_replacing_a_camera_picture_turns_those_cameras_off() {
        let pick = |asset: &str| json!({"mode": "image", "blurPct": 70, "edges": "balanced", "assetId": asset});
        let mut initial = BTreeMap::new();
        initial.insert(
            keys::SETTINGS.to_string(),
            Value::String(
                json!({
                    "cameraBackgrounds": {
                        "cam-a": pick("custom-office"),
                        "cam-b": pick("custom-office"),
                        "cam-c": pick("builtin-bg-03"),
                        "cam-d": pick("builtin-bg-06"),
                        "cam-e": {"mode": "blur", "blurPct": 70, "edges": "balanced"}
                    }
                })
                .to_string(),
            ),
        );
        let backend = Arc::new(StoreBackend::with_entries(initial));
        let studio = hydrated_studio(backend.clone()).await;
        let stored_cameras = |backend: &StoreBackend| {
            let raw = backend.stored_value(keys::SETTINGS).unwrap();
            let text = raw.as_str().map_or_else(|| raw.to_string(), str::to_string);
            serde_json::from_str::<Value>(&text).unwrap()["cameraBackgrounds"].clone()
        };

        // Replace image… on bg-03: its built-in leaves, so cam-c goes Off.
        let office = create_imported_asset(
            "custom-office",
            "My office",
            "videorc-asset://background/custom-office.jpg",
            None,
            "2026-12-15T00:00:00Z",
        );
        studio
            .import_background_into_slot("bg-03", office)
            .await
            .unwrap();
        let cameras = stored_cameras(&backend);
        assert_eq!(cameras["cam-c"]["mode"], "off");
        assert_eq!(cameras["cam-a"]["mode"], "image");
        assert_eq!(cameras["cam-d"]["mode"], "image");

        // Importing into an empty slot drops nothing: no write.
        let before = backend.stored_value(keys::SETTINGS);
        studio.remove_background_slot("bg-10").await.unwrap();
        let wall = create_imported_asset(
            "custom-wall",
            "Wall",
            "videorc-asset://background/custom-wall.jpg",
            None,
            "2026-12-15T00:00:00Z",
        );
        studio
            .import_background_into_slot("bg-10", wall)
            .await
            .unwrap();
        assert_eq!(backend.stored_value(keys::SETTINGS), before);

        // Remove the office: both cameras that show it go Off.
        studio.remove_background_slot("bg-03").await.unwrap();
        let cameras = stored_cameras(&backend);
        assert_eq!(cameras["cam-a"]["mode"], "off");
        assert_eq!(cameras["cam-b"]["mode"], "off");
        assert_eq!(cameras["cam-d"], pick("builtin-bg-06"));
        assert_eq!(cameras["cam-e"]["mode"], "blur");

        // A fresh Studio (a relaunch) reads them Off.
        let studio2 = hydrated_studio(backend.clone()).await;
        let settings = studio2.snapshot().settings.studio;
        let reloaded = settings.get("cameraBackgrounds").unwrap();
        assert_eq!(reloaded["cam-a"]["mode"], "off");
        assert_eq!(reloaded["cam-c"]["mode"], "off");
    }
}
