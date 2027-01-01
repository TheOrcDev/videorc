use std::sync::Arc;

use gpui::{
    Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext, Window, div, px,
};
use serde_json::json;
use videorc_app_core::{
    Logger,
    client::{BackendClient, ClientConfig},
    library::LibraryData,
    smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector},
    studio::{Studio, StudioConfig},
    supervisor::BackendState,
};
use videorc_kit::{
    toast::{ToastData, ToastKind, Toaster},
    tokens::size::STATUS_BAR,
};

use super::*;

/// Never driven, so what the page starts on it stays undone: a thread of its
/// own would wake the page beside the test, which gpui's test scheduler stops.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A Library of `count` finished recordings, `rec-0` the newest.
fn recordings(count: usize) -> LibraryData {
    let sessions = (0..count)
        .map(|index| {
            serde_json::from_value(json!({
                "id": format!("rec-{index}"),
                "title": format!("Weekly update {index}"),
                "startedAt": (chrono::Utc::now() - chrono::Duration::hours(index as i64)).to_rfc3339(),
                "endedAt": (chrono::Utc::now() - chrono::Duration::hours(index as i64)).to_rfc3339(),
                "status": "completed",
                "mode": "record",
                "outputPath": format!("C:/Videos/rec-{index}.mp4"),
                "healthEventCount": 0,
                "sessionLogCount": 0,
                "aiArtifactCount": 0,
                "commentCount": 0
            }))
            .unwrap()
        })
        .collect();
    LibraryData {
        sessions,
        loaded: true,
        online: true,
        ..LibraryData::default()
    }
}

/// The real page over `data`, in a test window, with no backend.
fn library<'a>(
    runtime: &tokio::runtime::Runtime,
    data: LibraryData,
    cx: &'a mut TestAppContext,
) -> (Entity<LibraryScreen>, &'a mut VisualTestContext) {
    let (page, window) = cx.add_window_view(|window, cx| screen(runtime, data, window, cx));
    window.run_until_parked();
    (page, window)
}

fn screen(
    runtime: &tokio::runtime::Runtime,
    data: LibraryData,
    window: &mut Window,
    cx: &mut Context<LibraryScreen>,
) -> LibraryScreen {
    let (_, backend) = tokio::sync::watch::channel(BackendState::Starting {
        generation: 0,
        attempt: None,
    });
    let (client, _) = BackendClient::start(backend.clone(), ClientConfig::default());
    let client = Arc::new(client);
    let studio = Arc::new(Studio::new(client.clone(), StudioConfig::default()));
    let files = files::Files::new(backend);
    let core = Arc::new(Core::new(client, files.clone()));
    let handle = runtime.handle().clone();
    let mut page = LibraryScreen::new(
        core,
        files,
        studio,
        handle,
        Logger::new(None, false),
        window,
        cx,
    );
    page.test_data = Some(data);
    page
}

/// The frames a frame asks for; a test window has none of its own.
fn settle(window: &mut VisualTestContext) {
    for _ in 0..5 {
        window.update(|window, _| window.refresh());
        window.run_until_parked();
    }
}

/// Every drawn row of `rows` starts where the one before it ends.
fn assert_rows_touch(window: &mut VisualTestContext, rows: std::ops::Range<usize>) {
    for index in rows.start + 1..rows.end {
        let above = row(window, index - 1).expect("drawn").bottom();
        let top = row(window, index).expect("drawn").top();
        assert!(
            f32::from(top - above).abs() < 0.01,
            "row {index} at {top}, the one above ends at {above}"
        );
    }
}

/// Makes `index` a Screen file that ended before its take: a note line under
/// the row, which wraps in a narrow window.
fn end_early(data: &mut LibraryData, index: usize) {
    let mut session = serde_json::to_value(&data.sessions[index]).unwrap();
    session["recordingRole"] = json!("screen");
    session["durationMs"] = json!(61_000);
    session["endedEarly"] = json!({ "mainRecordingComplete": true });
    data.sessions[index] = serde_json::from_value(session).unwrap();
}

