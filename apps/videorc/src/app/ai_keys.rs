//! A person's own AI keys in the app (plan 285, S3): the system's key store
//! and the hand-over to every engine that comes up. The rules are the core's
//! (`videorc_app_core::ai_keys`); this is the store and the connection.
//!
//! With own keys switched off the engine says so and the key store is never
//! opened. On Windows, and in development builds, the engine keeps the keys.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::watch;
use videorc_app_core::BackendState;
use videorc_app_core::ai_keys::{KeyEngine, KeyVault, Opened, hand_over};
use videorc_app_core::client::{BackendSocket, RpcError};

/// A check waits on the company for up to 10 s.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The engine over the app's own credential.
#[derive(Clone)]
pub struct Engine {
    backend: watch::Receiver<BackendState>,
}

impl Engine {
    pub fn new(backend: watch::Receiver<BackendState>) -> Self {
        Self { backend }
    }
}

impl KeyEngine for Engine {
    async fn admin_request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let not_connected =
            || RpcError::new(method, "not-connected", "Videorc's engine isn't running.");
        let bootstrap = self
            .backend
            .borrow()
            .bootstrap()
            .cloned()
            .ok_or_else(not_connected)?;
        let socket = BackendSocket::connect(&bootstrap.admin(), TIMEOUT, TIMEOUT)
            .await
            .map_err(|_| not_connected())?;
        let result = socket.request_with_timeout(method, params, TIMEOUT).await;
        socket.close().await;
        result
    }
}

/// The key store was shut when the engine came up, so saved keys may be
/// waiting in it. The Settings page says so.
static STORE_WAS_SHUT: AtomicBool = AtomicBool::new(false);

/// Counts the hand-overs that ended, for a page that was open meanwhile.
static HANDED_OVER: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

pub fn hand_overs() -> watch::Receiver<u64> {
    HANDED_OVER.subscribe()
}

pub fn store_was_shut() -> bool {
    STORE_WAS_SHUT.load(Ordering::Relaxed)
}

/// The Secret Service. One that can't be used now is an error, never "no
/// store": a key saved earlier may be in it.
#[cfg(target_os = "linux")]
pub fn open_vault() -> Opened<impl KeyVault> {
    use crate::platform::linux::secrets::SecretService;
    use videorc_app_core::desktop::linux::secret_store::SecretStore;

    struct Keyring(SecretStore<SecretService>);

    impl KeyVault for Keyring {
        fn read(&mut self, account: &str) -> Result<Option<String>, String> {
            self.0.unseal(account).map_err(|error| error.cause)
        }

        fn write(&mut self, account: &str, value: &str) -> Result<(), String> {
            self.0.seal(account, value).map_err(|error| error.cause)
        }

        fn remove(&mut self, account: &str) -> Result<(), String> {
            self.0.forget(account).map_err(|error| error.cause)
        }
    }

    let store = crate::platform::linux::platform().secret_store()?;
    if store.status().available {
        Ok(Some(Keyring(store)))
    } else {
        Err("no keyring Videorc can use now".to_string())
    }
}

/// macOS: the keychain follows with the signed test build; until then a key
/// lasts until Videorc closes, and the page says so. Windows: the engine
/// keeps the keys, so this is never asked.
#[cfg(not(target_os = "linux"))]
pub fn open_vault() -> Opened<impl KeyVault> {
    struct Never;

    impl KeyVault for Never {
        fn read(&mut self, _: &str) -> Result<Option<String>, String> {
            Ok(None)
        }

        fn write(&mut self, _: &str, _: &str) -> Result<(), String> {
            Err("no key store".to_string())
        }

        fn remove(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    Ok(None::<Never>)
}

/// Gives every new engine the saved keys.
pub fn start(runtime: &Handle, mut backend: watch::Receiver<BackendState>) {
    let handle = runtime.clone();
    runtime.spawn(async move {
        // The engine that has its keys: its port and process.
        let mut served = None;
        loop {
            let up = backend
                .borrow_and_update()
                .bootstrap()
                .map(|bootstrap| (bootstrap.port, bootstrap.pid));
            if up.is_some() && up != served {
                served = up;
                let engine = Engine::new(backend.clone());
                let blocking = handle.clone();
                // A keyring may ask for its password: a thread of its own.
                let done = handle
                    .spawn_blocking(move || blocking.block_on(hand_over(&engine, open_vault)))
                    .await;
                match done {
                    Ok(Ok(done)) => {
                        STORE_WAS_SHUT.store(done.store_closed.is_some(), Ordering::Relaxed);
                        if let Some(cause) = done.store_closed {
                            eprintln!("[videorc-app] saved AI keys may be waiting: {cause}");
                        }
                        for (provider, cause) in done.failed {
                            eprintln!(
                                "[videorc-app] the saved {} key wasn't handed over: {cause}",
                                provider.label()
                            );
                        }
                    }
                    Ok(Err(failure)) => {
                        // Not up after all: the next change tries again.
                        served = None;
                        eprintln!("[videorc-app] the saved AI keys weren't handed over: {failure}");
                    }
                    Err(_) => served = None,
                }
                HANDED_OVER.send_modify(|ended| *ended += 1);
            }
            if backend.changed().await.is_err() {
                break;
            }
        }
    });
}
