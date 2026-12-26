//! Admitting and launching a downloaded Windows NSIS update installer (plan 260 WC-4.2 / WC-4.3).
//!
//! Electron hands Windows updates to `electron-updater`'s `NsisUpdater`, binding
//! `publisherName` from `VIDEORC_WINDOWS_PUBLISHER_NAME` at build time. The
//! GPUI app drives the same sequence itself after [`crate::feed::verify_download`]
//! proves the downloaded `.exe` matches the feed's byte size and SHA-512:
//!
//! 1. Save the download under our own fixed ASCII `.exe` filename
//!    ([`PENDING_INSTALLER_FILENAME`]) inside the updater's `download` folder,
//!    never trusting characters from the feed URL, and enforce a strict
//!    `^[A-Za-z0-9._-]+\.exe$` rule in [`validate_installer_path`].
//! 2. Verify its Windows Authenticode signature against the publisher compiled
//!    in from `VIDEORC_WINDOWS_PUBLISHER_NAME` (using `electron-updater`'s exact
//!    `verifySignature` comparison: full DN matches all keys, bare name matches
//!    `CN`; empty fails closed) AND verify its `ProductVersion` matches the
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

/// Build-time environment variable providing the trusted Windows code-signing
/// publisher (same variable Electron's `electron-builder.windows-signed.cjs`
/// and `generate-windows-alpha-manifest.mjs` require). When unset or blank at
/// build time, release builds fail closed and refuse all updates.
pub const WINDOWS_PUBLISHER_NAME_ENV: &str = "VIDEORC_WINDOWS_PUBLISHER_NAME";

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

/// Publisher names trusted for this update check.
///
/// - `compiled_publisher` comes from `option_env!("VIDEORC_WINDOWS_PUBLISHER_NAME")`.
/// - Release builds (`ALLOW_LOCAL_WINDOWS_OVERRIDES == false`) and non-local
///   feeds NEVER honor `local_override`.
/// - When `compiled_publisher` is `None` or blank (and no debug loopback
///   override applies), returns an empty list so the updater fails closed.
pub fn effective_publisher_names(
    compiled_publisher: Option<&str>,
    is_local_feed: bool,
    local_override: Option<&str>,
) -> Vec<String> {
    effective_publisher_names_with_allowance(
        ALLOW_LOCAL_WINDOWS_OVERRIDES,
        compiled_publisher,
        is_local_feed,
        local_override,
    )
}

/// Pure rule behind [`effective_publisher_names`] so unit tests can prove both
/// release (`allow_local_overrides = false`) and debug (`true`) behavior.
pub fn effective_publisher_names_with_allowance(
    allow_local_overrides: bool,
    compiled_publisher: Option<&str>,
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
    compiled_publisher
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| vec![name.to_string()])
        .unwrap_or_default()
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

/// Checks a downloaded Windows installer's publisher configuration, path,
/// Authenticode signature, and `ProductVersion` against `expected_version`.
/// Fails closed if `publisher_names` is empty or any check fails, deleting the
/// downloaded file immediately before returning [`UpdateFailure::Signature`].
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
    if publisher_names.is_empty() || publisher_names.iter().all(|name| name.trim().is_empty()) {
        log.warn("Windows update refused: no trusted publisher configured at build time");
        let _ = fs::remove_file(installer);
        return Err(UpdateFailure::Signature);
    }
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

/// What the app does with an admitted installer at the quit (`apply_at_quit`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitInstall {
    /// Spawn the installer with this plan. It stages the new version beside
    /// the installed one and swaps it in, or puts every item back (WC-4.3).
    Launch(WindowsInstallPlan),
    /// The backend didn't confirm its stop: never install over it. The
    /// installer stays where it is and the update is offered again on the
    /// next launch.
    KeepForNextLaunch,
    /// The installer is not the bytes that were checked any more: delete it,
    /// never run it.
    Discard,
}