fn drawn(window: &mut VisualTestContext, index: usize) -> bool {
    row(window, index).is_some()
}

/// Where the last frame put a row. `debug_bounds` keys are `&'static str`.
fn row(window: &mut VisualTestContext, index: usize) -> Option<gpui::Bounds<gpui::Pixels>> {
    window.debug_bounds(Box::leak(format!("session-rec-{index}").into_boxed_str()))
}

/// A row not drawn yet counts for `ROW_HEIGHT`, so a row without a note is
/// that tall whatever it shows: a chip, a warning, a long title, a problem
/// file.
#[gpui::test]
fn every_kind_of_row_is_as_tall_as_its_place(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut data = recordings(6);
    data.sessions[1].title = "A very long title ".repeat(40);
    data.sessions[2].output_path = None;
    data.sessions[2].status = "failed".into();
    data.sessions[3].status = "running".into();
    data.sessions[4].mode = "record+stream".into();
    let (_page, window) = library(&runtime, data, cx);
    for index in 0..6 {
        let bounds = row(window, index).expect("drawn");
        // The last row has no rule under it.
        let rule = if index < 5 { 0. } else { 1. };
        assert_eq!(
            f32::from(bounds.size.height),
            rows::ROW_HEIGHT - rule,
            "row {index}"
        );
        if index > 0 {
            assert_eq!(row(window, index - 1).unwrap().bottom(), bounds.top());
        }
    }
}

/// W424: how much sound is missing stands under the row, where "Ended early"
/// stands.
#[gpui::test]
fn a_take_with_missing_sound_has_a_line_under_its_row(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut data = recordings(4);
    data.sessions[1].sound_missing_ms = Some(3_200);
    end_early(&mut data, 2);
    let (_page, window) = library(&runtime, data, cx);
    let height = |window: &mut VisualTestContext, index| {
        f32::from(row(window, index).expect("drawn").size.height)
    };
    assert_eq!(height(window, 0), rows::ROW_HEIGHT);
    assert!(height(window, 1) > rows::ROW_HEIGHT);
    assert_eq!(height(window, 1), height(window, 2), "one line each");
    assert_rows_touch(window, 0..4);
}

#[gpui::test]
fn rows_far_from_the_view_are_not_drawn_and_scrolling_draws_them(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let (page, window) = library(&runtime, recordings(500), cx);
    assert!(drawn(window, 0) && !drawn(window, 300));
    // The whole list's height is there to scroll through.
    let (view, range) = page.read_with(window, |page, _| {
        (page.scroll.bounds(), page.scroll.max_offset().y)
    });
    assert_eq!(
        f32::from(range + view.size.height),
        500. * rows::ROW_HEIGHT - 1.
    );
    page.update(window, |page, cx| {
        page.scroll.set_offset(gpui::point(
            gpui::px(0.),
            gpui::px(-300. * rows::ROW_HEIGHT),
        ));
        cx.notify();
    });
    window.run_until_parked();
    assert_eq!(row(window, 300).expect("drawn").top(), view.top());
    // Rows reach past the foot of the view, so there is no gap under them.
    let last = (300..500).take_while(|index| drawn(window, *index)).last();
    assert!(row(window, last.unwrap()).unwrap().bottom() >= view.bottom());
    // The active row (still the first) stays drawn for the screen reader.
    assert!(drawn(window, 0) && !drawn(window, 100));
}

