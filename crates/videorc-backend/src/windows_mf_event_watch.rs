//! Media Foundation tells an encoder's thread when its transform has news.
//!
//! An asynchronous transform queues an event when it wants an input or has an
//! output. Asking for them every millisecond woke the thread about 700 times a
//! second for a 60 fps recording, nearly always for nothing. `BeginGetEvent`
//! has Media Foundation call back when the next event is there instead, and the
//! callback wakes the thread, which takes that event and any others queued.
//!
//! While a request is outstanding `GetEvent` is refused, so every read of the
//! transform's events goes through [`EventWatch::next`].

use std::sync::{Arc, Mutex, MutexGuard};

use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult, IMFMediaEvent, IMFMediaEventGenerator,
    MF_E_NO_EVENTS_AVAILABLE, MF_EVENT_FLAG_NO_WAIT,
};
use windows::core::{ComObject, Ref};

/// Wakes the thread that owns the encoder. Called from Media Foundation's own
/// threads, so it only signals.
pub(crate) type EncoderWake = Arc<dyn Fn() + Send + Sync>;

/// Set to `poll` to ask for the events on a timer, as before.
const EVENTS_ENV: &str = "VIDEORC_WINDOWS_ENCODER_EVENTS";

/// The wake for a new encoder, or `None` when polling was asked for.
pub(crate) fn wake_unless_polling(wake: EncoderWake) -> Option<EncoderWake> {
    let polling = std::env::var(EVENTS_ENV).is_ok_and(|value| value.trim() == "poll");
    (!polling).then_some(wake)
}

/// A finished request on its way from the callback to the encoder's thread.
struct Finished(IMFAsyncResult);

// SAFETY: Media Foundation's async results are free-threaded, and both the
// callback's thread and the encoder's are in the multithreaded apartment.
unsafe impl Send for Finished {}

#[derive(Default)]
struct Mail {
    finished: Option<Finished>,
    /// The owner is gone. A result holds the callback, and the callback this
    /// inbox, so one left here would keep all three.
    closed: bool,
}

#[derive(Default)]
struct Inbox(Mutex<Mail>);

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Mail> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[windows::core::implement(IMFAsyncCallback)]
struct EventReady {
    inbox: Arc<Inbox>,
    wake: EncoderWake,
}

#[allow(non_snake_case)]
impl IMFAsyncCallback_Impl for EventReady_Impl {
    fn GetParameters(&self, _flags: *mut u32, _queue: *mut u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        if let Some(result) = result.as_ref() {
            let mut mail = self.inbox.lock();
            if !mail.closed {
                mail.finished = Some(Finished(result.clone()));
            }
        }
        (self.wake)();
        Ok(())
    }
}

struct Subscription {
    inbox: Arc<Inbox>,
    callback: IMFAsyncCallback,
    /// A request is outstanding, or finished and not taken yet.
    armed: bool,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let unread = {
            let mut mail = self.inbox.lock();
            mail.closed = true;
            mail.finished.take()
        };
        drop(unread);
    }
}

/// One transform's events, asked for by its own thread.
pub(crate) struct EventWatch {
    /// `None` when the owner polls: no wake was given, or Media Foundation
    /// refused the request.
    subscription: Option<Subscription>,
}

impl EventWatch {
    pub(crate) fn new(wake: Option<EncoderWake>) -> Self {
        Self {
            subscription: wake.map(|wake| {
                let inbox = Arc::<Inbox>::default();
                Subscription {
                    callback: ComObject::new(EventReady {
                        inbox: Arc::clone(&inbox),
                        wake,
                    })
                    .into_interface(),
                    inbox,
                    armed: false,
                }
            }),
        }
    }

    /// Whether the owner is woken for the next event. Otherwise it must keep
    /// asking.
    pub(crate) fn wakes_owner(&self) -> bool {
        self.subscription
            .as_ref()
            .is_some_and(|subscription| subscription.armed)
    }

