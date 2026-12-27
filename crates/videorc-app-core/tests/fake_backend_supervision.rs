//! Plan 260 S1.6s: supervision against fake backends (shell scripts), so the
//! handshake, a quit during startup, restarts and stragglers run in the
//! normal `cargo test` with no backend binary.
//!
//! `backend.sh` speaks the backend's two stdout lines (`OWNERSHIP` with this
//! generation's token, then `READY`); `wrapper.sh` runs it as a child the way
//! `cargo run` does (it forwards no signal, so the real backend outlives a
//! killed wrapper). The shutdown handshake is answered by a listener in the
//! test. Unix only: the scripts need `/bin/sh`.

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use videorc_app_core::crash_log::read_crash_log;
use videorc_app_core::ledger::OwnedProcessLedger;
use videorc_app_core::process::BackendProcess;
use videorc_app_core::{
    AppPaths, BackendLaunch, BackendState, Logger, Supervisor, SupervisorConfig, process_is_alive,
};

const BACKEND: &str = r#"#!/bin/sh
# A fake videorc-backend. $1 picks the behaviour.
printf 'OWNERSHIP {"token":"%s","pid":%s,"parentPid":%s}\n' "$VIDEORC_BACKEND_OWNERSHIP_TOKEN" "$$" "$PPID"
case "$1" in
  hang) while :; do sleep 0.1; done ;;
  malformed) printf 'READY {not json}\n'; while :; do sleep 0.1; done ;;
  # B10: a slow start that reports a step every 0.4 s, READY after ~2.4 s.
  slow-progress)
    for step in one two three four five six; do
      sleep 0.4
      printf 'BOOT {"step":"%s","ms":400}\n' "$step"
    done
    ;;
  # B10: reports one step, then hangs.
  step-then-hang)
    printf 'BOOT {"step":"database","ms":5}\n'
    while :; do sleep 0.1; done
    ;;
  # B10: keeps reporting new steps and never says READY.
  progress-forever)
    n=0
    while :; do sleep 0.2; n=$((n + 1)); printf 'BOOT {"step":"step %s","ms":200}\n' "$n"; done
    ;;
  # B10 review: stuck printing the same step again and again.
  repeat-step)
    while :; do sleep 0.2; printf 'BOOT {"step":"database","ms":200}\n'; done
    ;;
esac
# The pid its token-free proofs answer for (S4.M1 follow-up).
echo "$$" > "$FAKE_STATE/backend.pid"
printf 'READY {"host":"127.0.0.1","port":%s,"token":"11111111-2222-3333-4444-555555555555","adminToken":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","pid":%s,"parentPid":%s}\n' "$FAKE_PORT" "$$" "$PPID"
case "$1" in
  crash-once)
    if [ ! -e "$FAKE_STATE/crashed" ]; then
      : > "$FAKE_STATE/crashed"
      # The test says when: a fixed time is over before a busy machine has
      # recorded this generation and called it ready.
      while [ ! -e "$FAKE_STATE/crash-now" ]; do sleep 0.05; done
      exit 3
    fi
    ;;
  # The real backend's order: the preparation is answered first, then the
  # teardown (a stream report sent, plan 237 D6), then the exit.
  exits-after-prepare)
    while [ ! -e "$FAKE_STATE/prepared" ]; do sleep 0.05; done
    sleep 1
    : > "$FAKE_STATE/torn-down"
    exit 0
    ;;
esac
while :; do sleep 0.1; done
"#;

/// The fake backend's answer to `GET /supervisor/prove`: the real HMAC, keyed
/// by the token the script printed, for the pid it wrote and no start time
/// (the fake's `READY` names none).
fn prove_body(request: &str, pid_file: &std::path::Path) -> String {
    use videorc_protocol::backend_proof::{self, ProofKey};
    let field = |name: &str| -> String {
        request
            .split(&format!("{name}="))
            .nth(1)
            .map(|rest| {
                rest.chars()
                    .take_while(char::is_ascii_alphanumeric)
                    .collect()
            })
            .unwrap_or_default()
    };
    let key = ProofKey::parse(&field("key")).unwrap_or(ProofKey::Renderer);
    let token = match key {
        ProofKey::Renderer => "11111111-2222-3333-4444-555555555555",
        ProofKey::Admin => "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
    };
    let pid: u32 = std::fs::read_to_string(pid_file)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0);
    let proof = backend_proof::prove_answer(token, key, &field("challenge"), pid, None);
    format!(r#"{{"pid":{pid},"start":null,"proof":"{proof}"}}"#)
}

