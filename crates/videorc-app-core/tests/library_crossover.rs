//! Plan 260 crossover, the switch blocker of 2026-12-08: after Electron
//! updates into the GPUI app, the GPUI app's Library must list every
//! recording Electron's Library listed, as the same rows, once each, with
//! their files. Both apps start one backend on one profile and the Library is
//! that backend's `sessions.list`, so this is the GPUI app's own Library
//! ([`Library::refresh`] over a real [`BackendClient`]) reading a profile an
//! Electron build's backend wrote.
//!
//! 1. "Electron": `VIDEORC_ELECTRON_BACKEND_BINARY` (Electron 0.38.0's bundled
//!    `Contents/Resources/videorc-backend`, or any earlier build), or the
//!    backend under test when unset, imports a short clip into the Library
//!    (Library → Import) on a fresh isolated profile, and its own list is
//!    read back. Its supervisor stops it.
//! 2. "GPUI": the backend under test (`VIDEORC_BACKEND_BINARY`, or this
//!    checkout's debug build) starts on the same profile and the Library
//!    reads its first page.
//!
//! No app window, camera, microphone or screen is opened; the profile, the
//! recordings folder and the clip are all inside a temp dir. Needs `ffmpeg`
//! on PATH and a built backend:
//!   cargo test -p videorc-app-core --test library_crossover -- --ignored

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use videorc_app_core::client::{BackendClient, ClientConfig, EventFilter};
use videorc_app_core::library::{Library, LibraryFiles, TrashOutcome};
use videorc_app_core::resources::capability::{IssueOptions, ResourceKind};
use videorc_app_core::resources::issue_capability;
use videorc_app_core::supervisor::STOP_GRACE;
use videorc_app_core::{AppPaths, BackendLaunch, Logger, Supervisor, SupervisorConfig};
use videorc_protocol::{SessionListItem, SessionListPage};

const READY_TIMEOUT: Duration = Duration::from_secs(120);
const TITLE: &str = "electron-era-recording";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("the workspace root exists")
}

fn backend_under_test() -> PathBuf {
    std::env::var_os("VIDEORC_BACKEND_BINARY")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            workspace_root()
                .join("target")
                .join("debug")
                .join(videorc_app_core::process::backend_binary_name())
        })
}

fn supervisor_config(profile: &Path, binary: PathBuf) -> SupervisorConfig {
    assert!(
        binary.is_file(),
        "no backend at {}; run `cargo build -p videorc-backend` first (or set VIDEORC_BACKEND_BINARY)",
        binary.display()
    );
    let root = workspace_root();
    let paths = AppPaths::profile(profile);
    let mut launch = BackendLaunch::binary(binary, &root, paths.user_data_dir.clone());
    launch.ready_timeout = READY_TIMEOUT;
    launch.app_version = Some("0.0.0-test".to_string());
    SupervisorConfig {
        launch,
        paths,
        workspace_root: root,
        logger: Logger::new(None, true),
        stop_grace: STOP_GRACE,
    }
}

fn client_for(supervisor: &Supervisor) -> Arc<BackendClient> {
    let (client, _events) = BackendClient::start(
        supervisor.state(),
        ClientConfig {
            filter: EventFilter::include(["recording.status"]),
            logger: Logger::new(None, true),
            ..ClientConfig::default()
        },
    );
    Arc::new(client)
}

/// The client connects after the supervisor reports ready: wait for a first
/// answer (`not-connected` until then).
async fn connected(client: &BackendClient) {
    let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
    loop {
        match client.request("sessions.storage", json!(null)).await {
            Ok(_) => return,
            Err(error) if error.code == "not-connected" => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the client never connected"
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => panic!("the backend answered with an error: {error:?}"),
        }
    }
}

/// The Library's Trash is never reached here: nothing is deleted.
struct NoTrash;

impl LibraryFiles for NoTrash {
    async fn trash_session_deletion(&self, operation_id: &str) -> Result<TrashOutcome, String> {
        Err(format!("this test deletes nothing ({operation_id})"))
    }
}

fn row_file(row: &SessionListItem) -> Option<PathBuf> {
    row.mp4_path
        .as_deref()
        .or(row.output_path.as_deref())
        .map(PathBuf::from)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a built backend and ffmpeg: cargo test -p videorc-app-core --test library_crossover -- --ignored"]
async fn the_gpui_library_lists_the_recordings_an_electron_backend_wrote() {
    let scratch = tempfile::Builder::new()
        .prefix("videorc-library-crossover-")
        .tempdir()
        .unwrap();
    let profile = scratch.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let clip = scratch.path().join(format!("{TITLE}.mp4"));
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=30",
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440", "-t", "2"])
        .args([
            "-c:v",
            "mpeg4",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&clip)
        .status()
        .expect("ffmpeg runs");
    assert!(made.success(), "ffmpeg made the clip");

    // 1. Electron's backend puts a recording in the Library.
    let electron_binary = std::env::var_os("VIDEORC_ELECTRON_BACKEND_BINARY")
        .map(PathBuf::from)
        .unwrap_or_else(backend_under_test);
    let electron = Supervisor::start(supervisor_config(&profile, electron_binary));
    let bootstrap = electron
        .wait_ready(READY_TIMEOUT)
        .await
        .expect("the Electron build's backend becomes ready");
    let client = client_for(&electron);
    connected(&client).await;
    let (_, source) = issue_capability(
        &bootstrap,
        &clip,
        ResourceKind::InputFile,
        IssueOptions::default(),
    )
    .await
    .expect("main issues the clip's capability");
    client
        .request(
            "sessions.import",
            json!({ "sourceCapability": source.capability_id }),
        )
        .await
        .expect("the Electron build's backend imports the clip");
    let before: SessionListPage = serde_json::from_value(
        client
            .request("sessions.list", json!({ "limit": 200 }))
            .await
            .unwrap(),
    )
    .unwrap();
    drop(client);
    electron.stop().await;
    let seeded: Vec<&SessionListItem> = before
        .items
        .iter()
        .filter(|row| row.title == TITLE)
        .collect();
    assert_eq!(seeded.len(), 1, "Electron's Library lists the clip once");
    let seeded = seeded[0];
    let seeded_file = row_file(seeded).expect("the imported row names its file");
    assert!(
        seeded_file.starts_with(&profile),
        "the recording stays inside the test profile: {}",
        seeded_file.display()
    );

    // 2. The GPUI app's Library on the same profile, through its backend.
    let gpui = Supervisor::start(supervisor_config(&profile, backend_under_test()));
    gpui.wait_ready(READY_TIMEOUT)
        .await
        .expect("the GPUI app's backend becomes ready");
    let client = client_for(&gpui);
    connected(&client).await;
    let library = Library::new(client, Arc::new(NoTrash));
    library
        .refresh()
        .await
        .expect("the GPUI Library reads its first page");
    let data = library.data();
    gpui.stop().await;

    assert!(data.loaded, "the Library loaded");
    let ids = |rows: &[SessionListItem]| {
        let mut ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
        ids.sort();
        ids
    };
    assert_eq!(
        ids(&data.sessions),
        ids(&before.items),
        "the GPUI Library lists exactly the rows Electron's did"
    );
    let row = data
        .sessions
        .iter()
        .find(|row| row.id == seeded.id)
        .expect("the Electron-era recording is listed");
    assert_eq!(row.title, TITLE);
    assert_eq!(row.status, "completed");
    let file = row_file(row).expect("the row names its file");
    assert_eq!(file, seeded_file, "the same file, not a copy");
    assert!(file.is_file(), "the file is still on disk");
    assert!(std::fs::metadata(&file).unwrap().len() > 0);
}
