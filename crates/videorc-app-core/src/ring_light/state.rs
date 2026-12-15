//! The ring light's state machine (plan 263, "State machine").
//!
//! ```text
//! Off --turn on--> Arming --confirmed, or no Videorc capture shows that screen--> On
//! Arming --1 s without confirmation--> On + "shows in your screen capture" (Q5)
//! On --display removed--> Lost(display) --same display back, same run--> Arming
//! Arming/On/Lost --turn off / main window closes / quit--> Off
//! any --platform can't draw over other apps--> Unavailable(reason)
//! ```
//!
//! While `Arming` the panel is on screen with its layers clear, so Videorc's
//! capture can list it and leave it out before any light shows. The
//! streamer's own turn on and off pass the flash limiter; the main window
//! closing always turns it off.

use std::time::{Duration, Instant};

use super::displays::{DisplayId, ScreenInfo, Target, target_display};
use super::flash::FlashLimiter;

/// How long `Arming` waits for Videorc's capture to confirm it left the
/// light out, before it shows the light anyway and says so (owner, Q5).
pub const ARMING_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether Videorc's own capture leaves the light out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exclusion {
    /// The running capture listed the light's window in its filter.
    Confirmed,
    /// No Videorc capture shows this screen.
    NotNeeded,
    /// Not confirmed in time: the light shows in the screen capture.
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RingLightState {
    Off,
    /// On screen and clear, waiting for the capture to leave it out.
    Arming {
        display: DisplayId,
        since: Instant,
    },
    On {
        display: DisplayId,
        exclusion: Exclusion,
    },
    /// The lit screen was disconnected. It comes back with it, this run.
    Lost {
        display: DisplayId,
    },
    /// This platform can't draw over other apps; the reason is the
    /// control's disabled reason.
    Unavailable {
        reason: String,
    },
}

impl RingLightState {
    /// The screen it is on, arming on, or lost from.
    pub fn display(&self) -> Option<&DisplayId> {
        match self {
            RingLightState::Arming { display, .. }
            | RingLightState::On { display, .. }
            | RingLightState::Lost { display } => Some(display),
            RingLightState::Off | RingLightState::Unavailable { .. } => None,
        }
    }

    /// The streamer has it on (lit, arming or waiting for its screen): the
    /// toggle reads pressed and the status bar chip shows.
    pub fn is_on(&self) -> bool {
        matches!(
            self,
            RingLightState::Arming { .. } | RingLightState::On { .. } | RingLightState::Lost { .. }
        )
    }

    /// The panel is on screen (arming or lit).
    pub fn panel_shown(&self) -> bool {
        matches!(
            self,
            RingLightState::Arming { .. } | RingLightState::On { .. }
        )
    }

    /// The light itself shows (the layers are drawn).
    pub fn lit(&self) -> bool {
        matches!(self, RingLightState::On { .. })
    }

    /// The light shows in Videorc's screen capture (Q5's line).
    pub fn shows_in_capture(&self) -> bool {
        matches!(
            self,
            RingLightState::On {
                exclusion: Exclusion::Unconfirmed,
                ..
            }
        )
    }

    /// A short word for logs and the smoke read-back.
    pub fn id(&self) -> &'static str {
        match self {
            RingLightState::Off => "off",
            RingLightState::Arming { .. } => "arming",
            RingLightState::On { .. } => "on",
            RingLightState::Lost { .. } => "lost",
            RingLightState::Unavailable { .. } => "unavailable",
        }
    }
}

/// The machine, with its flash limiter.
#[derive(Debug, Clone)]
pub struct RingLight {
    state: RingLightState,
    flashes: FlashLimiter,
    /// The main window is open (shown or minimised). The light lives only
    /// while it is (owner, Q2): on macOS a closed main window only hides,
    /// and the app stays in the Dock, so every way to turn the light on
    /// (the shortcut, a remote key, auto-on) is refused until it is back.
    main_window_open: bool,
}

impl Default for RingLight {
    fn default() -> Self {
        Self {
            state: RingLightState::Off,
            flashes: FlashLimiter::default(),
            main_window_open: true,
        }
    }
}

impl RingLight {
    pub fn state(&self) -> &RingLightState {
        &self.state
    }

    fn set(&mut self, next: RingLightState) -> bool {
        if self.state == next {
            return false;
        }
        self.state = next;
        true
    }

