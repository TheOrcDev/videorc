//! Whether a downloaded installer is signed by Videorc's publisher (Windows).
//!
//! The feed's SHA-512 says the bytes are the ones that were published. This
//! says who published them and which version the installer claims to be.
//! Windows itself does the checking, through PowerShell's
//! `Get-AuthenticodeSignature` and `VersionInfo.ProductVersion`; this module
//! invokes `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`
//! directly (no `cmd.exe` shell) and passes the installer path solely in the
//! [`SIGNATURE_PATH_ENV`] environment variable so no character in a path
//! (including ASCII or Unicode smart quotes U+2018..U+201B) can ever be
//! interpreted as PowerShell syntax.
//!
//! The trust rule is fail-closed:
//! - Status must be `Valid` (`0` or `"Valid"`).
//! - `Path` MUST be returned by PowerShell and match the downloaded installer
//!   path (normalized case-insensitively). A missing `Path` is refused.
//! - `Subject` must match one of the expected publisher distinguished names.
//! - When an expected feed version is provided, `ProductVersion` MUST be
//!   present and match its `major.minor.patch` (blocking rollback attacks).

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use semver::Version;
use serde_json::Value;

use crate::log::UpdaterLog;

/// How long PowerShell may take: three minutes (field report 2026-11-10: a
/// 210 MB installer took 18-21 s at 92% CPU, exceeding electron-updater's 20 s).
pub const WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS: u64 = 3 * 60 * 1000;

/// Environment variable carrying the installer path into PowerShell so the
/// path is never interpolated into a PowerShell command string.
pub const SIGNATURE_PATH_ENV: &str = "VIDEORC_SIG_PATH";

/// Constant PowerShell script (zero user/feed interpolation): forces UTF-8
/// stdout without BOM (preserving non-ASCII signers like Málaga), verifies
/// Authenticode on `$env:VIDEORC_SIG_PATH`, and reads `ProductVersion` from
/// the same file in one invocation.
pub const SIGNATURE_CHECK_SCRIPT: &str = "\
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); \
$sig = Get-AuthenticodeSignature -LiteralPath $env:VIDEORC_SIG_PATH; \
$ver = (Get-Item -LiteralPath $env:VIDEORC_SIG_PATH).VersionInfo.ProductVersion; \
[PSCustomObject]@{Status=[int]$sig.Status;Path=$sig.Path;Subject=$sig.SignerCertificate.Subject;ProductVersion=$ver} | ConvertTo-Json -Compress";

/// Absolute path to Windows PowerShell under `%SystemRoot%`, never resolved
/// through `PATH` or the current directory.
pub fn powershell_executable(system_root: Option<&OsStr>) -> PathBuf {
    let root = system_root
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| OsStr::new("C:\\Windows"));
    Path::new(root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

/// Constant PowerShell arguments; the installer path is never interpolated here
/// and instead travels exclusively in [`SIGNATURE_PATH_ENV`].
pub fn signature_check_arguments() -> [&'static str; 6] {
    [
        "-NoProfile",
        "-NonInteractive",
        "-InputFormat",
        "None",
        "-Command",
        SIGNATURE_CHECK_SCRIPT,
    ]
}

/// Rejects empty paths and control characters (including NUL, CR, LF) before
/// handing a path to the OS environment.
pub fn is_safe_signature_path(installer_path: &str) -> bool {
    !installer_path.is_empty() && !installer_path.chars().any(char::is_control)
}

/// `CN=Uros Miric, O=Uros Miric, S="A, B"` as keys and values. A key that
/// comes twice keeps its last value. Empty for a bare name.
pub fn parse_distinguished_name(name: &str) -> BTreeMap<String, String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for character in name.chars() {
        if character == '"' {
            quoted = !quoted;
            current.push(character);
        } else if character == ',' && !quoted {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(character);
        }
    }
    parts.push(current);

    let mut result = BTreeMap::new();
    for part in parts {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let mut value = value.trim();
        if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value = &value[1..value.len() - 1];
        }
        result.insert(key.to_string(), value.to_string());
    }
    result
}

/// Whether the signer is one of the publishers. A publisher written as a
/// distinguished name must match in every part it names; a bare name must
/// be the signer's common name.
fn signer_matches(publisher_names: &[&str], subject: &str) -> bool {
    let signer = parse_distinguished_name(subject);
    publisher_names.iter().any(|name| {
        let wanted = parse_distinguished_name(name);
        if wanted.is_empty() {
            return signer.get("CN").map(String::as_str) == Some(*name);
        }
        wanted
            .iter()
            .all(|(key, value)| signer.get(key) == Some(value))
    })
}

