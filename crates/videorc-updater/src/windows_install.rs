//! Admitting and launching a downloaded Windows NSIS update installer (plan 260 WC-4.2 / WC-4.3).
//!
//! Electron hands Windows updates to `electron-updater`'s `NsisUpdater`. The
//! GPUI app drives the same sequence itself after [`crate::feed::verify_download`]
//! proves the downloaded `.exe` matches the feed's byte size and SHA-512:
//!
//! 1. Confirm the downloaded file lives inside the updater's `download` folder
//!    and ends with `.exe` ([`validate_installer_path`]).
//! 2. Verify its Windows Authenticode signature against Videorc's publisher
//!    through [`crate::windows_signature::verify_installer_signature`]
//!    ([`admit_windows_installer`]). On any refusal, timeout, or verification
//!    error, delete the downloaded installer immediately so untrusted bytes
//!    never remain on disk and the existing installation stays untouched.
//! 3. At quit (after the backend stops under the interruption lease), spawn the
//!    verified NSIS installer detached with `/S /UPDATED` (plus `/LAUNCH` when
//!    the streamer clicked Restart & install). If the installer fails or exits
//!    before overwriting, nothing deleted the previous installation beforehand.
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
    SignatureRunner, signature_check_command_line, verify_installer_signature,
};

/// Videorc's shipped Windows Authenticode signer CN (Azure Trusted Signing).
pub const DEFAULT_WINDOWS_PUBLISHER_NAMES: &[&str] = &["Uros Miric"];

/// Loopback-rehearsal-only override for the trusted Authenticode publisher CN
/// when `VIDEORC_UPDATE_FEED_URL` points at a feed on this computer. Ignored
/// for every non-local feed; signature verification itself is never bypassed.
pub const UPDATE_LOCAL_PUBLISHER_ENV: &str = "VIDEORC_UPDATE_LOCAL_PUBLISHER_NAME";

/// Packaged version file written by `scripts/package-gpui-windows.mjs` under
/// `resources/version.txt`.
pub const WINDOWS_VERSION_FILE: &str = "version.txt";

/// Publisher CNs trusted for this update check. Non-local feeds always trust
/// [`DEFAULT_WINDOWS_PUBLISHER_NAMES`]; a loopback rehearsal feed may name a
/// locally trusted test code-signing CN while still requiring a Valid
/// Authenticode signature.
pub fn effective_publisher_names(is_local_feed: bool, local_override: Option<&str>) -> Vec<String> {
    if is_local_feed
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
    NotAnExecutable,
    UnsafeForShell,
}

impl fmt::Display for WindowsInstallPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotInDownloadsDir => {
                "the downloaded installer path is outside the updater download folder"
            }
            Self::NotAnExecutable => "the downloaded Windows update is not an .exe installer",
            Self::UnsafeForShell => {
                "the downloaded installer path contains characters the signature check refuses"
            }
        })
    }
}

impl std::error::Error for WindowsInstallPathError {}

/// Ensures `installer` is a direct `.exe` child of `downloads_dir` with no path
/// traversal and a path safe to hand to `verify_installer_signature`.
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
    let is_exe = installer
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if !is_exe {
        return Err(WindowsInstallPathError::NotAnExecutable);
    }
    let Some(path_str) = installer.to_str() else {
        return Err(WindowsInstallPathError::UnsafeForShell);
    };
    if signature_check_command_line(path_str).is_none() {
        return Err(WindowsInstallPathError::UnsafeForShell);
    }
    Ok(())
}

