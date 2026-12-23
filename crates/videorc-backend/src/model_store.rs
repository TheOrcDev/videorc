//! Plan 278 F3b: the model store. Models too large to ship are downloaded on
//! first use from our own release storage, checked against the SHA-256
//! compiled into the app, and kept in the app data folder under
//! `models/<id>/<version>/`.
//!
//! - `models.ensure` starts (or joins) the download and answers at once;
//!   progress and the end arrive as `models.changed`. A download that was cut
//!   goes on where it stopped (HTTP range).
//! - A file is under its own name only after its SHA-256 matched. Until then
//!   it is `<name>.part` beside it. A file that does not match is deleted at
//!   once, before anything is downloaded for it.
//! - `models.remove` ends a running download and deletes the model.
//! - A version older than the manifest's is deleted once the new one is ready.
//! - The state and its event never carry a path or a URL.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, RANGE};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use crate::protocol::{ModelFailure, ModelRow, ModelStatus, ModelsState};

pub const MODELS_CHANGED_EVENT: &str = "models.changed";

/// The models this build knows: what each is, and its exact bytes.
const MANIFEST: &str = include_str!("../models/manifest.json");
/// The storage's front: `<base>/<id>/<version>/<file>`, on the web host that
/// can be reached. The manifest's hashes hold whichever serves the file.
fn production_base_url() -> String {
    format!("{}/api/models", crate::web_host::active_origin())
}
/// Dev-only: a local fake storage (`pnpm smoke:camera-vision -- --models`).
/// Only a bare loopback origin, and never in a release build. It also adds
/// [`smoke_model`] to the list.
pub const BASE_URL_ENV: &str = "VIDEORC_MODELS_BASE_URL";

/// Room left free on top of the download itself.
const DISK_HEADROOM_BYTES: u64 = 64 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A connection that sends nothing for this long is cut.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Tries in a row that bring no new bytes before giving up.
const TRIES: u32 = 3;
const FIRST_RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelFile {
    name: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelSpec {
    id: String,
    version: String,
    name: String,
    used_by: String,
    /// `std::env::consts::OS` names; the model is unknown elsewhere.
    platforms: Vec<String>,
    files: Vec<ModelFile>,
}

impl ModelSpec {
    fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }
}

#[derive(Debug, Deserialize)]
struct Manifest {
    models: Vec<ModelSpec>,
}

/// A name that is safe as one folder or file and as one URL segment.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !name.ends_with('.')
        && !name.ends_with(".part")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn parse_manifest(json: &str) -> Result<Vec<ModelSpec>, String> {
    let manifest: Manifest = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let mut ids = HashSet::new();
    for spec in &manifest.models {
        let id = &spec.id;
        if !is_plain_name(id) || !is_plain_name(&spec.version) {
            return Err(format!("{id:?} has an unsafe id or version"));
        }
        if !ids.insert(id.clone()) {
            return Err(format!("{id} is listed twice"));
        }
        if spec.files.is_empty() {
            return Err(format!("{id} has no files"));
        }
        let mut names = HashSet::new();
        for file in &spec.files {
            if !is_plain_name(&file.name) || !names.insert(file.name.to_ascii_lowercase()) {
                return Err(format!("{id} has an unsafe or repeated file name"));
            }
            if file.bytes == 0 {
                return Err(format!("{id}/{} has no size", file.name));
            }
            let hash = &file.sha256;
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(format!("{id}/{} has no lower-case SHA-256", file.name));
            }
        }
    }
    Ok(manifest.models)
}

/// The smoke's model: byte `i` is `(i * 31 + i / 251) % 251`. The fake
/// storage makes the same bytes, so nothing large is committed.
#[cfg(any(debug_assertions, test))]
fn smoke_model() -> ModelSpec {
    ModelSpec {
        id: "smoke".to_string(),
        version: "2".to_string(),
        name: "Smoke model".to_string(),
        used_by: "The smoke".to_string(),
        platforms: vec![std::env::consts::OS.to_string()],
        files: vec![ModelFile {
            name: "smoke.bin".to_string(),
            bytes: SMOKE_BYTES,
            sha256: SMOKE_SHA256.to_string(),
        }],
    }
}
#[cfg(any(debug_assertions, test))]
const SMOKE_BYTES: u64 = 3_000_000;
#[cfg(any(debug_assertions, test))]
const SMOKE_SHA256: &str = "a7442243d3a67ff9d20f4823a6c1531e5426e3126cedbd4acd2365a5e1965c19";