/// `cargo run`: the backend is its child; nothing is forwarded.
const WRAPPER: &str = r#"#!/bin/sh
/bin/sh "$FAKE_DIR/backend.sh" "$@"
exit $?
"#;

/// A wrapper that dies on its own while its backend keeps running, once, when
/// the test says so.
const WRAPPER_DIES: &str = r#"#!/bin/sh
/bin/sh "$FAKE_DIR/backend.sh" "$@" &
while [ ! -e "$FAKE_STATE/wrapper-exits" ]; do sleep 0.05; done
rm "$FAKE_STATE/wrapper-exits"
exit 4
"#;

struct Fake {
    dir: tempfile::TempDir,
    profile: tempfile::TempDir,
    port: u16,
    prepares: Arc<AtomicUsize>,
}

impl Fake {
    async fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("videorc-fake-backend-")
            .tempdir()
            .unwrap();
        for (name, text) in [
            ("backend.sh", BACKEND),
            ("wrapper.sh", WRAPPER),
            ("wrapper-dies.sh", WRAPPER_DIES),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let profile = tempfile::Builder::new()
            .prefix("videorc-fake-profile-")
            .tempdir()
            .unwrap();
        // Answers `POST /process/shutdown/prepare` as the backend does, and
        // `GET /supervisor/prove` (the token-free proof a client asks for
        // before it sends a token) for the pid the fake script wrote.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let prepares = Arc::new(AtomicUsize::new(0));
        let counted = prepares.clone();
        let pid_file = dir.path().join("backend.pid");
        let prepared_file = dir.path().join("prepared");
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let counted = counted.clone();
                let pid_file = pid_file.clone();
                let prepared_file = prepared_file.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0_u8; 1024];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => request.extend_from_slice(&buffer[..read]),
                        }
                    }
                    let request = String::from_utf8_lossy(&request).to_string();
                    if request.starts_with("POST /process/shutdown/prepare?") {
                        counted.fetch_add(1, Ordering::SeqCst);
                        let _ = std::fs::write(&prepared_file, b"");
                    }
                    let body = if request.starts_with("GET /supervisor/prove?") {
                        prove_body(&request, &pid_file)
                    } else {
                        r#"{"prepared":true}"#.to_string()
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        Self {
            dir,
            profile,
            port,
            prepares,
        }
    }

    fn paths(&self) -> AppPaths {
        AppPaths::profile(self.profile.path())
    }

    /// `script` is `backend.sh` (a direct binary: the spawned child is the
    /// backend) or one of the wrappers.
    fn launch(&self, script: &str, mode: &str, ready_timeout: Duration) -> BackendLaunch {
        let mut launch = BackendLaunch::binary(
            PathBuf::from("/bin/sh"),
            self.dir.path(),
            self.paths().user_data_dir.clone(),
        );
        launch.args = vec![
            self.dir.path().join(script).display().to_string(),
            mode.to_string(),
        ];
        launch.ready_timeout = ready_timeout;
        launch.extra_env = vec![
            (
                "FAKE_DIR".to_string(),
                self.dir.path().display().to_string(),
            ),
            ("FAKE_PORT".to_string(), self.port.to_string()),
            (
                "FAKE_STATE".to_string(),
                self.dir.path().display().to_string(),
            ),
        ];
        launch
    }

    fn config(&self, launch: BackendLaunch) -> SupervisorConfig {
        SupervisorConfig {
            launch,
            paths: self.paths(),
            workspace_root: self.dir.path().to_path_buf(),
            logger: Logger::new(None, true),
            stop_grace: Duration::from_secs(5),
        }
    }

    fn ledger(&self) -> OwnedProcessLedger {
        OwnedProcessLedger::new(self.paths().owned_process_ledger(self.dir.path()))
    }

    fn ledger_pids(&self) -> Vec<u32> {
        self.ledger()
            .records()
            .unwrap_or_default()
            .iter()
            .map(|record| record.pid)
            .collect()
    }
}

