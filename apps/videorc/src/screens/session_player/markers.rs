use super::*;
use videorc_app_core::library::{
    copy,
    markers::{SessionMarker, marker_failure_detail},
};
impl Player {
    pub(super) fn load_markers(&mut self, more: bool, cx: &mut Context<Self>) {
        let Some(markers) = self.markers.as_mut() else {
            return;
        };
        #[cfg(debug_assertions)]
        if let Some(seed) = self.smoke_seed.as_ref() {
            markers.loading = false;
            markers.failure = None;
            if more {
                if markers.cursor.is_some() {
                    markers.cursor = None;
                    if !markers.markers.iter().any(|row| row.id == "smoke-m-more") {
                        markers.markers.push(SessionMarker {
                            id: "smoke-m-more".into(),
                            session_id: markers.session_id.clone(),
                            at_seconds: 95.0,
                            label: Some("Outro".into()),
                            source: "manual".into(),
                            created_at: String::new(),
                            revision: 1,
                        });
                    }
                }
            } else if !seed.markers_empty
                && let Some(rows) = &seed.markers
            {
                markers.markers = rows.clone();
                markers.cursor = seed.markers_has_more.then(|| "smoke-next".into());
            }
            cx.notify();
            return;
        }
        if more && markers.loading {
            return;
        }
        let cursor = if more { markers.cursor.clone() } else { None };
        let generation = markers.begin_load();
        let id = markers.session_id.clone();
        let core = self.core.clone();
        let epoch = self.marker_epoch;
        let job = self.runtime.spawn(async move {
            core.markers(&id, cursor.as_deref())
                .await
                .map_err(|e| (cursor, e))
        });
        cx.spawn(async move |entity, cx| {
            let result = job.await;
            let _ = entity.update(cx, |this, cx| {
                if epoch != this.marker_epoch {
                    return;
                }
                if let Some(markers) = this.markers.as_mut() {
                    match result {
                        Ok(Ok((rows, cursor))) => markers.loaded(generation, more, rows, cursor),
                        Ok(Err((cursor, error))) => markers.load_failed(generation, cursor, &error),
                        Err(_) => {
                            markers.loading = false;
                            this.error = Some(copy::COULDNT_LOAD_MARKERS.into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn select_marker(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(ms) = self.markers.as_mut().and_then(|m| m.select(id)) {
            self.seek(ms);
            cx.notify();
        }
    }
    pub(super) fn edit_marker(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(markers) = self.markers.as_mut() else {
            return;
        };
        if markers.pending || !self.core.data().online {
            return;
        }
        markers.start_rename(id);
        let draft = markers.draft.clone();
        self.input
            .update(cx, |input, cx| input.set_value(draft, window, cx));
        cx.on_next_frame(window, |this, window, cx| {
            this.input.read(cx).focus_handle(cx).focus(window, cx)
        });
        cx.notify();
    }
    pub(super) fn rename_marker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(markers) = self.markers.as_mut() else {
            return;
        };
        if markers.pending || !self.core.data().online {
            return;
        }
        let Some(id) = markers.editing.clone() else {
            return;
        };
        let draft = markers.draft.trim().to_owned();
        #[cfg(debug_assertions)]
        if self.smoke_seed.is_some() {
            if let Some(row) = markers.markers.iter_mut().find(|row| row.id == id) {
                row.label = (!draft.is_empty()).then_some(draft);
            }
            markers.editing = None;
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        let session = markers.session_id.clone();
        let core = self.core.clone();
        let epoch = self.marker_epoch;
        markers.pending = true;
        let job = self.runtime.spawn(async move {
            core.rename_marker(&session, &id, (!draft.is_empty()).then_some(draft.as_str()))
                .await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let result = job.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                if epoch != this.marker_epoch {
                    return;
                }
                if let Some(markers) = this.markers.as_mut() {
                    markers.pending = false;
                    match result {
                        Ok(Ok(())) => {
                            markers.editing = None;
                            this.focus.focus(window, cx);
                        }
                        Ok(Err(error)) => {
                            this.error = Some(format!(
                                "{}: {}",
                                copy::COULDNT_RENAME_MARKER,
                                marker_failure_detail(&error)
                            ))
                        }
                        Err(_) => this.error = Some(copy::COULDNT_RENAME_MARKER.into()),
                    }
                }
                this.load_markers(false, cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn remove_marker(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(markers) = self.markers.as_mut() else {
            return;
        };
        if !self.core.data().online || markers.pending || self.deleting.contains_key(id) {
            return;
        }
        let Some(marker) = markers.hide(id) else {
            return;
        };
        self.focus.focus(window, cx);
        let session = markers.session_id.clone();
        let epoch = self.marker_epoch;
        let gate = std::rc::Rc::new(std::cell::Cell::new(false));
        self.deleting.insert(id.to_owned(), gate.clone());
        let weak = cx.entity().downgrade();
        let undo_weak = weak.clone();
        let undo_marker = marker.clone();
        let undo_gate = gate.clone();
        let toast_id = videorc_app_core::library::markers::marker_delete_toast_id(id);
        let undo_toast = toast_id.clone();
        let mut toast = videorc_kit::toast::ToastData::new(
            videorc_kit::toast::ToastKind::Plain,
            copy::marker_deleted(&videorc_app_core::library::markers::marker_name(&marker)),
        )
        .description(videorc_app_core::library::markers::marker_time(
            marker.at_seconds,
        ))
        .action(copy::UNDO, move |_, cx| {
            if undo_gate.replace(true) {
                return;
            }
            let _ = undo_weak.update(cx, |this, cx| {
                this.deleting.remove(&undo_marker.id);
                this.delete_flushes.remove(&undo_marker.id);
                this.restore_marker(epoch, &undo_marker);
                cx.notify();
            });
            let hub = cx
                .global::<crate::screens::notifications::Shared>()
                .0
                .clone();
            hub.update(cx, |_, cx| {
                cx.emit(crate::screens::notifications::Delivery::Dismiss(
                    undo_toast.clone(),
                ))
            });
        });
        toast.timeout = Some(Some(std::time::Duration::from_millis(
            videorc_app_core::library::markers::MARKER_DELETE_UNDO_MS,
        )));
        let core = self.core.clone();
        let runtime = self.runtime.clone();
        #[cfg(debug_assertions)]
        let seeded = self.smoke_seed.is_some();
        let flush: std::rc::Rc<dyn Fn(&mut gpui::App)> = std::rc::Rc::new(move |cx| {
            if gate.replace(true) {
                return;
            }
            #[cfg(debug_assertions)]
            if seeded {
                let id = marker.id.clone();
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.deleting.remove(&id);
                        this.delete_flushes.remove(&id);
                        cx.notify();
                    });
                });
                return;
            }
            let target = marker.id.clone();
            let core = core.clone();
            let session = session.clone();
            let item = marker.clone();
            let weak = weak.clone();
            let job = runtime.spawn(async move { core.delete_marker(&session, &target).await });
            cx.spawn(async move |cx| {
                let result = job.await;
                let _ = weak.update(cx, |this, cx| {
                    this.deleting.remove(&item.id);
                    this.delete_flushes.remove(&item.id);
                    if !matches!(result, Ok(Ok(()))) {
                        this.restore_marker(epoch, &item);
                        this.error = Some(copy::COULDNT_DELETE_MARKER.into());
                    }
                    if this.active {
                        this.load_markers(false, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        });
        self.delete_flushes.insert(id.to_owned(), flush.clone());
        let finish: videorc_kit::toast::ActionHandler = std::rc::Rc::new(move |_, cx| flush(cx));
        toast.on_close = Some(finish.clone());
        toast.on_auto_close = Some(finish);
        let hub = cx
            .global::<crate::screens::notifications::Shared>()
            .0
            .clone();
        hub.update(cx, |hub, cx| hub.press_toast(toast_id, toast, cx));
        cx.notify();
    }
    pub(super) fn flush_deletes(&mut self, cx: &mut gpui::App) {
        let pending = std::mem::take(&mut self.delete_flushes);
        for (id, flush) in pending {
            flush(cx);
            if let Some(shared) = cx.try_global::<crate::screens::notifications::Shared>() {
                let hub = shared.0.clone();
                hub.update(cx, |_, cx| {
                    cx.emit(crate::screens::notifications::Delivery::Dismiss(
                        videorc_app_core::library::markers::marker_delete_toast_id(&id),
                    ))
                });
            }
        }
    }
    fn restore_marker(&mut self, epoch: u64, marker: &SessionMarker) {
        if epoch != self.marker_epoch {
            return;
        }
        if let Some(markers) = self.markers.as_mut() {
            markers.hidden.remove(&marker.id);
            if !markers.markers.iter().any(|row| row.id == marker.id) {
                markers.markers.push(marker.clone());
                markers
                    .markers
                    .sort_by(|a, b| a.at_seconds.total_cmp(&b.at_seconds));
            }
        }
    }
}

#[cfg(test)]
mod undo_tests {
    use std::time::Duration;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowVisibility, div, point, px};
    use serde_json::json;
    use videorc_app_core::library::markers::{MARKER_DELETE_UNDO_MS, marker_delete_toast_id};

    use super::*;
    use crate::screens::notifications::{Centre, Hub, Shared};
    use crate::test_backend;

    const MARKER: &str = "k1";
    const UNDO_TIME: Duration = Duration::from_millis(MARKER_DELETE_UNDO_MS);

    /// The main window, as far as a marker's delete needs it.
    struct Page {
        player: Option<Entity<Player>>,
        centre: Entity<Centre>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.centre.read(cx).toasts())
        }
    }

    /// An open recording with one saved marker.
    struct Recording<'a> {
        backend: test_backend::Counting,
        page: Entity<Page>,
        window: &'a mut VisualTestContext,
    }

    impl<'a> Recording<'a> {
        fn open(cx: &'a mut TestAppContext) -> Self {
            cx.executor().allow_parking();
            cx.update(videorc_kit::init);
            let backend = test_backend::Counting::start("session.marker.delete", "markerId");
            let _entered = backend.runtime.enter();
            let studio = backend.studio.clone();
            let handle = backend.runtime.handle().clone();
            let state = backend.state.subscribe();
            let core = Arc::new(Core::new(
                studio.backend().clone(),
                Files::new(state.clone()),
            ));
            core.on_event(test_backend::ready());
            let hub = {
                let (studio, handle) = (studio.clone(), handle.clone());
                cx.new(|cx| Hub::new(studio, handle, state.clone(), None, cx))
            };
            cx.update(|cx| cx.set_global(Shared(hub.clone())));
            let session: SessionListItem = serde_json::from_value(json!({
                "id": "s1", "title": "Weekly update", "startedAt": "2026-12-25T10:00:00Z",
                "status": "completed", "mode": "record", "healthEventCount": 0,
                "sessionLogCount": 0, "aiArtifactCount": 0, "commentCount": 0,
            }))
            .unwrap();
            let (page, window) = cx.add_window_view(|window, cx| {
                let player = cx.new(|cx| {
                    let files = Files::new(state);
                    let logger = Logger::silent();
                    let mut player = Player::new(core, files, studio, handle, logger, window, cx);
                    let mut markers = MarkersState::open(&session);
                    markers.markers.push(SessionMarker {
                        id: MARKER.into(),
                        session_id: "s1".into(),
                        at_seconds: 12.,
                        ..SessionMarker::default()
                    });
                    player.markers = Some(markers);
                    player.active = true;
                    player
                });
                Page {
                    player: Some(player),
                    centre: cx.new(|cx| Centre::new(hub, "main", window, cx)),
                }
            });
            window.run_until_parked();
            drop(_entered);
            Self {
                backend,
                page,
                window,
            }
        }

        fn player(&self) -> Entity<Player> {
            self.page
                .read_with(&*self.window, |page, _| page.player.clone())
                .expect("the player")
        }

        fn listed(&self) -> bool {
            self.player().read_with(&*self.window, |player, _| {
                let markers = player.markers.as_ref().unwrap();
                markers.markers.iter().any(|marker| marker.id == MARKER)
            })
        }

        /// Delete, as the marker's button presses it.
        fn delete(&mut self) {
            let _entered = self.backend.runtime.enter();
            let player = self.player();
            self.window.update(|window, cx| {
                player.update(cx, |player, cx| player.remove_marker(MARKER, window, cx));
            });
            self.window.run_until_parked();
            assert!(!self.listed());
            assert!(self.offers_undo());
        }

        fn offers_undo(&self) -> bool {
            self.page.read_with(&*self.window, |page, cx| {
                let toast = marker_delete_toast_id(MARKER).into();
                page.centre.read(cx).toasts().read(cx).contains(&toast)
            })
        }

        fn pass(&mut self, time: Duration) {
            let _entered = self.backend.runtime.enter();
            self.window.executor().advance_clock(time);
            self.window.run_until_parked();
        }

        /// The deletes the backend was asked for, once `count` came.
        fn sent(&mut self, count: usize) -> usize {
            let asked = self.backend.asked(count, self.window);
            assert!(asked.iter().all(|id| id == MARKER), "{asked:?}");
            asked.len()
        }

        fn toast(&mut self) -> gpui::Bounds<gpui::Pixels> {
            self.window.debug_bounds("toast-card").expect("the toast")
        }
    }

    /// The delete hung on its toast, whose time stands still in a window
    /// nobody sees.
    #[gpui::test]
    fn a_deleted_marker_goes_behind_a_covered_window(cx: &mut TestAppContext) {
        let mut it = Recording::open(cx);
        it.delete();
        it.window
            .simulate_visibility_change(WindowVisibility::Hidden);
        it.pass(UNDO_TIME - Duration::from_millis(50));
        assert_eq!(it.sent(0), 0, "Undo still counts");
        it.pass(Duration::from_millis(50));
        assert!(!it.offers_undo(), "no Undo for what went out");
        assert_eq!(it.sent(1), 1);

        it.window
            .simulate_visibility_change(WindowVisibility::Visible);
        it.pass(UNDO_TIME * 5);
        assert!(!it.offers_undo());
        assert_eq!(it.sent(1), 1);
    }

    #[gpui::test]
    fn undo_in_time_keeps_the_marker(cx: &mut TestAppContext) {
        let mut it = Recording::open(cx);
        it.delete();
        let card = it.toast();
        // The Undo chip ends 17 px in from the card's right edge.
        it.window.simulate_click(
            point(card.right() - px(30.), card.center().y),
            Modifiers::none(),
        );
        it.pass(UNDO_TIME * 2);
        assert!(it.listed(), "it is back");
        assert!(!it.offers_undo());
        assert_eq!(it.sent(0), 0);
    }

    /// The page closes the player, or goes with it.
    #[gpui::test]
    fn leaving_the_page_sends_a_waiting_delete_once(cx: &mut TestAppContext) {
        let mut it = Recording::open(cx);
        it.delete();
        {
            let _entered = it.backend.runtime.enter();
            let player = it.player();
            it.window
                .update(|window, cx| player.update(cx, |player, cx| player.dismiss(window, cx)));
            drop(player);
            it.page.update(it.window, |page, _| page.player = None);
            it.window.run_until_parked();
        }
        assert!(!it.offers_undo());
        assert_eq!(it.sent(1), 1);
        it.pass(UNDO_TIME * 2);
        assert_eq!(it.sent(1), 1);
    }

    /// The toast's X, its time, the page and the quit, in the same moment.
    #[gpui::test]
    fn a_delete_that_ends_in_every_way_at_once_goes_once(cx: &mut TestAppContext) {
        let mut it = Recording::open(cx);
        it.delete();
        let card = it.toast();
        {
            let _entered = it.backend.runtime.enter();
            it.window.executor().advance_clock(UNDO_TIME);
            // Its close button stands on the card's top-left corner.
            it.window.simulate_click(
                point(card.left() + px(3.), card.top() + px(3.)),
                Modifiers::none(),
            );
            let handle = it.backend.runtime.handle().clone();
            it.window
                .update(|_, cx| crate::app::undo::send_waiting(cx))
                .wait(&handle);
            it.page.update(it.window, |page, _| page.player = None);
            it.window.run_until_parked();
        }
        assert_eq!(it.sent(1), 1);
    }
}
