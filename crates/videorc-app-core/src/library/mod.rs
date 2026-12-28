//! The Library (plan 260 S1.6f, from `videorc-rust`'s plan 220 S3.7a):
//! every recording, as `use-studio.tsx` keeps the renderer's `sessions` state
//! and the Library tab acts on it.
//!
//! - **The list** is the backend's (`sessions.list`, 50 a page, and
//!   `sessions.storage`), read again when the backend connects, when a
//!   capture starts or ends (`recording.status`: the live row shows at once,
//!   the finished one settles), after a quality event, a saved clip, and
//!   after each of the page's own changes. Deletions a crash left half-done
//!   are finished first (`sessions.delete.pending`). Reading again keeps
//!   what Load more brought in: it reads as far down as the page had come.
//! - **Rows follow `recording.finalization`**: the export's progress, the
//!   MP4 and its size are patched in place; a finished take not loaded yet
//!   reads the list again, and the totals are read again at its end. A page
//!   that was in flight while events arrived takes them on its answer
//!   ([`view::FinalizationJournal`]).
//! - **The page's actions** are requests by name ([`LibraryBackend`]):
//!   rename, duplicate, import, the MP4 export, the quality check, its
//!   repair and restore, and the markers. These methods are the backend's
//!   but not in Electron's typed `BackendRpcMethodMap`, so they go by name.
//!   Delete is the two-phase operation main runs: the backend names the
//!   files, they move to the Trash ([`LibraryFiles`], which the GPUI app's
//!   desktop layer implements, S2.6a), and it completes.
//! - **Posters** come from the backend's loopback server
//!   (`/sessions/{id}/poster?token=`), with one `sessions.poster` backfill
//!   for an older recording that has none yet, in one app-wide cache the
//!   Library and Clean cut share ([`posters`]).
//!
//! Its words are [`copy`], its pure logic [`view`], the page as one value
//! [`page`] and the Markers dialog [`markers`]. The Cloud tab (Local |
//! Cloud) is [`cloud`] with its local program archive [`cloud_archive`]
//! and a take's separate files [`cloud_takes`] (behind a trait for S1.6d),
//! and noise cleanup's row control [`noise`]. The player is [`player`],
//! on the backend's `playback.*` methods (S1.7b).

pub mod cloud;
pub mod cloud_archive;
pub mod cloud_iso;
pub mod cloud_markers;
pub mod cloud_takes;
pub mod copy;
pub mod markers;
pub mod noise;
pub mod page;
pub mod player;
pub mod posters;
pub mod view;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use videorc_protocol::repair::GateStatus;
use videorc_protocol::{
    CleanCutJob, CleanCutJobState, NoiseCleanupJob, RecordingFinalizationState, RecordingState,
    SessionListItem, SessionListPage, SessionLogEntry, SessionLogsPage,
};

use crate::client::{BackendClient, BackendEvent, RpcError};
use markers::SessionMarker;
use view::FinalizationJournal;

/// `SESSION_LIST_PAGE_LIMIT`.
pub const PAGE_LIMIT: usize = 50;

/// The most the backend answers in one page (`list_session_items_page`): what
/// a refresh asks for when more than a page is loaded.
const PAGE_MAX: usize = 200;

/// The marker events the Markers dialog follows.
pub const MARKER_CREATED_EVENT: &str = "session.marker.created";
pub const MARKER_CHANGED_EVENT: &str = "session.marker.changed";
/// A saved clip lands in the Library.
pub const REPLAY_SAVED_EVENT: &str = "replay.saved";
/// A Clean cut job moved (`cleanCut.status`): the row's chip, its file
/// holds, and Make a clean cut… / Review clean cut in its ⋯ menu.
pub const CLEAN_CUT_STATUS_EVENT: &str = "cleanCut.status";
/// `cleanCut.list`: every Clean cut job; it takes no parameters.
pub const CLEAN_CUT_LIST: &str = "cleanCut.list";

/// The events the Library reads beyond the Studio's (the client's include
/// list adds them): the markers, noise cleanup's and Clean cut's jobs, the
/// Cloud tab's downloads and its separate files' imports.
pub const LIBRARY_EVENTS: [&str; 6] = [
    MARKER_CREATED_EVENT,
    MARKER_CHANGED_EVENT,
    noise::STATUS_EVENT,
    CLEAN_CUT_STATUS_EVENT,
    cloud::CLOUD_DOWNLOAD_EVENT,
    cloud_iso::IMPORT_EVENT,
];

