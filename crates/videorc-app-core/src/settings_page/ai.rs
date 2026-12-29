//! Settings → AI (plan 285, S8): a person's own AI keys, as the owner
//! approved the look on 2026-12-28. This is the page's content; the screen
//! draws it with the kit's parts.
//!
//! **Hidden.** The tab exists only when the engine says that own keys are
//! switched on ([`tab_shown`]); without that nothing of it can be reached.
//!
//! A key is never part of this content: the engine doesn't give one out, and
//! what a person types stays in the field until it is sent.

use videorc_protocol::ai_keys::{
    AiKeyCheck, AiKeyCheckState, AiKeyKept, AiKeyPart, AiKeyProvider, AiKeysStatus,
};

pub mod copy {
    pub const KEYS: &str = "Your keys";
    pub const KEYS_DESCRIPTION: &str = "Free, without Premium. Your computer talks to the company directly. Keys are kept on this computer, and Videorc never shows them again.";
    pub const RECOMMENDED: &str = "Recommended";
    pub const ADD: &str = "Add key";
    pub const CHECK: &str = "Check";
    pub const CHECKING: &str = "Checking…";
    pub const REPLACE: &str = "Replace…";
    pub const REMOVE: &str = "Remove…";
    pub const SAVED: &str = "Saved.";
    /// A key that couldn't be saved in the system's key store.
    pub const SESSION_ONLY: &str =
        "Only until you close Videorc: it couldn't be saved in a safe place on this computer.";
    /// The engine couldn't be asked.
    pub const CHECK_FAILED: &str = "Couldn't check the key. Try again.";
    pub const KEY: &str = "Key";
    pub const KEY_PLACEHOLDER: &str = "Paste your key";
    pub const ADDRESS: &str = "Address";
    pub const ADDRESS_PLACEHOLDER: &str = "Paste your gateway address";
    pub const GET_KEY: &str = "Get a key";
    pub const CANCEL: &str = "Cancel";
    pub const SAVE: &str = "Save and check";
    pub const REMOVE_CONFIRM: &str = "Remove key";
    /// After a save or a removal that couldn't look into the key store.
    pub const OLDER_COPY: &str = "Videorc couldn't change your keyring. An older key may still be in it and come back when you start Videorc again. Unlock your keyring and try again. With KeePassXC, unlock or close every locked database first, also those that have nothing to do with Videorc.";
    /// The key store couldn't be read: "no key" would be a guess.
    pub const CANT_TELL: &str = "Videorc can't look into your keyring, so it can't tell whether a key is saved there. Unlock your keyring and try again. With KeePassXC, unlock or close every locked database first, also those that have nothing to do with Videorc.";
    pub const TRY_AGAIN: &str = "Try again";
    /// While a save, a removal or another look waits on the key store.
    pub const WAITING: &str =
        "Waiting for your keyring. It may ask for a password, once for each locked database.";
    pub const TRYING: &str = "Trying…";
    pub const OPEN_BILLING: &str = "Open Neon billing";
    pub const USES: &str = "What uses them";
    pub const USES_DESCRIPTION: &str = "Choose who answers each feature.";
    pub const VIDEORC_CLOUD: &str = "Videorc's cloud";
    pub const CHOICE_FAILED: &str = "Couldn't change who answers. Try again.";
}

/// Neon's own site; the person finds Billing there.
pub const NEON_CONSOLE_URL: &str = "https://console.neon.tech";

/// One feature, who answers it, and what the person can choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseRow {
    pub name: &'static str,
    pub line: String,
    /// The chosen company; `None` is Videorc's cloud.
    pub company: Option<AiKeyProvider>,
    /// The company was chosen, but its OK is missing: pressing it asks again.
    pub needs_ok: bool,
    /// The company offered beside the cloud. `None`: nothing to choose yet.
    pub offered: Option<AiKeyProvider>,
}

/// What uses the keys. Sidekick can run on a Neon key; captions follow.
pub fn uses(status: &AiKeysStatus) -> [UseRow; 2] {
    let neon = AiKeyProvider::NeonGateway;
    let has_key = status.keys.iter().any(|key| key.provider == neon);
    let chosen = status
        .choices
        .iter()
        .find(|choice| choice.part == AiKeyPart::Sidekick);
    let line = match chosen {
        None => "Part of Premium on Videorc's cloud, or free with your own Neon key.",
        Some(_) if !has_key => {
            "Sidekick waits: there is no Neon key. Add one, or choose Videorc's cloud."
        }
        Some(choice) if !choice.consented => {
            "Sidekick waits for your OK to send your chat to Neon. Choose your Neon key again to give it."
        }
        Some(_) => {
            "Free with your Neon key. It reads chat, sorts questions and drafts replies, and it can miss more than on Videorc's cloud. It can't read YouTube chat, hear you or post by itself yet."
        }
    };
    [
        UseRow {
            name: "Live captions",
            line: "Your own key isn't connected to this yet.".to_string(),
            company: None,
            needs_ok: false,
            offered: None,
        },
        UseRow {
            name: "Sidekick",
            line: line.to_string(),
            company: chosen.map(|choice| choice.provider),
            needs_ok: chosen.is_some_and(|choice| !choice.consented),
            offered: (has_key || chosen.is_some()).then_some(neon),
        },
    ]
}

