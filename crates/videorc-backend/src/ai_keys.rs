//! A person's own AI keys (plan 285, S3): the engine's side of the store.
//!
//! **Switched off.** Without `VIDEORC_BYOK=1` in the engine's environment
//! every `ai.keys.*` change is refused, the status is empty, and no key store
//! is read or written.
//!
//! - The engine makes the calls, so it holds a key while it runs: in a
//!   [`Secret`], which prints as `<secret>`, can't be serialized and is wiped
//!   when it goes.
//! - It never answers with a key or a part of one. A key goes in through
//!   `ai.keys.set` and nothing brings it out.
//! - Where a key survives a restart depends on the system ([`AiKeyKept`]).
//!   On Windows the engine keeps it in its DPAPI store. On macOS and Linux
//!   the app owns the system's key store and hands the key over; the engine
//!   there writes nothing.
//! - Signing out of Videorc doesn't touch these keys: they belong to the
//!   person, not to the account.
//!
//! A key passes through a few short-lived copies this module can't wipe: the
//! socket's message, its parsed JSON and, on Windows, the secret store's
//! cache.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

use crate::own_key_text::{NeonText, Refusal, neon_model};
pub use videorc_protocol::ai_keys::{
    AiKeyCheck, AiKeyCheckState, AiKeyChoice, AiKeyKept, AiKeyPart, AiKeyProvider, AiKeyStatus,
    AiKeysStatus,
};

/// The hidden switch. Only exactly `1` turns own keys on.
pub const SWITCH_ENV: &str = "VIDEORC_BYOK";

/// Development builds only: `1` leaves the keys to the app, as a release build
/// on macOS and Linux does.
const APP_KEEPS_ENV: &str = "VIDEORC_BYOK_APP_KEEPS";

/// Development builds only: a stand-in for Neon on this computer, as
/// `http://127.0.0.1:<port>`, so a lab without internet can try a whole round.
const NEON_STAND_IN_ENV: &str = "VIDEORC_BYOK_NEON_STAND_IN";

/// Longer than any provider's key, short enough for one memory page.
const MAX_KEY_BYTES: usize = 512;
/// Shorter than this is a slip, never a key.
const MIN_KEY_BYTES: usize = 16;
const MAX_ADDRESS_BYTES: usize = 256;
/// What a Neon AI Gateway key starts with.
const NEON_KEY_PREFIX: &str = "nt_live_";

// ---------------------------------------------------------------------------
// Secret
// ---------------------------------------------------------------------------

/// Key bytes. Opened only by [`Secret::expose`], at the moment of use.
pub struct Secret {
    bytes: page::Buffer,
}

impl Secret {
    /// Takes the text and wipes it.
    fn new(text: Zeroizing<String>) -> Self {
        Self {
            bytes: page::Buffer::copy_of(text.as_bytes()),
        }
    }

    #[cfg(test)]
    pub fn for_tests(text: &str) -> Self {
        Self::new(Zeroizing::new(text.to_string()))
    }

    pub fn expose(&self) -> &str {
        // `new` took it from a `String`.
        std::str::from_utf8(self.bytes.as_slice()).unwrap_or_default()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<secret>")
    }
}

/// Where a secret's bytes sit. On Linux a crash writes the whole heap into a
/// core dump, so they get a memory page of their own that dumps leave out.
/// Windows dumps leave the heap out already (`windows_crash_dump.rs`), and a
/// macOS crash report holds no memory.
mod page {
    use zeroize::Zeroize;

    #[cfg(target_os = "linux")]
    pub struct Buffer {
        page: std::ptr::NonNull<u8>,
        mapped: usize,
        used: usize,
    }

    // SAFETY: the buffer owns its mapping alone and is only read once built.
    #[cfg(target_os = "linux")]
    unsafe impl Send for Buffer {}
    #[cfg(target_os = "linux")]
    unsafe impl Sync for Buffer {}

