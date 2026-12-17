//! The supervisor's hold while Windows ends the session (B8).
//!
//! When the person signs out (or shuts down, or restarts), Windows ends
//! every process of the session that owns no window before it asks the
//! first window: the backend and its FFmpeg go about 100 ms before the main
//! window hears `WM_QUERYENDSESSION`, with exit code `0x40010004`, whatever
//! flags they were started with. A backend started during that screen dies
//! within milliseconds too, so restarting it only spends the crash budget
//! and ends in "Restart Videorc to recover".
//!
//! So while Windows asks, the supervisor holds every restart:
//!
//! - **Query** (`WM_QUERYENDSESSION`): restarts wait. A backend already
//!   gone, or one that goes while the screen is up, is noted as lost.
//! - **End, cancelled** (`WM_ENDSESSION(FALSE)`, the person pressed Cancel):
//!   the hold clears; a lost backend is started once, fresh, with the crash
//!   budget reset (a sign-out is not a crash).
//! - **End, ending** (`WM_ENDSESSION(TRUE)`): the session ends and the app
//!   with it: nothing is restarted.
//!
//! Pure, so the decisions are tested as data; the supervisor acts on them.
//! Off Windows nothing ever sends a signal, and every exit restarts as
//! before.

/// What the main window heard from Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEndSignal {
    /// `WM_QUERYENDSESSION`: Windows asks whether the session may end.
    Query,
    /// `WM_ENDSESSION`: `ending` is its wParam (false: the person pressed
    /// Cancel, or another app refused).
    End { ending: bool },
}

/// Where the session end is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HoldPhase {
    /// No session end under way: restarts as usual.
    #[default]
    Open,
    /// Windows asked: restarts wait. `lost`: the backend is gone.
    Asked { lost: bool },
    /// The session is ending: nothing restarts. `lost` as above, kept in
    /// case Windows calls it off after all.
    Ending { lost: bool },
}

/// What the supervisor does with a backend that just ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterExit {
    /// No session end: the restart ladder decides, as before.
    Restart,
    /// Windows is asking: wait for its answer.
    Hold,
    /// The session is ending: stay down until the app quits.
    StayDown,
}

/// What the supervisor does after a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterSignal {
    /// Nothing changes for the backend.
    Nothing,
    /// The session end was called off with the backend gone: start it once,
    /// fresh, with the crash budget reset.
    RestartFresh,
}

/// The hold ([`HoldPhase`]) and its transitions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionEndHold {
    phase: HoldPhase,
}

impl SessionEndHold {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn phase(&self) -> HoldPhase {
        self.phase
    }

    /// Restarts wait (Windows asked, or the session is ending).
    pub fn holding(&self) -> bool {
        self.phase != HoldPhase::Open
    }

    /// A signal from the main window. A cancel clears the hold whatever
    /// came before it, so a hold never outlives the session end it was for.
    pub fn signal(&mut self, signal: SessionEndSignal) -> AfterSignal {
        match (signal, self.phase) {
            (SessionEndSignal::Query, HoldPhase::Open) => {
                self.phase = HoldPhase::Asked { lost: false };
                AfterSignal::Nothing
            }
            // Asked again (Windows can repeat the query), or asked after it
            // said the session ends: no change.
            (SessionEndSignal::Query, _) => AfterSignal::Nothing,
            (SessionEndSignal::End { ending: true }, phase) => {
                self.phase = HoldPhase::Ending {
                    lost: Self::lost_in(phase),
                };
                AfterSignal::Nothing
            }
            (SessionEndSignal::End { ending: false }, phase) => {
                self.phase = HoldPhase::Open;
                if Self::lost_in(phase) {
                    AfterSignal::RestartFresh
                } else {
                    AfterSignal::Nothing
                }
            }
        }
    }

    /// The backend ended (or a restart is still waiting for its delay, or
    /// the restarts gave up): restart as usual, or hold.
    pub fn backend_exited(&mut self) -> AfterExit {
        match self.phase {
            HoldPhase::Open => AfterExit::Restart,
            HoldPhase::Asked { .. } => {
                self.phase = HoldPhase::Asked { lost: true };
                AfterExit::Hold
            }
            HoldPhase::Ending { .. } => {
                self.phase = HoldPhase::Ending { lost: true };
                AfterExit::StayDown
            }
        }
    }

