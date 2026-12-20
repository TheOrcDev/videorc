//! Plan 268: a video takeover in the Studio. The backend plays it and says
//! where it is (`screens.playback`, four times a second, `null` when it
//! stops); this is the view's arithmetic and words.

use videorc_protocol::{ScreenPlayback, StreamScreen};

/// `screens.playback`: the video takeover on air, or `null`.
pub const PLAYBACK_EVENT: &str = "screens.playback";

/// A video's length as a clock: "0:42", "12:05", "1:02:03".
pub fn format_length(duration_ms: u64) -> String {
    let seconds = duration_ms.div_ceil(1000);
    let (hours, minutes, seconds) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// How far the play is, 0 to 1.
pub fn progress(playback: &ScreenPlayback) -> f32 {
    if playback.duration_ms == 0 {
        return 0.0;
    }
    (playback.position_ms as f32 / playback.duration_ms as f32).clamp(0.0, 1.0)
}

/// "0:31 left".
pub fn time_left(playback: &ScreenPlayback) -> String {
    format!(
        "{} left",
        format_length(playback.duration_ms.saturating_sub(playback.position_ms))
    )
}

/// The Takeover section's line while a video plays: "Intro is playing ·
/// 0:31 left. Click it to return." With Loop it never ends: "Intro is
/// playing on a loop. Click it to return."
pub fn playing_hint(name: &str, playback: &ScreenPlayback) -> String {
    if playback.loop_playback {
        format!("{name} is playing on a loop. Click it to return.")
    } else {
        format!(
            "{name} is playing · {}. Click it to return.",
            time_left(playback)
        )
    }
}

/// The playback for this takeover, if it is the one playing.
pub fn playback_for<'a>(
    screen: &StreamScreen,
    playback: Option<&'a ScreenPlayback>,
) -> Option<&'a ScreenPlayback> {
    playback.filter(|playback| playback.screen_id == screen.id && playback.playing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(position_ms: u64, duration_ms: u64, loop_playback: bool) -> ScreenPlayback {
        ScreenPlayback {
            screen_id: "intro".into(),
            position_ms,
            duration_ms,
            playing: true,
            loop_playback,
        }
    }

    #[test]
    fn lengths_read_as_clocks() {
        assert_eq!(format_length(0), "0:00");
        assert_eq!(format_length(42_000), "0:42");
        assert_eq!(format_length(41_200), "0:42", "a part second rounds up");
        assert_eq!(format_length(725_000), "12:05");
        assert_eq!(format_length(3_723_000), "1:02:03");
    }

    #[test]
    fn the_hint_says_what_is_left_or_that_it_loops() {
        assert_eq!(
            playing_hint("Intro", &at(11_000, 42_000, false)),
            "Intro is playing · 0:31 left. Click it to return."
        );
        assert_eq!(
            playing_hint("Intro", &at(11_000, 42_000, true)),
            "Intro is playing on a loop. Click it to return."
        );
        assert!((progress(&at(21_000, 42_000, false)) - 0.5).abs() < 1e-6);
        assert_eq!(progress(&at(50_000, 42_000, false)), 1.0);
        assert_eq!(progress(&at(0, 0, false)), 0.0);
    }
}
