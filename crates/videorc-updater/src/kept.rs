//! An update that did not install, for the version that still runs.
//!
//! The app has quit when its update is installed, so whoever installs it
//! leaves the reason for the next launch, which says it once:
//!
//! - Windows: the installer, in the registry
//!   ([`crate::windows_install::failed_update`]).
//! - macOS: the helper (`macos_apply`), in a file beside its log
//!   ([`mac_record`], [`failed_mac_update`]).
//!
//! Linux never installs an update.

use semver::Version;
use serde_json::{Value, json};

use crate::flow::UpdatePlatform;

/// The macOS helper's file, in the updater's folder of the data directory.
pub const MAC_RECORD_FILE: &str = "last-install-failed.json";

/// Why an update left the installed version in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptBecause {
    /// The new files could not be written (a full disk). Nothing was moved.
    NotCopied,
    /// What is installed could not be replaced (on Windows, another program
    /// holds a file). Everything is back.
    NotReplaced,
    /// Windows: the same, and not every file could be put back. The next run
    /// of the installer finishes that first.
    NotPutBack,
    /// macOS: Videorc was still there when the helper stopped waiting.
    NotQuit,
    /// macOS: the unpacked app did not pass the check right before the swap.
    NotAccepted,
}

/// An update that did not install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedUpdate {
    /// The version that was to be installed.
    pub version: String,
    /// The version still running.
    pub current: String,
    pub because: KeptBecause,
    pub platform: UpdatePlatform,
}

impl FailedUpdate {
    /// `None` for a version that is not newer than the one running: it was
    /// installed some other way since.
    pub(crate) fn of(
        platform: UpdatePlatform,
        because: KeptBecause,
        version: &str,
        current: &str,
    ) -> Option<Self> {
        let version = Version::parse(version).ok()?;
        (version > Version::parse(current).ok()?).then(|| Self {
            version: version.to_string(),
            current: current.to_string(),
            because,
            platform,
        })
    }
}

/// The reasons the macOS helper can leave, and their names in its file.
const MAC_REASONS: [(KeptBecause, &str); 4] = [
    (KeptBecause::NotCopied, "not-copied"),
    (KeptBecause::NotReplaced, "not-replaced"),
    (KeptBecause::NotQuit, "not-quit"),
    (KeptBecause::NotAccepted, "not-accepted"),
];

/// What the macOS helper writes; `None` for a reason that is not a Mac's.
pub fn mac_record(version: &str, because: KeptBecause) -> Option<String> {
    let (_, name) = MAC_REASONS.iter().find(|(reason, _)| *reason == because)?;
    Some(json!({ "version": version, "because": name }).to_string())
}

/// What the macOS helper left, as something to say; `None` for anything that
/// is not a whole record.
pub fn failed_mac_update(record: &str, current: &str) -> Option<FailedUpdate> {
    let record: Value = serde_json::from_str(record).ok()?;
    let name = record["because"].as_str()?;
    let (because, _) = MAC_REASONS.iter().find(|(_, known)| *known == name)?;
    FailedUpdate::of(
        UpdatePlatform::MacOs,
        *because,
        record["version"].as_str()?,
        current,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_macs_reason_survives_the_file() {
        for because in [
            KeptBecause::NotCopied,
            KeptBecause::NotReplaced,
            KeptBecause::NotQuit,
            KeptBecause::NotAccepted,
        ] {
            let record = mac_record("0.41.0", because).unwrap();
            assert_eq!(
                failed_mac_update(&record, "0.40.4"),
                Some(FailedUpdate {
                    version: "0.41.0".into(),
                    current: "0.40.4".into(),
                    because,
                    platform: UpdatePlatform::MacOs,
                }),
                "{record}"
            );
        }
        // The Mac's swap is whole or not at all.
        assert_eq!(mac_record("0.41.0", KeptBecause::NotPutBack), None);
    }

    #[test]
    fn nothing_is_said_for_a_version_that_is_there_or_a_broken_file() {
        let record = mac_record("0.41.0", KeptBecause::NotReplaced).unwrap();
        // Installed by hand since, or a later one.
        assert_eq!(failed_mac_update(&record, "0.41.0"), None);
        assert_eq!(failed_mac_update(&record, "0.42.0"), None);
        for broken in [
            "",
            "{",
            "[]",
            r#"{"version":"0.41.0"}"#,
            r#"{"because":"not-replaced"}"#,
            r#"{"version":"0.41.0","because":"something-new"}"#,
            r#"{"version":"newest","because":"not-replaced"}"#,
        ] {
            assert_eq!(failed_mac_update(broken, "0.40.4"), None, "{broken}");
        }
    }
}
