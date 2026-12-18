//! `Videorc` supervises the backend the way Electron main does
//! (`index.ts`: `startBackend`, `finalizeBackendRuntimeExit`,
//! `scheduleBackendRestart`, `stopBackend`): one generation at a time, each
//! spawned with a fresh ownership token, recorded in the durable ledger,
//! restarted with backoff when it dies on its own, and stopped with the
//! shutdown handshake when the app quits. The state is published on a
//! `watch` channel; the UI reads it, never the processes.
//!
//! The supervisor runs as one tokio task. [`Supervisor::start`] must be
//! called inside a tokio runtime.

use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::crash_log::{
    CrashRecord, append_crash_record, classify_exit, describe_crash_record, read_crash_log,
    should_record_exit, stderr_tail_for_record,
};
use crate::ledger::OwnedProcessLedger;
use crate::log::Logger;
use crate::paths::AppPaths;
use crate::process::{
    BackendBootstrap, BackendLaunch, BackendProcess, BackendStopReport, OwnershipRecorder,
    SLOW_START_LOG_AFTER, SpawnOptions, StartupStep, StartupStepSink,
};
use crate::restart::{RestartDecision, RestartPolicy};
use crate::session_end::{AfterExit, AfterSignal, SessionEndHold, SessionEndSignal};

/// Electron: 30 s for the backend to finish its ordered shutdown after the
/// prepare handshake, then a hard kill.
pub const STOP_GRACE: Duration = Duration::from_secs(30);
/// How long a PID that outlived its generation's exit may take to disappear
/// after our kill before it is reported as a stray.
const REAP_AFTER_EXIT_DEADLINE: Duration = Duration::from_secs(10);
/// Electron's startup reap: SIGTERM, 1.5 s, SIGKILL, 1.5 s.
const STARTUP_REAP_GRACE: Duration = Duration::from_millis(1_500);

/// How a backend generation ended, for the status line and the crash record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitSummary {
    pub code: Option<i32>,
    pub signal: Option<String>,
}

impl ExitSummary {
    fn from_status(status: Option<ExitStatus>) -> Self {
        let Some(status) = status else {
            return Self {
                code: None,
                signal: None,
            };
        };
        Self {
            code: status.code(),
            signal: signal_name(status),
        }
    }

    fn describe(&self) -> String {
        match (&self.signal, self.code) {
            (Some(signal), _) => format!("signal {signal}"),
            (None, Some(code)) => format!("code {code}"),
            (None, None) => "no exit status".to_string(),
        }
    }
}

#[cfg(unix)]
fn signal_name(status: ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    let number = status.signal()?;
    let known: &[(i32, &str)] = &[
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGINT, "SIGINT"),
        (libc::SIGQUIT, "SIGQUIT"),
        (libc::SIGILL, "SIGILL"),
        (libc::SIGTRAP, "SIGTRAP"),
        (libc::SIGABRT, "SIGABRT"),
        (libc::SIGBUS, "SIGBUS"),
        (libc::SIGFPE, "SIGFPE"),
        (libc::SIGKILL, "SIGKILL"),
        (libc::SIGSEGV, "SIGSEGV"),
        (libc::SIGPIPE, "SIGPIPE"),
        (libc::SIGALRM, "SIGALRM"),
        (libc::SIGTERM, "SIGTERM"),
        (libc::SIGUSR1, "SIGUSR1"),
        (libc::SIGUSR2, "SIGUSR2"),
    ];
    Some(
        known
            .iter()
            .find(|(value, _)| *value == number)
            .map(|(_, name)| (*name).to_string())
            .unwrap_or_else(|| format!("signal {number}")),
    )
}

#[cfg(not(unix))]
fn signal_name(_status: ExitStatus) -> Option<String> {
    None
}

/// The `Failed` reason when the restart ladder gave up (Electron's
/// `backend:lifecycle` `failed`; every other `Failed` is its `lost`).
pub const GAVE_UP_REASON: &str =
    "Backend crashed repeatedly; automatic restarts stopped. Restart Videorc to recover.";

/// B8: the status line while Windows ends the session (a sign-out, a
/// shutdown or a restart).
pub const SESSION_ENDING_STATUS: &str =
    "Windows is closing apps, so Videorc's engine stopped. It starts again if you press Cancel.";

/// B8: a restart asked for while Windows ends the session is refused.
pub const RESTART_REFUSED_SESSION_ENDING: &str =
    "Windows is closing apps. Videorc's engine starts again if you press Cancel.";

/// The backend as the app sees it. `status_text` is the status bar's copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendState {
    Starting {
        generation: u32,
        /// The restart attempt this start is, or none for the first start.
        attempt: Option<u32>,
    },
    Ready {
        generation: u32,
        bootstrap: BackendBootstrap,
    },
    Restarting {
        generation: u32,
        attempt: u32,
        delay: Duration,
        exit: ExitSummary,
    },
    /// Not coming back on its own: the crash budget is spent, or a stale
    /// owned process blocks a replacement. The reason is user-facing.
    Failed {
        generation: u32,
        reason: String,
    },
    Stopping {
        generation: u32,
    },
    Stopped {
        stray_pids: Vec<u32>,
    },
    /// B8: Windows is ending the session (a sign-out, shutdown or restart)
    /// and has already ended the backend. Nothing restarts until Windows
    /// answers: Cancel starts it once, fresh ([`crate::session_end`]).
    SessionEnding {
        generation: u32,
    },
}

/// The status bar's colour cue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Busy,
    Ready,
    Failed,
    Stopped,
}

impl Tone {
    pub fn as_str(self) -> &'static str {
        match self {
            Tone::Busy => "busy",
            Tone::Ready => "ready",
            Tone::Failed => "failed",
            Tone::Stopped => "stopped",
        }
    }
}

impl BackendState {
    pub fn is_ready(&self) -> bool {
        matches!(self, BackendState::Ready { .. })
    }

    pub fn bootstrap(&self) -> Option<&BackendBootstrap> {
        match self {
            BackendState::Ready { bootstrap, .. } => Some(bootstrap),
            _ => None,
        }
    }

