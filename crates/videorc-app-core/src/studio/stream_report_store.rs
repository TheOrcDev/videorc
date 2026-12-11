//! Destinations → After the stream as the Studio runs it
//! (`streamReport.email.get` / `.set` / `.sendLast`, `streamReport.history.set`).
//!
//! Pure view and request-numbering rules live in
//! [`crate::livestream::stream_report`]. This module drives those rules
//! against the backend, as `StreamReportEmailSection` does: a failed first
//! read retries itself (QA F13) on a spawned timer that a newer read or
//! save cancels; a failed save toasts, puts the confirmed choice back and
//! reads again; a send that says the choice changed elsewhere reads again;
//! `account.changed` forgets the old account's choices and reads afresh.
//! RPC names match Electron.

use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;

use super::{Studio, StudioBackend};
use crate::client::RpcError;
use crate::livestream::stream_report::{
    AfterReadFailure, EMAIL_SAVE_OBJECT, HISTORY_SAVE_OBJECT, Section, State,
};
use crate::user_error::{Failure, UserErrorContext, toast_user_error};

pub const EMAIL_GET: &str = "streamReport.email.get";
pub const EMAIL_SET: &str = "streamReport.email.set";
pub const HISTORY_SET: &str = "streamReport.history.set";
pub const EMAIL_SEND_LAST: &str = "streamReport.email.sendLast";

/// `toastUserError(error, { action: 'save', object })` for each switch.
const SAVE_EMAIL: UserErrorContext = UserErrorContext {
    action: "save",
    object: EMAIL_SAVE_OBJECT,
};
const SAVE_HISTORY: UserErrorContext = UserErrorContext {
    action: "save",
    object: HISTORY_SAVE_OBJECT,
};
const EMAIL_TOAST_ID: &str = "stream-report-email-save";
const HISTORY_TOAST_ID: &str = "stream-report-history-save";

/// What Destinations' After the stream section reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamReportStore {
    pub section: Section,
}

impl<B: StudioBackend> Studio<B> {
    pub fn stream_report(&self) -> watch::Receiver<StreamReportStore> {
        self.stream_report_tx.subscribe()
    }

    pub fn stream_report_now(&self) -> StreamReportStore {
        self.stream_report_tx.borrow().clone()
    }

    fn edit_stream_report(&self, edit: impl FnOnce(&mut StreamReportStore) -> bool) {
        self.stream_report_tx.send_if_modified(edit);
    }

    /// Bootstrap / page open: `streamReport.email.get`.
    pub(super) async fn read_stream_report(&self) {
        let request = {
            let mut request = 0;
            self.edit_stream_report(|store| {
                request = store.section.read_started();
                true
            });
            request
        };
        self.fetch_stream_report(request).await;
    }

    /// Try again after a failed read (resets the QA F13 retry cycle).
    pub async fn reload_stream_report(&self) {
        let request = {
            let mut request = 0;
            self.edit_stream_report(|store| {
                request = store.section.retry_started();
                true
            });
            request
        };
        self.fetch_stream_report(request).await;
    }

    /// One read; a failed first read keeps retrying on its own timer
    /// (2 s, 5 s, 15 s), which a newer read or save cancels.
    async fn fetch_stream_report(&self, request: u64) {
        let AfterReadFailure::RetryAfter(wait) =
            read_stream_report_once(self.backend.as_ref(), &self.stream_report_tx, request).await
        else {
            return;
        };
        spawn_stream_report_retries(
            Arc::downgrade(&self.backend),
            self.stream_report_tx.clone(),
            request,
            wait,
        );
    }

    /// A save failed: the latest one toasts, shows the account's confirmed
    /// choice again and reads it again.
    async fn stream_report_save_failed(
        &self,
        method: &str,
        request: u64,
        error: &RpcError,
        context: UserErrorContext,
        toast_id: &str,
    ) {
        self.config
            .logger
            .warn(format!("Studio: {method} did not save ({error})."));
        let mut latest = false;
        self.edit_stream_report(|store| {
            latest = store.section.save_failed(request);
            latest
        });
        if !latest {
            return;
        }
        if let Some(command) = toast_user_error(Failure::Rpc(error), context, toast_id) {
            // Only the stream report's switches (a press) save (W189).
            self.post_press_answers(vec![command]);
        }
        self.read_stream_report().await;
    }

