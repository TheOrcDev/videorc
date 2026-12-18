//! The toast identity on Windows: the AppUserModelID's registration under
//! `HKCU\Software\Classes\AppUserModelId\<AUMID>`, the name and icon Windows
//! shows on every toast an unpackaged app sends.
//!
//! GPUI (`gpui-pre-windows`, `system_notifications.rs`) writes this key only
//! when the first toast is about to show, with a `DisplayName` and no icon. So
//! a fresh install's first toast ran on an identity made a moment before it,
//! and every toast showed a generic icon. The installer now writes the key
//! (`scripts/lib/gpui-windows-bundle.mjs`) and the uninstaller removes it;
//! the app checks it at start-up, before any toast, so an install made before
//! the installer knew about it is repaired on its next launch.
//!
//! The decision is here, pure and tested on every platform; the Windows side
//! reads and writes the registry (`apps/videorc/src/platform/windows`).

use std::path::Path;

/// Where Windows reads an unpackaged app's toast identity, under HKCU. GPUI
/// writes the same path (`register_app_user_model_id`).
pub const AUMID_KEY_PARENT: &str = r"Software\Classes\AppUserModelId";
/// The name a toast shows, as GPUI writes it (`set_app_identity`'s name).
pub const DISPLAY_NAME_VALUE: &str = "DisplayName";
/// The picture a toast shows: a full path to a PNG.
pub const ICON_URI_VALUE: &str = "IconUri";
/// What toasts call the app. The same as GPUI's `set_app_identity` name
/// (`main.rs`), the installer's `APP_NAME` and its `PRODUCT_NAME`, never a
/// track name (earlier Windows builds installed "Videorc Alpha").
pub const DISPLAY_NAME: &str = "Videorc";
/// The toast icon, in the package's resources (`resources\videorc-logo.png`,
/// the 256 px app mark the installer already ships).
pub const ICON_IN_RESOURCES: &str = "videorc-logo.png";

/// The key for `app_id`, relative to HKCU.
pub fn aumid_key(app_id: &str) -> String {
    format!(r"{AUMID_KEY_PARENT}\{app_id}")
}

/// The key's values as the registry holds them now (`None`: absent or
/// unreadable).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registered {
    pub display_name: Option<String>,
    pub icon_uri: Option<String>,
}

/// The values to write so the key is whole: `(value name, data)`, empty when
/// nothing is missing.
///
/// - `DisplayName` is written when it is not [`DISPLAY_NAME`].
/// - `IconUri` is written only when this run has an icon (`icon`, a packaged
///   run whose resources hold [`ICON_IN_RESOURCES`]; a dev build has none) and
///   the registered one is missing or names a file that is gone. An icon that
///   still exists is left alone, so a dev build never takes the installed
///   app's icon and two installs don't fight over it.
pub fn repairs(
    current: &Registered,
    icon: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
) -> Vec<(&'static str, String)> {
    let mut writes = Vec::new();
    if current.display_name.as_deref() != Some(DISPLAY_NAME) {
        writes.push((DISPLAY_NAME_VALUE, DISPLAY_NAME.to_string()));
    }
    if let Some(icon) = icon {
        let registered_ok = current
            .icon_uri
            .as_deref()
            .map(str::trim)
            .filter(|uri| !uri.is_empty())
            .is_some_and(|uri| exists(Path::new(uri)));
        if !registered_ok {
            writes.push((ICON_URI_VALUE, icon.to_string_lossy().into_owned()));
        }
    }
    writes
}

/// The toast icon in `resources`, when the package has it.
pub fn packaged_icon(
    resources: &Path,
    exists: impl Fn(&Path) -> bool,
) -> Option<std::path::PathBuf> {
    let icon = resources.join(ICON_IN_RESOURCES);
    exists(&icon).then_some(icon)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const ICON: &str = r"C:\Users\a\AppData\Local\Programs\Videorc\resources\videorc-logo.png";

    fn whole() -> Registered {
        Registered {
            display_name: Some(DISPLAY_NAME.into()),
            icon_uri: Some(ICON.into()),
        }
    }

    #[test]
    fn the_key_is_the_one_gpui_writes() {
        assert_eq!(
            aumid_key("dev.theorcdev.videorc"),
            r"Software\Classes\AppUserModelId\dev.theorcdev.videorc"
        );
    }

    #[test]
    fn a_missing_key_gets_its_name_and_icon() {
        let icon = PathBuf::from(ICON);
        assert_eq!(
            repairs(&Registered::default(), Some(&icon), |_| true),
            vec![
                (DISPLAY_NAME_VALUE, "Videorc".to_string()),
                (ICON_URI_VALUE, ICON.to_string()),
            ]
        );
    }

    #[test]
    fn a_whole_key_is_left_alone() {
        let icon = PathBuf::from(ICON);
        assert!(repairs(&whole(), Some(&icon), |_| true).is_empty());
    }

    #[test]
    fn gpuis_name_only_key_gets_the_icon() {
        // An install from before the installer wrote the key, after a toast.
        let current = Registered {
            display_name: Some("Videorc".into()),
            icon_uri: None,
        };
        let icon = PathBuf::from(ICON);
        assert_eq!(
            repairs(&current, Some(&icon), |_| true),
            vec![(ICON_URI_VALUE, ICON.to_string())]
        );
    }

    #[test]
    fn a_blank_or_gone_icon_is_replaced() {
        let icon = PathBuf::from(ICON);
        let blank = Registered {
            icon_uri: Some("  ".into()),
            ..whole()
        };
        assert_eq!(
            repairs(&blank, Some(&icon), |_| true),
            vec![(ICON_URI_VALUE, ICON.to_string())]
        );
        let gone = Registered {
            icon_uri: Some(r"D:\old\resources\videorc-logo.png".into()),
            ..whole()
        };
        assert_eq!(
            repairs(&gone, Some(&icon), |path| path == Path::new(ICON)),
            vec![(ICON_URI_VALUE, ICON.to_string())]
        );
    }

    #[test]
    fn another_installs_icon_that_exists_is_kept() {
        let other = Registered {
            icon_uri: Some(r"D:\Videorc\resources\videorc-logo.png".into()),
            ..whole()
        };
        let icon = PathBuf::from(ICON);
        assert!(repairs(&other, Some(&icon), |_| true).is_empty());
    }

    #[test]
    fn a_dev_build_writes_the_name_and_never_an_icon() {
        assert_eq!(
            repairs(&Registered::default(), None, |_| true),
            vec![(DISPLAY_NAME_VALUE, "Videorc".to_string())]
        );
        // And never touches an icon that is gone: that is the installed app's to repair.
        let gone = Registered {
            icon_uri: Some(r"D:\old\videorc-logo.png".into()),
            ..whole()
        };
        assert!(repairs(&gone, None, |_| false).is_empty());
    }

    #[test]
    fn a_wrong_name_is_corrected() {
        let current = Registered {
            display_name: Some("Videorc Alpha".into()),
            ..whole()
        };
        let icon = PathBuf::from(ICON);
        assert_eq!(
            repairs(&current, Some(&icon), |_| true),
            vec![(DISPLAY_NAME_VALUE, "Videorc".to_string())]
        );
    }

    #[test]
    fn the_icon_is_found_only_when_the_package_has_it() {
        let resources = Path::new("res");
        assert_eq!(
            packaged_icon(resources, |_| true),
            Some(resources.join("videorc-logo.png"))
        );
        assert_eq!(packaged_icon(resources, |_| false), None);
    }
}
