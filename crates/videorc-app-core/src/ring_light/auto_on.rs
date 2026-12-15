//! Auto-on (plan 263 R5, owner Q6: offered, off by default): with "Turn on
//! when I record or go live" on, a recording or a livestream starting turns
//! the light on, and the session ending turns it off only if auto-on turned
//! it on. This computer's cloud room on air or recording counts as going
//! live (`guard_capture_state` already reads it as Streaming or Recording).

use crate::desktop::capture_state::MainCaptureState;

/// What auto-on asks of the light after a capture state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoOnStep {
    TurnOn,
    TurnOff,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AutoOn {
    /// A session (recording or live) runs now.
    active: bool,
    /// Auto-on turned the light on for this session and it is still on.
    turned_on: bool,
}

/// Recording or live: the states auto-on starts on. Starting waits for one
/// of them; Stopping still belongs to the session.
fn session_running(state: MainCaptureState) -> bool {
    matches!(
        state,
        MainCaptureState::Recording | MainCaptureState::Streaming
    )
}

/// The session is over: idle or failed. Unknown (a lost backend) is not an
/// end: the light stays as it is until the state is known.
fn session_over(state: MainCaptureState) -> bool {
    matches!(state, MainCaptureState::Idle | MainCaptureState::Failed)
}

impl AutoOn {
    /// The capture state now, whether auto-on is on in the settings, and
    /// whether the light is on. Answers what to do, if anything.
    pub fn observe(
        &mut self,
        state: MainCaptureState,
        enabled: bool,
        light_on: bool,
    ) -> Option<AutoOnStep> {
        // The streamer turned it off mid-session: the session no longer owns
        // it, so the end leaves it alone.
        if !light_on {
            self.turned_on = false;
        }
        if session_running(state) && !self.active {
            self.active = true;
            if enabled && !light_on {
                self.turned_on = true;
                return Some(AutoOnStep::TurnOn);
            }
            return None;
        }
        if session_over(state) && self.active {
            self.active = false;
            if std::mem::take(&mut self.turned_on) && light_on {
                return Some(AutoOnStep::TurnOff);
            }
        }
        None
    }

    /// The streamer turned the light on or off by hand (the button, ⌘K, the
    /// shortcut, a remote key): the light is theirs now, and the session's
    /// end leaves it as it is (Neon review 5).
    pub fn user_changed(&mut self) {
        self.turned_on = false;
    }

    /// The turn on it asked for did not happen (the flash limit, no screen,
    /// unavailable): the session does not own the light.
    pub fn turn_on_refused(&mut self) {
        self.turned_on = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::capture_state::{CloudRoomActivity, guard_capture_state};
    use MainCaptureState::*;

    #[test]
    fn on_at_recording_and_off_at_the_end() {
        let mut auto = AutoOn::default();
        assert_eq!(auto.observe(Idle, true, false), None);
        assert_eq!(auto.observe(Starting, true, false), None);
        assert_eq!(
            auto.observe(Recording, true, false),
            Some(AutoOnStep::TurnOn)
        );
        assert_eq!(auto.observe(Recording, true, true), None);
        assert_eq!(auto.observe(Stopping, true, true), None);
        assert_eq!(auto.observe(Idle, true, true), Some(AutoOnStep::TurnOff));
        assert_eq!(auto.observe(Idle, true, false), None);
    }

    #[test]
    fn on_at_streaming_and_a_cloud_room_live() {
        let mut auto = AutoOn::default();
        assert_eq!(
            auto.observe(Streaming, true, false),
            Some(AutoOnStep::TurnOn)
        );
        assert_eq!(auto.observe(Failed, true, true), Some(AutoOnStep::TurnOff));

        let mut room = AutoOn::default();
        let live = guard_capture_state(Idle, Some(CloudRoomActivity::Live));
        assert_eq!(room.observe(live, true, false), Some(AutoOnStep::TurnOn));
        let ended = guard_capture_state(Idle, None);
        assert_eq!(room.observe(ended, true, true), Some(AutoOnStep::TurnOff));
    }

    #[test]
    fn off_by_default_and_never_off_when_it_did_not_turn_it_on() {
        let mut auto = AutoOn::default();
        assert_eq!(
            auto.observe(Recording, false, false),
            None,
            "off by default"
        );
        assert_eq!(auto.observe(Idle, false, false), None);

        // On before the session: the session's end leaves it on.
        let mut manual = AutoOn::default();
        assert_eq!(manual.observe(Recording, true, true), None);
        assert_eq!(manual.observe(Idle, true, true), None);
    }

    #[test]
    fn turned_off_mid_session_or_refused_is_not_turned_off_again() {
        let mut auto = AutoOn::default();
        assert_eq!(
            auto.observe(Recording, true, false),
            Some(AutoOnStep::TurnOn)
        );
        // The streamer turns it off, then on again by hand.
        assert_eq!(auto.observe(Recording, true, false), None);
        assert_eq!(auto.observe(Recording, true, true), None);
        assert_eq!(auto.observe(Idle, true, true), None, "theirs now");

        let mut refused = AutoOn::default();
        assert_eq!(
            refused.observe(Recording, true, false),
            Some(AutoOnStep::TurnOn)
        );
        refused.turn_on_refused();
        assert_eq!(refused.observe(Idle, true, false), None);
    }

    /// Neon review 5: off and on again by hand mid-session, with no
    /// capture-state change between, still makes the light the streamer's.
    #[test]
    fn a_hand_change_mid_session_is_never_undone_at_the_end() {
        let mut auto = AutoOn::default();
        assert_eq!(
            auto.observe(Recording, true, false),
            Some(AutoOnStep::TurnOn)
        );
        auto.user_changed();
        auto.user_changed();
        assert_eq!(auto.observe(Idle, true, true), None);
    }

    #[test]
    fn a_lost_backend_is_not_the_end() {
        let mut auto = AutoOn::default();
        assert_eq!(
            auto.observe(Recording, true, false),
            Some(AutoOnStep::TurnOn)
        );
        assert_eq!(auto.observe(Unknown, true, true), None);
        assert_eq!(auto.observe(Idle, true, true), Some(AutoOnStep::TurnOff));
    }
}
