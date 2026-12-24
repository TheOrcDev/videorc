//! Plan 279 M2a: the pool every local camera and the SRT Camera live in.
//!
//! A pool entry is one [`PreviewCameraSlot`]: a camera with its own status,
//! recovery, effect stage, transition gate and frame store. The **main**
//! entry is the camera the scenes show. In M2a it is the only one, so the
//! pool is today's single slot under a new name; M2b adds the entries beside
//! it, keyed by their `SourceKey`.
//!
//! A start, a stop or a recovery finds its entry once and keeps it to the
//! end, so work that began on one camera can never finish on another.
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::{Mutex, OwnedMutexGuard, TryLockError};

use crate::preview_camera::{
    PreviewCameraRuntime, PreviewCameraSlot, initial_preview_camera_state,
};
use crate::source_registry::SourceKey;

#[derive(Debug, Clone)]
pub struct CameraPool {
    main: Arc<StdMutex<PreviewCameraSlot>>,
}

impl Default for CameraPool {
    fn default() -> Self {
        Self {
            main: Arc::new(StdMutex::new(Arc::new(Mutex::new(
                initial_preview_camera_state(),
            )))),
        }
    }
}

impl CameraPool {
    /// The entry of the camera the scenes show.
    pub fn main(&self) -> PreviewCameraSlot {
        Arc::clone(
            &self
                .main
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    /// The entry a start of `key` runs on. With a pool of one every camera
    /// takes the main entry, the SRT Camera like any other.
    pub fn entry_for_start(&self, _key: &SourceKey) -> PreviewCameraSlot {
        self.main()
    }

    /// The main entry, locked. If another entry became the main one while
    /// this waited, it waits for that one instead.
    pub async fn lock_main(&self) -> OwnedMutexGuard<PreviewCameraRuntime> {
        loop {
            let entry = self.main();
            let guard = Arc::clone(&entry).lock_owned().await;
            if Arc::ptr_eq(&entry, &self.main()) {
                return guard;
            }
        }
    }

    pub fn try_lock_main(&self) -> Result<OwnedMutexGuard<PreviewCameraRuntime>, TryLockError> {
        self.main().try_lock_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_pool_of_one_gives_every_camera_the_main_entry() {
        let pool = CameraPool::default();
        let main = pool.main();
        for key in [
            SourceKey::camera("camera:avfoundation-native:616263"),
            SourceKey::camera(crate::srt_camera::SRT_CAMERA_ID),
        ] {
            assert!(Arc::ptr_eq(&main, &pool.entry_for_start(&key)));
        }
        // A clone of the app state shares the pool, not a copy of it.
        assert!(Arc::ptr_eq(&main, &pool.clone().main()));
        let held = pool.lock_main().await;
        assert!(pool.try_lock_main().is_err());
        drop(held);
        assert!(pool.try_lock_main().is_ok());
    }
}
