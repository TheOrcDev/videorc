use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode as AxumStatus};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;

use super::*;

/// The smoke's bytes; `scripts/lib/fake-model-storage.mjs` makes the same.
fn smoke_bytes() -> Vec<u8> {
    (0..SMOKE_BYTES)
        .map(|index| ((index * 31 + index / 251) % 251) as u8)
        .collect()
}

fn body_of(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| (index as u8).wrapping_mul(7).wrapping_add(seed))
        .collect()
}

fn file(name: &str, bytes: &[u8]) -> ModelFile {
    ModelFile {
        name: name.to_string(),
        bytes: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(bytes)),
    }
}

fn spec(version: &str, files: Vec<ModelFile>) -> ModelSpec {
    ModelSpec {
        id: "reader".to_string(),
        version: version.to_string(),
        name: "Reader".to_string(),
        used_by: "Point".to_string(),
        platforms: vec![std::env::consts::OS.to_string()],
        files,
    }
}

/// What the fake storage does with a request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Serve,
    /// Send this many bytes of what was asked and, once they are on the
    /// client's disk, drop the connection.
    CutAfter(usize),
    /// Send this many bytes, then nothing, with the connection open.
    StallAfter(usize),
    IgnoreRange,
    WrongRange,
    Status(u16),
    Redirect,
}

struct Storage {
    root: PathBuf,
    files: HashMap<String, Vec<u8>>,
    modes: Mutex<Vec<Mode>>,
    seen: Mutex<Vec<(String, Option<String>)>>,
}

async fn answer(
    State(storage): State<Arc<Storage>>,
    UrlPath(path): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let range = headers
        .get("range")
        .map(|range| range.to_str().unwrap().to_string());
    lock(&storage.seen).push((path.clone(), range.clone()));
    // Each request takes the next mode; the last one stays.
    let mode = {
        let mut modes = lock(&storage.modes);
        if modes.len() > 1 {
            modes.remove(0)
        } else {
            modes[0]
        }
    };
    let path = path.strip_prefix("signed/").unwrap_or(&path).to_string();
    let Some(body) = storage.files.get(&path) else {
        return AxumStatus::NOT_FOUND.into_response();
    };
    let asked = range
        .as_deref()
        .and_then(|range| range.strip_prefix("bytes="))
        .and_then(|range| range.strip_suffix('-'))
        .map(|start| start.parse::<usize>().unwrap());
    let start = match mode {
        Mode::Status(code) => return AxumStatus::from_u16(code).unwrap().into_response(),
        Mode::Redirect => return Redirect::temporary(&format!("/signed/{path}")).into_response(),
        Mode::IgnoreRange => 0,
        _ => asked.unwrap_or(0),
    };
    let rest = Bytes::copy_from_slice(&body[start..]);
    let mut response = match mode {
        Mode::CutAfter(count) => {
            use futures_util::StreamExt;
            let head = rest.slice(..count.min(rest.len()));
            let part = storage.root.join(format!("{path}.part"));
            let arrived = (start + head.len()) as u64;
            // Cut at once, hyper would drop the head it has not sent yet.
            let cut = async move {
                let written = async {
                    while size_of(&part) != Some(arrived) {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                };
                let _ = tokio::time::timeout(Duration::from_secs(10), written).await;
                Err(io::Error::other("cut"))
            };
            Body::from_stream(
                futures_util::stream::iter([Ok(head)]).chain(futures_util::stream::once(cut)),
            )
            .into_response()
        }
        Mode::StallAfter(count) => {
            use futures_util::StreamExt;
            let head = rest.slice(..count.min(rest.len()));
            Body::from_stream(
                futures_util::stream::iter([Ok::<_, io::Error>(head)])
                    .chain(futures_util::stream::pending()),
            )
            .into_response()
        }
        _ => rest.into_response(),
    };
    if asked.is_some() && mode != Mode::IgnoreRange {
        *response.status_mut() = AxumStatus::PARTIAL_CONTENT;
        let from = if mode == Mode::WrongRange {
            start + 1
        } else {
            start
        };
        response.headers_mut().insert(
            "content-range",
            format!("bytes {from}-{}/{}", body.len() - 1, body.len())
                .parse()
                .unwrap(),
        );
    }
    response
}

struct Lab {
    root: PathBuf,
    base_url: String,
    storage: Arc<Storage>,
    events: Arc<Mutex<Vec<ModelsState>>>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Lab {
    async fn new(files: &[(&str, &[u8])], modes: &[Mode]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "videorc-model-store-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let storage = Arc::new(Storage {
            files: files
                .iter()
                .map(|(path, bytes)| (path.to_string(), bytes.to_vec()))
                .collect(),
            modes: Mutex::new(modes.to_vec()),
            seen: Mutex::default(),
            root: root.clone(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/{*path}", get(answer))
            .with_state(Arc::clone(&storage));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            root,
            base_url,
            storage,
            events: Arc::default(),
            server,
        }
    }

    fn store_with(&self, spec: ModelSpec, available: fn(&Path) -> Option<u64>) -> ModelStore {
        let events = Arc::clone(&self.events);
        ModelStore::new(
            self.root.clone(),
            Some(self.base_url.clone()),
            vec![spec],
            available,
            Duration::from_millis(1),
            Box::new(move |state| lock(&events).push(state)),
        )
    }

    fn store(&self, spec: ModelSpec) -> ModelStore {
        self.store_with(spec, |_| None)
    }

    fn requests(&self) -> Vec<(String, Option<String>)> {
        lock(&self.storage.seen).clone()
    }
}

fn status(state: &ModelsState) -> ModelStatus {
    state.models[0].status
}

/// Waits (bounded) until no download runs, and answers how it ended.
async fn settled(store: &ModelStore) -> ModelStatus {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ended = lock(&store.0.jobs)
                .values()
                .next()
                .map(|job| job.ended.clone());
            let Some(mut ended) = ended else {
                return status(&store.state());
            };
            while ended.changed().await.is_ok() {}
        }
    })
    .await
    .expect("the download never ended")
}