    /// `account.changed` for Destinations' account-bound sections: the
    /// watchdog's phones and the stream report's choices are read afresh.
    /// Never consumes the event.
    pub(super) async fn handle_account_event(&self, event: &str) {
        if event != crate::accounts::methods::CHANGED_EVENT {
            return;
        }
        self.watchdog_account_changed();
        self.stream_report_account_changed().await;
    }

    /// `account.changed`: another account's choices are not this one's.
    async fn stream_report_account_changed(&self) {
        let request = {
            let mut request = 0;
            self.edit_stream_report(|store| {
                request = store.section.account_changed();
                true
            });
            request
        };
        self.fetch_stream_report(request).await;
    }

    /// `streamReport.email.set`.
    pub async fn set_stream_report_email(&self, enabled: bool) {
        let request = {
            let mut request = 0;
            self.edit_stream_report(|store| {
                request = store.section.email_flipped(enabled);
                true
            });
            request
        };
        match self
            .backend
            .livestream_request(EMAIL_SET, json!({ "enabled": enabled }))
            .await
            .and_then(|value| super::backend::read_json::<State>(EMAIL_SET, value))
        {
            Ok(state) => {
                self.edit_stream_report(|store| {
                    store.section.answered(request, state);
                    true
                });
            }
            Err(error) => {
                self.stream_report_save_failed(
                    EMAIL_SET,
                    request,
                    &error,
                    SAVE_EMAIL,
                    EMAIL_TOAST_ID,
                )
                .await;
            }
        }
    }

    /// `streamReport.history.set`.
    pub async fn set_stream_report_history(&self, enabled: bool) {
        let request = {
            let mut request = 0;
            self.edit_stream_report(|store| {
                request = store.section.history_flipped(enabled);
                true
            });
            request
        };
        match self
            .backend
            .livestream_request(HISTORY_SET, json!({ "enabled": enabled }))
            .await
            .and_then(|value| super::backend::read_json::<State>(HISTORY_SET, value))
        {
            Ok(state) => {
                self.edit_stream_report(|store| {
                    store.section.answered(request, state);
                    true
                });
            }
            Err(error) => {
                self.stream_report_save_failed(
                    HISTORY_SET,
                    request,
                    &error,
                    SAVE_HISTORY,
                    HISTORY_TOAST_ID,
                )
                .await;
            }
        }
    }

    /// `streamReport.email.sendLast`.
    pub async fn send_last_stream_report(&self) {
        let generation = {
            let mut generation = 0;
            self.edit_stream_report(|store| {
                generation = store.section.send_started();
                true
            });
            generation
        };
        match self
            .backend
            .livestream_request(EMAIL_SEND_LAST, Value::Null)
            .await
        {
            Ok(result) => {
                let mut changed_elsewhere = false;
                self.edit_stream_report(|store| {
                    changed_elsewhere = store.section.send_answered(generation, &result);
                    true
                });
                // "Turned off" means the account's choice changed somewhere else.
                if changed_elsewhere {
                    self.read_stream_report().await;
                }
            }
            Err(_) => {
                self.edit_stream_report(|store| {
                    store.section.send_failed(generation);
                    true
                });
            }
        }
    }
}

/// A failed read's retries, on their own timer (2 s, 5 s, 15 s), until a
/// newer read or save cancels them. They hold the backend only while a read
/// runs (issue #2719): a strong hold across the sleeps kept the backend client
/// alive for up to ~22 s after its Studio was gone, and sent one more request
/// through it. Once the Studio's backend is gone, the next wake ends the task.
fn spawn_stream_report_retries<B: StudioBackend>(
    backend: Weak<B>,
    tx: watch::Sender<StreamReportStore>,
    request: u64,
    wait: u64,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let (mut request, mut wait) = (request, wait);
        loop {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            let mut next = None;
            tx.send_if_modified(|store| {
                next = store.section.retry_due(request);
                false
            });
            let Some(retry) = next else { return };
            let Some(backend) = backend.upgrade() else {
                return;
            };
            match read_stream_report_once(backend.as_ref(), &tx, retry).await {
                AfterReadFailure::RetryAfter(after) => (request, wait) = (retry, after),
                AfterReadFailure::Nothing => return,
            }
        }
    })
}

