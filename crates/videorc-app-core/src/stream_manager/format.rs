//! The Stream Manager's small formatters, shared by the rows, Sidekick's
//! cards and (when it lands) the stats bar: `plural` and `timeOfDay` from
//! `lib/stream-manager-stats.ts`, and the en-US number grouping of
//! `lib/format.ts`. The Studio's health page (S1.6a) groups numbers the same
//! way and can share `group_thousands`. Activity rows say how long ago they
//! happened with `relative_time`.

use chrono::{DateTime, Local, Utc};

/// `toLocaleString()` of a whole number, as en-US groups it ("1,204").
pub fn group_thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if value < 0 {
        out.push('-');
    }
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `plural`: "1 viewer", "1,204 viewers".
pub fn plural(count: i64, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        group_thousands(count),
        if count == 1 { one } else { many }
    )
}

/// An ISO time, or none.
pub fn parse_time(at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// `timeOfDay`: "11:28 AM" in this computer's time zone; empty for a time
/// it can't read.
pub fn time_of_day(iso: &str) -> String {
    parse_time(iso)
        .map(|at| at.with_timezone(&Local).format("%I:%M %p").to_string())
        .unwrap_or_default()
}

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
/// After a week a row says its day instead of how long ago.
const RELATIVE_DAYS_MAX: i64 = 7;

/// How long ago `at` was, for an Activity row: "just now", "1 min ago",
/// "10 min ago", "2 hr ago", "3 days ago", then the day ("Dec 17", with the
/// year outside this one). Empty for a time it can't read.
pub fn relative_time(at: &str, now_ms: i64) -> String {
    let Some(at) = parse_time(at) else {
        return String::new();
    };
    let elapsed = (now_ms - at.timestamp_millis()).max(0);
    if elapsed < MINUTE_MS {
        return "just now".into();
    }
    if elapsed < HOUR_MS {
        return format!("{} min ago", elapsed / MINUTE_MS);
    }
    if elapsed < DAY_MS {
        return format!("{} hr ago", elapsed / HOUR_MS);
    }
    if elapsed < RELATIVE_DAYS_MAX * DAY_MS {
        let days = elapsed / DAY_MS;
        return format!("{days} {} ago", if days == 1 { "day" } else { "days" });
    }
    let local = at.with_timezone(&Local);
    let now_year = DateTime::<Utc>::from_timestamp_millis(now_ms)
        .map(|now| now.with_timezone(&Local).format("%Y").to_string());
    if now_year.as_deref() == Some(local.format("%Y").to_string().as_str()) {
        local.format("%b %-d").to_string()
    } else {
        local.format("%b %-d, %Y").to_string()
    }
}

/// Milliseconds until [`relative_time`]'s words for `at` change, or none
/// once they never will (a day, or a time it can't read). The Activity pane
/// sleeps until the soonest of these instead of redrawing on a clock.
pub fn relative_time_changes_in(at: &str, now_ms: i64) -> Option<i64> {
    let at = parse_time(at)?.timestamp_millis();
    let elapsed = now_ms - at;
    if elapsed < 0 {
        // A time a little ahead of this clock reads "just now" until a
        // minute after it.
        return Some(MINUTE_MS - elapsed);
    }
    let step = if elapsed < HOUR_MS {
        MINUTE_MS
    } else if elapsed < DAY_MS {
        HOUR_MS
    } else if elapsed < RELATIVE_DAYS_MAX * DAY_MS {
        DAY_MS
    } else {
        return None;
    };
    Some(step - elapsed % step)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(at: &str) -> i64 {
        parse_time(at).unwrap().timestamp_millis()
    }

    #[test]
    fn relative_time_says_how_long_ago_and_when_its_words_change() {
        let at = "2026-12-17T10:00:00Z";
        let now = |seconds: i64| ms(at) + seconds * 1_000;
        assert_eq!(relative_time(at, now(0)), "just now");
        assert_eq!(relative_time(at, now(59)), "just now");
        assert_eq!(relative_time(at, now(60)), "1 min ago");
        assert_eq!(relative_time(at, now(10 * 60 + 30)), "10 min ago");
        assert_eq!(relative_time(at, now(59 * 60 + 59)), "59 min ago");
        assert_eq!(relative_time(at, now(60 * 60)), "1 hr ago");
        assert_eq!(relative_time(at, now(5 * 3_600)), "5 hr ago");
        assert_eq!(relative_time(at, now(24 * 3_600)), "1 day ago");
        assert_eq!(relative_time(at, now(3 * 86_400)), "3 days ago");
        // A clock a little behind the event still reads "just now".
        assert_eq!(relative_time(at, now(-5)), "just now");
        assert_eq!(relative_time("not a time", now(0)), "");
        let old = relative_time(at, now(30 * 86_400));
        assert!(!old.contains("ago") && !old.is_empty(), "{old}");

        assert_eq!(relative_time_changes_in(at, now(0)), Some(60_000));
        assert_eq!(relative_time_changes_in(at, now(45)), Some(15_000));
        assert_eq!(relative_time_changes_in(at, now(90)), Some(30_000));
        assert_eq!(
            relative_time_changes_in(at, now(3_600 + 10)),
            Some(3_590_000)
        );
        assert_eq!(relative_time_changes_in(at, now(-5)), Some(65_000));
        assert_eq!(relative_time_changes_in(at, now(30 * 86_400)), None);
        assert_eq!(relative_time_changes_in("not a time", now(0)), None);
    }

    #[test]
    fn numbers_group_as_en_us_and_plural_picks_the_word() {
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(1_204), "1,204");
        assert_eq!(group_thousands(-1_234_567), "-1,234,567");
        assert_eq!(plural(1, "viewer", "viewers"), "1 viewer");
        assert_eq!(plural(1_204, "viewer", "viewers"), "1,204 viewers");
        assert_eq!(time_of_day("not a time"), "");
        assert!(!time_of_day("2026-11-24T10:28:00Z").is_empty());
    }
}
