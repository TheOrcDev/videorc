//! Rebuilds the library file once after a one-time clean-up of its rows.
//!
//! An UPDATE changes the rows, not every place an older text stands in: the
//! unused part of a page keeps what stood there when its table grew, and
//! `secure_delete` covers only what is freed while it is on. `VACUUM` writes
//! the file again from the rows alone, and a checkpoint puts it in place and
//! empties the log beside it.
//!
//! A library of ordinary size is rebuilt while it opens. A larger one waits
//! for a quiet moment ([`spawn`]), and there it stops for whoever needs the
//! library. Nothing is lost when it stops or fails: SQLite keeps the old file
//! until the new one is complete, the notes stay unwritten, and it runs again.

use std::sync::mpsc;

use super::*;
use crate::state::AppState;

/// The largest file rebuilt while the library opens: under a second on a
/// usual disk, and far from the limit of a start on a slow one.
const AT_OPEN_LIMIT: u64 = 128 * 1024 * 1024;

/// Free space that must be left over.
const SPARE_SPACE: u64 = 16 * 1024 * 1024;

/// How long after the start, and after giving way, the next try comes.
const QUIET: Duration = Duration::from_secs(60);

/// How often a running rebuild looks whether somebody needs the library.
const LOOK: Duration = Duration::from_millis(10);

/// Each clean-up's own note, and the note that the file was rebuilt after it.
const NOTES: [(&str, &str); 2] = [
    (
        STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY,
        STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY,
    ),
    (
        SESSION_TEXTS_TIDIED_SETTING_KEY,
        SESSION_TEXTS_COMPACTED_SETTING_KEY,
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Compacted {
    /// Every clean-up that ran has its rebuild.
    NotNeeded,
    Done,
    /// Too large for the start.
    TooLarge,
    NoSpace,
    /// Somebody needed the library.
    GaveWay,
    /// Another reader still uses the log, whose old frames may hold old texts.
    LogBusy,
}

/// The notes a rebuild would write. A clean-up that has not finished is not
/// among them: its rebuild comes after it.
fn owed(conn: &Connection) -> Result<Vec<&'static str>> {
    let mut owed = Vec::new();
    for (rows, file) in NOTES {
        if setting_exists(conn, rows)? && !setting_exists(conn, file)? {
            owed.push(file);
        }
    }
    Ok(owed)
}

pub(super) fn compact_at_open(conn: &Connection, path: &Path) -> Result<Compacted> {
    compact(conn, path, AT_OPEN_LIMIT)
}

pub(super) fn compact(conn: &Connection, path: &Path, limit: u64) -> Result<Compacted> {
    let owed = owed(conn)?;
    if owed.is_empty() {
        return Ok(Compacted::NotNeeded);
    }
    let pages: u64 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
    let page: u64 = conn.pragma_query_value(None, "page_size", |row| row.get(0))?;
    let size = pages.saturating_mul(page);
    if size > limit {
        return Ok(Compacted::TooLarge);
    }
    let space = crate::noise_cleanup::available_space;
    if !has_room(
        size,
        path.parent().and_then(space),
        space(&sqlite_temporary_folder()),
    ) {
        return Ok(Compacted::NoSpace);
    }
    let started = std::time::Instant::now();
    match rebuild(conn, &owed) {
        Ok(true) => {
            tracing::info!(
                "Rebuilt the library file ({} MB) in {} ms",
                size / (1024 * 1024),
                started.elapsed().as_millis()
            );
            Ok(Compacted::Done)
        }
        Ok(false) => Ok(Compacted::LogBusy),
        Err(error)
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) =>
        {
            Ok(Compacted::GaveWay)
        }
        Err(error) => Err(error.into()),
    }
}

