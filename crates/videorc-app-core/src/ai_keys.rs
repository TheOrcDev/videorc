//! A person's own AI keys (plan 285, S3): the app's half of the store.
//!
//! On macOS and Linux the app owns the system's key store; the engine only
//! holds a key while it runs. So the app hands every saved key over when an
//! engine comes up, and saves or removes one in both places. On Windows, and
//! in development builds, the engine keeps keys itself (`engineKeeps`) and
//! the app's store is never opened.
//!
//! Switched off, the engine says `enabled: false` and nothing here opens the
//! system's key store, so nobody is asked for a keyring password for a
//! feature they can't see.
//!
//! No error or log line of this module holds a key: a store's reason and the
//! engine's refusals name none, and [`KeyEntry`] prints without it.

use std::future::Future;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use videorc_protocol::ai_keys::{AiKeyKept, AiKeyPart, AiKeyProvider, AiKeysStatus};
use zeroize::{Zeroize, Zeroizing};

use crate::client::RpcError;

pub const STATUS: &str = "ai.keys.status";
pub const SET: &str = "ai.keys.set";
pub const REMOVE: &str = "ai.keys.remove";
pub const CHECK: &str = "ai.keys.check";
pub const CHOOSE: &str = "ai.keys.choose";

/// What the engine knows now.
pub async fn status(engine: &impl KeyEngine) -> Result<AiKeysStatus, KeyFailure> {
    ask(engine, STATUS, Value::Null).await
}

/// Who answers for Sidekick from now on: a company, with the person's OK for
/// it, or Videorc's cloud.
pub async fn choose_sidekick(
    engine: &impl KeyEngine,
    provider: Option<AiKeyProvider>,
) -> Result<AiKeysStatus, KeyFailure> {
    let params = serde_json::json!({
        "part": AiKeyPart::Sidekick,
        "provider": provider,
        "consented": provider.is_some(),
    });
    ask(engine, CHOOSE, params).await
}

/// The company the person chose for Sidekick, whether it can answer or not.
pub fn sidekick_company(status: &AiKeysStatus) -> Option<AiKeyProvider> {
    status
        .choices
        .iter()
        .find(|choice| status.enabled && choice.part == AiKeyPart::Sidekick)
        .map(|choice| choice.provider)
}

/// The system's key store, one entry per account name. Calls may block for as
/// long as a keyring's password prompt: never on the main thread.
pub trait KeyVault: Send {
    fn read(&mut self, account: &str) -> Result<Option<String>, String>;
    fn write(&mut self, account: &str, value: &str) -> Result<(), String>;
    /// `Ok` only when the entry is gone; none there is fine.
    fn remove(&mut self, account: &str) -> Result<(), String>;
    /// Asked after a refusal: whether the store is shut, by a cancelled
    /// password window above all. Every further call would ask again.
    fn shut(&self) -> bool;
}

/// The engine, over the app's own (admin) connection.
pub trait KeyEngine: Sync {
    fn admin_request(
        &self,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send;
}

/// The entry's name in the system's key store.
pub fn account(provider: AiKeyProvider) -> String {
    format!("ai.key.{}", provider.id())
}

/// What a person typed, or what the store held.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyEntry {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub saved_at: String,
}

impl std::fmt::Debug for KeyEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyEntry(<secret>)")
    }
}

impl Drop for KeyEntry {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl KeyEntry {
    pub fn new(key: String, address: Option<String>) -> Self {
        Self {
            key,
            address,
            saved_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        }
    }

