//! Who answers an AI feature (plan 285, S4): Videorc's cloud, which is part
//! of Premium, or a person's own key, which needs neither Premium nor a
//! Videorc sign-in.
//!
//! Every Premium check of an AI feature asks [`who_answers`] by the feature's
//! name, so one place decides and a feature can move to own keys alone.
//! **No feature runs on an own key yet** ([`AiFeature::runs_on`]): until one
//! does, every answer is the Premium check it replaced, word for word.
//!
//! Not asked here, because an own key can't change them: the phone push of
//! the watchdog, avatars, Noise Cleanup and guests' captions.

use videorc_protocol::ai_keys::AiKeyProvider;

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

    /// Whether this build can run the feature on a key from `provider`.
    fn runs_on(self, _provider: AiKeyProvider) -> bool {
        false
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhoAnswers {
    OwnKey(AiKeyProvider),
    /// Videorc's cloud, with the plan's refusal when it refuses.
    VideorcCloud {
        refusal: Option<String>,
    },
}

impl WhoAnswers {
    /// Whether the feature may run as far as the plan goes. Sign-in and
    /// consent are the caller's own checks, in the caller's own order.
    pub fn plan_allows(&self) -> bool {
        self.plan_refusal().is_none()
    }

    /// Why the plan refuses, in the capability's words.
    pub fn plan_refusal(&self) -> Option<&str> {
        match self {
            WhoAnswers::OwnKey(_) => None,
            WhoAnswers::VideorcCloud { refusal } => refusal.as_deref(),
        }
    }
}

/// The decision itself. An own key counts only with a key, a yes and a
/// feature that can run on it; anything less is the cloud's answer, never a
/// quiet half of both.
fn decide(
    feature: AiFeature,
    choice: Option<OwnKeyChoice>,
    runs_on: impl Fn(AiFeature, AiKeyProvider) -> bool,
    entitlements: &EntitlementsSnapshot,
) -> WhoAnswers {
    if let Some(choice) = choice
        && choice.has_key
        && choice.consented
        && runs_on(feature, choice.provider)
    {
        return WhoAnswers::OwnKey(choice.provider);
    }
    WhoAnswers::VideorcCloud {
        refusal: crate::entitlements::require_feature(entitlements, feature.premium_feature())
            .err()
            .map(|error| error.to_string()),
    }
}

/// What the person chose for `feature`. Nobody can choose yet: the choice
/// arrives with the first feature that runs on an own key (S6).
fn own_key_choice(_state: &AppState, _feature: AiFeature) -> Option<OwnKeyChoice> {
    None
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
    decide(
        feature,
        own_key_choice(state, feature),
        AiFeature::runs_on,
        entitlements,
    )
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

    const CHOICE: OwnKeyChoice = OwnKeyChoice {
        provider: AiKeyProvider::VercelGateway,
        has_key: true,
        consented: true,
    };

    fn snapshots() -> [EntitlementsSnapshot; 2] {
        [
            basic_entitlements(),
            premium_entitlements(EntitlementSource::Manual),
        ]
    }

    /// The promise of S4: with own keys off, or on but unused, every answer
    /// is the check that stood there before.
    #[test]
    fn without_a_feature_on_own_keys_every_answer_is_the_old_premium_check() {
        let choices = [
            None,
            Some(CHOICE),
            Some(OwnKeyChoice {
                has_key: false,
                ..CHOICE
            }),
            Some(OwnKeyChoice {
                consented: false,
                ..CHOICE
            }),
        ];
        for entitlements in snapshots() {
            for feature in AiFeature::ALL {
                let before = require_feature(&entitlements, feature.premium_feature())
                    .map_err(|error| error.to_string());
                for choice in choices {
                    let now = decide(feature, choice, AiFeature::runs_on, &entitlements);
                    assert_eq!(now.plan_allows(), before.is_ok(), "{feature:?} {choice:?}");
                    assert_eq!(
                        now.plan_refusal(),
                        before.as_ref().err().map(String::as_str),
                        "{feature:?} {choice:?}"
                    );
                    assert!(matches!(now, WhoAnswers::VideorcCloud { .. }));
                }
            }
        }
    }

    #[test]
    fn no_feature_of_this_build_runs_on_an_own_key() {
        for feature in AiFeature::ALL {
            for provider in AiKeyProvider::ALL {
                assert!(!feature.runs_on(provider), "{feature:?} {provider:?}");
            }
        }
    }

    #[test]
    fn an_own_key_needs_a_key_a_yes_and_a_feature_that_runs_on_it() {
        let reads_chat_on_vercel = |feature, provider| {
            feature == AiFeature::SidekickReadsChat && provider == AiKeyProvider::VercelGateway
        };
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
                            let answer =
                                decide(feature, Some(choice), reads_chat_on_vercel, &entitlements);
                            let own =
                                has_key && consented && reads_chat_on_vercel(feature, provider);
                            if own {
                                assert_eq!(answer, WhoAnswers::OwnKey(provider));
                                assert!(answer.plan_allows(), "free, Premium or not");
                            } else {
                                assert_eq!(
                                    answer,
                                    decide(feature, None, reads_chat_on_vercel, &entitlements),
                                    "{feature:?} {choice:?}"
                                );
                            }
                        }
                    }
                }
            }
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