#[gpui::test]
fn the_arrow_keys_and_a_shown_recording_bring_their_row_into_view(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    // Taller rows all the way, so a place counted without them is wrong.
    let mut data = recordings(200);
    for index in (0..200).step_by(3) {
        end_early(&mut data, index);
    }
    let (page, window) = library(&runtime, data, cx);
    let in_view = |window: &mut VisualTestContext, index: usize| {
        let view = page.read_with(window, |page, _| page.scroll.bounds());
        let row = row(window, index).expect("drawn");
        row.top() >= view.top() && row.bottom() <= view.bottom()
    };
    window.update(|window, cx| {
        page.update(cx, |page, cx| {
            page.focus_session(Some("rec-120"), window, cx)
        })
    });
    settle(window);
    assert!(in_view(window, 120), "the shown recording");
    window.simulate_keystrokes("end");
    settle(window);
    assert!(in_view(window, 199), "End");
    window.simulate_keystrokes("home");
    settle(window);
    assert!(in_view(window, 0), "Home");
    for _ in 0..40 {
        window.simulate_keystrokes("down");
    }
    settle(window);
    assert!(in_view(window, 40), "Down past the foot of the view");
}

/// A refresh while the user is down the list: the rows they look at, the
/// selection and the open row menu stay, whatever came in or went above.
#[gpui::test]
fn a_refresh_leaves_the_view_the_selection_and_an_open_menu(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut all = recordings(203);
    // Two rows above the view with a note, so they are not all as tall.
    end_early(&mut all, 100);
    end_early(&mut all, 101);
    let with = |rows: &dyn Fn(usize) -> bool| {
        let mut data = all.clone();
        let mut index = 0..;
        data.sessions.retain(|_| rows(index.next().unwrap()));
        data
    };
    // rec-0 to rec-2 are still to come.
    let (page, window) = library(&runtime, with(&|index| index > 2), cx);
    let refresh = |window: &mut VisualTestContext, data: LibraryData| {
        page.update(window, |page, cx| {
            page.test_data = Some(data);
            cx.notify();
        });
        window.run_until_parked();
    };
    page.update(window, |page, cx| {
        page.scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(-97. * 57. - 20.)));
        cx.notify();
    });
    settle(window);
    let click = |window: &mut VisualTestContext, index: usize, button| {
        let at = row(window, index).unwrap().center();
        window.simulate_mouse_down(at, button, gpui::Modifiers::default());
        window.simulate_mouse_up(at, button, gpui::Modifiers::default());
        window.run_until_parked();
    };
    click(window, 105, gpui::MouseButton::Left);
    settle(window);
    click(window, 106, gpui::MouseButton::Right);
    settle(window);
    let menu = |window: &mut VisualTestContext| window.debug_bounds("menu-separator");
    let open = menu(window).expect("the row menu is open");
    let state = |window: &mut VisualTestContext| {
        page.read_with(window, |page, _| {
            (page.ui.selection.selected.clone(), page.ui.active.clone())
        })
    };
    let picked = state(window);
    assert_eq!(picked.1.as_deref(), Some("rec-105"));
    let at = row(window, 105).unwrap();

    // Three new ones at the top.
    refresh(window, with(&|_| true));
    assert_eq!(row(window, 105).unwrap(), at, "in the first frame");
    assert!(drawn(window, 110) && !drawn(window, 1));
    // Two deleted above the view, one of them the taller kind.
    refresh(window, with(&|index| index != 50 && index != 100));
    settle(window);
    assert_eq!(row(window, 105).unwrap(), at);
    assert_eq!(menu(window), Some(open));
    assert_eq!(state(window), picked);

    // A list at its top shows what is new.
    page.update(window, |page, cx| {
        page.scroll.set_offset(gpui::Point::default());
        cx.notify();
    });
    refresh(window, with(&|index| index > 0));
    let view = page.read_with(window, |page, _| page.scroll.bounds());
    assert_eq!(row(window, 1).unwrap().top(), view.top());
    refresh(window, with(&|_| true));
    assert_eq!(row(window, 0).unwrap().top(), view.top());
}