/// "Your Neon key", in the choice.
pub fn your_key(provider: AiKeyProvider) -> String {
    format!("Your {} key", company(provider))
}

/// The question before Sidekick's chat goes to a company.
pub fn sidekick_question(provider: AiKeyProvider) -> (String, String) {
    let company = company(provider);
    (
        format!("Send your chat to {company}?"),
        format!(
            "While Sidekick is on, your chat, your stream's title and your Sidekick notes go to {company} and the AI company behind it, and {company} bills your account. Videorc doesn't get them. YouTube chat isn't sent."
        ),
    )
}

/// Whether the tab may be shown at all.
pub fn tab_shown(status: Option<&AiKeysStatus>) -> bool {
    status.is_some_and(|status| status.enabled)
}

/// The company itself, whose site a person goes to.
fn company(provider: AiKeyProvider) -> &'static str {
    match provider {
        AiKeyProvider::VercelGateway => "Vercel",
        AiKeyProvider::NeonGateway => "Neon",
        AiKeyProvider::Deepgram => "Deepgram",
    }
}

/// What a company's key does in Videorc.
pub fn gives(provider: AiKeyProvider) -> &'static str {
    match provider {
        AiKeyProvider::VercelGateway => "Live captions and Sidekick with one key.",
        AiKeyProvider::NeonGateway => "Sidekick. Captions need one more key.",
        AiKeyProvider::Deepgram => "Live captions.",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Good,
    Problem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRow {
    pub provider: AiKeyProvider,
    pub name: &'static str,
    pub recommended: bool,
    pub saved: bool,
    pub line: String,
    pub tone: Tone,
    /// The key goes when Videorc closes. Always shown, whatever a check says.
    pub session_only: bool,
    /// Neon refuses a model without a billing address: the row offers its
    /// billing page.
    pub billing_link: bool,
}

/// The companies: saved keys first, then the rest, each in the fixed order.
pub fn key_rows(status: &AiKeysStatus, checks: &[AiKeyCheck]) -> Vec<KeyRow> {
    if !status.enabled {
        return Vec::new();
    }
    let kept = |provider| {
        status
            .keys
            .iter()
            .find(|key| key.provider == provider)
            .map(|key| key.kept)
    };
    let mut rows: Vec<KeyRow> = AiKeyProvider::ALL
        .into_iter()
        .map(|provider| {
            let kept = kept(provider);
            let check = checks
                .iter()
                .find(|check| kept.is_some() && check.provider == provider);
            let (line, tone) = match (kept, check) {
                (None, _) => (gives(provider).to_string(), Tone::Plain),
                (Some(_), Some(check)) => (
                    check.message.clone(),
                    match check.state {
                        AiKeyCheckState::Works => Tone::Good,
                        AiKeyCheckState::Refused => Tone::Problem,
                        AiKeyCheckState::Unknown => Tone::Plain,
                    },
                ),
                (Some(_), None) => (copy::SAVED.to_string(), Tone::Plain),
            };
            KeyRow {
                provider,
                name: provider.label(),
                recommended: provider == AiKeyProvider::VercelGateway && status.keys.is_empty(),
                saved: kept.is_some(),
                session_only: kept == Some(AiKeyKept::Session),
                line,
                tone,
                billing_link: check
                    .and_then(|check| check.problem.as_deref())
                    .is_some_and(|problem| problem == "billing-address"),
            }
        })
        .collect();
    rows.sort_by_key(|row| !row.saved);
    rows
}

/// The window that takes a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyDialog {
    pub title: String,
    pub needs_address: bool,
    /// Who gets what, before the first use.
    pub consent: &'static str,
    pub note: Option<&'static str>,
    pub get_key_url: &'static str,
    /// The company's page shows the key, so it stays shut while the screen
    /// may be on a stream or in a recording.
    pub get_key_blocked: Option<String>,
}