    #[cfg(target_os = "linux")]
    impl Buffer {
        pub fn copy_of(bytes: &[u8]) -> Self {
            // SAFETY: `sysconf` reads a constant of the system.
            let page_size = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
                .ok()
                .filter(|size| *size > 0)
                .unwrap_or(4096);
            let mapped = bytes.len().max(1).div_ceil(page_size) * page_size;
            // SAFETY: a new private mapping, not backed by a file; the result
            // is checked before use.
            let address = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    mapped,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            let page = match std::ptr::NonNull::new(address.cast::<u8>()) {
                Some(page) if address != libc::MAP_FAILED => page,
                _ => std::alloc::handle_alloc_error(
                    std::alloc::Layout::array::<u8>(mapped)
                        .unwrap_or(std::alloc::Layout::new::<u8>()),
                ),
            };
            // SAFETY: `page` is `mapped` writable bytes owned here, and
            // `bytes.len() <= mapped`. Leaving the page out of dumps is asked
            // for before the bytes arrive; a kernel that refuses only loses
            // that protection.
            unsafe {
                libc::madvise(address, mapped, libc::MADV_DONTDUMP);
                // A helper program started from here never sees it either.
                libc::madvise(address, mapped, libc::MADV_WIPEONFORK);
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), page.as_ptr(), bytes.len());
            }
            Self {
                page,
                mapped,
                used: bytes.len(),
            }
        }

        pub fn as_slice(&self) -> &[u8] {
            // SAFETY: `used` bytes were written in `copy_of`.
            unsafe { std::slice::from_raw_parts(self.page.as_ptr(), self.used) }
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for Buffer {
        fn drop(&mut self) {
            // SAFETY: the mapping is ours, still mapped, and nothing borrows
            // it any more.
            unsafe {
                std::slice::from_raw_parts_mut(self.page.as_ptr(), self.used).zeroize();
                libc::munmap(self.page.as_ptr().cast(), self.mapped);
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub struct Buffer(Box<[u8]>);

    #[cfg(not(target_os = "linux"))]
    impl Buffer {
        pub fn copy_of(bytes: &[u8]) -> Self {
            Self(bytes.into())
        }

        pub fn as_slice(&self) -> &[u8] {
            &self.0
        }
    }

    #[cfg(not(target_os = "linux"))]
    impl Drop for Buffer {
        fn drop(&mut self) {
            self.0.zeroize();
        }
    }
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// A refusal, in words that never hold what was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError {
    pub code: &'static str,
    pub message: String,
}

impl KeyError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn off() -> Self {
        Self::new("ai-keys-off", "Your own AI keys aren't available yet.")
    }

    fn params() -> Self {
        Self::new(
            "invalid-params",
            "Expected { provider, key, address?, kept?, savedAt? }.",
        )
    }
}

// ---------------------------------------------------------------------------
// Checks before anything is kept
// ---------------------------------------------------------------------------

/// A key as pasted, without the white space around it.
fn checked_key(
    provider: AiKeyProvider,
    pasted: Zeroizing<String>,
) -> Result<Zeroizing<String>, KeyError> {
    let invalid = |message: String| Err(KeyError::new("ai-key-invalid", message));
    let key = Zeroizing::new(pasted.trim().to_string());
    if key.is_empty() {
        return invalid("Paste your key first.".into());
    }
    if key.contains("://") {
        return invalid("That is an address, not a key.".into());
    }
    if key.len() < MIN_KEY_BYTES
        || key.len() > MAX_KEY_BYTES
        || !key.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return invalid(format!(
            "That doesn't look like a {} key. Copy the whole key and paste it again.",
            provider.label()
        ));
    }
    let is_neon = key.starts_with(NEON_KEY_PREFIX);
    match provider {
        // Neon has other keys, which open a person's databases. Only the
        // gateway's own kind may land here.
        AiKeyProvider::NeonGateway if !is_neon => invalid(format!(
            "That isn't a Neon AI Gateway key. It starts with {NEON_KEY_PREFIX}."
        )),
        AiKeyProvider::VercelGateway | AiKeyProvider::Deepgram if is_neon => {
            invalid("That looks like a Neon key. Add it under Neon AI Gateway.".into())
        }
        _ => Ok(key),
    }
}

/// `https://<branch>-api.ai.<cell>.<region>.aws.neon.tech`, however it was
/// pasted. Databases, files and functions live under `.neon.tech` as well,
/// so nothing looser is accepted: the key goes to this address.
fn checked_neon_address(pasted: &str) -> Result<String, KeyError> {
    let invalid = || {
        KeyError::new(
            "ai-key-address-invalid",
            "That isn't a Neon AI Gateway address. In Neon, open Connect, choose AI Gateway and copy the address from there.",
        )
    };
    let pasted = pasted.trim().to_ascii_lowercase();
    if pasted.is_empty() || pasted.len() > MAX_ADDRESS_BYTES {
        return Err(invalid());
    }
    let rest = pasted.strip_prefix("https://").unwrap_or(&pasted);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let host = rest.strip_suffix("/v1").unwrap_or(rest);
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    let shaped = matches!(
        labels.as_slice(),
        [branch, "ai", _cell, _region, "aws", "neon", "tech"]
            if branch.strip_suffix("-api").is_some_and(|name| !name.is_empty())
    );
    if shaped && labels.iter().all(|label| label_ok(label)) {
        Ok(format!("https://{host}"))
    } else {
        Err(invalid())
    }
}

fn checked_address(
    provider: AiKeyProvider,
    pasted: Option<&str>,
) -> Result<Option<String>, KeyError> {
    match (provider, pasted) {
        (AiKeyProvider::NeonGateway, address) => {
            checked_neon_address(address.unwrap_or_default()).map(Some)
        }
        (_, None) => Ok(None),
        // The others have one fixed address: a key must not be sent anywhere
        // a caller chose.
        (_, Some(_)) => Err(KeyError::params()),
    }
}

// ---------------------------------------------------------------------------
// The engine's own store
// ---------------------------------------------------------------------------

/// What the store holds for one key.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredKey {
    key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    address: Option<String>,
    saved_at: String,
}