#[test]
fn the_shipped_manifest_reads() {
    let models = parse_manifest(MANIFEST).expect("manifest");
    let ocr = models.iter().find(|spec| spec.id == "point-ocr").unwrap();
    assert_eq!(ocr.platforms, ["linux"]);
    // Every file names where it came from and its licence travels with it.
    let raw: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    for model in raw["models"].as_array().unwrap() {
        assert!(model["licence"].as_str().is_some_and(|it| !it.is_empty()));
        let files = model["files"].as_array().unwrap();
        assert!(files.iter().any(|file| file["name"] == "LICENSE.txt"));
        for file in files {
            assert!(file["source"].as_str().unwrap().starts_with("https://"));
        }
    }
}

#[test]
fn a_manifest_with_an_unsafe_or_unchecked_entry_is_refused() {
    let good = serde_json::json!({ "models": [{
        "id": "a", "version": "1", "name": "A", "usedBy": "B", "platforms": ["linux"],
        "files": [{ "name": "a.onnx", "bytes": 1, "sha256": "0".repeat(64) }]
    }] });
    assert_eq!(parse_manifest(&good.to_string()).unwrap().len(), 1);
    for (pointer, bad) in [
        ("/models/0/id", serde_json::json!("../a")),
        ("/models/0/id", serde_json::json!("a/b")),
        ("/models/0/version", serde_json::json!("..")),
        ("/models/0/files", serde_json::json!([])),
        ("/models/0/files/0/name", serde_json::json!("a\\b")),
        ("/models/0/files/0/name", serde_json::json!("a.part")),
        ("/models/0/files/0/bytes", serde_json::json!(0)),
        (
            "/models/0/files/0/sha256",
            serde_json::json!("0".repeat(63)),
        ),
        (
            "/models/0/files/0/sha256",
            serde_json::json!("A".repeat(64)),
        ),
    ] {
        let mut manifest = good.clone();
        *manifest.pointer_mut(pointer).unwrap() = bad.clone();
        assert!(
            parse_manifest(&manifest.to_string()).is_err(),
            "{pointer} = {bad} was taken"
        );
    }
    let mut twice = good.clone();
    let first = twice["models"][0].clone();
    twice["models"].as_array_mut().unwrap().push(first);
    assert!(parse_manifest(&twice.to_string()).is_err());
}

