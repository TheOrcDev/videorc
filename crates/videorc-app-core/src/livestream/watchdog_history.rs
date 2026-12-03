//! The stream watchdog's history for a session (plan 223 D13, L3:
//! `lib/watchdog-view.ts` `watchdogHistory`, `watchdogEventTarget`,
//! `watchdogHistorySpan`): every alert the session raised, when it opened
//! and when it cleared, read from the session's persisted `watchdog-*`
//! health events. Health shows it as its "Alerts" group (P082).

use std::sync::LazyLock;

use chrono::DateTime;
use regex::Regex;

/// One alert of the session (`WatchdogHistoryRow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchdogHistoryRow {
    pub check: String,
    /// The event's first sentence.
    pub title: String,
    pub opened_at: String,
    /// None while it is still open.
    pub cleared_at: Option<String>,
}

/// A persisted health event, as the history reads it.
#[derive(Debug, Clone, Copy)]
pub struct HistoryEvent<'a> {
    pub code: &'a str,
    pub message: &'a str,
    pub created_at: &'a str,
}

static EVENT_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^watchdog-(.+?)(?:-(cleared|acknowledged|snoozed|withdrawn))?$")
        .expect("the watchdog event pattern compiles")
});
static STREAMING_STOPPED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^Streaming to (.+) stopped$").expect("the stopped pattern compiles")
});
static DESTINATION_SAYS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.+?) (has been down|isn't receiving|ended the broadcast|reports |is back$)")
        .expect("the destination pattern compiles")
});

/// The first sentence of an event's message (`message.split('. ')[0]`).
fn first_sentence(message: &str) -> &str {
    message.split(". ").next().unwrap_or(message)
}

