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
use videorc_protocol::ai_keys::{AiKeyKept, AiKeyProvider, AiKeysStatus};

use crate::client::RpcError;

pub const STATUS: &str = "ai.keys.status";
pub const SET: &str = "ai.keys.set";
pub const REMOVE: &str = "ai.keys.remove";
pub const CHECK: &str = "ai.keys.check";

/// The system's key store, one entry per account name. Calls may block for as
/// long as a keyring's password prompt: never on the main thread.
pub trait KeyVault: Send {
    fn read(&mut self, account: &str) -> Result<Option<String>, String>;
    fn write(&mut self, account: &str, value: &str) -> Result<(), String>;
    /// `Ok` only when the entry is gone; none there is fine.
    fn remove(&mut self, account: &str) -> Result<(), String>;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyFailure {
    /// The engine refused or didn't answer, in its own words.
    Engine { code: String, message: String },
    /// The key store still holds the key a person wanted gone.
    NotRemoved,
}

impl std::fmt::Display for KeyFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyFailure::Engine { message, .. } => f.write_str(message),
            KeyFailure::NotRemoved => f.write_str(
                "Videorc couldn't remove the key, so it is still saved. Unlock your keyring and try again.",
            ),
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
}

/// At every engine that comes up: give it the saved keys. `open` runs only
/// when own keys are on and the app is the one that keeps them.
pub async fn hand_over<V: KeyVault>(
    engine: &impl KeyEngine,
    open: impl FnOnce() -> Option<V>,
) -> Result<HandOver, KeyFailure> {
    let status = ask(engine, STATUS, Value::Null).await?;
    let mut done = HandOver::default();
    if !status.enabled || status.engine_keeps {
        return Ok(done);
    }
    let Some(mut vault) = open() else {
        return Ok(done);
    };
    for provider in AiKeyProvider::ALL {
        let entry = match vault.read(&account(provider)) {
            Ok(None) => continue,
            // A serde error can quote what it read, so it isn't passed on.
            Ok(Some(text)) => serde_json::from_str::<KeyEntry>(&text)
                .map_err(|_| "the saved entry is damaged".to_string()),
            Err(cause) => Err(cause),
        };
        let handed = match entry {
            Ok(entry) => ask(engine, SET, entry.params(provider, AiKeyKept::App))
                .await
                .map_err(|failure| failure.to_string()),
            Err(cause) => Err(cause),
        };
        match handed {
            Ok(_) => done.handed.push(provider),
            Err(cause) => done.failed.push((provider, cause)),
        }
    }
    Ok(done)
}

/// Saves a key a person just pasted. The engine checks it first, so a slip
/// never reaches the key store. Where the store can't take it, the key works
/// until Videorc closes, and the status says so (`kept: session`).
pub async fn save<V: KeyVault>(
    engine: &impl KeyEngine,
    open: impl FnOnce() -> Option<V>,
    provider: AiKeyProvider,
    entry: KeyEntry,
) -> Result<AiKeysStatus, KeyFailure> {
    let status = ask(engine, SET, entry.params(provider, AiKeyKept::Session)).await?;
    if status.engine_keeps {
        return Ok(status);
    }
    let Some(mut vault) = open() else {
        return Ok(status);
    };
    let Ok(text) = serde_json::to_string(&entry) else {
        return Ok(status);
    };
    if vault.write(&account(provider), &text).is_err() {
        // An older key must not come back at the next start in its place.
        return match vault.remove(&account(provider)) {
            Ok(()) => Ok(status),
            Err(_) => Err(KeyFailure::NotRemoved),
        };
    }
    ask(engine, SET, entry.params(provider, AiKeyKept::App)).await
}

/// Removes a key from the store, then from the running engine. When the store
/// refuses, the engine forgets it all the same, and the person is told that
/// it is still saved.
pub async fn remove<V: KeyVault>(
    engine: &impl KeyEngine,
    open: impl FnOnce() -> Option<V>,
    provider: AiKeyProvider,
) -> Result<AiKeysStatus, KeyFailure> {
    let status = ask(engine, STATUS, Value::Null).await?;
    let in_app = status
        .keys
        .iter()
        .any(|key| key.provider == provider && key.kept == AiKeyKept::App);
    let gone = if status.engine_keeps {
        true
    } else {
        match open() {
            Some(mut vault) => vault.remove(&account(provider)).is_ok(),
            // No store to ask: only a key that was never in it is gone.
            None => !in_app,
        }
    };
    let status = ask(engine, REMOVE, json!({ "provider": provider })).await?;
    if gone {
        Ok(status)
    } else {
        Err(KeyFailure::NotRemoved)
    }
}

#[cfg(test)]
mod tests;