    fn params(&self, provider: AiKeyProvider, kept: AiKeyKept) -> Value {
        let mut params = json!({
            "provider": provider,
            "key": self.key,
            "kept": kept,
            "savedAt": self.saved_at,
        });
        if let Some(address) = &self.address {
            params["address"] = json!(address);
        }
        params
    }
}

/// The system's key store as the app finds it. `Ok(None)`: Videorc uses none
/// on this system, so no copy can be in one. `Err`: there is one, or was, and
/// it can't be opened now (a locked keyring, no session bus), so what it
/// holds isn't known.
pub type Opened<V> = Result<Option<V>, String>;

/// The system's key store as a person knows it.
pub const KEY_STORE: &str = if cfg!(target_os = "macos") {
    "Mac's keychain"
} else {
    "keyring"
};

/// What a person can do when it refuses.
pub const WHAT_HELPS: &str = if cfg!(target_os = "macos") {
    "Try again. If it keeps happening, restart your Mac."
} else {
    "Unlock your keyring and try again. With KeePassXC, unlock or close every locked database first, also those that have nothing to do with Videorc."
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyFailure {
    /// The engine refused or didn't answer, in its own words.
    Engine { code: String, message: String },
    /// The key store refused to let go of the key: it is still saved.
    NotRemoved,
    /// The key store can't be opened, so nobody knows whether the key is
    /// still in it.
    StoreClosed,
}

impl KeyFailure {
    /// The engine looked at the key or its address and refused it.
    fn is_about_the_key(&self) -> bool {
        matches!(self, KeyFailure::Engine { code, .. }
            if code == "ai-key-invalid" || code == "ai-key-address-invalid")
    }
}

impl std::fmt::Display for KeyFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyFailure::Engine { message, .. } => f.write_str(message),
            KeyFailure::NotRemoved => write!(
                f,
                "Videorc couldn't remove the key, so it is still saved. {WHAT_HELPS}"
            ),
            KeyFailure::StoreClosed => write!(
                f,
                "Videorc can't look into your {KEY_STORE}, so the key may still be in it. {WHAT_HELPS}"
            ),
        }
    }
}

/// What a save or a removal left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub status: AiKeysStatus,
    /// The key store couldn't be asked or changed, so an older copy may be in
    /// it and come back at the next start. The person is told.
    pub older_copy_may_remain: bool,
}

impl Done {
    fn clean(status: AiKeysStatus) -> Self {
        Self {
            status,
            older_copy_may_remain: false,
        }
    }
}

fn status_of(method: &str, answer: Result<Value, RpcError>) -> Result<AiKeysStatus, KeyFailure> {
    let value = answer.map_err(|error| KeyFailure::Engine {
        code: error.code,
        message: error.message,
    })?;
    serde_json::from_value(value).map_err(|_| KeyFailure::Engine {
        code: "invalid-result".into(),
        message: format!("Videorc's engine gave an unreadable answer to {method}."),
    })
}

async fn ask(
    engine: &impl KeyEngine,
    method: &str,
    params: Value,
) -> Result<AiKeysStatus, KeyFailure> {
    status_of(method, engine.admin_request(method, params).await)
}

/// What a hand-over did, for the log. Never a key.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HandOver {
    pub handed: Vec<AiKeyProvider>,
    /// Companies whose saved key couldn't be read or was refused, with why.
    pub failed: Vec<(AiKeyProvider, String)>,
    /// Why the key store couldn't be opened: saved keys may be waiting in it.
    pub store_closed: Option<String>,
    /// A place for a key couldn't be read (a locked database), or a saved key
    /// didn't reach the engine: nobody can tell from the engine's keys what is
    /// saved.
    pub unread: bool,
}

impl HandOver {
    /// Whether "no key" would be a guess.
    pub fn cant_tell(&self) -> bool {
        self.unread || self.store_closed.is_some()
    }
}

/// At every engine that comes up: give it the saved keys. `open` runs only
/// when own keys are on and the app is the one that keeps them.
pub async fn hand_over<V: KeyVault>(
    engine: &impl KeyEngine,
    open: impl FnOnce() -> Opened<V>,
) -> Result<HandOver, KeyFailure> {
    let status = ask(engine, STATUS, Value::Null).await?;
    let mut done = HandOver::default();
    if !status.enabled || status.engine_keeps {
        return Ok(done);
    }
    let mut vault = match open() {
        Ok(Some(vault)) => vault,
        Ok(None) => return Ok(done),
        Err(cause) => {
            done.store_closed = Some(cause);
            return Ok(done);
        }
    };
    for provider in AiKeyProvider::ALL {
        let held = status.keys.iter().find(|key| key.provider == provider);
        match held.map(|key| key.kept) {
            // The engine has it from this store already.
            Some(AiKeyKept::App | AiKeyKept::Engine) => continue,
            // Pasted later than whatever the store holds, and the store
            // refused it then. The older one goes; it never takes its place.
            Some(AiKeyKept::Session) => {
                if let Err(cause) = vault.remove(&account(provider)) {
                    done.unread = true;
                    done.failed.push((provider, cause));
                    if vault.shut() {
                        break;
                    }
                }
                continue;
            }
            None => {}
        }
        let entry = match vault.read(&account(provider)) {
            Ok(None) => continue,
            // A serde error can quote what it read, so it isn't passed on.
            Ok(Some(text)) => serde_json::from_str::<KeyEntry>(&Zeroizing::new(text))
                .map_err(|_| "the saved entry is damaged".to_string()),
            Err(cause) => {
                done.unread = true;
                if vault.shut() {
                    // One Cancel is one answer: the next read would ask again.
                    done.failed.push((provider, cause));
                    break;
                }
                Err(cause)
            }
        };
        let handed = match entry {
            Ok(entry) => match ask(engine, SET, entry.params(provider, AiKeyKept::App)).await {
                Ok(_) => Ok(()),
                Err(failure) => {
                    // Refused as no key at all, the entry is damaged. Anything
                    // else: a good key is saved and the engine lacks it.
                    done.unread |= !failure.is_about_the_key();
                    Err(failure.to_string())
                }
            },
            Err(cause) => Err(cause),
        };
        match handed {
            Ok(()) => done.handed.push(provider),
            Err(cause) => done.failed.push((provider, cause)),
        }
    }
    Ok(done)
}