/// `watchdogEventTarget` (L3): the target a `watchdog-<check>*` event names,
/// read from its message: a destination's label for `destination-down` and
/// `platform-health` (`all` for the fold and "Destinations are back"), the
/// class of a `chat-says` open. None when the message names none, which
/// pairs with the oldest open row of that check.
pub fn watchdog_event_target(check: &str, message: &str) -> Option<String> {
    let title = first_sentence(message);
    match check {
        "destination-down" | "platform-health" => {
            if title.starts_with("Nobody is receiving your stream")
                || title.starts_with("Destinations are back")
            {
                return Some("all".into());
            }
            STREAMING_STOPPED
                .captures(title)
                .or_else(|| DESTINATION_SAYS.captures(title))
                .and_then(|found| found.get(1))
                .map(|label| label.as_str().to_string())
        }
        "chat-says" => {
            if title.contains("can't hear") {
                Some("audio".into())
            } else if title.contains("frozen") {
                Some("video".into())
            } else if title.contains("lagging") {
                Some("lag".into())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// `watchdogHistory`: the session's alerts, oldest first. An open event
/// starts a row; its `-cleared`, `-snoozed` or `-withdrawn` closes the
/// oldest open row of that check with the same target (any one, when the
/// close names none). An `-acknowledged` changes nothing.
pub fn watchdog_history(events: &[HistoryEvent<'_>]) -> Vec<WatchdogHistoryRow> {
    let mut sorted: Vec<&HistoryEvent> = events.iter().collect();
    // `localeCompare` on ISO stamps; a stable sort keeps equal stamps in order.
    sorted.sort_by(|left, right| left.created_at.cmp(right.created_at));
    let mut rows: Vec<WatchdogHistoryRow> = Vec::new();
    // Open rows by check, oldest first, each with its target.
    let mut open: Vec<(String, Option<String>, usize)> = Vec::new();
    for event in sorted {
        let Some(found) = EVENT_CODE.captures(event.code) else {
            continue;
        };
        let check = found.get(1).map_or("", |m| m.as_str()).to_string();
        let target = watchdog_event_target(&check, event.message);
        match found.get(2).map(|m| m.as_str()) {
            None => {
                open.push((check.clone(), target, rows.len()));
                rows.push(WatchdogHistoryRow {
                    title: first_sentence(event.message).to_string(),
                    check,
                    opened_at: event.created_at.to_string(),
                    cleared_at: None,
                });
            }
            Some("cleared" | "snoozed" | "withdrawn") => {
                let index = open.iter().position(|(open_check, open_target, _)| {
                    *open_check == check && (target.is_none() || *open_target == target)
                });
                if let Some(index) = index {
                    let (_, _, row) = open.remove(index);
                    rows[row].cleared_at = Some(event.created_at.to_string());
                }
            }
            _ => {}
        }
    }
    rows
}

/// `watchdogHistorySpan`: "12:04 to 12:05 (0:52)", or "12:04, still open",
/// with the clock times in this computer's style.
pub fn watchdog_history_span(row: &WatchdogHistoryRow) -> String {
    span_with(row, crate::format::clock_time_label)
}

/// [`watchdog_history_span`] with the clock time written by `time`.
fn span_with(row: &WatchdogHistoryRow, time: impl Fn(&str) -> String) -> String {
    let opened = time(&row.opened_at);
    let Some(cleared) = &row.cleared_at else {
        return format!("{opened}, still open");
    };
    let seconds = match (
        DateTime::parse_from_rfc3339(&row.opened_at),
        DateTime::parse_from_rfc3339(cleared),
    ) {
        (Ok(from), Ok(to)) => ((to - from).num_milliseconds() as f64 / 1000.0)
            .round()
            .max(0.0) as i64,
        _ => 0,
    };
    format!(
        "{opened} to {} ({}:{:02})",
        time(cleared),
        seconds / 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event<'a>(code: &'a str, message: &'a str, created_at: &'a str) -> HistoryEvent<'a> {
        HistoryEvent {
            code,
            message,
            created_at,
        }
    }

    #[test]
    fn opens_and_clears_pair_by_check_in_time_order() {
        // Out of order on purpose: the history sorts by time.
        let events = [
            event(
                "watchdog-mic-silent-cleared",
                "Sound is back.",
                "2026-12-03T12:05:52Z",
            ),
            event(
                "watchdog-mic-silent",
                "Your microphone went quiet. Check it is plugged in.",
                "2026-12-03T12:05:00Z",
            ),
            event(
                "watchdog-picture-black",
                "The picture is black. Check the scene.",
                "2026-12-03T12:06:00Z",
            ),
            event(
                "session-started",
                "Recording started.",
                "2026-12-03T12:00:00Z",
            ),
            event(
                "watchdog-picture-black-acknowledged",
                "Okay.",
                "2026-12-03T12:06:10Z",
            ),
        ];
        assert_eq!(
            watchdog_history(&events),
            vec![
                WatchdogHistoryRow {
                    check: "mic-silent".into(),
                    title: "Your microphone went quiet".into(),
                    opened_at: "2026-12-03T12:05:00Z".into(),
                    cleared_at: Some("2026-12-03T12:05:52Z".into()),
                },
                WatchdogHistoryRow {
                    check: "picture-black".into(),
                    title: "The picture is black".into(),
                    opened_at: "2026-12-03T12:06:00Z".into(),
                    cleared_at: None,
                },
            ]
        );
    }

    #[test]
    fn a_folds_per_destination_rows_close_with_their_own_clears() {
        let events = [
            event(
                "watchdog-destination-down",
                "YouTube has been down for 0:20. Videorc keeps trying.",
                "2026-12-03T12:00:00Z",
            ),
            event(
                "watchdog-destination-down",
                "Streaming to Twitch (main) stopped. Check the key.",
                "2026-12-03T12:00:05Z",
            ),
            event(
                "watchdog-destination-down-cleared",
                "Twitch (main) is back.",
                "2026-12-03T12:01:00Z",
            ),
            event(
                "watchdog-destination-down-snoozed",
                "Destinations are back.",
                "2026-12-03T12:02:00Z",
            ),
        ];
        let rows = watchdog_history(&events);
        assert_eq!(rows.len(), 2);
        // YouTube stays open: the "all" clear names no YouTube row.
        assert_eq!(rows[0].title, "YouTube has been down for 0:20");
        assert_eq!(rows[0].cleared_at, None);
        assert_eq!(
            rows[1].cleared_at.as_deref(),
            Some("2026-12-03T12:01:00Z"),
            "Twitch's own clear closes Twitch's row"
        );
    }

    #[test]
    fn the_target_reads_from_the_message() {
        assert_eq!(
            watchdog_event_target("platform-health", "YouTube reports a problem. Fix it."),
            Some("YouTube".into())
        );
        assert_eq!(
            watchdog_event_target("destination-down", "Nobody is receiving your stream."),
            Some("all".into())
        );
        assert_eq!(
            watchdog_event_target("chat-says", "Chat says the stream is frozen"),
            Some("video".into())
        );
        assert_eq!(
            watchdog_event_target("chat-says", "Chat has gone quiet about it"),
            None
        );
        assert_eq!(watchdog_event_target("mic-silent", "anything"), None);
    }

    #[test]
    fn the_span_says_when_and_for_how_long() {
        let time = |iso: &str| iso[11..16].to_string();
        let mut row = WatchdogHistoryRow {
            check: "mic-silent".into(),
            title: "Your microphone went quiet".into(),
            opened_at: "2026-12-03T12:04:10Z".into(),
            cleared_at: None,
        };
        assert_eq!(span_with(&row, time), "12:04, still open");
        row.cleared_at = Some("2026-12-03T12:05:02.400Z".into());
        assert_eq!(span_with(&row, time), "12:04 to 12:05 (0:52)");
        row.cleared_at = Some("2026-12-03T12:16:15Z".into());
        assert_eq!(span_with(&row, time), "12:04 to 12:16 (12:05)");
    }
}
