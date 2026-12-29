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
    /// Locked, and every password window is cancelled.
    cancelled: bool,
    asked: usize,
}

impl Disk {
    fn ask(&mut self) -> Result<(), String> {
        if self.cancelled {
            self.asked += 1;
            return Err("the prompt was dismissed".into());
        }
        Ok(())
    }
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
        let mut disk = self.0.lock().unwrap();
        disk.ask()?;
        if disk.refuse_read {
            return Err("the keyring is locked".into());
        }
        Ok(disk.entries.get(account).cloned())
    }

    fn write(&mut self, account: &str, value: &str) -> Result<(), String> {
        let mut disk = self.0.lock().unwrap();
        disk.ask()?;
        if disk.refuse_write {
            return Err("the keyring is locked".into());
        }
        disk.entries.insert(account.into(), value.into());
        Ok(())
    }

    fn remove(&mut self, account: &str) -> Result<(), String> {
        let mut disk = self.0.lock().unwrap();
        disk.ask()?;
        if disk.refuse_remove {
            return Err("the keyring is locked".into());
        }
        disk.entries.remove(account);
        Ok(())
    }

    fn shut(&self) -> bool {
        self.0.lock().unwrap().cancelled
    }
}

/// The engine's rules as `videorc-backend/src/ai_keys.rs` keeps them.
struct Engine {
    enabled: bool,
    keeps: bool,
    /// Gone in the middle of a hand-over.
    silent: bool,
    held: Mutex<BTreeMap<AiKeyProvider, (String, AiKeyKept, String)>>,
}

impl Engine {
    fn new(enabled: bool, keeps: bool) -> Self {
        Self {
            enabled,
            keeps,
            silent: false,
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
            choices: Vec::new(),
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
        if method != STATUS && self.silent {
            return Err(RpcError::new(method, "timeout", "No answer."));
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

fn never() -> Opened<Vault> {
    panic!("the system's key store must stay closed")
}

fn no_store() -> Opened<Vault> {
    Ok(None)
}

fn shut() -> Opened<Vault> {
    Err("the keyring is locked".into())
}

fn kept(done: &Done) -> Vec<(AiKeyProvider, AiKeyKept)> {
    let keys = done.status.keys.iter();
    keys.map(|key| (key.provider, key.kept)).collect()
}

#[tokio::test]
async fn switched_off_the_key_store_is_never_opened() {
    let engine = Engine::new(false, false);
    assert_eq!(
        hand_over(&engine, never).await.unwrap(),
        HandOver::default()
    );
    for refused in [
        save(&engine, never, VERCEL, entry(KEY), true)
            .await
            .unwrap_err(),
        remove(&engine, never, VERCEL).await.unwrap_err(),
    ] {
        assert!(matches!(refused, KeyFailure::Engine { code, .. } if code == "ai-keys-off"));
    }
}

#[tokio::test]
async fn where_the_engine_keeps_keys_the_app_stays_out() {
    let engine = Engine::new(true, true);
    hand_over(&engine, never).await.unwrap();
    let saved = save(&engine, never, VERCEL, entry(KEY), true)
        .await
        .unwrap();
    assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::Engine)]);
    let removed = remove(&engine, never, VERCEL).await.unwrap();
    assert!(removed.status.keys.is_empty() && !removed.older_copy_may_remain);
}

#[tokio::test]
async fn a_saved_key_is_handed_to_every_new_engine() {
    let vault = Vault::default();
    let open = || Ok(Some(vault.clone()));
    let first = Engine::new(true, false);
    let saved = save(&first, open, VERCEL, entry(KEY), true).await.unwrap();
    assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::App)]);
    assert!(!saved.older_copy_may_remain);

    let next = Engine::new(true, false);
    let done = hand_over(&next, open).await.unwrap();
    assert_eq!(done.handed, [VERCEL]);
    assert!(done.failed.is_empty() && done.store_closed.is_none());
    assert!(!done.cant_tell());
    assert_eq!(next.key(VERCEL).as_deref(), Some(KEY));
    assert_eq!(next.status(), saved.status, "saved when it was, not again");
}

#[tokio::test]
async fn a_refused_key_never_reaches_the_key_store() {
    let engine = Engine::new(true, false);
    save(&engine, never, VERCEL, entry("short"), true)
        .await
        .unwrap_err();
}

#[tokio::test]
async fn on_a_system_without_a_store_a_key_lasts_until_videorc_closes() {
    let engine = Engine::new(true, false);
    let saved = save(&engine, no_store, VERCEL, entry(KEY), true)
        .await
        .unwrap();
    assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::Session)]);
    assert!(!saved.older_copy_may_remain);
    let removed = remove(&engine, no_store, VERCEL).await.unwrap();
    assert!(removed.status.keys.is_empty() && !removed.older_copy_may_remain);
}