/// Whether every one of them ended. The backend behind a wrapper is not the
/// test's child: killed, it still answers `process_is_alive` until init has
/// reaped it, which can take a moment on a busy machine. One that really
/// survived is still there at the end of the wait.
fn all_gone(pids: &[u32]) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if pids.iter().all(|pid| !process_is_alive(*pid)) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Waits until `check` holds, or fails the test after `timeout`.
async fn eventually(timeout: Duration, what: &str, mut check: impl FnMut() -> bool) {
    let until = Instant::now() + timeout;
    while !check() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_for_state(
    supervisor: &Supervisor,
    timeout: Duration,
    what: &str,
    matches: impl Fn(&BackendState) -> bool,
) -> BackendState {
    let mut state = supervisor.state();
    let until = tokio::time::Instant::now() + timeout;
    loop {
        {
            let current = state.borrow_and_update();
            if matches(&current) {
                return current.clone();
            }
        }
        match tokio::time::timeout_at(until, state.changed()).await {
            Ok(Ok(())) => {}
            _ => panic!(
                "timed out waiting for {what}; now {:?}",
                supervisor.current()
            ),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_handshake_behind_a_wrapper_then_stop_leaves_nothing_running() {
    let fake = Fake::new().await;
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "wrapper.sh",
        "normal",
        Duration::from_secs(20),
    )));
    let bootstrap = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .unwrap();
    assert_eq!(bootstrap.port, fake.port);
    let owned = fake.ledger_pids();
    assert_eq!(owned.len(), 2, "the wrapper and the backend: {owned:?}");
    assert!(owned.contains(&bootstrap.pid));
    assert!(
        fake.ledger()
            .records()
            .unwrap()
            .iter()
            .all(|record| record.identity.is_some())
    );

    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
    let report = outcome.report.expect("a backend was running");
    assert_eq!(fake.prepares.load(Ordering::SeqCst), 1);
    assert!(report.preparation.is_some(), "{report:?}");
    assert!(all_gone(&owned), "owned {owned:?} must all be gone");
    assert!(fake.ledger_pids().is_empty(), "the ledger is cleared");
}

/// Windows' stop, whose only signal is a hard kill: a backend that answered
/// the preparation finishes its teardown and exits on its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prepared_backend_finishes_its_teardown_where_a_signal_is_a_hard_kill() {
    let fake = Fake::new().await;
    let launch = fake.launch("backend.sh", "exits-after-prepare", Duration::from_secs(20));
    let backend = BackendProcess::spawn(launch).await.unwrap();
    let owned: Vec<u32> = backend.owned_pids().collect();
    let report = backend
        .stop_signalling(Duration::from_secs(10), false)
        .await
        .unwrap();
    assert!(report.preparation.is_some(), "{report:?}");
    assert!(
        fake.dir.path().join("torn-down").exists(),
        "killed before its teardown: {report:?}"
    );
    assert!(!report.forced, "{report:?}");
    assert_eq!(report.exit_status.and_then(|status| status.code()), Some(0));
    assert!(all_gone(&owned), "{owned:?}");
}