/// The override a build honours for [`BASE_URL_ENV`].
fn resolve_base_url_override(
    dev_build: bool,
    value: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if !dev_build {
        return Err(format!("{BASE_URL_ENV} is refused in packaged builds"));
    }
    let url = reqwest::Url::parse(value)
        .map_err(|error| format!("{BASE_URL_ENV} is not a URL: {error}"))?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!(
            "{BASE_URL_ENV} must be a bare loopback origin such as http://127.0.0.1:4321"
        ));
    }
    Ok(Some(value.trim_end_matches('/').to_string()))
}

type Publish = Box<dyn Fn(ModelsState) + Send + Sync>;

struct Job {
    pct: u8,
    cancel: watch::Sender<bool>,
    /// Closed when the job has ended and touches no file any more.
    ended: watch::Receiver<()>,
}

struct Inner {
    root: PathBuf,
    /// The dev-only override; none is [`production_base_url`].
    base_url: Option<String>,
    models: Vec<ModelSpec>,
    /// `None` when it could not be built: a stand-in would not hold to HTTPS.
    client: Option<reqwest::Client>,
    available: fn(&Path) -> Option<u64>,
    retry_delay: Duration,
    publish: Publish,
    /// Held while the state is read and published, so events keep its order.
    publishing: Mutex<()>,
    jobs: Mutex<HashMap<String, Job>>,
    failed: Mutex<HashMap<String, ModelFailure>>,
    /// Models whose files were hashed in this process.
    verified: Mutex<HashSet<String>>,
    /// Held while a download starts and for the whole of a removal.
    gate: tokio::sync::Mutex<()>,
}

/// Cheap to clone; one per process.
#[derive(Clone)]
pub struct ModelStore(Arc<Inner>);

/// Why a download stopped before its files were ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Cancelled,
    /// Worth another try: the connection or the server may come back.
    Retry(ModelFailure),
    Failed(ModelFailure),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn disk_failure(error: &io::Error) -> ModelFailure {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => ModelFailure::DiskFull,
        _ => ModelFailure::Disk,
    }
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Resolves once `cancel` says so; never when its sender is gone.
async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    if cancel.wait_for(|cancel| *cancel).await.is_err() {
        std::future::pending::<()>().await;
    }
}

fn size_of(path: &Path) -> Option<u64> {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
}

impl ModelStore {
    /// The app's store: the compiled manifest, under `models/` beside the
    /// database.
    pub fn beside(database: &Path, publish: impl Fn(ModelsState) + Send + Sync + 'static) -> Self {
        let root = if database == Path::new(":memory:") {
            // A test's database has no folder: never one in the working folder.
            std::env::temp_dir().join(format!("videorc-models-{}", std::process::id()))
        } else {
            database.with_file_name("models")
        };
        let value = std::env::var(BASE_URL_ENV).ok();
        let override_url = resolve_base_url_override(cfg!(debug_assertions), value.as_deref())
            .unwrap_or_else(|why| {
                tracing::warn!("[models] {why}");
                None
            });
        let models = parse_manifest(MANIFEST).unwrap_or_else(|why| {
            // A test parses it, so a shipped build never gets here.
            tracing::error!("[models] the manifest did not read: {why}");
            Vec::new()
        });
        #[cfg(debug_assertions)]
        let models = {
            let mut models = models;
            if override_url.is_some() {
                models.push(smoke_model());
            }
            models
        };
        Self::new(
            root,
            override_url,
            models,
            crate::disk_space::available_bytes,
            FIRST_RETRY_DELAY,
            Box::new(publish),
        )
    }

    fn new(
        root: PathBuf,
        override_url: Option<String>,
        mut models: Vec<ModelSpec>,
        available: fn(&Path) -> Option<u64>,
        retry_delay: Duration,
        publish: Publish,
    ) -> Self {
        models.retain(|spec| spec.platforms.iter().any(|os| os == std::env::consts::OS));
        // The storage answers with a redirect to a signed link, so redirects
        // are followed, but never off HTTPS.
        let client = reqwest::Client::builder()
            .https_only(override_url.is_none())
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .build()
            .inspect_err(|error| tracing::error!("[models] no HTTP client: {error}"))
            .ok();
        Self(Arc::new(Inner {
            root,
            base_url: override_url,
            models,
            client,
            available,
            retry_delay,
            publish,
            publishing: Mutex::new(()),
            jobs: Mutex::default(),
            failed: Mutex::default(),
            verified: Mutex::default(),
            gate: tokio::sync::Mutex::new(()),
        }))
    }

