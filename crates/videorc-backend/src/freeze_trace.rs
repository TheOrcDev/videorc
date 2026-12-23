//! Trial only, never merged: counts, twice a second, of every link between
//! macOS and the recording's screen. Numbers, never a picture.
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Default, Debug, Clone)]
pub struct Counts {
    pub complete: u32,
    pub idle: u32,
    pub other: u32,
    pub late_max_ms: i64,
    pub late_min_ms: i64,
    pub held_exposed: u32,
    pub held_settling: u32,
    pub no_generation: u32,
    pub published: u32,
    pub sequence: u64,
    pub ticks: u32,
    pub unverified: u32,
    pub not_named: u32,
    pub no_frame: u32,
    pub drawn_new: u32,
    pub drawn: u64,
}

static COUNTS: OnceLock<Mutex<Counts>> = OnceLock::new();

fn path() -> Option<&'static str> {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    PATH.get_or_init(|| std::env::var("VIDEORC_TRIAL_TRACE").ok())
        .as_deref()
}

pub fn line(text: &str) {
    let Some(path) = path() else { return };
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |at| at.as_millis());
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(format!("{at} {text}\n").as_bytes());
    }
}

pub fn count(change: impl FnOnce(&mut Counts)) {
    if path().is_none() {
        return;
    }
    let counts = COUNTS.get_or_init(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let Some(counts) = COUNTS.get() else { continue };
                let now = {
                    let mut counts = counts.lock().unwrap_or_else(|p| p.into_inner());
                    let next = Counts {
                        sequence: counts.sequence,
                        drawn: counts.drawn,
                        ..Counts::default()
                    };
                    std::mem::replace(&mut *counts, next)
                };
                line(&format!("{now:?}"));
            }
        });
        Mutex::default()
    });
    change(&mut counts.lock().unwrap_or_else(|p| p.into_inner()));
}

pub fn lateness(captured_at: Instant) {
    let late = Instant::now()
        .saturating_duration_since(captured_at)
        .as_millis() as i64;
    count(|counts| {
        counts.late_max_ms = counts.late_max_ms.max(late);
        counts.late_min_ms = if counts.late_min_ms == 0 {
            late
        } else {
            counts.late_min_ms.min(late)
        };
    });
}