pub fn key_dialog(provider: AiKeyProvider, replacing: bool, on_air: bool) -> KeyDialog {
    let company = company(provider);
    let (consent, note, get_key_url) = match provider {
        AiKeyProvider::VercelGateway => (
            "While captions are on, your microphone goes to Vercel and the speech company behind it. While Sidekick is on, your chat goes to Vercel and the AI company behind it. Videorc gets neither.",
            Some(
                "Vercel's free account is for non-commercial use. If you earn money with your stream, read Vercel's terms.",
            ),
            "https://vercel.com/docs/ai-gateway/authentication-and-byok/api-keys",
        ),
        AiKeyProvider::NeonGateway => (
            "While Sidekick is on, your chat goes to Neon and the AI company behind it. Videorc doesn't get it.",
            Some("Use a key that is only for the AI Gateway, never one that opens your database."),
            "https://neon.com/docs/ai-gateway/get-started",
        ),
        AiKeyProvider::Deepgram => (
            "While captions are on, your microphone goes to Deepgram. Videorc doesn't get it.",
            None,
            "https://console.deepgram.com",
        ),
    };
    KeyDialog {
        title: format!(
            "{} your {company} key",
            if replacing { "Replace" } else { "Add" }
        ),
        needs_address: provider == AiKeyProvider::NeonGateway,
        consent,
        note,
        get_key_url,
        get_key_blocked: on_air.then(|| {
            format!(
                "\u{201c}Get a key\u{201d} is off while you're live or recording, because {company}'s page shows the key and your screen may be in the picture."
            )
        }),
    }
}

/// Whether Save can be pressed. The engine checks the key itself.
pub fn can_save(dialog: &KeyDialog, key: &str, address: &str) -> bool {
    !key.trim().is_empty() && (!dialog.needs_address || !address.trim().is_empty())
}

