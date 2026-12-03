//! Step 5, "Where you stream" (`first-run/destinations-step.tsx`, plan 207
//! S7, D10): each platform's one action, X Live's authorization, and the
//! destinations a sign-in started here turns on.

use std::collections::BTreeSet;

use crate::account::entitlements::streaming_destination_enable_gate;
use crate::livestream::accounts::{AccountStatus, PlatformAccount, XCapability};
use videorc_protocol::EntitlementsSnapshot;

/// The four platforms setup signs in to, each with its built-in destination
/// (`SETUP_DESTINATIONS`): the platform and the target share an id.
pub const SETUP_PLATFORMS: [&str; 4] = ["youtube", "twitch", "kick", "x"];

/// The row's one button (`DestinationSetupRow`'s `action`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    /// "Sign in…" (P1482): not connected and signing in is available here.
    SignIn,
    /// "Authorize X Live…" (P1483): X is connected but X Live still needs
    /// its approval.
    AuthorizeXLive,
    /// Nothing: connected, unavailable, or waiting for the browser (the
    /// wait shows Copy link and Cancel instead, P1484).
    None,
}

/// `DestinationSetupRow`'s action: none while the browser sign-in waits;
/// Sign in… when not connected and available; Authorize X Live… for a
/// connected X whose Live still needs approving.
pub fn row_action(
    platform: &str,
    connected: bool,
    unavailable: bool,
    waiting: bool,
    x_live_needs_authorizing: bool,
) -> RowAction {
    if waiting {
        RowAction::None
    } else if !connected && !unavailable {
        RowAction::SignIn
    } else if connected && platform == "x" && x_live_needs_authorizing {
        RowAction::AuthorizeXLive
    } else {
        RowAction::None
    }
}

/// `xLiveNeedsAuthorizing`: X Live can't go live yet, and an approval (or a
/// fresh one for the right account) is what it waits on.
pub fn x_live_needs_authorizing(capability: Option<&XCapability>) -> bool {
    capability.is_some_and(|capability| {
        !capability.native_available
            && matches!(
                capability.state.as_str(),
                "needs-authorization" | "account-mismatch"
            )
    })
}

/// One destination a sign-in started in setup turns on (D10): Sign in, and
/// on, inside the cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnOn {
    pub platform: &'static str,
    pub target_id: &'static str,
    pub account_id: String,
    /// The `enabled` to patch: on when it was on already or the cap allows.
    pub enabled: bool,
}

/// `setupDestinationsToTurnOn`: for each platform whose sign-in started on
/// this step and whose account is now connected, its destination with
/// `authMode: oauth` and on (a destination already on stays on; one the
/// cap of destinations would refuse keeps its switch). `targets` are the
/// saved destinations as (id, enabled).
pub fn setup_destinations_to_turn_on(
    started: &BTreeSet<String>,
    accounts: &[PlatformAccount],
    targets: &[(String, bool)],
    entitlements: Option<&EntitlementsSnapshot>,
) -> Vec<TurnOn> {
    let enabled_ids: Vec<String> = targets
        .iter()
        .filter(|(_, enabled)| *enabled)
        .map(|(id, _)| id.clone())
        .collect();
    let mut turn_on = Vec::new();
    for platform in SETUP_PLATFORMS {
        if !started.contains(platform) {
            continue;
        }
        let Some(account) = accounts
            .iter()
            .find(|account| account.platform == platform)
            .filter(|account| account.status == AccountStatus::Connected)
        else {
            continue;
        };
        let Some((_, enabled)) = targets.iter().find(|(id, _)| id == platform) else {
            continue;
        };
        let gate = streaming_destination_enable_gate(entitlements, &enabled_ids, platform);
        turn_on.push(TurnOn {
            platform,
            target_id: platform,
            account_id: account.account_id.clone(),
            enabled: *enabled || gate.allowed(),
        });
    }
    turn_on
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(platform: &str, status: &str) -> PlatformAccount {
        serde_json::from_value(json!({
            "platform": platform,
            "accountId": format!("{platform}-1"),
            "accountLabel": "Grum",
            "status": status,
        }))
        .unwrap()
    }

    fn capability(state: &str, native_available: bool) -> XCapability {
        serde_json::from_value(json!({"state": state, "nativeAvailable": native_available}))
            .unwrap()
    }

    #[test]
    fn each_row_has_one_action_by_its_state() {
        assert_eq!(
            row_action("twitch", false, false, false, false),
            RowAction::SignIn
        );
        // The browser wait replaces the button.
        assert_eq!(
            row_action("twitch", false, false, true, false),
            RowAction::None
        );
        // Unavailable in this build: no button, the line says why.
        assert_eq!(
            row_action("kick", false, true, false, false),
            RowAction::None
        );
        assert_eq!(
            row_action("x", true, false, false, true),
            RowAction::AuthorizeXLive
        );
        assert_eq!(row_action("x", true, false, false, false), RowAction::None);
        // Only X has an approval step.
        assert_eq!(
            row_action("youtube", true, false, false, true),
            RowAction::None
        );
    }

    #[test]
    fn x_live_needs_authorizing_only_while_it_cannot_go_live_for_that_reason() {
        assert!(x_live_needs_authorizing(Some(&capability(
            "needs-authorization",
            false
        ))));
        assert!(x_live_needs_authorizing(Some(&capability(
            "account-mismatch",
            false
        ))));
        assert!(!x_live_needs_authorizing(Some(&capability("ready", true))));
        assert!(!x_live_needs_authorizing(Some(&capability(
            "not-eligible",
            false
        ))));
        assert!(!x_live_needs_authorizing(None));
    }

    #[test]
    fn a_sign_in_started_here_turns_its_destination_on_once_connected() {
        let started: BTreeSet<String> = ["twitch", "x"].iter().map(|p| p.to_string()).collect();
        let accounts = [
            account("twitch", "connected"),
            account("x", "needs-reconnect"),
            account("kick", "connected"),
        ];
        let targets = [
            ("youtube".to_string(), false),
            ("twitch".to_string(), false),
            ("kick".to_string(), false),
            ("x".to_string(), false),
        ];
        // Twitch landed: on. X isn't connected yet; Kick wasn't started here.
        assert_eq!(
            setup_destinations_to_turn_on(&started, &accounts, &targets, None),
            vec![TurnOn {
                platform: "twitch",
                target_id: "twitch",
                account_id: "twitch-1".into(),
                enabled: true,
            }]
        );
        // No destination for it: nothing.
        assert!(setup_destinations_to_turn_on(&started, &accounts, &[], None).is_empty());
    }
}