/// The review of #3598, 3: the first key into a store that refuses is a key
/// for this run, not a failed removal.
#[tokio::test]
async fn a_first_key_the_store_refuses_works_until_videorc_closes() {
    let vault = Vault::default();
    {
        let mut disk = vault.0.lock().unwrap();
        disk.refuse_write = true;
        disk.refuse_remove = true;
    }
    let engine = Engine::new(true, false);
    let open = || Ok(Some(vault.clone()));
    let saved = save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::Session)]);
    assert!(!saved.older_copy_may_remain, "the store said there is none");
    // A store that says nothing at all may hold an older one, unless the last
    // look saw everything in it.
    for could_look in [true, false] {
        let engine = Engine::new(true, false);
        let saved = save(&engine, shut, VERCEL, entry(KEY), could_look)
            .await
            .unwrap();
        assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::Session)]);
        assert_eq!(saved.older_copy_may_remain, !could_look);
        // In place of a key for this run it always may: that one can stand
        // for a saved one the store wouldn't change.
        let saved = save(&engine, shut, VERCEL, entry(OTHER), could_look)
            .await
            .unwrap();
        assert!(saved.older_copy_may_remain);
    }
}

/// Seen in the lab with a real keyring: one Cancel was followed by two more
/// questions.
#[tokio::test]
async fn one_cancel_is_one_answer() {
    let vault = Vault::default();
    let open = || Ok(Some(vault.clone()));
    let engine = Engine::new(true, false);
    let cancel = |cancelled| {
        let mut disk = vault.0.lock().unwrap();
        disk.cancelled = cancelled;
        std::mem::take(&mut disk.asked)
    };
    // A first key: nothing older can be there.
    cancel(true);
    let saved = save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::Session)]);
    assert!(!saved.older_copy_may_remain);
    assert_eq!(cancel(false), 1);
    // In place of a saved one: the old key is still in the store.
    save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    cancel(true);
    let saved = save(&engine, open, VERCEL, entry(OTHER), true)
        .await
        .unwrap();
    assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::Session)]);
    assert!(saved.older_copy_may_remain);
    assert_eq!(cancel(true), 1);
    let removed = remove(&engine, open, VERCEL).await.unwrap();
    assert!(removed.older_copy_may_remain);
    assert_eq!(cancel(false), 1);
}

#[tokio::test]
async fn a_failed_replacement_never_hides_the_old_key() {
    let vault = Vault::default();
    let open = || Ok(Some(vault.clone()));
    let engine = Engine::new(true, false);
    save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    vault.0.lock().unwrap().refuse_write = true;
    let saved = save(&engine, open, VERCEL, entry(OTHER), true)
        .await
        .unwrap();
    assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::Session)]);
    assert!(!saved.older_copy_may_remain, "the old one was removed");
    assert_eq!(engine.key(VERCEL).as_deref(), Some(OTHER));
    assert!(vault.entries().is_empty());

    // And when even that fails, the person hears it.
    vault.0.lock().unwrap().refuse_write = false;
    save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    {
        let mut disk = vault.0.lock().unwrap();
        disk.refuse_write = true;
        disk.refuse_remove = true;
    }
    let saved = save(&engine, open, VERCEL, entry(OTHER), true)
        .await
        .unwrap();
    assert_eq!(kept(&saved), [(VERCEL, AiKeyKept::Session)]);
    assert!(saved.older_copy_may_remain);
}

/// The review of #3598, 1: a refused removal leaves the key in the status,
/// and pressing Remove again never turns it into "removed".
#[tokio::test]
async fn a_key_still_in_the_store_is_never_called_removed() {
    let vault = Vault::default();
    let open = || Ok(Some(vault.clone()));
    let engine = Engine::new(true, false);
    let saved = save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    vault.0.lock().unwrap().refuse_remove = true;
    for _ in 0..2 {
        assert_eq!(
            remove(&engine, open, VERCEL).await.unwrap_err(),
            KeyFailure::NotRemoved
        );
        assert_eq!(
            remove(&engine, shut, VERCEL).await.unwrap_err(),
            KeyFailure::StoreClosed
        );
        assert_eq!(engine.status(), saved.status, "still saved, still shown");
        assert_eq!(vault.entries().len(), 1);
    }
    vault.0.lock().unwrap().refuse_remove = false;
    let removed = remove(&engine, open, VERCEL).await.unwrap();
    assert!(removed.status.keys.is_empty() && !removed.older_copy_may_remain);
    assert!(vault.entries().is_empty());
}