/// The question before a key goes.
pub fn remove_question(provider: AiKeyProvider, linux: bool) -> (String, String) {
    let mut words = format!(
        "Videorc deletes it from this computer. The key itself still works until you delete it at {} too.",
        company(provider)
    );
    if linux {
        // Videorc can't see such a copy, so it can't promise anything about it.
        words.push_str(" A copy in a KeePassXC database you no longer share with other apps stays there until you delete it yourself.");
    }
    (format!("Remove your {} key?", provider.label()), words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use AiKeyProvider::{Deepgram, NeonGateway, VercelGateway};
    use videorc_protocol::ai_keys::AiKeyStatus;

    fn status(enabled: bool, keys: &[(AiKeyProvider, AiKeyKept)]) -> AiKeysStatus {
        AiKeysStatus {
            enabled,
            engine_keeps: false,
            choices: Vec::new(),
            keys: keys
                .iter()
                .map(|(provider, kept)| AiKeyStatus {
                    provider: *provider,
                    kept: *kept,
                    saved_at: "2026-12-28T20:00:00Z".into(),
                })
                .collect(),
        }
    }

    fn check(provider: AiKeyProvider, state: AiKeyCheckState, problem: Option<&str>) -> AiKeyCheck {
        AiKeyCheck {
            provider,
            state,
            problem: problem.map(str::to_string),
            message: "What the company said.".into(),
        }
    }

    #[test]
    fn switched_off_there_is_no_tab_and_no_row() {
        assert!(!tab_shown(None), "an engine that never answered");
        let off = status(false, &[(VercelGateway, AiKeyKept::App)]);
        assert!(!tab_shown(Some(&off)));
        assert!(key_rows(&off, &[]).is_empty());
        assert!(tab_shown(Some(&status(true, &[]))));
    }

    #[test]
    fn without_a_key_the_main_company_is_first_and_recommended() {
        let rows = key_rows(&status(true, &[]), &[]);
        let shown: Vec<_> = rows
            .iter()
            .map(|row| (row.provider, row.recommended))
            .collect();
        assert_eq!(
            shown,
            [
                (VercelGateway, true),
                (NeonGateway, false),
                (Deepgram, false)
            ]
        );
        assert!(rows.iter().all(|row| !row.saved && row.tone == Tone::Plain));
        assert_eq!(rows[1].line, "Sidekick. Captions need one more key.");
    }

    #[test]
    fn a_saved_key_comes_first_and_says_how_it_stands() {
        let saved = status(true, &[(NeonGateway, AiKeyKept::App)]);
        let row = |checks: &[AiKeyCheck]| key_rows(&saved, checks).remove(0);
        assert_eq!(
            (row(&[]).provider, row(&[]).line.as_str()),
            (NeonGateway, "Saved.")
        );
        assert!(key_rows(&saved, &[]).iter().all(|row| !row.recommended));
        for (state, tone) in [
            (AiKeyCheckState::Works, Tone::Good),
            (AiKeyCheckState::Refused, Tone::Problem),
            (AiKeyCheckState::Unknown, Tone::Plain),
        ] {
            let row = row(&[check(NeonGateway, state, None)]);
            assert_eq!(
                (row.line.as_str(), row.tone),
                ("What the company said.", tone)
            );
            assert!(!row.billing_link);
        }
        let billing = check(
            NeonGateway,
            AiKeyCheckState::Refused,
            Some("billing-address"),
        );
        assert!(row(&[billing]).billing_link);
    }

    #[test]
    fn an_old_check_says_nothing_about_a_removed_key() {
        let works = check(VercelGateway, AiKeyCheckState::Works, None);
        let rows = key_rows(&status(true, &[]), &[works]);
        assert_eq!((rows[0].tone, rows[0].saved), (Tone::Plain, false));
    }

    /// The review of #3599, 1: a check must not hide it.
    #[test]
    fn a_key_that_will_be_gone_says_so_whatever_a_check_found() {
        let saved = status(true, &[(Deepgram, AiKeyKept::Session)]);
        for checks in [
            vec![],
            vec![check(Deepgram, AiKeyCheckState::Works, None)],
            vec![check(Deepgram, AiKeyCheckState::Unknown, None)],
            vec![check(Deepgram, AiKeyCheckState::Refused, Some("wrong-key"))],
        ] {
            assert!(key_rows(&saved, &checks)[0].session_only, "{checks:?}");
        }
        let kept = status(true, &[(Deepgram, AiKeyKept::App)]);
        assert!(key_rows(&kept, &[]).iter().all(|row| !row.session_only));
    }

    #[test]
    fn the_window_asks_only_neon_for_an_address() {
        for provider in AiKeyProvider::ALL {
            let dialog = key_dialog(provider, false, false);
            assert_eq!(dialog.needs_address, provider == NeonGateway);
            assert!(dialog.consent.contains("Videorc"), "{provider:?}");
            assert!(dialog.get_key_url.starts_with("https://"));
            assert_eq!(dialog.get_key_blocked, None);
            assert!(!can_save(&dialog, "  ", "an address"));
            assert_eq!(can_save(&dialog, "a key", " "), provider != NeonGateway);
            assert!(can_save(&dialog, "a key", "an address"));
        }
        assert_eq!(
            key_dialog(Deepgram, true, false).title,
            "Replace your Deepgram key"
        );
    }

    #[test]
    fn removing_promises_only_what_videorc_can_see() {
        for provider in AiKeyProvider::ALL {
            let (title, linux) = remove_question(provider, true);
            let (_, elsewhere) = remove_question(provider, false);
            assert!(title.contains(provider.label()));
            assert!(linux.contains("no longer share"));
            assert!(linux.starts_with(&elsewhere) && !elsewhere.contains("KeePassXC"));
        }
    }

    #[test]
    fn on_air_the_companys_page_stays_shut() {
        for provider in AiKeyProvider::ALL {
            let blocked = key_dialog(provider, false, true).get_key_blocked.unwrap();
            assert!(blocked.contains("live or recording"));
        }
    }

    #[test]
    fn sidekicks_row_says_who_answers_and_what_is_missing() {
        use videorc_protocol::ai_keys::AiKeyChoice;
        let mut now = status(true, &[]);
        let row = |now: &AiKeysStatus| uses(now)[1].clone();
        assert_eq!((row(&now).company, row(&now).offered), (None, None));
        now = status(true, &[(NeonGateway, AiKeyKept::App)]);
        assert_eq!(row(&now).offered, Some(NeonGateway));
        assert_eq!(row(&now).company, None, "a key alone chooses nothing");
        now.choices = vec![AiKeyChoice {
            part: AiKeyPart::Sidekick,
            provider: NeonGateway,
            consented: true,
        }];
        assert!(row(&now).line.contains("can't read YouTube chat"));
        now.choices[0].consented = false;
        assert!(row(&now).line.contains("waits for your OK"));
        assert!(row(&now).needs_ok);
        now.keys.clear();
        assert!(row(&now).line.contains("no Neon key"));
        assert_eq!(
            row(&now).offered,
            Some(NeonGateway),
            "the choice stays visible"
        );
        let (title, words) = sidekick_question(NeonGateway);
        assert!(title.contains("Neon"));
        for told in ["chat", "title", "notes", "bills", "YouTube"] {
            assert!(words.contains(told), "{told}");
        }
    }
}
