//! Work that finishes out of view (plan 250 S7, Electron's
//! `lib/notifications/sources/work.ts`). An MP4 export is one entry that
//! runs, then is done or failed; a clean cut, a cloud download and a clip
//! are entries with the button their toast had. Idle, a finished one waits
//! behind the bell; nothing is pinned.

use std::sync::OnceLock;

use regex::Regex;

use videorc_protocol::{CleanCutJob, CleanCutJobState, CleanCutMode};

use super::devices::CURRENT_SESSION;
use super::session::{recording_saved_key, take_actions};
use super::{Door, HealthPage, Transport, reveal_label};

/// The key prefix of a take's one entry ([`mp4_key`]).
const TAKE_PREFIX: &str = "recording-saved";
use crate::notices::toasts::{CleanCutReviewAsk, NoticeAction};
use crate::notices::types::{Action, ActionKind, Input, ProgressState, Resolution};

/// The MP4 export's running words.
pub const MP4_SAFE: &str =
    "Your recording is safe. Long recordings can take several minutes to save as MP4.";
/// A failed export's words when the reason is not the disk.
pub const MP4_ORIGINAL_SAFE: &str = "Your original recording is safe.";
/// `CLIPS_KEY`.
pub const CLIPS_KEY: &str = "clips";

fn action(id: &str, label: &str, kind: ActionKind) -> Action {
    Action {
        id: id.into(),
        label: label.into(),
        kind,
    }
}

fn reveal() -> Action {
    action("reveal", reveal_label(), ActionKind::Fix)
}

fn open_clips() -> Action {
    action("open-output", "Open Output", ActionKind::Door)
}

fn progress(key: String, state: ProgressState, title: &str) -> Input {
    Input {
        key,
        kind: "mp4".into(),
        progress: Some(state),
        title: title.into(),
        ..Input::default()
    }
}

// --- MP4 export -------------------------------------------------------------

/// `mp4Key`: the take's own entry (UI audit U8), the key "Recording saved"
/// has, so the export runs and finishes on it and a stop leaves one entry
/// per take, never "Recording saved" and "MP4 ready" side by side.
pub fn mp4_key(session_id: &str) -> String {
    recording_saved_key(Some(session_id))
}

/// `publishMp4Finalizing`: the export's progress line ("Saving MP4 · 42%"),
/// a spinner on the take's entry and no toast. The take's buttons stay, so
/// "Recording saved"'s pop-up still answers while the MP4 is written.
pub fn mp4_finalizing(session_id: &str, label: &str) -> Input {
    Input {
        detail: Some(MP4_SAFE.into()),
        actions: take_actions(Some(session_id)),
        ..progress(mp4_key(session_id), ProgressState::Running, label)
    }
}

/// `publishMp4Ready`: the take's entry is "Recording saved" again, with
/// Play and its file; rebuilt, never merged, so no running words stay.
/// Idle, it waits behind the bell (the pop-up was Stop's answer).
pub fn mp4_ready(session_id: &str) -> Input {
    Input {
        actions: take_actions(Some(session_id)),
        ..progress(mp4_key(session_id), ProgressState::Done, MP4_DONE)
    }
}

/// The take's words once its MP4 is written: the same as Stop's answer.
pub const MP4_DONE: &str = "Recording saved";

/// `exportSpaceRefusal` (`lib/user-error.ts`): the backend's no-room
/// refusal of an MP4 export, which says how much and what to do.
pub fn export_space_refusal(raw: Option<&str>) -> Option<String> {
    static REFUSAL: OnceLock<Regex> = OnceLock::new();
    let refusal = REFUSAL.get_or_init(|| {
        Regex::new(
            r"^Not enough disk space to finish the MP4 \(needs [^(),]+, [^(),]+ free\)\. Your recording is safe as MKV; free some space and use Export MP4\.$",
        )
        .expect("export space refusal")
    });
    let reason = raw?.trim();
    (!reason.is_empty() && refusal.is_match(reason)).then(|| reason.to_string())
}

