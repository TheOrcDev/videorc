//! Brings the log files an older version left to what the log holds today:
//! the libraries' finest lines go, and stream addresses keep their host only.
//! Everything else stays as it was. It runs once, and touches `logs/backend.log`, its older numbers and
//! `backend-crashes.json` only.

use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::log::{LOG_FILE_MAX_FILES_LIMIT, rotated_path};
use crate::paths::AppPaths;

/// Does nothing after the first time it went through. A file that can't be
/// read or written now is tried again at the next start.
pub fn tidy_once(paths: &AppPaths) -> Result<()> {
    let done = paths.log_tidied_file();
    if done.exists() {
        return Ok(());
    }
    let log = paths.backend_log_file();
    // Oldest first: a file can start in the middle of what the one before
    // it ended with. One that fails doesn't keep the others waiting.
    let mut keep = Keep::default();
    let mut all = Ok(());
    for index in (0..LOG_FILE_MAX_FILES_LIMIT).rev() {
        all = all.and(tidy_log(&rotated_path(&log, index), &mut keep));
    }
    all.and(tidy_crash_notes(&paths.backend_crash_log_file()))?;
    std::fs::create_dir_all(paths.logs_dir())?;
    std::fs::write(&done, "").with_context(|| format!("could not write {}", done.display()))
}

/// Which lines stay, one after the other: what follows a dropped line at once,
/// without a start of its own, belongs to it.
#[derive(Default)]
struct Keep {
    dropping: bool,
    /// When the app stored the last dropped line.
    dropped_at: Option<DateTime<Utc>>,
}

impl Keep {
    /// `line` is one the engine or the app wrote, without the time the app
    /// stored it at, which is `at`.
    fn line(&mut self, line: &str, at: Option<DateTime<Utc>>) -> bool {
        let mut words = line.split_whitespace();
        let time = words.next().unwrap_or_default();
        let level = words.next().unwrap_or_default();
        let from = words.next().unwrap_or_default();
        // The engine's lines: `<time> <LEVEL> <crate>::<module>: …`.
        let starts = time.len() >= 20
            && time.starts_with(|ch: char| ch.is_ascii_digit())
            && time.contains('T')
            && time.ends_with('Z');
        let ours = from.starts_with("videorc");
        match level {
            "TRACE" | "DEBUG" if starts => self.dropping = !ours,
            "INFO" | "WARN" | "ERROR" if starts => {
                self.dropping = !ours && line.contains("taking too much time:");
            }
            _ if self.dropping => {
                self.dropping = !["[", "{\"panic\":", "thread '"]
                    .iter()
                    .any(|start| line.starts_with(start))
                    && !self.is_later(at);
            }
            _ => {}
        }
        if self.dropping {
            self.dropped_at = at;
        }
        !self.dropping
    }

    /// Lines of one piece are stored within a moment.
    fn is_later(&self, at: Option<DateTime<Utc>>) -> bool {
        match (self.dropped_at, at) {
            (Some(dropped), Some(at)) => (at - dropped).num_milliseconds().abs() > 50,
            _ => false,
        }
    }
}

/// A line of the log file as the app stored it, `<time> [<level>] <line>`:
/// when, and what.
fn stored(line: &str) -> (Option<DateTime<Utc>>, &str) {
    let parts = line.split_once(" [").and_then(|(time, rest)| {
        let at = DateTime::parse_from_rfc3339(time).ok()?;
        Some((Some(at.to_utc()), rest.split_once("] ")?.1))
    });
    parts.unwrap_or((None, line))
}

/// The line with only the host of each stream address, if it has one.
fn short_addresses(line: &[u8]) -> Option<Vec<u8>> {
    const SCHEMES: [&[u8]; 3] = [b"rtmps://", b"rtmp://", b"srt://"];
    const HIDDEN: &str = "••••";
    let mut out = Vec::with_capacity(line.len());
    let (mut rest, mut changed) = (line, false);
    while let Some(first) = rest.first() {
        let scheme = SCHEMES.into_iter().find(|scheme| {
            rest.get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        });
        let Some(scheme) = scheme else {
            out.push(*first);
            rest = &rest[1..];
            continue;
        };
        let (start, after) = rest.split_at(scheme.len());
        let end = after
            .iter()
            .position(|byte| byte.is_ascii_whitespace() || *byte == b'"')
            .unwrap_or(after.len());
        // The sentence goes on behind it.
        let marks = after[..end]
            .iter()
            .rev()
            .take_while(|byte| b":,)'\\".contains(byte))
            .count();
        let (address, behind) = after.split_at(end - marks);
        let host_end = address
            .iter()
            .position(|byte| matches!(byte, b'/' | b'?' | b'#'))
            .unwrap_or(address.len());
        // `user:password@` goes too.
        let host_start = address
            .iter()
            .rposition(|byte| *byte == b'@')
            .map_or(0, |at| at + 1);
        out.extend(start);
        out.extend(address.get(host_start..host_end).unwrap_or_default());
        if host_end < address.len() {
            out.push(b'/');
            out.extend(HIDDEN.as_bytes());
        }
        rest = behind;
        changed = true;
    }
    (changed && out != line).then_some(out)
}