/// A refresh while a recording asked for is still to come moves the list
/// itself; the recording is shown all the same once it is listed.
#[gpui::test]
fn a_refresh_does_not_end_the_wait_for_a_shown_recording(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let all = recordings(200);
    let from = |first: usize| {
        let mut data = all.clone();
        data.sessions.drain(..first);
        data
    };
    let (page, window) = library(&runtime, from(2), cx);
    page.update(window, |page, cx| {
        page.scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(-3000.)));
        cx.notify();
    });
    settle(window);
    window.update(|window, cx| {
        page.update(cx, |page, cx| page.focus_session(Some("rec-0"), window, cx))
    });
    settle(window);
    for first in [1, 0] {
        page.update(window, |page, cx| {
            page.test_data = Some(from(first));
            cx.notify();
        });
        settle(window);
    }
    let view = page.read_with(window, |page, _| page.scroll.bounds());
    assert_eq!(row(window, 0).expect("drawn").top(), view.top());
}

/// With nothing to select, "Select all" says why without taking room: the
/// list stands where it did. The reason reaches the keyboard and a screen
/// reader too, and the extra Tab stop is there only while it is locked.
#[gpui::test]
fn a_locked_select_all_says_why_and_moves_no_row(cx: &mut TestAppContext) {
    const REASON: &str = "No recordings can be selected.";
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let free = recordings(2);
    let mut locked = free.clone();
    locked.noise_jobs = ["rec-0", "rec-1"]
        .map(|id| {
            serde_json::from_value(json!({
                "id": format!("cleanup-{id}"), "sourceSessionId": id, "status": "processing",
                "progressPercent": 40, "preset": "speech-v1",
                "createdAt": "2026-11-01T10:00:00Z", "updatedAt": "2026-11-01T10:00:01Z"
            }))
            .unwrap()
        })
        .to_vec();
    let (page, window) = library(&runtime, free.clone(), cx);
    window.update(|window, _| window.activate_a11y_in_process());
    settle(window);
    let list = page.read_with(window, |page, _| page.focus.clone());
    // How many Tab stops of the page, once round, show the reason.
    let stops = |window: &mut VisualTestContext| {
        window.update(|window, cx| window.focus(&list, cx));
        window.simulate_keystrokes("shift-f13");
        let (mut shown, mut first) = (0, None);
        for _ in 0..60 {
            window.update(|window, cx| window.focus_next(cx));
            settle(window);
            let now = window.update(|window, cx| window.focused(cx));
            assert!(now.is_some());
            if first == now {
                return shown;
            }
            first = first.or(now);
            if let Some(reason) = window.debug_bounds("held-reason") {
                shown += 1;
                let size = reason.size;
                assert!(size.width > size.height * 3., "a line, no column: {size:?}");
            }
        }
        panic!("Tab never came round");
    };
    let described = |window: &mut VisualTestContext| {
        window
            .update(|window, _| window.debug_a11y_tree_json().unwrap())
            .contains(REASON)
    };
    let top = row(window, 0).unwrap().top();
    assert_eq!(stops(window), 0);
    assert!(!described(window));

    page.update(window, |page, cx| {
        page.test_data = Some(locked);
        cx.notify();
    });
    settle(window);
    page.read_with(window, |page, _| assert!(!page.view().select_all_enabled));
    assert_eq!(row(window, 0).unwrap().top(), top, "the rows stay");
    assert!(described(window), "for a screen reader");
    assert_eq!(stops(window), 1, "on keyboard focus");
    assert_eq!(row(window, 0).unwrap().top(), top, "also while it shows");

    page.update(window, |page, cx| {
        page.test_data = Some(free);
        cx.notify();
    });
    settle(window);
    assert_eq!(stops(window), 0);
    assert!(!described(window));
}

/// The Library reopens at its top, and a recording shown as it opens is in
/// view although the list's height is not known in its first frame.
#[gpui::test]
fn a_reopened_library_starts_at_its_top_or_at_the_shown_recording(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let (page, window) = library(&runtime, recordings(200), cx);
    let reopen = |window: &mut VisualTestContext, shown: Option<&str>| {
        page.update(window, |page, cx| {
            page.scroll
                .set_offset(gpui::point(gpui::px(0.), gpui::px(-3000.)));
            page.cloud_shown = true;
            cx.notify();
        });
        window.run_until_parked();
        window.update(|window, cx| {
            page.update(cx, |page, cx| {
                page.cloud_shown = false;
                page.focus_session(shown, window, cx);
            })
        });
        settle(window);
    };
    reopen(window, None);
    let view = page.read_with(window, |page, _| page.scroll.bounds());
    assert_eq!(row(window, 0).expect("drawn").top(), view.top());
    reopen(window, Some("rec-150"));
    let shown = row(window, 150).expect("drawn");
    assert!(shown.top() >= view.top() && shown.bottom() <= view.bottom());
}