    fn arm(display: DisplayId, now: Instant) -> RingLightState {
        RingLightState::Arming {
            display,
            since: now,
        }
    }

    /// The streamer turns it on, aimed at `target`. Answers whether the
    /// state changed: nothing changes while it is already on, unavailable,
    /// or past the flash limit, or with no screen at all.
    pub fn turn_on(&mut self, target: Target, now: Instant) -> bool {
        if self.state != RingLightState::Off || !self.main_window_open {
            return false;
        }
        let next = match target {
            Target::Screen(display) => Self::arm(display, now),
            Target::Missing(display) => RingLightState::Lost { display },
            Target::NoScreens => return false,
        };
        if !self.flashes.allow(now) {
            return false;
        }
        self.set(next)
    }

    /// The streamer turns it off. Past the flash limit nothing changes.
    pub fn turn_off(&mut self, now: Instant) -> bool {
        if !self.state.is_on() || !self.flashes.allow(now) {
            return false;
        }
        self.set(RingLightState::Off)
    }

    /// One press of the toggle (the button, the shortcut, ⌘K).
    pub fn toggle(&mut self, target: Target, now: Instant) -> bool {
        if self.state.is_on() {
            self.turn_off(now)
        } else {
            self.turn_on(target, now)
        }
    }

    /// The main window closed, or the app quits: off, always.
    pub fn main_window_closed(&mut self) -> bool {
        self.main_window_open = false;
        if matches!(self.state, RingLightState::Unavailable { .. }) {
            return false;
        }
        self.set(RingLightState::Off)
    }

    /// The main window is back (the Dock's click on macOS): the light may be
    /// turned on again. It stays off until it is (Q3).
    pub fn main_window_shown(&mut self) {
        self.main_window_open = true;
    }

    pub fn main_window_open(&self) -> bool {
        self.main_window_open
    }

    /// The presenter could not draw it: off, not "on" with nothing drawn.
    /// Not limited: the streamer did not ask for this change.
    pub fn failed_to_show(&mut self) -> bool {
        if !self.state.panel_shown() {
            return false;
        }
        self.set(RingLightState::Off)
    }

    /// A platform that can never leave the light out of a capture of its
    /// screen (Linux): arming settles at once to "shows in your screen
    /// capture" instead of waiting out [`ARMING_TIMEOUT`] for nothing.
    pub fn exclusion_impossible(&mut self) -> bool {
        let RingLightState::Arming { display, .. } = &self.state else {
            return self.exclusion_lost();
        };
        let display = display.clone();
        self.set(RingLightState::On {
            display,
            exclusion: Exclusion::Unconfirmed,
        })
    }

    /// The streamer picked another screen while it is on: it arms there.
    pub fn retarget(&mut self, target: Target, now: Instant) -> bool {
        if !self.state.is_on() {
            return false;
        }
        let next = match target {
            Target::Screen(display) => {
                if self.state.panel_shown() && self.state.display() == Some(&display) {
                    return false;
                }
                Self::arm(display, now)
            }
            Target::Missing(display) => RingLightState::Lost { display },
            Target::NoScreens => return false,
        };
        self.set(next)
    }

    /// Videorc's capture listed the light's window in its filter.
    pub fn exclusion_confirmed(&mut self) -> bool {
        self.settle(Exclusion::Confirmed)
    }

    /// No Videorc capture shows the light's screen.
    pub fn exclusion_not_needed(&mut self) -> bool {
        self.settle(Exclusion::NotNeeded)
    }

    fn settle(&mut self, exclusion: Exclusion) -> bool {
        let display = match &self.state {
            RingLightState::Arming { display, .. } | RingLightState::On { display, .. } => {
                display.clone()
            }
            _ => return false,
        };
        self.set(RingLightState::On { display, exclusion })
    }

    /// A capture now shows the light's screen without it in the filter (a
    /// rebuilt capture, a new screen source): it shows in the capture until
    /// confirmed again.
    pub fn exclusion_lost(&mut self) -> bool {
        let RingLightState::On { display, exclusion } = &self.state else {
            return false;
        };
        if *exclusion == Exclusion::Unconfirmed {
            return false;
        }
        let display = display.clone();
        self.set(RingLightState::On {
            display,
            exclusion: Exclusion::Unconfirmed,
        })
    }

