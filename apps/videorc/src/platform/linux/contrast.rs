//! The desktop's contrast preference (#2990): the Settings portal's
//! `org.freedesktop.appearance` `contrast` (1 = high), read at start and
//! followed through its `SettingChanged` signal. GPUI's own portal reader
//! (`gpui-pre-linux`'s `xdg_desktop_portal.rs`) follows `color-scheme` only,
//! so the app reads this key itself, on the session bus's runtime.
//!
//! No portal (or no key) leaves contrast normal, with one log line and no
//! toast: it is a preference, not a feature the user turned on here.

use std::pin::pin;

use ashpd::desktop::settings::{Contrast, Settings};
use futures_util::StreamExt;
use tokio::sync::mpsc::UnboundedSender;

use crate::platform::ContrastReading;

/// Whether the portal's value asks for more contrast.
pub fn is_high(contrast: Contrast) -> bool {
    contrast == Contrast::High
}

/// Starts sending the portal's contrast: its value now, then each change.
/// False without a session bus runtime.
pub fn watch(sender: UnboundedSender<ContrastReading>) -> bool {
    let Ok(bus) = super::platform().bus() else {
        return false;
    };
    let connection = bus.connection();
    bus.spawn(async move {
        let settings = match connection.await {
            Ok(connection) => Settings::with_connection(connection)
                .await
                .map_err(|error| error.to_string()),
            Err(error) => Err(error),
        };
        let settings = match settings {
            Ok(settings) => settings,
            Err(error) => {
                eprintln!(
                    "[videorc-app] contrast: no Settings portal ({error}); contrast stays normal"
                );
                return;
            }
        };
        match settings.contrast().await {
            Ok(contrast) => {
                if sender.send((is_high(contrast), None)).is_err() {
                    return;
                }
            }
            // An older portal without the key: normal until it changes.
            Err(error) => eprintln!("[videorc-app] contrast: the portal has no contrast ({error})"),
        }
        let changes = match settings.receive_contrast_changed().await {
            Ok(changes) => changes,
            Err(error) => {
                eprintln!("[videorc-app] contrast: can't follow the portal's changes ({error})");
                return;
            }
        };
        let mut changes = pin!(changes);
        while let Some(contrast) = changes.next().await {
            if sender.send((is_high(contrast), None)).is_err() {
                return;
            }
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_portals_high_contrast_asks_for_more() {
        assert!(is_high(Contrast::High));
        assert!(!is_high(Contrast::NoPreference));
    }
}