#[test]
fn the_smoke_model_is_the_bytes_the_fake_storage_makes() {
    let bytes = smoke_bytes();
    let made = file("smoke.bin", &bytes);
    assert_eq!(smoke_model().files, [made]);
}

#[test]
fn only_a_debug_build_takes_a_loopback_storage() {
    let take = |dev, value| resolve_base_url_override(dev, Some(value));
    assert_eq!(
        take(true, "http://127.0.0.1:4321/"),
        Ok(Some("http://127.0.0.1:4321".to_string()))
    );
    assert_eq!(resolve_base_url_override(false, None), Ok(None));
    assert!(take(false, "http://127.0.0.1:4321").is_err());
    for other in [
        "https://127.0.0.1:4321",
        "http://localhost:4321",
        "http://example.com:80",
        "http://127.0.0.1",
        "http://127.0.0.1:4321/models",
        "http://user@127.0.0.1:4321",
        "nonsense",
    ] {
        assert!(take(true, other).is_err(), "{other} was taken");
    }
}

#[tokio::test]
async fn a_model_is_downloaded_checked_and_removed() {
    let (one, two) = (body_of(50_000, 1), body_of(20_000, 2));
    let lab = Lab::new(
        &[("reader/1/one.onnx", &one), ("reader/1/two.onnx", &two)],
        &[Mode::Serve],
    )
    .await;
    let store = lab.store(spec(
        "1",
        vec![file("one.onnx", &one), file("two.onnx", &two)],
    ));
    assert_eq!(status(&store.state()), ModelStatus::Missing);
    let started = store.ensure("reader").await.unwrap();
    assert!(matches!(status(&started), ModelStatus::Downloading { .. }));
    assert_eq!(settled(&store).await, ModelStatus::Ready);
    let folder = lab.root.join("reader/1");
    assert_eq!(std::fs::read(folder.join("one.onnx")).unwrap(), one);
    assert_eq!(std::fs::read(folder.join("two.onnx")).unwrap(), two);
    assert_eq!(
        std::fs::read_dir(&folder).unwrap().count(),
        2,
        "a .part stayed"
    );

    // Ready: nothing is asked again, also by the next launch.
    store.ensure("reader").await.unwrap();
    let next_launch = lab.store(spec(
        "1",
        vec![file("one.onnx", &one), file("two.onnx", &two)],
    ));
    next_launch.ensure("reader").await.unwrap();
    assert_eq!(settled(&next_launch).await, ModelStatus::Ready);
    assert_eq!(lab.requests().len(), 2);

    let removed = store.remove("reader").await.unwrap().unwrap();
    assert_eq!(status(&removed), ModelStatus::Missing);
    assert!(!lab.root.join("reader").exists());
    // Removing what is not there is fine; an unknown model is not known.
    assert!(store.remove("reader").await.unwrap().is_ok());
    assert!(store.remove("../reader").await.is_none());
    assert!(store.ensure("other").await.is_none());
}

#[tokio::test]
async fn a_cut_download_goes_on_where_it_stopped() {
    let body = body_of(90_000, 3);
    let lab = Lab::new(
        &[("reader/1/one.onnx", &body)],
        &[Mode::CutAfter(40_000), Mode::Serve],
    )
    .await;
    let store = lab.store(spec("1", vec![file("one.onnx", &body)]));
    store.ensure("reader").await.unwrap();
    assert_eq!(settled(&store).await, ModelStatus::Ready);
    let seen = lab.requests();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].1, None);
    assert_eq!(seen[1].1.as_deref(), Some("bytes=40000-"));
    assert_eq!(
        std::fs::read(lab.root.join("reader/1/one.onnx")).unwrap(),
        body
    );
}

