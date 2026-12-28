//! Every word of Camera sync and its check (plan 279 M8), as the owner
//! approved them, in `docs/ui-copy.md`'s voice.

use super::copy::names;

pub const TITLE: &str = "Camera sync";
pub const DESCRIPTION: &str = "Some cameras reach Videorc later than others. Videorc holds the faster ones back, so your lips match your voice after a cut.";
pub const CHECK: &str = "Check sync…";
/// ⌘K's row.
pub const CHECK_COMMAND: &str = "Check camera sync…";

pub const NOT_CHECKED: &str = "Not checked yet";
pub const NOT_LINED_UP: &str = "not lined up";
pub const FINE_TUNE: &str = "Fine-tune";
pub const RESET: &str = "Reset";
pub const FINE_TUNE_LINE: &str = "Shows this camera later (+) or earlier (−).";

pub const RECONNECTING: &str = "Videorc is reconnecting. Try again in a moment.";
pub const LOCKED_SESSION: &str = "Locked while you're recording or live.";
pub const LOCKED_ROOM: &str = "Locked while the room is open.";
pub const NO_MICROPHONE: &str = "Choose a microphone first.";
pub const MUTED: &str = "Your microphone is muted. Unmute it to check sync.";
pub const TOO_FEW_PICTURES: &str = "At least two cameras need a picture.";

/// Under Microphone sync while the check sets it.
pub const SETS_MICROPHONE: &str =
    "Set by Camera sync to match your cameras. Fine-tune a camera under Camera sync.";

pub const START_TITLE: &str = "Check camera sync";
pub const START_TEXT: &str =
    "Stand where every camera sees your hands. Then clap three times, about a second apart.";
pub const NO_PICTURE: &str = "No picture, so it's left out";
pub const CLAP_TITLE: &str = "Clap three times";
pub const MEASURING: &str = "Measuring…";
pub const DONE_TITLE: &str = "Your cameras are in sync";
pub const MISSED_TITLE: &str = "Some cameras missed your claps";
pub const MISSED: &str = "Didn't see your claps";
pub const UNMEASURED_TITLE: &str = "Some cameras couldn't be measured";
pub const TOO_SLOW_TITLE: &str = "Some cameras can't be lined up";

pub const CANCEL: &str = "Cancel";
pub const START: &str = "Start";
pub const DONE: &str = "Done";
pub const CHECK_AGAIN: &str = "Check again";
pub const TRY_AGAIN: &str = "Try again";
pub const CLOSE: &str = "Close";

/// A microphone the system gave no name.
pub const MICROPHONE: &str = "your microphone";

pub const TOO_FEW_CLAPS: &str = "Couldn't hear three claps";
pub const UNSEEN: &str = "No camera saw your claps";
pub const UNSEEN_TEXT: &str = "Move your hands into the cameras' pictures, then try again.";
pub const UNCLEAR: &str = "Couldn't measure your claps";
pub const UNCLEAR_TEXT: &str =
    "Clap firmly, about a second apart, away from other sounds and movement, then try again.";
pub const NOT_ALLOWED: &str = "Couldn't use the microphone";
pub const NOT_ALLOWED_TEXT: &str =
    "Videorc isn't allowed to use the microphone. Allow it in Settings → Permissions.";
pub const NOT_OPEN_TEXT: &str =
    "Try again. If it keeps happening, export a support bundle from Health.";
pub const STOPPED: &str = "The check stopped";
pub const SESSION_STARTED_TEXT: &str =
    "A recording or livestream started. Check again when it ends.";

pub fn late(ms: i32) -> String {
    format!("{} ms late", ms.max(0))
}

pub fn held_back(ms: u128) -> String {
    format!("held back {ms} ms")
}

pub fn checked(ago: &str) -> String {
    format!("checked {ago}")
}

/// "0 ms", "+20 ms", "−20 ms".
pub fn signed_ms(ms: i32) -> String {
    let sign = match ms {
        0 => "",
        1.. => "+",
        _ => "−",
    };
    format!("{sign}{} ms", ms.unsigned_abs())
}

pub fn fine_tune_name(name: &str) -> String {
    format!("Fine-tune {name}")
}

pub fn too_slow(slow: &[String]) -> String {
    format!(
        "{} {} too slow to line up. Videorc holds the other cameras back by 250 ms at most, so your voice may not match after a cut to {}.",
        names(slow),
        if slow.len() == 1 { "is" } else { "are" },
        if slow.len() == 1 { "it" } else { "them" },
    )
}

pub fn listens(microphone: &str) -> String {
    format!("Videorc listens through {microphone} during the check. Nothing is recorded or sent.")
}

/// `heard` claps so far: the one it waits for.
pub fn clap(heard: u32, all: u32) -> String {
    format!("Clap {} of {all}", (heard + 1).min(all))
}

pub fn missed(missed: &[String]) -> String {
    let picture = if missed.len() == 1 {
        "its picture"
    } else {
        "their pictures"
    };
    format!(
        "{} didn't see your claps. Move your hands into {picture} and check again.",
        names(missed)
    )
}

pub fn unmeasured(unmeasured: &[String]) -> String {
    format!(
        "Videorc couldn't measure your claps with {}. Clap firmly, about a second apart, away from other sounds and movement, and check again.",
        names(unmeasured)
    )
}

/// After either of them, with at least two other cameras lined up.
pub const OTHERS_LINED_UP: &str = " The other cameras are lined up.";

pub fn too_few_claps_text(microphone: &str) -> String {
    format!("Clap louder or closer to {microphone}, then try again.")
}

pub fn not_open(microphone: &str) -> String {
    format!("Couldn't open {microphone}")
}
