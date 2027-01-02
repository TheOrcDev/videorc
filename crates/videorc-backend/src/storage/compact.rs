//! Rebuilds the library file once after a one-time clean-up of its rows.
//!
//! An UPDATE changes the rows, not every place an older text stands in: the
//! unused part of a page keeps what stood there when its table grew, and
//! `secure_delete` covers only what is freed while it is on. `VACUUM` writes
//! the file again from the rows alone, and a checkpoint puts it in place and
//! empties the log beside it.
//!
//! Only while the library opens, when nobody else waits for it, and within
//! limits, except for the older clean-up ([`compact`]). Nothing is lost when
//! it stops or fails: SQLite keeps the old file until the new one is
//! complete, and the notes stay unwritten.

use std::sync::mpsc;

use super::*;

/// How long a `VACUUM` may take before it is stopped. Its last part, where
/// SQLite copies the finished file into the log, can't be.
const TIME_LIMIT: Duration = Duration::from_secs(5);

/// The largest file tried. The parts that can't be stopped write it twice,
/// and a disk that writes 10 MB a second has to manage that well within the
/// 90 seconds a start may go without a step.
const SIZE_LIMIT: u64 = 256 * 1024 * 1024;

/// How many starts try it.
const TRIES: u32 = 3;

/// The tries so far, each counted before it begins. Gone once one worked.
const TRIES_SETTING_KEY: &str = "library_rebuild_tries";

/// Free space that must be left over.
const SPARE_SPACE: u64 = 16 * 1024 * 1024;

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
    TooLarge,
    NoSpace,
    /// The time was up.
    Stopped,
    /// Another reader still uses the log, whose old frames may hold old texts.
    LogBusy,
    /// Every try is used up.
    GivenUp,
}

/// Never keeps the library from opening. One line says what happened.
/// `step_ended` runs right before a rebuild and right after it.
pub(super) fn compact_at_open(
    conn: &Connection,
    path: &Path,
    step_ended: &mut dyn FnMut(&'static str),
) {
    let started = std::time::Instant::now();
    let done = compact(conn, path, SIZE_LIMIT, TIME_LIMIT, step_ended);
    let ms = started.elapsed().as_millis();
    match done {
        Ok(Compacted::NotNeeded) => {}
        Ok(Compacted::Done) => tracing::info!("The library file was rebuilt in {ms} ms"),
        Ok(Compacted::TooLarge) => tracing::info!("The library file is too large to be rebuilt"),
        Ok(Compacted::NoSpace) => {
            tracing::info!("Too little free space to rebuild the library file")
        }
        Ok(Compacted::Stopped) => {
            tracing::info!(
                "Rebuilding the library file took too long and was stopped after {ms} ms"
            )
        }
        Ok(Compacted::LogBusy) => tracing::info!(
            "The library file was rebuilt in {ms} ms, but its log is in use and keeps its content"
        ),
        Ok(Compacted::GivenUp) => {
            tracing::info!("Rebuilding the library file is not tried any more")
        }
        Err(error) => {
            tracing::warn!("The library file was not rebuilt after {ms} ms: {error:#}")
        }
    }
}

pub(super) fn compact(
    conn: &Connection,
    path: &Path,
    size_limit: u64,
    time_limit: Duration,
    step_ended: &mut dyn FnMut(&'static str),
) -> Result<Compacted> {
    let owed = owed(conn)?;
    if owed.is_empty() {
        return Ok(Compacted::NotNeeded);
    }
    // The clean-up of stored stream credentials is older than the limits and
    // keeps its rule: any size, as long as it takes, at every start until it
    // worked. On a very slow disk it can outlast what a start may take.
    let older_due = owed.contains(&STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY);
    if !older_due && let Some(left) = held_back(conn, path, size_limit)? {
        return Ok(left);
    }
    let time_limit = if older_due { Duration::MAX } else { time_limit };

    step_ended("library rows");
    let rebuilt = vacuum(conn, time_limit);
    // Also after one that stopped: whatever it left in the log would
    // otherwise be copied inside somebody's next small write. A reader in the
    // way is reported in the first column, not as an error.
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    step_ended("library file");
    match rebuilt {
        Err(error)
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) =>
        {
            return Ok(Compacted::Stopped);
        }
        rebuilt => rebuilt?,
    }
    if busy != 0 {
        return Ok(Compacted::LogBusy);
    }
    let notes = conn.unchecked_transaction()?;
    for note in owed {
        write_setting(&notes, note, "1")?;
    }
    notes.execute(
        "DELETE FROM app_settings WHERE key = ?1",
        params![TRIES_SETTING_KEY],
    )?;
    notes.commit()?;
    Ok(Compacted::Done)
}

/// What speaks against a try now. Counts the try when nothing does.
fn held_back(conn: &Connection, path: &Path, size_limit: u64) -> Result<Option<Compacted>> {
    let pages: u64 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
    let page: u64 = conn.pragma_query_value(None, "page_size", |row| row.get(0))?;
    let size = pages.saturating_mul(page);
    if size > size_limit {
        return Ok(Some(Compacted::TooLarge));
    }
    let space = crate::noise_cleanup::available_space;
    if !has_room(
        size,
        path.parent().and_then(space),
        space(&sqlite_temporary_folder()),
    ) {
        return Ok(Some(Compacted::NoSpace));
    }
    let tries: u32 = setting_json(conn, TRIES_SETTING_KEY)?.unwrap_or(0);
    if tries >= TRIES {
        return Ok(Some(Compacted::GivenUp));
    }
    write_setting(conn, TRIES_SETTING_KEY, &(tries + 1).to_string())?;
    Ok(None)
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

fn write_setting(conn: &Connection, key: &str, value_json: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO app_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value_json = ?2, updated_at = ?3",
        params![key, value_json, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

fn vacuum(conn: &Connection, time_limit: Duration) -> rusqlite::Result<()> {
    let interrupt = conn.get_interrupt_handle();
    std::thread::scope(|scope| {
        // Dropped when the VACUUM is over, after a panic too.
        let (_running, over) = mpsc::channel::<()>();
        scope.spawn(move || {
            let mut wait = time_limit;
            while over.recv_timeout(wait) == Err(mpsc::RecvTimeoutError::Timeout) {
                interrupt.interrupt();
                wait = Duration::from_millis(10);
            }
        });
        conn.execute_batch("VACUUM")
    })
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
