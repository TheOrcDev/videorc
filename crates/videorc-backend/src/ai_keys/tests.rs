use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;

/// Invented values, and none has the look of a real company's key except
/// where the shape itself is under test.
const VERCEL: &str = "canary-one-0123456789-vercel";
const OTHER: &str = "canary-two-9876543210-vercel";
const NEON: &str = "nt_live_canary-three-0123456789";
const NEON_HOST: &str = "br-quiet-moon-123-api.ai.c-2.us-east-1.aws.neon.tech";

#[derive(Default)]
struct Disk {
    entries: BTreeMap<AiKeyProvider, String>,
    reads: usize,
    refuse_writes: bool,
    /// A store that says yes and keeps the key anyway.
    keeps_removed: bool,
}

#[derive(Clone, Default)]
struct FakeStore(Arc<Mutex<Disk>>);

impl KeyStore for FakeStore {
    fn read(&self, provider: AiKeyProvider) -> anyhow::Result<Option<String>> {
        let mut disk = self.0.lock().unwrap();
        disk.reads += 1;
        Ok(disk.entries.get(&provider).cloned())
    }

    fn write(&self, provider: AiKeyProvider, value: &str) -> anyhow::Result<()> {
        let mut disk = self.0.lock().unwrap();
        anyhow::ensure!(!disk.refuse_writes, "the disk is full");
        disk.entries.insert(provider, value.to_string());
        Ok(())
    }

    fn remove(&self, provider: AiKeyProvider) -> anyhow::Result<()> {
        let mut disk = self.0.lock().unwrap();
        if !disk.keeps_removed {
            disk.entries.remove(&provider);
        }
        anyhow::ensure!(!disk.entries.contains_key(&provider), "still there");
        Ok(())
    }
}

fn engine_ring(store: &FakeStore) -> AiKeyRing {
    AiKeyRing::new(true, Some(Box::new(store.clone())))
}

fn app_ring() -> AiKeyRing {
    AiKeyRing::new(true, None)
}

fn key_of(ring: &AiKeyRing, provider: AiKeyProvider) -> Option<String> {
    ring.for_call(provider)
        .map(|(secret, _)| secret.expose().to_string())
}

fn code<T: std::fmt::Debug>(result: Result<T, KeyError>) -> &'static str {
    result.unwrap_err().code
}

#[test]
fn only_exactly_one_turns_own_keys_on() {
    assert!(switch_is_on(Some("1")));
    for off in [
        None,
        Some(""),
        Some("0"),
        Some("true"),
        Some("1 "),
        Some("on"),
    ] {
        assert!(!switch_is_on(off), "{off:?}");
    }
}

#[test]
fn a_release_build_on_mac_and_linux_never_keeps_keys_in_the_engine() {
    for asked in [None, Some("1"), Some("0")] {
        assert!(!engine_keeps(false, false, asked), "{asked:?}");
        assert!(engine_keeps(true, false, asked) && engine_keeps(true, true, asked));
    }
    assert!(engine_keeps(false, true, None));
    assert!(!engine_keeps(false, true, Some("1")));
}

#[test]
fn switched_off_nothing_is_read_kept_or_removed() {
    let store = FakeStore::default();
    engine_ring(&store)
        .set(json!({ "provider": "vercel-gateway", "key": VERCEL }))
        .unwrap();
    let before = store.0.lock().unwrap().entries.clone();
    store.0.lock().unwrap().reads = 0;

    let ring = AiKeyRing::new(false, Some(Box::new(store.clone())));
    assert_eq!(
        serde_json::to_value(ring.status()).unwrap(),
        json!({ "enabled": false, "engineKeeps": true, "keys": [] })
    );
    assert_eq!(
        code(ring.set(json!({ "provider": "deepgram", "key": OTHER }))),
        "ai-keys-off"
    );
    assert_eq!(
        code(ring.remove(json!({ "provider": "vercel-gateway" }))),
        "ai-keys-off"
    );
    assert!(key_of(&ring, AiKeyProvider::VercelGateway).is_none());
    let disk = store.0.lock().unwrap();
    assert_eq!(disk.reads, 0, "a switched-off ring never opens the store");
    assert_eq!(disk.entries, before);
}

#[test]
fn a_key_survives_a_restart_where_the_engine_keeps_it() {
    let store = FakeStore::default();
    let status = engine_ring(&store)
        .set(json!({
            "provider": "neon-gateway",
            "key": format!("  {NEON}\n"),
            "address": format!("https://{NEON_HOST}/v1"),
        }))
        .unwrap();
    assert_eq!(status.keys.len(), 1);
    assert_eq!(status.keys[0].kept, AiKeyKept::Engine);

    let again = engine_ring(&store);
    assert_eq!(again.status(), status);
    let (secret, address) = again.for_call(AiKeyProvider::NeonGateway).unwrap();
    assert_eq!(secret.expose(), NEON);
    assert_eq!(address.unwrap(), format!("https://{NEON_HOST}"));
}