/// A row with a note line is taller than the others, and more so where the
/// note wraps: nothing may be painted over the row under it, not even in the
/// first frame, and the list has the room.
#[gpui::test]
fn a_row_with_a_note_has_room_for_it_at_every_width_and_scale(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut data = recordings(100);
    for index in [1, 2, 60, 99] {
        end_early(&mut data, index);
    }
    let (page, window) = library(&runtime, data, cx);
    assert_rows_touch(window, 0..8);
    let mut notes = Vec::new();
    for (width, scale) in [(1400., 1.), (1400., 1.25), (1400., 1.5), (420., 2.)] {
        window.simulate_scale_factor_change(scale);
        window.simulate_resize(gpui::size(gpui::px(width), gpui::px(700.)));
        page.update(window, |page, cx| {
            page.scroll.set_offset(gpui::Point::default());
            cx.notify();
        });
        window.run_until_parked();
        assert_rows_touch(window, 0..8);
        settle(window);
        assert_rows_touch(window, 0..8);
        let plain = row(window, 0).unwrap().size.height;
        notes.push(f32::from(row(window, 1).unwrap().size.height - plain));
        // The foot of the list is the foot of its last row.
        page.update(window, |page, cx| {
            page.show_row = Some("rec-99".into());
            cx.notify();
        });
        settle(window);
        assert_rows_touch(window, 90..100);
        let view = page.read_with(window, |page, _| page.scroll.bounds());
        let gap = f32::from(row(window, 99).unwrap().bottom() - view.bottom());
        assert!(gap.abs() <= 1., "{gap} at {width} px, scale {scale}");
    }
    assert!(notes.iter().all(|note| *note > 10.), "{notes:?}");
    assert!(notes[3] > notes[0] + 10., "it wraps: {notes:?}");
}

/// Scrolling a row away while one of its controls has the focus: the window's
/// own rule (`tab_focus::keep_focus`) hands it to the page, whose keys go on.
#[gpui::test]
fn focus_in_a_row_that_scrolls_away_goes_to_the_list(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let (page, window) = library(&runtime, recordings(200), cx);
    // The window's root, as the shell has one: not drawn here, so focus that
    // went past the page would show.
    let _keep = window.update(|window, cx| {
        page.update(cx, |_, cx| {
            let root = cx.focus_handle();
            crate::app::tab_focus::keep_focus(&root, window, cx)
        })
    });
    let list = page.read_with(window, |page, _| page.focus.clone());
    let mut scrolled_away = 0;
    for stops in 1..30 {
        page.update(window, |page, cx| {
            page.ui.active = Some("rec-9".into());
            page.scroll.set_offset(gpui::Point::default());
            cx.notify();
        });
        window.update(|window, cx| window.focus(&list, cx));
        settle(window);
        window.update(|window, cx| {
            for _ in 0..stops {
                window.focus_next(cx);
            }
        });
        settle(window);
        let control = window.update(|window, cx| window.focused(cx)).unwrap();
        page.update(window, |page, cx| {
            page.scroll
                .set_offset(gpui::point(gpui::px(0.), gpui::px(-6000.)));
            cx.notify();
        });
        settle(window);
        if window.update(|window, _| control.is_rendered(window)) {
            continue;
        }
        scrolled_away += 1;
        drop(control);
        settle(window);
        assert!(
            window.update(|window, _| list.is_focused(window)),
            "after {stops} Tabs"
        );
        window.simulate_keystrokes("down");
        settle(window);
        page.read_with(window, |page, _| {
            assert_eq!(page.ui.active.as_deref(), Some("rec-10"));
        });
    }
    assert!(scrolled_away > 3, "{scrolled_away} controls of rows");
}