impl Drop for StoredKey {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

/// A place keys survive a restart in.
pub trait KeyStore: Send + Sync {
    fn read(&self, provider: AiKeyProvider) -> anyhow::Result<Option<String>>;
    fn write(&self, provider: AiKeyProvider, value: &str) -> anyhow::Result<()>;
    /// Removes the key and reads the place again: `Ok` means it is gone.
    fn remove(&self, provider: AiKeyProvider) -> anyhow::Result<()>;
}

/// `secrets.rs`: DPAPI on Windows, the 0600 file in development builds.
struct SecretsFile;

fn secret_ref(provider: AiKeyProvider) -> String {
    format!("ai.key.{}", provider.id())
}

impl KeyStore for SecretsFile {
    fn read(&self, provider: AiKeyProvider) -> anyhow::Result<Option<String>> {
        crate::secrets::try_get_secret(&secret_ref(provider))
    }

    fn write(&self, provider: AiKeyProvider, value: &str) -> anyhow::Result<()> {
        crate::secrets::put_secret(&secret_ref(provider), value)
    }

    fn remove(&self, provider: AiKeyProvider) -> anyhow::Result<()> {
        crate::secrets::delete_secret_and_confirm(&secret_ref(provider))
    }
}

// ---------------------------------------------------------------------------
// The key ring
// ---------------------------------------------------------------------------

/// The model an account answered with, once one did.
pub type SettledModel = Arc<Mutex<Option<&'static str>>>;

struct Held {
    /// The model this account answered with last. A new key asks anew.
    model: SettledModel,
    secret: Arc<Secret>,
    address: Option<String>,
    kept: AiKeyKept,
    saved_at: String,
}

/// Where the choices are kept: a plain setting, because they hold no secret.
pub const CHOICES_SETTING: &str = "ai_key_choices";

/// The keys of this run, and what the person chose them for.
pub struct AiKeyRing {
    enabled: bool,
    store: Option<Box<dyn KeyStore>>,
    held: Mutex<BTreeMap<AiKeyProvider, Held>>,
    choices: Mutex<BTreeMap<AiKeyPart, AiKeyChoice>>,
    /// See [`NEON_STAND_IN_ENV`]. Always `None` in a release build.
    neon_stand_in: Option<String>,
}

impl AiKeyRing {
    /// The engine's ring, as its environment and system say.
    pub fn from_env() -> Self {
        let enabled = switch_is_on(std::env::var(SWITCH_ENV).ok().as_deref());
        // macOS and Linux release builds keep keys in the app. A development
        // build keeps them here everywhere, so it needs no signing.
        // For a test of the app's half it can be told not to.
        let app_keeps = std::env::var(APP_KEEPS_ENV).ok();
        let engine_keeps =
            engine_keeps(cfg!(windows), cfg!(debug_assertions), app_keeps.as_deref());
        let mut ring = Self::new(
            enabled,
            engine_keeps.then(|| Box::new(SecretsFile) as Box<dyn KeyStore>),
        );
        ring.neon_stand_in = neon_stand_in(
            cfg!(debug_assertions),
            std::env::var(NEON_STAND_IN_ENV).ok().as_deref(),
        );
        ring
    }

