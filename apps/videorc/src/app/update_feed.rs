//! The GPUI app's update feed (plan 260 S5.2, WC-4.2 / WC-4.3): the requests,
//! the macOS and Windows installs, and which driver each build runs.
//!
//! - **macOS:** an installed build (or a rehearsal pointed at a feed on this
//!   computer, `VIDEORC_UPDATE_FEED_URL`) reads the GPUI app's own feed
//!   (`second_feed`, P5-D6). It checks at launch and every thirty minutes
//!   (`VIDEORC_DISABLE_AUTO_UPDATE=1` leaves only Check for updates),
//!   downloads what it finds, checks the bytes against the feed, unpacks
//!   the zip and checks the app in it: signed by Videorc's team for
//!   Videorc's bundle id, at the promised version. Only then is it ready.
//!   At quit, or at Restart & install (under the backend's interruption
//!   lease), the app starts itself as the helper
//!   (`macos_apply::APPLY_UPDATE_FLAG`), which waits for the app to be gone,
//!   checks the new app once more and swaps it in; a failed swap leaves the
//!   old app where it was. The helper's outcome is read at the next launch,
//!   which says so when the update was not installed (`take_failed_update`).
//! - **Windows:** an installed build (or a debug rehearsal pointed at a
//!   loopback feed, `VIDEORC_UPDATE_FEED_URL`) reads `latest.yml` from the
//!   GPUI feed with mirror fallback. An explicit Electron pilot pin prevents
//!   automatic and manual checks. Downloads use the full installer, saved
//!   under our own fixed ASCII filename. The updater checks its byte size
//!   and SHA-512, locks the file open deny-write (`FILE_SHARE_READ`), and
//!   verifies its Windows Authenticode signature against the build-time
//!   `VIDEORC_WINDOWS_PUBLISHER_NAME` (failing closed when unset in a release
//!   build) and `ProductVersion` via `%SystemRoot%\...\powershell.exe` with
//!   the path passed in `$env:VIDEORC_SIG_PATH`. Untrusted or failed downloads
//!   are deleted immediately. At quit, or at Restart & install (under the
//!   backend's interruption lease), the verified file's SHA-512 is re-checked
//!   before spawning the NSIS installer detached with `/S /UPDATED` (plus
//!   `/LAUNCH` on Restart & install).
//! - **Linux:** the changelog notice; nothing is downloaded.
//!
//! A copy that can't be replaced where it is (run from a disk image, or from
//! a folder this account can't change) checks nothing and says it doesn't
//! update itself; the reason goes to the log.

#[cfg(target_os = "macos")]
pub use mac::{apply_at_quit, quit_requests, run_helper_if_asked, take_failed_update};
#[cfg(target_os = "windows")]
pub use win::{apply_at_quit, capture_startup_env, quit_requests};

use std::path::Path;
use std::sync::{Arc, Mutex};

use tokio::runtime::Handle;
use tokio::sync::watch;
use videorc_app_core::BackendState;
use videorc_app_core::log::Logger;
use videorc_app_core::supervisor::SupervisorRestart;
use videorc_app_core::updater::feed::SharedLog;
use videorc_app_core::updater::rules::log::{UpdaterLog, UpdaterLogLevel};
use videorc_app_core::updater::{NoFeed, UpdateStatus, Updater};

/// The updater's own log, its lines also in the app log.
fn updater_log(logger: &Logger) -> SharedLog {
    let mut log = UpdaterLog::new();
    let sink = logger.clone();
    log.set_sink(Box::new(
        move |level: UpdaterLogLevel, line: &str| -> std::io::Result<()> {
            let line = format!("[updater] {line}");
            match level {
                UpdaterLogLevel::Info => sink.info(line),
                UpdaterLogLevel::Warn => sink.warn(line),
                UpdaterLogLevel::Error => sink.error(line),
            }
            Ok(())
        },
    ));
    Arc::new(Mutex::new(log))
}

/// A build that doesn't update itself, and says so at once.
fn no_feed() -> Arc<Updater> {
    Updater::new(
        NoFeed::default(),
        UpdateStatus::Unsupported { reason: None },
    )
}

/// The app's updater: this build's driver, and its silent checks.
/// `packaged` is an installed release build (`smoke::shell::packaged`).
#[cfg(target_os = "macos")]
pub fn start(
    runtime: &Handle,
    user_data_dir: &Path,
    restart: SupervisorRestart,
    _backend: watch::Receiver<BackendState>,
    packaged: bool,
    logger: &Logger,
) -> Arc<Updater> {
    mac::start(
        runtime,
        user_data_dir,
        restart,
        packaged,
        updater_log(logger),
    )
}

/// The app's updater: Windows NSIS feed + Authenticode verification + quit install.
#[cfg(target_os = "windows")]
pub fn start(
    runtime: &Handle,
    user_data_dir: &Path,
    restart: SupervisorRestart,
    backend: watch::Receiver<BackendState>,
    packaged: bool,
    logger: &Logger,
) -> Arc<Updater> {
    win::start(
        runtime,
        user_data_dir,
        restart,
        backend,
        packaged,
        updater_log(logger),
    )
}

/// The app's updater: the changelog notice.
#[cfg(target_os = "linux")]
pub fn start(
    runtime: &Handle,
    _user_data_dir: &Path,
    _restart: SupervisorRestart,
    _backend: watch::Receiver<BackendState>,
    packaged: bool,
    logger: &Logger,
) -> Arc<Updater> {
    linux::start(runtime, packaged, updater_log(logger))
}

/// Fallback for unsupported targets.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn start(
    _runtime: &Handle,
    _user_data_dir: &Path,
    _restart: SupervisorRestart,
    _backend: watch::Receiver<BackendState>,
    _packaged: bool,
    logger: &Logger,
) -> Arc<Updater> {
    updater_log(logger)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .info("this build doesn't update itself on this platform");
    no_feed()
}

/// The version this build is released as: the running app's own
/// `CFBundleShortVersionString` (the packaging sets it).
#[cfg(target_os = "macos")]
pub fn running_version() -> String {
    use videorc_app_core::updater::rules::macos_install::{bundle_of_executable, bundle_version};
    std::env::current_exe()
        .ok()
        .and_then(|exe| bundle_of_executable(&exe))
        .and_then(|bundle| bundle_version(&bundle))
        .unwrap_or_else(|| crate::APP_VERSION.to_string())
}

/// The version this build is released as: `<resources>/version.txt` written by
/// `scripts/package-gpui-windows.mjs`, falling back to [`crate::APP_VERSION`].
#[cfg(target_os = "windows")]
pub fn running_version() -> String {
    installed_version().unwrap_or_else(|| crate::APP_VERSION.to_string())
}

/// `version.txt`'s version; `None` for a build that no installer put here.
#[cfg(target_os = "windows")]
pub fn installed_version() -> Option<String> {
    use videorc_app_core::updater::rules::windows_install::read_packaged_version;
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            videorc_app_core::bundled::packaged_resources_dir(&exe, |name| std::env::var(name).ok())
        })
        .and_then(|resources| read_packaged_version(&resources))
}

