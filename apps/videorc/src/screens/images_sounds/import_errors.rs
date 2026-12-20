//! What an import on Images or Sounds says when a file doesn't land.
//!
//! Electron toasted each importer's failure (`toastUserError`, the
//! takeover batch's one toast, the soundboard's refusal sentence) and went
//! on with the rest of a batch; the app swallowed every failure and stopped
//! a batch at its first bad file (bug hunt 12-19, record 6.1).

use videorc_app_core::client::RpcError;
use videorc_app_core::notices::NoticeCommand;
use videorc_app_core::user_error::{Failure, UserErrorContext, toast_offline, toast_user_error};

/// Why one file of an import didn't land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ImportFailure {
    /// The backend is away: no bootstrap to hand the file over with.
    Offline,
    /// The file couldn't be handed to the backend (its capability was
    /// refused). The reason is for the log, never the toast.
    Handover(String),
    /// The backend refused or failed the import.
    Rpc(RpcError),
}

impl ImportFailure {
    /// A failure after which the rest of a batch can't land either.
    pub(super) fn stops_batch(&self, limit: fn(&str) -> Option<&'static str>) -> bool {
        match self {
            ImportFailure::Offline => true,
            ImportFailure::Handover(_) => false,
            ImportFailure::Rpc(error) => limit(&error.message).is_some(),
        }
    }
}

/// No refusal list: every backend failure reads as itself.
pub(super) fn no_refusal(_: &str) -> Option<&'static str> {
    None
}

/// One toast for a batch's failures (`runTakeoverBatch`'s one toast, the
/// soundboard's per-import toast): the first failure says why. A refusal
/// the backend words for the streamer is said as written, as a warning;
/// anything else is the usual "Couldn't import …" failure. None when
/// nothing failed.
pub(super) fn import_failure_notice(
    failures: &[ImportFailure],
    refusal: fn(&str) -> Option<&'static str>,
    context: UserErrorContext,
    id: &str,
) -> Option<NoticeCommand> {
    let first = failures.first()?;
    match first {
        ImportFailure::Offline => Some(toast_offline(context)),
        ImportFailure::Handover(_) => toast_user_error(
            Failure::Sentence {
                text: "",
                warning: false,
            },
            context,
            id,
        ),
        ImportFailure::Rpc(error) => match refusal(&error.message) {
            Some(sentence) => toast_user_error(
                Failure::Sentence {
                    text: sentence,
                    warning: true,
                },
                context,
                id,
            ),
            None => toast_user_error(Failure::Rpc(error), context, id),
        },
    }
}

