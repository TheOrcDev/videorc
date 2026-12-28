use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use videorc_protocol::ai_keys::AiKeyStatus;

use super::*;

const VERCEL: AiKeyProvider = AiKeyProvider::VercelGateway;
const KEY: &str = "canary-one-0123456789";
const OTHER: &str = "canary-two-9876543210";

#[derive(Default)]
struct Disk {
    entries: BTreeMap<String, String>,
    refuse_write: bool,
    refuse_remove: bool,
    refuse_read: bool,
}

#[derive(Clone, Default)]
struct Vault(Arc<Mutex<Disk>>);

impl Vault {
    fn entries(&self) -> BTreeMap<String, String> {
        self.0.lock().unwrap().entries.clone()
    }
}

impl KeyVault for Vault {
    fn read(&mut self, account: &str) -> Result<Option<String>, String> {
        let disk = self.0.lock().unwrap();
        if disk.refuse_read {
            return Err("the keyring is locked".into());
        }
        Ok(disk.entries.get(account).cloned())
    }

    fn write(&mut self, account: &str, value: &str) -> Result<(), String> {
        let mut disk = self.0.lock().unwrap();
        if disk.refuse_write {
            return Err("the keyring is locked".into());
        }
        disk.entries.insert(account.into(), value.into());
        Ok(())
    }

    fn remove(&mut self, account: &str) -> Result<(), String> {
        let mut disk = self.0.lock().unwrap();
        if disk.refuse_remove {
            return Err("the keyring is locked".into());
        }
        disk.entries.remove(account);
        Ok(())
    }
}

/// The engine's rules as `videorc-backend/src/ai_keys.rs` keeps them.
struct Engine {
    enabled: bool,
    keeps: bool,
    held: Mutex<BTreeMap<AiKeyProvider, (String, AiKeyKept, String)>>,
}

impl Engine {
    fn new(enabled: bool, keeps: bool) -> Self {
        Self {
            enabled,
            keeps,
            held: Mutex::default(),
        }
    }

    fn key(&self, provider: AiKeyProvider) -> Option<String> {
        self.held
            .lock()
            .unwrap()
            .get(&provider)
            .map(|held| held.0.clone())
    }

    fn status(&self) -> AiKeysStatus {
        AiKeysStatus {
            enabled: self.enabled,
            engine_keeps: self.keeps,
            keys: self
                .held
                .lock()
                .unwrap()
                .iter()
                .map(|(provider, (_, kept, saved_at))| AiKeyStatus {
                    provider: *provider,
                    kept: *kept,
                    saved_at: saved_at.clone(),
                })
                .collect(),
        }
    }
}

impl KeyEngine for Engine {
    async fn admin_request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        if method != STATUS && !self.enabled {
            return Err(RpcError::new(method, "ai-keys-off", "Not available yet."));
        }
        if method != STATUS {
            let provider: AiKeyProvider =
                serde_json::from_value(params["provider"].clone()).unwrap();
            if method == REMOVE {
                self.held.lock().unwrap().remove(&provider);
            } else {
                let key = params["key"].as_str().unwrap().to_string();
                if key.len() < 16 {
                    return Err(RpcError::new(method, "ai-key-invalid", "Not a key."));
                }
                let kept = if self.keeps {
                    AiKeyKept::Engine
                } else {
                    serde_json::from_value(params["kept"].clone()).unwrap()
                };
                let saved_at = params["savedAt"].as_str().unwrap().to_string();
                self.held
                    .lock()
                    .unwrap()
                    .insert(provider, (key, kept, saved_at));
            }
        }
        Ok(serde_json::to_value(self.status()).unwrap())
    }
}

fn entry(key: &str) -> KeyEntry {
    KeyEntry::new(key.into(), None)
}

fn never() -> Option<Vault> {
    panic!("the system's key store must stay closed")
}

#[tokio::test]
async fn switched_off_the_key_store_is_never_opened() {
    let engine = Engine::new(false, false);
    assert_eq!(
        hand_over(&engine, never).await.unwrap(),
        HandOver::default()
    );
    let refused = save(&engine, never, VERCEL, entry(KEY)).await.unwrap_err();
    assert!(matches!(refused, KeyFailure::Engine { code, .. } if code == "ai-keys-off"));
}

#[tokio::test]
async fn where_the_engine_keeps_keys_the_app_stays_out() {
    let engine = Engine::new(true, true);
    hand_over(&engine, never).await.unwrap();
    let status = save(&engine, never, VERCEL, entry(KEY)).await.unwrap();
    assert_eq!(status.keys[0].kept, AiKeyKept::Engine);
    assert!(
        remove(&engine, never, VERCEL)
            .await
            .unwrap()
            .keys
            .is_empty()
    );
}

