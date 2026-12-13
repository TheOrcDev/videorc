//! A Windows contrast theme, followed live (#2990, parity W04): Electron's
//! `@media (prefers-contrast: more)` follows it as Chromium does, and the
//! GPUI app's Increase Contrast should too.
//!
//! gpui-pre-windows keeps `WM_SETTINGCHANGE` with `SPI_SETHIGHCONTRAST` to
//! itself, so the app listens on a hidden top-level window of its own
//! (`apps/videorc/src/platform/windows/contrast.rs`; a message-only window
//! gets no broadcasts). On each message that can follow a contrast switch it
//! reads `SPI_GETHIGHCONTRAST` again and passes the value on only when it
//! changed. Which messages, and the change test, are here, pure and tested on
//! every platform.

/// `WM_SETTINGCHANGE`: a system setting changed (a contrast theme switch
/// sends it with `SPI_SETHIGHCONTRAST` in `wParam`).
pub const WM_SETTINGCHANGE: u32 = 0x001A;
/// `WM_SYSCOLORCHANGE`: the system colours changed, which a contrast theme
/// switch also does.
pub const WM_SYSCOLORCHANGE: u32 = 0x0015;

/// Whether `message` can follow a contrast theme switch, so the setting is
/// read again. Any `wParam`: some senders broadcast `WM_SETTINGCHANGE` with
/// 0, and a read that finds no change sends nothing ([`ContrastFollower`]).
pub fn rereads_contrast(message: u32) -> bool {
    matches!(message, WM_SETTINGCHANGE | WM_SYSCOLORCHANGE)
}

/// `ERROR_CLASS_ALREADY_EXISTS`: `RegisterClassExW`'s answer when this
/// process registered the class before (a class lives until the process
/// ends; the listener never unregisters it).
pub const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;

/// Whether the listener's window class can be used after `RegisterClassExW`
/// answered `atom` (0 is a refusal) with `last_error` (`GetLastError`, read
/// only on a refusal): registered now, or registered already by this
/// process. Any other refusal leaves contrast read at start only.
pub fn class_is_usable(atom: u16, last_error: u32) -> bool {
    atom != 0 || last_error == ERROR_CLASS_ALREADY_EXISTS
}

/// The last contrast passed on, so only a change is sent. The Windows
/// listener follows the contrast with its system colours (`T` is both), so a
/// switch from one contrast theme to another is passed on too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContrastFollower<T = bool> {
    last: Option<T>,
}

impl<T> Default for ContrastFollower<T> {
    fn default() -> Self {
        Self { last: None }
    }
}

impl<T: PartialEq + Clone> ContrastFollower<T> {
    /// The value read now: `Some` to pass on (the first read, or a change),
    /// `None` when it is what was last passed on.
    pub fn observe(&mut self, value: T) -> Option<T> {
        if self.last.as_ref() == Some(&value) {
            return None;
        }
        self.last = Some(value.clone());
        Some(value)
    }
}

/// `GetSysColor`'s indexes for the colours a contrast theme sets, in the
/// order of the kit's `SystemColors`: `COLOR_WINDOW`, `COLOR_WINDOWTEXT`,
/// `COLOR_HIGHLIGHT`, `COLOR_HIGHLIGHTTEXT`, `COLOR_HOTLIGHT`,
/// `COLOR_GRAYTEXT`, `COLOR_BTNFACE`, `COLOR_BTNTEXT`.
pub const SYSTEM_COLOR_INDEXES: [i32; 8] = [5, 8, 13, 14, 26, 17, 15, 18];

/// A `COLORREF` (`0x00BBGGRR`) as the kit's `0xRRGGBBAA`, opaque.
pub fn colorref_rgba(colorref: u32) -> u32 {
    let red = colorref & 0xff;
    let green = (colorref >> 8) & 0xff;
    let blue = (colorref >> 16) & 0xff;
    (red << 24) | (green << 16) | (blue << 8) | 0xff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_read_is_passed_on_either_way() {
        assert_eq!(ContrastFollower::default().observe(false), Some(false));
        assert_eq!(ContrastFollower::default().observe(true), Some(true));
    }

    #[test]
    fn only_a_change_is_passed_on() {
        let mut follower = ContrastFollower::default();
        assert_eq!(follower.observe(false), Some(false));
        assert_eq!(
            follower.observe(false),
            None,
            "an unrelated setting changed"
        );
        assert_eq!(follower.observe(true), Some(true), "a contrast theme on");
        assert_eq!(
            follower.observe(true),
            None,
            "the colour change that follows it"
        );
        assert_eq!(follower.observe(false), Some(false), "and off again");
    }

    #[test]
    fn a_switch_between_two_contrast_themes_is_passed_on() {
        let mut follower = ContrastFollower::<(bool, Option<[u32; 2]>)>::default();
        let night_sky = (true, Some([0x0000_00ff, 0xffff_ffff]));
        let desert = (true, Some([0xfffa_efff, 0x3d3d_3dff]));
        assert_eq!(follower.observe(night_sky), Some(night_sky));
        assert_eq!(follower.observe(night_sky), None, "nothing changed");
        assert_eq!(follower.observe(desert), Some(desert), "contrast stays on");
        assert_eq!(follower.observe((false, None)), Some((false, None)));
    }

    #[test]
    fn a_colorref_reads_as_rgba() {
        // COLORREF is 0x00BBGGRR.
        assert_eq!(colorref_rgba(0x0000_00ff), 0xff00_00ff, "red");
        assert_eq!(colorref_rgba(0x00ff_0000), 0x0000_ffff, "blue");
        assert_eq!(colorref_rgba(0x00ef_faff), 0xfffa_efff, "Desert's ground");
        assert_eq!(colorref_rgba(0x0000_0000), 0x0000_00ff, "black, opaque");
    }

    #[test]
    fn a_class_this_process_registered_before_is_usable() {
        assert!(class_is_usable(0xC1A5, 0), "registered now");
        assert!(
            class_is_usable(0, ERROR_CLASS_ALREADY_EXISTS),
            "a second watch() in the same process"
        );
        // ERROR_INVALID_PARAMETER, ERROR_NOT_ENOUGH_MEMORY, no error read.
        for refused in [87, 8, 0] {
            assert!(!class_is_usable(0, refused), "{refused}");
        }
    }

    #[test]
    fn setting_and_colour_changes_reread_and_nothing_else() {
        assert!(rereads_contrast(WM_SETTINGCHANGE));
        assert!(rereads_contrast(WM_SYSCOLORCHANGE));
        // WM_THEMECHANGED, WM_DWMCOLORIZATIONCOLORCHANGED, WM_PAINT, WM_TIMER.
        for other in [0x031A, 0x0320, 0x000F, 0x0113] {
            assert!(!rereads_contrast(other), "{other:#06x}");
        }
    }
}
