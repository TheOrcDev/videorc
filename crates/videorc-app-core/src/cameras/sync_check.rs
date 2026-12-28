//! The Sync check's dialog from its opening to its closing (plan 279 M8):
//! which check on the backend is its own, and what an answer that comes late
//! still changes.

use super::sync::{
    CameraSyncCheckStatus, CameraSyncPhase, CameraSyncResult, CheckFailure, CheckNeeds, CheckStage,
};

#[derive(Debug, Default)]
pub struct CheckRun {
    stage: CheckStage,
    /// The newest the backend said about the dialog's own check, once it
    /// named it.
    last: Option<CameraSyncCheckStatus>,
    /// Counts the starts and ends: an answer to an earlier start changes
    /// nothing.
    run: u64,
}

/// How far a check is. What is asked for and what the backend tells on its
/// own come different ways, so an older one can arrive last.
fn progress(status: &CameraSyncCheckStatus) -> (u8, u32) {
    let phase = match status.phase {
        CameraSyncPhase::Idle => 0,
        CameraSyncPhase::Listening => 1,
        CameraSyncPhase::Measuring => 2,
        CameraSyncPhase::Done | CameraSyncPhase::Failed => 3,
    };
    (phase, status.claps)
}

impl CheckRun {
    pub fn stage(&self) -> &CheckStage {
        &self.stage
    }

    /// Asks for a check. The answer comes with what this returns.
    pub fn start(&mut self) -> u64 {
        self.end(CheckStage::Listening { claps: 0 });
        self.run
    }

    /// The answer to the start `run`: the check it began or found running, or
    /// the code it was refused with. Whether that check has nobody to show it
    /// any more, so it has to be cancelled.
    pub fn answered(
        &mut self,
        run: u64,
        answer: Result<CameraSyncCheckStatus, &str>,
        needs: &CheckNeeds,
    ) -> bool {
        if self.run != run {
            // A newer start of the dialog is given this same check.
            return answer.is_ok() && !self.stage.is_running();
        }
        match answer {
            Ok(status) => {
                self.stage = CheckStage::of(&status, needs);
                self.last = Some(status);
            }
            Err(code) => self.end(CheckStage::refused(code)),
        }
        false
    }

    /// What the backend says about its newest check. The results, once, as
    /// the dialog's own ends with them.
    pub fn heard(
        &mut self,
        status: &CameraSyncCheckStatus,
        needs: &CheckNeeds,
    ) -> Option<Vec<CameraSyncResult>> {
        let last = self.last.as_ref()?;
        if !self.stage.is_running()
            || status.check != last.check
            || progress(status) < progress(last)
        {
            return None;
        }
        self.stage = CheckStage::of(status, needs);
        self.last = Some(status.clone());
        match &self.stage {
            CheckStage::Done(results) => Some(results.clone()),
            _ => None,
        }
    }

    /// The backend went away, and a running check with it.
    pub fn disconnected(&mut self) {
        if self.stage.is_running() {
            self.end(CheckStage::Failed(CheckFailure::Reconnecting));
        }
    }

    /// The dialog closed. Whether its check has to be cancelled; one that
    /// wasn't answered yet is cancelled by its answer.
    pub fn close(&mut self) -> bool {
        let cancel = self.stage.is_running() && self.last.is_some();
        self.end(CheckStage::Start);
        cancel
    }

    fn end(&mut self, stage: CheckStage) {
        self.run += 1;
        self.last = None;
        self.stage = stage;
    }

    /// `cameras-parity-seed`: the dialog as `status` has it.
    #[cfg(debug_assertions)]
    pub fn show(&mut self, status: &CameraSyncCheckStatus, needs: &CheckNeeds) {
        self.end(CheckStage::of(status, needs));
    }
}

#[cfg(test)]
#[path = "sync_check_tests.rs"]
mod tests;