#[test]
fn a_store_that_refuses_keeps_the_old_key_and_says_so() {
    let store = FakeStore::default();
    let ring = engine_ring(&store);
    ring.set(json!({ "provider": "vercel-gateway", "key": VERCEL }))
        .unwrap();
    store.0.lock().unwrap().refuse_writes = true;
    assert_eq!(
        code(ring.set(json!({ "provider": "vercel-gateway", "key": OTHER }))),
        "ai-key-not-saved"
    );
    assert_eq!(
        key_of(&ring, AiKeyProvider::VercelGateway).as_deref(),
        Some(VERCEL)
    );
}

#[test]
fn removing_takes_the_key_out_of_memory_and_the_store() {
    let store = FakeStore::default();
    let ring = engine_ring(&store);
    ring.set(json!({ "provider": "vercel-gateway", "key": VERCEL }))
        .unwrap();
    ring.set(json!({ "provider": "deepgram", "key": OTHER }))
        .unwrap();
    let status = ring
        .remove(json!({ "provider": "vercel-gateway" }))
        .unwrap();
    assert_eq!(status.keys.len(), 1);
    assert!(key_of(&ring, AiKeyProvider::VercelGateway).is_none());
    assert!(!format!("{:?}", store.0.lock().unwrap().entries).contains(VERCEL));
    assert_eq!(
        key_of(&engine_ring(&store), AiKeyProvider::Deepgram).as_deref(),
        Some(OTHER),
        "the other key stays"
    );
    // Nothing there is not a failure.
    ring.remove(json!({ "provider": "vercel-gateway" }))
        .unwrap();
}

#[test]
fn a_key_that_is_still_saved_is_never_called_removed() {
    let store = FakeStore::default();
    let ring = engine_ring(&store);
    ring.set(json!({ "provider": "vercel-gateway", "key": VERCEL }))
        .unwrap();
    store.0.lock().unwrap().keeps_removed = true;
    assert_eq!(
        code(ring.remove(json!({ "provider": "vercel-gateway" }))),
        "ai-key-not-removed"
    );
    assert_eq!(ring.status().keys.len(), 1);
}

#[test]
fn where_the_app_keeps_keys_the_engine_only_remembers_them() {
    let ring = app_ring();
    let status = ring
        .set(json!({
            "provider": "vercel-gateway",
            "key": VERCEL,
            "kept": "app",
            "savedAt": "2026-12-01T08:00:00Z",
        }))
        .unwrap();
    assert!(!status.engine_keeps);
    assert_eq!(status.keys[0].kept, AiKeyKept::App);
    assert_eq!(status.keys[0].saved_at, "2026-12-01T08:00:00Z");
    // Without a word from the app, it is gone when Videorc closes.
    let status = ring
        .set(json!({ "provider": "deepgram", "key": OTHER }))
        .unwrap();
    assert_eq!(status.keys[1].kept, AiKeyKept::Session);
    assert!(app_ring().status().keys.is_empty());
    assert_eq!(
        code(ring.set(json!({ "provider": "deepgram", "key": OTHER, "kept": "engine" }))),
        "invalid-params"
    );
}