#[tokio::test]
async fn a_download_goes_on_after_a_relaunch() {
    let body = body_of(30_000, 4);
    let lab = Lab::new(&[("reader/1/one.onnx", &body)], &[Mode::Serve]).await;
    let folder = lab.root.join("reader/1");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("one.onnx.part"), &body[..12_000]).unwrap();
    let store = lab.store(spec("1", vec![file("one.onnx", &body)]));
    assert_eq!(status(&store.state()), ModelStatus::Missing);
    store.ensure("reader").await.unwrap();
    assert_eq!(settled(&store).await, ModelStatus::Ready);
    assert_eq!(lab.requests()[0].1.as_deref(), Some("bytes=12000-"));
}

#[tokio::test]
async fn a_storage_that_ignores_or_misreads_a_range_still_ends_in_the_right_file() {
    for modes in [
        vec![Mode::CutAfter(10_000), Mode::IgnoreRange],
        vec![Mode::CutAfter(10_000), Mode::WrongRange, Mode::Serve],
        vec![Mode::CutAfter(10_000), Mode::Status(416), Mode::Serve],
        vec![Mode::Status(503), Mode::Redirect, Mode::Serve],
    ] {
        let body = body_of(30_000, 5);
        let lab = Lab::new(&[("reader/1/one.onnx", &body)], &modes).await;
        let store = lab.store(spec("1", vec![file("one.onnx", &body)]));
        store.ensure("reader").await.unwrap();
        assert_eq!(settled(&store).await, ModelStatus::Ready);
        if matches!(modes[0], Mode::CutAfter(_)) {
            assert_eq!(lab.requests()[1].1.as_deref(), Some("bytes=10000-"));
        }
        assert_eq!(
            std::fs::read(lab.root.join("reader/1/one.onnx")).unwrap(),
            body
        );
    }
}

#[tokio::test]
async fn a_tampered_file_is_deleted_and_reported() {
    let good = body_of(30_000, 6);
    let mut same_size = good.clone();
    same_size[100] ^= 1;
    let mut longer = good.clone();
    longer.push(0);
    for tampered in [same_size, longer] {
        let lab = Lab::new(&[("reader/1/one.onnx", &tampered)], &[Mode::Serve]).await;
        let store = lab.store(spec("1", vec![file("one.onnx", &good)]));
        store.ensure("reader").await.unwrap();
        assert_eq!(
            settled(&store).await,
            ModelStatus::Failed {
                reason: ModelFailure::Checksum
            }
        );
        let left = std::fs::read_dir(lab.root.join("reader/1"))
            .unwrap()
            .count();
        assert_eq!(left, 0, "a tampered file stayed");
    }
}

#[tokio::test]
async fn a_file_that_changed_on_disk_is_downloaded_again() {
    let body = body_of(30_000, 7);
    let lab = Lab::new(&[("reader/1/one.onnx", &body)], &[Mode::Serve]).await;
    let folder = lab.root.join("reader/1");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("one.onnx"), vec![0; body.len()]).unwrap();
    let store = lab.store(spec("1", vec![file("one.onnx", &body)]));
    store.ensure("reader").await.unwrap();
    assert_eq!(settled(&store).await, ModelStatus::Ready);
    assert_eq!(std::fs::read(folder.join("one.onnx")).unwrap(), body);
}