    pub fn state(&self) -> ModelsState {
        ModelsState {
            models: self
                .0
                .models
                .iter()
                .map(|spec| ModelRow {
                    id: spec.id.clone(),
                    name: spec.name.clone(),
                    used_by: spec.used_by.clone(),
                    bytes: spec.bytes(),
                    status: self.0.status(spec),
                })
                .collect(),
        }
    }

    /// Starts the download of `id` unless it runs or the model is ready, and
    /// answers the state as it is now. `None` for a model this build does not
    /// have.
    pub async fn ensure(&self, id: &str) -> Option<ModelsState> {
        let spec = self.0.spec(id)?.clone();
        let _gate = self.0.gate.lock().await;
        if lock(&self.0.jobs).contains_key(id) {
            return Some(self.state());
        }
        lock(&self.0.failed).remove(id);
        if lock(&self.0.verified).contains(id) && self.0.on_disk(&spec) {
            return Some(self.state());
        }
        lock(&self.0.verified).remove(id);
        let (cancel, cancel_rx) = watch::channel(false);
        let (ended_tx, ended) = watch::channel(());
        lock(&self.0.jobs).insert(
            spec.id.clone(),
            Job {
                pct: 0,
                cancel,
                ended,
            },
        );
        self.0.publish();
        let inner = Arc::clone(&self.0);
        tokio::spawn(async move {
            let end = inner.run(&spec, cancel_rx).await;
            match end {
                Ok(()) => {
                    lock(&inner.verified).insert(spec.id.clone());
                }
                Err(Stop::Failed(reason) | Stop::Retry(reason)) => {
                    tracing::warn!(model = %spec.id, ?reason, "[models] download failed");
                    lock(&inner.failed).insert(spec.id.clone(), reason);
                }
                Err(Stop::Cancelled) => {}
            }
            lock(&inner.jobs).remove(&spec.id);
            inner.publish();
            drop(ended_tx);
        });
        Some(self.state())
    }

    /// Waits while `id` downloads.
    pub async fn settled(&self, id: &str) {
        let ended = lock(&self.0.jobs).get(id).map(|job| job.ended.clone());
        if let Some(mut ended) = ended {
            while ended.changed().await.is_ok() {}
        }
    }

    /// The folder of `id`'s files, once each is the file the manifest names;
    /// they are hashed once per process. A file that changed on disk is
    /// deleted, so the model reads as missing.
    pub async fn verified_folder(&self, id: &str) -> Option<PathBuf> {
        let spec = self.0.spec(id)?;
        let folder = self.0.folder(spec);
        if self.0.status(spec) != ModelStatus::Ready {
            return None;
        }
        if lock(&self.0.verified).contains(id) {
            return Some(folder);
        }
        let _gate = self.0.gate.lock().await;
        // A download or a removal may have come first.
        if self.0.status(spec) != ModelStatus::Ready {
            return None;
        }
        for file in &spec.files {
            let path = folder.join(&file.name);
            match self.0.hash_matches(&path, file).await {
                Ok(true) => {}
                Ok(false) => {
                    tracing::warn!(model = %spec.id, "[models] a file changed on disk: deleted");
                    let _ = tokio::fs::remove_file(&path).await;
                    self.0.publish();
                    return None;
                }
                Err(_) => return None,
            }
        }
        lock(&self.0.verified).insert(spec.id.clone());
        Some(folder)
    }

    /// Ends a running download of `id` and deletes the model. `None` for a
    /// model this build does not have.
    pub async fn remove(&self, id: &str) -> Option<io::Result<ModelsState>> {
        let spec = self.0.spec(id)?;
        let _gate = self.0.gate.lock().await;
        let ended = lock(&self.0.jobs).get(id).map(|job| {
            let _ = job.cancel.send(true);
            job.ended.clone()
        });
        if let Some(mut ended) = ended {
            while ended.changed().await.is_ok() {}
        }
        lock(&self.0.verified).remove(id);
        lock(&self.0.failed).remove(id);
        let folder = self.0.root.join(&spec.id);
        let removed = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(folder))
            .await
            .unwrap_or_else(|error| Err(io::Error::other(error)));
        self.0.publish();
        Some(match removed {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(self.state()),
        })
    }
}

impl Inner {
    fn spec(&self, id: &str) -> Option<&ModelSpec> {
        self.models.iter().find(|spec| spec.id == id)
    }