/// What the Library tells the window beyond the page (behind the bell, or
/// a toast).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryNotice {
    /// "Noise cleanup complete", once per job.
    NoiseCleanupCompleted(noise::CompletedNotice),
    /// A cloud download failed, or finished while no Cloud tab was open.
    CloudDownload(cloud::CloudDownloadNotice),
}

/// The backend, as the Library asks it: one request by name.
pub trait LibraryBackend: Send + Sync + 'static {
    fn library_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send;
}

impl LibraryBackend for BackendClient {
    async fn library_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.request(method, params).await
    }
}

/// The files half of a delete: main's `trashSessionDeletion`.
pub trait LibraryFiles: Send + Sync + 'static {
    fn trash_session_deletion(
        &self,
        operation_id: &str,
    ) -> impl Future<Output = Result<TrashOutcome, String>> + Send;
}

/// What moving a deletion's files to the Trash did (`TrashSessionDeletionResult`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrashOutcome {
    pub deleted: bool,
    pub failed_count: usize,
    /// The session the deletion was for.
    pub session_id: String,
}

/// The poster's largest picture and how long its read may take
/// (`chat/images`' loopback limits in `videorc-rust`).
const POSTER_MAX_BYTES: usize = 2 * 1024 * 1024;
const POSTER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(4);

/// What the Library holds, as the page reads it.
#[derive(Debug, Clone, Default)]
pub struct LibraryData {
    pub sessions: Vec<SessionListItem>,
    pub next_cursor: Option<String>,
    /// `sessions.storage`: the count and the bytes; `None` before the first
    /// page (they ride with it).
    pub totals: Option<(i64, i64)>,
    pub loading_more: bool,
    /// The first page arrived.
    pub loaded: bool,
    /// The backend is connected (`wsStatus === 'connected'`).
    pub online: bool,
    /// The logs of the rows that may be a refused Record (`mayBeStartFailed`).
    pub logs: BTreeMap<String, Vec<SessionLogEntry>>,
    /// The loopback server's port and the Studio's token, for posters.
    pub server: Option<(u16, String)>,
    /// A marker of this session changed (its count goes up each time).
    pub marker_changes: BTreeMap<String, u64>,
    /// Every noise cleanup job the window has heard.
    pub noise_jobs: Vec<NoiseCleanupJob>,
    /// Every Clean cut job the window has heard (`cleanCut.list`, then
    /// `cleanCut.status`), newest first.
    pub clean_cuts: Vec<CleanCutJob>,
    /// The Cloud tab's downloads, kept for the life of the window.
    pub cloud_downloads: cloud::CloudDownloads,
    /// Cloud -> Separate files: each asked show's takes (`cloud.iso.status`).
    pub cloud_iso_by_show: BTreeMap<String, Vec<crate::guests::iso::IsoParsedTake>>,
    /// When the shows were last asked (a file's retention is read against it).
    pub cloud_iso_checked_ms: i64,
    /// This computer's import journal (`cloud.iso.imports`).
    pub cloud_iso_journals: Vec<crate::guests::iso::IsoImportJournal>,
    /// Each take's import, by take id (the journal, then the events).
    pub cloud_iso_imports: crate::guests::iso::IsoImports,
}

impl LibraryData {
    /// The facts the page view reads.
    pub fn facts(&self) -> page::DataFacts<'_> {
        page::DataFacts {
            sessions: &self.sessions,
            has_more: self.next_cursor.is_some(),
            loading_more: self.loading_more,
            loaded: self.loaded,
            online: self.online,
            totals: self.totals,
            logs: &self.logs,
        }
    }

    /// How many more rows a list read again needs before it can replace the
    /// loaded one: the loaded rows it has not come to yet.
    fn still_to_read(&self, read: &SessionListPage) -> usize {
        let (Some(end), true) = (read.items.last(), read.next_cursor.is_some()) else {
            return 0;
        };
        // The backend's order: by start, then by id, the newest first.
        let seen: BTreeSet<&str> = read.items.iter().map(|row| row.id.as_str()).collect();
        let older = self
            .sessions
            .iter()
            .filter(|row| (&row.started_at, &row.id) < (&end.started_at, &end.id))
            .filter(|row| !seen.contains(row.id.as_str()))
            .count();
        // A list that was there to its end stays so, also when an import went
        // in below its last row.
        if older == 0 && !self.sessions.is_empty() && self.next_cursor.is_none() {
            return PAGE_LIMIT;
        }
        older
    }
}

/// A delete's answer for one recording (`SessionDeletionOperation`).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeletionOperation {
    operation_id: String,
    #[serde(default)]
    path_count: usize,
    #[serde(default)]
    blocked_path_count: usize,
}

