//! Admitting and launching a downloaded Windows NSIS update installer (plan 260 WC-4.2 / WC-4.3).
//!
//! Electron hands Windows updates to `electron-updater`'s `NsisUpdater`. The
//! GPUI app drives the same sequence itself after [`crate::feed::verify_download`]
//! proves the downloaded `.exe` matches the feed's byte size and SHA-512:
//!
//! 1. Save the download under our own fixed ASCII `.exe` filename
//!    ([`PENDING_INSTALLER_FILENAME`]) inside the updater's `download` folder,
//!    never trusting characters from the feed URL, and enforce a strict
//!    `^[A-Za-z0-9._-]+\.exe$` rule in [`validate_installer_path`].
//! 2. Verify its Windows Authenticode signature against Videorc's pinned
//!    publisher distinguished name AND verify its `ProductVersion` matches the
//!    feed's promised version through
//!    [`crate::windows_signature::verify_installer_signature_and_version`]
//!    ([`admit_windows_installer`]). On any refusal, timeout, or verification
//!    error, delete the downloaded installer immediately so untrusted bytes
//!    never remain on disk.
//! 3. Hold the verified file open deny-write (`FILE_SHARE_READ`) and re-check
//!    its size + SHA-512 right before spawning at quit (after the backend stops
//!    under the interruption lease). The NSIS installer copies new files first,
//!    checks `IfErrors` before removing legacy Electron leftovers, and writes
//!    the Uninstall registry / `DisplayVersion` only on full success.
//!
//! All decision rules live in cross-platform code so unit tests run on macOS,
//! Linux and Windows; only the detached Win32 spawn is `#[cfg(windows)]`.

use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use semver::Version;

use crate::log::UpdaterLog;
use crate::mirror::UpdateFailure;
use crate::windows_signature::{
    SignatureRunner, is_safe_signature_path, verify_installer_signature_and_version,
};

/// Videorc's shipped Windows Authenticode signer distinguished name (Azure
/// Trusted Signing), pinning CN, O, and C rather than CN alone.
pub const DEFAULT_WINDOWS_PUBLISHER_NAMES: &[&str] = &["CN=Uros Miric, O=Uros Miric, C=ES"];

/// Debug-build-only loopback rehearsal override for the trusted Authenticode
/// publisher when `VIDEORC_UPDATE_FEED_URL` points at a feed on this computer.
/// Compiled out of release builds; signature verification itself is never bypassed.
pub const UPDATE_LOCAL_PUBLISHER_ENV: &str = "VIDEORC_UPDATE_LOCAL_PUBLISHER_NAME";

/// Fixed local filename we save downloaded Windows installers under inside
/// `updater/download/` so feed URL characters never reach the filesystem path.
pub const PENDING_INSTALLER_FILENAME: &str = "videorc-update-installer.exe";

/// Packaged version file written by `scripts/package-gpui-windows.mjs` under
/// `resources/version.txt`.
pub const WINDOWS_VERSION_FILE: &str = "version.txt";

/// Whether local rehearsal overrides (`VIDEORC_UPDATE_FEED_URL`,
/// `VIDEORC_UPDATE_LOCAL_PUBLISHER_NAME`) are enabled on Windows: debug builds
/// only, never release builds.
pub const ALLOW_LOCAL_WINDOWS_OVERRIDES: bool = cfg!(debug_assertions);

/// Publisher distinguished names trusted for this update check. Release builds
/// and all non-local feeds always trust [`DEFAULT_WINDOWS_PUBLISHER_NAMES`].
pub fn effective_publisher_names(is_local_feed: bool, local_override: Option<&str>) -> Vec<String> {
    effective_publisher_names_with_allowance(
        ALLOW_LOCAL_WINDOWS_OVERRIDES,
        is_local_feed,
        local_override,
    )
}

/// Pure rule behind [`effective_publisher_names`] so unit tests can prove both
/// release (`allow_local_overrides = false`) and debug (`true`) behavior.
pub fn effective_publisher_names_with_allowance(
    allow_local_overrides: bool,
    is_local_feed: bool,
    local_override: Option<&str>,
) -> Vec<String> {
    if allow_local_overrides
        && is_local_feed
        && let Some(name) = local_override
            .map(str::trim)
            .filter(|name| !name.is_empty())
    {
        return vec![name.to_string()];
    }
    DEFAULT_WINDOWS_PUBLISHER_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

/// Reads and validates a packaged Windows build's release version from
/// `<resources>/version.txt`.
pub fn read_packaged_version(resources_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(resources_dir.join(WINDOWS_VERSION_FILE)).ok()?;
    let trimmed = raw.trim();
    Version::parse(trimmed).ok().map(|_| trimmed.to_string())
}

/// Why a candidate Windows installer path is refused before signature check or launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsInstallPathError {
    NotInDownloadsDir,
    InvalidFilename,
    UnsafePath,
}

