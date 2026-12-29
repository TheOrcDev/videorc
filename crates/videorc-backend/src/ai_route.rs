//! Who answers an AI feature (plan 285, S4): Videorc's cloud, which is part
//! of Premium, or a person's own key, which needs neither Premium nor a
//! Videorc sign-in.
//!
//! Every Premium check of an AI feature asks [`who_answers`] by the feature's
//! name, so one place decides and a feature can move to own keys alone.
//! Without a choice of their own, every answer is the Premium check it
//! replaced, word for word.
//!
//! **An own key never falls back to the cloud.** Who chose their own key for
//! a part ([`AiKeyPart`]) gets its answers from there or none, with the
//! reason ([`WhoAnswers::OwnKeyCant`]). That holds for all of Sidekick, also
//! for what can't run on an own key yet, and with Premium too: the chat went
//! to the company they named, and to nobody else.
//!
//! Not asked here, because an own key can't change them: the phone push of
//! the watchdog, avatars, Noise Cleanup and guests' captions.

use videorc_protocol::ai_keys::{AiKeyPart, AiKeyProvider};

use crate::protocol::{EntitlementsSnapshot, FeatureId};
use crate::state::AppState;

/// An AI feature as the engine gates it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiFeature {
    /// Sidekick's session: it reads chat, groups questions, drafts replies.
    SidekickReadsChat,
    /// "Talking about this": the comment the streamer speaks about.
    SidekickFollowsTalk,
    /// Lines Sidekick writes and posts by itself.
    SidekickPosts,
    /// Spoken commands and the cards they open, removals included.
    VoiceCommands,
    /// Free requests turned into tool calls (`/sidekick …`).
    SidekickPlans,
    /// What Sidekick remembers about regulars.
    SidekickRemembers,
    SpokenMarkers,
    /// "Look at this". The Point here key asks nobody.
    PointByVoice,
    /// The watchdog's AI read of chat, beside its free phrase match.
    WatchdogReadsChat,
    CleanCut,
}

impl AiFeature {
    #[cfg(test)]
    const ALL: [AiFeature; 10] = [
        AiFeature::SidekickReadsChat,
        AiFeature::SidekickFollowsTalk,
        AiFeature::SidekickPosts,
        AiFeature::VoiceCommands,
        AiFeature::SidekickPlans,
        AiFeature::SidekickRemembers,
        AiFeature::SpokenMarkers,
        AiFeature::PointByVoice,
        AiFeature::WatchdogReadsChat,
        AiFeature::CleanCut,
    ];

    /// The Premium capability Videorc's cloud asks for.
    fn premium_feature(self) -> FeatureId {
        match self {
            AiFeature::CleanCut => FeatureId::CloudAi,
            _ => FeatureId::LiveCohost,
        }
    }

    /// The part whose choice covers the feature. `None`: always the cloud.
    /// Spoken markers and "look at this" listen through the captions'
    /// speech, so they follow with those (S7).
    fn part(self) -> Option<AiKeyPart> {
        match self {
            AiFeature::SidekickReadsChat
            | AiFeature::SidekickFollowsTalk
            | AiFeature::SidekickPosts
            | AiFeature::VoiceCommands
            | AiFeature::SidekickPlans
            | AiFeature::SidekickRemembers
            | AiFeature::WatchdogReadsChat => Some(AiKeyPart::Sidekick),
            AiFeature::SpokenMarkers | AiFeature::PointByVoice | AiFeature::CleanCut => None,
        }
    }

    /// Whether this build can run the feature on a key from `provider`.
    fn runs_on(self, provider: AiKeyProvider) -> bool {
        self == AiFeature::SidekickReadsChat && provider == AiKeyProvider::NeonGateway
    }
}

/// Whether a person may choose `provider` for `part`: its main feature runs
/// there.
pub fn part_runs_on(part: AiKeyPart, provider: AiKeyProvider) -> bool {
    match part {
        AiKeyPart::Sidekick => AiFeature::SidekickReadsChat.runs_on(provider),
    }
}