fn tidy_log(path: &Path, keep: &mut Keep) -> Result<()> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", path.display()));
        }
    };
    replace(path, |out| {
        let mut reader = BufReader::new(file);
        let (mut line, mut changed) = (Vec::new(), false);
        while reader.read_until(b'\n', &mut line)? > 0 {
            let stays = {
                let text = String::from_utf8_lossy(&line);
                let (at, what) = stored(&text);
                keep.line(what, at)
            };
            if !stays {
                changed = true;
            } else if let Some(short) = short_addresses(&line) {
                out.write_all(&short)?;
                changed = true;
            } else {
                out.write_all(&line)?;
            }
            line.clear();
        }
        Ok(changed)
    })
}

fn tidy_crash_notes(path: &Path) -> Result<()> {
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", path.display()));
        }
    };
    // Broken notes are left alone, as everywhere else.
    let Ok(mut notes) = serde_json::from_slice::<Value>(&text) else {
        return Ok(());
    };
    let records = if notes.is_array() {
        notes.as_array_mut()
    } else {
        notes.get_mut("records").and_then(Value::as_array_mut)
    };
    let mut changed = false;
    for record in records.into_iter().flatten() {
        let Some(tail) = record.get_mut("stderrTail").and_then(Value::as_array_mut) else {
            continue;
        };
        let (before, mut keep) = (tail.len(), Keep::default());
        tail.retain(|line| line.as_str().is_none_or(|line| keep.line(line, None)));
        changed |= tail.len() != before;
        for line in tail {
            if let Some(short) = line
                .as_str()
                .and_then(|line| short_addresses(line.as_bytes()))
            {
                *line = String::from_utf8_lossy(&short).into();
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&notes)?;
    replace(path, |out| {
        out.write_all(text.as_bytes())?;
        out.write_all(b"\n")?;
        Ok(true)
    })
}

/// Writes the new file beside the old one and swaps them, if `write` says
/// that something changed. The old one stays whole until then.
fn replace(path: &Path, write: impl FnOnce(&mut dyn Write) -> Result<bool>) -> Result<()> {
    let beside = PathBuf::from(format!("{}.tidy", path.display()));
    let swapped = (|| {
        let mut out = BufWriter::new(std::fs::File::create(&beside)?);
        let changed = write(&mut out)?;
        let out = out.into_inner()?;
        if changed {
            out.sync_all()?;
            drop(out);
            std::fs::rename(&beside, path)?;
        }
        anyhow::Ok(changed)
    })();
    if !matches!(swapped, Ok(true)) {
        let _ = std::fs::remove_file(&beside);
    }
    swapped
        .map(|_| ())
        .with_context(|| format!("could not rewrite {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OWN: &str = "2027-01-02T10:00:00.1Z  INFO videorc_backend::state: Recording started";
    const OWN_DETAIL: &str = "2027-01-02T10:00:00.2Z DEBUG videorc_backend::captions: a detail";
    const LIBRARY: &str = "2027-01-02T10:00:00.3Z  WARN h2::client: closed";
    const FINE: &str = "2027-01-02T10:00:00.4Z TRACE tungstenite::protocol: canary";
    const FINER: &str = "2027-01-02T10:00:00.5Z DEBUG a_span{n=1}: hyper_util::client: canary";
    const LONG: &str =
        "2027-01-02T10:00:00.6Z ERROR a_library::session: a_step taking too much time: canary";
    const APP: &str = "[videorc-app] TRACE is a word here";
    const PANIC: &str = r#"{"panic":"index out of bounds"}"#;

    const ADDRESS: &str =
        "Error opening [f=flv]RTMP://u:canary@h.test:1935/app/canary?sign=a/••••: refused";
    const SHORT: &str = "Error opening [f=flv]RTMP://h.test:1935/••••: refused";

    fn filed(lines: &[&str]) -> String {
        lines
            .iter()
            .map(|line| format!("2027-01-02T11:00:00.000Z [info] {line}\n"))
            .collect()
    }

    #[test]
    fn older_files_keep_all_but_the_libraries_finest_lines_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::profile(dir.path());
        let log = paths.backend_log_file();
        std::fs::create_dir_all(paths.logs_dir()).unwrap();
        let all = [
            APP,
            OWN,
            FINE,
            "the rest of it, canary",
            OWN_DETAIL,
            FINER,
            LIBRARY,
            LONG,
            OWN,
            ADDRESS,
            APP,
        ];
        let kept = filed(&[APP, OWN, OWN_DETAIL, LIBRARY, OWN, SHORT, APP]);
        let untouched = filed(&[APP, OWN, LIBRARY]);
        // Broken bytes stay as they are.
        let mut live = filed(&all).into_bytes();
        live.extend(b"\xff\xfe no end");
        std::fs::write(&log, &live).unwrap();
        std::fs::write(rotated_path(&log, 1), filed(&all)).unwrap();
        std::fs::write(rotated_path(&log, 2), &untouched).unwrap();
        let other = paths.logs_dir().join("ffmpeg.log");
        std::fs::write(&other, filed(&all)).unwrap();
        let notes = json!({ "schemaVersion": 1, "records": [
            { "at": "x", "later": true, "stderrTail": [FINE, "more, canary", PANIC, OWN, ADDRESS, LONG] },
            { "at": "y", "stderrTail": [OWN] },
        ] });
        let crashes = paths.backend_crash_log_file();
        std::fs::write(&crashes, notes.to_string()).unwrap();

        tidy_once(&paths).unwrap();

        let mut expected = kept.clone().into_bytes();
        expected.extend(b"\xff\xfe no end");
        assert_eq!(std::fs::read(&log).unwrap(), expected);
        let read = |path: &Path| std::fs::read_to_string(path).unwrap();
        assert_eq!(read(&rotated_path(&log, 1)), kept);
        assert_eq!(read(&rotated_path(&log, 2)), untouched);
        assert_eq!(read(&other), filed(&all), "no other file is touched");
        let after: Value = serde_json::from_str(&read(&crashes)).unwrap();
        assert_eq!(
            after["records"],
            json!([
                { "at": "x", "later": true, "stderrTail": [PANIC, OWN, SHORT] },
                { "at": "y", "stderrTail": [OWN] },
            ])
        );
        let mut names: Vec<_> = std::fs::read_dir(paths.logs_dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let here = [
            "backend.log",
            "backend.log.1",
            "backend.log.2",
            "ffmpeg.log",
            "tidied-1",
        ];
        assert_eq!(names, here);

        // Only once.
        std::fs::write(&log, filed(&all)).unwrap();
        tidy_once(&paths).unwrap();
        assert_eq!(read(&log), filed(&all));
    }

    #[test]
    fn addresses_keep_their_host_only() {
        for (line, short) in [
            ("to rtmp://h/live/canary x", Some("to rtmp://h/•••• x")),
            ("to rtmps://h:443/a/canary/b", Some("to rtmps://h:443/••••")),
            (
                "to rtmp://h/live/canary?sign=a/••••",
                Some("to rtmp://h/••••"),
            ),
            ("to rtmp://h?canary x", Some("to rtmp://h/•••• x")),
            ("to Rtmp://u:canary@h x", Some("to Rtmp://h x")),
            ("to rtmp://h/a/c@nary x", Some("to rtmp:///•••• x")),
            (
                "'[f=flv]rtmp://h/app/canary|[f=flv]srt://h:9000?streamid=canary' x",
                Some("'[f=flv]rtmp://h/••••' x"),
            ),
            (
                r#"{"panic":"at \"rtmp://h/live/canary\", x","thread":"a"}"#,
                Some(r#"{"panic":"at \"rtmp://h/••••\", x","thread":"a"}"#),
            ),
            ("to rtmp://h/••••: x", None),
            ("to rtmp://h:1935 x", None),
            ("https://h/a?b=c and ••••", None),
        ] {
            let found = short_addresses(line.as_bytes());
            let found = found.map(|found| String::from_utf8(found).unwrap());
            assert_eq!(found.as_deref(), short, "{line}");
        }
    }

    #[test]
    fn what_comes_after_a_dropped_line_stays() {
        let mut keep = Keep::default();
        let at = |ms: i64| DateTime::from_timestamp_millis(1_800_000_000_000 + ms);
        assert!(!keep.line(FINE, at(0)));
        assert!(!keep.line("the rest of it", at(3)));
        assert!(keep.line("Left backend generation 3: quitting.", at(200)));
        assert!(keep.line("and what follows", at(201)));
        for line in [APP, PANIC, "thread 'main' panicked at src/main.rs:1:1:"] {
            assert!(!keep.line(FINE, None));
            assert!(keep.line(line, None), "{line}");
            assert!(keep.line("and what follows", None));
        }
    }

    #[test]
    fn a_new_profile_and_broken_notes_are_fine() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::profile(dir.path());
        std::fs::write(paths.backend_crash_log_file(), "{ not json").unwrap();
        tidy_once(&paths).unwrap();
        assert!(paths.log_tidied_file().exists());
        let notes = std::fs::read_to_string(paths.backend_crash_log_file()).unwrap();
        assert_eq!(notes, "{ not json");
    }

    #[test]
    fn a_file_that_cannot_be_written_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::profile(dir.path());
        // A folder where an older file should be.
        let (log, older) = (
            paths.backend_log_file(),
            rotated_path(&paths.backend_log_file(), 1),
        );
        std::fs::create_dir_all(&older).unwrap();
        std::fs::write(&log, filed(&[OWN, FINE])).unwrap();
        assert!(tidy_once(&paths).is_err());
        assert!(!paths.log_tidied_file().exists());
        let now = std::fs::read_to_string(&log).unwrap();
        assert_eq!(now, filed(&[OWN]), "the others don't wait for it");
        std::fs::remove_dir(&older).unwrap();
        tidy_once(&paths).unwrap();
        assert!(paths.log_tidied_file().exists());
    }
}
