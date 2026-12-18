//! How long the backend took to say READY, and which steps took the time.
//!
//! Win11 VM grind B5: a cold first start on Windows took 64 s to READY,
//! 40 s of them with no log line at all, so nobody could say which step was
//! slow. One line at READY now names the total and every step over
//! [`SLOW_STEP`].
//!
//! B10: when the app's supervisor asks ([`BOOT_PROGRESS_ENV`]), every step
//! also prints one `BOOT` line on stdout as it ends. The supervisor keeps
//! waiting for READY while these keep coming, so a slow first launch (a
//! busy antivirus scanning every file the backend opens) is not killed while
//! it is still starting; a start that stops sending them is.

use std::io::Write;
use std::time::{Duration, Instant};

/// A step this long or longer is named in the READY line.
pub const SLOW_STEP: Duration = Duration::from_millis(500);

/// Set to `1` by the app's supervisor (`videorc-app-core` `process.rs`):
/// print a [`BOOT_PREFIX`] line on stdout as each step ends. Electron main
/// and the scripts that spawn the backend never set it and see no new line.
pub const BOOT_PROGRESS_ENV: &str = "VIDEORC_BACKEND_BOOT_PROGRESS";
/// The stdout line a step prints: `BOOT {"step":"database","ms":19900}`.
pub const BOOT_PREFIX: &str = "BOOT ";

pub struct BootClock {
    started: Instant,
    last: Instant,
    steps: Vec<(&'static str, Duration)>,
    report: bool,
}

impl BootClock {
    pub fn start() -> Self {
        let now = Instant::now();
        Self {
            started: now,
            last: now,
            steps: Vec::new(),
            report: std::env::var(BOOT_PROGRESS_ENV).is_ok_and(|value| value.trim() == "1"),
        }
    }

    /// Ends the step called `name` now, and tells the supervisor when it
    /// asked.
    pub fn mark(&mut self, name: &'static str) {
        let now = Instant::now();
        let took = now.duration_since(self.last);
        self.steps.push((name, took));
        self.last = now;
        if self.report {
            // Never load-bearing: a closed stdout (the app died) must not
            // stop or panic the start, as `println!` would.
            let mut stdout = std::io::stdout().lock();
            let _ = writeln!(stdout, "{}", progress_line(name, took));
            let _ = stdout.flush();
        }
    }

    /// The READY line.
    pub fn summary(&self) -> String {
        summary_line(self.started.elapsed(), &self.steps)
    }
}

fn progress_line(name: &str, took: Duration) -> String {
    format!(
        "{BOOT_PREFIX}{}",
        serde_json::json!({ "step": name, "ms": took.as_millis() as u64 })
    )
}

fn summary_line(total: Duration, steps: &[(&'static str, Duration)]) -> String {
    let slow: Vec<String> = steps
        .iter()
        .filter(|(_, took)| *took >= SLOW_STEP)
        .map(|(name, took)| format!("{name} {} ms", took.as_millis()))
        .collect();
    if slow.is_empty() {
        format!("Startup took {} ms to READY.", total.as_millis())
    } else {
        format!(
            "Startup took {} ms to READY; slow steps: {}.",
            total.as_millis(),
            slow.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ready_line_names_only_the_slow_steps() {
        let steps = [
            ("logging", Duration::from_millis(3)),
            ("database", Duration::from_millis(31_200)),
            ("app state", Duration::from_millis(499)),
            ("banners", Duration::from_millis(500)),
        ];
        assert_eq!(
            summary_line(Duration::from_millis(32_300), &steps),
            "Startup took 32300 ms to READY; slow steps: database 31200 ms, banners 500 ms."
        );
        assert_eq!(
            summary_line(Duration::from_millis(120), &steps[..1]),
            "Startup took 120 ms to READY."
        );
    }

    #[test]
    fn a_step_tells_the_supervisor_its_name_and_time() {
        // The supervisor's parser (`videorc-app-core` `process.rs`) reads
        // this exact shape.
        let line = progress_line("Videorc Camera", Duration::from_millis(19_900));
        let json = line.strip_prefix(BOOT_PREFIX).expect("the BOOT prefix");
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"step": "Videorc Camera", "ms": 19_900})
        );
        assert!(!line.contains('\n'), "one line: {line}");
    }
}