    fn new(enabled: bool, store: Option<Box<dyn KeyStore>>) -> Self {
        let ring = Self {
            enabled,
            store,
            held: Mutex::default(),
            choices: Mutex::default(),
            neon_stand_in: None,
        };
        if ring.enabled {
            ring.load();
        }
        ring
    }

    /// The ring with the saved choices. Switched off they aren't even read.
    pub fn with_choices(
        self,
        load: impl FnOnce() -> anyhow::Result<Option<Vec<AiKeyChoice>>>,
    ) -> Self {
        if self.enabled {
            let saved = load()
                .map(Option::unwrap_or_default)
                .unwrap_or_else(|error| {
                    // Not knowing isn't "Videorc's cloud": the part stops and asks
                    // the person again.
                    tracing::warn!(error = %format!("{error:#}"), "Could not read who answers");
                    vec![AiKeyChoice {
                        part: AiKeyPart::Sidekick,
                        provider: AiKeyProvider::NeonGateway,
                        consented: false,
                    }]
                });
            self.choices()
                .extend(saved.into_iter().map(|choice| (choice.part, choice)));
        }
        self
    }

    fn choices(&self) -> MutexGuard<'_, BTreeMap<AiKeyPart, AiKeyChoice>> {
        self.choices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `ai.keys.choose`: who answers for a part from now on. No provider is
    /// Videorc's cloud. A choice stays when its key goes, so the part stops
    /// and says why; it never moves to the cloud by itself.
    pub fn choose(
        &self,
        params: Value,
        save: impl FnOnce(&[AiKeyChoice]) -> anyhow::Result<()>,
    ) -> Result<AiKeysStatus, KeyError> {
        if !self.enabled {
            return Err(KeyError::off());
        }
        let ChooseParams {
            part,
            provider,
            consented,
        } = serde_json::from_value(params).map_err(|_| {
            KeyError::new("invalid-params", "Expected { part, provider, consented }.")
        })?;
        let mut choices = self.choices();
        let mut next = choices.clone();
        match provider {
            Some(provider) => {
                if !crate::ai_route::part_runs_on(part, provider) {
                    return Err(KeyError::new(
                        "ai-key-choice-invalid",
                        format!("Sidekick can't run on a {} key yet.", provider.label()),
                    ));
                }
                next.insert(
                    part,
                    AiKeyChoice {
                        part,
                        provider,
                        consented,
                    },
                );
            }
            None => {
                next.remove(&part);
            }
        }
        // Saved first: a choice that would be gone at the next start must not
        // look made.
        save(&next.values().cloned().collect::<Vec<_>>()).map_err(|error| {
            tracing::warn!(error = %format!("{error:#}"), "Could not save who answers");
            KeyError::new(
                "ai-key-choice-not-saved",
                "Videorc couldn't save your choice. Try again.",
            )
        })?;
        *choices = next;
        drop(choices);
        Ok(self.status())
    }