/// A changed file must never read as ready again, however the download that
/// replaces it ends (Neon's finding on #3291).
#[tokio::test]
async fn a_file_that_changed_on_disk_is_gone_even_when_its_download_ends_early() {
    let body = body_of(30_000, 13);
    let model = || spec("1", vec![file("one.onnx", &body)]);
    let changed = |lab: &Lab| {
        let folder = lab.root.join("reader/1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("one.onnx"), vec![0; body.len()]).unwrap();
        folder.join("one.onnx")
    };

    // The storage does not answer.
    let lab = Lab::new(&[("reader/1/one.onnx", &body)], &[Mode::Status(503)]).await;
    let path = changed(&lab);
    let store = lab.store(model());
    store.ensure("reader").await.unwrap();
    assert_eq!(
        settled(&store).await,
        ModelStatus::Failed {
            reason: ModelFailure::Server
        }
    );
    assert!(!path.exists(), "the changed file stayed");
    assert_eq!(status(&lab.store(model()).state()), ModelStatus::Missing);

    // There is no room for the new one.
    let path = changed(&lab);
    let full = lab.store_with(model(), |_| Some(0));
    full.ensure("reader").await.unwrap();
    assert_eq!(
        settled(&full).await,
        ModelStatus::Failed {
            reason: ModelFailure::DiskFull
        }
    );
    assert!(!path.exists(), "the changed file stayed");
    assert_eq!(status(&lab.store(model()).state()), ModelStatus::Missing);

    // The download is cancelled, as when the app quits in the middle of it.
    let lab = Lab::new(&[("reader/1/one.onnx", &body)], &[Mode::StallAfter(10_000)]).await;
    let path = changed(&lab);
    let store = lab.store(model());
    store.ensure("reader").await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while lab.requests().is_empty() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("nothing was asked");
    let _ = lock(&store.0.jobs)["reader"].cancel.send(true);
    assert_eq!(settled(&store).await, ModelStatus::Missing);
    assert!(!path.exists(), "the changed file stayed");
    assert_eq!(status(&lab.store(model()).state()), ModelStatus::Missing);
}

#[tokio::test]
async fn a_download_gives_up_after_three_tries_that_bring_nothing() {
    let body = body_of(30_000, 14);
    for (modes, asked) in [
        (vec![Mode::Status(503)], 3),
        // What arrived starts the count again.
        (vec![Mode::CutAfter(10_000), Mode::Status(503)], 4),
    ] {
        let lab = Lab::new(&[("reader/1/one.onnx", &body)], &modes).await;
        let store = lab.store(spec("1", vec![file("one.onnx", &body)]));
        store.ensure("reader").await.unwrap();
        assert_eq!(
            settled(&store).await,
            ModelStatus::Failed {
                reason: ModelFailure::Server
            }
        );
        assert_eq!(lab.requests().len(), asked);
    }
}

#[tokio::test]
async fn a_part_that_is_too_long_counts_as_nothing_downloaded() {
    let body = body_of(30_000, 15);
    let lab = Lab::new(&[("reader/1/one.onnx", &body)], &[Mode::Serve]).await;
    let folder = lab.root.join("reader/1");
    let part = folder.join("one.onnx.part");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&part, vec![0; body.len() + 1]).unwrap();
    let model = || spec("1", vec![file("one.onnx", &body)]);
    let full = lab.store_with(model(), |_| Some(DISK_HEADROOM_BYTES + 29_999));
    full.ensure("reader").await.unwrap();
    assert_eq!(
        settled(&full).await,
        ModelStatus::Failed {
            reason: ModelFailure::DiskFull
        }
    );
    assert!(!part.exists() && lab.requests().is_empty());
    let store = lab.store(model());
    store.ensure("reader").await.unwrap();
    assert_eq!(settled(&store).await, ModelStatus::Ready);
    assert_eq!(lab.requests()[0].1, None);
}

#[tokio::test]
async fn a_cancelled_download_asks_for_no_further_file() {
    let (one, two) = (body_of(1_000, 16), body_of(1_000, 17));
    let lab = Lab::new(
        &[("reader/1/one.onnx", &one), ("reader/1/two.onnx", &two)],
        &[Mode::Serve],
    )
    .await;
    let model = spec("1", vec![file("one.onnx", &one), file("two.onnx", &two)]);
    let store = lab.store(model.clone());
    let (cancel, cancelled) = watch::channel(false);
    cancel.send(true).unwrap();
    assert_eq!(store.0.run(&model, cancelled).await, Err(Stop::Cancelled));
    assert!(lab.requests().is_empty());
}

#[test]
fn the_models_live_beside_the_database() {
    let root = |database: &str| {
        ModelStore::beside(Path::new(database), |_| {})
            .0
            .root
            .clone()
    };
    assert_eq!(root("/data/videorc.db"), Path::new("/data/models"));
    // A test's database in memory puts nothing in the working folder.
    assert!(root(":memory:").is_absolute());
}