    /// Time passes: `Arming` for [`ARMING_TIMEOUT`] shows the light and says
    /// it shows in the capture (Q5).
    pub fn tick(&mut self, now: Instant) -> bool {
        let RingLightState::Arming { display, since } = &self.state else {
            return false;
        };
        if now.saturating_duration_since(*since) < ARMING_TIMEOUT {
            return false;
        }
        let display = display.clone();
        self.set(RingLightState::On {
            display,
            exclusion: Exclusion::Unconfirmed,
        })
    }

    /// When the next [`Self::tick`] matters (the arming deadline).
    pub fn deadline(&self) -> Option<Instant> {
        match &self.state {
            RingLightState::Arming { since, .. } => Some(*since + ARMING_TIMEOUT),
            _ => None,
        }
    }

    /// The connected screens changed (plugged, unplugged, rearranged, a lid
    /// closed). A lit screen that is still there keeps the light. A lit
    /// screen that left is lost, unless the streamer never picked one: then
    /// the default rule moves it (a closed lid falls to the main display).
    /// A lost screen that is back arms again.
    pub fn screens_changed(
        &mut self,
        screens: &[ScreenInfo],
        pick: Option<&DisplayId>,
        camera_builtin: Option<bool>,
        now: Instant,
    ) -> bool {
        let Some(display) = self.state.display().cloned() else {
            return false;
        };
        let present = screens.iter().any(|screen| screen.id == display);
        let lost = matches!(self.state, RingLightState::Lost { .. });
        match (lost, present) {
            (true, true) => self.set(Self::arm(display, now)),
            (true, false) if pick.is_none() => {
                match target_display(screens, None, camera_builtin) {
                    Target::Screen(other) => self.set(Self::arm(other, now)),
                    _ => false,
                }
            }
            (true, false) => false,
            (false, true) => false,
            (false, false) => {
                let next = match pick {
                    Some(_) => None,
                    None => match target_display(screens, None, camera_builtin) {
                        Target::Screen(other) => Some(Self::arm(other, now)),
                        _ => None,
                    },
                };
                self.set(next.unwrap_or(RingLightState::Lost { display }))
            }
        }
    }

    /// The platform can't draw over other apps (or can no longer).
    pub fn set_unavailable(&mut self, reason: impl Into<String>) -> bool {
        self.set(RingLightState::Unavailable {
            reason: reason.into(),
        })
    }

    /// The platform can draw again: off, never straight back on.
    pub fn set_available(&mut self) -> bool {
        if !matches!(self.state, RingLightState::Unavailable { .. }) {
            return false;
        }
        self.set(RingLightState::Off)
    }
}

#[cfg(test)]
mod tests {
    use super::super::displays::tests::screen;
    use super::*;

    fn id(name: &str) -> DisplayId {
        DisplayId::new(name)
    }

    fn on_screen(name: &str) -> Target {
        Target::Screen(id(name))
    }

    /// A machine on `studio`, armed at `now`.
    fn arming(now: Instant) -> RingLight {
        let mut light = RingLight::default();
        assert!(light.turn_on(on_screen("studio"), now));
        light
    }

    #[test]
    fn starts_off() {
        let light = RingLight::default();
        assert_eq!(light.state(), &RingLightState::Off);
        assert!(!light.state().is_on());
        assert!(!light.state().panel_shown());
        assert_eq!(light.deadline(), None);
    }

    #[test]
    fn off_to_arming_to_on_when_confirmed() {
        let now = Instant::now();
        let mut light = arming(now);
        assert_eq!(
            light.state(),
            &RingLightState::Arming {
                display: id("studio"),
                since: now
            }
        );
        assert!(light.state().panel_shown());
        assert!(!light.state().lit(), "clear while arming");
        assert_eq!(light.deadline(), Some(now + ARMING_TIMEOUT));
        assert!(light.exclusion_confirmed());
        assert_eq!(
            light.state(),
            &RingLightState::On {
                display: id("studio"),
                exclusion: Exclusion::Confirmed
            }
        );
        assert!(light.state().lit());
        assert!(!light.state().shows_in_capture());
        assert!(!light.exclusion_confirmed(), "already confirmed");
    }

    #[test]
    fn arming_to_on_when_no_capture_shows_the_screen() {
        let now = Instant::now();
        let mut light = arming(now);
        assert!(light.exclusion_not_needed());
        assert_eq!(
            light.state(),
            &RingLightState::On {
                display: id("studio"),
                exclusion: Exclusion::NotNeeded
            }
        );
    }