/// The same stop on a backend that never goes: the kill still comes, after
/// the grace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prepared_backend_that_never_exits_is_killed_after_the_grace() {
    let fake = Fake::new().await;
    let launch = fake.launch("backend.sh", "normal", Duration::from_secs(20));
    let backend = BackendProcess::spawn(launch).await.unwrap();
    let owned: Vec<u32> = backend.owned_pids().collect();
    let started = Instant::now();
    let report = backend
        .stop_signalling(Duration::from_secs(1), false)
        .await
        .unwrap();
    assert!(report.forced, "{report:?}");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(report.stray_pids.is_empty(), "{report:?}");
    assert!(all_gone(&owned), "{owned:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quitting_during_startup_stops_at_once_and_the_pids_were_recorded_before_ready() {
    let fake = Fake::new().await;
    // A backend that prints OWNERSHIP and then hangs, with a long timeout.
    let supervisor =
        Supervisor::start(fake.config(fake.launch("wrapper.sh", "hang", Duration::from_secs(90))));
    // Both PIDs are in the ledger while the backend is still starting: the
    // wrapper at spawn, the backend on OWNERSHIP.
    eventually(Duration::from_secs(10), "two ledger records", || {
        fake.ledger_pids().len() == 2
    })
    .await;
    assert!(
        matches!(supervisor.current(), BackendState::Starting { .. }),
        "{:?}",
        supervisor.current()
    );
    let owned = fake.ledger_pids();
    assert!(owned.iter().all(|pid| process_is_alive(*pid)));

    let started = Instant::now();
    let outcome = supervisor.stop().await;
    let took = started.elapsed();
    assert!(
        took < Duration::from_secs(8),
        "a quit during startup took {took:?}"
    );
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
    assert!(all_gone(&owned), "owned {owned:?} must all be gone");
    assert!(fake.ledger_pids().is_empty(), "the ledger is cleared");
    assert_eq!(
        fake.prepares.load(Ordering::SeqCst),
        0,
        "no READY, no handshake"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_malformed_ready_behind_a_wrapper_kills_the_real_backend_too() {
    let fake = Fake::new().await;
    let launch = fake.launch("wrapper.sh", "malformed", Duration::from_secs(20));
    let Err(error) = BackendProcess::spawn(launch).await else {
        panic!("a malformed READY must fail the startup");
    };
    assert!(
        error.to_string().contains("READY line is not JSON"),
        "{error}"
    );
    assert!(!error.cancelled);
    assert_eq!(
        error.reaped_pids.len(),
        2,
        "the wrapper and the backend behind it: {error:?}"
    );
    assert!(error.stray_pids.is_empty(), "{error:?}");
    assert!(all_gone(&error.reaped_pids));
}

/// B10: a stall limit far below the slow start's ~2.4 s, so only the
/// progress keeps it alive.
const STALL: Duration = Duration::from_millis(1_000);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_start_that_keeps_progressing_is_not_killed() {
    let fake = Fake::new().await;
    let mut launch = fake.launch("wrapper.sh", "slow-progress", STALL);
    launch.ready_ceiling = Duration::from_secs(20);
    let started = Instant::now();
    let supervisor = Supervisor::start(fake.config(launch));
    let bootstrap = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .expect("a progressing start reaches READY");
    assert!(
        started.elapsed() > STALL * 2,
        "the start outlived the stall limit: {:?}",
        started.elapsed()
    );
    // Generation 1, never restarted, and nothing recorded as a crash.
    assert!(
        matches!(
            supervisor.current(),
            BackendState::Ready { generation: 1, .. }
        ),
        "{:?}",
        supervisor.current()
    );
    assert!(read_crash_log(&fake.paths().backend_crash_log_file()).is_empty());
    assert!(process_is_alive(bootstrap.pid));

    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_stops_progressing_is_ended_at_the_stall_limit() {
    let fake = Fake::new().await;
    let mut launch = fake.launch("wrapper.sh", "step-then-hang", STALL);
    launch.ready_ceiling = Duration::from_secs(20);
    let started = Instant::now();
    let Err(error) = BackendProcess::spawn(launch).await else {
        panic!("a hung start must fail");
    };
    let took = started.elapsed();
    assert!(
        took >= STALL && took < Duration::from_secs(8),
        "ended after {took:?}"
    );
    let text = error.to_string();
    assert!(
        text.contains("no startup progress for 1 s (last step: database"),
        "{text}"
    );
    assert!(!error.cancelled);
    assert_eq!(error.reaped_pids.len(), 2, "{error:?}");
    assert!(error.stray_pids.is_empty(), "{error:?}");
    assert!(all_gone(&error.reaped_pids));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hung_start_is_restarted_by_the_supervisor() {
    let fake = Fake::new().await;
    let supervisor =
        Supervisor::start(fake.config(fake.launch("wrapper.sh", "step-then-hang", STALL)));
    let restarting = wait_for_state(&supervisor, Duration::from_secs(15), "the restart", |s| {
        matches!(s, BackendState::Restarting { .. })
    })
    .await;
    let BackendState::Restarting {
        generation,
        attempt,
        ..
    } = restarting
    else {
        unreachable!()
    };
    assert_eq!((generation, attempt), (1, 1));
    let crashes = read_crash_log(&fake.paths().backend_crash_log_file());
    assert_eq!(crashes.len(), 1, "{crashes:?}");
    assert!(
        crashes[0]
            .stderr_tail
            .join("\n")
            .contains("no startup progress"),
        "{:?}",
        crashes[0].stderr_tail
    );
    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_progresses_forever_is_ended_at_the_ceiling() {
    let fake = Fake::new().await;
    let mut launch = fake.launch("wrapper.sh", "progress-forever", STALL);
    let ceiling = Duration::from_secs(3);
    launch.ready_ceiling = ceiling;
    let started = Instant::now();
    let Err(error) = BackendProcess::spawn(launch).await else {
        panic!("a start past the ceiling must fail");
    };
    let took = started.elapsed();
    assert!(
        took >= ceiling && took < Duration::from_secs(10),
        "ended after {took:?}"
    );
    let text = error.to_string();
    assert!(
        text.contains(
            "within the 3 s startup ceiling, though it was still making progress (last step: step "
        ),
        "{text}"
    );
    assert_eq!(error.reaped_pids.len(), 2, "{error:?}");
    assert!(error.stray_pids.is_empty(), "{error:?}");
    assert!(all_gone(&error.reaped_pids));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_repeating_one_step_is_ended_at_the_stall_limit() {
    // B10 review: the same step again is no progress, so a start stuck
    // printing it dies at the stall limit, long before the ceiling.
    let fake = Fake::new().await;
    let mut launch = fake.launch("wrapper.sh", "repeat-step", STALL);
    launch.ready_ceiling = Duration::from_secs(20);
    let started = Instant::now();
    let Err(error) = BackendProcess::spawn(launch).await else {
        panic!("a start repeating one step must fail");
    };
    let took = started.elapsed();
    assert!(
        took >= STALL && took < Duration::from_secs(8),
        "ended after {took:?}"
    );
    let text = error.to_string();
    assert!(
        text.contains("no startup progress for 1 s (last step: database"),
        "{text}"
    );
    assert!(error.stray_pids.is_empty(), "{error:?}");
    assert!(all_gone(&error.reaped_pids));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_failed_starts_exhaust_the_restart_budget() {
    // B10 review: a backend that never says READY is restarted down the
    // ladder and then given up on, never restarted forever. (The 60 s
    // stable uptime that used to reset it is proved against a fake clock in
    // `restart.rs`; here the supervisor wires READY into the policy.)
    let fake = Fake::new().await;
    let supervisor =
        Supervisor::start(fake.config(fake.launch("wrapper.sh", "step-then-hang", STALL)));
    // Six starts of about 1 s each and 15.5 s of backoff.
    let failed = wait_for_state(&supervisor, Duration::from_secs(60), "the give-up", |s| {
        matches!(s, BackendState::Failed { .. })
    })
    .await;
    let BackendState::Failed { generation, reason } = failed else {
        unreachable!()
    };
    assert_eq!(generation, 6);
    assert_eq!(reason, videorc_app_core::supervisor::GAVE_UP_REASON);
    let crashes = read_crash_log(&fake.paths().backend_crash_log_file());
    // The log keeps the newest five (`CRASH_LOG_LIMIT`); the newest is the
    // sixth failed start, the one that spent the budget.
    assert_eq!(crashes.len(), 5, "{crashes:?}");
    assert_eq!(crashes[0].generation, 6, "{crashes:?}");
    assert_eq!(crashes[0].attempt, Some(6), "{crashes:?}");
    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
    let left = fake.ledger_pids();
    assert!(all_gone(&left), "{left:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_restarts_and_clears_the_dead_generation_from_the_ledger() {
    let fake = Fake::new().await;
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "wrapper.sh",
        "crash-once",
        Duration::from_secs(20),
    )));
    let first = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .unwrap();
    let first_pids = fake.ledger_pids();
    assert!(first_pids.contains(&first.pid), "{first_pids:?}");
    std::fs::write(fake.dir.path().join("crash-now"), b"").unwrap();
    let restarting = wait_for_state(&supervisor, Duration::from_secs(10), "the restart", |s| {
        matches!(s, BackendState::Restarting { .. })
    })
    .await;
    let BackendState::Restarting { attempt, exit, .. } = restarting else {
        unreachable!()
    };
    assert_eq!(attempt, 1);
    assert_eq!(exit.code, Some(3));
    let second = wait_for_state(&supervisor, Duration::from_secs(20), "generation 2", |s| {
        matches!(s, BackendState::Ready { generation: 2, .. })
    })
    .await;
    let second = second.bootstrap().unwrap().clone();
    assert_ne!(second.pid, first.pid);
    assert!(all_gone(&first_pids));
    let now = fake.ledger_pids();
    assert!(
        first_pids.iter().all(|pid| !now.contains(pid)),
        "generation 1's pids {first_pids:?} are cleared, ledger now {now:?}"
    );
    assert!(now.contains(&second.pid));
    let crashes = read_crash_log(&fake.paths().backend_crash_log_file());
    assert_eq!(crashes.len(), 1, "{crashes:?}");
    assert_eq!(crashes[0].code, Some(3));

    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
    assert!(all_gone(&now));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backend_that_outlives_its_wrapper_is_killed_exactly() {
    let fake = Fake::new().await;
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "wrapper-dies.sh",
        "normal",
        Duration::from_secs(20),
    )));
    let bootstrap = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .unwrap();
    let owned = fake.ledger_pids();
    assert_eq!(owned.len(), 2, "{owned:?}");
    // The wrapper exits with 4; the backend behind it is still running until
    // the supervisor kills it by its recorded identity.
    std::fs::write(fake.dir.path().join("wrapper-exits"), b"").unwrap();
    let restarting = wait_for_state(&supervisor, Duration::from_secs(10), "the restart", |s| {
        matches!(s, BackendState::Restarting { .. })
    })
    .await;
    let BackendState::Restarting { exit, .. } = restarting else {
        unreachable!()
    };
    assert_eq!(exit.code, Some(4));
    assert!(
        all_gone(&[bootstrap.pid]),
        "the straggler {} is killed before the restart",
        bootstrap.pid
    );
    let now = fake.ledger_pids();
    assert!(owned.iter().all(|pid| !now.contains(pid)), "{now:?}");

    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
    let left = fake.ledger_pids();
    assert!(all_gone(&left), "{left:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permission_restart_never_reads_as_stopped() {
    let fake = Fake::new().await;
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "backend.sh",
        "normal",
        Duration::from_secs(20),
    )));
    let first = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .unwrap();
    // Every state the restart passes through.
    let mut states = supervisor.state();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = seen.clone();
    let watcher = tokio::spawn(async move {
        while states.changed().await.is_ok() {
            let state = states.borrow_and_update().clone();
            let ready = state.is_ready();
            record.lock().unwrap().push(state);
            if ready {
                return;
            }
        }
    });
    let restarter = supervisor.restarter();
    let restart = tokio::spawn(async move { restarter.restart("camera granted").await });
    wait_for_state(&supervisor, Duration::from_secs(10), "Stopping", |s| {
        matches!(s, BackendState::Stopping { .. })
    })
    .await;
    // `wait_ready` asked mid-restart waits for the new generation.
    let second = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .expect("wait_ready must not fail during a permission restart");
    assert_ne!(second.pid, first.pid);
    assert_eq!(restart.await.unwrap(), Ok(()));
    tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .unwrap()
        .unwrap();
    let seen = seen.lock().unwrap().clone();
    assert!(
        !seen
            .iter()
            .any(|state| matches!(state, BackendState::Stopped { .. })),
        "{seen:?}"
    );
    assert!(!process_is_alive(first.pid));
    assert_eq!(fake.prepares.load(Ordering::SeqCst), 1);

    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
    assert!(!process_is_alive(second.pid));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_corrupt_ledger_is_moved_aside_and_recording_works() {
    let fake = Fake::new().await;
    let ledger_path = fake.paths().owned_process_ledger(fake.dir.path());
    std::fs::create_dir_all(ledger_path.parent().unwrap()).unwrap();
    std::fs::write(&ledger_path, "[{\"pid\": 12, \"lab").unwrap();
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "backend.sh",
        "normal",
        Duration::from_secs(20),
    )));
    let bootstrap = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .unwrap();
    assert_eq!(fake.ledger_pids(), vec![bootstrap.pid]);
    let aside = std::fs::read_dir(ledger_path.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"));
    assert!(aside, "the unreadable ledger is kept as evidence");

    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
    assert!(fake.ledger_pids().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spawn_the_ledger_cannot_record_ends_its_generation() {
    let fake = Fake::new().await;
    // A directory where the ledger file goes: every read and write fails.
    let ledger_path = fake.paths().owned_process_ledger(fake.dir.path());
    std::fs::create_dir_all(&ledger_path).unwrap();
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "backend.sh",
        "normal",
        Duration::from_secs(20),
    )));
    wait_for_state(&supervisor, Duration::from_secs(10), "the restart", |s| {
        matches!(s, BackendState::Restarting { .. })
    })
    .await;
    let crashes = read_crash_log(&fake.paths().backend_crash_log_file());
    let tail = crashes
        .first()
        .map(|record| record.stderr_tail.join("\n"))
        .unwrap_or_default();
    let marker = "could not record the spawned backend process ";
    let pid: u32 = tail
        .split(marker)
        .nth(1)
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|digits| digits.parse().ok())
        .unwrap_or_else(|| panic!("the crash record names the unrecorded pid: {tail}"));
    assert!(
        !process_is_alive(pid),
        "an unrecorded backend {pid} must not keep running"
    );
    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
}