/// Logs the reasons the toast leaves out (a refused handover), so a
/// support bundle still knows why.
pub(super) fn log_handover_failures(failures: &[ImportFailure], what: &str) {
    for failure in failures {
        if let ImportFailure::Handover(reason) = failure {
            eprintln!("[videorc-app] {what}: a file couldn't be handed over ({reason})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::notices::NoticeKind;
    use videorc_app_core::soundboard::copy::{SOUND_COUNT_LIMIT_REASON, sound_refusal};
    use videorc_app_core::soundboard::starters::limit_refusal;
    use videorc_app_core::studio::scene_editor::banner_refusal;
    use videorc_app_core::user_error::OFFLINE_TOAST_ID;

    const IMAGES: UserErrorContext = UserErrorContext {
        action: "import",
        object: "the images",
    };

    fn rpc(method: &str, code: &str, message: &str) -> ImportFailure {
        ImportFailure::Rpc(RpcError::new(method, code, message))
    }

    fn shown(
        command: Option<NoticeCommand>,
    ) -> (NoticeKind, String, Option<String>, Option<String>) {
        let notice = command
            .expect("a toast")
            .notice()
            .cloned()
            .expect("a shown toast");
        (notice.kind, notice.title, notice.description, notice.id)
    }

    /// Plan 268 (review fix): a video takeover refusal reaches the toast as
    /// written, as a warning, under takeover wording, not a generic
    /// "Couldn't import the image".
    #[test]
    fn a_video_takeover_refusal_is_said_as_written() {
        use videorc_app_core::assets::{takeover_import_object, takeover_refusal};
        use videorc_protocol::takeover_video::REFUSAL_TOO_LONG;
        let failures = [rpc(
            "screens.importVideo",
            "screen-import-failed",
            &format!("screens.importVideo: {REFUSAL_TOO_LONG}"),
        )];
        let (kind, title, description, _) = shown(import_failure_notice(
            &failures,
            takeover_refusal,
            UserErrorContext {
                action: "import",
                object: takeover_import_object(1),
            },
            "takeover-import",
        ));
        assert_eq!(kind, NoticeKind::Warning);
        assert_eq!(title, "Couldn't import the takeover");
        assert_eq!(description.as_deref(), Some(REFUSAL_TOO_LONG));
    }

    #[test]
    fn nothing_failed_says_nothing() {
        assert!(import_failure_notice(&[], no_refusal, IMAGES, "takeover-import").is_none());
    }

    #[test]
    fn a_backend_refusal_is_said_as_written_as_a_warning() {
        let failures = [rpc(
            "banners.importImage",
            "banner-import-failed",
            "banners.importImage: This image is too large. Use one under 25 MB and 40 megapixels.",
        )];
        let (kind, title, description, id) = shown(import_failure_notice(
            &failures,
            banner_refusal,
            UserErrorContext {
                action: "import",
                object: "the banner",
            },
            "banner-import",
        ));
        assert_eq!(kind, NoticeKind::Warning);
        assert_eq!(title, "Couldn't import the banner");
        assert_eq!(
            description.as_deref(),
            Some("This image is too large. Use one under 25 MB and 40 megapixels.")
        );
        assert_eq!(id.as_deref(), Some("banner-import"));
    }

    #[test]
    fn a_sound_refusal_is_said_as_written() {
        let failures = [rpc(
            "sounds.import",
            "sound-import-failed",
            "This file is silent.",
        )];
        let (kind, _, description, _) = shown(import_failure_notice(
            &failures,
            sound_refusal,
            UserErrorContext {
                action: "import",
                object: "the sound",
            },
            "sound-import",
        ));
        assert_eq!(kind, NoticeKind::Warning);
        assert_eq!(description.as_deref(), Some("This file is silent."));
    }

    #[test]
    fn an_unknown_failure_is_the_usual_error_never_the_raw_text() {
        let failures = [rpc(
            "screens.importImage",
            "internal",
            "sqlite: database is locked at storage.rs:812",
        )];
        let (kind, title, description, _) = shown(import_failure_notice(
            &failures,
            no_refusal,
            IMAGES,
            "takeover-import",
        ));
        assert_eq!(kind, NoticeKind::Error);
        assert_eq!(title, "Couldn't import the images");
        let description = description.unwrap_or_default();
        assert!(!description.contains("sqlite"), "{description}");
        assert!(!description.is_empty());
    }

    #[test]
    fn a_refused_handover_is_the_usual_error_never_its_reason() {
        let failures = [ImportFailure::Handover(
            "resource.capability.issue failed: path is a symlink".into(),
        )];
        let (kind, _, description, _) = shown(import_failure_notice(
            &failures,
            no_refusal,
            IMAGES,
            "takeover-import",
        ));
        assert_eq!(kind, NoticeKind::Error);
        assert!(!description.unwrap_or_default().contains("symlink"));
    }

    #[test]
    fn offline_is_the_one_reconnecting_toast() {
        let (_, _, _, id) = shown(import_failure_notice(
            &[ImportFailure::Offline],
            no_refusal,
            IMAGES,
            "takeover-import",
        ));
        assert_eq!(id.as_deref(), Some(OFFLINE_TOAST_ID));
    }

    #[test]
    fn the_first_failure_of_a_batch_says_why() {
        let failures = [
            rpc("sounds.import", "x", "This file is silent."),
            rpc(
                "sounds.import",
                "x",
                "This file is too large. Use one under 50 MB.",
            ),
        ];
        let (_, _, description, _) = shown(import_failure_notice(
            &failures,
            sound_refusal,
            UserErrorContext {
                action: "import",
                object: "the sounds",
            },
            "sound-import",
        ));
        assert_eq!(description.as_deref(), Some("This file is silent."));
    }

    #[test]
    fn only_offline_and_a_full_board_stop_a_batch() {
        assert!(ImportFailure::Offline.stops_batch(no_refusal));
        assert!(!ImportFailure::Handover("x".into()).stops_batch(limit_refusal));
        assert!(!rpc("sounds.import", "x", "This file is silent.").stops_batch(limit_refusal));
        assert!(rpc("sounds.import", "x", SOUND_COUNT_LIMIT_REASON).stops_batch(limit_refusal));
        // A takeover batch goes on past every refusal.
        assert!(!rpc("screens.importImage", "x", SOUND_COUNT_LIMIT_REASON).stops_batch(no_refusal));
    }
}