    pub fn tone(&self) -> Tone {
        match self {
            BackendState::Starting { .. }
            | BackendState::Restarting { .. }
            | BackendState::Stopping { .. }
            | BackendState::SessionEnding { .. } => Tone::Busy,
            BackendState::Ready { .. } => Tone::Ready,
            BackendState::Failed { .. } => Tone::Failed,
            BackendState::Stopped { stray_pids } if stray_pids.is_empty() => Tone::Stopped,
            BackendState::Stopped { .. } => Tone::Failed,
        }
    }

    /// The status bar line. Plain words, never a lie: a backend that is not
    /// ready is never called ready.
    pub fn status_text(&self) -> String {
        let ladder = RestartPolicy::ladder_len();
        match self {
            BackendState::Starting { attempt: None, .. } => "Starting the backend…".to_string(),
            BackendState::Starting {
                attempt: Some(attempt),
                ..
            } => format!("Restarting the backend (attempt {attempt} of {ladder})…"),
            BackendState::Ready { bootstrap, .. } => format!(
                "Backend ready · pid {} · {}:{}",
                bootstrap.pid, bootstrap.host, bootstrap.port
            ),
            BackendState::Restarting {
                attempt,
                delay,
                exit,
                ..
            } => format!(
                "Backend exited ({}); restarting in {} (attempt {attempt} of {ladder})",
                exit.describe(),
                format_delay(*delay)
            ),
            BackendState::Failed { reason, .. } => reason.clone(),
            BackendState::Stopping { .. } => "Stopping the backend…".to_string(),
            BackendState::SessionEnding { .. } => SESSION_ENDING_STATUS.to_string(),
            BackendState::Stopped { stray_pids } if stray_pids.is_empty() => {
                "Backend stopped".to_string()
            }
            BackendState::Stopped { stray_pids } => format!(
                "Backend stopped, but pid(s) {} are still running",
                stray_pids
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

fn format_delay(delay: Duration) -> String {
    if delay < Duration::from_secs(1) {
        format!("{} ms", delay.as_millis())
    } else {
        let secs = delay.as_secs_f64();
        if secs.fract() == 0.0 {
            format!("{} s", secs as u64)
        } else {
            format!("{secs:.1} s")
        }
    }
}

/// Everything the supervisor needs. The launch is cloned per generation.
pub struct SupervisorConfig {
    pub launch: BackendLaunch,
    pub paths: AppPaths,
    /// Keys the owned-process ledger, as Electron's does.
    pub workspace_root: PathBuf,
    pub logger: Logger,
    pub stop_grace: Duration,
}

/// What `stop` found.
#[derive(Debug, Clone, Default)]
pub struct StopOutcome {
    /// The handshake report, when a backend was running at the time.
    pub report: Option<BackendStopReport>,
    /// Owned PIDs still alive after everything. Must be empty.
    pub stray_pids: Vec<u32>,
}

pub struct Supervisor {
    state: watch::Receiver<BackendState>,
    stop_tx: watch::Sender<bool>,
    restart_tx: mpsc::UnboundedSender<RestartRequest>,
    session_end_tx: mpsc::UnboundedSender<SessionEndSignal>,
    task: JoinHandle<StopOutcome>,
}

/// B8: what the main window hears from Windows about a session end, for
/// the supervisor's hold ([`crate::session_end`]). Cloneable and `Send`; a
/// send never blocks, so a window procedure may call it.
#[derive(Clone)]
pub struct SupervisorSessionEnd {
    tx: mpsc::UnboundedSender<SessionEndSignal>,
}

impl SupervisorSessionEnd {
    pub fn signal(&self, signal: SessionEndSignal) {
        // A supervisor that has stopped has nothing left to hold.
        let _ = self.tx.send(signal);
    }
}

/// One restart asked for, answered when the new generation is spawning (or
/// with the reason it was refused).
struct RestartRequest {
    reason: String,
    reply: oneshot::Sender<Result<(), String>>,
}

/// S2.6b: `restartBackend` (Electron main), for a permission grant: the
/// ready generation is stopped with the shutdown handshake and a fresh one
/// started, which is never counted as a crash. Cloneable, so the permission
/// flow can hold one while `main` keeps the [`Supervisor`] for the quit.
#[derive(Clone)]
pub struct SupervisorRestart {
    tx: mpsc::UnboundedSender<RestartRequest>,
    state: watch::Receiver<BackendState>,
}

/// Electron's refusal when the old backend did not confirm its exit.
pub const RESTART_REFUSED_UNCONFIRMED: &str =
    "Backend restart was refused because shutdown could not be confirmed.";

impl SupervisorRestart {
    /// Restarts the ready backend. Answers once the old generation is gone
    /// and the new one is starting; requests made while one runs share it.
    /// Refused when no backend is ready (there is nothing to restart).
    pub async fn restart(&self, reason: impl Into<String>) -> Result<(), String> {
        if !self.state.borrow().is_ready() {
            return Err("Nothing is running to restart.".to_string());
        }
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(RestartRequest {
                reason: reason.into(),
                reply,
            })
            .map_err(|_| "The supervisor has stopped.".to_string())?;
        answer
            .await
            .map_err(|_| "The supervisor stopped before the restart.".to_string())?
    }

    pub fn state(&self) -> watch::Receiver<BackendState> {
        self.state.clone()
    }
}

impl Supervisor {
    /// Spawns the supervisor task on the current tokio runtime.
    pub fn start(config: SupervisorConfig) -> Self {
        let (state_tx, state_rx) = watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (stop_tx, stop_rx) = watch::channel(false);
        let (restart_tx, restart_rx) = mpsc::unbounded_channel();
        let (session_end_tx, session_end_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(config, state_tx, stop_rx, restart_rx, session_end_rx));
        Self {
            state: state_rx,
            stop_tx,
            restart_tx,
            session_end_tx,
            task,
        }
    }

    /// B8: the handle the main window tells about Windows' session end.
    pub fn session_end(&self) -> SupervisorSessionEnd {
        SupervisorSessionEnd {
            tx: self.session_end_tx.clone(),
        }
    }

    /// A receiver that sees every state change.
    pub fn state(&self) -> watch::Receiver<BackendState> {
        self.state.clone()
    }

    /// S2.6b: the handle the permission flow restarts the backend with.
    pub fn restarter(&self) -> SupervisorRestart {
        SupervisorRestart {
            tx: self.restart_tx.clone(),
            state: self.state.clone(),
        }
    }

    pub fn current(&self) -> BackendState {
        self.state.borrow().clone()
    }

    /// Waits until the backend is ready, or fails on a terminal state or
    /// `timeout`.
    pub async fn wait_ready(&self, timeout: Duration) -> Result<BackendBootstrap> {
        let mut state = self.state.clone();
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        loop {
            match &*state.borrow_and_update() {
                BackendState::Ready { bootstrap, .. } => return Ok(bootstrap.clone()),
                BackendState::Failed { reason, .. } => return Err(anyhow!("{reason}")),
                BackendState::Stopped { .. } => return Err(anyhow!("the backend was stopped")),
                _ => {}
            }
            tokio::select! {
                changed = state.changed() => {
                    if changed.is_err() {
                        return Err(anyhow!("the supervisor ended"));
                    }
                }
                _ = &mut deadline => return Err(anyhow!("the backend was not ready within {timeout:?}")),
            }
        }
    }

    /// Stops the backend with the shutdown handshake and waits for the task.
    pub async fn stop(self) -> StopOutcome {
        let _ = self.stop_tx.send(true);
        match self.task.await {
            Ok(outcome) => outcome,
            Err(error) => {
                eprintln!("[backend:error] the supervisor task ended abnormally: {error}");
                StopOutcome::default()
            }
        }
    }
}

async fn wait_stop(stop_rx: &mut watch::Receiver<bool>) {
    while !*stop_rx.borrow_and_update() {
        if stop_rx.changed().await.is_err() {
            return;
        }
    }
}

struct Evidence {
    path: PathBuf,
    records: Vec<CrashRecord>,
}

impl Evidence {
    fn record(&mut self, logger: &Logger, record: CrashRecord) {
        let description = describe_crash_record(&record);
        match append_crash_record(&self.path, record.clone(), &self.records) {
            Ok(records) => {
                self.records = records;
                logger.warn(format!(
                    "Recorded backend crash evidence: {description}; {} stderr line(s) kept in {}.",
                    record.stderr_tail.len(),
                    self.path.display()
                ));
            }
            Err(error) => {
                // Keep the in-memory copy so this launch's bundle still carries it.
                let mut records = vec![record];
                records.append(&mut self.records);
                records.truncate(crate::crash_log::CRASH_LOG_LIMIT);
                self.records = records;
                logger.error(format!(
                    "Could not persist backend crash evidence to {}: {error:#}",
                    self.path.display()
                ));
            }
        }
    }
}

async fn run(
    config: SupervisorConfig,
    state_tx: watch::Sender<BackendState>,
    mut stop_rx: watch::Receiver<bool>,
    mut restart_rx: mpsc::UnboundedReceiver<RestartRequest>,
    session_end_rx: mpsc::UnboundedReceiver<SessionEndSignal>,
) -> StopOutcome {
    let mut session = SessionEndWatch {
        hold: SessionEndHold::new(),
        rx: session_end_rx,
    };
    let logger = config.logger.clone();
    let set = |state: BackendState| {
        let _ = state_tx.send(state);
    };
    let ledger = Arc::new(OwnedProcessLedger::new(
        config.paths.owned_process_ledger(&config.workspace_root),
    ));
    let mut evidence = Evidence {
        path: config.paths.backend_crash_log_file(),
        records: read_crash_log(&config.paths.backend_crash_log_file()),
    };

    // A ledger a crash left unreadable would refuse every record, and with
    // it every cleanup: move it aside and start a fresh one.
    match ledger.recover_corrupt() {
        Ok(Some(aside)) => logger.warn(format!(
            "The owned process ledger {} could not be parsed; moved it to {} and started a fresh one. PIDs it named are not reaped.",
            ledger.path().display(),
            aside.display()
        )),
        Ok(None) => {}
        Err(error) => logger.warn(format!(
            "Could not check the owned process ledger: {error:#}"
        )),
    }

    // S4.M1: a backend the last app of this profile left holding a session
    // (that app crashed) becomes this app's backend, session and all; the
    // reap below leaves it alone.
    let mut adopted = match ledger.records() {
        Ok(records) => crate::adoption::try_adopt(&config.launch.data_dir, &records, &logger).await,
        Err(error) => {
            logger.warn(format!(
                "Could not read the owned process ledger to look for a backend to adopt: {error:#}"
            ));
            None
        }
    };

    // Owned processes a dead supervisor left behind (reapStaleBackendProcesses).
    {
        let ledger = ledger.clone();
        let keep: Vec<u32> = adopted.iter().map(BackendProcess::backend_pid).collect();
        let reaped = tokio::task::spawn_blocking(move || {
            ledger.reap_stale_keeping(STARTUP_REAP_GRACE, STARTUP_REAP_GRACE, &keep)
        })
        .await;
        match reaped {
            Ok(Ok(report)) => {
                if !report.attempted.is_empty() {
                    logger.warn(format!(
                        "Confirmed {} stale owned process record(s) dead after reaping {} live pid(s): {}",
                        report.confirmed_dead.len(),
                        report.attempted.len(),
                        report
                            .attempted
                            .iter()
                            .map(|record| format!("{}:{}", record.label, record.pid))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                if !report.identity_mismatches.is_empty() {
                    logger.warn(format!(
                        "Pruned {} stale owned process record(s) whose pid now belongs to a different process without signaling the current occupant: {}",
                        report.identity_mismatches.len(),
                        report
                            .identity_mismatches
                            .iter()
                            .map(|record| format!("{}:{}", record.label, record.pid))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                if !report.unconfirmed.is_empty() && adopted.is_some() {
                    // Nothing new is spawned: the adopted backend runs on.
                    logger.error(format!(
                        "Owned pid(s) {} remain live or unprobeable beside the adopted backend.",
                        report
                            .unconfirmed
                            .iter()
                            .map(|record| record.pid.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                } else if !report.unconfirmed.is_empty() {
                    let pids = report
                        .unconfirmed
                        .iter()
                        .map(|record| record.pid.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    logger.error(format!(
                        "Refusing backend startup because owned pid(s) {pids} remain live or unprobeable."
                    ));
                    let reason = format!(
                        "An earlier Videorc backend (pid {pids}) is still running and could not be stopped. Quit it, then restart Videorc."
                    );
                    set(BackendState::Failed {
                        generation: 0,
                        reason: reason.clone(),
                    });
                    wait_stop_refusing(&mut stop_rx, &mut restart_rx, &reason).await;
                    set(BackendState::Stopped {
                        stray_pids: report.unconfirmed.iter().map(|record| record.pid).collect(),
                    });
                    return StopOutcome {
                        report: None,
                        stray_pids: report.unconfirmed.iter().map(|record| record.pid).collect(),
                    };
                }
            }
            Ok(Err(error)) => {
                logger.warn(format!(
                    "Could not reap stale owned backend processes: {error:#}"
                ));
            }
            Err(error) => {
                logger.warn(format!(
                    "Could not reap stale owned backend processes: {error}"
                ));
            }
        }
    }

    // Each PID is in the ledger the moment it is known: the spawned child
    // right after spawn, the real backend on OWNERSHIP (Electron's
    // recordBackendOwnedProcess). A failed record ends the generation.
    let recorder: OwnershipRecorder = {
        let ledger = ledger.clone();
        Arc::new(move |pid, label| ledger.record(pid, label))
    };
    let mut policy = RestartPolicy::new();
    let mut generation: u32 = 0;
    let mut attempt: Option<u32> = None;
    'generations: loop {
        generation += 1;
        set(BackendState::Starting {
            generation,
            attempt,
        });
        // A restart asked for just as the last generation died: this start
        // is that restart.
        while let Ok(request) = restart_rx.try_recv() {
            let _ = request.reply.send(Ok(()));
        }
        let started_at = Instant::now();
        policy.started(started_at);
        logger.info(format!(
            "Launching backend generation {generation} from {} ({} {})",
            config.launch.cwd.display(),
            config.launch.program.display(),
            config.launch.args.join(" ")
        ));

        let options = SpawnOptions {
            recorder: Some(recorder.clone()),
            // A quit while the backend starts stops it now, not after the
            // ready timeout (Electron's stopPreBootstrapBackendProcess).
            cancel: Some(stop_rx.clone()),
            on_step: Some(slow_start_log(
                logger.clone(),
                generation,
                config.launch.ready_timeout,
                config.launch.ready_ceiling,
            )),
        };
        let spawned = match adopted.take() {
            Some(process) => Ok(process),
            None => BackendProcess::spawn_with(config.launch.clone(), options).await,
        };
        let process = match spawned {
            Ok(process) => process,
            Err(startup) => {
                for pid in &startup.reaped_pids {
                    if let Err(error) = ledger.remove(*pid) {
                        logger.warn(format!(
                            "Could not update the owned process ledger: {error:#}"
                        ));
                    }
                }
                if !startup.stray_pids.is_empty() {
                    logger.error(format!(
                        "Owned pid(s) {:?} of generation {generation} survived the kill; they stay in the ledger {}.",
                        startup.stray_pids,
                        ledger.path().display()
                    ));
                }
                if startup.cancelled || *stop_rx.borrow() {
                    logger.info(format!(
                        "Backend generation {generation} stopped before READY: {startup}"
                    ));
                    set(BackendState::Stopped {
                        stray_pids: startup.stray_pids.clone(),
                    });
                    return StopOutcome {
                        report: None,
                        stray_pids: startup.stray_pids,
                    };
                }
                let error = startup;
                logger.error(format!(
                    "Backend generation {generation} exited before READY: {error}"
                ));
                let decision = crash_decision(&mut session, &mut policy);
                let tail: Vec<String> = error.to_string().lines().map(str::to_string).collect();
                evidence.record(
                    &logger,
                    CrashRecord {
                        at: crate::log::iso8601_utc_now(),
                        generation,
                        code: None,
                        signal: None,
                        attempt: decision.as_ref().map(RestartDecision::attempt),
                        uptime_ms: started_at.elapsed().as_millis() as u64,
                        intentional: false,
                        windows_status: None,
                        stderr_tail: stderr_tail_for_record(&tail),
                    },
                );
                let mut waits = Waits {
                    logger: &logger,
                    stop_rx: &mut stop_rx,
                    restart_rx: &mut restart_rx,
                    session: &mut session,
                    policy: &mut policy,
                };
                match after_exit(
                    decision,
                    generation,
                    ExitSummary {
                        code: None,
                        signal: None,
                    },
                    &set,
                    &mut waits,
                )
                .await
                {
                    Flow::Restart(next_attempt) => {
                        attempt = next_attempt;
                        continue;
                    }
                    Flow::Stopped(outcome) => return outcome,
                }
            }
        };

        if process.is_adopted() {
            logger.info(format!(
                "Backend generation {generation} is the adopted pid {}.",
                process.backend_pid()
            ));
        } else {
            logger.info(format!(
                "Backend generation {generation} spawned as pid {}.",
                process.wrapper_pid()
            ));
            refresh_wrapper_identity(&ledger, &logger, &process);
        }
        let bootstrap = process.bootstrap().clone();
        logger.info(format!(
            "Backend generation {generation} ready: pid {} on {}:{} after {:.2}s.",
            bootstrap.pid,
            bootstrap.host,
            bootstrap.port,
            started_at.elapsed().as_secs_f64()
        ));
        // B10 review: stable uptime counts from here, never from the spawn,
        // so a start that keeps failing uses up the restart budget.
        policy.ready(Instant::now());

        if *stop_rx.borrow() {
            return stop_generation(process, generation, &config, &ledger, &logger, &set, true)
                .await;
        }
        set(BackendState::Ready {
            generation,
            bootstrap,
        });

        let mut process = process;
        let exit = loop {
            tokio::select! {
                status = process.wait_exit() => break status.ok(),
                _ = wait_stop(&mut stop_rx) => {
                    return stop_generation(process, generation, &config, &ledger, &logger, &set, true)
                        .await;
                }
                Some(request) = restart_rx.recv() => {
                    // B8: no new backend while Windows ends the session; it
                    // would be ended within milliseconds.
                    if session.hold.holding() {
                        let _ = request
                            .reply
                            .send(Err(RESTART_REFUSED_SESSION_ENDING.to_string()));
                        continue;
                    }
                    // S2.6b: a permission grant's restart. Every request waiting
                    // now shares this one (Electron's `backendRestartInProgress`).
                    let mut replies = vec![request.reply];
                    while let Ok(also) = restart_rx.try_recv() {
                        replies.push(also.reply);
                    }
                    logger.info(&request.reason);
                    // Not `Stopped`: a fresh generation follows, and `wait_ready`
                    // takes `Stopped` as final.
                    let outcome =
                        stop_generation(process, generation, &config, &ledger, &logger, &set, false)
                            .await;
                    if !outcome.stray_pids.is_empty() || outcome.report.is_none() {
                        for reply in replies {
                            let _ = reply.send(Err(RESTART_REFUSED_UNCONFIRMED.to_string()));
                        }
                        logger.error(RESTART_REFUSED_UNCONFIRMED);
                        set(BackendState::Failed {
                            generation,
                            reason: RESTART_REFUSED_UNCONFIRMED.to_string(),
                        });
                        wait_stop_refusing(&mut stop_rx, &mut restart_rx, RESTART_REFUSED_UNCONFIRMED)
                            .await;
                        set(BackendState::Stopped {
                            stray_pids: outcome.stray_pids.clone(),
                        });
                        return outcome;
                    }
                    if *stop_rx.borrow() {
                        for reply in replies {
                            let _ = reply.send(Err("Videorc is quitting.".to_string()));
                        }
                        set(BackendState::Stopped {
                            stray_pids: outcome.stray_pids.clone(),
                        });
                        return outcome;
                    }
                    for reply in replies {
                        let _ = reply.send(Ok(()));
                    }
                    // A fresh start, never a crash: the ladder is untouched.
                    attempt = None;
                    continue 'generations;
                }
                // B8: Windows asks to end the session, or answered. The backend
                // still runs here; if Windows ends it, the exit above holds.
                Some(signal) = session.rx.recv() => {
                    let _ = session.hold.signal(signal);
                }
            }
        };

        // The backend ended on its own.
        let summary = ExitSummary::from_status(exit);
        let uptime = started_at.elapsed();
        let stderr_tail = process.stderr_tail();
        let owned: Vec<u32> = process.owned_pids().collect();
        let reap = process.reap_after_exit(REAP_AFTER_EXIT_DEADLINE).await;
        for pid in &reap.reaped_pids {
            if let Err(error) = ledger.remove(*pid) {
                logger.warn(format!(
                    "Could not update the owned process ledger: {error:#}"
                ));
            }
        }
        if !reap.killed_pids.is_empty() {
            logger.warn(format!(
                "Backend generation {generation} exited while owned pid(s) {} remained live; killed them exactly.",
                reap.killed_pids
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !reap.stray_pids.is_empty() {
            logger.error(format!(
                "Owned pid(s) {} survived the kill after generation {generation} exited; they stay in the ledger {}.",
                reap.stray_pids
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
                ledger.path().display()
            ));
        }
        logger.warn(format!(
            "Backend generation {generation} exited with code {} and signal {} (owned pids {:?})",
            summary
                .code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "null".to_string()),
            summary.signal.as_deref().unwrap_or("null"),
            owned
        ));

        if *stop_rx.borrow() {
            set(BackendState::Stopped {
                stray_pids: reap.stray_pids.clone(),
            });
            return StopOutcome {
                report: None,
                stray_pids: reap.stray_pids,
            };
        }

        let classification = classify_exit(
            false,
            summary.code,
            summary.signal.as_deref(),
            cfg!(windows),
        );
        let decision = crash_decision(&mut session, &mut policy);
        if should_record_exit(classification.cause, summary.code) {
            evidence.record(
                &logger,
                CrashRecord {
                    at: crate::log::iso8601_utc_now(),
                    generation,
                    code: summary.code,
                    signal: summary.signal.clone(),
                    attempt: decision.as_ref().map(RestartDecision::attempt),
                    uptime_ms: uptime.as_millis() as u64,
                    intentional: classification.intentional,
                    windows_status: classification.windows_status,
                    stderr_tail: stderr_tail_for_record(&stderr_tail),
                },
            );
        }
        let mut waits = Waits {
            logger: &logger,
            stop_rx: &mut stop_rx,
            restart_rx: &mut restart_rx,
            session: &mut session,
            policy: &mut policy,
        };
        match after_exit(decision, generation, summary, &set, &mut waits).await {
            Flow::Restart(next_attempt) => attempt = next_attempt,
            Flow::Stopped(outcome) => return outcome,
        }
    }
}

#[allow(clippy::large_enum_variant)] // one per backend exit; not worth a Box
enum Flow {
    /// Start the next generation: the ladder's attempt, or `None` for a
    /// fresh start (B8: after Windows' session end was called off).
    Restart(Option<u32>),
    Stopped(StopOutcome),
}

/// B8: the hold while Windows ends the session, and the main window's
/// signals that move it.
struct SessionEndWatch {
    hold: SessionEndHold,
    rx: mpsc::UnboundedReceiver<SessionEndSignal>,
}

impl SessionEndWatch {
    /// The signals that queued while the supervisor was busy (a spawn, a
    /// reap). None of them can restart anything: the backend is only noted
    /// as lost after this.
    fn drain(&mut self) {
        while let Ok(signal) = self.rx.try_recv() {
            let _ = self.hold.signal(signal);
        }
    }

    /// A signal while the backend is down: `true` when it should start
    /// again, fresh.
    fn signal_while_down(&mut self, signal: SessionEndSignal) -> bool {
        let restart = self.hold.signal(signal) == AfterSignal::RestartFresh;
        // A query while the backend is already gone (Windows ends it before
        // it asks the window): it is lost to this session end.
        if !restart && self.hold.holding() {
            let _ = self.hold.backend_exited();
        }
        restart
    }
}

/// What the waits between generations listen to.
struct Waits<'a> {
    logger: &'a Logger,
    stop_rx: &'a mut watch::Receiver<bool>,
    restart_rx: &'a mut mpsc::UnboundedReceiver<RestartRequest>,
    session: &'a mut SessionEndWatch,
    policy: &'a mut RestartPolicy,
}

/// The ladder's decision for a backend that just ended, or `None` while
/// Windows ends the session (B8): such an exit is no crash and spends none
/// of the budget.
fn crash_decision(
    session: &mut SessionEndWatch,
    policy: &mut RestartPolicy,
) -> Option<RestartDecision> {
    session.drain();
    match session.hold.backend_exited() {
        AfterExit::Restart => Some(policy.on_crash(Instant::now())),
        AfterExit::Hold | AfterExit::StayDown => None,
    }
}

/// After an exit: the ladder's decision, or the session end's hold.
async fn after_exit(
    decision: Option<RestartDecision>,
    generation: u32,
    exit: ExitSummary,
    set: &impl Fn(BackendState),
    waits: &mut Waits<'_>,
) -> Flow {
    match decision {
        Some(decision) => handle_decision(decision, generation, exit, set, waits).await,
        None => wait_session_end(generation, set, waits).await,
    }
}

/// B8: Windows is ending the session and the backend is gone. Nothing
/// restarts (a backend started now is ended within milliseconds) until
/// Windows answers: Cancel starts one, fresh, with the crash budget reset;
/// a session that ends takes the app with it, so this waits for the quit.
async fn wait_session_end(
    generation: u32,
    set: &impl Fn(BackendState),
    waits: &mut Waits<'_>,
) -> Flow {
    waits.logger.warn(format!(
        "Windows is ending the session: backend generation {generation} is not restarted until it answers."
    ));
    set(BackendState::SessionEnding { generation });
    loop {
        tokio::select! {
            _ = wait_stop(waits.stop_rx) => {
                set(BackendState::Stopped { stray_pids: Vec::new() });
                return Flow::Stopped(StopOutcome::default());
            }
            Some(request) = waits.restart_rx.recv() => {
                let _ = request
                    .reply
                    .send(Err(RESTART_REFUSED_SESSION_ENDING.to_string()));
            }
            Some(signal) = waits.session.rx.recv() => {
                if waits.session.signal_while_down(signal) {
                    *waits.policy = RestartPolicy::new();
                    waits.logger.info(
                        "Windows' session end was called off: starting the backend again, fresh.",
                    );
                    return Flow::Restart(None);
                }
            }
        }
    }
}

async fn handle_decision(
    decision: RestartDecision,
    generation: u32,
    exit: ExitSummary,
    set: &impl Fn(BackendState),
    waits: &mut Waits<'_>,
) -> Flow {
    match decision {
        RestartDecision::Restart { attempt, delay } => {
            waits.logger.warn(format!(
                "Restarting backend in {}ms (attempt {attempt}/{}).",
                delay.as_millis(),
                RestartPolicy::ladder_len()
            ));
            set(BackendState::Restarting {
                generation,
                attempt,
                delay,
                exit,
            });
            let sleep = tokio::time::sleep(delay);
            tokio::pin!(sleep);
            loop {
                tokio::select! {
                    _ = &mut sleep => return Flow::Restart(Some(attempt)),
                    _ = wait_stop(waits.stop_rx) => {
                        set(BackendState::Stopped { stray_pids: Vec::new() });
                        return Flow::Stopped(StopOutcome::default());
                    }
                    // B8: Windows ends the backend about 100 ms before it
                    // asks the main window, so the query usually lands here.
                    Some(signal) = waits.session.rx.recv() => {
                        if waits.session.signal_while_down(signal) {
                            *waits.policy = RestartPolicy::new();
                            return Flow::Restart(None);
                        }
                        if waits.session.hold.holding() {
                            return wait_session_end(generation, set, waits).await;
                        }
                    }
                }
            }
        }
        RestartDecision::GiveUp { .. } => {
            let reason = GAVE_UP_REASON.to_string();
            waits.logger.error(&reason);
            set(BackendState::Failed {
                generation,
                reason: reason.clone(),
            });
            // B8: restarts the sign-out screen spent can still come back
            // when the person presses Cancel.
            loop {
                tokio::select! {
                    _ = wait_stop(waits.stop_rx) => break,
                    Some(request) = waits.restart_rx.recv() => {
                        let _ = request.reply.send(Err(reason.clone()));
                    }
                    Some(signal) = waits.session.rx.recv() => {
                        if waits.session.signal_while_down(signal) {
                            *waits.policy = RestartPolicy::new();
                            return Flow::Restart(None);
                        }
                        if waits.session.hold.holding() {
                            return wait_session_end(generation, set, waits).await;
                        }
                    }
                }
            }
            set(BackendState::Stopped {
                stray_pids: Vec::new(),
            });
            Flow::Stopped(StopOutcome::default())
        }
    }
}

/// B10: logs each startup step of a slow start (past
/// [`SLOW_START_LOG_AFTER`]), so a long first launch says what it was doing
/// and why it is still waited for.
fn slow_start_log(
    logger: Logger,
    generation: u32,
    stall: Duration,
    ceiling: Duration,
) -> StartupStepSink {
    Arc::new(move |step: &StartupStep| {
        if let Some(line) = slow_start_line(generation, step, stall, ceiling) {
            logger.info(line);
        }
    })
}

/// Pure: the log line for one step, or none while the start is not slow.
fn slow_start_line(
    generation: u32,
    step: &StartupStep,
    stall: Duration,
    ceiling: Duration,
) -> Option<String> {
    (step.since_spawn >= SLOW_START_LOG_AFTER).then(|| {
        format!(
            "Backend generation {generation} is still starting after {:.1} s: {} took {} ms. Waiting for READY while it makes progress (hung after {} s with none, at most {} s in all).",
            step.since_spawn.as_secs_f64(),
            step.name,
            step.took.as_millis(),
            stall.as_secs(),
            ceiling.max(stall).as_secs()
        )
    })
}

/// The rustup proxy execs the toolchain cargo after spawn; READY is late
/// enough to re-stamp the wrapper's recorded path (refreshIdentity).
fn refresh_wrapper_identity(
    ledger: &OwnedProcessLedger,
    logger: &Logger,
    process: &BackendProcess,
) {
    let wrapper = process.wrapper_pid();
    match ledger.refresh_identity(wrapper) {
        Ok(true) => logger.info(format!(
            "Refreshed the recorded executable path of owned process {wrapper}."
        )),
        Ok(false) => {}
        Err(error) => logger.warn(format!(
            "Could not refresh owned process {wrapper}: {error:#}"
        )),
    }
}

/// Waits for the quit while no backend will come back on its own (the
/// restart budget is spent, or a stale or unconfirmed process blocks one),
/// refusing every restart asked for meanwhile, so none waits until the quit.
async fn wait_stop_refusing(
    stop_rx: &mut watch::Receiver<bool>,
    restart_rx: &mut mpsc::UnboundedReceiver<RestartRequest>,
    reason: &str,
) {
    loop {
        tokio::select! {
            _ = wait_stop(stop_rx) => return,
            request = restart_rx.recv() => match request {
                Some(request) => {
                    let _ = request.reply.send(Err(reason.to_string()));
                }
                None => {
                    wait_stop(stop_rx).await;
                    return;
                }
            },
        }
    }
}

/// Stops one generation with the shutdown handshake. `final_stop`: the app
/// is quitting, so `Stopped` is published; a restart publishes nothing after
/// `Stopping`, since the next generation's `Starting` follows.
async fn stop_generation(
    process: BackendProcess,
    generation: u32,
    config: &SupervisorConfig,
    ledger: &OwnedProcessLedger,
    logger: &Logger,
    set: &impl Fn(BackendState),
    final_stop: bool,
) -> StopOutcome {
    set(BackendState::Stopping { generation });
    logger.info(format!(
        "Stopping backend generation {generation}: shutdown preparation, then signals, then an exact liveness check."
    ));
    let owned: Vec<u32> = process.owned_pids().collect();
    let report = match process.stop(config.stop_grace).await {
        Ok(report) => report,
        Err(error) => {
            logger.error(format!(
                "Backend generation {generation} stop failed: {error:#}"
            ));
            if final_stop {
                set(BackendState::Stopped {
                    stray_pids: owned.clone(),
                });
            }
            return StopOutcome {
                report: None,
                stray_pids: owned,
            };
        }
    };
    if let Some(error) = &report.preparation_error {
        logger.warn(format!(
            "Backend generation {generation} shutdown preparation: {error}"
        ));
    }
    for pid in &report.reaped_pids {
        if let Err(error) = ledger.remove(*pid) {
            logger.warn(format!(
                "Could not update the owned process ledger: {error:#}"
            ));
        }
    }
    if report.stray_pids.is_empty() {
        logger.info(format!(
            "Backend generation {generation} stopped ({}{}); owned pids {:?} confirmed gone.",
            report
                .exit_status
                .map(|status| status.to_string())
                .unwrap_or_else(|| "no exit status".to_string()),
            if report.forced { ", forced" } else { "" },
            report.reaped_pids
        ));
    } else {
        logger.error(format!(
            "Backend generation {generation} stop left pid(s) {:?} alive; they stay in the ledger {}.",
            report.stray_pids,
            ledger.path().display()
        ));
    }
    let stray_pids = report.stray_pids.clone();
    if final_stop {
        set(BackendState::Stopped {
            stray_pids: stray_pids.clone(),
        });
    }
    StopOutcome {
        report: Some(report),
        stray_pids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bootstrap() -> BackendBootstrap {
        BackendBootstrap {
            host: "127.0.0.1".to_string(),
            port: 50123,
            token: "t".to_string(),
            admin_token: "a".to_string(),
            pid: 4242,
            start: Some(7),
            parent_pid: None,
            managed_asset_roots: None,
        }
    }

    #[tokio::test]
    async fn a_restart_asked_for_while_nothing_will_come_back_is_refused_not_left_waiting() {
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let (restart_tx, mut restart_rx) = mpsc::unbounded_channel();
        // Queued just as the backend died, before the budget ran out.
        let (reply, early) = oneshot::channel();
        restart_tx
            .send(RestartRequest {
                reason: "camera granted".to_string(),
                reply,
            })
            .unwrap();
        let waiting = tokio::spawn(async move {
            wait_stop_refusing(&mut stop_rx, &mut restart_rx, GAVE_UP_REASON).await;
        });
        assert_eq!(early.await.unwrap(), Err(GAVE_UP_REASON.to_string()));
        // And one asked for later.
        let (reply, late) = oneshot::channel();
        restart_tx
            .send(RestartRequest {
                reason: "microphone granted".to_string(),
                reply,
            })
            .unwrap();
        assert_eq!(late.await.unwrap(), Err(GAVE_UP_REASON.to_string()));
        stop_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .unwrap()
            .unwrap();
    }

    /// The parts `handle_decision` waits on, with the states it publishes.
    struct DecisionRig {
        stop_tx: watch::Sender<bool>,
        stop_rx: watch::Receiver<bool>,
        _restart_tx: mpsc::UnboundedSender<RestartRequest>,
        restart_rx: mpsc::UnboundedReceiver<RestartRequest>,
        signals: mpsc::UnboundedSender<SessionEndSignal>,
        session: SessionEndWatch,
        policy: RestartPolicy,
        logger: Logger,
        states: std::sync::Mutex<Vec<BackendState>>,
    }

    impl DecisionRig {
        fn new() -> Self {
            let (stop_tx, stop_rx) = watch::channel(false);
            let (restart_tx, restart_rx) = mpsc::unbounded_channel();
            let (signals, rx) = mpsc::unbounded_channel();
            Self {
                stop_tx,
                stop_rx,
                _restart_tx: restart_tx,
                restart_rx,
                signals,
                session: SessionEndWatch {
                    hold: SessionEndHold::new(),
                    rx,
                },
                policy: RestartPolicy::new(),
                logger: Logger::silent(),
                states: std::sync::Mutex::new(Vec::new()),
            }
        }

        /// Spends the ladder: the next decision gives up.
        fn spend_the_budget(&mut self) -> RestartDecision {
            let now = Instant::now();
            loop {
                let decision = self.policy.on_crash(now);
                if matches!(decision, RestartDecision::GiveUp { .. }) {
                    return decision;
                }
            }
        }

        async fn decide(&mut self, decision: RestartDecision) -> Flow {
            let states = &self.states;
            let set = |state: BackendState| states.lock().unwrap().push(state);
            let mut waits = Waits {
                logger: &self.logger,
                stop_rx: &mut self.stop_rx,
                restart_rx: &mut self.restart_rx,
                session: &mut self.session,
                policy: &mut self.policy,
            };
            let exit = ExitSummary {
                code: Some(1_073_807_364),
                signal: None,
            };
            tokio::time::timeout(
                Duration::from_secs(5),
                handle_decision(decision, 3, exit, &set, &mut waits),
            )
            .await
            .expect("the decision settles")
        }
    }

    /// B8, review: the restarts the sign-out screen spent gave up ("Restart
    /// Videorc to recover"), then Windows asked and the person pressed
    /// Cancel: the backend comes back once, fresh, with a full budget.
    #[tokio::test]
    async fn restarts_that_gave_up_come_back_once_after_a_cancelled_sign_out() {
        let mut rig = DecisionRig::new();
        let gave_up = rig.spend_the_budget();
        rig.signals.send(SessionEndSignal::Query).unwrap();
        rig.signals
            .send(SessionEndSignal::End { ending: false })
            .unwrap();
        let flow = rig.decide(gave_up).await;
        assert!(matches!(flow, Flow::Restart(None)), "a fresh start");
        let states = rig.states.lock().unwrap().clone();
        assert!(
            matches!(
                &states[..],
                [
                    BackendState::Failed { reason, .. },
                    BackendState::SessionEnding { generation: 3 }
                ] if reason == GAVE_UP_REASON
            ),
            "{states:?}"
        );
        assert_eq!(
            rig.policy.on_crash(Instant::now()).attempt(),
            1,
            "the budget is reset"
        );
    }

    /// A Cancel with no query before it (never a sign-out this app saw)
    /// leaves a ladder that gave up as it was, until the quit.
    #[tokio::test]
    async fn restarts_that_gave_up_stay_down_without_a_sign_out() {
        let mut rig = DecisionRig::new();
        let gave_up = rig.spend_the_budget();
        rig.signals
            .send(SessionEndSignal::End { ending: false })
            .unwrap();
        rig.stop_tx.send(true).unwrap();
        let flow = rig.decide(gave_up).await;
        assert!(matches!(flow, Flow::Stopped(_)));
        let states = rig.states.lock().unwrap().clone();
        assert!(
            !states
                .iter()
                .any(|state| matches!(state, BackendState::SessionEnding { .. })),
            "{states:?}"
        );
    }

    #[test]
    fn only_a_slow_start_logs_its_steps() {
        let step = |secs: u64| StartupStep {
            name: "database".to_string(),
            took: Duration::from_millis(19_900),
            since_spawn: Duration::from_secs(secs),
        };
        let stall = Duration::from_secs(90);
        let ceiling = Duration::from_secs(300);
        assert_eq!(slow_start_line(1, &step(29), stall, ceiling), None);
        assert_eq!(
            slow_start_line(1, &step(95), stall, ceiling).as_deref(),
            Some(
                "Backend generation 1 is still starting after 95.0 s: database took 19900 ms. Waiting for READY while it makes progress (hung after 90 s with none, at most 300 s in all)."
            )
        );
    }

    #[test]
    fn status_text_names_every_state_honestly() {
        assert_eq!(
            BackendState::Starting {
                generation: 1,
                attempt: None
            }
            .status_text(),
            "Starting the backend…"
        );
        assert_eq!(
            BackendState::Starting {
                generation: 2,
                attempt: Some(1)
            }
            .status_text(),
            "Restarting the backend (attempt 1 of 5)…"
        );
        let ready = BackendState::Ready {
            generation: 1,
            bootstrap: bootstrap(),
        };
        assert_eq!(
            ready.status_text(),
            "Backend ready · pid 4242 · 127.0.0.1:50123"
        );
        assert!(ready.is_ready());
        assert_eq!(ready.tone(), Tone::Ready);
        let restarting = BackendState::Restarting {
            generation: 1,
            attempt: 2,
            delay: Duration::from_millis(1000),
            exit: ExitSummary {
                code: None,
                signal: Some("SIGKILL".to_string()),
            },
        };
        assert_eq!(
            restarting.status_text(),
            "Backend exited (signal SIGKILL); restarting in 1 s (attempt 2 of 5)"
        );
        assert_eq!(restarting.tone(), Tone::Busy);
        assert_eq!(format_delay(Duration::from_millis(500)), "500 ms");
        assert_eq!(format_delay(Duration::from_millis(1500)), "1.5 s");
        assert_eq!(
            BackendState::Stopped {
                stray_pids: vec![7, 8]
            }
            .status_text(),
            "Backend stopped, but pid(s) 7, 8 are still running"
        );
        assert_eq!(
            BackendState::Stopped { stray_pids: vec![] }.tone(),
            Tone::Stopped
        );
        assert_eq!(
            BackendState::Failed {
                generation: 3,
                reason: "x".to_string()
            }
            .tone(),
            Tone::Failed
        );
    }
}
