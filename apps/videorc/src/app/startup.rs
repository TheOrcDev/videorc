//! Start-up timing (issue #2786 item 4): the app log's line for the main
//! window's first frame, measured as plan 260's text spike measured it
//! (`startup_to_first_paint_ms`, `window_open_to_first_paint_ms`), so a
//! launch's first paint can be read from any log.

use std::time::Duration;

/// The first-frame line: the time since `main` started and since the window
/// was asked for, plus the loader's time before `main` when the OS says.
pub fn first_frame_line(
    since_main: Duration,
    since_window_open: Duration,
    before_main_ms: Option<f64>,
) -> String {
    let ms = |duration: Duration| duration.as_secs_f64() * 1000.0;
    let mut line = format!(
        "Startup: the main window's first frame came {:.1} ms after start and {:.1} ms after the window opened",
        ms(since_main),
        ms(since_window_open),
    );
    if let Some(before) = before_main_ms {
        line.push_str(&format!(" (the process ran {before:.1} ms before start)"));
    }
    line.push('.');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_names_both_spans_and_the_loader_when_known() {
        assert_eq!(
            first_frame_line(
                Duration::from_micros(310_240),
                Duration::from_micros(48_340),
                Some(21.04),
            ),
            "Startup: the main window's first frame came 310.2 ms after start and 48.3 ms after \
             the window opened (the process ran 21.0 ms before start)."
        );
        assert_eq!(
            first_frame_line(Duration::from_millis(5), Duration::from_millis(2), None),
            "Startup: the main window's first frame came 5.0 ms after start and 2.0 ms after the \
             window opened."
        );
    }
}