    /// The person's choice for `part`, and whether its key is here now.
    pub fn choice(&self, part: AiKeyPart) -> Option<(AiKeyChoice, bool)> {
        let choice = self.choices().get(&part).cloned()?;
        let has_key = self.held().contains_key(&choice.provider);
        Some((choice, has_key))
    }

    /// A ring that is on, with Sidekick set to a Neon key; `with_key` adds
    /// an invented one.
    #[cfg(test)]
    pub fn sidekick_on_neon_for_tests(with_key: bool, stand_in: Option<String>) -> Self {
        let mut ring = Self::new(true, None);
        ring.neon_stand_in = stand_in;
        if with_key {
            ring.set(serde_json::json!({
                "provider": "neon-gateway",
                "key": "nt_live_invented0123456789",
                "address": "https://br-test-moon-123-api.ai.c-2.us-east-1.aws.neon.tech",
                "kept": "session",
            }))
            .unwrap();
        }
        ring.choose(
            serde_json::json!({ "part": "sidekick", "provider": "neon-gateway", "consented": true }),
            |_| Ok(()),
        )
        .unwrap();
        ring
    }

    fn held(&self) -> MutexGuard<'_, BTreeMap<AiKeyProvider, Held>> {
        self.held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn load(&self) {
        let Some(store) = &self.store else { return };
        for provider in AiKeyProvider::ALL {
            // The reasons name a file or a system call, never its content.
            let stored = match store.read(provider) {
                Ok(Some(text)) => Zeroizing::new(text),
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(
                        provider = provider.id(),
                        error = %format!("{error:#}"),
                        "Could not read a saved AI key"
                    );
                    continue;
                }
            };
            // A serde error can quote what it read, so it isn't logged.
            let Ok(stored) = serde_json::from_str::<StoredKey>(&stored) else {
                tracing::warn!(provider = provider.id(), "A saved AI key is damaged");
                continue;
            };
            let checked = checked_key(provider, Zeroizing::new(stored.key.clone()))
                .and_then(|key| Ok((key, checked_address(provider, stored.address.as_deref())?)));
            let Ok((key, address)) = checked else {
                tracing::warn!(provider = provider.id(), "A saved AI key is damaged");
                continue;
            };
            self.held().insert(
                provider,
                Held {
                    model: Arc::default(),
                    secret: Arc::new(Secret::new(key)),
                    address,
                    kept: AiKeyKept::Engine,
                    saved_at: stored.saved_at.clone(),
                },
            );
        }
    }

    pub fn status(&self) -> AiKeysStatus {
        AiKeysStatus {
            enabled: self.enabled,
            engine_keeps: self.store.is_some(),
            keys: self
                .held()
                .iter()
                .map(|(provider, held)| AiKeyStatus {
                    provider: *provider,
                    kept: held.kept,
                    saved_at: held.saved_at.clone(),
                })
                .collect(),
            choices: self.choices().values().cloned().collect(),
        }
    }