/// Parses a Windows `ProductVersion` (`0.39.0`, `0.39.0-alpha.1`, or 4-part
/// `0.39.0.0`) into `(major, minor, patch)`.
fn parse_windows_version_triple(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim();
    if let Ok(version) = Version::parse(trimmed) {
        return Some((version.major, version.minor, version.patch));
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() == 4 {
        let major = parts[0].parse().ok()?;
        let minor = parts[1].parse().ok()?;
        let patch = parts[2].parse().ok()?;
        let _revision: u64 = parts[3].parse().ok()?;
        return Some((major, minor, patch));
    }
    None
}

/// Whether the installer's `ProductVersion` agrees with the feed's promised
/// `major.minor.patch` (blocking rollback to an older signed installer).
pub fn product_version_matches(product_version: &str, expected_version: &str) -> bool {
    let (Some(found), Some(expected)) = (
        parse_windows_version_triple(product_version),
        parse_windows_version_triple(expected_version),
    ) else {
        return false;
    };
    found == expected
}

fn is_separator(character: char) -> bool {
    character == '\\' || character == '/'
}

/// The segments after the root: no empty ones, no `.`, and `..` resolved.
fn normalize_tail(tail: &[char], allow_above_root: bool) -> String {
    let mut kept: Vec<String> = Vec::new();
    for segment in tail.split(|character| is_separator(*character)) {
        let segment: String = segment.iter().collect();
        match segment.as_str() {
            "" | "." => {}
            ".." => {
                if kept.last().is_some_and(|last| last != "..") {
                    kept.pop();
                } else if allow_above_root {
                    kept.push(segment);
                }
            }
            _ => kept.push(segment),
        }
    }
    kept.join("\\")
}

/// A Windows path in one spelling: backslashes, no doubled separators, no
/// `.` or `..` segments. Follows Node's `path.win32.normalize` for drive,
/// UNC and rooted paths.
pub fn normalize_windows_path(path: &str) -> String {
    let characters: Vec<char> = path.chars().collect();
    let length = characters.len();
    if length == 0 {
        return ".".to_string();
    }
    if length == 1 {
        return if is_separator(characters[0]) {
            "\\".to_string()
        } else {
            path.to_string()
        };
    }

    let mut root_end = 0;
    let mut device: Option<String> = None;
    let mut absolute = false;
    if is_separator(characters[0]) {
        absolute = true;
        if is_separator(characters[1]) {
            // Perhaps a UNC root: \\server\share.
            let server_start = 2;
            let mut index = server_start;
            while index < length && !is_separator(characters[index]) {
                index += 1;
            }
            if index < length && index != server_start {
                let server: String = characters[server_start..index].iter().collect();
                let separators_start = index;
                while index < length && is_separator(characters[index]) {
                    index += 1;
                }
                if index < length && index != separators_start {
                    let share_start = index;
                    while index < length && !is_separator(characters[index]) {
                        index += 1;
                    }
                    let share: String = characters[share_start..index].iter().collect();
                    if index == length {
                        return format!("\\\\{server}\\{share}\\");
                    }
                    if index != share_start {
                        device = Some(format!("\\\\{server}\\{share}"));
                        root_end = index;
                    }
                }
            }
        } else {
            root_end = 1;
        }
    } else if characters[0].is_ascii_alphabetic() && characters[1] == ':' {
        device = Some(characters[..2].iter().collect());
        root_end = 2;
        if length > 2 && is_separator(characters[2]) {
            absolute = true;
            root_end = 3;
        }
    }

    let mut tail = if root_end < length {
        normalize_tail(&characters[root_end..], !absolute)
    } else {
        String::new()
    };
    if tail.is_empty() && !absolute {
        tail.push('.');
    }
    if !tail.is_empty() && is_separator(characters[length - 1]) {
        tail.push('\\');
    }
    match (device, absolute) {
        (None, true) => format!("\\{tail}"),
        (None, false) => tail,
        (Some(device), true) => format!("{device}\\{tail}"),
        (Some(device), false) => format!("{device}{tail}"),
    }
}

/// Trims white space and any UTF-8 BOM PowerShell may emit.
fn trim_answer(text: &str) -> &str {
    text.trim_matches(|character: char| character.is_whitespace() || character == '\u{feff}')
}

/// The status as the reason names it, for an answer that is not Valid.
fn status_text(status: Option<&Value>) -> String {
    match status {
        None => "undefined".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

/// `None` when the installer is trusted, otherwise why it is not.
/// `output` is what PowerShell printed, as JSON.
pub fn signature_verdict(
    publisher_names: &[&str],
    installer_path: &str,
    output: &Value,
) -> Option<String> {
    signature_verdict_with_version(publisher_names, installer_path, None, output)
}

/// Like [`signature_verdict`], and when `expected_version` is `Some`, also
/// requires `output.ProductVersion` to match its `major.minor.patch`.
pub fn signature_verdict_with_version(
    publisher_names: &[&str],
    installer_path: &str,
    expected_version: Option<&str>,
    output: &Value,
) -> Option<String> {
    let status = output.get("Status");
    // 0 is SignatureStatus.Valid; the name covers PowerShell builds that
    // print the enum by name.
    let valid = match status {
        Some(Value::Number(number)) => number.as_f64() == Some(0.0),
        Some(Value::String(name)) => name == "Valid",
        _ => false,
    };
    if !valid {
        return Some(format!(
            "signature status {} is not Valid",
            status_text(status)
        ));
    }
    let Some(checked_path) = output
        .get("Path")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
    else {
        return Some("PowerShell did not return the checked path".to_string());
    };
    let checked = normalize_windows_path(checked_path).to_lowercase();
    let downloaded = normalize_windows_path(installer_path).to_lowercase();
    if checked != downloaded {
        return Some(format!(
            "PowerShell checked {checked_path}, not the downloaded installer"
        ));
    }
    let subject = output
        .get("Subject")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if subject.is_empty() || !signer_matches(publisher_names, subject) {
        return Some(format!(
            "publisherNames: {}, signer: {}",
            publisher_names.join(" | "),
            if subject.is_empty() { "none" } else { subject }
        ));
    }
    if let Some(expected) = expected_version {
        let found = output
            .get("ProductVersion")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty());
        match found {
            Some(found) if product_version_matches(found, expected) => {}
            Some(found) => {
                return Some(format!(
                    "installer ProductVersion {found} does not match expected {expected}"
                ));
            }
            None => {
                return Some(format!(
                    "installer ProductVersion is missing (expected {expected})"
                ));
            }
        }
    }
    None
}

/// How the PowerShell run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureRunOutcome {
    /// It ran past the time it was given and was stopped.
    TimedOut,
    /// It could not be started.
    NotStarted(String),
    /// It ran to its end. `success` is a zero exit code.
    Finished {
        success: bool,
        stdout: String,
        stderr: String,
    },
}

/// Runs the signature check for `installer_path` (passed to PowerShell via
/// [`SIGNATURE_PATH_ENV`], never interpolated into a command string).
pub trait SignatureRunner {
    fn run(&mut self, installer_path: &str, timeout_ms: u64) -> SignatureRunOutcome;
}

/// Why the check itself could not be made. The update is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureCheckError {
    /// The installer's path is empty or contains control characters.
    Path,
    /// PowerShell ran out of time.
    TimedOut { timeout_ms: u64 },
    /// PowerShell failed, or said something on its error stream.
    Tool(String),
    /// PowerShell's answer is not the JSON that was asked for.
    Unreadable(String),
}

