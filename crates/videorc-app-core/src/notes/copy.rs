//! Notes window words, byte for byte with Electron
//! (`components/notes-window.tsx`, `shared/notes-limits.ts`,
//! `shared/window-names.ts`).

/// `WINDOW_NAMES.notes`.
pub const WINDOW_NAME: &str = "Notes";

/// Textarea placeholder.
pub const PLACEHOLDER: &str = "Notes for this recording…";

/// Textarea `aria-label`.
pub const ARIA_LABEL: &str = "Notes for this recording";

/// Status-bar line while capture protection holds.
pub const HIDDEN_FROM_CAPTURE: &str = "Hidden from recordings and streams";
/// The same line where the desktop draws a black box over the window
/// (Hyprland), and what it means.
pub const HIDDEN_BY_BLACK_BOX: &str = "Hidden: recordings show a black box";
pub const HIDDEN_BY_BLACK_BOX_WHY: &str = "Hyprland draws a black box where Notes is, in recordings and streams. To avoid the box, put Notes on a screen you don't record.";
/// Until the desktop has answered (Linux).
pub const CHECKING_CAPTURE: &str = "Checking if recordings show this…";

/// Capture-exposed alert title.
pub const CAPTURE_EXPOSED_TITLE: &str = "These notes can appear in your recording";

/// Capture-exposed alert body.
pub const CAPTURE_EXPOSED_BODY: &str = "Videorc couldn't hide this window from screen capture. Keep it off the screen you capture, or close it.";
/// The same on Linux, where only some desktops can hide a window.
pub const CAPTURE_EXPOSED_BODY_LINUX: &str = "Your desktop isn't hiding this window from screen capture. Keep it off the screen you capture, read it on your phone in Settings → Remote, or close it.";

/// Load-failure status line.
pub const LOAD_FAILED: &str = "Couldn't open your notes. Nothing was changed.";

/// Save-failure status line.
pub const SAVE_FAILED: &str = "Couldn't save your notes. Your text is still here.";

/// Retry on load or save failure.
pub const RETRY: &str = "Retry";

/// Segmented control accessibility name.
pub const TEXT_SIZE: &str = "Text size";

/// `NOTES_SAVE_LABELS.saved`.
pub const SAVE_SAVED: &str = "Saved";
/// `NOTES_SAVE_LABELS.saving`.
pub const SAVE_SAVING: &str = "Saving…";
/// `NOTES_SAVE_LABELS.failed` / visual "Not saved".
pub const SAVE_FAILED_LABEL: &str = "Not saved";

/// Font scale option labels (visible; aria names drop nothing but add " text").
pub const FONT_SM: &str = "Small";
pub const FONT_MD: &str = "Medium";
pub const FONT_LG: &str = "Large";
pub const FONT_XL: &str = "Extra large";
pub const FONT_SM_ARIA: &str = "Small text";
pub const FONT_MD_ARIA: &str = "Medium text";
pub const FONT_LG_ARIA: &str = "Large text";

pub const FONT_XL_ARIA: &str = "Extra large text";

// Playing the text (plan 281). The window stays Notes; the button is Play.
pub const PLAY: &str = "Play";
pub const PAUSE: &str = "Pause";
pub const PLAY_AGAIN: &str = "Play again";
pub const EDIT: &str = "Edit";
pub const PLAY_EMPTY: &str = "Write something first.";
pub const PLAY_NAME: &str = "Your notes, read-only";
pub const BACK_LINE: &str = "Back a line";
pub const SLOWER: &str = "Slower";
pub const FASTER: &str = "Faster";
pub const PACE: &str = "Pace";
/// The field between Slower and Faster.
pub const PACE_FIELD: &str = "Words a minute";
pub const PACE_UNIT: &str = "wpm";
pub const MOTION: &str = "How the text moves";
pub const MOTION_SMOOTH: &str = "Smooth";
pub const MOTION_LINES: &str = "Line by line";
pub const NOTES_CHANGED: &str = "Notes changed";
/// The status bar where the system can't hide the window.
pub const VISIBLE_IN_CAPTURE: &str = "Shows in screen recordings";
/// Before the first Play where the window can't be hidden (Linux).
pub const PLAY_EXPOSED_TITLE: &str = "Your script can show in a recording";
pub const PLAY_EXPOSED_BODY: &str = "Videorc can't hide this window on this system. Put Notes on a screen you don't record, or record one window instead of the screen.";
pub const PLAY_ANYWAY: &str = "Play anyway";

/// `PIN_ERROR_LABELS.failed`.
pub const PIN_FAILED: &str = "Couldn't keep on top";
/// `PIN_ERROR_LABELS.unavailable`.
pub const PIN_UNAVAILABLE: &str = "Keep on top isn't available";

/// `MAX_NOTES_TEXT_LENGTH`.
pub const MAX_TEXT_LENGTH: usize = 1_000_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn electron_strings_stay_exact() {
        assert_eq!(WINDOW_NAME, "Notes");
        assert_eq!(PLACEHOLDER, "Notes for this recording…");
        assert_eq!(ARIA_LABEL, "Notes for this recording");
        assert_eq!(HIDDEN_FROM_CAPTURE, "Hidden from recordings and streams");
        assert_eq!(
            CAPTURE_EXPOSED_TITLE,
            "These notes can appear in your recording"
        );
        assert_eq!(
            CAPTURE_EXPOSED_BODY,
            "Videorc couldn't hide this window from screen capture. Keep it off the screen you capture, or close it."
        );
        assert_eq!(
            LOAD_FAILED,
            "Couldn't open your notes. Nothing was changed."
        );
        assert_eq!(
            SAVE_FAILED,
            "Couldn't save your notes. Your text is still here."
        );
        assert_eq!(RETRY, "Retry");
        assert_eq!(TEXT_SIZE, "Text size");
        assert_eq!(SAVE_SAVED, "Saved");
        assert_eq!(SAVE_SAVING, "Saving…");
        assert_eq!(SAVE_FAILED_LABEL, "Not saved");
        assert_eq!(PIN_FAILED, "Couldn't keep on top");
        assert_eq!(PIN_UNAVAILABLE, "Keep on top isn't available");
        assert_eq!(MAX_TEXT_LENGTH, 1_000_000);
    }
}
