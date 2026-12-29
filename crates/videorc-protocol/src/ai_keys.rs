//! A person's own AI keys (plan 285): what the app may know about them. A
//! key itself has no type here, because it only ever travels one way: from
//! the app into the engine, in `ai.keys.set`'s parameters.

use serde::{Deserialize, Serialize};

/// A company a person can bring a key from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiKeyProvider {
    VercelGateway,
    NeonGateway,
    Deepgram,
}

impl AiKeyProvider {
    /// In the order the app lists them: the two main companies first.
    pub const ALL: [AiKeyProvider; 3] = [
        AiKeyProvider::VercelGateway,
        AiKeyProvider::NeonGateway,
        AiKeyProvider::Deepgram,
    ];

    /// The wire id, also the end of the key's name in a store.
    pub fn id(self) -> &'static str {
        match self {
            AiKeyProvider::VercelGateway => "vercel-gateway",
            AiKeyProvider::NeonGateway => "neon-gateway",
            AiKeyProvider::Deepgram => "deepgram",
        }
    }

    /// The company as a person knows it.
    pub fn label(self) -> &'static str {
        match self {
            AiKeyProvider::VercelGateway => "Vercel AI Gateway",
            AiKeyProvider::NeonGateway => "Neon AI Gateway",
            AiKeyProvider::Deepgram => "Deepgram",
        }
    }
}

/// Where a key lives beyond this run of the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiKeyKept {
    /// The engine's own protected store (Windows; every development build).
    Engine,
    /// The app keeps it in the system's key store and hands it over at start
    /// (macOS, Linux).
    App,
    /// Nowhere: it is gone when Videorc closes (Linux without a key store).
    Session,
}

/// One saved key, without any part of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiKeyStatus {
    pub provider: AiKeyProvider,
    pub kept: AiKeyKept,
    /// RFC 3339, when the person saved it.
    pub saved_at: String,
}

/// A part of Videorc that one choice covers: whoever answers for it answers
/// for all of it, never half and half.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiKeyPart {
    Sidekick,
}

/// A person's choice of their own key for a part. No choice: Videorc's cloud.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiKeyChoice {
    pub part: AiKeyPart,
    pub provider: AiKeyProvider,
    /// The person agreed that this company gets what the part sends.
    pub consented: bool,
}

/// `ai.keys.status`, and the answer of every `ai.keys.*` change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiKeysStatus {
    /// False while own keys are switched off; `keys` is empty then.
    pub enabled: bool,
    /// Whether the engine keeps keys itself. When false, the app does.
    pub engine_keeps: bool,
    pub keys: Vec<AiKeyStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<AiKeyChoice>,
}

/// `ai.keys.check`: whether a saved key works, for the person to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiKeyCheck {
    pub provider: AiKeyProvider,
    pub state: AiKeyCheckState,
    /// Why it doesn't work, as a fixed word: `wrong-key`, `no-credit`, …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// One sentence, never with any part of the key.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiKeyCheckState {
    Works,
    Refused,
    /// The company couldn't be asked, or didn't answer clearly.
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_has_one_id_everywhere() {
        for provider in AiKeyProvider::ALL {
            assert_eq!(
                serde_json::to_value(provider).unwrap(),
                serde_json::json!(provider.id())
            );
        }
    }

    #[test]
    fn the_status_says_where_a_key_is_and_nothing_of_it() {
        let status = AiKeysStatus {
            enabled: true,
            engine_keeps: false,
            keys: vec![AiKeyStatus {
                provider: AiKeyProvider::NeonGateway,
                kept: AiKeyKept::Session,
                saved_at: "2026-12-28T20:00:00Z".into(),
            }],
            choices: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "enabled": true,
                "engineKeeps": false,
                "keys": [{
                    "provider": "neon-gateway",
                    "kept": "session",
                    "savedAt": "2026-12-28T20:00:00Z"
                }]
            })
        );
    }
}