#[tokio::test]
async fn too_little_disk_is_refused_before_anything_is_asked() {
    let body = body_of(30_000, 8);
    let lab = Lab::new(&[("reader/1/one.onnx", &body)], &[Mode::Serve]).await;
    let store = lab.store_with(spec("1", vec![file("one.onnx", &body)]), |_| {
        Some(DISK_HEADROOM_BYTES + 29_999)
    });
    store.ensure("reader").await.unwrap();
    assert_eq!(
        settled(&store).await,
        ModelStatus::Failed {
            reason: ModelFailure::DiskFull
        }
    );
    assert!(lab.requests().is_empty());
    let roomy = lab.store_with(spec("1", vec![file("one.onnx", &body)]), |_| {
        Some(DISK_HEADROOM_BYTES + 30_000)
    });
    roomy.ensure("reader").await.unwrap();
    assert_eq!(settled(&roomy).await, ModelStatus::Ready);
}

#[tokio::test]
async fn only_checked_files_are_handed_out() {
    let body = body_of(30_000, 21);
    let lab = Lab::new(&[("reader/1/one.onnx", &body)], &[Mode::Serve]).await;
    let path = lab.root.join("reader/1/one.onnx");
    let store = lab.store(spec("1", vec![file("one.onnx", &body)]));
    assert_eq!(store.verified_folder("reader").await, None);
    assert_eq!(store.verified_folder("other").await, None);
    store.ensure("reader").await.unwrap();
    settled(&store).await;
    assert_eq!(
        store.verified_folder("reader").await.as_deref(),
        path.parent()
    );
    // The next launch hashes them itself, and asks the storage nothing.
    let next_launch = || lab.store(spec("1", vec![file("one.onnx", &body)]));
    assert!(next_launch().verified_folder("reader").await.is_some());
    assert_eq!(lab.requests().len(), 1);
    let mut changed = body.clone();
    changed[7] ^= 1;
    std::fs::write(&path, changed).unwrap();
    let store = next_launch();
    assert_eq!(store.verified_folder("reader").await, None);
    assert!(!path.exists());
    assert_eq!(status(&store.state()), ModelStatus::Missing);
}

#[tokio::test]
async fn an_old_version_goes_only_after_the_new_one_is_ready() {
    let body = body_of(30_000, 9);
    let lab = Lab::new(
        &[("reader/2/one.onnx", &body)],
        &[Mode::Status(404), Mode::Serve],
    )
    .await;
    let old = lab.root.join("reader/1");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("one.onnx"), b"old").unwrap();
    // Another model's folder is never touched.
    let neighbour = lab.root.join("other/1");
    std::fs::create_dir_all(&neighbour).unwrap();
    let store = lab.store(spec("2", vec![file("one.onnx", &body)]));
    store.ensure("reader").await.unwrap();
    assert_eq!(
        settled(&store).await,
        ModelStatus::Failed {
            reason: ModelFailure::Server
        }
    );
    assert!(
        old.join("one.onnx").exists(),
        "gone before the new one came"
    );
    store.ensure("reader").await.unwrap();
    assert_eq!(settled(&store).await, ModelStatus::Ready);
    assert!(!old.exists());
    assert!(neighbour.exists());
}

#[tokio::test]
async fn a_storage_that_is_gone_reads_as_offline() {
    let body = body_of(1_000, 10);
    let lab = Lab::new(&[], &[Mode::Serve]).await;
    // A port nothing listens on.
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let store = ModelStore::new(
        lab.root.clone(),
        Some(base_url),
        vec![spec("1", vec![file("one.onnx", &body)])],
        |_| None,
        Duration::from_millis(1),
        Box::new(|_| {}),
    );
    store.ensure("reader").await.unwrap();
    assert_eq!(
        settled(&store).await,
        ModelStatus::Failed {
            reason: ModelFailure::Offline
        }
    );
}

#[tokio::test]
async fn removing_ends_a_running_download_and_leaves_nothing() {
    let body = body_of(60_000, 11);
    let lab = Lab::new(
        &[("reader/1/one.onnx", &body)],
        &[Mode::StallAfter(30_000), Mode::Serve],
    )
    .await;
    let store = lab.store(spec("1", vec![file("one.onnx", &body)]));
    store.ensure("reader").await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while status(&store.state()) != (ModelStatus::Downloading { pct: 50 }) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("half never came");
    // A second ask joins the running one.
    store.ensure("reader").await.unwrap();
    assert_eq!(lab.requests().len(), 1);
    let removed = tokio::time::timeout(Duration::from_secs(20), store.remove("reader"))
        .await
        .expect("the removal hung")
        .unwrap()
        .unwrap();
    assert_eq!(status(&removed), ModelStatus::Missing);
    assert!(!lab.root.join("reader").exists());
    store.ensure("reader").await.unwrap();
    assert_eq!(settled(&store).await, ModelStatus::Ready);
}

