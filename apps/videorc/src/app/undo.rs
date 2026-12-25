//! An action that goes out a moment after the press, so it can be taken back:
//! Remove from chat, a marker's delete.
//!
//! The time is the action's own. It used to be the Undo toast's, and a toast's
//! time stands still while its window is covered or minimised, or the pointer
//! rests on it: a removed message stayed in the chat, for viewers too, until
//! the streamer looked at the window again. Now the toast only offers Undo and
//! leaves when the action goes.
//!
//! It goes out once, whichever comes first: its time is over, the toast's X,
//! the page or the window closes ([`Undoable::now`]), or the app quits
//! ([`send_waiting`]).

use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gpui::{App, Global};
use tokio::sync::oneshot;

/// How long a quit waits for the requests it just sent to be answered.
const QUIT_WAIT: Duration = Duration::from_secs(1);

/// Resolves when the action's request was answered, or dropped.
pub type Answered = oneshot::Receiver<()>;

type Act = Box<dyn FnOnce(&mut App) -> Answered>;

#[derive(Clone)]
pub struct Undoable(Rc<Cell<Option<Act>>>);

/// Every action that may still wait, for the quit.
#[derive(Default)]
struct Waiting(Vec<Weak<Cell<Option<Act>>>>);

impl Global for Waiting {}

impl Undoable {
    /// `act` runs when `time` is over, even with its page gone. It is called
    /// from anywhere, so it must not update an entity itself: it sends, and
    /// leaves the rest to [`App::defer`] and to a task of its own.
    pub fn after(
        time: Duration,
        cx: &mut App,
        act: impl FnOnce(&mut App) -> Answered + 'static,
    ) -> Self {
        let act: Act = Box::new(act);
        let this = Self(Rc::new(Cell::new(Some(act))));
        let waiting = &mut cx.default_global::<Waiting>().0;
        waiting.retain(|one| one.strong_count() > 0);
        waiting.push(Rc::downgrade(&this.0));
        let due = this.clone();
        let timer = cx.background_executor().timer(time);
        cx.spawn(async move |cx| {
            timer.await;
            cx.update(|cx| {
                due.now(cx);
            });
        })
        .detach();
        this
    }

    /// Takes it back. False when it has gone out already.
    pub fn undo(&self) -> bool {
        self.0.take().is_some()
    }

    /// Sends it now, unless it was sent or taken back.
    pub fn now(&self, cx: &mut App) -> Option<Answered> {
        self.0.take().map(|act| act(cx))
    }
}

/// Sends what still waits, at once. A quit calls it before anything else.
pub fn send_waiting(cx: &mut App) -> Sent {
    let waiting = std::mem::take(&mut cx.default_global::<Waiting>().0);
    let sent = waiting
        .iter()
        .filter_map(Weak::upgrade)
        .filter_map(|one| Undoable(one).now(cx))
        .collect();
    Sent(sent)
}

/// What a quit just sent.
#[derive(Default)]
#[must_use = "the backend stops without having answered"]
pub struct Sent(Vec<Answered>);

impl Sent {
    /// Gives the backend a moment to answer, right before it stops: the
    /// platform may take a second, so the windows are gone by then.
    pub fn wait(self, runtime: &tokio::runtime::Handle) {
        if self.0.is_empty() {
            return;
        }
        let (done, answered) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            for answered in self.0 {
                let _ = answered.await;
            }
            let _ = done.send(());
        });
        // As the backend's stop: this thread waits, never inside the runtime.
        let _ = answered.recv_timeout(QUIT_WAIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    const TIME: Duration = Duration::from_secs(3);

    /// An action that counts how often it went out.
    fn counted(cx: &mut TestAppContext) -> (Undoable, Rc<Cell<usize>>) {
        let sent = Rc::new(Cell::new(0));
        let count = sent.clone();
        let undoable = cx.update(|cx| {
            Undoable::after(TIME, cx, move |_| {
                count.set(count.get() + 1);
                oneshot::channel().1
            })
        });
        (undoable, sent)
    }

    fn pass(cx: &mut TestAppContext, time: Duration) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn it_goes_out_when_its_time_is_over_with_nobody_holding_it(cx: &mut TestAppContext) {
        let (undoable, sent) = counted(cx);
        drop(undoable);
        pass(cx, TIME - Duration::from_millis(1));
        assert_eq!(sent.get(), 0);
        pass(cx, Duration::from_millis(1));
        assert_eq!(sent.get(), 1);
    }

    #[gpui::test]
    fn undo_in_time_sends_nothing_and_later_says_so(cx: &mut TestAppContext) {
        let (undoable, sent) = counted(cx);
        assert!(undoable.undo());
        pass(cx, TIME * 2);
        assert_eq!(sent.get(), 0);

        let (undoable, sent) = counted(cx);
        pass(cx, TIME);
        assert!(!undoable.undo(), "too late");
        assert_eq!(sent.get(), 1);
    }

    #[gpui::test]
    fn everything_that_ends_it_at_once_sends_it_once(cx: &mut TestAppContext) {
        let runtime = crate::test_backend::runtime();
        let (undoable, sent) = counted(cx);
        cx.update(|cx| {
            assert!(undoable.now(cx).is_some());
            assert!(undoable.now(cx).is_none());
            send_waiting(cx).wait(runtime.handle());
        });
        pass(cx, TIME);
        assert!(!undoable.undo());
        assert_eq!(sent.get(), 1);
    }

    #[gpui::test]
    fn a_quit_sends_what_still_waits(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        let (_one, sent) = counted(cx);
        let (other, taken_back) = counted(cx);
        assert!(other.undo());
        cx.update(send_waiting).wait(runtime.handle());
        assert_eq!(sent.get(), 1);
        pass(cx, TIME);
        assert_eq!((sent.get(), taken_back.get()), (1, 0));
    }
}
