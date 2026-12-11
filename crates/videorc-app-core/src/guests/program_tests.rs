//! Ported from `lib/talk-show-managed.test.ts`, `lib/room-program-opt-ins.test.ts`
//! and `lib/room-audio-routing.test.ts`'s controller cases.

use super::*;
use crate::guests::session::ShowFacts;
use crate::guests::wire::{RecordingStatus, RoomParticipant, RoomPhase, RoomShown, Stage};

fn room(shown: Option<RoomShown>) -> RoomStatus {
    RoomStatus {
        phase: RoomPhase::Open,
        participants: ["host:sh", "g_ada", "g_bo"]
            .iter()
            .map(|identity| RoomParticipant {
                identity: identity.to_string(),
                ..RoomParticipant::default()
            })
            .collect(),
        stage: Stage {
            layout: StageLayout::SideBySide,
            on_stage: vec!["host:sh".into(), "g_ada".into()],
            spotlight: Some("g_ada".into()),
            ..Stage::default()
        },
        shown,
        ..RoomStatus::default()
    }
}

fn facts(room: RoomStatus, recording: bool) -> TalkShowFacts {
    TalkShowFacts {
        show: Some(ShowFacts {
            id: "sh_talk".into(),
            ..ShowFacts::default()
        }),
        room: Some(room),
        recording: Some(RecordingStatus {
            active: recording,
            ..RecordingStatus::default()
        }),
        ..TalkShowFacts::default()
    }
}

#[test]
fn a_node_show_watches_its_return_and_a_managed_one_the_reported_stage() {
    let idle = facts(room(None), false);
    assert_eq!(
        program_monitor_view(Some(&idle), Some("node-1")),
        ProgramMonitorView::Return
    );
    assert_eq!(
        program_monitor_view(Some(&idle), Some(MANAGED_NODE_ID)),
        ProgramMonitorView::Stage(StageMonitorState::Empty)
    );
    let running = facts(room(None), true);
    assert_eq!(
        program_monitor_view(Some(&running), Some(MANAGED_NODE_ID)),
        ProgramMonitorView::Stage(StageMonitorState::Waiting)
    );
    let shown = facts(room(Some(RoomShown::default())), true);
    assert_eq!(
        program_monitor_view(Some(&shown), Some(MANAGED_NODE_ID)),
        ProgramMonitorView::Stage(StageMonitorState::Shown)
    );
}

#[test]
fn the_managed_program_is_the_pages_confirmed_projection() {
    let shown = RoomShown {
        on_stage: vec!["g_ada".into(), "g_gone".into()],
        screens: vec!["g_ada".into(), "g_gone".into()],
        layout: Some("two-screens".into()),
        ..RoomShown::default()
    };
    let input = managed_program_stage_input(Some(&room(Some(shown))));
    assert_eq!(input.layout, StageLayout::ScreenPeople);
    assert_eq!(input.people, vec!["g_ada".to_string()]);
    assert_eq!(input.screen.as_deref(), Some("g_ada"));
    assert!(input.screens.is_empty());
    assert_eq!(input.spotlight.as_deref(), Some("g_ada"));
    // An older page names no layout: the sent one stands in.
    let older = managed_program_stage_input(Some(&room(Some(RoomShown {
        on_stage: vec!["host:sh".into()],
        ..RoomShown::default()
    }))));
    assert_eq!(older.layout, StageLayout::SideBySide);
    assert_eq!(older.spotlight, None);
    assert_eq!(managed_program_stage_input(None), StageInput::default());
}

#[test]
fn the_preview_and_guest_lines_never_claim_encoded_output() {
    assert_eq!(
        program_preview_copy(ProgramPreviewState::Applied).0,
        Some("Confirmed")
    );
    assert_eq!(program_preview_copy(ProgramPreviewState::Empty).0, None);
    let guests = |capable, applied| {
        Some(GuestGraphics {
            enabled: true,
            capable,
            applied,
        })
    };
    assert_eq!(
        guest_graphics_line(None, None),
        "Guests don't see the avatar"
    );
    assert_eq!(
        guest_graphics_line(guests(2, 0), Some(ProgramOutput::Recording)),
        "Recording only · Guests see nothing"
    );
    assert_eq!(
        guest_graphics_line(guests(0, 0), None),
        "Shown to guests · No guest page confirmed"
    );
    assert_eq!(
        guest_graphics_line(guests(2, 2), None),
        "Guests see the avatar"
    );
    assert_eq!(
        guest_graphics_line(guests(3, 1), None),
        "Shown to guests · 1 of 3 confirmed"
    );
}