/// Every state the supervisor publishes from now on.
fn record_states(supervisor: &Supervisor) -> Arc<std::sync::Mutex<Vec<BackendState>>> {
    let mut states = supervisor.state();
    // The state now is not news.
    states.borrow_and_update();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = seen.clone();
    tokio::spawn(async move {
        while states.changed().await.is_ok() {
            let state = states.borrow_and_update().clone();
            record.lock().unwrap().push(state);
        }
    });
    seen
}

/// Ends the backend the way Windows does at sign-out: from outside, at once.
fn end_from_outside(pid: u32) {
    // SAFETY: a pid this test's supervisor started and still owns.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
}

fn restarted(seen: &[BackendState]) -> bool {
    seen.iter().any(|state| {
        matches!(
            state,
            BackendState::Starting { .. } | BackendState::Ready { .. }
        )
    })
}

/// B8: Windows asks, the backend is ended while its screen is up, and the
/// person presses Cancel: nothing restarts while Windows asks (well past
/// the ladder's first delay), then one fresh start, never counted as an
/// attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_out_holds_restarts_and_cancel_starts_one_fresh() {
    use videorc_app_core::session_end::SessionEndSignal;
    let fake = Fake::new().await;
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "backend.sh",
        "normal",
        Duration::from_secs(20),
    )));
    let first = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .unwrap();
    let session_end = supervisor.session_end();
    session_end.signal(SessionEndSignal::Query);
    let seen = record_states(&supervisor);
    end_from_outside(first.pid);
    wait_for_state(&supervisor, Duration::from_secs(10), "the hold", |s| {
        matches!(s, BackendState::SessionEnding { generation: 1 })
    })
    .await;
    // A permission restart asked for meanwhile is refused, not queued.
    assert!(
        supervisor
            .restarter()
            .restart("camera granted")
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    {
        let seen = seen.lock().unwrap();
        assert!(
            !restarted(&seen),
            "nothing restarts while Windows asks: {seen:?}"
        );
        assert!(
            !seen
                .iter()
                .any(|state| matches!(state, BackendState::Restarting { .. })),
            "no ladder attempt is spent: {seen:?}"
        );
    }
    session_end.signal(SessionEndSignal::End { ending: false });
    let second = wait_for_state(
        &supervisor,
        Duration::from_secs(20),
        "the fresh start",
        |s| matches!(s, BackendState::Ready { generation: 2, .. }),
    )
    .await;
    assert_ne!(second.bootstrap().unwrap().pid, first.pid);
    assert!(
        seen.lock().unwrap().iter().any(|state| matches!(
            state,
            BackendState::Starting {
                generation: 2,
                attempt: None
            }
        )),
        "a fresh start, not an attempt: {:?}",
        seen.lock().unwrap()
    );
    // No leak: the next crash goes up the ladder as before.
    end_from_outside(second.bootstrap().unwrap().pid);
    let restarting = wait_for_state(&supervisor, Duration::from_secs(10), "the ladder", |s| {
        matches!(s, BackendState::Restarting { .. })
    })
    .await;
    let BackendState::Restarting { attempt, .. } = restarting else {
        unreachable!()
    };
    assert_eq!(attempt, 1, "the budget was reset by the cancel");
    wait_for_state(&supervisor, Duration::from_secs(20), "generation 3", |s| {
        matches!(s, BackendState::Ready { generation: 3, .. })
    })
    .await;
    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
}