/// `false` when the log could not be emptied. `wal_checkpoint` reports a
/// reader in its way in its first column, not as an error.
fn rebuild(conn: &Connection, owed: &[&str]) -> rusqlite::Result<bool> {
    conn.execute_batch("VACUUM")?;
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    if busy != 0 {
        return Ok(false);
    }
    let notes = conn.unchecked_transaction()?;
    for key in owed {
        notes.execute(
            "INSERT INTO app_settings (key, value_json, updated_at) VALUES (?1, '1', ?2)
             ON CONFLICT(key) DO NOTHING",
            params![key, Utc::now().to_rfc3339()],
        )?;
    }
    notes.commit()?;
    Ok(true)
}

/// The new file is written twice before it replaces the old one: to SQLite's
/// temporary folder, then to the log beside the library. Both are often on
/// one disk. Unknown space is no reason to wait: SQLite stops by itself when
/// a disk is full.
fn has_room(size: u64, beside: Option<u64>, temporary: Option<u64>) -> bool {
    let fits = |free: Option<u64>, copies: u64| {
        free.is_none_or(|free| free >= size.saturating_mul(copies).saturating_add(SPARE_SPACE))
    };
    fits(beside, 2) && fits(temporary, 1)
}

/// Where SQLite puts its temporary files.
fn sqlite_temporary_folder() -> PathBuf {
    #[cfg(unix)]
    {
        ["SQLITE_TMPDIR", "TMPDIR"]
            .into_iter()
            .find_map(std::env::var_os)
            .map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from)
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir()
    }
}

impl Database {
    /// Rebuilds a file of any size, and stops when `wanted` says so or
    /// anybody else asks for the connection.
    pub(super) fn compact_giving_way(&self, wanted: impl Fn() -> bool + Sync) -> Result<Compacted> {
        let conn = self.lock()?;
        let interrupt = conn.get_interrupt_handle();
        let wanted = &wanted;
        std::thread::scope(|scope| {
            // Dropped when the rebuild is over, after a panic too.
            let (_running, over) = mpsc::channel::<()>();
            scope.spawn(move || {
                while over.recv_timeout(LOOK) == Err(mpsc::RecvTimeoutError::Timeout) {
                    if wanted() || self.busy.users() > 1 {
                        interrupt.interrupt();
                    }
                }
            });
            compact(&conn, &self.path, u64::MAX)
        })
    }
}

/// The rebuild the start left: a large library, or a start where it did not
/// work. Only while nothing records, streams or finishes a recording.
pub(crate) fn spawn(state: &AppState) {
    let left = state.database.lock().and_then(|conn| owed(&conn));
    if left.is_ok_and(|left| left.is_empty()) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(QUIET).await;
            let permit = state.ffmpeg_work.begin_maintenance_when_idle().await;
            let cancel = permit.cancel_token();
            let worker = cancel.worker();
            let database = state.database.clone();
            let done = tokio::task::spawn_blocking(move || {
                let _worker = worker;
                database.compact_giving_way(|| cancel.is_cancelled())
            })
            .await;
            drop(permit);
            match done {
                Ok(Ok(Compacted::GaveWay | Compacted::LogBusy)) => {}
                Ok(Ok(Compacted::NoSpace)) => {
                    tracing::warn!(
                        "Too little free space to rebuild the library file; the next launch tries again"
                    );
                    return;
                }
                Ok(Ok(_)) => return,
                Ok(Err(error)) => {
                    tracing::warn!(
                        "The library file was not rebuilt; the next launch tries again: {error:#}"
                    );
                    return;
                }
                Err(error) => {
                    tracing::warn!("The library file's rebuild ended early: {error}");
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebuild_needs_room_for_both_copies() {
        const MB: u64 = 1024 * 1024;
        for (beside, temporary, fits) in [
            (Some(216 * MB), Some(116 * MB), true),
            (Some(216 * MB - 1), Some(116 * MB), false),
            (Some(216 * MB), Some(116 * MB - 1), false),
            (None, None, true),
        ] {
            assert_eq!(has_room(100 * MB, beside, temporary), fits);
        }
    }
}
