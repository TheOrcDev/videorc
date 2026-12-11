//! The backend never shows in the Dock or the app switcher (GPUI Mac, 8 Dec).
//!
//! The GPUI app ships the backend in `Videorc.app/Contents/MacOS`, so
//! LaunchServices files it under the app's bundle and reads the app's
//! Info.plist for it. The first AppKit call (`NSScreen.screens` for the
//! display names, plan 213 F1) checks the process in as that bundle's type:
//! a regular foreground app, which bounced a second Videorc icon in the Dock.
//! Electron shipped the backend in `Contents/Resources`, outside any bundle's
//! executable folder, so LaunchServices never gave it an app type.
//!
//! The check-in reads the process's in-memory main-bundle info dictionary,
//! so marking it `LSBackgroundOnly` before any AppKit call registers the
//! backend as a background-only app from its first moment: no Dock tile, no
//! Cmd-Tab entry, never activated. The backend owns no window (the preview
//! windows belong to the preview helper, a separate process). Setting the
//! activation policy alone is not enough: `NSApplication` checks in as
//! foreground while it is created and moves to background-only about 30 ms
//! later, long enough for the Dock to react. That documented call is kept
//! only as the fallback when the mark cannot be made.
//!
//! TCC is untouched: grants follow the responsible process (the app that
//! spawned the backend), not the LaunchServices type. Nothing is written to
//! disk: the mark lives in this process's memory only.

use std::panic::AssertUnwindSafe;

use anyhow::{Context, Result};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSRunningApplication};
use objc2_foundation::{NSBundle, NSMutableDictionary, NSNumber, NSString};

/// The Info.plist key that makes LaunchServices register a background-only
/// app (`NSApplicationActivationPolicyProhibited`).
const BACKGROUND_ONLY_INFO_KEY: &str = "LSBackgroundOnly";

/// The first argument that runs [`run_probe`] instead of the backend.
pub(crate) const PROBE_FLAG: &str = "--dock-presence-probe";

/// How the backend was kept out of the Dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DockPresence {
    /// The main bundle's info dictionary says background-only before any
    /// AppKit call (the normal path).
    BackgroundOnlyInfo,
    /// The mark failed; `NSApp` was created with the Prohibited policy.
    ProhibitedPolicy,
    /// Neither worked (no main thread): the backend may show in the Dock.
    Unchanged,
}

impl DockPresence {
    fn as_str(self) -> &'static str {
        match self {
            Self::BackgroundOnlyInfo => "background-only-info",
            Self::ProhibitedPolicy => "prohibited-policy",
            Self::Unchanged => "unchanged",
        }
    }
}

/// The wire name of an `NSApplicationActivationPolicy` raw value.
fn activation_policy_name(raw: isize) -> &'static str {
    match raw {
        0 => "regular",
        1 => "accessory",
        2 => "prohibited",
        _ => "unknown",
    }
}

/// Call first thing in `main`, on the main thread, before anything touches
/// AppKit or the window server.
pub(crate) fn keep_out_of_dock() -> DockPresence {
    if mark_main_bundle_background_only() {
        return DockPresence::BackgroundOnlyInfo;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("[dock-presence] not on the main thread: the backend may show in the Dock");
        return DockPresence::Unchanged;
    };
    let app = NSApplication::sharedApplication(mtm);
    if app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited) {
        eprintln!(
            "[dock-presence] info dictionary mark failed; using the Prohibited activation policy"
        );
        DockPresence::ProhibitedPolicy
    } else {
        eprintln!("[dock-presence] could not keep the backend out of the Dock");
        DockPresence::Unchanged
    }
}

/// Sets `LSBackgroundOnly` in the main bundle's in-memory info dictionary and
/// reads it back. Never touches AppKit, never writes to disk.
fn mark_main_bundle_background_only() -> bool {
    let key = NSString::from_str(BACKGROUND_ONLY_INFO_KEY);
    let Some(info) = NSBundle::mainBundle().infoDictionary() else {
        return false;
    };
    // SAFETY: CFBundle's info dictionary is a mutable CF dictionary, bridged
    // to `NSMutableDictionary`. If a future macOS hands out an immutable one,
    // `setObject:forKey:` raises an Objective-C exception (mutating an
    // immutable object, or an unknown selector), which is caught below.
    let info: Retained<NSMutableDictionary<NSString, AnyObject>> =
        unsafe { Retained::cast_unchecked(info) };
    let value = NSNumber::new_bool(true);
    let inserted = objc2::exception::catch(AssertUnwindSafe(|| {
        info.insert(&*key, &**value);
    }));
    inserted.is_ok() && main_bundle_is_background_only()
}

fn main_bundle_is_background_only() -> bool {
    let key = NSString::from_str(BACKGROUND_ONLY_INFO_KEY);
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&key)
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .is_some_and(|value| value.boolValue())
}

/// `videorc-backend --dock-presence-probe`: makes the AppKit call that checks
/// the backend in (the display names), prints how the process is registered,
/// and exits. Touches no app data and opens no device.
pub(crate) fn run_probe(presence: DockPresence) -> Result<()> {
    MainThreadMarker::new().context("the dock presence probe must run on the main thread")?;
    let displays = crate::screen_capture::macos::display_names().len();
    let policy = NSRunningApplication::currentApplication().activationPolicy();
    println!(
        "{}",
        serde_json::json!({
            "presence": presence.as_str(),
            "displays": displays,
            "activationPolicy": activation_policy_name(policy.0),
            "pid": std::process::id(),
        })
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_policy_names_match_appkit_raw_values() {
        assert_eq!(
            activation_policy_name(NSApplicationActivationPolicy::Regular.0),
            "regular"
        );
        assert_eq!(
            activation_policy_name(NSApplicationActivationPolicy::Accessory.0),
            "accessory"
        );
        assert_eq!(
            activation_policy_name(NSApplicationActivationPolicy::Prohibited.0),
            "prohibited"
        );
        assert_eq!(activation_policy_name(7), "unknown");
    }

    #[test]
    fn the_main_bundle_is_marked_background_only_without_appkit() {
        // Runs off the main thread on purpose: the mark must not need AppKit.
        assert!(MainThreadMarker::new().is_none());
        assert!(mark_main_bundle_background_only());
        assert!(main_bundle_is_background_only());
        // Idempotent: a second call keeps the mark.
        assert!(mark_main_bundle_background_only());
    }
}