/// Why a delete kept some recordings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteError {
    Rpc(RpcError),
    /// Some files could not move: their recordings were kept.
    FilesKept(String),
}

/// `FileAssessment`, the quality check's answer.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assessment {
    #[serde(default)]
    pub issues: Vec<Value>,
    #[serde(default)]
    pub reasons: Vec<String>,
    #[serde(default)]
    pub repairable: bool,
    #[serde(default)]
    pub has_backup: bool,
}

impl Assessment {
    /// The first reason, or the first issue's kind.
    pub fn first_reason(&self) -> Option<String> {
        self.reasons.first().cloned().or_else(|| {
            self.issues
                .first()
                .and_then(|issue| issue.get("kind"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
    }
}

#[derive(Default)]
struct Inner {
    journal: FinalizationJournal,
    /// The last recording state and session (`previousState`).
    last_state: Option<(RecordingState, Option<String>)>,
    logs_asked: BTreeSet<String>,
    noise: noise::NoiseJobs,
}

/// The Library's data and its requests.
pub struct Library<B: LibraryBackend, F: LibraryFiles> {
    backend: Arc<B>,
    files: Arc<F>,
    data: watch::Sender<LibraryData>,
    inner: Mutex<Inner>,
    /// The latest refresh; an older one's answers are dropped.
    refresh_token: AtomicU64,
    totals_read: AtomicU64,
    marker_sequence: AtomicU64,
    cloud_downloads: Mutex<cloud::CloudDownloadsStore>,
    notices: broadcast::Sender<LibraryNotice>,
}

fn read<T: serde::de::DeserializeOwned>(method: &str, value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value)
        .map_err(|error| RpcError::new(method, "bad-response", error.to_string()))
}

impl<B: LibraryBackend, F: LibraryFiles> Library<B, F> {
    pub fn new(backend: Arc<B>, files: Arc<F>) -> Self {
        Self {
            backend,
            files,
            data: watch::Sender::new(LibraryData::default()),
            inner: Mutex::new(Inner::default()),
            refresh_token: AtomicU64::new(0),
            totals_read: AtomicU64::new(0),
            marker_sequence: AtomicU64::new(0),
            cloud_downloads: Mutex::new(cloud::CloudDownloadsStore::default()),
            notices: broadcast::channel(16).0,
        }
    }

    /// What the Library tells the window beyond the page.
    pub fn notices(&self) -> broadcast::Receiver<LibraryNotice> {
        self.notices.subscribe()
    }

    fn notify(&self, notice: LibraryNotice) {
        // Nobody listening is fine: the page still shows the state.
        let _ = self.notices.send(notice);
    }

    fn publish_noise_jobs(&self) {
        let jobs = self.lock().noise.jobs().to_vec();
        self.data.send_if_modified(|data| {
            let changed = data.noise_jobs != jobs;
            data.noise_jobs = jobs;
            changed
        });
    }

    fn publish_cloud_downloads(&self) {
        let downloads = self
            .cloud_downloads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .downloads()
            .clone();
        self.data.send_if_modified(|data| {
            let changed = data.cloud_downloads != downloads;
            data.cloud_downloads = downloads;
            changed
        });
    }

    /// `noiseCleanup.list`: replaces the jobs (on connect and after a lag).
    pub async fn refresh_noise_jobs(&self) -> Result<(), RpcError> {
        let jobs = noise::list_jobs(self.backend.as_ref()).await?;
        self.lock().noise.replace(jobs);
        self.publish_noise_jobs();
        Ok(())
    }

    /// `cleanCut.list`: replaces the Clean cut jobs (on connect and after a
    /// lag).
    pub async fn refresh_clean_cuts(&self) -> Result<(), RpcError> {
        let answer = self
            .backend
            .library_request(CLEAN_CUT_LIST, Value::Null)
            .await?;
        let jobs: Vec<CleanCutJob> = serde_json::from_value(answer)
            .map_err(|error| RpcError::new(CLEAN_CUT_LIST, "invalid_result", error.to_string()))?;
        self.data.send_if_modified(|data| {
            let changed = data.clean_cuts != jobs;
            data.clean_cuts = jobs;
            changed
        });
        Ok(())
    }

    /// `cleanCut.status`: the job takes its place (a stale update never
    /// replaces a newer one). A finished cut adds its copy to the list.
    fn clean_cut_event(self: &Arc<Self>, job: CleanCutJob) {
        let finished = job.state == CleanCutJobState::Completed;
        let mut landed = false;
        self.data.send_if_modified(|data| {
            let next = crate::buddy::clean_cut_view::upsert_job(&data.clean_cuts, job);
            let changed = data.clean_cuts != next;
            data.clean_cuts = next;
            landed = changed;
            changed
        });
        if finished && landed {
            self.spawn_refresh();
        }
    }

    /// "Reduce noise" or "Retry cleanup".
    pub async fn start_noise_cleanup(&self, session_id: &str) -> Result<NoiseCleanupJob, RpcError> {
        let job = noise::start_job(self.backend.as_ref(), session_id).await?;
        self.lock().noise.answered(job.clone());
        self.publish_noise_jobs();
        Ok(job)
    }

    /// "Cancel cleanup": the answer says whether it stopped yet.
    pub async fn cancel_noise_cleanup(&self, job_id: &str) -> Result<NoiseCleanupJob, RpcError> {
        let job = noise::cancel_job(self.backend.as_ref(), job_id).await?;
        self.lock().noise.answered(job.clone());
        self.publish_noise_jobs();
        Ok(job)
    }

    /// `cloud.recordings.downloads`: the jobs this window may have missed.
    pub async fn reconcile_cloud_downloads(&self) {
        cloud::reconcile_cloud_downloads(self.backend.as_ref(), &self.cloud_downloads).await;
        self.publish_cloud_downloads();
    }

    /// Download on a cloud recording's row.
    pub async fn start_cloud_download(
        &self,
        recording_id: &str,
        output_directory_capability: Option<&str>,
    ) -> Result<(), cloud::CloudDownloadRefusal> {
        let started = cloud::start_cloud_download(
            self.backend.as_ref(),
            &self.cloud_downloads,
            recording_id,
            output_directory_capability,
        )
        .await;
        self.publish_cloud_downloads();
        started
    }

    /// Cancel on a downloading row.
    pub async fn cancel_cloud_download(&self, job_id: &str) -> Result<(), RpcError> {
        let cancelled =
            cloud::cancel_cloud_download(self.backend.as_ref(), &self.cloud_downloads, job_id)
                .await;
        self.publish_cloud_downloads();
        cancelled
    }

    /// A Cloud tab opened (`true`) or closed: while one shows, a finished
    /// download is the row's news, not the bell's.
    pub fn cloud_view_shown(&self, shown: bool) {
        let mut store = self
            .cloud_downloads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if shown {
            store.hold_view();
        } else {
            store.release_view();
        }
    }

    /// Cloud -> Separate files: asks each show (`cloud.iso.status`, one
    /// call per show). A show that can't answer simply has none here; a take
    /// this computer imported from still shows through the journal.
    pub async fn load_cloud_iso_shows(&self, show_ids: &[String], now_ms: i64) {
        let mut by_show = BTreeMap::new();
        for show_id in show_ids {
            let takes = match self
                .backend
                .library_request(cloud_iso::STATUS, json!({ "showId": show_id }))
                .await
                .and_then(|value| read::<crate::guests::iso::IsoAnswer>(cloud_iso::STATUS, value))
            {
                Ok(answer) => crate::guests::iso::iso_parsed_takes(answer.iso.as_ref()),
                Err(_) => Vec::new(),
            };
            by_show.insert(show_id.clone(), takes);
        }
        self.data.send_modify(|data| {
            data.cloud_iso_by_show = by_show;
            data.cloud_iso_checked_ms = now_ms;
        });
    }

    /// `cloud.iso.imports`: the journal, the truth for each file. A failed
    /// read keeps what the rows had; the next ready or lag tries again.
    pub async fn reconcile_cloud_iso_imports(&self) {
        let Ok(journals) = self
            .backend
            .library_request(cloud_iso::IMPORTS, json!({}))
            .await
            .and_then(|value| {
                read::<Vec<crate::guests::iso::IsoImportJournal>>(cloud_iso::IMPORTS, value)
            })
        else {
            return;
        };
        self.data.send_modify(|data| {
            data.cloud_iso_imports =
                crate::guests::iso::iso_imports_from_journal(&data.cloud_iso_imports, &journals);
            data.cloud_iso_journals = journals;
        });
    }

    /// Import separate files: one backend job per take, its files reporting
    /// through `cloud.iso.import` events. Output's folder, when one is
    /// chosen, arrives as its capability.
    pub async fn start_cloud_iso_import(
        &self,
        show_id: &str,
        take_id: &str,
        output_directory_capability: Option<&str>,
    ) -> Result<(), RpcError> {
        self.data.send_modify(|data| {
            data.cloud_iso_imports =
                crate::guests::iso::iso_import_starting(&data.cloud_iso_imports, take_id);
        });
        let answer = self
            .backend
            .library_request(
                cloud_iso::IMPORT,
                cloud_iso::import_params(show_id, take_id, output_directory_capability),
            )
            .await;
        let job_id = answer.as_ref().ok().and_then(|value| {
            value
                .get("jobId")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        self.data.send_modify(|data| {
            data.cloud_iso_imports = crate::guests::iso::iso_import_answered(
                &data.cloud_iso_imports,
                take_id,
                job_id.as_deref(),
            );
        });
        answer.map(drop)
    }

    /// An import that could not start (a folder that can't be used): the
    /// take's Import comes back.
    pub fn cloud_iso_import_not_started(&self, take_id: &str) {
        self.data.send_modify(|data| {
            data.cloud_iso_imports =
                crate::guests::iso::iso_import_answered(&data.cloud_iso_imports, take_id, None);
        });
    }

    /// Cancel on a running import, then the journal again.
    pub async fn cancel_cloud_iso_import(&self, job_id: &str) -> Result<(), RpcError> {
        self.backend
            .library_request(cloud_iso::CANCEL_IMPORT, json!({ "jobId": job_id }))
            .await?;
        self.reconcile_cloud_iso_imports().await;
        Ok(())
    }

    fn spawn_side_reads(self: &Arc<Self>) {
        let library = self.clone();
        tokio::spawn(async move {
            let _ = library.refresh_noise_jobs().await;
            let _ = library.refresh_clean_cuts().await;
            library.reconcile_cloud_downloads().await;
            library.reconcile_cloud_iso_imports().await;
        });
    }

    pub fn watch(&self) -> watch::Receiver<LibraryData> {
        self.data.subscribe()
    }

    pub fn data(&self) -> LibraryData {
        self.data.borrow().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.backend.library_request(method, params).await
    }

    /// `resumePendingSessionDeletions`: a deletion a crash left half-done
    /// moves its files now; one that still fails stays for the next read.
    async fn resume_pending_deletions(&self) {
        let Ok(answer) = self.request("sessions.delete.pending", Value::Null).await else {
            return;
        };
        let operations: Vec<DeletionOperation> =
            read("sessions.delete.pending", answer).unwrap_or_default();
        for operation in operations {
            let _ = self
                .files
                .trash_session_deletion(&operation.operation_id)
                .await;
        }
    }

    async fn list_page(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<SessionListPage, RpcError> {
        let params = match cursor {
            Some(cursor) => json!({ "cursor": cursor, "limit": limit }),
            None => json!({ "limit": limit }),
        };
        read(
            "sessions.list",
            self.request("sessions.list", params).await?,
        )
    }

    /// `refreshSessions`: the list and the totals, the newest read winning.
    /// It reads as far down as the page had loaded (the first page, at
    /// first), so the rows Load more brought in stay.
    pub async fn refresh(&self) -> Result<(), RpcError> {
        let token = self.refresh_token.fetch_add(1, Ordering::SeqCst) + 1;
        let checkpoint = self.lock().journal.checkpoint();
        self.resume_pending_deletions().await;
        let loaded = self.data.borrow().sessions.len();
        let list = self.list_page(None, loaded.clamp(PAGE_LIMIT, PAGE_MAX));
        let totals = self.request("sessions.storage", Value::Null);
        let (list, totals) = tokio::join!(list, totals);
        let mut list = list?;
        let totals = read_totals(&totals?);
        loop {
            // Asked and answered in one step: Load more may add its page
            // while this one is read, and those rows stay too.
            let mut missing = 0;
            let mut newest = true;
            self.data.send_if_modified(|data| {
                newest = self.refresh_token.load(Ordering::SeqCst) == token;
                missing = data.still_to_read(&list);
                if !newest || missing > 0 {
                    return false;
                }
                let mut rows = std::mem::take(&mut list.items);
                let mut inner = self.lock();
                inner.journal.reconcile(&mut rows, checkpoint);
                // A refused row's logs go when the row leaves the list: kept,
                // every failed take's logs stayed for the life of the app.
                let listed: BTreeSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
                inner.logs_asked.retain(|id| listed.contains(id.as_str()));
                data.logs.retain(|id, _| listed.contains(id.as_str()));
                data.sessions = rows;
                data.next_cursor = list.next_cursor.take();
                data.totals = totals.or(data.totals);
                data.loaded = true;
                true
            });
            if !newest {
                return Ok(());
            }
            if missing == 0 {
                break;
            }
            let next = self
                .list_page(list.next_cursor.as_deref(), missing.min(PAGE_MAX))
                .await?;
            list.items.extend(next.items);
            list.next_cursor = next.next_cursor;
        }
        self.load_start_failed_logs().await;
        Ok(())
    }

    /// `loadMoreSessions`: the next page, appended once.
    pub async fn load_more(&self) -> Result<(), RpcError> {
        // Asked and taken in one step: two presses at once load one page.
        let mut free = false;
        self.data.send_if_modified(|data| {
            free = !data.loading_more && data.next_cursor.is_some();
            data.loading_more |= free;
            free
        });
        if !free {
            return Ok(());
        }
        loop {
            let Some(cursor) = self.data.borrow().next_cursor.clone() else {
                break;
            };
            let checkpoint = self.lock().journal.checkpoint();
            let page = match self.list_page(Some(&cursor), PAGE_LIMIT).await {
                Ok(page) => page,
                Err(error) => {
                    self.data.send_modify(|data| data.loading_more = false);
                    return Err(error);
                }
            };
            // A refresh meanwhile may have moved the end of the list: then
            // the next page is the one after its new end.
            let mut next = false;
            self.data.send_if_modified(|data| {
                next = data.next_cursor.as_ref() == Some(&cursor);
                if next {
                    let mut rows = page.items;
                    self.lock().journal.reconcile(&mut rows, checkpoint);
                    let seen: BTreeSet<String> =
                        data.sessions.iter().map(|s| s.id.clone()).collect();
                    data.sessions
                        .extend(rows.into_iter().filter(|row| !seen.contains(&row.id)));
                    data.next_cursor = page.next_cursor;
                    data.loading_more = false;
                }
                next
            });
            if next {
                self.load_start_failed_logs().await;
                return Ok(());
            }
        }
        // A refresh meanwhile read to the end: there is nothing older left.
        self.data
            .send_if_modified(|data| std::mem::take(&mut data.loading_more));
        Ok(())
    }

    /// A failed row with no file reads its logs once, to say whether Record
    /// was refused before anything was written.
    async fn load_start_failed_logs(&self) {
        let wanted: Vec<String> = {
            let data = self.data.borrow();
            let mut inner = self.lock();
            data.sessions
                .iter()
                .filter(|session| view::may_be_start_failed(session))
                .filter(|session| inner.logs_asked.insert(session.id.clone()))
                .map(|session| session.id.clone())
                .collect()
        };
        for session_id in wanted {
            let answer = self
                .request(
                    "sessions.logs.list",
                    json!({ "sessionId": session_id, "limit": 200 }),
                )
                .await;
            if let Ok(page) =
                answer.and_then(|value| read::<SessionLogsPage>("sessions.logs.list", value))
            {
                self.data.send_modify(|data| {
                    data.logs.insert(session_id.clone(), page.entries);
                });
            }
        }
    }

    async fn reread_totals(&self) {
        let read_id = self.totals_read.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(value) = self.request("sessions.storage", Value::Null).await
            && self.totals_read.load(Ordering::SeqCst) == read_id
            && let Some(totals) = read_totals(&value)
        {
            self.data.send_modify(|data| data.totals = Some(totals));
        }
    }

    /// `renameSession`.
    pub async fn rename(&self, session_id: &str, title: &str) -> Result<(), RpcError> {
        self.request(
            "sessions.rename",
            json!({ "sessionId": session_id, "title": title }),
        )
        .await?;
        let _ = self.refresh().await;
        Ok(())
    }

    /// `duplicateSession`: the copy's id.
    pub async fn duplicate(&self, session_id: &str) -> Result<Option<String>, RpcError> {
        let answer = self
            .request("sessions.duplicate", json!({ "sessionId": session_id }))
            .await?;
        let _ = self.refresh().await;
        Ok(session_id_of(&answer))
    }

    /// `importRecording`'s request: the picked file and, when one is chosen,
    /// the output folder; the new row's id.
    pub async fn import(
        &self,
        source_capability: &str,
        output_directory_capability: Option<&str>,
    ) -> Result<Option<String>, RpcError> {
        let mut params = json!({ "sourceCapability": source_capability });
        if let Some(output) = output_directory_capability {
            params["outputDirectoryCapability"] = json!(output);
        }
        let answer = self.request("sessions.import", params).await?;
        let _ = self.refresh().await;
        Ok(session_id_of(&answer))
    }

    /// `deleteSessions`: the backend's two-phase delete; the files go to the
    /// Trash, and a file that could not keeps its recording.
    pub async fn delete(&self, session_ids: &[String]) -> Result<(), DeleteError> {
        let answer = self
            .request("sessions.delete", json!({ "sessionIds": session_ids }))
            .await
            .map_err(DeleteError::Rpc)?;
        let operations: Vec<DeletionOperation> =
            read("sessions.delete", answer).map_err(DeleteError::Rpc)?;
        let mut failed = 0;
        for operation in operations {
            failed += match self
                .files
                .trash_session_deletion(&operation.operation_id)
                .await
            {
                Ok(outcome) => outcome.failed_count,
                Err(_) => operation.path_count + operation.blocked_path_count,
            };
        }
        let _ = self.refresh().await;
        if failed > 0 {
            return Err(DeleteError::FilesKept(copy::files_kept(failed)));
        }
        Ok(())
    }

    /// `remuxSession`: Export MP4 (and Retry export).
    pub async fn remux(&self, session_id: &str) -> Result<(), RpcError> {
        self.request("session.remux_mp4", json!({ "sessionId": session_id }))
            .await?;
        let _ = self.refresh().await;
        Ok(())
    }

    /// `assessRecording`.
    pub async fn assess(&self, session_id: &str) -> Result<Assessment, RpcError> {
        let answer = self
            .request("repair.assess_file", json!({ "sessionId": session_id }))
            .await?;
        read("repair.assess_file", answer)
    }

    /// `repairRecording`.
    pub async fn repair(&self, session_id: &str) -> Result<GateStatus, RpcError> {
        let answer = self
            .request("repair.repair_file", json!({ "sessionId": session_id }))
            .await?;
        let status = read("repair.repair_file", answer)?;
        let _ = self.refresh().await;
        Ok(status)
    }

    /// `restoreRecording`: whether a backup was there.
    pub async fn restore(&self, session_id: &str) -> Result<bool, RpcError> {
        let answer = self
            .request("repair.restore_file", json!({ "sessionId": session_id }))
            .await?;
        let _ = self.refresh().await;
        Ok(answer.as_bool().unwrap_or(false))
    }

    /// `ensureSessionPoster`: the one backfill for an older recording.
    pub async fn ensure_poster(&self, session_id: &str) -> bool {
        self.request("sessions.poster", json!({ "sessionId": session_id }))
            .await
            .ok()
            .and_then(|answer| answer.get("available").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// The poster's bytes from the loopback server; `None` when there is
    /// none (yet) or the backend is away.
    pub async fn poster(&self, session_id: &str, version: Option<i64>) -> Option<Vec<u8>> {
        let (port, token) = self.data.borrow().server.clone()?;
        let path = view::poster_path(session_id, &token, version);
        crate::http::get_bytes(port, &path, "image/*", POSTER_MAX_BYTES, POSTER_DEADLINE)
            .await
            .ok()
    }

    /// `session.markers.list`: one page of a recording's markers.
    pub async fn markers(
        &self,
        session_id: &str,
        cursor: Option<&str>,
    ) -> Result<(Vec<SessionMarker>, Option<String>), RpcError> {
        let mut params = json!({ "sessionId": session_id });
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        let answer = self.request("session.markers.list", params).await?;
        let markers: Vec<SessionMarker> = read(
            "session.markers.list",
            answer.get("markers").cloned().unwrap_or(json!([])),
        )?;
        let cursor = answer
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok((markers, cursor))
    }

    /// `session.marker.rename`; `None` clears the title.
    pub async fn rename_marker(
        &self,
        session_id: &str,
        marker_id: &str,
        label: Option<&str>,
    ) -> Result<(), RpcError> {
        let mut params = json!({ "sessionId": session_id, "markerId": marker_id });
        if let Some(label) = label {
            params["label"] = json!(label);
        }
        self.request("session.marker.rename", params)
            .await
            .map(|_| ())
    }

    /// `session.marker.delete`.
    pub async fn delete_marker(&self, session_id: &str, marker_id: &str) -> Result<(), RpcError> {
        self.request(
            "session.marker.delete",
            json!({ "sessionId": session_id, "markerId": marker_id }),
        )
        .await
        .map(|_| ())
    }

    /// Follows the backend's events (spawn once, on its own subscription).
    pub async fn drive(self: Arc<Self>, mut events: broadcast::Receiver<BackendEvent>) {
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    self.spawn_refresh();
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            };
            self.on_event(event);
        }
    }

    fn spawn_refresh(self: &Arc<Self>) {
        let library = self.clone();
        tokio::spawn(async move {
            let _ = library.refresh().await;
        });
    }

    /// One event (the renderer's `nextClient.on(...)` handlers).
    pub fn on_event(self: &Arc<Self>, event: BackendEvent) {
        match event {
            BackendEvent::Ready(connection) => {
                self.data.send_modify(|data| {
                    data.online = true;
                    data.server = Some((connection.port, connection.token.clone()));
                });
                self.spawn_refresh();
                self.spawn_side_reads();
            }
            BackendEvent::ConnectionClosed { .. } => {
                self.data.send_if_modified(|data| {
                    let was = data.online;
                    data.online = false;
                    data.loading_more = false;
                    was
                });
            }
            BackendEvent::RecordingStatus(status) => {
                let previous = self
                    .lock()
                    .last_state
                    .replace((status.state.clone(), status.session_id.clone()));
                let capturing = |state: &RecordingState| {
                    matches!(state, RecordingState::Recording | RecordingState::Streaming)
                };
                let ended = matches!(status.state, RecordingState::Idle | RecordingState::Failed);
                // Capture started: the live row shows at once (status ticks
                // repeat the state, so only the transition reads).
                let started = capturing(&status.state)
                    && match &previous {
                        None => true,
                        Some((state, session)) => {
                            !capturing(state)
                                || (status.session_id.is_some() && status.session_id != *session)
                        }
                    };
                let settled = ended
                    && previous.as_ref().is_none_or(|(state, _)| {
                        std::mem::discriminant(state) != std::mem::discriminant(&status.state)
                    });
                if started || settled {
                    self.spawn_refresh();
                }
            }
            BackendEvent::RecordingFinalization(event) => {
                self.lock().journal.record(&event);
                let mut needs_refresh = false;
                self.data.send_if_modified(|data| {
                    needs_refresh = view::finalization_event_needs_refresh(&data.sessions, &event);
                    view::apply_finalization_event(&mut data.sessions, &event)
                });
                if needs_refresh {
                    self.spawn_refresh();
                } else if matches!(
                    event.state,
                    RecordingFinalizationState::Finalized | RecordingFinalizationState::Failed
                ) {
                    let library = self.clone();
                    tokio::spawn(async move { library.reread_totals().await });
                }
            }
            BackendEvent::HealthEvent(event) if event.code.starts_with("recording-quality-") => {
                self.spawn_refresh();
            }
            BackendEvent::EventsLagged(_) | BackendEvent::ClientLagged { .. } => {
                self.spawn_refresh();
                self.spawn_side_reads();
            }
            BackendEvent::Untyped { event, payload } => match event.as_str() {
                REPLAY_SAVED_EVENT => self.spawn_refresh(),
                CLEAN_CUT_STATUS_EVENT => {
                    if let Ok(job) = serde_json::from_value::<CleanCutJob>(payload) {
                        self.clean_cut_event(job);
                    }
                }
                noise::STATUS_EVENT => {
                    let Ok(job) = serde_json::from_value::<NoiseCleanupJob>(payload) else {
                        return;
                    };
                    let outcome = self.lock().noise.event(job);
                    self.publish_noise_jobs();
                    if outcome.refresh_sessions {
                        self.spawn_refresh();
                    }
                    if let Some(completed) = outcome.completed {
                        self.notify(LibraryNotice::NoiseCleanupCompleted(completed));
                    }
                }
                cloud::CLOUD_DOWNLOAD_EVENT => {
                    let Ok(download) =
                        serde_json::from_value::<cloud::CloudRecordingDownloadEvent>(payload)
                    else {
                        return;
                    };
                    let notice = self
                        .cloud_downloads
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .apply(&download);
                    self.publish_cloud_downloads();
                    if let Some(notice) = notice {
                        self.notify(LibraryNotice::CloudDownload(notice));
                    }
                }
                cloud_iso::IMPORT_EVENT => {
                    let Ok(event) =
                        serde_json::from_value::<crate::guests::iso::IsoImportEvent>(payload)
                    else {
                        return;
                    };
                    self.data.send_modify(|data| {
                        data.cloud_iso_imports = crate::guests::iso::reduce_iso_import_event(
                            &data.cloud_iso_imports,
                            &event,
                        );
                    });
                }
                MARKER_CREATED_EVENT | MARKER_CHANGED_EVENT => {
                    if let Some(session_id) = payload.get("sessionId").and_then(Value::as_str) {
                        let sequence = self.marker_sequence.fetch_add(1, Ordering::SeqCst) + 1;
                        self.data.send_modify(|data| {
                            data.marker_changes.insert(session_id.to_string(), sequence);
                        });
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn read_totals(value: &Value) -> Option<(i64, i64)> {
    Some((
        value.get("count")?.as_i64()?,
        value.get("totalBytes")?.as_i64()?,
    ))
}

fn session_id_of(answer: &Value) -> Option<String> {
    answer
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_string)
}