    /// `ai.keys.set`: a key the person just pasted, or one the app read from
    /// the system's key store and hands over at start (`savedAt` set).
    pub fn set(&self, params: Value) -> Result<AiKeysStatus, KeyError> {
        if !self.enabled {
            return Err(KeyError::off());
        }
        let SetParams {
            provider,
            key,
            address,
            kept,
            saved_at,
        } = SetParams::take(params)?;
        let key = checked_key(provider, key)?;
        let address = checked_address(provider, address.as_deref())?;
        let saved_at = saved_at
            .unwrap_or_else(Utc::now)
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        let mut held = self.held();
        let kept = match &self.store {
            Some(store) => {
                let stored = StoredKey {
                    key: key.to_string(),
                    address: address.clone(),
                    saved_at: saved_at.clone(),
                };
                let text = serde_json::to_string(&stored)
                    .map(Zeroizing::new)
                    .map_err(|_| not_saved())?;
                store.write(provider, &text).map_err(|error| {
                    tracing::warn!(
                        provider = provider.id(),
                        error = %format!("{error:#}"),
                        "Could not save an AI key"
                    );
                    not_saved()
                })?;
                AiKeyKept::Engine
            }
            None => kept,
        };
        held.insert(
            provider,
            Held {
                model: Arc::default(),
                secret: Arc::new(Secret::new(key)),
                address,
                kept,
                saved_at,
            },
        );
        drop(held);
        Ok(self.status())
    }

    /// `ai.keys.remove`. Nothing to remove is fine; a key that is still there
    /// afterwards is an error, and stays in the status.
    pub fn remove(&self, params: Value) -> Result<AiKeysStatus, KeyError> {
        if !self.enabled {
            return Err(KeyError::off());
        }
        let provider = provider_of(params)?;
        let mut held = self.held();
        if let Some(store) = &self.store {
            store.remove(provider).map_err(|error| {
                tracing::warn!(
                    provider = provider.id(),
                    error = %format!("{error:#}"),
                    "Could not remove an AI key"
                );
                KeyError::new(
                    "ai-key-not-removed",
                    "Videorc couldn't remove the key, so it is still saved. Try again.",
                )
            })?;
        }
        held.remove(&provider);
        drop(held);
        Ok(self.status())
    }

    /// `ai.keys.check`: asks the company whether the saved key works. Free
    /// for the person: no model runs.
    pub async fn check(&self, params: Value) -> Result<AiKeyCheck, KeyError> {
        if !self.enabled {
            return Err(KeyError::off());
        }
        let provider = provider_of(params)?;
        if self.for_call(provider).is_none() {
            return Err(KeyError::new("ai-key-missing", "Add a key first."));
        }
        match (provider, self.neon()) {
            (AiKeyProvider::NeonGateway, Some((neon, _))) => {
                let models = match neon {
                    Ok(neon) => neon.models().await,
                    Err(refusal) => Err(refusal),
                };
                Ok(neon_check(models))
            }
            // Vercel and Deepgram follow with their own slices.
            _ => Ok(AiKeyCheck {
                provider,
                state: AiKeyCheckState::Unknown,
                problem: None,
                message: "Key saved. Videorc will know when you use it.".to_string(),
            }),
        }
    }

    /// What the support file must never hold, for its last pass by exact
    /// match: every saved key, whatever its shape, and a person's own gateway
    /// address, because it names their account. Nothing while switched off.
    pub fn known_secrets(&self) -> Vec<String> {
        self.held()
            .values()
            .flat_map(|held| {
                let address = held
                    .address
                    .as_deref()
                    .and_then(|address| address.strip_prefix("https://"))
                    .map(str::to_string);
                [Some(held.secret.expose().to_string()), address]
            })
            .flatten()
            .collect()
    }

    /// Neon's client for the saved key, and the model it settled on.
    pub fn neon(&self) -> Option<(Result<NeonText, Refusal>, SettledModel)> {
        let model = self
            .held()
            .get(&AiKeyProvider::NeonGateway)
            .map(|held| held.model.clone())?;
        let (secret, address) = self.for_call(AiKeyProvider::NeonGateway)?;
        let neon = match &self.neon_stand_in {
            Some(base) => NeonText::stand_in(base, secret),
            None => NeonText::new(&address?, secret),
        };
        Some((neon, model))
    }

