//! Step 5, "Where you stream" (`first-run/destinations-step.tsx`, plan 207
//! S7, D10): each platform's one action, X Live's authorization, and the
//! destinations a sign-in started here turns on.

use std::collections::{BTreeMap, BTreeSet};

use crate::account::entitlements::streaming_destination_enable_gate;
use crate::livestream::accounts::{AccountStatus, PlatformAccount, XCapability};
use crate::livestream::setup::SignInWait;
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

/// The sign-ins this step started (`DestinationsStep`'s `started` and each
/// row's `signIn`): the browser waits the rows show, and which platforms
/// turn their destination on when their account lands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetupSignIns {
    waits: BTreeMap<String, SignInWait>,
    started: BTreeSet<String>,
}

impl SetupSignIns {
    /// Sign in…: the wait belongs to the account as it was at the click
    /// (`from`), and the sign-in counts as started here.
    pub fn start(&mut self, platform: &str, from: String) {
        self.started.insert(platform.to_string());
        self.waits.insert(
            platform.to_string(),
            SignInWait {
                from,
                url: None,
                copied: false,
            },
        );
    }

    /// The sign-in page arrived (Copy link shows), or none came (the wait
    /// ends). A page for a wait the account has moved past is dropped.
    pub fn page(&mut self, platform: &str, from: &str, page: Option<String>) {
        match page {
            Some(url) => {
                if let Some(wait) = self.waits.get_mut(platform)
                    && wait.from == from
                {
                    wait.url = Some(url);
                }
            }
            None => {
                self.waits.remove(platform);
            }
        }
    }

    /// The wait's Cancel, as Electron's (`setSignIn(null)`): the row's button
    /// comes back, but the sign-in still counts as started here, so if it
    /// lands in the browser after all, its destination still turns on.
    pub fn cancel(&mut self, platform: &str) {
        self.waits.remove(platform);
    }

    /// Copy link: the page to copy, and the button says "Copied".
    pub fn copy_link(&mut self, platform: &str) -> Option<String> {
        let wait = self.waits.get_mut(platform)?;
        let url = wait.url.clone()?;
        wait.copied = true;
        Some(url)
    }

    /// The account landed and its destination turned on: done with it.
    pub fn landed(&mut self, platform: &str) {
        self.started.remove(platform);
        self.waits.remove(platform);
    }

    pub fn wait(&self, platform: &str) -> Option<&SignInWait> {
        self.waits.get(platform)
    }

    pub fn started(&self) -> &BTreeSet<String> {
        &self.started
    }
}

/// `setupDestinationsToTurnOn`: for each platform whose sign-in started on
/// this step and whose account is now connected, its destination with
/// `authMode: oauth` and on (a destination already on stays on; one the
/// cap of destinations would refuse keeps its switch). `targets` are the
/// saved destinations as (id, enabled).
///
/// Each destination turned on counts toward the cap for the next one, so
/// two sign-ins landing in the same pass never go past it together.
/// Electron checks every one against the destinations as saved before the
/// pass (one snapshot), which lets both through; this keeps the cap.
pub fn setup_destinations_to_turn_on(
    started: &BTreeSet<String>,
    accounts: &[PlatformAccount],
    targets: &[(String, bool)],
    entitlements: Option<&EntitlementsSnapshot>,
) -> Vec<TurnOn> {
    let mut enabled_ids: Vec<String> = targets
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
        let on = *enabled || gate.allowed();
        if on && !enabled_ids.iter().any(|id| id == platform) {
            enabled_ids.push(platform.to_string());
        }
        turn_on.push(TurnOn {
            platform,
            target_id: platform,
            account_id: account.account_id.clone(),
            enabled: on,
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
    fn two_sign_ins_landing_together_never_go_past_the_cap() {
        // A cap of 1 and nothing on yet: Twitch and Kick land in the same pass.
        let mut snapshot = crate::account::entitlements::default_basic_entitlements();
        snapshot.limits.streaming.max_destinations = 1;
        let started: BTreeSet<String> = ["twitch", "kick"].iter().map(|p| p.to_string()).collect();
        let accounts = [account("twitch", "connected"), account("kick", "connected")];
        let targets = [
            ("youtube".to_string(), false),
            ("twitch".to_string(), false),
            ("kick".to_string(), false),
            ("x".to_string(), false),
        ];
        let turned: Vec<(&str, bool)> =
            setup_destinations_to_turn_on(&started, &accounts, &targets, Some(&snapshot))
                .iter()
                .map(|turn| (turn.platform, turn.enabled))
                .collect();
        // Both switch to Sign in; only the first fits the cap, the second keeps its switch.
        assert_eq!(turned, [("twitch", true), ("kick", false)]);
        // A destination already on stays on and takes no new place.
        let twitch_on = [("twitch".to_string(), true), ("kick".to_string(), false)];
        let turned: Vec<(&str, bool)> =
            setup_destinations_to_turn_on(&started, &accounts, &twitch_on, Some(&snapshot))
                .iter()
                .map(|turn| (turn.platform, turn.enabled))
                .collect();
        assert_eq!(turned, [("twitch", true), ("kick", false)]);
    }

    #[test]
    fn cancel_ends_the_wait_but_a_late_sign_in_still_turns_on_as_in_electron() {
        let mut sign_ins = SetupSignIns::default();
        sign_ins.start("twitch", "none".into());
        sign_ins.page("twitch", "none", Some("https://example.invalid/a".into()));
        assert_eq!(
            sign_ins.copy_link("twitch").as_deref(),
            Some("https://example.invalid/a")
        );
        assert!(sign_ins.wait("twitch").is_some_and(|wait| wait.copied));
        // Cancel (`setSignIn(null)`): the button is back...
        sign_ins.cancel("twitch");
        assert!(sign_ins.wait("twitch").is_none());
        // ...but Electron keeps the platform in `started`, so the account
        // landing later still turns its destination on.
        assert!(sign_ins.started().contains("twitch"));
        let accounts = [account("twitch", "connected")];
        let targets = [("twitch".to_string(), false)];
        assert_eq!(
            setup_destinations_to_turn_on(sign_ins.started(), &accounts, &targets, None).len(),
            1
        );
        // Once it landed, it's done.
        sign_ins.landed("twitch");
        assert!(sign_ins.started().is_empty());
        // A page for a wait the account moved past is dropped; no page ends it.
        sign_ins.start("kick", "v1".into());
        sign_ins.page("kick", "v0", Some("https://example.invalid/old".into()));
        assert_eq!(
            sign_ins.wait("kick").and_then(|wait| wait.url.clone()),
            None
        );
        sign_ins.page("kick", "v1", None);
        assert!(sign_ins.wait("kick").is_none());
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