impl fmt::Display for SignatureCheckError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path => formatter.write_str(
                "Couldn't check the update's signature: the folder it was saved in has a name the check can't use.",
            ),
            Self::TimedOut { timeout_ms } => write!(
                formatter,
                "Checking the update's signature took longer than {} seconds, so the download was discarded.",
                (timeout_ms + 500) / 1000
            ),
            Self::Tool(detail) => {
                write!(formatter, "Couldn't check the update's signature: {detail}")
            }
            Self::Unreadable(answer) => {
                write!(formatter, "Couldn't read the update's signature: {answer}")
            }
        }
    }
}

impl std::error::Error for SignatureCheckError {}

/// Checks the installer at `installer_path`. `Ok(None)` means it is signed
/// by one of `publisher_names`; `Ok(Some(reason))` means it is not; an
/// error means the check could not be made. Only `Ok(None)` may install.
pub fn verify_installer_signature(
    runner: &mut dyn SignatureRunner,
    publisher_names: &[&str],
    installer_path: &str,
    timeout_ms: u64,
    now_ms: &mut dyn FnMut() -> u64,
    log: &mut UpdaterLog,
) -> Result<Option<String>, SignatureCheckError> {
    verify_installer_signature_and_version(
        runner,
        publisher_names,
        installer_path,
        None,
        timeout_ms,
        now_ms,
        log,
    )
}