/// A recording asked for but not listed must not move the list later, once
/// the user went on to something else.
#[gpui::test]
fn a_recording_that_never_came_does_not_scroll_the_list_later(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let (page, window) = library(&runtime, recordings(200), cx);
    let ask = |window: &mut VisualTestContext, id: Option<&str>| {
        window.update(|window, cx| page.update(cx, |page, cx| page.focus_session(id, window, cx)));
        settle(window);
        page.read_with(window, |page, _| page.show_row.clone())
    };
    assert_eq!(ask(window, Some("not-here")).as_deref(), Some("not-here"));
    assert_eq!(ask(window, None), None, "the Library opened anew");
    ask(window, Some("not-here"));
    let at = row(window, 1).unwrap().center();
    window.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-200.))),
        ..Default::default()
    });
    settle(window);
    page.read_with(window, |page, _| {
        assert_eq!(page.show_row, None, "the wheel");
        assert_eq!(page.scroll.offset().y, gpui::px(-200.));
    });

    // The scrollbar moves the list without a scroll event.
    ask(window, Some("not-here"));
    page.update(window, |page, cx| {
        page.scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(-900.)));
        cx.notify();
    });
    settle(window);
    page.read_with(window, |page, _| assert_eq!(page.show_row, None));

    ask(window, Some("not-here"));
    window.update(|window, cx| {
        page.update(cx, |page, cx| {
            page.search.update(cx, |input, cx| input.focus(window, cx));
        });
    });
    window.simulate_input("weekly");
    settle(window);
    page.read_with(window, |page, _| {
        assert_eq!(page.ui.query, "weekly");
        assert_eq!(page.show_row, None, "a search");
    });
    // Asking again empties the search, which is not the user's typing.
    assert_eq!(ask(window, Some("not-here")).as_deref(), Some("not-here"));
}

/// A taller window ends the list higher up, which moves a list that stood at
/// its end: that is not the user going on to something else.
#[gpui::test]
fn a_taller_window_keeps_waiting_for_the_recording(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let (page, window) = library(&runtime, recordings(200), cx);
    let size = |height: f32| gpui::size(gpui::px(1000.), gpui::px(height));
    window.simulate_resize(size(600.));
    settle(window);
    page.update(window, |page, cx| {
        page.scroll.scroll_to_bottom();
        cx.notify();
    });
    settle(window);
    window.update(|window, cx| {
        page.update(cx, |page, cx| {
            page.focus_session(Some("rec-new"), window, cx)
        })
    });
    settle(window);
    let stood = page.read_with(window, |page, _| page.scroll.offset().y);
    window.simulate_resize(size(900.));
    settle(window);
    page.update(window, |page, cx| {
        assert!(page.scroll.offset().y > stood, "the list was moved");
        assert_eq!(page.show_row.as_deref(), Some("rec-new"));
        let sessions = &mut page.test_data.as_mut().unwrap().sessions;
        let mut new = sessions[0].clone();
        new.id = "rec-new".into();
        sessions.insert(0, new);
        cx.notify();
    });
    settle(window);
    let came = window
        .debug_bounds("session-rec-new")
        .expect("the row is drawn");
    page.read_with(window, |page, _| {
        let view = page.scroll.bounds();
        assert!(
            came.top() >= view.top() && came.bottom() <= view.bottom(),
            "{came:?} is not in {view:?}"
        );
        assert_eq!(page.show_row, None);
    });
}