impl fmt::Display for WindowsInstallPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotInDownloadsDir => {
                "the downloaded installer path is outside the updater download folder"
            }
            Self::InvalidFilename => {
                "the downloaded Windows update must have an ASCII [A-Za-z0-9._-]+.exe filename"
            }
            Self::UnsafePath => "the downloaded installer path contains control characters",
        })
    }
}

impl std::error::Error for WindowsInstallPathError {}

/// Strict ASCII filename check (`^[A-Za-z0-9._-]+\.exe$`, non-empty stem,
/// not starting with `.`): blocks smart quotes (`\u{2018}`..`\u{201B}`),
/// spaces, semicolons, parentheses, and alternate data streams.
pub fn is_safe_installer_filename(name: &str) -> bool {
    if name.starts_with('.') || name.len() <= 4 {
        return false;
    }
    let Some(stem) = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
    else {
        return false;
    };
    !stem.is_empty()
        && stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Ensures `installer` is a direct child of `downloads_dir` with a strict
/// ASCII `.exe` filename, no path traversal, and no control characters.
pub fn validate_installer_path(
    installer: &Path,
    downloads_dir: &Path,
) -> Result<(), WindowsInstallPathError> {
    if installer
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(WindowsInstallPathError::NotInDownloadsDir);
    }
    if installer.parent() != Some(downloads_dir) {
        return Err(WindowsInstallPathError::NotInDownloadsDir);
    }
    let Some(name) = installer.file_name().and_then(|name| name.to_str()) else {
        return Err(WindowsInstallPathError::InvalidFilename);
    };
    if !is_safe_installer_filename(name) {
        return Err(WindowsInstallPathError::InvalidFilename);
    }
    let Some(path_str) = installer.to_str() else {
        return Err(WindowsInstallPathError::UnsafePath);
    };
    if !is_safe_signature_path(path_str) {
        return Err(WindowsInstallPathError::UnsafePath);
    }
    Ok(())
}

/// Checks a downloaded Windows installer's path, Authenticode signature, and
/// `ProductVersion` against `expected_version`. Any failure or refusal deletes
/// the downloaded file immediately before returning [`UpdateFailure::Signature`].
#[allow(clippy::too_many_arguments)]
pub fn admit_windows_installer(
    installer: &Path,
    downloads_dir: &Path,
    publisher_names: &[&str],
    expected_version: &str,
    runner: &mut dyn SignatureRunner,
    timeout_ms: u64,
    now_ms: &mut dyn FnMut() -> u64,
    log: &mut UpdaterLog,
) -> Result<(), UpdateFailure> {
    if let Err(error) = validate_installer_path(installer, downloads_dir) {
        log.warn(&format!("Windows update refused: {error}"));
        let _ = fs::remove_file(installer);
        return Err(UpdateFailure::Signature);
    }
    let Some(path_str) = installer.to_str() else {
        let _ = fs::remove_file(installer);
        return Err(UpdateFailure::Signature);
    };
    match verify_installer_signature_and_version(
        runner,
        publisher_names,
        path_str,
        Some(expected_version),
        timeout_ms,
        now_ms,
        log,
    ) {
        Ok(None) => Ok(()),
        Ok(Some(_reason)) => {
            let _ = fs::remove_file(installer);
            Err(UpdateFailure::Signature)
        }
        Err(error) => {
            log.warn(&format!("Windows update signature check failed: {error}"));
            let _ = fs::remove_file(installer);
            Err(UpdateFailure::Signature)
        }
    }
}

/// What the app passes to the verified NSIS installer at quit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsInstallPlan {
    pub installer: PathBuf,
    pub version: String,
    /// `/S` silent install (standard for updates, matching Electron's NsisUpdater).
    pub silent: bool,
    /// `/LAUNCH` after install: true for Restart & install, false on natural quit.
    pub relaunch: bool,
}

impl WindowsInstallPlan {
    /// NSIS arguments matching `scripts/lib/gpui-windows-bundle.mjs`.
    pub fn installer_arguments(&self) -> Vec<&'static str> {
        let mut args = Vec::with_capacity(3);
        if self.silent {
            args.push("/S");
        }
        args.push("/UPDATED");
        if self.relaunch {
            args.push("/LAUNCH");
        }
        args
    }
}