/// Like [`verify_installer_signature`], and when `expected_version` is `Some`,
/// also verifies the installer's `ProductVersion` matches the feed's version.
pub fn verify_installer_signature_and_version(
    runner: &mut dyn SignatureRunner,
    publisher_names: &[&str],
    installer_path: &str,
    expected_version: Option<&str>,
    timeout_ms: u64,
    now_ms: &mut dyn FnMut() -> u64,
    log: &mut UpdaterLog,
) -> Result<Option<String>, SignatureCheckError> {
    if !is_safe_signature_path(installer_path) {
        return Err(SignatureCheckError::Path);
    }
    let started_at = now_ms();
    log.info(&format!("Verifying signature of {installer_path}"));
    let outcome = runner.run(installer_path, timeout_ms);
    let seconds = now_ms().saturating_sub(started_at) as f64 / 1000.0;

    let (success, stdout, stderr) = match outcome {
        SignatureRunOutcome::TimedOut => return Err(SignatureCheckError::TimedOut { timeout_ms }),
        SignatureRunOutcome::NotStarted(detail) => return Err(SignatureCheckError::Tool(detail)),
        SignatureRunOutcome::Finished {
            success,
            stdout,
            stderr,
        } => (success, stdout, stderr),
    };
    let said = trim_answer(&stderr);
    if !success || !said.is_empty() {
        let detail = if said.is_empty() {
            "PowerShell reported an error"
        } else {
            said
        };
        return Err(SignatureCheckError::Tool(detail.to_string()));
    }
    let answer = trim_answer(&stdout);
    let output: Value = serde_json::from_str(answer)
        .map_err(|_| SignatureCheckError::Unreadable(answer.chars().take(200).collect()))?;

    let verdict =
        signature_verdict_with_version(publisher_names, installer_path, expected_version, &output);
    match &verdict {
        Some(reason) => log.warn(&format!(
            "Signature check failed after {seconds:.1} s: {reason}"
        )),
        None => log.info(&format!("Signature check passed in {seconds:.1} s")),
    }
    Ok(verdict)
}

/// Runs Windows PowerShell directly from `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`
/// (no `cmd.exe`), passing `installer_path` solely via [`SIGNATURE_PATH_ENV`].
#[cfg(windows)]
pub struct PowerShellRunner;