/// An import is shown in the whole list: the search goes, from the field too.
#[gpui::test]
fn an_import_empties_the_search_field(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let (page, window) = library(&runtime, recordings(200), cx);
    window.update(|window, cx| {
        page.update(cx, |page, cx| {
            page.search.update(cx, |input, cx| input.focus(window, cx));
        });
    });
    window.simulate_input("update 7");
    settle(window);
    let handle = window.update(|window, _| window.window_handle());
    page.update(window, |page, cx| {
        assert_eq!(page.ui.query, "update 7");
        page.show_imported("rec-120".into(), handle, cx);
        cx.notify();
    });
    settle(window);
    page.read_with(window, |page, cx| {
        assert_eq!(page.ui.query, "");
        assert_eq!(page.search.read(cx).value().to_string(), "");
    });
    // The row is the selected one, which is drawn out of view too.
    let imported = row(window, 120).expect("the row is drawn");
    page.read_with(window, |page, _| {
        let view = page.scroll.bounds();
        assert!(
            imported.top() >= view.top() && imported.bottom() <= view.bottom(),
            "{imported:?} is not in {view:?}"
        );
    });
}

/// Space on the row at the foot of the view brings in the selection bar, which
/// takes its height from the list: the row comes up with it.
#[gpui::test]
fn picking_the_last_row_in_view_keeps_it_in_view(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let (page, window) = library(&runtime, recordings(100), cx);
    window.update(|window, cx| page.update(cx, |page, cx| page.focus_session(None, window, cx)));
    for _ in 0..30 {
        window.simulate_keystrokes("down");
        settle(window);
    }
    let foot = |window: &mut VisualTestContext| {
        let (view, active) = page.read_with(window, |page, _| {
            let active = page.ui.active.clone().unwrap();
            let index = active.trim_start_matches("rec-").parse().unwrap();
            (page.scroll.bounds(), index)
        });
        let row = row(window, active).expect("the active row is drawn");
        (view, f32::from(row.bottom() - view.bottom()))
    };
    let (before, gap) = foot(window);
    assert!(gap.abs() <= 1., "at the foot of the view: {gap}");
    window.simulate_keystrokes("space");
    settle(window);
    let (after, gap) = foot(window);
    assert!(
        after.size.height < before.size.height,
        "the bar is there: {before:?}, {after:?}"
    );
    assert!(gap <= 1., "{gap} px below the view");
}

/// Prints one frame's time by how many recordings are loaded.
/// `cargo test -p videorc-app --release -- --ignored --nocapture a_library_frame`
#[gpui::test]
#[ignore = "a measurement, not a check"]
fn a_library_frame_by_rows(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    for count in [10, 50, 200, 500] {
        let (page, window) = library(&runtime, recordings(count), cx);
        let mut frames = Vec::new();
        let mut views = Vec::new();
        for _ in 0..60 {
            let started = std::time::Instant::now();
            std::hint::black_box(window.read(|cx| page.read(cx).view()));
            views.push(started.elapsed().as_secs_f64() * 1000.0);
            let started = std::time::Instant::now();
            window.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            frames.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        let median = |times: &mut Vec<f64>| {
            times.sort_by(f64::total_cmp);
            times[times.len() / 2]
        };
        println!(
            "{count} rows: frame {:.2} ms, of it the page's own facts {:.2} ms",
            median(&mut frames),
            median(&mut views)
        );
    }
}

/// The page where the main window has it: right of the sidebar, above the
/// status bar, under the window's notices.
struct MainWindow {
    page: Entity<LibraryScreen>,
    notices: Entity<Toaster>,
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let page = div().flex_1().min_w(px(0.)).child(self.page.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .child(div().flex_none().w(px(208.)))
                    .child(page),
            )
            .child(div().flex_none().h(px(STATUS_BAR)))
            .child(self.notices.clone())
    }
}