    /// The next queued event; never waits. `None` means none is there, and
    /// that the owner is woken when one is ([`Self::wakes_owner`]).
    pub(crate) fn next(
        &mut self,
        events: &IMFMediaEventGenerator,
    ) -> windows::core::Result<Option<IMFMediaEvent>> {
        if let Some(subscription) = self.subscription.as_mut()
            && subscription.armed
        {
            let Some(Finished(result)) = subscription.inbox.lock().finished.take() else {
                return Ok(None);
            };
            subscription.armed = false;
            // SAFETY: the result of this generator's own request.
            return unsafe { events.EndGetEvent(&result) }.map(Some);
        }
        // SAFETY: no request is outstanding on this live generator.
        match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(event) => return Ok(Some(event)),
            Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => {}
            Err(error) => return Err(error),
        }
        if let Some(subscription) = self.subscription.as_mut() {
            // An event queued since the look above finishes this at once.
            // SAFETY: a live generator and a callback that owns its state.
            match unsafe { events.BeginGetEvent(&subscription.callback, None) } {
                Ok(()) => subscription.armed = true,
                Err(error) => {
                    tracing::warn!(
                        "Media Foundation does not report this encoder's events ({error}); asking for them every millisecond instead"
                    );
                    self.subscription = None;
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    //! Against Media Foundation's own event queue, which transforms use too.

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
    use std::time::Duration;

    use windows::Win32::Foundation::S_OK;
    use windows::Win32::Media::MediaFoundation::{
        IMFMediaEventGenerator_Impl, IMFMediaEventQueue, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
        MF_VERSION, MFCreateEventQueue, MFSTARTUP_FULL, MFShutdown, MFStartup,
    };
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::core::{GUID, HRESULT, IUnknown};

    use super::*;

    const SOON: Duration = Duration::from_secs(10);

    /// A transform's event side: `IMFMediaEventGenerator` over a real queue.
    #[windows::core::implement(IMFMediaEventGenerator)]
    struct Generator {
        queue: IMFMediaEventQueue,
        refuses_requests: Arc<AtomicBool>,
    }

    #[allow(non_snake_case)]
    impl IMFMediaEventGenerator_Impl for Generator_Impl {
        fn GetEvent(
            &self,
            flags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
        ) -> windows::core::Result<IMFMediaEvent> {
            unsafe { self.queue.GetEvent(flags.0) }
        }

        fn BeginGetEvent(
            &self,
            callback: Ref<IMFAsyncCallback>,
            state: Ref<IUnknown>,
        ) -> windows::core::Result<()> {
            if self.refuses_requests.load(Ordering::Relaxed) {
                return Err(E_NOTIMPL.into());
            }
            unsafe { self.queue.BeginGetEvent(callback.as_ref(), state.as_ref()) }
        }

        fn EndGetEvent(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<IMFMediaEvent> {
            unsafe { self.queue.EndGetEvent(result.as_ref()) }
        }

        fn QueueEvent(
            &self,
            event: u32,
            extended: *const GUID,
            status: HRESULT,
            value: *const PROPVARIANT,
        ) -> windows::core::Result<()> {
            unsafe {
                self.queue
                    .QueueEventParamVar(event, extended, status, value)
            }
        }
    }

    struct Fixture {
        queue: IMFMediaEventQueue,
        events: IMFMediaEventGenerator,
        refuses_requests: Arc<AtomicBool>,
        wakes: Receiver<()>,
        wake: Option<EncoderWake>,
    }

    impl Fixture {
        fn new() -> Self {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                MFStartup(MF_VERSION, MFSTARTUP_FULL).expect("Media Foundation starts");
            }
            let queue = unsafe { MFCreateEventQueue() }.expect("an event queue");
            let refuses_requests = Arc::new(AtomicBool::new(false));
            let (sender, wakes) = channel();
            Self {
                events: ComObject::new(Generator {
                    queue: queue.clone(),
                    refuses_requests: Arc::clone(&refuses_requests),
                })
                .into_interface(),
                queue,
                refuses_requests,
                wakes,
                wake: Some(Arc::new(move || {
                    let _ = sender.send(());
                })),
            }
        }

        fn queue(&self, event: u32) {
            unsafe {
                self.events
                    .QueueEvent(event, &GUID::zeroed(), S_OK, std::ptr::null())
            }
            .expect("queued");
        }

        /// Every event there now, as the encoder reads them.
        fn collect(&self, watch: &mut EventWatch) -> Vec<u32> {
            std::iter::from_fn(|| watch.next(&self.events).expect("readable"))
                .map(|event| unsafe { event.GetType() }.expect("a type"))
                .collect()
        }

        /// Woken until `count` events have been read; how the worker runs.
        fn collect_woken(&self, watch: &mut EventWatch, count: usize) -> Vec<u32> {
            let mut events = Vec::new();
            while events.len() < count {
                self.wakes.recv_timeout(SOON).expect("woken for the event");
                events.extend(self.collect(watch));
            }
            events
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            unsafe {
                let _ = self.queue.Shutdown();
                let _ = MFShutdown();
            }
        }
    }

    #[test]
    fn windows_encoder_event_watch_wakes_for_each_event_and_loses_none() {
        let mut fixture = Fixture::new();
        let mut watch = EventWatch::new(fixture.wake.take());

        // Queued before anyone asked: read at once, no wake needed.
        fixture.queue(601);
        fixture.queue(602);
        assert_eq!(fixture.collect(&mut watch), [601, 602]);
        assert!(watch.wakes_owner(), "the next one wakes");
        assert_eq!(
            fixture.wakes.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout),
            "nothing to wake for"
        );

        // Many rounds of one, two and three events, in order.
        let mut next = 603;
        for round in 0..200 {
            let count = round % 3 + 1;
            let expected: Vec<u32> = (next..).take(count).collect();
            expected.iter().for_each(|&event| fixture.queue(event));
            assert_eq!(fixture.collect_woken(&mut watch, count), expected);
            assert!(watch.wakes_owner());
            next += count as u32;
        }
    }

    /// Dropping an encoder shuts its transform down, which forgets an
    /// outstanding request without a callback. An event may also have come in
    /// that nobody read. Neither may keep the callback and its wake.
    #[test]
    fn windows_encoder_event_watch_leaves_nothing_behind_after_a_shutdown() {
        for unread in [false, true] {
            let mut fixture = Fixture::new();
            let mut watch = EventWatch::new(fixture.wake.take());
            assert_eq!(fixture.collect(&mut watch), [0; 0]);
            assert!(watch.wakes_owner());
            if unread {
                fixture.queue(601);
                fixture.wakes.recv_timeout(SOON).expect("woken");
            }
            unsafe { fixture.queue.Shutdown() }.expect("shut down");
            drop(watch);
            assert_eq!(
                fixture.wakes.recv_timeout(SOON),
                Err(RecvTimeoutError::Disconnected),
                "the callback and its wake are gone (unread: {unread})"
            );
        }
    }

    #[test]
    fn windows_encoder_event_watch_polls_without_a_wake_or_when_refused() {
        let mut fixture = Fixture::new();
        fixture.refuses_requests.store(true, Ordering::Relaxed);
        for wake in [None, fixture.wake.take()] {
            let mut watch = EventWatch::new(wake);
            assert_eq!(fixture.collect(&mut watch), [0; 0]);
            assert!(!watch.wakes_owner(), "the owner keeps asking");
            fixture.queue(601);
            fixture.queue(602);
            assert_eq!(fixture.collect(&mut watch), [601, 602]);
            assert!(!watch.wakes_owner());
        }
    }
}
