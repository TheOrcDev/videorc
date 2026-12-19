//! Choose thumbnail… (Stream details and Schedule) against today's debug
//! backend, in an isolated temp profile: the exact call the app makes
//! ([`Studio::import_scheduled_thumbnail_file`]: an `input-file` capability
//! on the admin credential, then `scheduledThumbnail.import` with it on the
//! Studio's) stores a small PNG and answers its asset id. In 0.39.5 the app
//! sent the raw path, which the backend refuses on the Studio's credential,
//! so every pick failed (#3231); that refusal is checked here too.
//!
//! No camera, microphone, screen or network is used. Needs a built backend,
//! so it is `#[ignore]`d in the workspace run:
//!   cargo build -p videorc-backend
//!   cargo test -p videorc-app-core --test scheduled_thumbnail_import -- --ignored
//! (or set `VIDEORC_BACKEND_BINARY`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use videorc_app_core::client::{BackendClient, ClientConfig, EventFilter};
use videorc_app_core::studio::{Studio, StudioConfig};
use videorc_app_core::supervisor::STOP_GRACE;
use videorc_app_core::{AppPaths, BackendLaunch, Logger, Supervisor, SupervisorConfig};

const READY_TIMEOUT: Duration = Duration::from_secs(120);

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("the workspace root exists")
}

fn supervisor_config(profile: &Path) -> SupervisorConfig {
    let root = workspace_root();
    let binary = std::env::var_os("VIDEORC_BACKEND_BINARY")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("target")
                .join("debug")
                .join(videorc_app_core::process::backend_binary_name())
        });
    assert!(
        binary.is_file(),
        "the debug backend {} is missing; run `cargo build -p videorc-backend` first (or set VIDEORC_BACKEND_BINARY)",
        binary.display()
    );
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

/// The client connects after the supervisor reports ready: wait for a first
/// answer (`not-connected` until then).
async fn connected(client: &BackendClient) {
    let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
    loop {
        match client.request("health.ping", json!(null)).await {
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

/// A small 16:9 PNG with real pixels.
fn write_png(path: &Path) {
    let mut canvas = image::RgbaImage::new(64, 36);
    for (x, y, pixel) in canvas.enumerate_pixels_mut() {
        *pixel = image::Rgba([(x * 4) as u8, (y * 7) as u8, 160, 255]);
    }
    canvas
        .save_with_format(path, image::ImageFormat::Png)
        .expect("the PNG is written");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a built backend: cargo build -p videorc-backend, then cargo test -p videorc-app-core --test scheduled_thumbnail_import -- --ignored"]
async fn choose_thumbnail_imports_a_png_through_a_file_capability() {
    let scratch = tempfile::Builder::new()
        .prefix("videorc-thumbnail-import-")
        .tempdir()
        .unwrap();
    let profile = scratch.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let picked = scratch.path().join("picked.png");
    write_png(&picked);

    let supervisor = Supervisor::start(supervisor_config(&profile));
    let bootstrap = supervisor
        .wait_ready(READY_TIMEOUT)
        .await
        .expect("the backend becomes ready");
    let (client, _events) = BackendClient::start(
        supervisor.state(),
        ClientConfig {
            filter: EventFilter::include(["recording.status"]),
            logger: Logger::new(None, true),
            ..ClientConfig::default()
        },
    );
    let client = Arc::new(client);
    connected(&client).await;

    // The 0.39.5 request: a raw path on the Studio's credential is refused.
    let raw = client
        .request(
            "scheduledThumbnail.import",
            json!({ "path": picked.display().to_string() }),
        )
        .await
        .expect_err("a raw path is refused");
    assert_eq!(raw.code, "resource-capability-rejected", "{raw:?}");

    // What the app runs: capability on the admin credential, then the import.
    let studio = Studio::new(
        client.clone(),
        StudioConfig {
            logger: Logger::new(None, true),
            ..StudioConfig::default()
        },
    );
    let id = studio
        .import_scheduled_thumbnail_file(&bootstrap, &picked)
        .await
        .expect("the picked PNG imports");
    assert!(
        id.len() == 64 && id.chars().all(|c| c.is_ascii_hexdigit()),
        "the asset id is the stored bytes' sha256: {id}"
    );
    let stored = AppPaths::profile(&profile)
        .user_data_dir
        .join("scheduled-thumbnails")
        .join(format!("{id}.png"));
    assert_eq!(
        std::fs::read(&stored).expect("the managed copy exists"),
        std::fs::read(&picked).unwrap(),
        "a PNG under 2 MB is stored byte-identical"
    );

    // The same file picked again stores under the same id (a fresh
    // capability each pick; the first was single use).
    let again = studio
        .import_scheduled_thumbnail_file(&bootstrap, &picked)
        .await
        .expect("a second pick imports");
    assert_eq!(again, id);

    drop(studio);
    drop(client);
    supervisor.stop().await;
}