/// Spawns the verified NSIS installer detached so it survives Videorc's exit
/// and upgrades the install directory cleanly once Videorc releases its locks.
#[cfg(windows)]
pub fn launch_windows_installer(plan: &WindowsInstallPlan) -> std::io::Result<u32> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let child = Command::new(&plan.installer)
        .args(plan.installer_arguments())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()?;
    Ok(child.id())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::windows_signature::{SignatureRunOutcome, WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS};

    struct ScriptedRunner {
        outcome: SignatureRunOutcome,
        calls: usize,
    }

    impl ScriptedRunner {
        fn new(outcome: SignatureRunOutcome) -> Self {
            Self { outcome, calls: 0 }
        }
    }

    impl SignatureRunner for ScriptedRunner {
        fn run(&mut self, _installer_path: &str, _timeout_ms: u64) -> SignatureRunOutcome {
            self.calls += 1;
            self.outcome.clone()
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "videorc-win-install-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn publisher_override_is_disabled_in_release_builds_and_on_non_local_feeds() {
        let default = vec!["CN=Uros Miric, O=Uros Miric, C=ES".to_string()];
        // Release build (`allow_local_overrides = false`): always default even on loopback.
        assert_eq!(
            effective_publisher_names_with_allowance(false, true, Some("Videorc Local Test")),
            default
        );
        // Debug build on non-local feed: always default.
        assert_eq!(
            effective_publisher_names_with_allowance(true, false, Some("Videorc Local Test")),
            default
        );
        // Debug build on loopback with empty/no override: default.
        assert_eq!(
            effective_publisher_names_with_allowance(true, true, None),
            default
        );
        assert_eq!(
            effective_publisher_names_with_allowance(true, true, Some("   ")),
            default
        );
        // Debug build on loopback with non-empty override: allowed.
        assert_eq!(
            effective_publisher_names_with_allowance(true, true, Some("  Videorc Local Test  ")),
            vec!["Videorc Local Test".to_string()]
        );
    }

    #[test]
    fn validates_installer_path_and_rejects_smart_quote_injection_names() {
        let downloads = Path::new("/tmp/profile/updater/download");
        assert_eq!(
            validate_installer_path(&downloads.join(PENDING_INSTALLER_FILENAME), downloads),
            Ok(())
        );
        assert_eq!(
            validate_installer_path(&downloads.join("Videorc-0.39.0-win-x64.exe"), downloads),
            Ok(())
        );
        assert_eq!(
            validate_installer_path(&downloads.join("Videorc-0.39.0-win-x64.EXE"), downloads),
            Ok(())
        );
        // Smart-quote PowerShell injection payloads (U+2018..U+201B), semicolons,
        // parentheses, spaces, percent signs, hidden files, and non-.exe files.
        for bad in [
            "Videorc\u{2018};Start-Process calc;\u{2019}.exe",
            "Videorc\u{201a};calc;\u{201b}.exe",
            "Videorc';calc;'.exe",
            "Videorc (1).exe",
            "bad%name.exe",
            ".hidden.exe",
            ".exe",
            "Videorc-0.39.0-win-x64.zip",
            "Videorc.exe:stream",
        ] {
            assert_eq!(
                validate_installer_path(&downloads.join(bad), downloads),
                Err(WindowsInstallPathError::InvalidFilename),
                "{bad:?}"
            );
        }
        assert_eq!(
            validate_installer_path(&downloads.join("../evil.exe"), downloads),
            Err(WindowsInstallPathError::NotInDownloadsDir)
        );
        assert_eq!(
            validate_installer_path(Path::new("/tmp/other/Videorc.exe"), downloads),
            Err(WindowsInstallPathError::NotInDownloadsDir)
        );
    }

    #[test]
    fn smart_quote_filename_is_rejected_before_powershell_runs() {
        let dir = temp_dir("smartquote");
        let crafted = dir.join("Videorc\u{2018};calc;\u{2018}.exe");
        fs::write(&crafted, b"MZ-evil").unwrap();
        let mut runner = ScriptedRunner::new(SignatureRunOutcome::Finished {
            success: true,
            stdout: json!({
                "Status": 0,
                "Path": crafted.to_string_lossy(),
                "Subject": "CN=Uros Miric, O=Uros Miric, C=ES",
                "ProductVersion": "0.39.0"
            })
            .to_string(),
            stderr: String::new(),
        });
        let mut log = UpdaterLog::new();
        let mut clock = || 1000_u64;
        assert_eq!(
            admit_windows_installer(
                &crafted,
                &dir,
                DEFAULT_WINDOWS_PUBLISHER_NAMES,
                "0.39.0",
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Err(UpdateFailure::Signature)
        );
        assert_eq!(runner.calls, 0, "PowerShell must never be invoked");
        assert!(!crafted.exists(), "crafted file must be deleted");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nsis_arguments_match_silent_update_and_relaunch_intent() {
        let restart = WindowsInstallPlan {
            installer: PathBuf::from("C:\\tmp\\videorc-update-installer.exe"),
            version: "0.39.0".to_string(),
            silent: true,
            relaunch: true,
        };
        assert_eq!(
            restart.installer_arguments(),
            vec!["/S", "/UPDATED", "/LAUNCH"]
        );

        let natural_quit = WindowsInstallPlan {
            relaunch: false,
            ..restart.clone()
        };
        assert_eq!(natural_quit.installer_arguments(), vec!["/S", "/UPDATED"]);

        let interactive = WindowsInstallPlan {
            silent: false,
            relaunch: false,
            ..restart
        };
        assert_eq!(interactive.installer_arguments(), vec!["/UPDATED"]);
    }

    #[test]
    fn admit_checks_signature_and_version_and_deletes_refused_installers() {
        let dir = temp_dir("admit");
        let good = dir.join(PENDING_INSTALLER_FILENAME);
        fs::write(&good, b"MZ-signed").unwrap();
        let valid_stdout = json!({
            "Status": 0,
            "Path": good.to_string_lossy(),
            "Subject": "CN=Uros Miric, O=Uros Miric, L=Malaga, C=ES",
            "ProductVersion": "0.39.0"
        })
        .to_string();
        let mut runner = ScriptedRunner::new(SignatureRunOutcome::Finished {
            success: true,
            stdout: valid_stdout,
            stderr: String::new(),
        });
        let mut log = UpdaterLog::new();
        let mut clock = || 1000_u64;
        assert_eq!(
            admit_windows_installer(
                &good,
                &dir,
                DEFAULT_WINDOWS_PUBLISHER_NAMES,
                "0.39.0",
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Ok(())
        );
        assert!(
            good.is_file(),
            "valid signed installer stays ready for quit"
        );

        // Rollback: valid signature but ProductVersion is older than feed version.
        let rollback = dir.join("Videorc-0.39.1-win-x64.exe");
        fs::write(&rollback, b"MZ-old").unwrap();
        let rollback_stdout = json!({
            "Status": 0,
            "Path": rollback.to_string_lossy(),
            "Subject": "CN=Uros Miric, O=Uros Miric, L=Malaga, C=ES",
            "ProductVersion": "0.38.0"
        })
        .to_string();
        let mut runner = ScriptedRunner::new(SignatureRunOutcome::Finished {
            success: true,
            stdout: rollback_stdout,
            stderr: String::new(),
        });
        assert_eq!(
            admit_windows_installer(
                &rollback,
                &dir,
                DEFAULT_WINDOWS_PUBLISHER_NAMES,
                "0.39.1",
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Err(UpdateFailure::Signature)
        );
        assert!(!rollback.exists(), "rollback installer must be deleted");

        // Wrong org with same CN: must refuse and delete file immediately.
        let bad_org = dir.join("Videorc-0.39.2-win-x64.exe");
        fs::write(&bad_org, b"MZ-evil").unwrap();
        let wrong_org_stdout = json!({
            "Status": 0,
            "Path": bad_org.to_string_lossy(),
            "Subject": "CN=Uros Miric, O=Someone Else, C=ES",
            "ProductVersion": "0.39.2"
        })
        .to_string();
        let mut runner = ScriptedRunner::new(SignatureRunOutcome::Finished {
            success: true,
            stdout: wrong_org_stdout,
            stderr: String::new(),
        });
        assert_eq!(
            admit_windows_installer(
                &bad_org,
                &dir,
                DEFAULT_WINDOWS_PUBLISHER_NAMES,
                "0.39.2",
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Err(UpdateFailure::Signature)
        );
        assert!(!bad_org.exists(), "wrong-org installer must be deleted");

        // Timeout: must fail closed and delete file immediately.
        let timed_out = dir.join("Videorc-0.39.3-win-x64.exe");
        fs::write(&timed_out, b"MZ-slow").unwrap();
        let mut runner = ScriptedRunner::new(SignatureRunOutcome::TimedOut);
        assert_eq!(
            admit_windows_installer(
                &timed_out,
                &dir,
                DEFAULT_WINDOWS_PUBLISHER_NAMES,
                "0.39.3",
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Err(UpdateFailure::Signature)
        );
        assert!(!timed_out.exists(), "timed-out installer must be deleted");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_and_validates_packaged_version_file() {
        let dir = temp_dir("version");
        assert_eq!(read_packaged_version(&dir), None);
        fs::write(dir.join(WINDOWS_VERSION_FILE), "0.38.0\n").unwrap();
        assert_eq!(read_packaged_version(&dir), Some("0.38.0".to_string()));
        fs::write(dir.join(WINDOWS_VERSION_FILE), "not-a-version\n").unwrap();
        assert_eq!(read_packaged_version(&dir), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
