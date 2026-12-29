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
use videorc_app_core::ai_keys::{KeyEngine, KeyVault, Opened, hand_over, sidekick_company, status};
use videorc_app_core::client::{BackendSocket, RpcError};
use videorc_protocol::ai_keys::AiKeysStatus;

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

/// The last look into the key store couldn't tell whether keys are saved. The
/// Settings page says that instead of "no key".
static CANT_TELL: AtomicBool = AtomicBool::new(false);

/// Whether the person chose their own key for Sidekick. The app's Premium
/// locks around reading chat ask this: on an own key it needs neither Premium
/// nor a sign-in. Everything else of Sidekick keeps its lock.
static SIDEKICK_ON_OWN_KEY: LazyLock<watch::Sender<bool>> =
    LazyLock::new(|| watch::Sender::new(false));

pub fn sidekick_on_own_key() -> bool {
    *SIDEKICK_ON_OWN_KEY.borrow()
}

pub fn watch_sidekick() -> watch::Receiver<bool> {
    SIDEKICK_ON_OWN_KEY.subscribe()
}

pub fn note_status(status: &AiKeysStatus) {
    let own = sidekick_company(status).is_some();
    SIDEKICK_ON_OWN_KEY.send_if_modified(|now| std::mem::replace(now, own) != own);
}

/// Counts the hand-overs that ended, for a page that was open meanwhile.
static HANDED_OVER: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

pub fn hand_overs() -> watch::Receiver<u64> {
    HANDED_OVER.subscribe()
}

/// Something may be left in the key store that the page doesn't show.
pub fn note_cant_tell() {
    CANT_TELL.store(true, Ordering::Relaxed);
}

pub fn cant_tell() -> bool {
    CANT_TELL.load(Ordering::Relaxed)
}

/// The Secret Service as the core's key store.
#[cfg(target_os = "linux")]
struct Keyring {
    store: videorc_app_core::desktop::linux::secret_store::SecretStore<
        crate::platform::linux::secrets::SecretService,
    >,
    /// The last refusal was about one locked database beside an open one: the
    /// others can still be read, and nobody was asked anything.
    one_of_several: bool,
}

#[cfg(target_os = "linux")]
impl Keyring {
    /// Only for a read: a save or a removal that met a locked database has
    /// asked already.
    fn note<T>(
        &mut self,
        answer: Result<T, videorc_app_core::desktop::linux::secret_store::StoreError>,
        read: bool,
    ) -> Result<T, String> {
        answer.map_err(|error| {
            self.one_of_several = read && error.cause.contains("could not be checked");
            error.cause
        })
    }
}

#[cfg(target_os = "linux")]
impl KeyVault for Keyring {
    fn read(&mut self, account: &str) -> Result<Option<String>, String> {
        let answer = self.store.unseal(account);
        self.note(answer, true)
    }

    fn write(&mut self, account: &str, value: &str) -> Result<(), String> {
        let answer = self.store.seal(account, value);
        self.note(answer, false)
    }

    fn remove(&mut self, account: &str) -> Result<(), String> {
        let answer = self.store.forget(account);
        self.note(answer, false)
    }

    fn shut(&self) -> bool {
        !self.store.status().available && !self.one_of_several
    }
}

/// The key store without ever asking the person for anything: for the start,
/// where a password window out of nowhere would only frighten. It only reads:
/// removing would ask.
#[cfg(target_os = "linux")]
pub fn open_vault_quietly() -> Opened<impl KeyVault> {
    // Not asked for `available` first: that check writes a test entry, and
    // KeePassXC answers every new entry with a question, so an open database
    // would never count (seen in the lab with 2.8.0). A read says enough.
    Ok(Some(Keyring {
        store: crate::platform::linux::platform().quiet_secret_store()?,
        one_of_several: false,
    }))
}

#[cfg(not(target_os = "linux"))]
pub fn open_vault_quietly() -> Opened<impl KeyVault> {
    open_vault()
}

/// The Secret Service, for something the person just asked for: reading,
/// saving and removing may show the keyring's own unlock window. What it
/// refuses is an error, never "no key".
#[cfg(target_os = "linux")]
pub fn open_vault() -> Opened<impl KeyVault> {
    Ok(Some(Keyring {
        store: crate::platform::linux::platform().secret_store()?,
        one_of_several: false,
    }))
}

/// The Mac's keychain that belongs to the signed app. It never asks.
#[cfg(target_os = "macos")]
pub fn open_vault() -> Opened<impl KeyVault> {
    crate::platform::macos::keychain::open()
}

/// Windows: the engine keeps the keys, so this is never asked.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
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

        fn shut(&self) -> bool {
            true
        }
    }

    Ok(None::<Never>)
}

/// Hands the saved keys to the engine and notes what it saw. Blocks for as
/// long as `open`'s store does.
fn look<V: KeyVault>(
    handle: &Handle,
    engine: &Engine,
    open: impl FnOnce() -> Opened<V>,
) -> Result<(), String> {
    let done = handle
        .block_on(hand_over(engine, open))
        .map_err(|failure| {
            // A saved key may not have arrived: the page offers another try.
            note_cant_tell();
            failure.to_string()
        })?;
    CANT_TELL.store(done.cant_tell(), Ordering::Relaxed);
    if let Ok(now) = handle.block_on(status(engine)) {
        note_status(&now);
    }
    if let Some(cause) = &done.store_closed {
        eprintln!("[videorc-app] saved AI keys may be waiting: {cause}");
    }
    for (provider, cause) in &done.failed {
        eprintln!(
            "[videorc-app] the saved {} key wasn't handed over: {cause}",
            provider.label()
        );
    }
    Ok(())
}

/// Settings' Try again: the person is there, so the keyring may ask.
pub fn look_again(handle: &Handle, engine: &Engine) {
    if let Err(failure) = look(handle, engine, open_vault) {
        eprintln!("[videorc-app] the saved AI keys weren't handed over: {failure}");
    }
    HANDED_OVER.send_modify(|ended| *ended += 1);
}

/// After a change the key store took: a notice from before may be outdated.
/// Never asks the person for anything.
pub fn look_after_a_change(handle: &Handle, engine: &Engine) {
    if let Err(failure) = look(handle, engine, open_vault_quietly) {
        eprintln!("[videorc-app] the saved AI keys weren't handed over: {failure}");
    }
    HANDED_OVER.send_modify(|ended| *ended += 1);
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
                let done = handle
                    .spawn_blocking(move || look(&blocking, &engine, open_vault_quietly))
                    .await;
                match done {
                    Ok(Ok(())) => {}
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
