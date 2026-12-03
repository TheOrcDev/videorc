//! LaunchServices smoke ownership, as Electron main publishes it
//! (`publishLaunchServicesSmokeOwnership` in `apps/desktop/src/main/index.ts`).
//!
//! A smoke that launches the packaged app through LaunchServices (`open -n -W
//! -a Videorc.app`, `scripts/lib/app-launcher.mjs`) cannot learn the new
//! instance's PID from `open`. It names a file and a token instead
//! (`VIDEORC_SMOKE_APP_OWNERSHIP_PATH`, `VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN`),
//! and the app writes `{schemaVersion, appPid, executablePath, bundlePath,
//! token}` there before anything else, so every cleanup path can stop this
//! exact process without a broad scan. Without it the launcher refuses to
//! claim the cleanup ("LaunchServices app ownership was not published") and
//! the app is left running.
//!
//! The file is created exclusively (a stale or substituted path fails the app
//! closed, as Electron's `wx`) and readable by its owner only (`0600`; the
//! launcher refuses anything wider).
//!
//! macOS and unix only: LaunchServices and `.app` bundles are macOS's, and the
//! launcher asks for ownership only on Darwin. On Windows a request fails the
//! launch closed with that sentence; no `.app` path is ever parsed there.

use std::path::{Path, PathBuf};

/// The smoke names the file with this variable...
pub const PATH_VAR: &str = "VIDEORC_SMOKE_APP_OWNERSHIP_PATH";
/// ...and authenticates it with this one (at least 32 characters).
pub const TOKEN_VAR: &str = "VIDEORC_SMOKE_APP_OWNERSHIP_TOKEN";

