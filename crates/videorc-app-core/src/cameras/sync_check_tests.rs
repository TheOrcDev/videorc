use super::*;

fn status(check: u64, phase: CameraSyncPhase, claps: u32) -> CameraSyncCheckStatus {
    let cameras = vec![CameraSyncResult {
        camera_id: "desk".into(),
        delay_ms: Some(40),
        miss: None,
    }];
    CameraSyncCheckStatus {
        check,
        phase,
        claps,
        cameras: if phase == CameraSyncPhase::Done {
            cameras
        } else {
            Vec::new()
        },
        failure: None,
    }
}

fn listening(check: u64, claps: u32) -> CameraSyncCheckStatus {
    status(check, CameraSyncPhase::Listening, claps)
}

fn started(check: u64) -> CheckRun {
    let mut dialog = CheckRun::default();
    let run = dialog.start();
    assert!(!dialog.answered(run, Ok(listening(check, 0)), &needs()));
    dialog
}

fn needs() -> CheckNeeds {
    CheckNeeds::default()
}

#[test]
fn a_check_is_followed_to_its_results_once() {
    let mut dialog = started(2);
    // The one before it, still the newest the app heard of.
    assert_eq!(
        dialog.heard(&status(1, CameraSyncPhase::Done, 3), &needs()),
        None
    );
    assert_eq!(dialog.stage(), &CheckStage::Listening { claps: 0 });
    dialog.heard(&listening(2, 2), &needs());
    // An answer that was on its way when the clap was heard.
    dialog.heard(&listening(2, 1), &needs());
    assert_eq!(dialog.stage(), &CheckStage::Listening { claps: 2 });
    let done = status(2, CameraSyncPhase::Done, 3);
    assert_eq!(
        dialog.heard(&done, &needs()).as_ref(),
        Some(&done.cameras),
        "saved as it ends"
    );
    assert_eq!(dialog.heard(&done, &needs()), None, "and only then");
    assert_eq!(dialog.stage(), &CheckStage::Done(done.cameras));
}

#[test]
fn a_check_that_already_ran_is_shown_where_it_is() {
    let mut dialog = CheckRun::default();
    let run = dialog.start();
    dialog.answered(run, Ok(listening(4, 2)), &needs());
    assert_eq!(dialog.stage(), &CheckStage::Listening { claps: 2 });
}

#[test]
fn closing_ends_the_check_also_before_the_backend_answered() {
    let mut dialog = started(1);
    assert!(dialog.close());
    assert!(!dialog.close(), "once");

    let run = dialog.start();
    assert!(!dialog.close(), "no check to name yet");
    assert!(dialog.answered(run, Ok(listening(2, 0)), &needs()));
    assert_eq!(dialog.stage(), &CheckStage::Start);
    let run = dialog.start();
    dialog.close();
    assert!(!dialog.answered(run, Err("sync-check-busy"), &needs()));
    assert_eq!(dialog.stage(), &CheckStage::Start);
}

/// Closed and opened again at once: both starts are given the same check.
#[test]
fn a_late_answer_does_not_end_the_check_of_the_dialog_opened_after_it() {
    let mut dialog = CheckRun::default();
    let first = dialog.start();
    dialog.close();
    let second = dialog.start();
    assert!(!dialog.answered(first, Ok(listening(1, 0)), &needs()));
    assert!(!dialog.answered(second, Ok(listening(1, 0)), &needs()));
    dialog.heard(&listening(1, 1), &needs());
    assert_eq!(dialog.stage(), &CheckStage::Listening { claps: 1 });
}

#[test]
fn a_backend_that_went_away_ends_the_check_for_good() {
    let gone = CheckStage::Failed(CheckFailure::Reconnecting);
    let mut dialog = CheckRun::default();
    let run = dialog.start();
    dialog.disconnected();
    assert_eq!(dialog.stage(), &gone);
    assert!(
        dialog.answered(run, Ok(listening(1, 0)), &needs()),
        "nobody shows it"
    );
    assert_eq!(dialog.stage(), &gone);

    // The next backend counts its checks from the start again.
    let mut dialog = started(1);
    dialog.disconnected();
    assert_eq!(
        dialog.heard(&status(1, CameraSyncPhase::Done, 3), &needs()),
        None
    );
    assert_eq!(dialog.stage(), &gone);
    dialog.close();
    dialog.disconnected();
    assert_eq!(dialog.stage(), &CheckStage::Start, "only a running one");
}
