//! Which of a room's cloud recordings runs (plan 265). The comparison is here
//! beside the data because the app and the backend both hold a stop to it.

use serde::{Deserialize, Serialize};

/// One cloud recording as one backend process numbered it.
/// `CloudStatus.recording.run`, and `recordingRun` on `cloud.recording.stop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudRecordingRun {
    /// The backend process that counted: a number it picks at random. Each
    /// process counts from 1, so numbers from two of them don't compare.
    pub backend: u32,
    pub number: u64,
}

impl CloudRecordingRun {
    /// Whether these are known to be two recordings. Two processes can have
    /// numbered the same one, so that is not known to be another.
    pub fn is_another_than(self, other: Self) -> bool {
        self.backend == other.backend && self.number != other.number
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_process_s_numbers_tell_recordings_apart() {
        let run = |backend, number| CloudRecordingRun { backend, number };
        assert!(run(7, 1).is_another_than(run(7, 2)));
        assert!(!run(7, 2).is_another_than(run(7, 2)));
        // A backend that restarted mid-recording numbers it 1 again.
        assert!(!run(8, 1).is_another_than(run(7, 2)));
    }
}