/// Publishes this process's ownership when the smoke asked for it. `Ok(None)`
/// when neither variable is set (every normal launch); an error when the
/// request is malformed, the file can't be created or the platform has no
/// LaunchServices, which the app treats as fatal (Electron's main throws at
/// load).
pub fn publish(
    env: impl Fn(&str) -> Option<String>,
    app_pid: u32,
    executable: &Path,
) -> Result<Option<PathBuf>, String> {
    let read = |name: &str| {
        env(name)
            .map(|value| value.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let (path, token) = (read(PATH_VAR), read(TOKEN_VAR));
    if path.is_none() && token.is_none() {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        unix::publish(path, token, app_pid, executable)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, token, app_pid, executable);
        Err(format!(
            "LaunchServices smoke ownership ({PATH_VAR}) is macOS only; this platform never publishes it."
        ))
    }
}

#[cfg(unix)]
mod unix {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};

    use serde_json::json;

    use super::{PATH_VAR, TOKEN_VAR};

    pub(super) fn publish(
        path: Option<String>,
        token: Option<String>,
        app_pid: u32,
        executable: &Path,
    ) -> Result<Option<PathBuf>, String> {
        let path = path
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| format!("{PATH_VAR} must be an absolute path."))?;
        let token = token
            .filter(|token| token.chars().count() >= 32)
            .ok_or_else(|| format!("{TOKEN_VAR} must contain at least 32 characters."))?;
        let executable_path = std::path::absolute(executable)
            .map_err(|error| format!("The app's executable path is unreadable: {error}"))?;
        let bundle_path = bundle_path(&executable_path)
            .ok_or("LaunchServices smoke ownership requires an executable inside a .app bundle.")?;
        let payload = json!({
            "schemaVersion": 1,
            "appPid": app_pid,
            "executablePath": executable_path.to_string_lossy(),
            "bundlePath": bundle_path.to_string_lossy(),
            "token": token,
        });

        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| {
                format!(
                    "The LaunchServices smoke ownership file {} could not be created: {error}",
                    path.display()
                )
            })?;
        file.write_all(payload.to_string().as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| {
                format!(
                    "The LaunchServices smoke ownership file {} could not be written: {error}",
                    path.display()
                )
            })?;
        Ok(Some(path))
    }

    /// `launchServicesAppBundlePath`: the path up to the `.app` whose
    /// `Contents/` holds the executable (matched without case, as Electron's).
    /// ASCII-only lowering keeps every byte where it was, so the index found
    /// in the lowered copy slices the original; `to_lowercase` changes the
    /// length of some non-ASCII letters ('İ' is 2 bytes, its lowercase 3) and
    /// would cut in the wrong place or panic on a char boundary.
    pub(super) fn bundle_path(executable: &Path) -> Option<PathBuf> {
        let text = executable.to_str()?;
        let index = text.to_ascii_lowercase().find(".app/contents/")?;
        Some(PathBuf::from(&text[..index + ".app".len()]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef-x";

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn a_normal_launch_publishes_nothing() {
        let exe = Path::new("/Applications/Videorc.app/Contents/MacOS/Videorc");
        assert_eq!(publish(env(&[]), 42, exe), Ok(None));
        assert_eq!(
            publish(env(&[(PATH_VAR, "  "), (TOKEN_VAR, "")]), 42, exe),
            Ok(None)
        );
    }

    #[cfg(not(unix))]
    #[test]
    fn a_request_off_unix_fails_closed_without_parsing_a_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("o.json");
        let error = publish(
            env(&[(PATH_VAR, file.to_str().unwrap()), (TOKEN_VAR, TOKEN)]),
            1,
            Path::new(r"C:\Videorc\Videorc.exe"),
        )
        .unwrap_err();
        assert!(error.contains("macOS only"), "{error}");
        assert!(!file.exists());
    }

    #[cfg(unix)]
    mod unix_only {
        use std::os::unix::fs::PermissionsExt;

        use serde_json::json;

        use super::super::unix::bundle_path;
        use super::*;

        #[test]
        fn the_smoke_gets_the_exact_process_and_its_bundle() {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("launch-services-1.app-ownership.json");
            let exe = Path::new("/x/Videorc.app/Contents/MacOS/Videorc");
            let published = publish(
                env(&[(PATH_VAR, file.to_str().unwrap()), (TOKEN_VAR, TOKEN)]),
                4242,
                exe,
            )
            .unwrap();
            assert_eq!(published.as_deref(), Some(file.as_path()));
            let payload: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(
                payload,
                json!({
                    "schemaVersion": 1,
                    "appPid": 4242,
                    "executablePath": "/x/Videorc.app/Contents/MacOS/Videorc",
                    "bundlePath": "/x/Videorc.app",
                    "token": TOKEN,
                })
            );
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "readable by its owner only: {mode:o}");
            // A path that already exists (stale or substituted) fails closed.
            let again = publish(
                env(&[(PATH_VAR, file.to_str().unwrap()), (TOKEN_VAR, TOKEN)]),
                4243,
                exe,
            );
            assert!(again.unwrap_err().contains("could not be created"));
        }

        #[test]
        fn a_malformed_request_fails_closed() {
            let exe = Path::new("/x/Videorc.app/Contents/MacOS/Videorc");
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("o.json");
            let file = file.to_str().unwrap();
            assert!(
                publish(env(&[(TOKEN_VAR, TOKEN)]), 1, exe)
                    .unwrap_err()
                    .contains(PATH_VAR)
            );
            assert!(
                publish(
                    env(&[(PATH_VAR, "relative/o.json"), (TOKEN_VAR, TOKEN)]),
                    1,
                    exe
                )
                .unwrap_err()
                .contains(PATH_VAR)
            );
            assert!(
                publish(env(&[(PATH_VAR, file)]), 1, exe)
                    .unwrap_err()
                    .contains(TOKEN_VAR)
            );
            assert!(
                publish(env(&[(PATH_VAR, file), (TOKEN_VAR, "short")]), 1, exe)
                    .unwrap_err()
                    .contains(TOKEN_VAR)
            );
            assert!(
                publish(
                    env(&[(PATH_VAR, file), (TOKEN_VAR, TOKEN)]),
                    1,
                    Path::new("/x/target/release/Videorc")
                )
                .unwrap_err()
                .contains(".app bundle")
            );
            assert!(!Path::new(file).exists());
        }

        #[test]
        fn the_bundle_is_found_without_case() {
            assert_eq!(
                bundle_path(Path::new("/A/Videorc.APP/contents/MacOS/Videorc")).as_deref(),
                Some(Path::new("/A/Videorc.APP"))
            );
            assert_eq!(bundle_path(Path::new("/A/Videorc/MacOS/Videorc")), None);
        }

        #[test]
        fn a_non_ascii_folder_keeps_the_bundle_whole() {
            // 'İ' lowers to 3 bytes from 2: a full lowercase would shift the index.
            assert_eq!(
                bundle_path(Path::new(
                    "/Users/İlkay/Ünïcode/Videorc.app/Contents/MacOS/Videorc"
                ))
                .as_deref(),
                Some(Path::new("/Users/İlkay/Ünïcode/Videorc.app"))
            );
        }
    }
}