    /// What a call to `provider` needs: its key, and the address when the
    /// person has one of their own.
    pub fn for_call(&self, provider: AiKeyProvider) -> Option<(Arc<Secret>, Option<String>)> {
        self.held()
            .get(&provider)
            .map(|held| (held.secret.clone(), held.address.clone()))
    }
}

/// What a check found, for the person.
fn neon_check(models: Result<Vec<String>, Refusal>) -> AiKeyCheck {
    let result = models.and_then(|offered| neon_model(&offered));
    let (state, problem, message) = match result {
        Ok(_) => (AiKeyCheckState::Works, None, "Works. Sidekick only."),
        Err(refusal) => (
            if refusal.may_pass() {
                AiKeyCheckState::Unknown
            } else {
                AiKeyCheckState::Refused
            },
            Some(refusal.code().to_string()),
            match refusal {
                // A check doesn't try again by itself.
                Refusal::TooFast(_) => "Neon asked for a short pause. Check again in a moment.",
                _ => refusal.neon_message(),
            },
        ),
    };
    AiKeyCheck {
        provider: AiKeyProvider::NeonGateway,
        state,
        problem,
        message: message.to_string(),
    }
}

fn not_saved() -> KeyError {
    KeyError::new(
        "ai-key-not-saved",
        "Videorc couldn't save the key on this computer. Nothing was kept.",
    )
}

/// Windows always, a development build unless it is told otherwise, and never
/// a macOS or Linux release build, whatever its environment says.
fn engine_keeps(windows: bool, development: bool, app_keeps: Option<&str>) -> bool {
    windows || (development && app_keeps != Some("1"))
}

/// Only in a development build, and only this computer itself: a key never
/// goes to another address than the one it belongs to.
fn neon_stand_in(development: bool, value: Option<&str>) -> Option<String> {
    let port = value?.strip_prefix("http://127.0.0.1:")?;
    (development && port.parse::<u16>().is_ok_and(|port| port > 0))
        .then(|| format!("http://127.0.0.1:{port}"))
}

fn switch_is_on(value: Option<&str>) -> bool {
    value == Some("1")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OnlyProvider {
    provider: AiKeyProvider,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChooseParams {
    part: AiKeyPart,
    provider: Option<AiKeyProvider>,
    #[serde(default)]
    consented: bool,
}

fn provider_of(params: Value) -> Result<AiKeyProvider, KeyError> {
    serde_json::from_value::<OnlyProvider>(params)
        .map(|params| params.provider)
        .map_err(|_| KeyError::new("invalid-params", "Expected { provider }."))
}

struct SetParams {
    provider: AiKeyProvider,
    key: Zeroizing<String>,
    address: Option<String>,
    kept: AiKeyKept,
    saved_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetParamsRest {
    provider: AiKeyProvider,
    #[serde(default)]
    address: Option<String>,
    /// What the app did with it, where the engine keeps nothing.
    #[serde(default)]
    kept: Option<AiKeyKept>,
    #[serde(default)]
    saved_at: Option<DateTime<Utc>>,
}

impl SetParams {
    /// Lifts the key out before serde sees the rest, so no error can quote
    /// it.
    fn take(mut params: Value) -> Result<Self, KeyError> {
        let key = match params.as_object_mut().and_then(|map| map.remove("key")) {
            Some(Value::String(key)) => Zeroizing::new(key),
            _ => return Err(KeyError::params()),
        };
        let rest: SetParamsRest = serde_json::from_value(params).map_err(|_| KeyError::params())?;
        let kept = match rest.kept {
            None => AiKeyKept::Session,
            Some(kept @ (AiKeyKept::App | AiKeyKept::Session)) => kept,
            // Only the engine says that the engine keeps a key.
            Some(AiKeyKept::Engine) => return Err(KeyError::params()),
        };
        Ok(Self {
            provider: rest.provider,
            key,
            address: rest.address,
            kept,
            saved_at: rest.saved_at,
        })
    }
}

#[cfg(test)]
mod tests;