    #[test]
    fn arming_times_out_after_one_second_and_says_so() {
        let now = Instant::now();
        let mut light = arming(now);
        assert!(!light.tick(now + Duration::from_millis(999)));
        assert!(light.tick(now + ARMING_TIMEOUT));
        assert_eq!(
            light.state(),
            &RingLightState::On {
                display: id("studio"),
                exclusion: Exclusion::Unconfirmed
            }
        );
        assert!(light.state().shows_in_capture());
        assert!(
            !light.tick(now + Duration::from_secs(5)),
            "only arming ticks"
        );
        // A late confirmation clears the line.
        assert!(light.exclusion_confirmed());
        assert!(!light.state().shows_in_capture());
        // A rebuilt capture without it puts the line back.
        assert!(light.exclusion_lost());
        assert!(light.state().shows_in_capture());
        assert!(!light.exclusion_lost());
    }

    #[test]
    fn turn_off_from_arming_on_and_lost() {
        let start = Instant::now();
        let second = Duration::from_secs(2);

        let mut light = arming(start);
        assert!(light.turn_off(start + second));
        assert_eq!(light.state(), &RingLightState::Off);

        let mut light = arming(start);
        light.exclusion_confirmed();
        assert!(light.turn_off(start + second));
        assert_eq!(light.state(), &RingLightState::Off);

        let mut light = RingLight::default();
        assert!(light.turn_on(Target::Missing(id("studio")), start));
        assert_eq!(
            light.state(),
            &RingLightState::Lost {
                display: id("studio")
            }
        );
        assert!(light.turn_off(start + second));
        assert_eq!(light.state(), &RingLightState::Off);
        assert!(!light.turn_off(start + second * 2), "already off");
    }

    #[test]
    fn the_main_window_closing_always_turns_it_off() {
        let start = Instant::now();
        let mut light = RingLight::default();
        // Use up the flash limit first: closing is not limited.
        light.turn_on(on_screen("studio"), start);
        light.turn_off(start);
        light.turn_on(on_screen("studio"), start);
        assert!(!light.turn_off(start), "the fourth change is dropped");
        assert!(light.state().is_on());
        assert!(light.main_window_closed());
        assert_eq!(light.state(), &RingLightState::Off);
        assert!(!light.main_window_closed());
    }

    #[test]
    fn a_fourth_toggle_in_one_second_is_dropped() {
        let start = Instant::now();
        let mut light = RingLight::default();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(light.toggle(on_screen("studio"), at(0)));
        assert!(light.toggle(on_screen("studio"), at(100)));
        assert!(light.toggle(on_screen("studio"), at(200)));
        assert!(light.state().is_on());
        assert!(!light.toggle(on_screen("studio"), at(300)));
        assert!(light.state().is_on(), "the dropped toggle changed nothing");
        assert!(light.toggle(on_screen("studio"), at(1000)));
        assert!(!light.state().is_on());
    }

    #[test]
    fn turning_on_with_no_screen_or_while_on_changes_nothing() {
        let now = Instant::now();
        let mut light = RingLight::default();
        assert!(!light.turn_on(Target::NoScreens, now));
        assert_eq!(light.state(), &RingLightState::Off);
        let mut light = arming(now);
        assert!(!light.turn_on(on_screen("laptop"), now));
        assert_eq!(light.state().display(), Some(&id("studio")));
    }

    #[test]
    fn retarget_arms_on_the_new_screen() {
        let now = Instant::now();
        let mut light = arming(now);
        light.exclusion_confirmed();
        let later = now + Duration::from_millis(500);
        assert!(!light.retarget(on_screen("studio"), later), "same screen");
        assert!(light.retarget(on_screen("laptop"), later));
        assert_eq!(
            light.state(),
            &RingLightState::Arming {
                display: id("laptop"),
                since: later
            }
        );
        assert!(light.retarget(Target::Missing(id("tv")), later));
        assert_eq!(light.state(), &RingLightState::Lost { display: id("tv") });
        let mut off = RingLight::default();
        assert!(!off.retarget(on_screen("laptop"), later), "off stays off");
    }