/// Decides the quit's install. `installer_intact` re-checks the deny-write
/// locked installer's size and SHA-512 and runs only when the backend
/// stopped. Natural quits install silently; Restart & install adds
/// `/LAUNCH` (`relaunch`).
pub fn quit_install(
    backend_stopped: bool,
    installer_intact: impl FnOnce() -> bool,
    installer: PathBuf,
    version: String,
    relaunch: bool,
) -> QuitInstall {
    if !backend_stopped {
        return QuitInstall::KeepForNextLaunch;
    }
    if !installer_intact() {
        return QuitInstall::Discard;
    }
    QuitInstall::Launch(WindowsInstallPlan {
        installer,
        version,
        silent: true,
        relaunch,
    })
}

/// Where the installer leaves why it kept the installed version (W118): under
/// HKCU, the names of `INSTALL_REG_KEY`, `UPDATE_FAILURE_CODE_VALUE` and
/// `UPDATE_FAILURE_VERSION_VALUE` in `scripts/lib/gpui-windows-bundle.mjs`
/// (its test keeps them equal). The app has quit by then and never sees the
/// installer's exit code.
pub const INSTALL_REG_KEY: &str = r"Software\dc132180-0846-56c7-9bcd-5739e177950a";
pub const UPDATE_FAILURE_CODE_VALUE: &str = "UpdateFailureCode";
pub const UPDATE_FAILURE_VERSION_VALUE: &str = "UpdateFailureVersion";

/// Why an update left the installed version in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptBecause {
    /// The new files could not be written (a full disk). Nothing was moved.
    NotCopied,
    /// An installed file could not be replaced (another program holds it).
    /// Every file is back.
    NotReplaced,
    /// The same, and not every file could be put back. The next run of the
    /// installer finishes that first.
    NotPutBack,
}

/// An update that did not install, for the next launch to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedUpdate {
    /// The version that was to be installed.
    pub version: String,
    /// The version still running.
    pub current: String,
    pub because: KeptBecause,
}