    fn folder(&self, spec: &ModelSpec) -> PathBuf {
        self.root.join(&spec.id).join(&spec.version)
    }

    fn on_disk(&self, spec: &ModelSpec) -> bool {
        let folder = self.folder(spec);
        spec.files
            .iter()
            .all(|file| size_of(&folder.join(&file.name)) == Some(file.bytes))
    }

    fn status(&self, spec: &ModelSpec) -> ModelStatus {
        if let Some(job) = lock(&self.jobs).get(&spec.id) {
            return ModelStatus::Downloading { pct: job.pct };
        }
        if let Some(reason) = lock(&self.failed).get(&spec.id) {
            return ModelStatus::Failed { reason: *reason };
        }
        if self.on_disk(spec) {
            ModelStatus::Ready
        } else {
            ModelStatus::Missing
        }
    }

    fn publish(self: &Arc<Self>) {
        let _order = lock(&self.publishing);
        (self.publish)(ModelStore(Arc::clone(self)).state());
    }

    fn progress(self: &Arc<Self>, spec: &ModelSpec, done: u64) {
        let pct = (done.saturating_mul(100) / spec.bytes().max(1)).min(99) as u8;
        let changed = lock(&self.jobs)
            .get_mut(&spec.id)
            .is_some_and(|job| std::mem::replace(&mut job.pct, pct) != pct);
        if changed {
            self.publish();
        }
    }

