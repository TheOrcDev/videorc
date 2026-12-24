use std::sync::Arc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use videorc_app_core::{
    Logger,
    client::{BackendClient, ClientConfig},
    library::LibraryData,
    studio::{Studio, StudioConfig},
    supervisor::BackendState,
};

use super::*;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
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
    let (page, window) = cx.add_window_view(|window, cx| {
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
    });
    window.run_until_parked();
    (page, window)
}

fn drawn(window: &mut VisualTestContext, index: usize) -> bool {
    row(window, index).is_some()
}

/// Where the last frame put a row. `debug_bounds` keys are `&'static str`.
fn row(window: &mut VisualTestContext, index: usize) -> Option<gpui::Bounds<gpui::Pixels>> {
    window.debug_bounds(Box::leak(format!("session-rec-{index}").into_boxed_str()))
}

/// The list places rows by `ROW_HEIGHT`, so a row must be exactly that tall
/// whatever it shows: a chip, a warning, a long title, a problem file.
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
    assert_eq!(f32::from(range + view.size.height), rows::list_height(500));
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
    let (page, window) = library(&runtime, recordings(200), cx);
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
    window.run_until_parked();
    assert!(in_view(window, 120), "the shown recording");
    window.simulate_keystrokes("end");
    window.run_until_parked();
    assert!(in_view(window, 199), "End");
    window.simulate_keystrokes("home");
    window.run_until_parked();
    assert!(in_view(window, 0), "Home");
    for _ in 0..40 {
        window.simulate_keystrokes("down");
    }
    window.run_until_parked();
    assert!(in_view(window, 40), "Down past the foot of the view");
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
        window.run_until_parked();
        // The frame the first one asks for; a test window has none of its own.
        window.update(|window, _| window.refresh());
        window.run_until_parked();
    };
    reopen(window, None);
    let view = page.read_with(window, |page, _| page.scroll.bounds());
    assert_eq!(row(window, 0).expect("drawn").top(), view.top());
    reopen(window, Some("rec-150"));
    let shown = row(window, 150).expect("drawn");
    assert!(shown.top() >= view.top() && shown.bottom() <= view.bottom());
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
