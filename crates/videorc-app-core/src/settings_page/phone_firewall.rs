//! Phone remote while Windows' own firewall blocks it (W235). The app's own
//! words (Electron has none), so they live apart from `remote.rs`, whose
//! words are still Electron's.

use super::remote::RemoteLanStatus;

/// Microsoft's documented way to allow an app. It doesn't promise that the
/// step lifts a block: the engine reads the rules again when Videorc's window
/// comes back, and this stays for as long as Windows still blocks. Windows'
/// list has shown the engine under either name.
pub const FIREWALL_BLOCKS: &str = "Windows' firewall blocks Videorc, so phones can't connect. To change that, open Windows Security, then Firewall & network protection, then Allow an app through firewall. Look for Videorc or videorc-backend.exe there.";

/// What to say when Windows' rules prove that no phone gets through. A
/// connected phone is the better proof, and a port or network problem comes
/// first: without those there is nothing to block.
pub fn firewall_warning(status: &RemoteLanStatus) -> Option<&'static str> {
    let reachable = status.bind_error.as_deref().is_none_or(str::is_empty)
        && !status.addresses.is_empty()
        && !status.devices.iter().any(|phone| phone.connected);
    (status.enabled && status.firewall_blocks && reachable).then_some(FIREWALL_BLOCKS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_page::remote::{SummaryTone, phone_remote_summary};
    use serde_json::json;

    fn status(change: serde_json::Value) -> RemoteLanStatus {
        let mut wire = json!({
            "enabled": true,
            "port": 7420,
            "addresses": ["192.168.1.20"],
            "devices": [{
                "id": "a", "name": "iPhone", "createdAt": "2026-12-25T12:00:00Z",
                "connected": false
            }],
            "firewallBlocks": true
        });
        for (key, value) in change.as_object().unwrap() {
            wire[key] = value.clone();
        }
        serde_json::from_value(wire).unwrap()
    }

    #[test]
    fn a_blocked_phone_remote_never_reads_as_listening() {
        let blocked = status(json!({}));
        let warning = firewall_warning(&blocked).expect("the block is said");
        assert!(warning.contains("Windows' firewall blocks Videorc"));
        assert!(warning.contains("Allow an app through firewall"));
        // The signed 0.40.1 was listed by its file name.
        assert!(warning.contains("Videorc or videorc-backend.exe"));
        let (tone, line) = phone_remote_summary(&blocked);
        assert_eq!(line, "192.168.1.20:7420 · same Wi-Fi only");
        // Pair a phone stays on: a rule read wrongly must not lock it.
        assert_eq!(tone, SummaryTone::Ok);
    }

    #[test]
    fn the_block_is_said_only_while_it_is_the_problem() {
        let said = |change| firewall_warning(&status(change)).is_some();
        assert!(said(json!({})));
        assert!(!said(json!({ "firewallBlocks": false })));
        assert!(!said(json!({ "enabled": false })));
        assert!(!said(json!({ "addresses": [] })));
        assert!(!said(json!({ "bindError": "Ports are all in use." })));
        let connected = json!({ "devices": [{
            "id": "a", "name": "iPhone", "createdAt": "2026-12-25T12:00:00Z",
            "connected": true
        }] });
        assert!(!said(connected.clone()), "a phone got through");
        assert_eq!(
            phone_remote_summary(&status(connected)).1,
            "1 phone connected · 192.168.1.20:7420"
        );
        // An older engine sends nothing about it.
        let older: RemoteLanStatus =
            serde_json::from_value(json!({ "enabled": true, "addresses": ["10.0.0.4"] })).unwrap();
        assert_eq!(firewall_warning(&older), None);
        assert_eq!(
            phone_remote_summary(&older).1,
            "Listening on 10.0.0.4 · same Wi-Fi only"
        );
    }
}