#[test]
fn a_neon_key_goes_only_to_a_neon_gateway() {
    for good in [
        NEON_HOST.to_string(),
        format!("https://{NEON_HOST}"),
        format!(" https://{NEON_HOST}/ "),
        format!("https://{NEON_HOST}/v1/"),
        NEON_HOST.to_uppercase(),
        format!("HTTPS://{NEON_HOST}/V1"),
    ] {
        assert_eq!(
            checked_neon_address(&good).unwrap(),
            format!("https://{NEON_HOST}"),
            "{good}"
        );
    }
    for bad in [
        "",
        "http://br-a-api.ai.c-2.us-east-1.aws.neon.tech",
        // A database, not a gateway.
        "br-quiet-moon-123.c-2.us-east-1.aws.neon.tech",
        "postgresql://user:pass@br-a.c-2.us-east-1.aws.neon.tech/db",
        // Look-alikes.
        "https://br-a-api.ai.c-2.us-east-1.aws.neon.tech.evil.test",
        "https://evil.test/br-a-api.ai.c-2.us-east-1.aws.neon.tech",
        "https://br-a-api.ai.c-2.us-east-1.aws.neon.tech@evil.test",
        "https://br-a-api.ai.c-2.us-east-1.aws.neon.tech:8443",
        "https://br-a-api.ai.c-2.us-east-1.aws.neon.tech/v1?x=1",
        "https://br-a-api.ai.c-2.us-east-1.aws.neon.tech#x",
        "https://-api.ai.c-2.us-east-1.aws.neon.tech",
        "https://br-a-api.ai..us-east-1.aws.neon.tech",
        "https://br-a-api.ai.c_2.us-east-1.aws.neon.tech",
        "https://br-а-api.ai.c-2.us-east-1.aws.neon.tech",
        "https://localhost",
        "https://127.0.0.1",
        "https://192.168.0.4",
    ] {
        assert!(checked_neon_address(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_key_for_a_fixed_company_never_takes_an_address() {
    for provider in ["vercel-gateway", "deepgram"] {
        assert_eq!(
            code(app_ring().set(json!({
                "provider": provider,
                "key": VERCEL,
                "address": "https://evil.test",
            }))),
            "invalid-params"
        );
    }
}

#[test]
fn a_slip_is_refused_before_anything_is_kept() {
    let ring = app_ring();
    let neon = |key: &str| json!({ "provider": "neon-gateway", "key": key, "address": NEON_HOST });
    let vercel = |key: &str| json!({ "provider": "vercel-gateway", "key": key });
    for params in [
        vercel(""),
        vercel("   "),
        vercel("short"),
        vercel("two words that are long enough"),
        vercel("https://vercel.com/some/long/page"),
        vercel(&"x".repeat(MAX_KEY_BYTES + 1)),
        vercel("ключ-ключ-ключ-ключ-ключ"),
        // The right key under the wrong company.
        vercel(NEON),
        neon(VERCEL),
        neon("napi_a_key_for_the_whole_account"),
        neon("postgresql://user:pass@host.neon.tech/db"),
    ] {
        assert_eq!(code(ring.set(params)), "ai-key-invalid");
    }
    assert!(ring.status().keys.is_empty());
}

/// The promise of the slice: what goes in never comes out.
#[test]
fn no_answer_refusal_or_debug_text_holds_the_key() {
    let store = FakeStore::default();
    let ring = engine_ring(&store);
    let mut seen = Vec::new();
    let mut note = |result: Result<AiKeysStatus, KeyError>| {
        seen.push(format!("{result:?}"));
        if let Ok(status) = result {
            seen.push(serde_json::to_string(&status).unwrap());
        }
    };
    note(ring.set(json!({ "provider": "vercel-gateway", "key": VERCEL })));
    note(ring.set(json!({ "provider": VERCEL, "key": OTHER })));
    note(ring.set(json!({ "provider": "deepgram", "key": { "nested": OTHER } })));
    note(ring.set(json!({ "provider": "deepgram", "key": OTHER, "canary-extra": VERCEL })));
    note(ring.set(json!({ "provider": "deepgram", "key": OTHER, "savedAt": VERCEL })));
    note(ring.set(json!({ "provider": "deepgram", "key": OTHER, "address": VERCEL })));
    note(ring.set(json!({ "provider": "deepgram", "key": format!("{OTHER} {VERCEL}") })));
    note(ring.set(json!(VERCEL)));
    note(ring.remove(json!({ "provider": VERCEL })));
    note(ring.remove(json!(VERCEL)));
    store.0.lock().unwrap().refuse_writes = true;
    note(ring.set(json!({ "provider": "deepgram", "key": OTHER })));
    store.0.lock().unwrap().keeps_removed = true;
    note(ring.remove(json!({ "provider": "vercel-gateway" })));
    let (secret, _) = ring.for_call(AiKeyProvider::VercelGateway).unwrap();
    seen.push(format!("{secret:?}"));
    assert_eq!(seen.last().unwrap(), "<secret>");
    for text in &seen {
        assert!(!text.contains("canary"), "{text}");
        assert!(!text.contains("0123456789"), "{text}");
    }
}

#[test]
fn a_damaged_entry_is_skipped_and_left_alone() {
    let store = FakeStore::default();
    {
        let mut disk = store.0.lock().unwrap();
        disk.entries
            .insert(AiKeyProvider::VercelGateway, "{ not json".into());
        disk.entries.insert(
            AiKeyProvider::NeonGateway,
            json!({ "key": NEON, "address": "https://evil.test", "savedAt": "x" }).to_string(),
        );
        disk.entries.insert(
            AiKeyProvider::Deepgram,
            json!({ "key": OTHER, "savedAt": "2026-12-01T08:00:00Z" }).to_string(),
        );
    }
    let ring = engine_ring(&store);
    let providers: Vec<_> = ring
        .status()
        .keys
        .into_iter()
        .map(|key| key.provider)
        .collect();
    assert_eq!(providers, [AiKeyProvider::Deepgram]);
    assert_eq!(store.0.lock().unwrap().entries.len(), 3);
}

/// `VmFlags: … dd …` is the kernel's word that a core dump leaves the page
/// out.
#[cfg(target_os = "linux")]
#[test]
fn a_core_dump_leaves_the_key_out() {
    let secret = Secret::new(Zeroizing::new(VERCEL.to_string()));
    let address = secret.expose().as_ptr() as usize;
    let smaps = std::fs::read_to_string("/proc/self/smaps").unwrap();
    let mut inside = false;
    let flags = smaps
        .lines()
        .find_map(|line| {
            if let Some((range, _)) = line.split_once(' ')
                && let Some((from, to)) = range.split_once('-')
                && let (Ok(from), Ok(to)) = (
                    usize::from_str_radix(from, 16),
                    usize::from_str_radix(to, 16),
                )
            {
                inside = (from..to).contains(&address);
            }
            (inside && line.starts_with("VmFlags:")).then(|| line.to_string())
        })
        .expect("the page is mapped");
    // Left out of dumps, and empty in a forked child.
    for expected in ["dd", "wf"] {
        assert!(
            flags.split_whitespace().any(|flag| flag == expected),
            "{expected}: {flags}"
        );
    }
}

#[test]
fn only_the_app_itself_may_change_keys() {
    use crate::backend_authority::{BackendRole, authorize_backend_method};
    for method in [
        "ai.keys.set",
        "ai.keys.remove",
        "ai.keys.check",
        "ai.keys.choose",
    ] {
        assert!(authorize_backend_method(BackendRole::Admin, method, false).is_ok());
        for role in [
            BackendRole::Renderer,
            BackendRole::Remote,
            BackendRole::Agent,
        ] {
            assert!(
                authorize_backend_method(role, method, false).is_err(),
                "{role:?} {method}"
            );
        }
    }
    assert!(authorize_backend_method(BackendRole::Renderer, "ai.keys.status", false).is_ok());
    for role in [BackendRole::Remote, BackendRole::Agent] {
        assert!(authorize_backend_method(role, "ai.keys.status", false).is_err());
    }
}

#[tokio::test]
async fn a_check_needs_the_switch_and_a_key() {
    let store = FakeStore::default();
    let off = AiKeyRing::new(false, Some(Box::new(store)));
    let neon = || json!({ "provider": "neon-gateway" });
    assert_eq!(code(off.check(neon()).await), "ai-keys-off");
    let ring = app_ring();
    assert_eq!(code(ring.check(neon()).await), "ai-key-missing");
    assert_eq!(
        code(ring.check(json!({ "provider": NEON })).await),
        "invalid-params"
    );
    ring.set(json!({ "provider": "deepgram", "key": OTHER }))
        .unwrap();
    let check = ring.check(json!({ "provider": "deepgram" })).await.unwrap();
    assert_eq!(check.state, AiKeyCheckState::Unknown, "nobody was asked");
}

#[test]
fn a_check_says_refused_only_when_the_company_refused() {
    let offers = |ids: &[&str]| Ok(ids.iter().map(|id| id.to_string()).collect());
    assert_eq!(
        neon_check(offers(&["qwen3-next-80b-a3b-instruct"])).state,
        AiKeyCheckState::Works
    );
    for (models, state, problem) in [
        (
            offers(&["gpt-6-luna"]),
            AiKeyCheckState::Refused,
            "no-usable-model",
        ),
        (
            Err(Refusal::WrongKey),
            AiKeyCheckState::Refused,
            "wrong-key",
        ),
        (
            Err(Refusal::Unreachable),
            AiKeyCheckState::Unknown,
            "unreachable",
        ),
        (
            Err(Refusal::TooFast(None)),
            AiKeyCheckState::Unknown,
            "too-fast",
        ),
        (
            Err(Refusal::TimedOut),
            AiKeyCheckState::Unknown,
            "timed-out",
        ),
    ] {
        let check = neon_check(models);
        assert_eq!(
            (check.state, check.problem.as_deref()),
            (state, Some(problem))
        );
        assert!(!check.message.is_empty());
        assert!(!check.message.contains("by itself"), "nobody tries again");
    }
}

fn sidekick_on(provider: &str, consented: bool) -> Value {
    json!({ "part": "sidekick", "provider": provider, "consented": consented })
}

#[test]
fn a_choice_outlives_its_key_and_the_engine() {
    let mut saved = Vec::new();
    let ring = app_ring();
    let status = ring
        .choose(sidekick_on("neon-gateway", true), |choices| {
            saved = choices.to_vec();
            Ok(())
        })
        .unwrap();
    assert_eq!(status.choices, saved);
    assert_eq!(saved.len(), 1);
    let (choice, has_key) = ring.choice(AiKeyPart::Sidekick).unwrap();
    assert!(
        choice.consented && !has_key,
        "chosen before the key is there"
    );
    // The next engine knows it, key or not.
    let next = app_ring().with_choices(|| Ok(Some(saved.clone())));
    assert_eq!(next.status().choices, saved);
    // Back to Videorc's cloud, only by asking for it.
    let back = json!({ "part": "sidekick", "provider": null });
    next.choose(back, |choices| {
        assert!(choices.is_empty());
        Ok(())
    })
    .unwrap();
    assert!(next.choice(AiKeyPart::Sidekick).is_none());
}

#[test]
fn a_choice_that_isnt_saved_isnt_made() {
    let ring = app_ring();
    let refused = ring.choose(sidekick_on("neon-gateway", true), |_| {
        anyhow::bail!("the disk is full")
    });
    assert_eq!(code(refused), "ai-key-choice-not-saved");
    assert!(ring.choice(AiKeyPart::Sidekick).is_none());
    // Nor one for a company Sidekick can't use, or with a word too many.
    for (params, wanted) in [
        (sidekick_on("deepgram", true), "ai-key-choice-invalid"),
        (sidekick_on("vercel-gateway", true), "ai-key-choice-invalid"),
        (json!({ "part": "captions" }), "invalid-params"),
        (
            json!({ "part": "sidekick", "provider": "neon-gateway", "key": "x" }),
            "invalid-params",
        ),
    ] {
        let refused = ring.choose(params, |_| panic!("nothing to save"));
        assert_eq!(code(refused), wanted);
    }
}

/// Not knowing the choice must never send chat to Videorc's cloud.
#[test]
fn an_unreadable_choice_stops_and_asks() {
    let ring = app_ring().with_choices(|| anyhow::bail!("damaged"));
    let (choice, _) = ring.choice(AiKeyPart::Sidekick).unwrap();
    assert!(!choice.consented);
}

#[test]
fn switched_off_there_is_no_choice() {
    let off = AiKeyRing::new(false, None).with_choices(|| panic!("never read"));
    let refused = off.choose(sidekick_on("neon-gateway", true), |_| panic!("never saved"));
    assert_eq!(code(refused), "ai-keys-off");
    assert!(off.choice(AiKeyPart::Sidekick).is_none() && off.status().choices.is_empty());
}

#[test]
fn a_stand_in_is_for_development_and_on_this_computer() {
    let here = "http://127.0.0.1:4321";
    assert_eq!(neon_stand_in(true, Some(here)).as_deref(), Some(here));
    assert_eq!(neon_stand_in(false, Some(here)), None, "never in a release");
    for elsewhere in [
        "http://127.0.0.1:4321/path",
        "http://127.0.0.1:4321@example.com",
        "http://127.0.0.1:0",
        "http://127.0.0.10:4321",
        "http://localhost:4321",
        "https://example.com",
        "",
    ] {
        assert_eq!(neon_stand_in(true, Some(elsewhere)), None, "{elsewhere}");
    }
    assert_eq!(neon_stand_in(true, None), None);
}

/// Every shape of key: the support file's rules by shape can miss one.
#[test]
fn the_support_file_is_told_every_saved_key_and_address() {
    let ring = app_ring();
    assert!(ring.known_secrets().is_empty());
    for (provider, key, address) in [
        ("deepgram", OTHER, None),
        (
            "neon-gateway",
            "nt_live_invented0123456789",
            Some("https://br-test-moon-123-api.ai.c-2.us-east-1.aws.neon.tech"),
        ),
    ] {
        ring.set(json!({
            "provider": provider, "key": key, "address": address, "kept": "session"
        }))
        .unwrap();
    }
    let told = ring.known_secrets();
    assert_eq!(told.len(), 3, "two keys and one address");
    assert!(told.iter().any(|secret| secret == OTHER));
    assert!(told.contains(&"nt_live_invented0123456789".to_string()));
    assert!(told.contains(&"br-test-moon-123-api.ai.c-2.us-east-1.aws.neon.tech".to_string()));

    ring.remove(json!({ "provider": "deepgram" })).unwrap();
    assert!(!ring.known_secrets().iter().any(|secret| secret == OTHER));
    assert!(AiKeyRing::new(false, None).known_secrets().is_empty());
}
