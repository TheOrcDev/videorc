//! How long the backend took to say READY, and which steps took the time.
//!
//! Win11 VM grind B5: a cold first start on Windows took 64 s to READY,
//! 40 s of them with no log line at all, so nobody could say which step was
//! slow. One line at READY now names the total and every step over
//! [`SLOW_STEP`].

use std::time::{Duration, Instant};

/// A step this long or longer is named in the READY line.
pub const SLOW_STEP: Duration = Duration::from_millis(500);

pub struct BootClock {
    started: Instant,
    last: Instant,
    steps: Vec<(&'static str, Duration)>,
}

impl BootClock {
    pub fn start() -> Self {
        let now = Instant::now();
        Self {
            started: now,
            last: now,
            steps: Vec::new(),
        }
    }

    /// Ends the step called `name` now.
    pub fn mark(&mut self, name: &'static str) {
        let now = Instant::now();
        self.steps.push((name, now.duration_since(self.last)));
        self.last = now;
    }

    /// The READY line.
    pub fn summary(&self) -> String {
        summary_line(self.started.elapsed(), &self.steps)
    }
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
}
