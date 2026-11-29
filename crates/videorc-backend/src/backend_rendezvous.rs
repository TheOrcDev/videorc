//! S4.M1: how a relaunched app finds a backend that outlived its app
//! (`crate::supervisor_watch`). The backend writes its bootstrap (the same
//! `BackendBootstrap` its `READY` line carries: port, the renderer and admin
//! tokens, pid) to the file the app named in [`PATH_ENV`] (the GPUI app's
//! data folder, beside the database). With no [`PATH_ENV`] (Electron, whose
//! main process outlives a window crash, and a bare `cargo run`) nothing is
//! written: no app would read it, and a token file nobody reads is only
//! exposure. A new app reads it, checks the pid is the backend its ledger
//! recorded and still carries the recorded identity, connects with the admin
//! token, and adopts the backend when a session runs
//! (`backend.supervisor.adopt`); otherwise it reaps it as before.
//!
//! The file holds the admin credential, so:
//! - it is only ever whole: written to a fresh temporary file in the same
//!   folder, flushed, then renamed over the old one (a rename replaces a
//!   symlink at the target, never follows it);
//! - the temporary file is created exclusively (`O_CREAT|O_EXCL` and
//!   `O_NOFOLLOW`: a planted file or symlink fails the write, never
//!   redirects it), owner-only from its first byte: mode 0600 on Unix, and on
//!   Windows a protected DACL granting only the owner and SYSTEM (no
//!   inherited entries from the folder);
//! - it is removed when the backend shuts down, rewritten when an app adopts
//!   the backend (so a second crash is survivable too), and never logged;
//! - a file a killed backend left behind (or one from before a reboot) names
//!   a pid that is dead or now carries another identity: the app ignores and
//!   deletes it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::backend_authority::BackendBootstrap;

/// Where the app wants the rendezvous (an absolute file path).
pub(crate) const PATH_ENV: &str = "VIDEORC_BACKEND_RENDEZVOUS_PATH";
/// Bumped when the file's shape changes; a reader ignores other versions.
pub(crate) const VERSION: u32 = 1;

/// What the file holds (the app reads it with its own type).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Rendezvous<'a> {
    version: u32,
    bootstrap: &'a BackendBootstrap,
    /// The app that supervises the backend now (`None`: the one that
    /// spawned it).
    #[serde(skip_serializing_if = "Option::is_none")]
    supervisor_pid: Option<u32>,
    /// Milliseconds since the epoch.
    written_at: i64,
}

/// The bootstrap last written, for the rewrite on adopt. Every write, the
/// rewrite and the withdraw hold this lock throughout, so a rewrite racing
/// the shutdown can never put the file back after it was withdrawn.
static WRITTEN: Mutex<Option<(PathBuf, BackendBootstrap)>> = Mutex::new(None);

fn written() -> std::sync::MutexGuard<'static, Option<(PathBuf, BackendBootstrap)>> {
    WRITTEN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The path [`PATH_ENV`] names, when it is an absolute path. Pure.
pub(crate) fn path_from(value: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    path.is_absolute().then_some(path)
}

pub(crate) fn path_from_env() -> Option<PathBuf> {
    path_from(std::env::var_os(PATH_ENV).as_deref())
}

/// After READY: writes the rendezvous and remembers it for [`rewrite_adopted`].
pub(crate) fn publish(path: &Path, bootstrap: &BackendBootstrap) -> Result<()> {
    publish_with(path, bootstrap, sync_folder)
}

fn publish_with(
    path: &Path,
    bootstrap: &BackendBootstrap,
    sync: fn(&Path) -> std::io::Result<()>,
) -> Result<()> {
    let mut held = written();
    write_with(path, bootstrap, None, sync)?;
    *held = Some((path.to_path_buf(), bootstrap.clone()));
    Ok(())
}

/// After an adopt: the same backend, now supervised by `supervisor_pid`.
pub(crate) fn rewrite_adopted(supervisor_pid: u32) {
    let held = written();
    // Withdrawn already (the backend is shutting down): nothing to rewrite.
    if let Some((path, bootstrap)) = held.as_ref()
        && let Err(error) = write(path, bootstrap, Some(supervisor_pid))
    {
        tracing::warn!("[supervisor] the rendezvous was not rewritten: {error:#}");
    }
}