/// A person's choice of their own key for a feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OwnKeyChoice {
    provider: AiKeyProvider,
    /// The key is in the ring now.
    has_key: bool,
    /// The person agreed that this company gets what the feature sends.
    consented: bool,
}

/// Why a chosen own key gives no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnKeyGap {
    NoKey,
    NoConsent,
    /// The feature doesn't run on own keys yet.
    NotYet,
}

impl OwnKeyGap {
    fn message(self, provider: AiKeyProvider) -> String {
        let company = provider.label();
        match self {
            OwnKeyGap::NoKey => {
                format!("Sidekick is set to your own key, but there is no {company} key. Add it in Settings, AI, or choose Videorc's cloud there.")
            }
            OwnKeyGap::NoConsent => {
                format!("Sidekick needs your OK to send your chat to {company}. Give it in Settings, AI.")
            }
            OwnKeyGap::NotYet => {
                "This part of Sidekick doesn't work with your own key yet. To use it, choose Videorc's cloud in Settings, AI.".to_string()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhoAnswers {
    OwnKey(AiKeyProvider),
    /// Their own key was chosen and can't answer. Nobody else is asked.
    OwnKeyCant {
        gap: OwnKeyGap,
        refusal: String,
    },
    /// Videorc's cloud, with the plan's refusal when it refuses.
    VideorcCloud {
        refusal: Option<String>,
    },
}

impl WhoAnswers {
    /// Whether the feature may run as far as this goes. Sign-in and consent
    /// are the caller's own checks, in the caller's own order.
    pub fn plan_allows(&self) -> bool {
        self.plan_refusal().is_none()
    }

    /// The company whose own key answers, when one does.
    pub fn own_key(&self) -> Option<AiKeyProvider> {
        match self {
            WhoAnswers::OwnKey(provider) => Some(*provider),
            _ => None,
        }
    }

    /// Why not, in words for the person.
    pub fn plan_refusal(&self) -> Option<&str> {
        match self {
            WhoAnswers::OwnKey(_) => None,
            WhoAnswers::OwnKeyCant { refusal, .. } => Some(refusal),
            WhoAnswers::VideorcCloud { refusal } => refusal.as_deref(),
        }
    }
}

/// The decision itself.
fn decide(
    feature: AiFeature,
    choice: Option<OwnKeyChoice>,
    entitlements: &EntitlementsSnapshot,
) -> WhoAnswers {
    if let Some(choice) = choice {
        let gap = if !feature.runs_on(choice.provider) {
            OwnKeyGap::NotYet
        } else if !choice.has_key {
            OwnKeyGap::NoKey
        } else if !choice.consented {
            OwnKeyGap::NoConsent
        } else {
            return WhoAnswers::OwnKey(choice.provider);
        };
        return WhoAnswers::OwnKeyCant {
            gap,
            refusal: gap.message(choice.provider),
        };
    }
    WhoAnswers::VideorcCloud {
        refusal: crate::entitlements::require_feature(entitlements, feature.premium_feature())
            .err()
            .map(|error| error.to_string()),
    }
}

/// What the person chose for `feature`. Switched off, the ring knows none.
fn own_key_choice(state: &AppState, feature: AiFeature) -> Option<OwnKeyChoice> {
    let (choice, has_key) = state.ai_keys.choice(feature.part()?)?;
    Some(OwnKeyChoice {
        provider: choice.provider,
        has_key,
        consented: choice.consented,
    })
}

/// Who answers `feature` now.
pub fn who_answers(state: &AppState, feature: AiFeature) -> WhoAnswers {
    who_answers_with(state, feature, &crate::entitlements::current_entitlements())
}

/// [`who_answers`] for a caller that already holds the entitlements.
pub fn who_answers_with(
    state: &AppState,
    feature: AiFeature,
    entitlements: &EntitlementsSnapshot,
) -> WhoAnswers {
    decide(feature, own_key_choice(state, feature), entitlements)
}

/// The Premium checks' short form.
pub fn plan_allows(state: &AppState, feature: AiFeature) -> bool {
    who_answers(state, feature).plan_allows()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entitlements::{basic_entitlements, premium_entitlements, require_feature};
    use crate::protocol::EntitlementSource;

    fn snapshots() -> [EntitlementsSnapshot; 2] {
        [
            basic_entitlements(),
            premium_entitlements(EntitlementSource::Manual),
        ]
    }

    /// The promise of S4: who chose nothing keeps the check that stood there
    /// before, word for word.
    #[test]
    fn without_a_choice_every_answer_is_the_old_premium_check() {
        for entitlements in snapshots() {
            for feature in AiFeature::ALL {
                let before = require_feature(&entitlements, feature.premium_feature())
                    .map_err(|error| error.to_string());
                let now = decide(feature, None, &entitlements);
                assert_eq!(now.plan_allows(), before.is_ok(), "{feature:?}");
                assert_eq!(
                    now,
                    WhoAnswers::VideorcCloud {
                        refusal: before.err()
                    },
                    "{feature:?}"
                );
            }
        }
    }

    /// The promise of S10: a chosen own key answers or says why. The cloud is
    /// never asked in its place, with Premium or without.
    #[test]
    fn a_chosen_own_key_never_falls_back_to_the_cloud() {
        for entitlements in snapshots() {
            for feature in AiFeature::ALL {
                for provider in AiKeyProvider::ALL {
                    for has_key in [false, true] {
                        for consented in [false, true] {
                            let choice = OwnKeyChoice {
                                provider,
                                has_key,
                                consented,
                            };
                            let answer = decide(feature, Some(choice), &entitlements);
                            let reads_on_neon = feature == AiFeature::SidekickReadsChat
                                && provider == AiKeyProvider::NeonGateway;
                            let gap = match (reads_on_neon, has_key, consented) {
                                (false, _, _) => Some(OwnKeyGap::NotYet),
                                (true, false, _) => Some(OwnKeyGap::NoKey),
                                (true, true, false) => Some(OwnKeyGap::NoConsent),
                                (true, true, true) => None,
                            };
                            match (&answer, gap) {
                                (WhoAnswers::OwnKey(asked), None) => {
                                    assert_eq!(*asked, provider);
                                    assert!(answer.plan_allows(), "free, Premium or not");
                                }
                                (WhoAnswers::OwnKeyCant { gap: got, refusal }, Some(gap)) => {
                                    assert_eq!(*got, gap);
                                    assert!(!answer.plan_allows());
                                    assert!(refusal.contains("Settings, AI"), "{refusal}");
                                    assert!(!refusal.contains("Premium"), "{refusal}");
                                }
                                other => panic!("{feature:?} {choice:?}: {other:?}"),
                            }
                        }
                    }
                }
            }
        }
    }

    /// One choice covers all of Sidekick; speech and Clean Cut aren't its.
    #[test]
    fn one_choice_covers_all_of_sidekick() {
        let cloud: Vec<_> = AiFeature::ALL
            .into_iter()
            .filter(|feature| feature.part().is_none())
            .collect();
        assert_eq!(
            cloud,
            [
                AiFeature::SpokenMarkers,
                AiFeature::PointByVoice,
                AiFeature::CleanCut
            ]
        );
        for provider in AiKeyProvider::ALL {
            assert_eq!(
                part_runs_on(AiKeyPart::Sidekick, provider),
                provider == AiKeyProvider::NeonGateway
            );
        }
    }

    #[test]
    fn clean_cut_asks_for_cloud_ai_and_the_rest_for_sidekick() {
        for feature in AiFeature::ALL {
            let expected = if feature == AiFeature::CleanCut {
                FeatureId::CloudAi
            } else {
                FeatureId::LiveCohost
            };
            assert_eq!(feature.premium_feature(), expected, "{feature:?}");
        }
    }
}