#[cfg(windows)]
impl SignatureRunner for PowerShellRunner {
    fn run(&mut self, installer_path: &str, timeout_ms: u64) -> SignatureRunOutcome {
        use std::io::Read;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        /// No console window flashes over the stream.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let system_root = std::env::var_os("SystemRoot");
        let shell = powershell_executable(system_root.as_deref());

        let spawned = Command::new(shell)
            .args(signature_check_arguments())
            // Empty PSModulePath avoids a PowerShell 7 module path breaking
            // Windows PowerShell (electron-builder #7127).
            .env("PSModulePath", "")
            // Pass the path strictly via env so no quotes or punctuation can
            // ever alter PowerShell parsing.
            .env(SIGNATURE_PATH_ENV, installer_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => return SignatureRunOutcome::NotStarted(error.to_string()),
        };

        // Both pipes are read on their own threads, so a full pipe never
        // stalls PowerShell.
        fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                if let Some(mut pipe) = pipe {
                    let _ = pipe.read_to_end(&mut bytes);
                }
                String::from_utf8_lossy(&bytes).into_owned()
            })
        }
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());

        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return SignatureRunOutcome::TimedOut;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return SignatureRunOutcome::NotStarted(error.to_string());
                }
            }
        };
        SignatureRunOutcome::Finished {
            success: status.success(),
            stdout: stdout.join().unwrap_or_default(),
            stderr: stderr.join().unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::log::{UpdaterLogEntry, UpdaterLogLevel};

    const INSTALLER: &str = "C:\\Users\\tester\\AppData\\Local\\@videorcdesktop-updater\\pending\\temp-Videorc-0.21.0-win-x64.exe";
    const SUBJECT: &str = "CN=Uros Miric, O=Uros Miric, L=Malaga, S=Málaga, C=ES";
    const PUBLISHER: &[&str] = &["CN=Uros Miric, O=Uros Miric, C=ES"];

    fn valid() -> Value {
        json!({
            "Status": 0,
            "Path": INSTALLER,
            "Subject": SUBJECT,
            "ProductVersion": "0.21.0"
        })
    }

    fn with(field: &str, value: Value) -> Value {
        let mut output = valid();
        output[field] = value;
        output
    }

    /// Answers every run with one outcome, and keeps what it was asked.
    struct FakeRunner {
        outcome: SignatureRunOutcome,
        calls: Vec<(String, u64)>,
    }

    impl FakeRunner {
        fn new(outcome: SignatureRunOutcome) -> Self {
            Self {
                outcome,
                calls: Vec::new(),
            }
        }

        fn printing(stdout: &str) -> Self {
            Self::finished(true, stdout, "")
        }

        fn finished(success: bool, stdout: &str, stderr: &str) -> Self {
            Self::new(SignatureRunOutcome::Finished {
                success,
                stdout: stdout.to_string(),
                stderr: stderr.to_string(),
            })
        }
    }

    impl SignatureRunner for FakeRunner {
        fn run(&mut self, installer_path: &str, timeout_ms: u64) -> SignatureRunOutcome {
            self.calls.push((installer_path.to_string(), timeout_ms));
            self.outcome.clone()
        }
    }

    fn verify(
        runner: &mut FakeRunner,
        publisher_names: &[&str],
        path: &str,
    ) -> (
        Result<Option<String>, SignatureCheckError>,
        Vec<UpdaterLogEntry>,
    ) {
        let mut log = UpdaterLog::with(40, Box::new(|| 0), Box::new(|_, _| Ok(())));
        // The run takes 18.4 s on this clock.
        let mut ticks = [1_000_u64, 19_400].into_iter();
        let mut now = move || ticks.next().unwrap_or(19_400);
        let result = verify_installer_signature(
            runner,
            publisher_names,
            path,
            WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
            &mut now,
            &mut log,
        );
        (result, log.snapshot())
    }

    // Windows update signature check

    #[test]
    fn allows_minutes_not_twenty_seconds_for_a_large_installer_on_a_busy_machine() {
        const { assert!(WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS >= 120_000) };
    }

    #[test]
    fn powershell_path_is_absolute_under_system_root_never_from_path() {
        assert_eq!(
            powershell_executable(Some(OsStr::new("D:\\Windows"))),
            PathBuf::from("D:\\Windows")
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        );
        assert_eq!(
            powershell_executable(None),
            PathBuf::from("C:\\Windows")
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        );
        assert_eq!(
            powershell_executable(Some(OsStr::new(""))),
            powershell_executable(None)
        );
    }

    #[test]
    fn command_uses_env_var_and_never_interpolates_smart_quotes_or_payloads() {
        let args = signature_check_arguments();
        assert_eq!(args[0], "-NoProfile");
        assert_eq!(args[1], "-NonInteractive");
        assert_eq!(args[4], "-Command");
        let script = args[5];
        assert!(script.contains("-LiteralPath $env:VIDEORC_SIG_PATH"));
        assert!(script.contains("VersionInfo.ProductVersion"));
        assert!(script.contains("OutputEncoding"));
        // Even a path containing Unicode smart quotes (U+2018..U+201B) and
        // PowerShell command separators never touches the script string.
        let crafted = "C:\\Users\\t\\Videorc\u{2018};Start-Process calc;\u{2019}.exe";
        assert!(!script.contains(crafted));
        assert!(!script.contains('\u{2018}'));
        assert!(!script.contains('\u{2019}'));
    }

    #[test]
    fn passes_path_and_timeout_to_runner() {
        let mut runner = FakeRunner::printing(&valid().to_string());
        let (result, _) = verify(&mut runner, PUBLISHER, INSTALLER);
        assert_eq!(result, Ok(None));
        assert_eq!(runner.calls.len(), 1);
        assert_eq!(runner.calls[0].0, INSTALLER);
        assert_eq!(runner.calls[0].1, WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS);
    }

    #[test]
    fn rejects_with_plain_words_when_the_check_times_out() {
        let mut runner = FakeRunner::new(SignatureRunOutcome::TimedOut);
        let (result, _) = verify(&mut runner, PUBLISHER, INSTALLER);
        let error = result.unwrap_err();
        assert_eq!(
            error,
            SignatureCheckError::TimedOut {
                timeout_ms: 180_000
            }
        );
        assert_eq!(
            error.to_string(),
            "Checking the update's signature took longer than 180 seconds, so the download was discarded."
        );
    }

    #[test]
    fn fails_closed_on_a_powershell_error_or_any_stderr() {
        let mut missing = FakeRunner::new(SignatureRunOutcome::NotStarted(
            "spawn powershell.exe ENOENT".into(),
        ));
        let error = verify(&mut missing, PUBLISHER, INSTALLER).0.unwrap_err();
        assert!(error.to_string().contains("ENOENT"), "{error}");

        let mut noisy = FakeRunner::finished(true, &valid().to_string(), "boom");
        let error = verify(&mut noisy, PUBLISHER, INSTALLER).0.unwrap_err();
        assert_eq!(
            error.to_string(),
            "Couldn't check the update's signature: boom"
        );

        let mut failed = FakeRunner::finished(false, &valid().to_string(), "  ");
        let error = verify(&mut failed, PUBLISHER, INSTALLER).0.unwrap_err();
        assert!(matches!(error, SignatureCheckError::Tool(_)), "{error}");

        let mut garbled = FakeRunner::printing("not json");
        let error = verify(&mut garbled, PUBLISHER, INSTALLER).0.unwrap_err();
        assert_eq!(
            error.to_string(),
            "Couldn't read the update's signature: not json"
        );

        let mut long = FakeRunner::printing(&"z".repeat(900));
        let error = verify(&mut long, PUBLISHER, INSTALLER).0.unwrap_err();
        assert_eq!(error, SignatureCheckError::Unreadable("z".repeat(200)));
    }

    #[test]
    fn returns_a_reason_not_trust_for_a_wrong_signer() {
        let other = with("Subject", json!("CN=Someone Else, O=Someone Else, C=US"));
        let mut runner = FakeRunner::printing(&other.to_string());
        let (result, log) = verify(&mut runner, PUBLISHER, INSTALLER);
        let reason = result.unwrap().expect("a reason");
        assert!(reason.contains("Someone Else"), "{reason}");
        assert_eq!(
            log[0].message,
            format!("Verifying signature of {INSTALLER}")
        );
        assert_eq!(log[1].level, UpdaterLogLevel::Warn);
        assert_eq!(
            log[1].message,
            format!("Signature check failed after 18.4 s: {reason}")
        );
    }

    #[test]
    fn logs_a_passed_check_with_its_time() {
        let mut runner = FakeRunner::printing(&format!("\r\n{}\r\n", valid()));
        let (result, log) = verify(&mut runner, PUBLISHER, INSTALLER);
        assert_eq!(result, Ok(None));
        assert_eq!(log[1].level, UpdaterLogLevel::Info);
        assert_eq!(log[1].message, "Signature check passed in 18.4 s");
    }

    #[test]
    fn reads_an_answer_that_starts_with_a_byte_order_mark() {
        let mut runner =
            FakeRunner::finished(true, &format!("\u{feff}{}\r\n", valid()), "\u{feff}");
        assert_eq!(verify(&mut runner, PUBLISHER, INSTALLER).0, Ok(None));
    }

    #[test]
    fn reads_an_answer_that_is_not_an_object_as_no_signature() {
        for answer in ["null", "[]", "7", "\"Valid\""] {
            let mut runner = FakeRunner::printing(answer);
            let reason = verify(&mut runner, PUBLISHER, INSTALLER)
                .0
                .unwrap()
                .expect("a reason");
            assert_eq!(
                reason, "signature status undefined is not Valid",
                "{answer}"
            );
        }
    }

    #[test]
    fn refuses_empty_or_control_char_paths_before_running_powershell() {
        for path in ["", "C:\\a\nb\\x.exe", "C:\\a\0b\\x.exe"] {
            assert!(!is_safe_signature_path(path), "{path:?}");
            let mut runner = FakeRunner::printing(&valid().to_string());
            let (result, log) = verify(&mut runner, PUBLISHER, path);
            assert_eq!(result, Err(SignatureCheckError::Path), "{path:?}");
            assert!(runner.calls.is_empty());
            assert!(log.is_empty());
        }
    }

    #[test]
    fn missing_path_field_is_refused_never_skipped() {
        let mut no_path = valid();
        no_path.as_object_mut().unwrap().remove("Path");
        assert_eq!(
            signature_verdict(PUBLISHER, INSTALLER, &no_path).as_deref(),
            Some("PowerShell did not return the checked path")
        );
        assert_eq!(
            signature_verdict(PUBLISHER, INSTALLER, &with("Path", json!(null))).as_deref(),
            Some("PowerShell did not return the checked path")
        );
        assert_eq!(
            signature_verdict(PUBLISHER, INSTALLER, &with("Path", json!("   "))).as_deref(),
            Some("PowerShell did not return the checked path")
        );
    }

    #[test]
    fn pins_organization_and_country_not_cn_alone() {
        let same_cn_wrong_org = with("Subject", json!("CN=Uros Miric, O=Other Org, C=ES"));
        assert!(signature_verdict(PUBLISHER, INSTALLER, &same_cn_wrong_org).is_some());

        let same_cn_wrong_country = with("Subject", json!("CN=Uros Miric, O=Uros Miric, C=US"));
        assert!(signature_verdict(PUBLISHER, INSTALLER, &same_cn_wrong_country).is_some());
    }

    #[test]
    fn product_version_check_blocks_rollback_and_missing_version() {
        // Exact match and 4-part Windows numeric match succeed.
        assert_eq!(
            signature_verdict_with_version(PUBLISHER, INSTALLER, Some("0.21.0"), &valid()),
            None
        );
        assert_eq!(
            signature_verdict_with_version(
                PUBLISHER,
                INSTALLER,
                Some("0.21.0-alpha.1"),
                &with("ProductVersion", json!("0.21.0.0"))
            ),
            None
        );
        // Rollback to an older signed installer is refused.
        let rollback = with("ProductVersion", json!("0.20.0"));
        let reason =
            signature_verdict_with_version(PUBLISHER, INSTALLER, Some("0.21.0"), &rollback)
                .expect("rollback must be refused");
        assert!(
            reason.contains("0.20.0") && reason.contains("0.21.0"),
            "{reason}"
        );

        // Missing ProductVersion is refused.
        let mut missing = valid();
        missing.as_object_mut().unwrap().remove("ProductVersion");
        assert!(
            signature_verdict_with_version(PUBLISHER, INSTALLER, Some("0.21.0"), &missing)
                .is_some()
        );
    }

    // signatureVerdict

    #[test]
    fn trusts_a_valid_installer_signed_by_the_publisher_cn_or_full_dn() {
        assert_eq!(
            signature_verdict(&["Uros Miric"], INSTALLER, &valid()),
            None
        );
        assert_eq!(signature_verdict(PUBLISHER, INSTALLER, &valid()), None);
        assert_eq!(
            signature_verdict(&["Someone", "Uros Miric"], INSTALLER, &valid()),
            None
        );
        assert_eq!(
            signature_verdict(PUBLISHER, INSTALLER, &with("Status", json!("Valid"))),
            None
        );
        assert_eq!(
            signature_verdict(PUBLISHER, INSTALLER, &with("Status", json!(0.0))),
            None
        );
    }

    #[test]
    fn treats_the_path_case_insensitively_like_windows() {
        let upper = with("Path", json!(INSTALLER.to_uppercase()));
        assert_eq!(signature_verdict(PUBLISHER, INSTALLER, &upper), None);
        let forward = with("Path", json!(INSTALLER.replace('\\', "/")));
        assert_eq!(signature_verdict(PUBLISHER, INSTALLER, &forward), None);
        let dotted = with(
            "Path",
            json!(
                "C:\\Users\\tester\\.\\AppData\\Local\\Temp\\..\\@videorcdesktop-updater\\pending\\temp-Videorc-0.21.0-win-x64.exe"
            ),
        );
        assert_eq!(signature_verdict(PUBLISHER, INSTALLER, &dotted), None);
    }

    #[test]
    fn refuses_anything_not_valid() {
        for status in [
            json!(1),
            json!(2),
            json!(3),
            json!(4),
            json!("HashMismatch"),
            json!(null),
        ] {
            let reason = signature_verdict(PUBLISHER, INSTALLER, &with("Status", status.clone()));
            assert!(
                reason.is_some_and(|reason| reason.contains("not Valid")),
                "{status}"
            );
        }
        let mut missing = valid();
        missing.as_object_mut().unwrap().remove("Status");
        assert_eq!(
            signature_verdict(PUBLISHER, INSTALLER, &missing).as_deref(),
            Some("signature status undefined is not Valid")
        );
        for status in [json!("0"), json!(false), json!([0])] {
            assert!(signature_verdict(PUBLISHER, INSTALLER, &with("Status", status)).is_some());
        }
    }

    #[test]
    fn refuses_a_different_file_a_different_signer_or_no_signer() {
        let other_file = with("Path", json!("C:\\other.exe"));
        assert_eq!(
            signature_verdict(PUBLISHER, INSTALLER, &other_file).as_deref(),
            Some("PowerShell checked C:\\other.exe, not the downloaded installer")
        );
        let wrong_country = signature_verdict(&["CN=Uros Miric, C=US"], INSTALLER, &valid());
        assert!(wrong_country.is_some_and(|reason| reason.starts_with("publisherNames")));
        let part_of_a_name = signature_verdict(&["Uros"], INSTALLER, &valid());
        assert!(part_of_a_name.is_some_and(|reason| reason.starts_with("publisherNames")));
        let unsigned = json!({ "Status": 0, "Path": INSTALLER });
        assert_eq!(
            signature_verdict(&["Uros Miric"], INSTALLER, &unsigned).as_deref(),
            Some("publisherNames: Uros Miric, signer: none")
        );
        assert!(signature_verdict(&[], INSTALLER, &valid()).is_some());
        assert_eq!(
            signature_verdict(&["A", "B"], INSTALLER, &with("Subject", json!("CN=C"))).as_deref(),
            Some("publisherNames: A | B, signer: CN=C")
        );
    }

    #[test]
    fn splits_on_commas_outside_quotes_and_keeps_non_ascii_values() {
        let name = parse_distinguished_name("CN=\"Miric, Uros\", O=Uros Miric, S=Málaga");
        assert_eq!(name.get("CN").map(String::as_str), Some("Miric, Uros"));
        assert_eq!(name.get("O").map(String::as_str), Some("Uros Miric"));
        assert_eq!(name.get("S").map(String::as_str), Some("Málaga"));
        let quoted = with("Subject", json!("CN=\"Miric, Uros\", C=ES"));
        assert_eq!(
            signature_verdict(&["Miric, Uros"], INSTALLER, &quoted),
            None
        );
    }

    #[test]
    fn is_empty_for_a_bare_name() {
        assert!(parse_distinguished_name("Uros Miric").is_empty());
        assert!(parse_distinguished_name("").is_empty());
        assert!(parse_distinguished_name("=value, ,").is_empty());
        let twice = parse_distinguished_name("OU=first, OU=second, X=a=b");
        assert_eq!(twice.get("OU").map(String::as_str), Some("second"));
        assert_eq!(twice.get("X").map(String::as_str), Some("a=b"));
    }

    #[test]
    fn normalizes_a_windows_path_as_node_does() {
        for (path, normal) in [
            ("C:\\a\\..\\b\\.\\c.exe", "C:\\b\\c.exe"),
            ("C:/Users/x//y.exe", "C:\\Users\\x\\y.exe"),
            ("C:\\Users\\x\\", "C:\\Users\\x\\"),
            (
                "\\\\server\\share\\a\\..\\b.exe",
                "\\\\server\\share\\b.exe",
            ),
            ("C:a\\..\\..\\b", "C:..\\b"),
            ("\\\\?\\C:\\x\\..\\y.exe", "\\\\?\\C:\\y.exe"),
            ("C:\\", "C:\\"),
            ("C:", "C:."),
            ("..\\a\\.\\b", "..\\a\\b"),
            ("\\a\\..\\..\\b", "\\b"),
            ("C:\\a\\b\\..\\..\\..\\c", "C:\\c"),
            ("//server/share/x", "\\\\server\\share\\x"),
            ("\\\\server\\share", "\\\\server\\share\\"),
            ("\\\\server", "\\server"),
            ("", "."),
            (".", "."),
            ("a\\\\b\\", "a\\b\\"),
            ("C:\\x\\.", "C:\\x"),
            ("\\\\.\\pipe\\x", "\\\\.\\pipe\\x"),
            ("/", "\\"),
            (INSTALLER, INSTALLER),
        ] {
            assert_eq!(normalize_windows_path(path), normal, "{path:?}");
        }
    }
}