    #[test]
    fn a_picked_screen_is_lost_and_comes_back() {
        let now = Instant::now();
        let pick = id("studio");
        let mut light = arming(now);
        light.exclusion_confirmed();
        let laptop_only = vec![screen("laptop", true, true)];
        assert!(light.screens_changed(&laptop_only, Some(&pick), Some(true), now));
        assert_eq!(
            light.state(),
            &RingLightState::Lost {
                display: id("studio")
            }
        );
        assert!(light.state().is_on(), "the chip stays while lost");
        assert!(!light.state().panel_shown());
        assert!(!light.screens_changed(&laptop_only, Some(&pick), Some(true), now));

        let back = now + Duration::from_secs(30);
        let both = vec![screen("laptop", true, false), screen("studio", false, true)];
        assert!(light.screens_changed(&both, Some(&pick), Some(true), back));
        assert_eq!(
            light.state(),
            &RingLightState::Arming {
                display: id("studio"),
                since: back
            },
            "back through Arming"
        );
    }

    #[test]
    fn without_a_pick_a_lost_screen_falls_to_the_default_rule() {
        let now = Instant::now();
        let mut light = RingLight::default();
        light.turn_on(on_screen("laptop"), now);
        light.exclusion_confirmed();
        // The lid closes: the built-in display is gone, the main one is
        // left.
        let lid_closed = vec![screen("studio", false, true)];
        assert!(light.screens_changed(&lid_closed, None, Some(true), now));
        assert_eq!(light.state().display(), Some(&id("studio")));
        assert_eq!(light.state().id(), "arming");
        // Every screen gone: lost.
        let mut light = RingLight::default();
        light.turn_on(on_screen("laptop"), now);
        assert!(light.screens_changed(&[], None, Some(true), now));
        assert_eq!(
            light.state(),
            &RingLightState::Lost {
                display: id("laptop")
            }
        );
        // A screen comes back that is not the lost one: the rule takes it.
        assert!(light.screens_changed(&lid_closed, None, Some(true), now));
        assert_eq!(light.state().display(), Some(&id("studio")));
    }

    #[test]
    fn a_still_connected_screen_keeps_the_light() {
        let now = Instant::now();
        let mut light = arming(now);
        light.exclusion_confirmed();
        let before = light.state().clone();
        let rearranged = vec![screen("studio", false, false), screen("laptop", true, true)];
        assert!(!light.screens_changed(&rearranged, None, Some(true), now));
        assert_eq!(light.state(), &before);
        let mut off = RingLight::default();
        assert!(!off.screens_changed(&rearranged, None, None, now));
    }

    /// Neon review 3: on macOS a closed main window only hides; nothing may
    /// turn the light on until it is shown again.
    #[test]
    fn a_closed_main_window_refuses_every_turn_on_until_it_is_back() {
        let now = Instant::now();
        let mut light = arming(now);
        assert!(light.main_window_closed());
        assert!(!light.main_window_open());
        let later = now + Duration::from_secs(5);
        assert!(!light.turn_on(on_screen("studio"), later));
        assert!(!light.toggle(on_screen("studio"), later));
        assert_eq!(light.state(), &RingLightState::Off);
        light.main_window_shown();
        assert!(light.turn_on(on_screen("studio"), later));
        assert!(light.state().is_on());
    }

    /// Neon review 7: a panel that can't be drawn turns the light off.
    #[test]
    fn a_failed_show_turns_it_off_and_never_settles_on() {
        let now = Instant::now();
        let mut light = arming(now);
        assert!(light.failed_to_show());
        assert_eq!(light.state(), &RingLightState::Off);
        assert!(!light.exclusion_confirmed(), "nothing to settle");
        assert!(!light.failed_to_show());
    }

    #[test]
    fn a_platform_that_cannot_exclude_settles_at_once() {
        let now = Instant::now();
        let mut light = arming(now);
        assert!(light.exclusion_impossible());
        assert!(light.state().shows_in_capture());
        assert_eq!(light.deadline(), None, "no arming wait");
    }

    #[test]
    fn unavailable_and_back() {
        let now = Instant::now();
        let mut light = arming(now);
        assert!(light.set_unavailable("Your desktop doesn't let apps draw over other windows."));
        assert_eq!(light.state().id(), "unavailable");
        assert!(!light.state().is_on());
        assert!(!light.turn_on(on_screen("studio"), now));
        assert!(!light.main_window_closed(), "stays unavailable");
        assert!(light.set_available());
        assert_eq!(
            light.state(),
            &RingLightState::Off,
            "never straight back on"
        );
        assert!(!light.set_available());
    }
}