/// "Recording saved" has a Play, so it stays until it is closed. It lay over
/// Load more, and a click there loaded nothing.
#[gpui::test]
fn a_notice_never_lies_over_load_more(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut data = recordings(50);
    data.next_cursor = Some("more".into());
    // A count too long for the room beside the notice: it gives way, not the
    // button.
    data.totals = Some((i64::MAX, i64::MAX));
    let (view, window) = cx.add_window_view(|window, cx| MainWindow {
        page: cx.new(|cx| screen(&runtime, data, window, cx)),
        notices: cx.new(Toaster::new),
    });
    window.update(|window, _| window.activate_a11y_in_process());
    view.update_in(window, |view, window, cx| {
        view.notices.update(cx, |notices, cx| {
            let saved = ToastData::new(ToastKind::Success, "Recording saved");
            notices.show("saved", saved.action("Play", |_, _| {}), window, cx);
        });
    });
    // The smallest window, the one it opens with, and a large one.
    for (width, height) in [(960., 660.), (1180., 780.), (1920., 1080.)] {
        window.simulate_resize(gpui::size(px(width), px(height)));
        settle(window);
        let notice = window.debug_bounds("toast-card").expect("the notice shows");
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree = parse_gpui_tree(&dump).unwrap();
        let button = UiSelector::label("Load more").find(&tree).expect("drawn");
        let button = button.bounds.expect("placed");
        assert!(button.width > 40. && button.x > 208., "whole: {button:?}");
        // Beside it, whatever its height: up to three stand on each other.
        // The close button sticks out by 7 px.
        assert!(
            button.x + button.width + 7. < f64::from(notice.left()),
            "at {width} px: {button:?} under {notice:?}"
        );
    }
}

/// A recording that downloads from the website: its status, its button and
/// its menu item name the site that opens, also while `videorc.com` can't be
/// reached (W111).
#[gpui::test]
fn a_cloud_recordings_labels_name_the_site_that_opens(cx: &mut TestAppContext) {
    use crate::test_backend::{a11y_tree, install_accounts, press, reaches, sites_named};
    use videorc_protocol::web_hosts::WEB_ORIGINS;

    cx.update(videorc_kit::init);
    let runtime = runtime();
    let _entered = runtime.enter();
    let (backend, studio) = crate::test_backend::studio_alone();
    let accounts = install_accounts(&runtime, &backend, &studio, cx);
    let (page, window) = library(&runtime, LibraryData::default(), cx);
    let now = chrono::Utc::now();
    let recording = serde_json::from_value(json!({
        "id": "node-1",
        "showId": "show-1",
        "orientation": "h",
        "startedAt": (now - chrono::Duration::hours(2)).to_rfc3339(),
        "expiresAt": (now + chrono::Duration::days(5)).to_rfc3339(),
        "seconds": 600,
        "bytes": 1_000_000,
        "format": "mp4"
    }))
    .unwrap();
    page.update(window, |page, _| {
        page.cloud_shown = true;
        page.cloud_signed_in = Some(true);
        page.cloud.refreshed(&[recording]);
    });
    // There and back: the labels follow the site, whichever was first.
    let first = "https://videorc.com/account#cloud-recordings";
    let second = "https://www.videorc.app/account#cloud-recordings";
    for (origin, address) in [
        (WEB_ORIGINS[0], first),
        (WEB_ORIGINS[1], second),
        (WEB_ORIGINS[0], first),
    ] {
        reaches(&accounts, origin);
        let site = origin.strip_prefix("https://www.").unwrap();
        let open = format!("Open on {site}");
        let named = sites_named(window);
        assert!(named.contains(&open), "{named:?}");
        assert!(
            named
                .iter()
                .any(|text| text.ends_with(&format!("· On {site}"))),
            "{named:?}"
        );
        assert!(named.iter().all(|text| text.contains(site)), "{named:?}");
        let page_on_site = Some(address.to_string());
        press(window, "button", &open);
        assert_eq!(window.opened_url(), page_on_site);

        window.update(|_, cx| cx.open_url("about:blank"));
        press(
            window,
            "button",
            videorc_app_core::library::cloud::ROW_MENU_LABEL,
        );
        settle(window);
        let named = sites_named(window);
        assert!(named.iter().all(|text| text.contains(site)), "{named:?}");
        press(window, "menu-item", &open);
        assert_eq!(window.opened_url(), page_on_site);
        settle(window);
        assert!(
            a11y_tree(window)
                .walk()
                .iter()
                .all(|node| node.role != "menu-item"),
            "the menu closed"
        );
    }
}