    /// Every file of `spec`, checked and under its own name.
    async fn run(
        self: &Arc<Self>,
        spec: &ModelSpec,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<(), Stop> {
        let folder = self.folder(spec);
        tokio::fs::create_dir_all(&folder)
            .await
            .map_err(|error| Stop::Failed(disk_failure(&error)))?;
        let mut missing = Vec::new();
        let mut done = 0;
        for file in &spec.files {
            let path = folder.join(&file.name);
            if size_of(&path) == Some(file.bytes) && self.hash_matches(&path, file).await? {
                done += file.bytes;
                continue;
            }
            // Gone before anything else can end this run: the state only
            // checks sizes, so a changed file left here would read as ready.
            delete(&path).await?;
            let part = part_path(&folder, file);
            if size_of(&part).is_some_and(|have| have > file.bytes) {
                delete(&part).await?;
            }
            missing.push(file);
        }
        let wanted: u64 = missing
            .iter()
            .map(|file| {
                let have = size_of(&part_path(&folder, file)).unwrap_or(0);
                file.bytes.saturating_sub(have)
            })
            .sum();
        if wanted > 0
            && (self.available)(&folder)
                .is_some_and(|free| free < wanted.saturating_add(DISK_HEADROOM_BYTES))
        {
            return Err(Stop::Failed(ModelFailure::DiskFull));
        }
        for file in missing {
            if *cancel.borrow() {
                return Err(Stop::Cancelled);
            }
            self.fetch(spec, file, &folder, done, &mut cancel).await?;
            done += file.bytes;
        }
        self.delete_other_versions(spec).await;
        Ok(())
    }

    /// One file, over as many connections as it takes while each brings
    /// something new, then its SHA-256, then its own name.
    async fn fetch(
        self: &Arc<Self>,
        spec: &ModelSpec,
        file: &ModelFile,
        folder: &Path,
        before: u64,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), Stop> {
        let part = part_path(folder, file);
        let mut failures = 0;
        loop {
            let had = size_of(&part).unwrap_or(0);
            match self.connect_once(spec, file, &part, before, cancel).await {
                Ok(()) => break,
                Err(Stop::Retry(reason)) => {
                    if size_of(&part).unwrap_or(0) > had {
                        failures = 0;
                    } else {
                        failures += 1;
                    }
                    if failures >= TRIES {
                        return Err(Stop::Failed(reason));
                    }
                    tokio::select! {
                        () = tokio::time::sleep(self.retry_delay * failures.max(1)) => {}
                        () = cancelled(cancel) => return Err(Stop::Cancelled),
                    }
                }
                Err(stop) => return Err(stop),
            }
        }
        if !self.hash_matches(&part, file).await? {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(Stop::Failed(ModelFailure::Checksum));
        }
        if *cancel.borrow() {
            return Err(Stop::Cancelled);
        }
        crate::atomic_file::replace_file(&part, &folder.join(&file.name))
            .map_err(|error| Stop::Failed(disk_failure(&error)))
    }

    /// One request, writing what arrives after what `part` holds. `Ok` when
    /// `part` has the file's size.
    async fn connect_once(
        self: &Arc<Self>,
        spec: &ModelSpec,
        file: &ModelFile,
        part: &Path,
        before: u64,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), Stop> {
        let disk = |error: io::Error| Stop::Failed(disk_failure(&error));
        let mut have = size_of(part).unwrap_or(0);
        if have == file.bytes {
            return Ok(());
        }
        let url = format!(
            "{}/{}/{}/{}",
            self.base_url.clone().unwrap_or_else(production_base_url),
            spec.id,
            spec.version,
            file.name
        );
        let client = self
            .client
            .as_ref()
            .ok_or(Stop::Failed(ModelFailure::Offline))?;
        let mut request = client.get(url);
        if have > 0 {
            request = request.header(RANGE, format!("bytes={have}-"));
        }
        let mut response = tokio::select! {
            answer = request.send() => {
                // reqwest's error names the URL: it stays out of the log.
                answer.map_err(|_| Stop::Retry(ModelFailure::Offline))?
            }
            () = cancelled(cancel) => return Err(Stop::Cancelled),
        };
        match response.status() {
            StatusCode::OK => have = 0,
            StatusCode::PARTIAL_CONTENT
                if have > 0
                    && response
                        .headers()
                        .get(CONTENT_RANGE)
                        .and_then(|range| range.to_str().ok())
                        .is_some_and(|range| range.starts_with(&format!("bytes {have}-"))) => {}
            StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE => {
                // Not the rest of what we have: start this file again.
                let _ = tokio::fs::remove_file(part).await;
                return Err(Stop::Retry(ModelFailure::Server));
            }
            status if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
                return Err(Stop::Retry(ModelFailure::Server));
            }
            _ => return Err(Stop::Failed(ModelFailure::Server)),
        }
        let mut out = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(have > 0)
            .truncate(have == 0)
            .open(part)
            .await
            .map_err(disk)?;
        let end = loop {
            let chunk = tokio::select! {
                chunk = response.chunk() => chunk,
                () = cancelled(cancel) => break Err(Stop::Cancelled),
            };
            match chunk {
                Ok(Some(bytes)) => {
                    have += bytes.len() as u64;
                    if have > file.bytes {
                        break Err(Stop::Failed(ModelFailure::Checksum));
                    }
                    if let Err(error) = out.write_all(&bytes).await {
                        break Err(disk(error));
                    }
                    self.progress(spec, before + have);
                }
                Ok(None) if have == file.bytes => break Ok(()),
                // Cut short: what arrived stays for the next try.
                Ok(None) | Err(_) => break Err(Stop::Retry(ModelFailure::Offline)),
            }
        };
        let flushed = match out.flush().await {
            Ok(()) => out.sync_all().await,
            Err(error) => Err(error),
        };
        drop(out);
        if end == Err(Stop::Failed(ModelFailure::Checksum)) {
            let _ = tokio::fs::remove_file(part).await;
        }
        end?;
        flushed.map_err(disk)
    }

    async fn hash_matches(&self, path: &Path, file: &ModelFile) -> Result<bool, Stop> {
        let path = path.to_path_buf();
        let hash = tokio::task::spawn_blocking(move || hash_file(&path))
            .await
            .unwrap_or_else(|error| Err(io::Error::other(error)))
            .map_err(|error| Stop::Failed(disk_failure(&error)))?;
        Ok(hash == file.sha256)
    }

    /// Only inside this model's own folder, and only once its files are
    /// ready. What can't be deleted now is tried again after the next
    /// download.
    async fn delete_other_versions(&self, spec: &ModelSpec) {
        let folder = self.root.join(&spec.id);
        let current = spec.version.clone();
        let _ = tokio::task::spawn_blocking(move || {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if entry.file_name() != current.as_str()
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && let Err(error) = std::fs::remove_dir_all(entry.path())
                {
                    tracing::warn!("[models] an old version stayed: {}", error.kind());
                }
            }
        })
        .await;
    }
}

/// Deletes `path`; one that is not there is fine.
async fn delete(path: &Path) -> Result<(), Stop> {
    match tokio::fs::remove_file(path).await {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(Stop::Failed(disk_failure(&error)))
        }
        _ => Ok(()),
    }
}

fn part_path(folder: &Path, file: &ModelFile) -> PathBuf {
    folder.join(format!("{}.part", file.name))
}

#[cfg(test)]
mod tests;