fn opt_in(enabled: bool, state: Option<&str>, reason: Option<&str>) -> RoomProgramOptIn {
    RoomProgramOptIn {
        enabled,
        state: state.map(str::to_string),
        reason: reason.map(str::to_string),
        observed: BTreeMap::new(),
        guests: None,
    }
}

#[test]
fn the_room_switches_say_what_the_stream_gets() {
    let mut applied = opt_in(true, Some("applied"), None);
    applied.observed.insert(
        "page-1".into(),
        ObservedOutput {
            output: ProgramOutput::Stream,
        },
    );
    applied.observed.insert(
        "page-2".into(),
        ObservedOutput {
            output: ProgramOutput::Recording,
        },
    );
    assert_eq!(
        room_avatar_description(Some(&applied)),
        "On the stream and the recording."
    );
    let own_switch = opt_in(true, Some("off"), None);
    assert_eq!(
        room_avatar_description(Some(&own_switch)),
        "Your avatar is off. Turn on its “on stream” switch in Stream Manager."
    );
    assert_eq!(
        room_avatar_description(Some(&opt_in(true, None, None))),
        "On. Waiting for the stream to confirm."
    );
    assert_eq!(
        room_avatar_description(Some(&opt_in(true, None, Some("Wear an avatar first.")))),
        "Wear an avatar first."
    );
    assert_eq!(
        room_graphics_description(None),
        "Banners, timers and the chat box. Not on the stream."
    );
    assert_eq!(
        room_program_summary(Some(&own_switch), Some(&applied)),
        "Avatar off · Graphics on"
    );
    let chips = room_program_chips(Some(&applied), None);
    assert_eq!(chips[0], (OptInChip::Avatar, "Avatar on".to_string(), true));
    assert_eq!(
        chips[1],
        (OptInChip::Graphics, "Graphics off".to_string(), false)
    );
    assert_eq!(room_opt_in_tone(None), Tone::Neutral);
    assert_eq!(
        room_opt_in_tone(Some(&opt_in(true, None, Some("refused")))),
        Tone::Error
    );
    assert_eq!(room_opt_in_tone(Some(&own_switch)), Tone::Neutral);
    assert_eq!(room_opt_in_tone(Some(&applied)), Tone::Good);
    assert_eq!(
        room_opt_in_tone(Some(&opt_in(true, None, None))),
        Tone::Warn
    );
}

#[test]
fn system_audio_starts_off_on_a_new_controller_and_on_a_lost_show() {
    let controller = |epoch, takeover: Option<&str>, lost| ControllerFacts {
        controller_epoch: epoch,
        taken_over_from: takeover.map(str::to_string),
        lost,
    };
    // The first epoch seen arms nothing; the same epoch neither.
    assert_eq!(
        system_controller_step(0, Some(&controller(1, None, false)), None),
        (false, 1)
    );
    assert_eq!(
        system_controller_step(1, Some(&controller(1, None, false)), None),
        (false, 1)
    );
    // A new epoch after the first, or a first that is a takeover, disarms.
    assert_eq!(
        system_controller_step(1, Some(&controller(2, None, false)), None),
        (true, 2)
    );
    assert_eq!(
        system_controller_step(0, Some(&controller(1, Some("this-device"), false)), None),
        (true, 1)
    );
    // Lost, or stopped by a hand-off: disarm, the epoch kept.
    assert_eq!(
        system_controller_step(3, Some(&controller(4, None, true)), None),
        (true, 3)
    );
    assert_eq!(system_controller_step(3, None, Some("hand-off")), (true, 3));
    assert_eq!(system_controller_step(3, None, None), (false, 3));
}

#[test]
fn on_the_program_shows_only_on_a_managed_show() {
    assert_eq!(room_program_opt_ins(false, true, false, None, None), None);
    let view = room_program_opt_ins(true, true, false, None, None).expect("managed");
    assert!(!view.avatar.checked && !view.graphics.checked);
    assert_eq!(view.avatar.description, "Not on the stream.");
    assert_eq!(
        view.graphics.description,
        "Banners, timers and the chat box. Not on the stream."
    );
    // Off needs no dot, and guests can't be shown an avatar that is off.
    assert_eq!(view.avatar.tone, None);
    assert_eq!(view.avatar_guests, None);
    assert!(!view.disabled);
    assert_eq!(view.disabled_reason, None);
}