/// B8, in Windows' real order: the backend is ended about 100 ms before
/// the main window is asked, so the query lands while the first restart
/// waits out its delay. That restart never runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_query_after_the_backend_went_holds_the_pending_restart() {
    use videorc_app_core::session_end::SessionEndSignal;
    let fake = Fake::new().await;
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "backend.sh",
        "normal",
        Duration::from_secs(20),
    )));
    let first = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .unwrap();
    let seen = record_states(&supervisor);
    end_from_outside(first.pid);
    wait_for_state(
        &supervisor,
        Duration::from_secs(10),
        "the restart delay",
        |s| matches!(s, BackendState::Restarting { attempt: 1, .. }),
    )
    .await;
    let session_end = supervisor.session_end();
    session_end.signal(SessionEndSignal::Query);
    wait_for_state(&supervisor, Duration::from_secs(10), "the hold", |s| {
        matches!(s, BackendState::SessionEnding { .. })
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert!(
        !restarted(&seen.lock().unwrap()),
        "the pending restart never ran: {:?}",
        seen.lock().unwrap()
    );
    session_end.signal(SessionEndSignal::End { ending: false });
    wait_for_state(
        &supervisor,
        Duration::from_secs(20),
        "the fresh start",
        |s| matches!(s, BackendState::Ready { generation: 2, .. }),
    )
    .await;
    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
}

/// B8: the session ends (WM_ENDSESSION(TRUE)): nothing restarts, and the
/// app's quit still stops cleanly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_ends_restarts_nothing() {
    use videorc_app_core::session_end::SessionEndSignal;
    let fake = Fake::new().await;
    let supervisor = Supervisor::start(fake.config(fake.launch(
        "backend.sh",
        "normal",
        Duration::from_secs(20),
    )));
    let first = supervisor
        .wait_ready(Duration::from_secs(20))
        .await
        .unwrap();
    let session_end = supervisor.session_end();
    session_end.signal(SessionEndSignal::Query);
    let seen = record_states(&supervisor);
    end_from_outside(first.pid);
    wait_for_state(&supervisor, Duration::from_secs(10), "the hold", |s| {
        matches!(s, BackendState::SessionEnding { .. })
    })
    .await;
    session_end.signal(SessionEndSignal::End { ending: true });
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert!(
        !restarted(&seen.lock().unwrap()),
        "{:?}",
        seen.lock().unwrap()
    );
    let outcome = supervisor.stop().await;
    assert!(outcome.stray_pids.is_empty(), "{outcome:?}");
    assert!(fake.ledger_pids().iter().all(|pid| !process_is_alive(*pid)));
}