/// The version this build is released as (apps/desktop/package.json's,
/// compiled in: [`crate::APP_VERSION`]).
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn running_version() -> String {
    crate::APP_VERSION.to_string()
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod http {
    use std::fs::{self, File};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use tokio::runtime::Handle;
    use videorc_app_core::updater::rules::feed::{FeedFile, file_url};
    use videorc_app_core::updater::rules::flow::{FeedSource, Transport};
    use videorc_app_core::updater::rules::mirror::UpdateFailure;
    use videorc_app_core::updater::rules::second_feed::FeedBases;
    use videorc_protocol::web_hosts::is_unreachable;

    /// The feed file is small; anything bigger is not it.
    const FEED_MAX_BYTES: usize = 256 * 1024;
    const FEED_TIMEOUT: Duration = Duration::from_secs(30);
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
    /// A download that sends nothing for this long has stalled.
    const STALL_TIMEOUT: Duration = Duration::from_secs(60);

    /// Where a release's file is saved: its own name, in the download
    /// folder. `None` for a name that is a path or hidden.
    pub fn download_path(folder: &Path, file: &FeedFile) -> Option<PathBuf> {
        let name = Path::new(&file.url).file_name()?.to_str()?;
        if name.starts_with('.') || name.contains('\\') {
            return None;
        }
        Some(folder.join(name))
    }

    /// A request that failed: the web host asked could not be reached, or
    /// anything else on the road (its storage, a certificate).
    fn request_failure(asked: &str, error: &reqwest::Error) -> UpdateFailure {
        let host = |url: &reqwest::Url| {
            (
                url.host_str().map(str::to_string),
                url.port_or_known_default(),
            )
        };
        let same_host = reqwest::Url::parse(asked)
            .ok()
            .zip(error.url())
            .is_some_and(|(asked, failed)| host(&asked) == host(failed));
        if same_host && is_unreachable(error.is_connect(), error.is_timeout(), error) {
            UpdateFailure::Unreachable
        } else {
            UpdateFailure::Transport
        }
    }

    /// Returns the HTTPS target URL to follow WITHOUT `Authorization` when a
    /// pilot request receives an HTTP redirect, or `None` for non-redirects or
    /// non-HTTPS locations.
    fn pilot_redirect_target(status: u16, location: Option<&str>) -> Option<&str> {
        if !(300..400).contains(&status) {
            return None;
        }
        location.filter(|target| target.starts_with("https://"))
    }

    /// The requests, over the app's runtime from the check's own thread.
    pub struct HttpTransport {
        runtime: Handle,
        client: reqwest::Client,
        /// Pilot requests never auto-follow redirects with the bearer; if the
        /// proxy redirects to an HTTPS presigned storage URL, we follow that
        /// redirect explicitly via `client` WITHOUT the `Authorization` header.
        pilot_client: reqwest::Client,
        bases: FeedBases,
        downloads: PathBuf,
        /// When set (Windows), every downloaded package is written to this
        /// fixed filename we control rather than trusting the feed URL's name.
        fixed_download_name: Option<&'static str>,
        /// How long a download may send nothing, before or after its headers.
        stall_timeout: Duration,
    }

    impl HttpTransport {
        pub fn new(
            runtime: Handle,
            bases: FeedBases,
            downloads: PathBuf,
            fixed_download_name: Option<&'static str>,
        ) -> Option<Self> {
            let user_agent = format!("Videorc/{}", super::running_version());
            let client = reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                // videorc.com redirects to a presigned storage address; only
                // https is followed.
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() < 5 && attempt.url().scheme() == "https" {
                        attempt.follow()
                    } else {
                        attempt.stop()
                    }
                }))
                .user_agent(&user_agent)
                .build()
                .ok()?;
            let pilot_client = reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(&user_agent)
                .build()
                .ok()?;
            Some(Self {
                runtime,
                client,
                pilot_client,
                bases,
                downloads,
                fixed_download_name,
                stall_timeout: STALL_TIMEOUT,
            })
        }

        fn endpoint<'a>(
            &'a self,
            source: FeedSource<'a>,
        ) -> (&'a reqwest::Client, String, Option<&'a str>) {
            match source {
                FeedSource::Public(route) => {
                    (&self.client, self.bases.base(route).to_string(), None)
                }
                FeedSource::Pilot(config) => {
                    let base = if config.url.ends_with('/') {
                        config.url.to_string()
                    } else {
                        format!("{}/", config.url)
                    };
                    (
                        &self.pilot_client,
                        base,
                        Some(config.authorization.as_str()),
                    )
                }
            }
        }

        /// Sends a GET request. For pilot requests, if the proxy answers with a
        /// redirect to an HTTPS storage URL (e.g. R2 presigned URL), follows it
        /// with `self.client` and WITHOUT the `Authorization` bearer.
        async fn send_get(
            client: &reqwest::Client,
            public_client: &reqwest::Client,
            url: &str,
            authorization: Option<&str>,
            timeout: Option<Duration>,
        ) -> Result<reqwest::Response, UpdateFailure> {
            let mut request = client.get(url);
            if let Some(duration) = timeout {
                request = request.timeout(duration);
            }
            if let Some(header) = authorization {
                request = request.header(reqwest::header::AUTHORIZATION, header);
            }
            let response = request
                .send()
                .await
                .map_err(|error| request_failure(url, &error))?;
            if authorization.is_some() && response.status().is_redirection() {
                let raw_location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok());
                let location = pilot_redirect_target(response.status().as_u16(), raw_location)
                    .ok_or(UpdateFailure::Status(response.status().as_u16()))?;
                let mut follow = public_client.get(location);
                if let Some(duration) = timeout {
                    follow = follow.timeout(duration);
                }
                return follow.send().await.map_err(|_| UpdateFailure::Transport);
            }
            Ok(response)
        }

        /// Saves the file at `url` to `path`, saying the percent done.
        fn save(
            &self,
            client: &reqwest::Client,
            url: &str,
            authorization: Option<&str>,
            path: &Path,
            size: u64,
            progress: &mut dyn FnMut(f64),
        ) -> Result<(), UpdateFailure> {
            // A server that accepts the connection and never answers has stalled
            // too: bounded like the body, with the timeout built inside the runtime
            // (see below).
            let mut response = self
                .runtime
                .block_on(async {
                    tokio::time::timeout(
                        self.stall_timeout,
                        Self::send_get(client, &self.client, url, authorization, None),
                    )
                    .await
                })
                .map_err(|_| UpdateFailure::Transport)??;
            let status = response.status();
            if !status.is_success() {
                return Err(UpdateFailure::Status(status.as_u16()));
            }
            let mut out = File::create(path).map_err(|_| UpdateFailure::Disk)?;
            let mut done: u64 = 0;
            loop {
                // The timeout is built inside the runtime: `tokio::time::timeout`
                // as the argument of `block_on` is made before the runtime is
                // entered and panics on this thread ("no reactor running").
                let next = self
                    .runtime
                    .block_on(async {
                        tokio::time::timeout(self.stall_timeout, response.chunk()).await
                    })
                    .map_err(|_| UpdateFailure::Transport)?
                    .map_err(|_| UpdateFailure::Transport)?;
                let Some(chunk) = next else {
                    break;
                };
                done += chunk.len() as u64;
                // More than the feed promised is not the release.
                if done > size {
                    return Err(UpdateFailure::Integrity);
                }
                out.write_all(&chunk).map_err(|_| UpdateFailure::Disk)?;
                progress(done as f64 * 100.0 / size.max(1) as f64);
            }
            out.flush().map_err(|_| UpdateFailure::Disk)
        }
    }

    impl Transport for HttpTransport {
        type Download = File;

        fn fetch_feed(
            &mut self,
            source: FeedSource<'_>,
            feed_file: &str,
        ) -> Result<String, UpdateFailure> {
            let (client, base, authorization) = self.endpoint(source);
            let url = format!("{base}{feed_file}");
            let client = client.clone();
            let public_client = self.client.clone();
            let authorization = authorization.map(str::to_string);
            self.runtime.block_on(async move {
                let mut response = Self::send_get(
                    &client,
                    &public_client,
                    &url,
                    authorization.as_deref(),
                    Some(FEED_TIMEOUT),
                )
                .await?;
                let status = response.status();
                if status.as_u16() == 404 {
                    return Err(UpdateFailure::MissingFeed);
                }
                if !status.is_success() {
                    return Err(UpdateFailure::Status(status.as_u16()));
                }
                let mut bytes = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|_| UpdateFailure::Transport)?
                {
                    if bytes.len() + chunk.len() > FEED_MAX_BYTES {
                        return Err(UpdateFailure::Feed);
                    }
                    bytes.extend_from_slice(&chunk);
                }
                String::from_utf8(bytes).map_err(|_| UpdateFailure::Feed)
            })
        }

        fn download(
            &mut self,
            source: FeedSource<'_>,
            file: &FeedFile,
            progress: &mut dyn FnMut(f64),
        ) -> Result<File, UpdateFailure> {
            let (client, base, authorization) = self.endpoint(source);
            let url = file_url(&base, file);
            let path = match self.fixed_download_name {
                Some(name) => self.downloads.join(name),
                None => download_path(&self.downloads, file).ok_or(UpdateFailure::Feed)?,
            };
            fs::create_dir_all(&self.downloads).map_err(|_| UpdateFailure::Disk)?;
            if let Err(failure) = self.save(client, &url, authorization, &path, file.size, progress)
            {
                let _ = fs::remove_file(&path);
                return Err(failure);
            }
            File::open(&path).map_err(|_| UpdateFailure::Disk)
        }

        /// Bytes that are not the published ones are not kept.
        fn discard(&mut self, file: &FeedFile) {
            let path = match self.fixed_download_name {
                Some(name) => Some(self.downloads.join(name)),
                None => download_path(&self.downloads, file),
            };
            if let Some(path) = path {
                let _ = fs::remove_file(path);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn file(url: &str) -> FeedFile {
            FeedFile {
                url: url.to_string(),
                sha512: String::new(),
                size: 0,
            }
        }

        #[test]
        fn a_download_keeps_only_its_own_name() {
            let folder = Path::new("/tmp/videorc-update-download");
            assert_eq!(
                download_path(folder, &file("Videorc-0.41.0-mac-arm64.zip")),
                Some(folder.join("Videorc-0.41.0-mac-arm64.zip"))
            );
            assert_eq!(
                download_path(folder, &file("Videorc-0.41.0-win-x64.exe")),
                Some(folder.join("Videorc-0.41.0-win-x64.exe"))
            );
            assert_eq!(
                download_path(folder, &file("../../Videorc.zip")),
                Some(folder.join("Videorc.zip"))
            );
            assert_eq!(download_path(folder, &file(".hidden.zip")), None);
            assert_eq!(download_path(folder, &file("..")), None);
            assert_eq!(download_path(folder, &file("")), None);
        }

        /// The check runs on the updater's own thread, which is not a runtime
        /// thread: the download's stall timeout must be built inside the runtime
        /// (`block_on(async { timeout(..).await })`). Built as the argument of
        /// `block_on`, `tokio::time::timeout` panicked ("there is no reactor
        /// running") on every download: the updater thread died, the zip stayed
        /// at zero bytes and the status stayed "Downloading" (found by
        /// `pnpm smoke:gpui-updater`, 2026-11-28).
        #[test]
        fn a_download_is_saved_from_the_updaters_own_thread() {
            use std::io::{Read, Write};
            use std::net::TcpListener;

            let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
            let port = listener.local_addr().expect("its address").port();
            let body = vec![7u8; 2164];
            let served = body.clone();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("the download's request");
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    served.len()
                )
                .expect("the headers");
                stream.write_all(&served).expect("the body");
            });

            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("a runtime");
            let folder = std::env::temp_dir().join(format!(
                "videorc-update-download-test-{}-{port}",
                std::process::id()
            ));
            std::fs::create_dir_all(&folder).expect("a download folder");
            let bases = FeedBases::local(&format!("http://127.0.0.1:{port}/")).expect("loopback");
            let transport =
                HttpTransport::new(runtime.handle().clone(), bases, folder.clone(), None)
                    .expect("the update client");
            let path = folder.join("Videorc-9.9.9-mac-arm64.zip");
            let mut percents = Vec::new();

            // This test thread is not a runtime thread either, as the updater's.
            transport
                .save(
                    &transport.client,
                    &format!("http://127.0.0.1:{port}/Videorc-9.9.9-mac-arm64.zip"),
                    None,
                    &path,
                    body.len() as u64,
                    &mut |percent| percents.push(percent),
                )
                .expect("the download is saved");

            assert_eq!(std::fs::read(&path).expect("the saved file"), body);
            assert_eq!(percents.last().copied(), Some(100.0));
            server.join().expect("the server");
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// A server that takes the request and never answers: the download gives
        /// up (a transport failure) instead of hanging the updater's thread for
        /// good, and does not panic on a non-runtime thread.
        #[test]
        fn a_server_that_never_answers_is_a_stall_not_a_hang() {
            use std::io::Read;
            use std::net::TcpListener;
            use std::sync::mpsc;

            let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
            let port = listener.local_addr().expect("its address").port();
            let (release, held) = mpsc::channel::<()>();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("the download's request");
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request);
                // Say nothing until the test is done.
                let _ = held.recv();
            });

            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("a runtime");
            let folder = std::env::temp_dir().join(format!(
                "videorc-update-stall-test-{}-{port}",
                std::process::id()
            ));
            std::fs::create_dir_all(&folder).expect("a download folder");
            let bases = FeedBases::local(&format!("http://127.0.0.1:{port}/")).expect("loopback");
            let mut transport =
                HttpTransport::new(runtime.handle().clone(), bases, folder.clone(), None)
                    .expect("the update client");
            transport.stall_timeout = Duration::from_millis(300);
            let path = folder.join("Videorc-9.9.9-mac-arm64.zip");
            let url = format!("http://127.0.0.1:{port}/Videorc-9.9.9-mac-arm64.zip");

            // On a thread of its own, as the updater's, with a way to say it hung.
            let (done, finished) = mpsc::channel();
            let saver = std::thread::spawn(move || {
                let outcome = transport.save(&transport.client, &url, None, &path, 10, &mut |_| {});
                let _ = done.send(outcome.is_err());
            });
            let gave_up = finished
                .recv_timeout(Duration::from_secs(10))
                .expect("the download must give up, not hang");
            assert!(gave_up, "a stalled download is a failure");
            saver.join().expect("the updater's thread must not panic");
            let _ = release.send(());
            server.join().expect("the server");
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// A download whose bytes were refused is removed, and only that file.
        #[test]
        fn a_refused_download_is_removed_and_nothing_else() {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            let folder = std::env::temp_dir().join(format!(
                "videorc-update-discard-test-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&folder).expect("a download folder");
            let bases = FeedBases::local("http://127.0.0.1:1/").expect("loopback");
            let mut transport =
                HttpTransport::new(runtime.handle().clone(), bases, folder.clone(), None)
                    .expect("the update client");
            let refused = file("Videorc-9.9.9-mac-arm64.zip");
            std::fs::write(folder.join("Videorc-9.9.9-mac-arm64.zip"), b"refused").expect("a zip");
            std::fs::write(folder.join("Other.zip"), b"another").expect("another file");

            transport.discard(&refused);
            assert!(!folder.join("Videorc-9.9.9-mac-arm64.zip").exists());
            assert!(folder.join("Other.zip").exists());
            // A name that climbs out of the folder keeps only its own name (as the
            // download does), so a file outside the folder is never reached.
            let outside_name = format!("videorc-update-discard-outside-{}", std::process::id());
            let outside = std::env::temp_dir().join(&outside_name);
            std::fs::write(&outside, b"not ours").expect("a file outside");
            transport.discard(&file(&format!("../{outside_name}")));
            assert!(outside.exists());
            let _ = std::fs::remove_file(&outside);
            let _ = std::fs::remove_dir_all(&folder);

            // A Windows install writes under one fixed name: that file is the one dropped.
            let folder = std::env::temp_dir().join(format!(
                "videorc-update-discard-fixed-test-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&folder).expect("a download folder");
            let bases = FeedBases::local("http://127.0.0.1:1/").expect("loopback");
            let mut fixed = HttpTransport::new(
                runtime.handle().clone(),
                bases,
                folder.clone(),
                Some("Videorc-update.exe"),
            )
            .expect("the update client");
            std::fs::write(folder.join("Videorc-update.exe"), b"refused").expect("the installer");
            fixed.discard(&file("Videorc-9.9.9-win-x64.exe"));
            assert!(!folder.join("Videorc-update.exe").exists());
            let _ = std::fs::remove_dir_all(&folder);
        }

        #[test]
        fn a_host_nobody_answers_on_is_unreachable() {
            let runtime = tokio::runtime::Runtime::new().expect("a runtime");
            let port = {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
                listener.local_addr().expect("its address").port()
            };
            let bases = FeedBases::local(&format!("http://127.0.0.1:{port}/")).expect("loopback");
            let mut transport =
                HttpTransport::new(runtime.handle().clone(), bases, std::env::temp_dir(), None)
                    .expect("the update client");
            assert_eq!(
                transport.fetch_feed(
                    FeedSource::Public(
                        videorc_app_core::updater::rules::mirror::FeedRoute::Primary
                    ),
                    "latest.yml"
                ),
                Err(UpdateFailure::Unreachable)
            );
        }

        #[test]
        fn pilot_redirects_only_follow_https_locations_without_bearer() {
            assert_eq!(
                pilot_redirect_target(302, Some("https://r2.example.com/presigned.exe")),
                Some("https://r2.example.com/presigned.exe")
            );
            assert_eq!(
                pilot_redirect_target(302, Some("http://insecure.example.com/x.exe")),
                None
            );
            assert_eq!(pilot_redirect_target(302, Some("/relative.exe")), None);
            assert_eq!(pilot_redirect_target(302, None), None);
            assert_eq!(
                pilot_redirect_target(200, Some("https://r2.example.com/presigned.exe")),
                None
            );
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::runtime::Handle;
    use videorc_app_core::updater::feed::{
        Fetch, FetchFailure, LinuxNotice, SharedLog, background_checks, own_thread,
    };
    use videorc_app_core::updater::rules::launch::{
        LaunchFacts, LaunchPlan, UpdaterHost, launch_plan,
    };
    use videorc_app_core::updater::rules::linux_notice::{
        LINUX_UPDATE_NOTICE_TIMEOUT_MS, LINUX_UPDATE_NOTICE_URL_ENV, linux_update_notice_source,
    };
    use videorc_app_core::updater::rules::windows_pilot::DISABLE_AUTO_UPDATE_ENV;
    use videorc_app_core::updater::{UpdateStatus, Updater};
    use videorc_protocol::web_hosts::{UPDATE_ORIGINS, is_unreachable};

    /// The changelog's answer is small; anything bigger is not it.
    const CHANGELOG_MAX_BYTES: usize = 1024 * 1024;

    pub fn start(runtime: &Handle, packaged: bool, log: SharedLog) -> Arc<Updater> {
        let override_url = std::env::var(LINUX_UPDATE_NOTICE_URL_ENV).ok();
        let source = linux_update_notice_source(override_url.as_deref(), packaged);
        let facts = LaunchFacts {
            host: UpdaterHost::Linux,
            packaged,
            background_disabled: std::env::var(DISABLE_AUTO_UPDATE_ENV).as_deref() == Ok("1"),
            pilot_config_refused: false,
            linux_notice_source: source.is_some(),
        };
        let plan = launch_plan(&facts);
        let Some(source) = source else {
            return super::no_feed();
        };
        let initial = match plan {
            LaunchPlan::Unsupported { reason } => UpdateStatus::Unsupported { reason },
            _ => UpdateStatus::Idle,
        };
        let driver = LinuxNotice::new(
            source,
            super::running_version(),
            fetch(runtime.clone()),
            log,
            own_thread(),
        );
        let updater = Updater::new(driver, initial);
        if plan == LaunchPlan::Background {
            runtime.spawn(background_checks(Arc::downgrade(&updater)));
        }
        updater
    }

    /// The check's GET on the app's runtime, from the check's own thread. A
    /// first host that cannot be reached is asked on the second (W105).
    fn fetch(runtime: Handle) -> Fetch {
        Arc::new(move |url: &str| {
            let second = url
                .strip_prefix(UPDATE_ORIGINS[0])
                .filter(|rest| rest.starts_with('/'))
                .map(|rest| format!("{}{rest}", UPDATE_ORIGINS[1]));
            runtime.block_on(async {
                match (get(url).await, second) {
                    (Err(FetchFailure::Unreachable), Some(second)) => get(&second).await,
                    (answer, _) => answer,
                }
            })
        })
    }

    async fn get(url: &str) -> Result<String, FetchFailure> {
        let other = |_| FetchFailure::Other;
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_millis(LINUX_UPDATE_NOTICE_TIMEOUT_MS))
            // The changelog answers itself: a redirect is not our site.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(other)?;
        let mut response = client.get(url).send().await.map_err(|error| {
            if is_unreachable(error.is_connect(), error.is_timeout(), &error) {
                FetchFailure::Unreachable
            } else {
                FetchFailure::Other
            }
        })?;
        if !response.status().is_success() {
            return Err(FetchFailure::Other);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(other)? {
            if bytes.len() + chunk.len() > CHANGELOG_MAX_BYTES {
                return Err(FetchFailure::Other);
            }
            bytes.extend_from_slice(&chunk);
        }
        String::from_utf8(bytes).map_err(|_| FetchFailure::Other)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_host_nobody_answers_on_is_unreachable() {
            let runtime = tokio::runtime::Runtime::new().expect("a runtime");
            let port = {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
                listener.local_addr().expect("its address").port()
            };
            assert_eq!(
                fetch(runtime.handle().clone())(&format!("http://127.0.0.1:{port}/api/changelog")),
                Err(FetchFailure::Unreachable)
            );
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::OsString;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};

    use tokio::runtime::Handle;
    use tokio::sync::watch;
    use videorc_app_core::desktop::permission_restart::{BackendRestarter, SupervisorRestarter};
    use videorc_app_core::interruption::{
        InterruptionAction, LoopbackHttp, run_interrupting_action,
    };
    use videorc_app_core::supervisor::SupervisorRestart;
    use videorc_app_core::updater::feed::{
        FeedDriver, Installer, SharedLog, background_checks, own_thread,
    };
    use videorc_app_core::updater::rules::feed::{MACOS_FEED_FILE, UpdateInfo, Version};
    use videorc_app_core::updater::rules::flow::UpdatePlatform;
    use videorc_app_core::updater::rules::kept::{
        FailedUpdate, MAC_RECORD_FILE, failed_mac_update,
    };
    use videorc_app_core::updater::rules::launch::{
        LaunchFacts, LaunchPlan, UpdaterHost, launch_plan,
    };
    use videorc_app_core::updater::rules::macos_apply::{ApplyPlan, MacSystem, apply_update};
    use videorc_app_core::updater::rules::macos_install::{
        PrepareFailure, bundle_of_executable, bundle_version, install_location_refusal,
        prepare_update, staging_root,
    };
    use videorc_app_core::updater::rules::mirror::UpdateFailure;
    use videorc_app_core::updater::rules::second_feed::{UPDATE_FEED_URL_ENV, feed_bases};
    use videorc_app_core::updater::rules::signature::{SigningIdentity, verify_videorc_bundle};
    use videorc_app_core::updater::rules::windows_pilot::DISABLE_AUTO_UPDATE_ENV;
    use videorc_app_core::updater::{UpdateStatus, Updater};

    use super::http::{HttpTransport, download_path};

    /// Videorc's Developer ID team, as the release lanes sign with it.
    const TEAM_ID: &str = "C2PA37RB58";
    /// Where the helper writes what became of the install, for the next
    /// launch's log.
    const HELPER_LOG_ENV: &str = "VIDEORC_UPDATE_HELPER_LOG";
    /// Electron's reason for the lease.
    const INSTALL_REASON: &str = "Installing a downloaded Videorc update.";

    fn identity() -> SigningIdentity {
        SigningIdentity {
            team_id: TEAM_ID.to_string(),
            bundle_id: crate::APP_ID.to_string(),
        }
    }

    /// The updater's folders inside the data directory: the download, and
    /// the staging folder it is unpacked in (`staging_root`, which only the
    /// updater empties).
    struct Folders {
        downloads: PathBuf,
        staging: PathBuf,
        helper_log: PathBuf,
    }

    impl Folders {
        fn of(user_data_dir: &Path) -> Self {
            let root = user_data_dir.join("updater");
            Self {
                downloads: root.join("download"),
                staging: staging_root(&root),
                helper_log: root.join("last-install.log"),
            }
        }
    }

    /// An update unpacked, checked and waiting for the quit.
    struct Ready {
        bundle: PathBuf,
        version: String,
    }

    /// What the macOS install keeps between the check, Restart & install
    /// and the quit.
    struct MacUpdates {
        installed: PathBuf,
        folders: Folders,
        ready: Mutex<Option<Ready>>,
        /// Restart & install was admitted: the app opens again afterwards.
        relaunch: AtomicBool,
        /// The data folder when it isn't the default one: the relaunch
        /// opens on it, never on the owner's real data.
        profile: Option<PathBuf>,
        quit: watch::Sender<bool>,
    }

    static UPDATES: OnceLock<Arc<MacUpdates>> = OnceLock::new();

    /// The platform's half of the flow.
    struct MacInstaller {
        updates: Arc<MacUpdates>,
        runtime: Handle,
        restarter: Arc<SupervisorRestarter>,
        log: SharedLog,
    }

    impl MacInstaller {
        fn warn(&self, line: &str) {
            self.log
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .warn(line);
        }
    }

    impl Installer for MacInstaller {
        fn admit(&self, info: &UpdateInfo) -> Result<(), UpdateFailure> {
            let version = info.version.to_string();
            let Some(zip) = download_path(&self.updates.folders.downloads, info.package()) else {
                return Err(UpdateFailure::Feed);
            };
            let identity = identity();
            let mut verify = |bundle: &Path| verify_videorc_bundle(bundle, &identity);
            let prepared =
                prepare_update(&zip, &self.updates.folders.staging, &version, &mut verify);
            // The zip is unpacked or refused; either way it is not kept.
            let _ = fs::remove_file(&zip);
            match prepared {
                Ok(bundle) => {
                    *self
                        .updates
                        .ready
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(Ready { bundle, version });
                    Ok(())
                }
                Err(failure) => {
                    self.warn(&format!("update {version} refused: {failure}"));
                    Err(match failure {
                        PrepareFailure::Staging(_) => UpdateFailure::Disk,
                        PrepareFailure::Unpack(_) => UpdateFailure::Other,
                        PrepareFailure::Signature(_) | PrepareFailure::Version { .. } => {
                            UpdateFailure::Signature
                        }
                    })
                }
            }
        }

        /// Restart & install: the backend's lease first (nothing may start
        /// in between), then the quit; the helper starts at the quit.
        fn install(&self, info: &UpdateInfo) {
            let waiting = self
                .updates
                .ready
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|ready| ready.version.clone());
            if waiting.as_deref() != Some(info.version.to_string().as_str()) {
                self.warn("Restart to install found no unpacked update for that version");
                return;
            }
            let updates = self.updates.clone();
            let restarter = self.restarter.clone();
            let log = self.log.clone();
            self.runtime.spawn(async move {
                let admitted = if restarter.backend_connected() {
                    match restarter
                        .acquire(
                            InterruptionAction::UpdateInstall,
                            INSTALL_REASON.to_string(),
                        )
                        .await
                    {
                        Ok(lease) => run_interrupting_action(lease, async {
                            updates.relaunch.store(true, Ordering::SeqCst);
                            Ok(())
                        })
                        .await
                        .unwrap_or(false),
                        Err(error) => {
                            log.lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .warn(&format!("the install's lease failed: {error}"));
                            false
                        }
                    }
                } else {
                    log.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .warn("the install's lease could not be checked: backend disconnected");
                    false
                };
                if admitted {
                    let _ = updates.quit.send_replace(true);
                } else {
                    log.lock().unwrap_or_else(PoisonError::into_inner).warn(
                        "the backend didn't admit the install: a recording or stream started",
                    );
                }
            });
        }
    }

    pub fn start(
        runtime: &Handle,
        user_data_dir: &Path,
        restart: SupervisorRestart,
        packaged: bool,
        log: SharedLog,
    ) -> Arc<Updater> {
        let say = |line: &str| {
            log.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .info(line);
        };
        let folders = Folders::of(user_data_dir);
        read_last_install(&folders.helper_log, &say);

        let (bases, ignored) = feed_bases(std::env::var(UPDATE_FEED_URL_ENV).ok().as_deref());
        if ignored {
            say("VIDEORC_UPDATE_FEED_URL is not a feed on this computer; ignored");
        }
        if !packaged && !bases.is_local() {
            return super::no_feed();
        }
        let Some(installed) = std::env::current_exe()
            .ok()
            .and_then(|exe| bundle_of_executable(&exe))
        else {
            say("this copy is not an app bundle, so it doesn't update itself");
            return super::no_feed();
        };
        if let Some(refusal) = install_location_refusal(&installed) {
            say(&format!(
                "this copy can't be replaced where it is: {refusal}"
            ));
            return super::no_feed();
        }
        let current = match Version::parse(&super::running_version()) {
            Ok(version) => version,
            Err(_) => {
                say("this build doesn't say its version, so it doesn't update itself");
                return super::no_feed();
            }
        };
        let Some(transport) =
            HttpTransport::new(runtime.clone(), bases, folders.downloads.clone(), None)
        else {
            say("the update client couldn't start");
            return super::no_feed();
        };
        let facts = LaunchFacts {
            host: UpdaterHost::MacOs,
            packaged: true,
            background_disabled: std::env::var(DISABLE_AUTO_UPDATE_ENV).as_deref() == Ok("1"),
            pilot_config_refused: false,
            linux_notice_source: false,
        };
        let plan = launch_plan(&facts);

        let (quit, _) = watch::channel(false);
        let profile = relaunch_profile(
            user_data_dir,
            &videorc_app_core::paths::default_user_data_dir(),
        );
        let updates = Arc::new(MacUpdates {
            installed,
            folders,
            ready: Mutex::new(None),
            relaunch: AtomicBool::new(false),
            profile,
            quit,
        });
        let _ = UPDATES.set(updates.clone());
        let installer = MacInstaller {
            updates,
            runtime: runtime.clone(),
            restarter: Arc::new(SupervisorRestarter {
                restart,
                transport: Arc::new(LoopbackHttp),
            }),
            log: log.clone(),
        };
        let driver = FeedDriver::new(
            transport,
            current,
            UpdatePlatform::MacOs,
            MACOS_FEED_FILE,
            Arc::new(installer),
            log,
            own_thread(),
        );
        let updater = Updater::new(driver, UpdateStatus::Idle);
        if plan == LaunchPlan::Background {
            runtime.spawn(background_checks(Arc::downgrade(&updater)));
        }
        updater
    }

    /// Restart & install was admitted: the window quits the normal way.
    pub fn quit_requests() -> Option<watch::Receiver<bool>> {
        UPDATES.get().map(|updates| updates.quit.subscribe())
    }

    /// At the quit, after the backend stopped: a ready update is handed to
    /// the helper, which installs it once this process is gone (Electron's
    /// `autoInstallOnAppQuit`), and opens the app again after Restart &
    /// install. Once only. `backend_stopped` is whether the backend
    /// confirmed its stop: when it didn't, nothing is swapped under it, and
    /// the update is offered again on the next launch.
    pub fn apply_at_quit(backend_stopped: bool) {
        let Some(updates) = UPDATES.get() else {
            return;
        };
        let Some(ready) = updates
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        if !backend_stopped {
            eprintln!(
                "[videorc-app] [updater] not installing {}: the backend didn't confirm its stop",
                ready.version
            );
            return;
        }
        let plan = ApplyPlan {
            app_pid: std::process::id(),
            installed: updates.installed.clone(),
            staged: ready.bundle,
            version: ready.version,
            relaunch: updates.relaunch.load(Ordering::SeqCst),
            profile: updates.profile.clone(),
        };
        let helper = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("[videorc-app] [updater] the update helper can't start: {error}");
                return;
            }
        };
        match Command::new(&helper)
            .args(plan.to_arguments())
            .env(HELPER_LOG_ENV, &updates.folders.helper_log)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => eprintln!(
                "[videorc-app] [updater] installing {} after the quit (helper pid {})",
                plan.version,
                child.id()
            ),
            Err(error) => {
                eprintln!("[videorc-app] [updater] the update helper can't start: {error}")
            }
        }
    }

    /// A launch as the update helper: does the install and answers its exit
    /// code; `None` for the app's own launches.
    pub fn run_helper_if_asked() -> Option<i32> {
        let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
        let plan = match ApplyPlan::from_arguments(arguments) {
            Ok(None) => return None,
            Ok(Some(plan)) => plan,
            Err(error) => {
                helper_note(&format!("the update helper did nothing: {error}"));
                return Some(2);
            }
        };
        // Beside the helper's log, where the next launch looks.
        let reason_file = std::env::var_os(HELPER_LOG_ENV).map(|log| reason_file(Path::new(&log)));
        let mut system = MacSystem::new(identity(), reason_file);
        let outcome = apply_update(&plan, &mut system);
        match &outcome.failure {
            None => helper_note(&format!(
                "update {} installed{}",
                plan.version,
                if outcome.opened { " and opened" } else { "" }
            )),
            Some(failure) => {
                helper_note(&format!("update {} not installed: {failure}", plan.version))
            }
        }
        Some(if outcome.failure.is_none() { 0 } else { 1 })
    }

    fn helper_note(line: &str) {
        eprintln!("[videorc-update-helper] {line}");
        let Some(path) = std::env::var_os(HELPER_LOG_ENV) else {
            return;
        };
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{line}");
        }
    }

    fn reason_file(helper_log: &Path) -> PathBuf {
        helper_log.with_file_name(MAC_RECORD_FILE)
    }

    /// Why the last update did not install, as the helper left it, once: the
    /// file goes as it is read. Only an installed app reads it, never a
    /// development run on the same data folder.
    pub fn take_failed_update(user_data_dir: &Path) -> Option<FailedUpdate> {
        let bundle = bundle_of_executable(&std::env::current_exe().ok()?)?;
        let path = reason_file(&Folders::of(user_data_dir).helper_log);
        // Nearly every launch ends here: reading the version starts a program.
        if !path.exists() {
            return None;
        }
        take_reason(&path, &bundle_version(&bundle)?)
    }

    fn take_reason(path: &Path, current: &str) -> Option<FailedUpdate> {
        let record = fs::read_to_string(path).ok()?;
        let _ = fs::remove_file(path);
        failed_mac_update(&record, current)
    }

    /// The data folder the relaunch after an install opens on: `None` for
    /// the default one, else the folder as a whole path. The helper takes
    /// only whole paths, and it runs from another folder, so a relative
    /// `--profile work` is made whole here, against this app's own folder.
    fn relaunch_profile(user_data_dir: &Path, default: &Path) -> Option<PathBuf> {
        let whole = std::path::absolute(user_data_dir).unwrap_or_else(|_| user_data_dir.into());
        let default = std::path::absolute(default).unwrap_or_else(|_| default.into());
        (whole != default).then_some(whole)
    }

    /// The last helper's lines go to the updater's log once.
    fn read_last_install(path: &Path, say: &dyn Fn(&str)) {
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            say(&format!("last install: {line}"));
        }
        let _ = fs::remove_file(path);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_relaunch_opens_on_a_whole_path_and_never_names_the_default_folder() {
            let default = Path::new("/Users/me/Library/Application Support/Videorc");
            assert_eq!(relaunch_profile(default, default), None);
            assert_eq!(
                relaunch_profile(Path::new("/tmp/work"), default),
                Some(PathBuf::from("/tmp/work"))
            );
            let relative = relaunch_profile(Path::new("work"), default).unwrap();
            assert!(relative.is_absolute(), "{}", relative.display());
            assert_eq!(relative, std::env::current_dir().unwrap().join("work"));
        }

        #[test]
        fn the_updaters_folders_live_in_the_data_directory() {
            let folders = Folders::of(Path::new("/tmp/profile"));
            assert_eq!(
                folders.downloads,
                Path::new("/tmp/profile/updater/download")
            );
            assert_eq!(
                folders.staging,
                Path::new("/tmp/profile/updater/videorc-update")
            );
            assert!(!folders.downloads.starts_with(&folders.staging));
            assert_eq!(
                reason_file(&folders.helper_log),
                Path::new("/tmp/profile/updater/last-install-failed.json")
            );
        }

        #[test]
        fn the_reason_an_update_did_not_install_is_said_once() {
            use videorc_app_core::updater::rules::kept::{KeptBecause, mac_record};
            let folder =
                std::env::temp_dir().join(format!("videorc-kept-reason-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join(MAC_RECORD_FILE);
            fs::write(
                &path,
                mac_record("0.41.0", KeptBecause::NotReplaced).unwrap(),
            )
            .unwrap();
            let failed = take_reason(&path, "0.40.4").unwrap();
            assert_eq!(
                (failed.version.as_str(), failed.current.as_str()),
                ("0.41.0", "0.40.4")
            );
            assert_eq!(take_reason(&path, "0.40.4"), None, "only once");
            // A broken file goes too, and says nothing.
            fs::write(&path, "{").unwrap();
            assert_eq!(take_reason(&path, "0.40.4"), None);
            assert!(!path.exists());
            fs::remove_dir_all(&folder).unwrap();
        }
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::fs::{self, File, OpenOptions};
    use std::io::{Seek, SeekFrom};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    use std::time::Instant;

    use tokio::runtime::Handle;
    use tokio::sync::watch;
    use videorc_app_core::BackendState;
    use videorc_app_core::desktop::permission_restart::{BackendRestarter, SupervisorRestarter};
    use videorc_app_core::interruption::{
        InterruptionAction, LoopbackHttp, run_interrupting_action,
    };
    use videorc_app_core::supervisor::SupervisorRestart;
    use videorc_app_core::updater::feed::{
        FeedDriver, Installer, SharedLog, background_checks, own_thread,
    };
    use videorc_app_core::updater::rules::feed::{
        FeedFile, UpdateInfo, Version, WINDOWS_FEED_FILE, verify_download,
    };
    use videorc_app_core::updater::rules::flow::UpdatePlatform;
    use videorc_app_core::updater::rules::launch::LaunchPlan;
    use videorc_app_core::updater::rules::mirror::UpdateFailure;
    use videorc_app_core::updater::rules::second_feed::FeedBases;
    use videorc_app_core::updater::rules::windows_install::{
        PENDING_INSTALLER_FILENAME, QuitInstall, admit_windows_installer,
        effective_publisher_names, launch_windows_installer, quit_install,
    };
    use videorc_app_core::updater::rules::windows_pilot::{
        PilotConfigError, UpdaterEnvironment, consume_windows_updater_startup_config,
    };
    use videorc_app_core::updater::rules::windows_signature::{
        PowerShellRunner, WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
    };
    use videorc_app_core::updater::windows::FeedConfig;
    use videorc_app_core::updater::{NoFeed, UpdateStatus, Updater};

    use super::http::HttpTransport;

    /// Electron's reason for the lease.
    const INSTALL_REASON: &str = "Installing a downloaded Videorc update.";
    /// Win32 `FILE_SHARE_READ`: blocks other processes from opening the verified
    /// installer for write or delete while still letting PowerShell and
    /// `CreateProcess` read/execute it.
    const FILE_SHARE_READ: u32 = 0x0000_0001;

    struct ProcessEnv;

    impl UpdaterEnvironment for ProcessEnv {
        fn get(&self, name: &str) -> Option<String> {
            std::env::var(name).ok()
        }

        fn remove(&mut self, name: &str) {
            // SAFETY: called during single-threaded startup in `main()` before
            // Tokio or GPUI spawns threads, removing the pilot bearer before
            // any child process can inherit it.
            unsafe {
                std::env::remove_var(name);
            }
        }
    }

    static STARTUP_CONFIG: OnceLock<Result<FeedConfig, PilotConfigError>> = OnceLock::new();

    /// Consumes and strips `VIDEORC_WINDOWS_PILOT_UPDATE_TOKEN` from the
    /// process environment at startup, before the backend or helpers spawn.
    pub fn capture_startup_env() {
        let _ = STARTUP_CONFIG.get_or_init(|| {
            consume_windows_updater_startup_config(&mut ProcessEnv, true).map(FeedConfig::from)
        });
    }

    /// Opens `path` read-only with `FILE_SHARE_READ` (deny write & delete) so no
    /// process can swap or tamper with the installer after verification.
    fn open_deny_write(path: &Path) -> std::io::Result<File> {
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
    }

    /// Trusted Windows Authenticode publisher compiled in from the same
    /// `VIDEORC_WINDOWS_PUBLISHER_NAME` build env var Electron's Windows
    /// signing uses. When unset in a release build, updates fail closed.
    const COMPILED_WINDOWS_PUBLISHER: Option<&str> = option_env!("VIDEORC_WINDOWS_PUBLISHER_NAME");

    /// Loopback feed and publisher overrides exist ONLY in debug builds;
    /// release builds compile them out completely.
    #[cfg(debug_assertions)]
    fn windows_feed_and_publishers(
        say: &dyn Fn(&str),
        warn: &dyn Fn(&str),
    ) -> (FeedBases, Vec<String>) {
        use videorc_app_core::updater::rules::second_feed::{UPDATE_FEED_URL_ENV, feed_bases};
        use videorc_app_core::updater::rules::windows_install::UPDATE_LOCAL_PUBLISHER_ENV;

        let (bases, ignored) = feed_bases(std::env::var(UPDATE_FEED_URL_ENV).ok().as_deref());
        if ignored {
            say("VIDEORC_UPDATE_FEED_URL is not a feed on this computer; ignored");
        }
        let local_override = std::env::var(UPDATE_LOCAL_PUBLISHER_ENV).ok();
        if !bases.is_local()
            && local_override
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty())
        {
            warn("VIDEORC_UPDATE_LOCAL_PUBLISHER_NAME is ignored for non-local feeds");
        }
        let publishers = effective_publisher_names(
            COMPILED_WINDOWS_PUBLISHER,
            bases.is_local(),
            local_override.as_deref(),
        );
        (bases, publishers)
    }

    #[cfg(not(debug_assertions))]
    fn windows_feed_and_publishers(
        _say: &dyn Fn(&str),
        _warn: &dyn Fn(&str),
    ) -> (FeedBases, Vec<String>) {
        (
            FeedBases::gpui(),
            effective_publisher_names(COMPILED_WINDOWS_PUBLISHER, false, None),
        )
    }

    struct Ready {
        installer: PathBuf,
        version: String,
        package: FeedFile,
        /// Deny-write handle held from before verification until spawn at quit.
        lock_file: File,
    }

    struct WinUpdates {
        downloads: PathBuf,
        publisher_names: Vec<String>,
        ready: Mutex<Option<Ready>>,
        /// Restart & install was admitted: NSIS relaunches Videorc afterwards.
        relaunch: AtomicBool,
        quit: watch::Sender<bool>,
    }

    static UPDATES: OnceLock<Arc<WinUpdates>> = OnceLock::new();

    struct WinInstaller {
        updates: Arc<WinUpdates>,
        runtime: Handle,
        restarter: Arc<SupervisorRestarter>,
        log: SharedLog,
    }

    impl WinInstaller {
        fn warn(&self, line: &str) {
            self.log
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .warn(line);
        }
    }

    impl Installer for WinInstaller {
        fn admit(&self, info: &UpdateInfo) -> Result<(), UpdateFailure> {
            let version = info.version.to_string();
            let installer = self.updates.downloads.join(PENDING_INSTALLER_FILENAME);
            // Drop any earlier deny-write handle before locking the new download.
            let _ = self
                .updates
                .ready
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            // Lock the downloaded file deny-write BEFORE verifying SHA-512 and
            // Authenticode so it cannot be modified or replaced afterwards.
            let mut lock_file = open_deny_write(&installer).map_err(|_| UpdateFailure::Disk)?;
            match verify_download(&mut lock_file, info.package()) {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    drop(lock_file);
                    let _ = fs::remove_file(&installer);
                    return Err(UpdateFailure::Integrity);
                }
                Err(_) => {
                    drop(lock_file);
                    let _ = fs::remove_file(&installer);
                    return Err(UpdateFailure::Disk);
                }
            }

            let publisher_refs: Vec<&str> = self
                .updates
                .publisher_names
                .iter()
                .map(String::as_str)
                .collect();
            let origin = Instant::now();
            let mut now_ms = || origin.elapsed().as_millis() as u64;
            let mut runner = PowerShellRunner;
            let result = {
                let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
                admit_windows_installer(
                    &installer,
                    &self.updates.downloads,
                    &publisher_refs,
                    &version,
                    &mut runner,
                    WINDOWS_SIGNATURE_CHECK_TIMEOUT_MS,
                    &mut now_ms,
                    &mut log,
                )
            };
            if let Err(failure) = result {
                drop(lock_file);
                let _ = fs::remove_file(&installer);
                return Err(failure);
            }

            *self
                .updates
                .ready
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(Ready {
                installer,
                version,
                package: info.package().clone(),
                lock_file,
            });
            Ok(())
        }

        fn install(&self, info: &UpdateInfo) {
            let waiting = self
                .updates
                .ready
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|ready| ready.version.clone());
            if waiting.as_deref() != Some(info.version.to_string().as_str()) {
                self.warn("Restart to install found no verified installer for that version");
                return;
            }
            let updates = self.updates.clone();
            let restarter = self.restarter.clone();
            let log = self.log.clone();
            self.runtime.spawn(async move {
                let admitted = if restarter.backend_connected() {
                    match restarter
                        .acquire(
                            InterruptionAction::UpdateInstall,
                            INSTALL_REASON.to_string(),
                        )
                        .await
                    {
                        Ok(lease) => run_interrupting_action(lease, async {
                            updates.relaunch.store(true, Ordering::SeqCst);
                            Ok(())
                        })
                        .await
                        .unwrap_or(false),
                        Err(error) => {
                            log.lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .warn(&format!("the install's lease failed: {error}"));
                            false
                        }
                    }
                } else {
                    log.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .warn("the install's lease could not be checked: backend disconnected");
                    false
                };
                if admitted {
                    let _ = updates.quit.send_replace(true);
                } else {
                    log.lock().unwrap_or_else(PoisonError::into_inner).warn(
                        "the backend didn't admit the install: a recording or stream started",
                    );
                }
            });
        }
    }

    pub fn start(
        runtime: &Handle,
        user_data_dir: &Path,
        restart: SupervisorRestart,
        _backend: watch::Receiver<BackendState>,
        packaged: bool,
        log: SharedLog,
    ) -> Arc<Updater> {
        let say = |line: &str| {
            log.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .info(line);
        };
        let warn = |line: &str| {
            log.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .warn(line);
        };

        let (bases, publisher_names) = windows_feed_and_publishers(&say, &warn);
        if publisher_names.is_empty() {
            warn(
                "VIDEORC_WINDOWS_PUBLISHER_NAME was not set at build time, so this build doesn't update itself",
            );
            return super::no_feed();
        }

        let config = match STARTUP_CONFIG.get() {
            Some(Ok(config)) => *config,
            Some(Err(error)) => {
                warn(&format!("pilot configuration blocked: {error}"));
                return super::no_feed();
            }
            None => return super::no_feed(),
        };
        let plan = config.launch_plan(packaged || bases.is_local());
        match plan {
            LaunchPlan::Off => return super::no_feed(),
            LaunchPlan::Unsupported { reason } => {
                warn(
                    "Windows updates blocked: VIDEORC_WINDOWS_PILOT_UPDATE pins Electron's pilot feed",
                );
                return Updater::new(NoFeed { reason }, UpdateStatus::Unsupported { reason });
            }
            LaunchPlan::OnRequest | LaunchPlan::Background => {}
        }

        let current = match Version::parse(&super::running_version()) {
            Ok(version) => version,
            Err(_) => {
                say("this build doesn't say its version, so it doesn't update itself");
                return super::no_feed();
            }
        };

        let downloads = user_data_dir.join("updater").join("download");
        let Some(transport) = HttpTransport::new(
            runtime.clone(),
            bases,
            downloads.clone(),
            Some(PENDING_INSTALLER_FILENAME),
        ) else {
            say("the update client couldn't start");
            return super::no_feed();
        };

        let (quit, _) = watch::channel(false);
        let updates = Arc::new(WinUpdates {
            downloads,
            publisher_names,
            ready: Mutex::new(None),
            relaunch: AtomicBool::new(false),
            quit,
        });
        let _ = UPDATES.set(updates.clone());

        let installer = WinInstaller {
            updates,
            runtime: runtime.clone(),
            restarter: Arc::new(SupervisorRestarter {
                restart,
                transport: Arc::new(LoopbackHttp),
            }),
            log: log.clone(),
        };

        let driver = FeedDriver::new(
            transport,
            current,
            UpdatePlatform::Windows,
            WINDOWS_FEED_FILE,
            Arc::new(installer),
            log,
            own_thread(),
        );
        let updater = Updater::new(driver, UpdateStatus::Idle);
        if plan == LaunchPlan::Background {
            runtime.spawn(background_checks(Arc::downgrade(&updater)));
        }
        updater
    }

    /// Restart & install was admitted: the window quits the normal way.
    pub fn quit_requests() -> Option<watch::Receiver<bool>> {
        UPDATES.get().map(|updates| updates.quit.subscribe())
    }

    /// At the quit, after the backend stopped and locks are released: re-checks
    /// the deny-write locked installer's SHA-512, then spawns it detached with
    /// `/S /UPDATED` (plus `/LAUNCH` when the streamer clicked Restart & install).
    /// Once only. `backend_stopped` is whether the backend confirmed its
    /// stop: when it didn't, the installer never runs over it, and the update
    /// is offered again on the next launch.
    pub fn apply_at_quit(backend_stopped: bool) {
        let Some(updates) = UPDATES.get() else {
            return;
        };
        let Some(ready) = updates
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        let Ready {
            installer,
            version,
            package,
            mut lock_file,
        } = ready;
        // Re-verify the locked file's exact size + SHA-512 right before spawn
        // (only once the backend confirmed its stop).
        let decision = quit_install(
            backend_stopped,
            || {
                lock_file.seek(SeekFrom::Start(0)).is_ok()
                    && matches!(verify_download(&mut lock_file, &package), Ok(Ok(())))
            },
            installer.clone(),
            version.clone(),
            updates.relaunch.load(Ordering::SeqCst),
        );
        match decision {
            QuitInstall::KeepForNextLaunch => eprintln!(
                "[videorc-app] [updater] not installing {version}: the backend didn't confirm its stop"
            ),
            QuitInstall::Discard => {
                eprintln!(
                    "[videorc-app] [updater] refusing to launch {version}: installer failed pre-launch integrity check"
                );
                drop(lock_file);
                let _ = fs::remove_file(&installer);
                return;
            }
            // Keep `lock_file` alive across `launch_windows_installer` so the
            // image cannot be swapped between re-verification and `CreateProcess`.
            // The installer stages the new version beside this one and swaps it
            // in, or puts every item back (WC-4.3).
            QuitInstall::Launch(plan) => match launch_windows_installer(&plan) {
                Ok(pid) => eprintln!(
                    "[videorc-app] [updater] installing {} after the quit (installer pid {})",
                    plan.version, pid
                ),
                Err(error) => {
                    eprintln!(
                        "[videorc-app] [updater] the Windows installer couldn't start: {error}"
                    )
                }
            },
        }
        drop(lock_file);
    }
}

/// The GPUI app never reads Electron's feeds (plan 220 P5-D6). Electron's
/// Windows pilot feed serves Electron's installer under the same file name and
/// publisher as this app's, so a probe of it would install Electron over the
/// GPUI app. The Windows module only compiles on Windows; this reads its source
/// so every platform's tests catch the probe coming back.
#[cfg(test)]
mod never_electrons_pilot_feed {
    const SOURCE: &str = include_str!("update_feed.rs");

    #[test]
    fn the_updater_never_wires_electrons_windows_pilot_feed() {
        for needle in [
            concat!("FeedDriver::with_", "pilot("),
            concat!("account_pilot_", "grant"),
            concat!("windows_pilot_update_", "token"),
            concat!("WINDOWS_PILOT_UPDATE_", "URL"),
        ] {
            assert!(
                !SOURCE.contains(needle),
                "update_feed.rs wires Electron's Windows pilot feed ({needle}); \
                 the GPUI app reads only its own feed"
            );
        }
    }
}