/// Checks a downloaded Windows installer's path and Authenticode signature.
/// Any failure or untrusted signature removes the downloaded file from disk
/// before returning [`UpdateFailure::Signature`].
pub fn admit_windows_installer(
    installer: &Path,
    downloads_dir: &Path,
    publisher_names: &[&str],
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
    match verify_installer_signature(runner, publisher_names, path_str, timeout_ms, now_ms, log) {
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

    struct ScriptedRunner(SignatureRunOutcome);

    impl SignatureRunner for ScriptedRunner {
        fn run(&mut self, _command_line: &str, _timeout_ms: u64) -> SignatureRunOutcome {
            self.0.clone()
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
    fn publisher_override_applies_only_to_loopback_feeds() {
        assert_eq!(
            effective_publisher_names(false, Some("Videorc Local Test")),
            vec!["Uros Miric".to_string()]
        );
        assert_eq!(
            effective_publisher_names(true, None),
            vec!["Uros Miric".to_string()]
        );
        assert_eq!(
            effective_publisher_names(true, Some("   ")),
            vec!["Uros Miric".to_string()]
        );
        assert_eq!(
            effective_publisher_names(true, Some("  Videorc Local Test  ")),
            vec!["Videorc Local Test".to_string()]
        );
    }

    #[test]
    fn validates_installer_path_strictly_within_downloads_dir() {
        let downloads = Path::new("/tmp/profile/updater/download");
        assert_eq!(
            validate_installer_path(&downloads.join("Videorc-0.39.0-win-x64.exe"), downloads),
            Ok(())
        );
        assert_eq!(
            validate_installer_path(&downloads.join("Videorc-0.39.0-win-x64.EXE"), downloads),
            Ok(())
        );
        assert_eq!(
            validate_installer_path(&downloads.join("Videorc-0.39.0-win-x64.zip"), downloads),
            Err(WindowsInstallPathError::NotAnExecutable)
        );
        assert_eq!(
            validate_installer_path(&downloads.join("../evil.exe"), downloads),
            Err(WindowsInstallPathError::NotInDownloadsDir)
        );
        assert_eq!(
            validate_installer_path(Path::new("/tmp/other/Videorc.exe"), downloads),
            Err(WindowsInstallPathError::NotInDownloadsDir)
        );
        assert_eq!(
            validate_installer_path(&downloads.join("bad%name.exe"), downloads),
            Err(WindowsInstallPathError::UnsafeForShell)
        );
    }

    #[test]
    fn nsis_arguments_match_silent_update_and_relaunch_intent() {
        let restart = WindowsInstallPlan {
            installer: PathBuf::from("C:\\tmp\\Videorc-0.39.0-win-x64.exe"),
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
    fn admit_keeps_signed_installer_and_deletes_untrusted_or_errored_installer() {
        let dir = temp_dir("admit");
        let good = dir.join("Videorc-0.39.0-win-x64.exe");
        fs::write(&good, b"MZ-signed").unwrap();
        let valid_stdout = json!({
            "Status": 0,
            "Path": good.to_string_lossy(),
            "Subject": "CN=Uros Miric, O=Uros Miric, L=Malaga, C=ES"
        })
        .to_string();
        let mut runner = ScriptedRunner(SignatureRunOutcome::Finished {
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

        // Wrong signer: must refuse and delete file immediately.
        let bad_signer = dir.join("Videorc-0.39.1-win-x64.exe");
        fs::write(&bad_signer, b"MZ-evil").unwrap();
        let wrong_stdout = json!({
            "Status": 0,
            "Path": bad_signer.to_string_lossy(),
            "Subject": "CN=Evil Corp, C=US"
        })
        .to_string();
        let mut runner = ScriptedRunner(SignatureRunOutcome::Finished {
            success: true,
            stdout: wrong_stdout,
            stderr: String::new(),
        });
        assert_eq!(
            admit_windows_installer(
                &bad_signer,
                &dir,
                DEFAULT_WINDOWS_PUBLISHER_NAMES,
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Err(UpdateFailure::Signature)
        );
        assert!(!bad_signer.exists(), "untrusted installer must be deleted");

        // Timeout: must fail closed and delete file immediately.
        let timed_out = dir.join("Videorc-0.39.2-win-x64.exe");
        fs::write(&timed_out, b"MZ-slow").unwrap();
        let mut runner = ScriptedRunner(SignatureRunOutcome::TimedOut);
        assert_eq!(
            admit_windows_installer(
                &timed_out,
                &dir,
                DEFAULT_WINDOWS_PUBLISHER_NAMES,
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