#[tokio::test]
async fn a_saved_key_is_handed_to_every_new_engine() {
    let vault = Vault::default();
    let open = || Some(vault.clone());
    let first = Engine::new(true, false);
    let status = save(&first, open, VERCEL, entry(KEY)).await.unwrap();
    assert_eq!(status.keys[0].kept, AiKeyKept::App);

    let next = Engine::new(true, false);
    let done = hand_over(&next, open).await.unwrap();
    assert_eq!(done.handed, [VERCEL]);
    assert!(done.failed.is_empty());
    assert_eq!(next.key(VERCEL).as_deref(), Some(KEY));
    assert_eq!(next.status(), status, "saved when it was, not again");
}

#[tokio::test]
async fn a_refused_key_never_reaches_the_key_store() {
    let vault = Vault::default();
    let engine = Engine::new(true, false);
    save(&engine, || Some(vault.clone()), VERCEL, entry("short"))
        .await
        .unwrap_err();
    assert!(vault.entries().is_empty());
}

#[tokio::test]
async fn without_a_key_store_a_key_lasts_until_videorc_closes() {
    let engine = Engine::new(true, false);
    let status = save(&engine, || None::<Vault>, VERCEL, entry(KEY))
        .await
        .unwrap();
    assert_eq!(status.keys[0].kept, AiKeyKept::Session);
    assert!(
        remove(&engine, || None::<Vault>, VERCEL)
            .await
            .unwrap()
            .keys
            .is_empty()
    );
}

#[tokio::test]
async fn a_failed_replacement_never_leaves_the_old_key_behind() {
    let vault = Vault::default();
    let open = || Some(vault.clone());
    let engine = Engine::new(true, false);
    save(&engine, open, VERCEL, entry(KEY)).await.unwrap();
    vault.0.lock().unwrap().refuse_write = true;
    let status = save(&engine, open, VERCEL, entry(OTHER)).await.unwrap();
    assert_eq!(status.keys[0].kept, AiKeyKept::Session);
    assert_eq!(engine.key(VERCEL).as_deref(), Some(OTHER));
    assert!(vault.entries().is_empty());

    // And when even that fails, the person hears it.
    vault.0.lock().unwrap().refuse_write = false;
    save(&engine, open, VERCEL, entry(KEY)).await.unwrap();
    {
        let mut disk = vault.0.lock().unwrap();
        disk.refuse_write = true;
        disk.refuse_remove = true;
    }
    assert_eq!(
        save(&engine, open, VERCEL, entry(OTHER)).await.unwrap_err(),
        KeyFailure::NotRemoved
    );
}

#[tokio::test]
async fn a_key_still_in_the_store_is_never_called_removed() {
    let vault = Vault::default();
    let open = || Some(vault.clone());
    let engine = Engine::new(true, false);
    save(&engine, open, VERCEL, entry(KEY)).await.unwrap();
    vault.0.lock().unwrap().refuse_remove = true;
    assert_eq!(
        remove(&engine, open, VERCEL).await.unwrap_err(),
        KeyFailure::NotRemoved
    );
    assert!(engine.key(VERCEL).is_none(), "the engine forgets it anyway");

    save(&engine, || None::<Vault>, VERCEL, entry(KEY))
        .await
        .unwrap();
    vault.0.lock().unwrap().refuse_remove = false;
    remove(&engine, open, VERCEL).await.unwrap();
    assert!(vault.entries().is_empty());
}

#[tokio::test]
async fn one_bad_entry_doesnt_hold_back_the_others_and_names_no_key() {
    let vault = Vault::default();
    {
        let mut disk = vault.0.lock().unwrap();
        disk.entries
            .insert(account(VERCEL), format!("{{ \"key\": \"{KEY}\", "));
        disk.entries.insert(
            account(AiKeyProvider::NeonGateway),
            serde_json::to_string(&entry("canary")).unwrap(),
        );
        disk.entries.insert(
            account(AiKeyProvider::Deepgram),
            serde_json::to_string(&entry(OTHER)).unwrap(),
        );
    }
    let engine = Engine::new(true, false);
    let done = hand_over(&engine, || Some(vault.clone())).await.unwrap();
    assert_eq!(done.handed, [AiKeyProvider::Deepgram]);
    assert_eq!(done.failed.len(), 2);
    assert!(!format!("{done:?} {:?}", entry(KEY)).contains("canary"));

    vault.0.lock().unwrap().refuse_read = true;
    let done = hand_over(&engine, || Some(vault.clone())).await.unwrap();
    assert_eq!(done.failed.len(), 3, "a locked keyring is told, not hidden");
}

#[test]
fn an_entry_has_a_name_the_linux_store_accepts() {
    for provider in AiKeyProvider::ALL {
        let name = account(provider);
        assert!(name.len() <= 64);
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        );
    }
}