/// `streamReport.email.get` once, landed on the section under `request`:
/// what the driver does next.
async fn read_stream_report_once<B: StudioBackend>(
    backend: &B,
    tx: &watch::Sender<StreamReportStore>,
    request: u64,
) -> AfterReadFailure {
    match backend
        .livestream_request(EMAIL_GET, Value::Null)
        .await
        .and_then(|value| super::backend::read_json::<State>(EMAIL_GET, value))
    {
        Ok(state) => {
            tx.send_if_modified(|store| {
                store.section.answered(request, state);
                true
            });
            AfterReadFailure::Nothing
        }
        Err(_) => {
            let mut after = AfterReadFailure::Nothing;
            tx.send_if_modified(|store| {
                after = store.section.read_failed(request);
                true
            });
            after
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use crate::studio::test_support::Silent;

    fn store_waiting_for_a_retry() -> (watch::Sender<StreamReportStore>, u64) {
        let mut store = StreamReportStore {
            section: Default::default(),
        };
        let request = store.section.read_started();
        (watch::channel(store).0, request)
    }

    #[tokio::test(start_paused = true)]
    async fn a_retry_never_outlives_its_studio_backend() {
        // The Studio (and with it the backend) is gone before the retry is
        // due; paused time runs ahead to the retry's wake on its own.
        let backend = Arc::new(Silent);
        let (tx, request) = store_waiting_for_a_retry();
        let task = spawn_stream_report_retries(Arc::downgrade(&backend), tx, request, 2_000);
        drop(backend);
        tokio::time::timeout(Duration::from_secs(60), task)
            .await
            .expect("the retry task ended once its backend was gone")
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn with_the_studio_alive_a_failed_read_retries_and_lands_the_report() {
        // A normal Stop: the Studio (and its backend) stays. The first read
        // fails, the retry after 2 s answers, the report lands and the task
        // ends on its own.
        use std::sync::atomic::{AtomicUsize, Ordering};
        let backend = Arc::new(crate::studio::test_support::ScriptedLivestream {
            fails_left: AtomicUsize::new(1),
            answer: json!({ "signedIn": true, "email": "host@example.com", "enabled": true }),
            calls: AtomicUsize::new(0),
        });
        let (tx, request) = store_waiting_for_a_retry();
        let mut reports = tx.subscribe();
        // The first read fails and asks for a retry, as `fetch_stream_report` sees.
        let AfterReadFailure::RetryAfter(wait) =
            read_stream_report_once(backend.as_ref(), &tx, request).await
        else {
            panic!("a failed first read asks for a retry");
        };
        reports.mark_unchanged();
        let task = spawn_stream_report_retries(Arc::downgrade(&backend), tx.clone(), request, wait);
        tokio::time::timeout(Duration::from_secs(60), task)
            .await
            .expect("the retry ended on its own once the report landed")
            .unwrap();
        assert_eq!(
            backend.calls.load(Ordering::SeqCst),
            2,
            "the failed read, then one retry"
        );
        assert!(
            reports.has_changed().unwrap(),
            "the report landed on the section"
        );
        let state = reports.borrow_and_update().section.state.clone();
        assert_eq!(
            state.and_then(|state| state.email).as_deref(),
            Some("host@example.com")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_sleeping_retry_holds_no_strong_reference() {
        let backend = Arc::new(Silent);
        let (tx, request) = store_waiting_for_a_retry();
        let task = spawn_stream_report_retries(Arc::downgrade(&backend), tx, request, 15_000);
        tokio::task::yield_now().await;
        // Only this test holds it while the retry sleeps.
        assert_eq!(Arc::strong_count(&backend), 1);
        assert!(
            Arc::try_unwrap(backend).is_ok(),
            "a sleeping retry kept the client alive"
        );
        task.abort();
    }
}