/// What the installer left behind, as something to say; `None` when it left
/// nothing, an unknown code, or a version that is not newer than the one
/// running (it was installed some other way since).
pub fn failed_update(
    code: Option<u32>,
    version: Option<&str>,
    current: &str,
) -> Option<FailedUpdate> {
    let because = match code? {
        3 => KeptBecause::NotCopied,
        4 => KeptBecause::NotReplaced,
        5 => KeptBecause::NotPutBack,
        _ => return None,
    };
    let version = Version::parse(version?).ok()?;
    (version > Version::parse(current).ok()?).then(|| FailedUpdate {
        version: version.to_string(),
        current: current.to_string(),
        because,
    })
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
    use serde_json::{Value, json};

    use super::*;
    use crate::feed::{FeedFile, verify_download};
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
    fn a_kept_version_is_said_once_with_its_reason() {
        for (code, because) in [
            (3, KeptBecause::NotCopied),
            (4, KeptBecause::NotReplaced),
            (5, KeptBecause::NotPutBack),
        ] {
            assert_eq!(
                failed_update(Some(code), Some("0.40.2"), "0.40.1"),
                Some(FailedUpdate {
                    version: "0.40.2".into(),
                    current: "0.40.1".into(),
                    because,
                })
            );
        }
        for (code, version) in [
            (None, Some("0.40.2")),
            (Some(4), None),
            // Installed, aborted before it began, or a code of a later version.
            (Some(0), Some("0.40.2")),
            (Some(2), Some("0.40.2")),
            (Some(9), Some("0.40.2")),
            // Installed by hand since, or not a version.
            (Some(4), Some("0.40.1")),
            (Some(4), Some("0.39.9")),
            (Some(4), Some("newest")),
        ] {
            assert_eq!(
                failed_update(code, version, "0.40.1"),
                None,
                "{code:?} {version:?}"
            );
        }
    }

    #[test]
    fn release_build_fails_closed_when_compiled_publisher_is_unset_and_ignores_overrides() {
        // Unset / blank compiled publisher in release mode: empty -> fail closed,
        // even when a local loopback override is supplied.
        assert!(
            effective_publisher_names_with_allowance(false, None, true, Some("Videorc Local Test"))
                .is_empty()
        );
        assert!(
            effective_publisher_names_with_allowance(
                false,
                Some("   "),
                true,
                Some("Videorc Local Test")
            )
            .is_empty()
        );
        // Set compiled publisher in release mode: always honored, local override ignored.
        assert_eq!(
            effective_publisher_names_with_allowance(
                false,
                Some("  Build Publisher  "),
                true,
                Some("Videorc Local Test")
            ),
            vec!["Build Publisher".to_string()]
        );
        // Debug build on non-local feed: uses compiled publisher, ignores local override.
        assert_eq!(
            effective_publisher_names_with_allowance(
                true,
                Some("CN=Build Publisher, O=Build Org, C=ES"),
                false,
                Some("Videorc Local Test")
            ),
            vec!["CN=Build Publisher, O=Build Org, C=ES".to_string()]
        );
        // Debug build on loopback with override: allows local rehearsal publisher.
        assert_eq!(
            effective_publisher_names_with_allowance(
                true,
                None,
                true,
                Some("  Videorc Local Test  ")
            ),
            vec!["Videorc Local Test".to_string()]
        );
        // Debug build on loopback with blank override falls back to compiled publisher.
        assert_eq!(
            effective_publisher_names_with_allowance(
                true,
                Some("Build Publisher"),
                true,
                Some("   ")
            ),
            vec!["Build Publisher".to_string()]
        );
    }

    #[test]
    fn admit_fails_closed_before_powershell_when_no_publisher_is_configured() {
        let dir = temp_dir("no-publisher");
        let file = dir.join(PENDING_INSTALLER_FILENAME);
        fs::write(&file, b"MZ-signed").unwrap();
        let mut runner = ScriptedRunner::new(SignatureRunOutcome::Finished {
            success: true,
            stdout: json!({
                "Status": 0,
                "Path": file.to_string_lossy(),
                "Subject": "CN=Someone, O=Someone, C=ES",
                "ProductVersion": "0.39.0"
            })
            .to_string(),
            stderr: String::new(),
        });
        let mut log = UpdaterLog::new();
        let mut clock = || 1000_u64;
        assert_eq!(
            admit_windows_installer(
                &file,
                &dir,
                &[],
                "0.39.0",
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Err(UpdateFailure::Signature)
        );
        assert_eq!(
            runner.calls, 0,
            "PowerShell must not run without a publisher"
        );
        assert!(!file.exists(), "installer must be deleted on fail-closed");
        let _ = fs::remove_dir_all(&dir);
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
                "Subject": "CN=Test Publisher, O=Test Publisher, C=ES",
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
                &["Test Publisher"],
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
    fn admit_matches_bare_cn_or_full_dn_like_electron_updater_and_blocks_rollback() {
        let dir = temp_dir("admit");
        let good = dir.join(PENDING_INSTALLER_FILENAME);
        fs::write(&good, b"MZ-signed").unwrap();
        let valid_stdout = json!({
            "Status": 0,
            "Path": good.to_string_lossy(),
            "Subject": "CN=Example Publisher, O=Example Org, L=Malaga, C=ES",
            "ProductVersion": "0.39.0"
        })
        .to_string();

        // Bare publisherName (as VIDEORC_WINDOWS_PUBLISHER_NAME is often passed):
        // matches CN exactly like electron-updater's verifySignature.
        let mut runner = ScriptedRunner::new(SignatureRunOutcome::Finished {
            success: true,
            stdout: valid_stdout.clone(),
            stderr: String::new(),
        });
        let mut log = UpdaterLog::new();
        let mut clock = || 1000_u64;
        assert_eq!(
            admit_windows_installer(
                &good,
                &dir,
                &["Example Publisher"],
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

        // Full DN publisherName: matches every specified key.
        let mut runner = ScriptedRunner::new(SignatureRunOutcome::Finished {
            success: true,
            stdout: valid_stdout,
            stderr: String::new(),
        });
        assert_eq!(
            admit_windows_installer(
                &good,
                &dir,
                &["CN=Example Publisher, O=Example Org, C=ES"],
                "0.39.0",
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Ok(())
        );

        // Rollback: valid signature but ProductVersion is older than feed version.
        let rollback = dir.join("Videorc-0.39.1-win-x64.exe");
        fs::write(&rollback, b"MZ-old").unwrap();
        let rollback_stdout = json!({
            "Status": 0,
            "Path": rollback.to_string_lossy(),
            "Subject": "CN=Example Publisher, O=Example Org, C=ES",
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
                &["Example Publisher"],
                "0.39.1",
                &mut runner,
                WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                &mut clock,
                &mut log,
            ),
            Err(UpdateFailure::Signature)
        );
        assert!(!rollback.exists(), "rollback installer must be deleted");

        // Full DN mismatch on O: must refuse and delete file immediately.
        let bad_org = dir.join("Videorc-0.39.2-win-x64.exe");
        fs::write(&bad_org, b"MZ-evil").unwrap();
        let wrong_org_stdout = json!({
            "Status": 0,
            "Path": bad_org.to_string_lossy(),
            "Subject": "CN=Example Publisher, O=Someone Else, C=ES",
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
                &["CN=Example Publisher, O=Example Org, C=ES"],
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
                &["Example Publisher"],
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

    fn feed_file_for(bytes: &[u8]) -> FeedFile {
        use base64::Engine as _;
        use sha2::{Digest, Sha512};
        FeedFile {
            url: "Videorc-0.40.0-win-x64.exe".to_string(),
            sha512: base64::engine::general_purpose::STANDARD.encode(Sha512::digest(bytes)),
            size: bytes.len() as u64,
        }
    }

    fn signature_answer(
        path: &Path,
        status: Value,
        subject: Value,
        version: &str,
    ) -> ScriptedRunner {
        ScriptedRunner::new(SignatureRunOutcome::Finished {
            success: true,
            stdout: json!({
                "Status": status,
                "Path": path.to_string_lossy(),
                "Subject": subject,
                "ProductVersion": version
            })
            .to_string(),
            stderr: String::new(),
        })
    }

    /// Download (size + SHA-512), admit (Authenticode publisher + version),
    /// then the quit: the steps `update_feed.rs` takes on Windows, end to end
    /// short of the spawn.
    fn admit_then_quit(
        label: &str,
        runner: &mut ScriptedRunner,
        relaunch: bool,
        tamper_after_admit: bool,
    ) -> (Result<(), UpdateFailure>, Option<QuitInstall>, bool) {
        let dir = temp_dir(label);
        let installer = dir.join(PENDING_INSTALLER_FILENAME);
        let bytes = b"MZ stand-in for Videorc 0.40.0 setup".to_vec();
        fs::write(&installer, &bytes).unwrap();
        let published = feed_file_for(&bytes);
        assert_eq!(
            verify_download(fs::File::open(&installer).unwrap(), &published).unwrap(),
            Ok(())
        );
        let mut log = UpdaterLog::new();
        let mut clock = || 1000_u64;
        let admitted = admit_windows_installer(
            &installer,
            &dir,
            &["Videorc Test Publisher"],
            "0.40.0",
            runner,
            WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
            &mut clock,
            &mut log,
        );
        let quit = admitted.is_ok().then(|| {
            if tamper_after_admit {
                let mut changed = bytes.clone();
                changed[0] ^= 1;
                fs::write(&installer, changed).unwrap();
            }
            quit_install(
                true,
                || {
                    matches!(
                        fs::File::open(&installer).map(|file| verify_download(file, &published)),
                        Ok(Ok(Ok(())))
                    )
                },
                installer.clone(),
                "0.40.0".to_string(),
                relaunch,
            )
        });
        let left = installer.exists();
        let _ = fs::remove_dir_all(&dir);
        (admitted, quit, left)
    }

    #[test]
    fn n_updates_to_n_plus_one_at_quit_with_a_signed_installer() {
        let path = std::env::temp_dir()
            .join(format!("videorc-win-install-quit-{}", std::process::id()))
            .join(PENDING_INSTALLER_FILENAME);
        let mut runner = signature_answer(
            &path,
            json!(0),
            json!("CN=Videorc Test Publisher, O=Videorc Test Publisher, C=ES"),
            "0.40.0",
        );
        let (admitted, quit, _) = admit_then_quit("quit", &mut runner, false, false);
        assert_eq!(admitted, Ok(()));
        let Some(QuitInstall::Launch(plan)) = quit else {
            panic!("a signed N+1 must launch at the quit, got {quit:?}");
        };
        assert_eq!(plan.version, "0.40.0");
        assert_eq!(plan.installer, path);
        // A natural quit installs silently and does not reopen Videorc.
        assert_eq!(plan.installer_arguments(), vec!["/S", "/UPDATED"]);

        let mut runner = signature_answer(
            &path,
            json!("Valid"),
            json!("CN=Videorc Test Publisher"),
            "0.40.0",
        );
        let (_, quit, _) = admit_then_quit("quit", &mut runner, true, false);
        let Some(QuitInstall::Launch(plan)) = quit else {
            panic!("Restart & install must launch, got {quit:?}");
        };
        assert_eq!(
            plan.installer_arguments(),
            vec!["/S", "/UPDATED", "/LAUNCH"]
        );
    }

    #[test]
    fn an_unsigned_or_wrong_publisher_n_plus_one_is_refused_and_deleted_before_the_quit() {
        let path = std::env::temp_dir()
            .join(format!("videorc-win-install-refuse-{}", std::process::id()))
            .join(PENDING_INSTALLER_FILENAME);
        let cases = [
            // Get-AuthenticodeSignature on an unsigned file: NotSigned (2), no signer.
            ("unsigned", json!(2), Value::Null),
            ("unsigned-by-name", json!("NotSigned"), Value::Null),
            // Signed and trusted, by someone else.
            (
                "wrong-publisher",
                json!(0),
                json!("CN=Someone Else, O=Someone Else, C=ES"),
            ),
            // The right name, but the chain doesn't verify (a self-made copy of the name).
            (
                "untrusted-chain",
                json!("UnknownError"),
                json!("CN=Videorc Test Publisher"),
            ),
        ];
        for (label, status, subject) in cases {
            let mut runner = signature_answer(&path, status, subject, "0.40.0");
            let (admitted, quit, left) = admit_then_quit("refuse", &mut runner, true, false);
            assert_eq!(admitted, Err(UpdateFailure::Signature), "{label}");
            assert_eq!(quit, None, "{label}: nothing to install at the quit");
            assert!(!left, "{label}: the refused installer is deleted at once");
        }
    }

    #[test]
    fn the_quit_never_runs_a_changed_installer_or_installs_over_a_running_backend() {
        let path = std::env::temp_dir()
            .join(format!("videorc-win-install-tamper-{}", std::process::id()))
            .join(PENDING_INSTALLER_FILENAME);
        let mut runner = signature_answer(
            &path,
            json!(0),
            json!("CN=Videorc Test Publisher"),
            "0.40.0",
        );
        let (admitted, quit, _) = admit_then_quit("tamper", &mut runner, false, true);
        assert_eq!(admitted, Ok(()));
        assert_eq!(quit, Some(QuitInstall::Discard));

        let mut checked = false;
        assert_eq!(
            quit_install(
                false,
                || {
                    checked = true;
                    true
                },
                PathBuf::from("C:\\updater\\download\\videorc-update-installer.exe"),
                "0.40.0".to_string(),
                true,
            ),
            QuitInstall::KeepForNextLaunch
        );
        assert!(
            !checked,
            "no re-check (and no install) while the backend may still run"
        );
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