#[tokio::test]
async fn a_shut_store_is_never_taken_for_an_empty_one() {
    // Started with a locked keyring: the engine knows of no key.
    let engine = Engine::new(true, false);
    let done = hand_over(&engine, shut).await.unwrap();
    assert_eq!(done.store_closed.as_deref(), Some("the keyring is locked"));
    assert!(done.cant_tell());
    assert_eq!(
        remove(&engine, shut, VERCEL).await.unwrap_err(),
        KeyFailure::StoreClosed
    );
    // A key for this run can go, but an older one may be in the store.
    save(&engine, shut, VERCEL, entry(KEY), true).await.unwrap();
    let removed = remove(&engine, shut, VERCEL).await.unwrap();
    assert!(removed.status.keys.is_empty() && removed.older_copy_may_remain);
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
    let done = hand_over(&engine, || Ok(Some(vault.clone())))
        .await
        .unwrap();
    assert_eq!(done.handed, [AiKeyProvider::Deepgram]);
    assert_eq!(done.failed.len(), 2);
    assert!(!format!("{done:?} {:?}", entry(KEY)).contains("canary"));

    vault.0.lock().unwrap().refuse_read = true;
    let done = hand_over(&engine, || Ok(Some(vault.clone())))
        .await
        .unwrap();
    assert_eq!(done.failed.len(), 2, "the engine has the third one already");
    let next = Engine::new(true, false);
    let done = hand_over(&next, || Ok(Some(vault.clone()))).await.unwrap();
    assert_eq!(done.failed.len(), 3, "a locked keyring is told, not hidden");
    assert!(done.cant_tell());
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

/// A keyring that never works must not make a key for this run stick.
#[tokio::test]
async fn a_key_for_this_run_can_go_although_the_store_refuses() {
    let vault = Vault::default();
    {
        let mut disk = vault.0.lock().unwrap();
        disk.refuse_write = true;
        disk.refuse_remove = true;
    }
    let open = || Ok(Some(vault.clone()));
    let engine = Engine::new(true, false);
    save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    let removed = remove(&engine, open, VERCEL).await.unwrap();
    assert!(removed.status.keys.is_empty() && removed.older_copy_may_remain);
}

#[test]
fn a_refused_removal_says_what_helps() {
    for failure in [KeyFailure::NotRemoved, KeyFailure::StoreClosed] {
        assert!(
            failure
                .to_string()
                .contains("unlock or close every locked database")
        );
    }
}

/// The review of #3607, 1: the warning stays true however often a person
/// tries and cancels.
#[tokio::test]
async fn an_old_key_is_told_of_after_every_cancelled_try() {
    let vault = Vault::default();
    let open = || Ok(Some(vault.clone()));
    let engine = Engine::new(true, false);
    save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    vault.0.lock().unwrap().cancelled = true;
    for _ in 0..3 {
        let saved = save(&engine, open, VERCEL, entry(OTHER), true)
            .await
            .unwrap();
        assert!(saved.older_copy_may_remain);
    }
    assert!(vault.entries().values().any(|text| text.contains(KEY)));
}

/// The review of #3607, 2.
#[tokio::test]
async fn one_cancel_ends_a_look_too() {
    let vault = Vault::default();
    vault.0.lock().unwrap().cancelled = true;
    let engine = Engine::new(true, false);
    let done = hand_over(&engine, || Ok(Some(vault.clone())))
        .await
        .unwrap();
    assert!(done.cant_tell());
    assert_eq!(vault.0.lock().unwrap().asked, 1);
}

/// Try again after a cancelled replacement: the newer key stays, the older
/// one leaves the store.
#[tokio::test]
async fn a_look_never_puts_an_old_key_over_a_newer_one() {
    let vault = Vault::default();
    let open = || Ok(Some(vault.clone()));
    let engine = Engine::new(true, false);
    save(&engine, open, VERCEL, entry(KEY), true).await.unwrap();
    vault.0.lock().unwrap().cancelled = true;
    save(&engine, open, VERCEL, entry(OTHER), true)
        .await
        .unwrap();
    let done = hand_over(&engine, open).await.unwrap();
    assert!(
        done.cant_tell(),
        "cancelled again: the old one is still there"
    );
    assert_eq!(engine.key(VERCEL).as_deref(), Some(OTHER));

    vault.0.lock().unwrap().cancelled = false;
    let done = hand_over(&engine, open).await.unwrap();
    assert!(!done.cant_tell());
    assert_eq!(engine.key(VERCEL).as_deref(), Some(OTHER));
    assert!(vault.entries().is_empty());
}

#[tokio::test]
async fn a_good_key_the_engine_never_got_is_no_missing_key() {
    let vault = Vault::default();
    let open = || Ok(Some(vault.clone()));
    save(&Engine::new(true, false), open, VERCEL, entry(KEY), true)
        .await
        .unwrap();
    let mut engine = Engine::new(true, false);
    engine.silent = true;
    let done = hand_over(&engine, open).await.unwrap();
    assert!(done.handed.is_empty() && done.cant_tell());
}
