//! "Windows 11 required" (parity P1522, Electron `enforceWindowsVersionFloor`,
//! `apps/desktop/src/main/index.ts`): Videorc targets Windows 11 only (build
//! 22000 and later: Mica and acrylic window materials and a mature
//! Windows.Graphics.Capture). The installer can't enforce an OS floor, so the
//! app checks at start-up, before any window, and a machine below it gets an
//! error dialog and the app quits.
//!
//! The decision and the words are here, pure and tested on every platform;
//! the Windows side reads the build (`RtlGetVersion`, which Windows does not
//! shim) and shows the dialog (`apps/videorc/src/platform/windows`).

/// The first Windows 11 build.
pub const MIN_WINDOWS_BUILD: u32 = 22_000;

/// Electron's dev and lab escape hatch: `1` lets a Windows 10 box run the app
/// (an unsupported setup; expect degraded chrome).
pub const ALLOW_UNSUPPORTED_ENV: &str = "VIDEORC_ALLOW_UNSUPPORTED_WINDOWS";

/// The dialog's title and message: Electron's words.
pub const DIALOG_TITLE: &str = "Windows 11 required";
pub const DIALOG_MESSAGE: &str = "Videorc requires Windows 11 or newer.";
/// The dialog's one button, Electron's `buttons: ['Quit']`.
pub const DIALOG_BUTTON: &str = "Quit";

/// What the start-up check decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsFloor {
    /// Build 22000 or later: start.
    Supported,
    /// Below the floor (or unreadable), but [`ALLOW_UNSUPPORTED_ENV`] is `1`:
    /// start, and say so in the log.
    Bypassed { release: String },
    /// Below the floor, or the build can't be read: show the dialog and quit.
    Unsupported { release: String },
}

/// The build number of an `os.release()` style version, `major.minor.build`
/// ("10.0.22631"), or `None` when it has no readable build.
pub fn build_number(release: &str) -> Option<u32> {
    release.trim().split('.').nth(2)?.parse().ok()
}

/// The decision for `release` (`major.minor.build`, `None` when it could not
/// be read) and the escape hatch's value. Electron's order: the escape hatch
/// first, then the floor; an unreadable build is below the floor (fail
/// closed, as Electron's NaN check).
pub fn verdict(release: Option<&str>, allow: Option<&str>) -> WindowsFloor {
    let shown = release.unwrap_or("unknown").to_string();
    if allow == Some("1") {
        return WindowsFloor::Bypassed { release: shown };
    }
    match release.and_then(build_number) {
        Some(build) if build >= MIN_WINDOWS_BUILD => WindowsFloor::Supported,
        _ => WindowsFloor::Unsupported { release: shown },
    }
}

/// The dialog's detail line: Electron's words, with the version as read.
pub fn dialog_detail(release: &str) -> String {
    format!(
        "This machine reports Windows build {release}. Videorc needs build {MIN_WINDOWS_BUILD} (Windows 11) or later."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_11_and_later_start() {
        for release in ["10.0.22000", "10.0.22631", "10.0.26100", "10.0.26100.2894"] {
            assert_eq!(
                verdict(Some(release), None),
                WindowsFloor::Supported,
                "{release}"
            );
        }
    }

    #[test]
    fn windows_10_and_server_2022_are_below_the_floor() {
        for release in ["10.0.19045", "10.0.20348", "10.0.21999", "6.3.9600"] {
            assert_eq!(
                verdict(Some(release), None),
                WindowsFloor::Unsupported {
                    release: release.to_string()
                },
                "{release}"
            );
        }
    }

    #[test]
    fn an_unreadable_build_is_below_the_floor() {
        for release in [
            None,
            Some(""),
            Some("10.0"),
            Some("10.0.x"),
            Some("garbage"),
        ] {
            assert!(
                matches!(verdict(release, None), WindowsFloor::Unsupported { .. }),
                "{release:?}"
            );
        }
        assert_eq!(
            verdict(None, None),
            WindowsFloor::Unsupported {
                release: "unknown".into()
            }
        );
    }

    #[test]
    fn only_the_value_1_bypasses_the_floor() {
        assert_eq!(
            verdict(Some("10.0.19045"), Some("1")),
            WindowsFloor::Bypassed {
                release: "10.0.19045".into()
            }
        );
        for other in ["0", "true", "yes", ""] {
            assert!(
                matches!(
                    verdict(Some("10.0.19045"), Some(other)),
                    WindowsFloor::Unsupported { .. }
                ),
                "{other}"
            );
        }
    }

    #[test]
    fn the_words_are_electrons() {
        assert_eq!(DIALOG_TITLE, "Windows 11 required");
        assert_eq!(DIALOG_MESSAGE, "Videorc requires Windows 11 or newer.");
        assert_eq!(DIALOG_BUTTON, "Quit");
        assert_eq!(
            dialog_detail("10.0.19045"),
            "This machine reports Windows build 10.0.19045. Videorc needs build 22000 (Windows 11) or later."
        );
        assert_eq!(build_number(" 10.0.22631 "), Some(22_631));
    }
}