#[tokio::test]
async fn events_run_forward_and_carry_no_path_or_url() {
    let body = body_of(200_000, 12);
    let lab = Lab::new(
        &[("reader/1/one.onnx", &body)],
        &[Mode::CutAfter(100_000), Mode::Serve],
    )
    .await;
    let store = lab.store(spec("1", vec![file("one.onnx", &body)]));
    store.ensure("reader").await.unwrap();
    assert_eq!(settled(&store).await, ModelStatus::Ready);
    let events = lock(&lab.events).clone();
    let percents: Vec<u8> = events
        .iter()
        .filter_map(|event| match status(event) {
            ModelStatus::Downloading { pct } => Some(pct),
            _ => None,
        })
        .collect();
    assert!(percents.len() > 1 && percents.is_sorted(), "{percents:?}");
    assert_eq!(status(events.last().unwrap()), ModelStatus::Ready);
    let root = lab.root.to_string_lossy().into_owned();
    for event in &events {
        let text = serde_json::to_string(event).unwrap();
        assert!(
            !text.contains("http") && !text.contains("one.onnx"),
            "{text}"
        );
        assert!(!text.contains(&root) && !text.contains('/'), "{text}");
    }
}

#[tokio::test]
async fn a_model_for_another_system_is_not_known_here() {
    let lab = Lab::new(&[], &[Mode::Serve]).await;
    let mut elsewhere = spec("1", vec![file("one.onnx", b"x")]);
    elsewhere.platforms = vec!["plan9".to_string()];
    let store = lab.store(elsewhere);
    assert!(store.state().models.is_empty());
    assert!(store.ensure("reader").await.is_none());
}

/// The files on videorc.com are the manifest's, and a cut download goes on
/// there too. Run it after an upload:
/// `cargo test -p videorc-backend --bin videorc-backend -- --ignored --exact
/// model_store::tests::the_live_storage_has_every_file`
#[tokio::test]
#[ignore = "downloads the real files from videorc.com"]
async fn the_live_storage_has_every_file() {
    // Only its folder is used.
    let lab = Lab::new(&[], &[Mode::Serve]).await;
    let mut models = parse_manifest(MANIFEST).unwrap();
    for spec in &mut models {
        spec.platforms = vec![std::env::consts::OS.to_string()];
        // The largest first: it is the one that is cut.
        spec.files.sort_by_key(|file| std::cmp::Reverse(file.bytes));
    }
    assert!(!models.is_empty());
    let store = ModelStore::new(
        lab.root.clone(),
        None,
        models.clone(),
        |_| None,
        FIRST_RETRY_DELAY,
        Box::new(|_| {}),
    );
    for spec in &models {
        let folder = store.0.folder(spec);
        let part = part_path(&folder, &spec.files[0]);
        store.ensure(&spec.id).await.unwrap();
        tokio::time::timeout(Duration::from_secs(60), async {
            while size_of(&part).unwrap_or(0) == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("nothing came");
        let mut ended = {
            let jobs = lock(&store.0.jobs);
            let job = &jobs[&spec.id];
            let _ = job.cancel.send(true);
            job.ended.clone()
        };
        while ended.changed().await.is_ok() {}
        let had = size_of(&part).expect("the part stays");
        assert!(had < spec.files[0].bytes, "it was not cut");
        store.ensure(&spec.id).await.unwrap();
        tokio::time::timeout(Duration::from_secs(300), async {
            let mut ended = lock(&store.0.jobs)[&spec.id].ended.clone();
            while ended.changed().await.is_ok() {}
        })
        .await
        .expect("the download never ended");
        assert_eq!(store.0.status(spec), ModelStatus::Ready);
        println!("{} {}: cut at {had}, then ready", spec.id, spec.version);
    }
}