#[test]
fn on_the_program_waits_for_the_room_and_says_so_only_when_that_is_why() {
    let shut = room_program_opt_ins(true, false, false, None, None).expect("managed");
    assert!(shut.disabled);
    assert_eq!(shut.disabled_reason, Some("Open the room first."));
    // Offline or locked: disabled, and the page's own alert says why.
    let locked = room_program_opt_ins(true, false, true, None, None).expect("managed");
    assert!(locked.disabled);
    assert_eq!(locked.disabled_reason, None);
}

#[test]
fn on_the_program_reads_the_rooms_report() {
    let mut avatar = opt_in(true, Some("applied"), None);
    avatar.guests = Some(GuestGraphics {
        enabled: true,
        capable: 2,
        applied: 2,
    });
    let graphics = opt_in(true, Some("waiting"), None);
    let view =
        room_program_opt_ins(true, true, false, Some(&avatar), Some(&graphics)).expect("managed");
    assert!(view.avatar.checked && view.graphics.checked);
    assert_eq!(view.avatar.tone, Some(Tone::Good));
    assert_eq!(view.graphics.tone, Some(Tone::Warn));
    assert_eq!(
        view.graphics.description,
        "Banners, timers and the chat box. On. Waiting for the stream to confirm."
    );
    let guests = view.avatar_guests.expect("the avatar is on");
    assert!(guests.checked);
    assert_eq!(guests.description, "Guests see the avatar");
    // A refusal is the dot's error and the row's sentence.
    let refused = opt_in(true, Some("failed"), Some("The avatar is too large."));
    let view = room_program_opt_ins(true, true, false, Some(&refused), None).expect("managed");
    assert_eq!(view.avatar.tone, Some(Tone::Error));
    assert_eq!(view.avatar.description, "The avatar is too large.");
}

/// P386: the Program preview's state badge says what Electron's did: no badge
/// before a report, "Confirmed" as the only success, every other report a
/// warning, each with its sentence for the tooltip.
#[test]
fn the_program_state_badge_matches_electrons_words_and_tones() {
    assert_eq!(program_state_badge(ProgramPreviewState::Empty), None);
    assert_eq!(program_state_badge(ProgramPreviewState::Waiting), None);
    let badge = |state| program_state_badge(state).expect("a report has a badge");
    let confirmed = badge(ProgramPreviewState::Applied);
    assert_eq!(confirmed.label, "Confirmed");
    assert!(confirmed.confirmed);
    assert_eq!(
        confirmed.detail,
        "The program page reports drawing this stage. This preview is redrawn here."
    );
    for (state, label, detail) in [
        (
            ProgramPreviewState::Updating,
            "Updating",
            "The program page still draws an earlier stage. Your change is on its way.",
        ),
        (
            ProgramPreviewState::Unconfirmed,
            "Unconfirmed",
            "The program page didn't say which stage it drew. This preview may differ.",
        ),
        (
            ProgramPreviewState::Stale,
            "Out of date",
            "The program page has not reported for a while. This preview may be old.",
        ),
    ] {
        let warning = badge(state);
        assert_eq!((warning.label, warning.detail), (label, detail));
        assert!(!warning.confirmed, "{label} is a warning");
    }
}

/// P386: the badge's clock ticks only while the Show stage is shown on a live
/// managed show, and a tick that sees the same state never asks for a redraw.
#[test]
fn the_program_state_clock_runs_only_when_shown_and_redraws_only_on_change() {
    assert!(ProgramStateClock::runs(true, true, true));
    assert!(!ProgramStateClock::runs(false, true, true), "page hidden");
    assert!(
        !ProgramStateClock::runs(true, false, true),
        "a node show's return"
    );
    assert!(
        !ProgramStateClock::runs(true, true, false),
        "nothing live or recording"
    );
    assert_eq!(
        ProgramStateClock::INTERVAL,
        std::time::Duration::from_secs(5)
    );

    let mut clock = ProgramStateClock::default();
    assert!(!clock.tick(None), "no badge, nothing seen: no redraw");
    assert!(clock.tick(Some(ProgramPreviewState::Applied)));
    for _ in 0..10 {
        assert!(
            !clock.tick(Some(ProgramPreviewState::Applied)),
            "an unchanged state never redraws"
        );
    }
    assert!(
        clock.tick(Some(ProgramPreviewState::Stale)),
        "the report aged out"
    );
    assert!(!clock.tick(Some(ProgramPreviewState::Stale)));
    assert!(clock.tick(None), "the badge goes away");

    // A clock started over a drawn badge: its first tick redraws nothing.
    let mut clock = ProgramStateClock::seeing(Some(ProgramPreviewState::Updating));
    assert!(!clock.tick(Some(ProgramPreviewState::Updating)));
    assert!(clock.tick(Some(ProgramPreviewState::Applied)));
}