/// `publishMp4ExportFailed`: a refusal for want of disk space says so; any
/// other reason stays in the log.
pub fn mp4_export_failed(session_id: &str, reason: Option<&str>) -> Input {
    Input {
        detail: Some(export_space_refusal(reason).unwrap_or_else(|| MP4_ORIGINAL_SAFE.into())),
        actions: vec![
            action("retry", "Retry export", ActionKind::Fix),
            action("play", "Play", ActionKind::Fix),
        ],
        ..progress(
            mp4_key(session_id),
            ProgressState::Failed,
            "MP4 export failed",
        )
    }
}

// --- Clean cut and cloud recordings -----------------------------------------

/// `publishCleanCutReady`.
pub fn clean_cut_ready(job_id: &str, title: &str) -> Input {
    Input {
        key: format!("clean-cut:{job_id}"),
        kind: "work-done".into(),
        title: title.into(),
        detail: Some("The original is kept.".into()),
        actions: vec![action("review", "Review", ActionKind::Door)],
        once: true,
        ..Input::default()
    }
}

/// `publishCleanCutAutoFailed`: quiet on purpose; nothing retries by
/// itself, and Clean cut has Make and Retry.
pub fn clean_cut_auto_failed(session_id: &str, reason: &str) -> Input {
    Input {
        key: format!("clean-cut-auto:{session_id}"),
        kind: "work-failed".into(),
        title: "Your clean cut didn't start".into(),
        detail: Some(reason.into()),
        actions: vec![action("open-clean-cut", "Open Clean cut", ActionKind::Door)],
        once: true,
        ..Input::default()
    }
}

/// `cleanCutAnnouncementKey`: one announcement per job and cut-list
/// revision, so a cut rendered again after edits is news again.
pub fn clean_cut_announcement_key(job: &CleanCutJob) -> String {
    format!("{}:{}", job.id, job.edl_revision)
}

/// What `announceCleanCutReady` says for a finished cut.
#[derive(Debug, Clone, PartialEq)]
pub struct CleanCutReady {
    /// `publishCleanCutReady`: "Your clean cut is ready (42:10 → 31:05)".
    pub input: Input,
    /// What its Review opens: `openCleanCut({ sessionId, jobId, mode,
    /// review: true })`, which the entry's key alone does not name.
    pub review: NoticeAction,
    /// The revision to remember ([`clean_cut_announcement_key`]).
    pub announced: String,
}

/// `announceCleanCutReady`: a completed job whose revision is not in
/// `announced` (the stored list and this window's) is said once, with
/// Review. Anything else says nothing.
pub fn clean_cut_ready_announcement(
    job: &CleanCutJob,
    announced: &[String],
) -> Option<CleanCutReady> {
    if job.state != CleanCutJobState::Completed {
        return None;
    }
    let key = clean_cut_announcement_key(job);
    if announced.contains(&key) {
        return None;
    }
    Some(CleanCutReady {
        input: clean_cut_ready(&job.id, &crate::buddy::clean_cut_view::ready_title(job)),
        review: NoticeAction::ReviewCleanCut(Box::new(CleanCutReviewAsk {
            session_id: job.source_session_id.clone(),
            job_id: job.id.clone(),
            condensed: job.mode == CleanCutMode::Condensed,
        })),
        announced: key,
    })
}

/// A Clean cut entry's button as the app's action: the door
/// [`run_action`] opens, as `openCleanCut` without a Library origin.
/// "Open Clean cut" names its recording in the key; Review's ask comes from
/// [`CleanCutReady::review`], kept while the entry is there, and only for
/// the job the key names. `None` for any other entry or button.
pub fn clean_cut_action(
    key: &str,
    action_id: &str,
    review: Option<&NoticeAction>,
) -> Option<NoticeAction> {
    #[derive(Default)]
    struct Opened(Option<Door>);
    impl HealthPage for Opened {
        fn open(&mut self, door: Door) {
            self.0 = Some(door);
        }
    }
    impl Transport for Opened {
        fn reveal_session(&mut self, _: &str) {}
        fn retry_mp4_export(&mut self, _: &str) {}
        fn reveal_cloud_download(&mut self, _: &str) {}
        fn use_returned_source(&mut self, _: &str) {}
        fn resume_system_audio(&mut self) {}
    }
    let mut pages = Opened::default();
    run_action(key, action_id, None, &mut Opened::default(), &mut pages);
    match pages.0? {
        Door::CleanCut { session_id } => Some(NoticeAction::OpenCleanCut { session_id }),
        Door::CleanCutReview { job_id } => review
            .filter(|action| {
                matches!(action, NoticeAction::ReviewCleanCut(ask) if ask.job_id == job_id)
            })
            .cloned(),
        _ => None,
    }
}