    fn lost_in(phase: HoldPhase) -> bool {
        match phase {
            HoldPhase::Open => false,
            HoldPhase::Asked { lost } | HoldPhase::Ending { lost } => lost,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SessionEndSignal::{End, Query};

    #[test]
    fn with_no_session_end_every_exit_restarts_as_before() {
        let mut hold = SessionEndHold::new();
        assert!(!hold.holding());
        assert_eq!(hold.backend_exited(), AfterExit::Restart);
        assert_eq!(hold.backend_exited(), AfterExit::Restart);
        assert_eq!(hold.phase(), HoldPhase::Open);
    }

    #[test]
    fn a_query_holds_restarts() {
        let mut hold = SessionEndHold::new();
        assert_eq!(hold.signal(Query), AfterSignal::Nothing);
        assert!(hold.holding());
        assert_eq!(hold.backend_exited(), AfterExit::Hold);
        assert_eq!(hold.phase(), HoldPhase::Asked { lost: true });
        // A second exit while held (a restart that was already under way)
        // holds too.
        assert_eq!(hold.backend_exited(), AfterExit::Hold);
    }

    #[test]
    fn cancel_after_the_backend_went_restarts_it_once_and_clears_the_hold() {
        let mut hold = SessionEndHold::new();
        hold.signal(Query);
        hold.backend_exited();
        assert_eq!(
            hold.signal(End { ending: false }),
            AfterSignal::RestartFresh
        );
        assert!(!hold.holding());
        // Once: a second cancel has nothing to restart.
        assert_eq!(hold.signal(End { ending: false }), AfterSignal::Nothing);
        // No leak: the next exit restarts through the ladder again.
        assert_eq!(hold.backend_exited(), AfterExit::Restart);
    }

    #[test]
    fn the_backend_gone_before_windows_asked_is_restarted_after_cancel() {
        // Windows ends the backend about 100 ms before it asks the window:
        // the supervisor is waiting out a restart delay when the query lands
        // and reports the backend as gone.
        let mut hold = SessionEndHold::new();
        hold.signal(Query);
        assert_eq!(hold.backend_exited(), AfterExit::Hold);
        assert_eq!(
            hold.signal(End { ending: false }),
            AfterSignal::RestartFresh
        );
    }

    #[test]
    fn cancel_with_the_backend_still_running_restarts_nothing() {
        let mut hold = SessionEndHold::new();
        hold.signal(Query);
        assert_eq!(hold.signal(End { ending: false }), AfterSignal::Nothing);
        assert!(!hold.holding());
        assert_eq!(hold.backend_exited(), AfterExit::Restart);
    }

    #[test]
    fn a_session_that_ends_restarts_nothing() {
        let mut hold = SessionEndHold::new();
        hold.signal(Query);
        hold.backend_exited();
        assert_eq!(hold.signal(End { ending: true }), AfterSignal::Nothing);
        assert_eq!(hold.phase(), HoldPhase::Ending { lost: true });
        assert_eq!(hold.backend_exited(), AfterExit::StayDown);
        // A late query changes nothing.
        assert_eq!(hold.signal(Query), AfterSignal::Nothing);
        assert_eq!(hold.backend_exited(), AfterExit::StayDown);
    }

    #[test]
    fn an_ending_windows_calls_off_after_all_still_gets_its_one_restart() {
        let mut hold = SessionEndHold::new();
        hold.signal(Query);
        hold.signal(End { ending: true });
        assert_eq!(hold.backend_exited(), AfterExit::StayDown);
        assert_eq!(
            hold.signal(End { ending: false }),
            AfterSignal::RestartFresh
        );
        assert_eq!(hold.backend_exited(), AfterExit::Restart);
    }

    #[test]
    fn an_end_with_no_query_never_leaves_a_hold() {
        let mut hold = SessionEndHold::new();
        assert_eq!(hold.signal(End { ending: false }), AfterSignal::Nothing);
        assert!(!hold.holding());
        assert_eq!(hold.backend_exited(), AfterExit::Restart);
    }

    #[test]
    fn repeated_queries_keep_one_hold_and_one_restart() {
        let mut hold = SessionEndHold::new();
        hold.signal(Query);
        hold.backend_exited();
        hold.signal(Query);
        assert_eq!(hold.phase(), HoldPhase::Asked { lost: true });
        assert_eq!(
            hold.signal(End { ending: false }),
            AfterSignal::RestartFresh
        );
        assert_eq!(hold.signal(End { ending: false }), AfterSignal::Nothing);
    }
}