/// Saves a key a person just pasted. The engine checks it first, so a slip
/// never reaches the key store. Where the store can't take it, the key works
/// until Videorc closes, and the status says so (`kept: session`).
///
/// `could_look`: the last look into the store saw everything in it
/// ([`HandOver::cant_tell`] was false), so a key the engine doesn't have
/// isn't there either.
pub async fn save<V: KeyVault>(
    engine: &impl KeyEngine,
    open: impl FnOnce() -> Opened<V>,
    provider: AiKeyProvider,
    entry: KeyEntry,
    could_look: bool,
) -> Result<Done, KeyFailure> {
    let before = ask(engine, STATUS, Value::Null).await?;
    let older_copy_possible = !could_look || before.keys.iter().any(|key| key.provider == provider);
    let status = ask(engine, SET, entry.params(provider, AiKeyKept::Session)).await?;
    if status.engine_keeps {
        return Ok(Done::clean(status));
    }
    let mut vault = match open() {
        Ok(Some(vault)) => vault,
        Ok(None) => return Ok(Done::clean(status)),
        Err(_) => {
            return Ok(Done {
                status,
                older_copy_may_remain: older_copy_possible,
            });
        }
    };
    let account = account(provider);
    let written = serde_json::to_string(&entry)
        .map(Zeroizing::new)
        .map_err(|error| error.to_string())
        .and_then(|text| vault.write(&account, &text));
    if written.is_ok() {
        let status = ask(engine, SET, entry.params(provider, AiKeyKept::App)).await?;
        return Ok(Done::clean(status));
    }
    if vault.shut() {
        // One Cancel is one answer: looking or cleaning up would ask again.
        return Ok(Done {
            status,
            older_copy_may_remain: older_copy_possible,
        });
    }
    // An older key must not come back at the next start in this one's place.
    // Without one there is nothing to worry about.
    let clean = matches!(vault.read(&account), Ok(None)) || vault.remove(&account).is_ok();
    Ok(Done {
        status,
        older_copy_may_remain: !clean,
    })
}

/// Removes a key from the store, then from the running engine.
///
/// While the store refuses, the engine keeps its copy too: the page goes on
/// showing the key as saved, which it is, and Remove can be pressed again.
/// Only a key that lasts until Videorc closes goes from the engine although
/// the store is shut or refuses, and the answer says that an older one may be
/// in there.
pub async fn remove<V: KeyVault>(
    engine: &impl KeyEngine,
    open: impl FnOnce() -> Opened<V>,
    provider: AiKeyProvider,
) -> Result<Done, KeyFailure> {
    let status = ask(engine, STATUS, Value::Null).await?;
    let mut older_copy_may_remain = false;
    // Switched off, the engine's refusal below is the answer, and the store
    // stays shut.
    if status.enabled && !status.engine_keeps {
        let refused = match open() {
            Ok(Some(mut vault)) => vault
                .remove(&account(provider))
                .err()
                .map(|_| KeyFailure::NotRemoved),
            Ok(None) => None,
            Err(_) => Some(KeyFailure::StoreClosed),
        };
        if let Some(refused) = refused {
            let session_only = status
                .keys
                .iter()
                .any(|key| key.provider == provider && key.kept == AiKeyKept::Session);
            if !session_only {
                return Err(refused);
            }
            older_copy_may_remain = true;
        }
    }
    let status = ask(engine, REMOVE, json!({ "provider": provider })).await?;
    Ok(Done {
        status,
        older_copy_may_remain,
    })
}

#[cfg(test)]
mod tests;