/// "MP4 ready"'s Show in Finder as the app's action: the take's file in the
/// file manager (`revealSession`), as [`run_action`] reveals it. `None` for
/// any other entry or button; a clip's reveal needs the clip's file, which
/// its key does not hold.
pub fn reveal_action(key: &str, action_id: &str) -> Option<NoticeAction> {
    #[derive(Default)]
    struct Revealed(Option<String>);
    impl Transport for Revealed {
        fn reveal_session(&mut self, session_id: &str) {
            self.0 = Some(session_id.to_string());
        }
        fn retry_mp4_export(&mut self, _: &str) {}
        fn reveal_cloud_download(&mut self, _: &str) {}
        fn use_returned_source(&mut self, _: &str) {}
        fn resume_system_audio(&mut self) {}
    }
    struct NoPages;
    impl HealthPage for NoPages {
        fn open(&mut self, _: Door) {}
    }
    let mut revealed = Revealed::default();
    run_action(key, action_id, None, &mut revealed, &mut NoPages);
    revealed
        .0
        .filter(|session_id| !session_id.is_empty())
        .map(|session_id| NoticeAction::RevealSession { session_id })
}

/// `cloudDownloadKey`.
pub fn cloud_download_key(recording_id: &str) -> String {
    format!("cloud-download:{recording_id}")
}

/// `publishCloudDownloadSaved`.
pub fn cloud_download_saved(recording_id: &str) -> Input {
    Input {
        key: cloud_download_key(recording_id),
        kind: "work-done".into(),
        title: "Cloud recording saved".into(),
        actions: vec![reveal()],
        ..Input::default()
    }
}

/// `publishCloudDownloadFailed`: the words the download's error gave.
pub fn cloud_download_failed(recording_id: &str, title: &str, description: Option<&str>) -> Input {
    Input {
        key: cloud_download_key(recording_id),
        kind: "work-failed".into(),
        title: title.into(),
        detail: description.map(str::to_string),
        ..Input::default()
    }
}

// --- Clips ------------------------------------------------------------------

/// `publishClipSaved`: `held` is how much the clip holds ("0:30").
pub fn clip_saved(save_id: &str, complete: bool, held: &str) -> Input {
    Input {
        key: format!("clip:{save_id}"),
        kind: "clip".into(),
        title: "Clip saved".into(),
        detail: Some(if complete {
            format!("Last {held}.")
        } else {
            format!("Last {held}, the buffer was still filling.")
        }),
        actions: vec![reveal()],
        ..Input::default()
    }
}

/// `publishClipSaveFailed`.
pub fn clip_save_failed(save_id: &str, message: &str) -> Input {
    Input {
        key: format!("clip:{save_id}"),
        kind: "clip-failed".into(),
        title: "Couldn't save the clip".into(),
        detail: Some(message.into()),
        ..Input::default()
    }
}

/// `publishClipsStopped`: the ring ended with its session, not by the
/// switch.
pub fn clips_stopped(detail: &str) -> Input {
    Input {
        key: CLIPS_KEY.into(),
        kind: "clips".into(),
        title: "Clips stopped".into(),
        detail: Some(detail.into()),
        actions: vec![open_clips()],
        ..Input::default()
    }
}

/// `publishClipsCouldNotStart`.
pub fn clips_could_not_start(reason: &str) -> Input {
    Input {
        key: CLIPS_KEY.into(),
        kind: "clips".into(),
        title: "Clips couldn't start".into(),
        detail: Some(reason.into()),
        actions: vec![open_clips()],
        ..Input::default()
    }
}

/// `resolveClips`: the ring is keeping the last seconds again. Pass it to
/// `Store::resolve` with [`CLIPS_KEY`].
pub fn clips_on_again() -> Resolution {
    Resolution {
        title: Some("Clips are on again".into()),
        was: Some("They were off".into()),
        ..Resolution::default()
    }
}

// --- Buttons ----------------------------------------------------------------