/// [`withdraw`] on a throwaway thread, for the hard abort: the abort must
/// never wait on the lock (a rewrite stuck on a hung filesystem holds it),
/// so the file goes if it can before the abort, and the abort runs anyway.
pub(crate) fn withdraw_in_background() -> std::thread::JoinHandle<()> {
    std::thread::spawn(withdraw)
}

/// The backend is shutting down: no app should find it any more.
pub(crate) fn withdraw() {
    let mut held = written();
    if let Some((path, _)) = held.take() {
        remove(&path);
    }
}

/// Writes the rendezvous whole and owner-only (see the module docs).
pub(crate) fn write(
    path: &Path,
    bootstrap: &BackendBootstrap,
    supervisor_pid: Option<u32>,
) -> Result<()> {
    write_with(path, bootstrap, supervisor_pid, sync_folder)
}

/// The folder's entry on disk, so the rename survives a power cut.
fn sync_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        std::fs::File::open(folder)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_with(
    path: &Path,
    bootstrap: &BackendBootstrap,
    supervisor_pid: Option<u32>,
    sync: fn(&Path) -> std::io::Result<()>,
) -> Result<()> {
    let body = serde_json::to_vec(&Rendezvous {
        version: VERSION,
        bootstrap,
        supervisor_pid,
        written_at: chrono::Utc::now().timestamp_millis(),
    })?;
    let name = path
        .file_name()
        .context("The rendezvous path has no file name")?
        .to_string_lossy();
    let temporary = path.with_file_name(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let written = (|| -> Result<()> {
        use std::io::Write;
        let mut file = create_owner_only(&temporary)
            .with_context(|| format!("Could not create {}", temporary.display()))?;
        file.write_all(&body)?;
        file.sync_all()?;
        drop(file);
        replace(&temporary, path)
            .with_context(|| format!("Could not move the rendezvous to {}", path.display()))?;
        // The file is in place from here on: a failed folder sync only costs
        // durability across a power cut, and must not hide the path from the
        // withdraw (which would leave the token file behind).
        if let Err(error) = sync(path) {
            tracing::warn!("[supervisor] the rendezvous folder was not synced: {error}");
        }
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

pub(crate) fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// A new file, exclusively created (never an existing file or a symlink),
/// readable and writable by its owner only from creation.
#[cfg(unix)]
fn create_owner_only(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

#[cfg(unix)]
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
fn create_owner_only(path: &Path) -> std::io::Result<std::fs::File> {
    windows_acl::create_owner_only(path)
}

#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    windows_acl::replace(from, to)
}

#[cfg(windows)]
mod windows_acl {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;

    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_MODE, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::{PCWSTR, w};

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// Created with a protected DACL (no inherited entries) giving full
    /// control to the file's owner (`OW`, the creating user) and SYSTEM
    /// only: Windows' 0600. `CREATE_NEW` fails on any existing file or link.
    pub(super) fn create_owner_only(path: &Path) -> std::io::Result<std::fs::File> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a constant SDDL string; the descriptor is freed below.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;;FA;;;OW)(A;;FA;;;SY)"),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(std::io::Error::other)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let name = wide(path);
        // SAFETY: a NUL-terminated path and the descriptor above.
        let created = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_MODE(0),
                Some(&attributes),
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        };
        // SAFETY: allocated by the conversion above.
        let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
        let handle = created.map_err(std::io::Error::other)?;
        // SAFETY: a handle this function just opened and now hands over.
        Ok(unsafe { std::fs::File::from_raw_handle(handle.0) })
    }

    pub(super) fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
        let (from, to) = (wide(from), wide(to));
        // SAFETY: two NUL-terminated paths. A same-folder move keeps the
        // file's own descriptor.
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(std::io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that use the process-wide `WRITTEN` run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("videorc-rendezvous-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bootstrap() -> BackendBootstrap {
        BackendBootstrap {
            host: "127.0.0.1".to_string(),
            port: 47123,
            token: "renderer-token".to_string(),
            admin_token: "admin-token".to_string(),
            pid: 4242,
            start: Some(7),
            parent_pid: Some(1),
            managed_asset_roots: crate::backend_authority::ManagedAssetRoots {
                screens: String::new(),
                banners: String::new(),
                sounds: String::new(),
            },
        }
    }

    fn read(path: &Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// Only the rendezvous itself is left in the folder (no temporary file).
    fn only_the_file(dir: &Path) {
        let names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["backend-rendezvous.json".to_string()]);
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn only_an_absolute_path_the_app_named_is_used() {
        use std::ffi::OsStr;
        assert_eq!(path_from(None), None);
        assert_eq!(path_from(Some(OsStr::new(""))), None);
        assert_eq!(path_from(Some(OsStr::new("backend-rendezvous.json"))), None);
        let absolute = std::env::temp_dir().join("backend-rendezvous.json");
        assert_eq!(path_from(Some(absolute.as_os_str())), Some(absolute));
    }

    #[test]
    fn it_round_trips_whole_and_owner_only() {
        let dir = scratch();
        let path = dir.join("backend-rendezvous.json");
        write(&path, &bootstrap(), None).unwrap();
        let read = read(&path);
        assert_eq!(read["version"], VERSION);
        assert_eq!(read["bootstrap"]["port"], 47123);
        assert_eq!(read["bootstrap"]["adminToken"], "admin-token");
        assert_eq!(read["bootstrap"]["pid"], 4242);
        assert!(read.get("supervisorPid").is_none());
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600, "the admin token is readable by others");
        only_the_file(&dir);
        remove(&path);
        assert!(!path.exists());
    }

    #[test]
    fn a_wider_old_file_is_replaced_not_reused() {
        let dir = scratch();
        let path = dir.join("backend-rendezvous.json");
        std::fs::write(&path, b"old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        write(&path, &bootstrap(), None).unwrap();
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        assert_eq!(read(&path)["bootstrap"]["port"], 47123);
        only_the_file(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_symlink_is_replaced_never_followed() {
        let dir = scratch();
        let path = dir.join("backend-rendezvous.json");
        let target = scratch().join("elsewhere.json");
        std::fs::write(&target, b"theirs").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        write(&path, &bootstrap(), None).unwrap();
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"theirs",
            "written through the link"
        );
        assert!(
            !std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(mode(&path), 0o600);
        only_the_file(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_temporary_file_is_never_opened_through_a_link() {
        let dir = scratch();
        let link = dir.join("planted.tmp");
        let target = dir.join("elsewhere.json");
        std::fs::write(&target, b"theirs").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(
            create_owner_only(&link).is_err(),
            "O_EXCL|O_NOFOLLOW refuses a link"
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"theirs");
    }

    #[test]
    fn publish_rewrite_and_withdraw() {
        let _serial = serial();
        let dir = scratch();
        let path = dir.join("backend-rendezvous.json");
        publish(&path, &bootstrap()).unwrap();
        assert!(read(&path).get("supervisorPid").is_none());
        // An app adopted the backend: the same credentials, the new supervisor.
        rewrite_adopted(777);
        let read = read(&path);
        assert_eq!(read["supervisorPid"], 777);
        assert_eq!(read["bootstrap"]["adminToken"], "admin-token");
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        only_the_file(&dir);
        withdraw();
        assert!(!path.exists(), "a shutting-down backend is never found");
        // A rewrite after the withdraw (an adopt racing the shutdown) never
        // puts the file back.
        rewrite_adopted(778);
        assert!(
            !path.exists(),
            "a rewrite after the withdraw recreated the file"
        );
    }

    #[test]
    fn the_abort_path_never_waits_on_a_held_lock() {
        let _serial = serial();
        let dir = scratch();
        let path = dir.join("backend-rendezvous.json");
        publish(&path, &bootstrap()).unwrap();
        // A rewrite stuck on a hung filesystem holds the lock.
        let stuck = written();
        let started = std::time::Instant::now();
        let withdrawing = withdraw_in_background();
        assert!(
            started.elapsed() < std::time::Duration::from_millis(100),
            "the abort path waited on the lock"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !withdrawing.is_finished(),
            "the withdraw ran under a held lock"
        );
        drop(stuck);
        withdrawing.join().unwrap();
        assert!(
            !path.exists(),
            "the withdraw never removed the file once free"
        );
    }

    #[test]
    fn a_failed_folder_sync_still_records_the_path_for_the_withdraw() {
        let _serial = serial();
        let dir = scratch();
        let path = dir.join("backend-rendezvous.json");
        publish_with(&path, &bootstrap(), |_| {
            Err(std::io::Error::other("no sync"))
        })
        .unwrap();
        assert!(path.exists(), "the renamed file is in place");
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        withdraw();
        assert!(
            !path.exists(),
            "a failed sync hid the path from the withdraw"
        );
    }
}