/// Runs a work entry's button, as the store handed it back
/// (`Store::run_action`). The clip's reveal needs the take the clip came
/// from (`replaySessionId`), which its key does not hold, so the caller
/// passes it. False for a key or a button that is not work's.
pub fn run_action(
    key: &str,
    action_id: &str,
    clip_session: Option<&str>,
    transport: &mut dyn Transport,
    pages: &mut dyn HealthPage,
) -> bool {
    let (prefix, id) = key.split_once(':').unwrap_or((key, ""));
    match (prefix, action_id) {
        (TAKE_PREFIX, "reveal") if !id.is_empty() && id != CURRENT_SESSION => {
            transport.reveal_session(id)
        }
        (TAKE_PREFIX, "retry") if !id.is_empty() => transport.retry_mp4_export(id),
        ("clean-cut", "review") => pages.open(Door::CleanCutReview { job_id: id.into() }),
        ("clean-cut-auto", "open-clean-cut") => pages.open(Door::CleanCut {
            session_id: id.into(),
        }),
        ("cloud-download", "reveal") => transport.reveal_cloud_download(id),
        ("clip", "reveal") => match clip_session {
            Some(session) => transport.reveal_session(session),
            None => return false,
        },
        (CLIPS_KEY, "open-output") => pages.open(Door::OutputClips),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notices::types::{State, Tone};
    use crate::notices::{Effect, Store};

    fn store() -> Store {
        // The launch is over: these tests are about the idle bell.
        Store::new(0, 0)
    }

    fn entry<'a>(store: &'a Store, key: &str) -> &'a crate::notices::Entry {
        store
            .snapshot()
            .iter()
            .find(|item| item.key == key)
            .expect("entry")
    }

    fn shown(effects: &[Effect]) -> usize {
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::Show { .. }))
            .count()
    }

    /// Q290: a finished take's Show in Finder names the take's reveal
    /// (Electron's `revealSession(sessionId)`); the bell greyed it when
    /// nothing did.
    #[test]
    fn a_finished_take_reveals_its_file() {
        let mut store = store();
        store.publish(mp4_ready("take-1"), 1_000);
        let ready = entry(&store, "recording-saved:take-1");
        assert_eq!(ready.actions.len(), 2);
        assert_eq!(
            reveal_action(&ready.key, &ready.actions[1].id),
            Some(NoticeAction::RevealSession {
                session_id: "take-1".into()
            })
        );
        assert_eq!(reveal_action("recording-saved:take-1", "retry"), None);
        assert_eq!(reveal_action("recording-saved:", "reveal"), None);
        assert_eq!(reveal_action("recording-saved:session", "reveal"), None);
        assert_eq!(reveal_action("clip:save-1", "reveal"), None);
        assert_eq!(reveal_action("cloud-download:r1", "reveal"), None);
    }

    /// U8: Stop's "Recording saved", the export's spinner and the finished
    /// MP4 are one entry per take, with Play and its file all along.
    #[test]
    fn a_take_and_its_mp4_export_are_one_entry() {
        let mut store = store();
        store.publish(super::super::session::recording_saved(Some("take-1")), 500);
        store.publish(mp4_finalizing("take-1", "Saving MP4 · 12%"), 1_000);
        store.publish(mp4_ready("take-1"), 2_000);
        assert_eq!(store.snapshot().len(), 1);
        let ready = entry(&store, "recording-saved:take-1");
        assert_eq!(ready.title, "Recording saved");
        let labels: Vec<_> = ready.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["Play", reveal_label()]);
        assert_eq!(store.count().unread, 1);
    }

    /// U8 review: the session's end and the export arrive on two channels,
    /// in either order. A failed export is what stays, whichever came last.
    #[test]
    fn a_failed_export_is_never_overwritten_by_a_late_recording_saved() {
        use super::super::session::publish_recording_saved;
        // The export fails first, then Stop's "Recording saved" lands.
        let mut store = store();
        store.publish(mp4_export_failed("take-1", None), 1_000);
        publish_recording_saved(&mut store, Some("take-1"), 2_000);
        let failed = entry(&store, "recording-saved:take-1");
        assert_eq!(failed.state, State::Failed);
        assert_eq!(failed.title, "MP4 export failed");
        assert_eq!(failed.actions[0].id, "retry");
        assert_eq!(store.snapshot().len(), 1);

        // "Recording saved" first, then the export fails.
        let mut store = self::store();
        publish_recording_saved(&mut store, Some("take-1"), 1_000);
        store.publish(mp4_export_failed("take-1", None), 2_000);
        let failed = entry(&store, "recording-saved:take-1");
        assert_eq!(failed.state, State::Failed);
        assert_eq!(failed.title, "MP4 export failed");
        assert_eq!(store.snapshot().len(), 1);
    }

    /// The same for a finished export: a late "Recording saved" leaves the
    /// finished take as it is (still read), but Stop is still answered with
    /// one pop-up, as on main; one that lands mid-export answers Stop too.
    #[test]
    fn a_finished_export_is_never_reset_by_a_late_recording_saved() {
        use super::super::session::publish_recording_saved;
        let mut store = store();
        store.publish(mp4_ready("take-1"), 1_000);
        // Idle, the finished export waits behind the bell.
        assert_eq!(shown(&store.take_effects()), 0);
        store.mark_read("recording-saved:take-1", 1_500);
        let _ = store.take_effects();
        publish_recording_saved(&mut store, Some("take-1"), 2_000);
        let ready = entry(&store, "recording-saved:take-1");
        assert_eq!(ready.state, State::Done);
        assert_eq!(ready.title, "Recording saved");
        assert!(ready.read);
        assert_eq!(store.snapshot().len(), 1);
        // Stop's answer: one pop-up, with Play.
        let effects = store.take_effects();
        assert_eq!(shown(&effects), 1);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Show { entry, action: Some(action), .. }
                if entry.state == State::Done && action.id == "play"
        )));
        // Never a second one.
        publish_recording_saved(&mut store, Some("take-1"), 2_500);
        assert_eq!(shown(&store.take_effects()), 0);

        // Mid-export, Stop's answer still lands on the take's entry.
        let mut store = self::store();
        store.publish(mp4_finalizing("take-1", "Saving MP4 · 12%"), 1_000);
        publish_recording_saved(&mut store, Some("take-1"), 2_000);
        assert_eq!(
            entry(&store, "recording-saved:take-1").state,
            State::Happened
        );
        assert_eq!(shown(&store.take_effects()), 1);
        store.publish(mp4_ready("take-1"), 3_000);
        assert_eq!(entry(&store, "recording-saved:take-1").state, State::Done);
        assert_eq!(store.snapshot().len(), 1);
        assert_eq!(shown(&store.take_effects()), 0);
    }

    /// A failed export never pops up again for Stop's late answer: the bell
    /// keeps the failure.
    #[test]
    fn a_late_recording_saved_never_pops_over_a_failed_export() {
        use super::super::session::publish_recording_saved;
        let mut store = store();
        store.publish(mp4_export_failed("take-1", None), 1_000);
        let _ = store.take_effects();
        publish_recording_saved(&mut store, Some("take-1"), 2_000);
        assert_eq!(shown(&store.take_effects()), 0);
        assert_eq!(
            entry(&store, "recording-saved:take-1").title,
            "MP4 export failed"
        );
    }

    /// A take the streamer cleared stays cleared when Stop's "Recording
    /// saved" lands late, whether its export failed or finished, and whether
    /// it went with Clear or Clear all.
    #[test]
    fn a_cleared_take_stays_cleared_after_a_late_recording_saved() {
        use super::super::session::publish_recording_saved;
        for failed in [true, false] {
            for clear_all in [false, true] {
                let mut store = store();
                store.publish(
                    if failed {
                        mp4_export_failed("take-1", None)
                    } else {
                        mp4_ready("take-1")
                    },
                    1_000,
                );
                if clear_all {
                    store.clear_all(1_500);
                } else {
                    store.clear("recording-saved:take-1", 1_500);
                }
                assert!(store.snapshot().is_empty());
                let _ = store.take_effects();
                publish_recording_saved(&mut store, Some("take-1"), 2_000);
                assert!(
                    store.snapshot().is_empty(),
                    "failed {failed}, clear all {clear_all}"
                );
                assert_eq!(shown(&store.take_effects()), 0);
                // The next take is its own entry.
                publish_recording_saved(&mut store, Some("take-2"), 3_000);
                assert_eq!(store.snapshot().len(), 1);
            }
        }
    }

    /// A cleared take is only remembered until something new is said about
    /// it: an export that then fails is news again.
    #[test]
    fn a_cleared_take_comes_back_for_a_new_report_on_it() {
        let mut store = store();
        store.publish(mp4_finalizing("take-1", "Saving MP4 · 12%"), 1_000);
        store.clear("recording-saved:take-1", 1_500);
        assert!(store.was_cleared("recording-saved:take-1"));
        store.publish(mp4_export_failed("take-1", None), 2_000);
        assert!(!store.was_cleared("recording-saved:take-1"));
        assert_eq!(entry(&store, "recording-saved:take-1").state, State::Failed);
    }

    #[test]
    fn an_mp4_export_is_one_entry_a_spinner_then_ready() {
        let mut store = store();
        store.publish(mp4_finalizing("take-1", "Saving MP4 · 12%"), 1_000);
        store.publish(mp4_finalizing("take-1", "Saving MP4 · 98%"), 2_000);
        assert_eq!(store.snapshot().len(), 1);
        let running = entry(&store, "recording-saved:take-1");
        assert_eq!(running.state, State::Running);
        assert_eq!(running.title, "Saving MP4 · 98%");
        assert_eq!(running.detail.as_deref(), Some(MP4_SAFE));
        // The take's buttons stay while its MP4 is written.
        assert_eq!(running.actions, take_actions(Some("take-1")));
        assert_eq!(store.count().unread, 0);

        store.publish(mp4_ready("take-1"), 3_000);
        let ready = entry(&store, "recording-saved:take-1");
        assert_eq!(ready.state, State::Done);
        assert_eq!(ready.tone, Tone::Done);
        assert_eq!(ready.title, "Recording saved");
        // E2E 2026-11-01: the running words never stay once it is done.
        assert_eq!(ready.detail, None);
        assert_eq!(ready.actions, take_actions(Some("take-1")));
        // Idle, it waits behind the bell (the owner, 2026-11-22).
        assert_eq!(shown(&store.take_effects()), 0);
        assert_eq!(store.count().unread, 1);
    }

    #[test]
    fn a_failed_export_offers_retry_and_names_only_a_disk_refusal() {
        let refusal = "Not enough disk space to finish the MP4 (needs 4.2 GB, 1.1 GB free). Your recording is safe as MKV; free some space and use Export MP4.";
        assert_eq!(
            export_space_refusal(Some(&format!(" {refusal} "))).as_deref(),
            Some(refusal)
        );
        assert_eq!(export_space_refusal(Some("ffmpeg exited 1")), None);
        assert_eq!(export_space_refusal(Some("  ")), None);
        assert_eq!(export_space_refusal(None), None);

        let mut store = store();
        store.publish(mp4_export_failed("take-2", Some("ffmpeg exited 1")), 1_000);
        let failed = entry(&store, "recording-saved:take-2");
        assert_eq!(failed.state, State::Failed);
        assert_eq!(failed.tone, Tone::Warning);
        assert_eq!(failed.title, "MP4 export failed");
        assert_eq!(failed.detail.as_deref(), Some(MP4_ORIGINAL_SAFE));
        assert_eq!(
            failed.actions,
            vec![
                action("retry", "Retry export", ActionKind::Fix),
                action("play", "Play", ActionKind::Fix),
            ]
        );
        store.publish(mp4_export_failed("take-3", Some(refusal)), 1_000);
        assert_eq!(
            entry(&store, "recording-saved:take-3").detail.as_deref(),
            Some(refusal)
        );
    }

    #[test]
    fn clean_cut_cloud_and_clip_entries_keep_their_toasts_button() {
        let mut store = store();
        store.publish(clean_cut_ready("job-1", "Clean cut ready"), 1_000);
        let ready = entry(&store, "clean-cut:job-1");
        assert_eq!(ready.kind, "work-done");
        assert_eq!(ready.detail.as_deref(), Some("The original is kept."));
        assert_eq!(ready.actions[0].kind, ActionKind::Door);

        store.publish(clean_cut_auto_failed("take-1", "No speech found."), 1_000);
        let failed = entry(&store, "clean-cut-auto:take-1");
        assert_eq!(failed.title, "Your clean cut didn't start");
        assert_eq!(failed.actions[0].label, "Open Clean cut");

        store.publish(cloud_download_saved("rec-1"), 1_000);
        assert_eq!(
            entry(&store, "cloud-download:rec-1").title,
            "Cloud recording saved"
        );
        // Another recording: a second event on rec-1's key would be a
        // repeat and read "Twice. Disk full" (`repeatWords`, as Electron).
        store.publish(
            cloud_download_failed("rec-2", "Couldn't download", Some("Disk full")),
            2_000,
        );
        let download = entry(&store, "cloud-download:rec-2");
        assert_eq!(download.kind, "work-failed");
        assert_eq!(download.detail.as_deref(), Some("Disk full"));

        store.publish(clip_saved("s-1", true, "0:30"), 1_000);
        assert_eq!(
            entry(&store, "clip:s-1").detail.as_deref(),
            Some("Last 0:30.")
        );
        store.publish(clip_saved("s-2", false, "0:12"), 1_000);
        assert_eq!(
            entry(&store, "clip:s-2").detail.as_deref(),
            Some("Last 0:12, the buffer was still filling.")
        );
        store.publish(clip_save_failed("s-3", "The ring was empty."), 1_000);
        assert_eq!(entry(&store, "clip:s-3").title, "Couldn't save the clip");
    }

    #[test]
    fn clips_is_a_condition_that_resolves_when_the_ring_is_back() {
        let mut store = store();
        store.publish(clips_stopped("The recording ended."), 1_000);
        let stopped = entry(&store, CLIPS_KEY);
        assert_eq!(stopped.state, State::Open);
        assert_eq!(stopped.actions, vec![open_clips()]);
        store.publish(clips_could_not_start("No source."), 2_000);
        assert_eq!(entry(&store, CLIPS_KEY).title, "Clips couldn't start");
        store.resolve(CLIPS_KEY, clips_on_again(), 40_000);
        let back = entry(&store, CLIPS_KEY);
        assert_eq!(back.state, State::Resolved);
        assert_eq!(back.title, "Clips are on again");
    }

    #[derive(Default)]
    struct Studio {
        calls: Vec<String>,
    }

    impl Transport for Studio {
        fn reveal_session(&mut self, session_id: &str) {
            self.calls.push(format!("reveal {session_id}"));
        }
        fn retry_mp4_export(&mut self, session_id: &str) {
            self.calls.push(format!("retry {session_id}"));
        }
        fn reveal_cloud_download(&mut self, recording_id: &str) {
            self.calls.push(format!("download {recording_id}"));
        }
        fn use_returned_source(&mut self, key: &str) {
            self.calls.push(format!("use {key}"));
        }
        fn resume_system_audio(&mut self) {
            self.calls.push("resume".into());
        }
    }

    impl HealthPage for Studio {
        fn open(&mut self, door: Door) {
            self.calls.push(format!("{door:?}"));
        }
    }

    #[test]
    fn a_pressed_button_reaches_the_studio() {
        let mut transport = Studio::default();
        let mut pages = Studio::default();
        let mut run = |key: &str, id: &str, clip: Option<&str>| {
            run_action(key, id, clip, &mut transport, &mut pages)
        };
        assert!(run("recording-saved:take-1", "reveal", None));
        assert!(run("recording-saved:take-1", "retry", None));
        assert!(!run("recording-saved:session", "reveal", None));
        assert!(!run("mp4:take-1", "reveal", None));
        assert!(run("cloud-download:rec-1", "reveal", None));
        assert!(run("clip:s-1", "reveal", Some("ring-1")));
        assert!(!run("clip:s-1", "reveal", None));
        assert!(run("clean-cut:job-1", "review", None));
        assert!(run("clean-cut-auto:take-1", "open-clean-cut", None));
        assert!(run(CLIPS_KEY, "open-output", None));
        assert!(!run("microphone", "reveal", None));
        assert_eq!(
            transport.calls,
            [
                "reveal take-1",
                "retry take-1",
                "download rec-1",
                "reveal ring-1"
            ]
        );
        assert_eq!(
            pages.calls,
            [
                "CleanCutReview { job_id: \"job-1\" }",
                "CleanCut { session_id: \"take-1\" }",
                "OutputClips"
            ]
        );
    }

    fn cut(state: &str, mode: &str, revision: u32) -> CleanCutJob {
        serde_json::from_value(serde_json::json!({
            "id": "job-1", "sourceSessionId": "take-1", "mode": mode, "state": state,
            "progress": 1.0, "edlRevision": revision,
            "createdAt": "2026-12-10T10:00:00Z", "updatedAt": "2026-12-10T10:05:00Z"
        }))
        .unwrap()
    }

    /// W185 (`clean-cut-notify.ts`): a finished cut is said once per job and
    /// cut-list revision, with Review on that job's recording and kind.
    #[test]
    fn a_finished_cut_is_announced_once_per_revision_with_its_review() {
        assert!(clean_cut_ready_announcement(&cut("rendering", "clean", 0), &[]).is_none());
        let ready = clean_cut_ready_announcement(&cut("completed", "condensed", 2), &[]).unwrap();
        assert_eq!(ready.announced, "job-1:2");
        assert_eq!(ready.input.key, "clean-cut:job-1");
        assert_eq!(ready.input.title, "Your condensed cut is ready");
        assert_eq!(ready.input.actions[0].id, "review");
        assert!(ready.input.once);
        assert_eq!(
            ready.review,
            NoticeAction::ReviewCleanCut(Box::new(CleanCutReviewAsk {
                session_id: "take-1".into(),
                job_id: "job-1".into(),
                condensed: true,
            }))
        );
        // Said already (stored or in this window): nothing.
        let said = ["job-1:2".to_string()];
        assert!(clean_cut_ready_announcement(&cut("completed", "condensed", 2), &said).is_none());
        // Rendered again after edits: news again.
        assert!(clean_cut_ready_announcement(&cut("completed", "condensed", 3), &said).is_some());
    }

    /// W185: the entries' doors as the app's actions (`openCleanCut` with no
    /// Library origin): Open Clean cut names its recording; Review opens
    /// only the ask kept for the job its key names.
    #[test]
    fn clean_cut_doors_become_the_apps_actions() {
        assert_eq!(
            clean_cut_action("clean-cut-auto:take-1", "open-clean-cut", None),
            Some(NoticeAction::OpenCleanCut {
                session_id: "take-1".into()
            })
        );
        let review = clean_cut_ready_announcement(&cut("completed", "clean", 0), &[])
            .unwrap()
            .review;
        assert_eq!(
            clean_cut_action("clean-cut:job-1", "review", Some(&review)),
            Some(review.clone())
        );
        // Without its ask, or with another job's, Review opens nothing.
        assert_eq!(clean_cut_action("clean-cut:job-1", "review", None), None);
        assert_eq!(
            clean_cut_action("clean-cut:job-2", "review", Some(&review)),
            None
        );
        // Not a Clean cut door.
        assert_eq!(clean_cut_action("mp4:take-1", "reveal", None), None);
        assert_eq!(clean_cut_action(CLIPS_KEY, "open-output", None), None);
    }

    /// The words are Electron's.
    #[test]
    fn the_words_are_electrons() {
        const WORK: &str = include_str!(
            "../../../../../apps/desktop/src/renderer/src/lib/notifications/sources/work.ts"
        );
        for words in [
            MP4_SAFE,
            MP4_ORIGINAL_SAFE,
            "'MP4 ready'",
            "'MP4 export failed'",
            "'Retry export'",
            "'The original is kept.'",
            "\"Your clean cut didn't start\"",
            "'Open Clean cut'",
            "'Cloud recording saved'",
            "'Clip saved'",
            "`Last ${held}.`",
            "`Last ${held}, the buffer was still filling.`",
            "\"Couldn't save the clip\"",
            "'Open Output'",
            "'Clips stopped'",
            "\"Clips couldn't start\"",
            "'Clips are on again'",
            "'They were off'",
            "CLIPS_KEY = 'clips'",
            "`mp4:${sessionId}`",
            "`clean-cut:${job.id}`",
            "`clean-cut-auto:${sessionId}`",
            "`cloud-download:${recordingId}`",
            "`clip:${event.saveId}`",
        ] {
            assert!(WORK.contains(words), "work.ts lacks {words}");
        }
        const USER_ERROR: &str =
            include_str!("../../../../../apps/desktop/src/renderer/src/lib/user-error.ts");
        assert!(USER_ERROR.contains(
            r"/^Not enough disk space to finish the MP4 \(needs [^(),]+, [^(),]+ free\)\. Your recording is safe as MKV; free some space and use Export MP4\.$/"
        ));
    }
}
