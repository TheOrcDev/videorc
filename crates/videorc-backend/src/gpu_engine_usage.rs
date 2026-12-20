//! Per-take GPU engine use from Windows' "GPU Engine" performance counters
//! (#3113).
//!
//! A support bundle showed what Videorc's own passes cost on the GPU, but not
//! what else used the same engines: on an Iris Xe laptop the 3D engine is
//! shared with the Desktop Window Manager and every other app. While a
//! recording or stream runs, a sampler thread reads
//! `\GPU Engine(*)\Utilization Percentage` every few seconds and sums it per
//! engine for four roles: the backend and its child processes, the app that
//! started it and its other child processes (Electron's GPU process among
//! them), the Desktop Window Manager, and every other process together, never
//! named. Each engine type is read on its busiest engine, so every role's
//! number in a sample is from the same engine. At Stop the session gets one
//! `gpu-engine-usage` health event with each engine type's mean and peak on
//! the adapter the backend used most, or, when no backend use was seen, on
//! the busiest adapter, which the event names as such.
//!
//! The parse and summary helpers are unit-tested on every platform; only
//! Windows samples.

// The pure helpers are unit-tested off Windows too; only Windows runs them.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// How often the sampler reads the counters.
const GPU_ENGINE_SAMPLE_INTERVAL: Duration = Duration::from_secs(5);
/// A session that never reaches Stop is sampled for at most this long.
const GPU_ENGINE_MAX_SAMPLING: Duration = Duration::from_secs(6 * 60 * 60);
/// Sampling costs kept for the p95; later ones still count toward the max.
const GPU_ENGINE_COST_SAMPLE_CAPACITY: usize = 4096;
/// The sampler logs the latest sample once per this many (about a minute).
const GPU_ENGINE_LOG_EVERY_SAMPLES: u64 = 12;
/// Engine types and roles whose peak stays under this are left out.
const GPU_ENGINE_REPORT_FLOOR_PERCENT: f64 = 0.5;

/// One instance of the "GPU Engine" counter set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GpuEngineInstance<'a> {
    pid: u32,
    /// The adapter LUID as the counter spells it, e.g. `0x00000000_0x0000D1A3`.
    adapter: &'a str,
    physical: u32,
    engine: u32,
    engine_type: &'a str,
}

/// Parses an instance name such as
/// `pid_1234_luid_0x00000000_0x0000D1A3_phys_0_eng_0_engtype_3D`. The engine
/// type may itself contain underscores or spaces (`Compute_0`).
fn parse_gpu_engine_instance(name: &str) -> Option<GpuEngineInstance<'_>> {
    let rest = name.strip_prefix("pid_")?;
    let (pid, rest) = rest.split_once("_luid_")?;
    let (adapter, rest) = rest.split_once("_phys_")?;
    let (physical, rest) = rest.split_once("_eng_")?;
    let (engine, engine_type) = rest.split_once("_engtype_")?;
    if adapter.is_empty() || engine_type.is_empty() {
        return None;
    }
    Some(GpuEngineInstance {
        pid: pid.parse().ok()?,
        adapter,
        physical: physical.parse().ok()?,
        engine: engine.parse().ok()?,
        engine_type,
    })
}

/// Whose use a counter instance is. `All` sums every process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GpuEngineRole {
    Backend,
    App,
    Compositor,
    Other,
    All,
}

const GPU_ENGINE_ROLES: [GpuEngineRole; 5] = [
    GpuEngineRole::All,
    GpuEngineRole::Backend,
    GpuEngineRole::App,
    GpuEngineRole::Compositor,
    GpuEngineRole::Other,
];

impl GpuEngineRole {
    fn index(self) -> usize {
        match self {
            Self::Backend => 0,
            Self::App => 1,
            Self::Compositor => 2,
            Self::Other => 3,
            Self::All => 4,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Backend => "backend",
            Self::App => "app",
            Self::Compositor => "dwm",
            Self::Other => "other",
            Self::All => "all",
        }
    }
}

/// Per role, in [`GpuEngineRole::index`] order.
type GpuEngineRoleValues = [f64; 5];

/// The processes a sample's instances are sorted into.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct GpuEngineProcessRoles {
    /// The backend and its descendants (its FFmpeg children).
    backend: Vec<u32>,
    /// The app and its descendants outside the backend's tree (Electron's
    /// GPU and renderer processes).
    app: Vec<u32>,
    compositor: Vec<u32>,
}

impl GpuEngineProcessRoles {
    /// Sorts one process snapshot (`(pid, parent pid)` pairs) into roles.
    /// The backend's tree is taken first, so the app's tree never claims it.
    fn from_processes(
        backend: u32,
        app: Option<u32>,
        processes: &[(u32, u32)],
        compositor: Vec<u32>,
    ) -> Self {
        let backend_tree = process_tree(backend, processes, &[]);
        let app_tree = app
            .filter(|app| !backend_tree.contains(app))
            .map(|app| process_tree(app, processes, &backend_tree))
            .unwrap_or_default();
        Self {
            backend: backend_tree,
            app: app_tree,
            compositor,
        }
    }

    fn role_of(&self, pid: u32) -> GpuEngineRole {
        if self.backend.contains(&pid) {
            GpuEngineRole::Backend
        } else if self.app.contains(&pid) {
            GpuEngineRole::App
        } else if self.compositor.contains(&pid) {
            GpuEngineRole::Compositor
        } else {
            GpuEngineRole::Other
        }
    }
}

/// `root` and every process whose parent chain reaches it, never entering
/// `excluded`. Windows keeps a dead parent's pid on its children, so a cycle
/// from a reused pid is cut by visiting each pid once.
fn process_tree(root: u32, processes: &[(u32, u32)], excluded: &[u32]) -> Vec<u32> {
    let mut tree = vec![root];
    let mut next = 0;
    while let Some(&parent) = tree.get(next) {
        next += 1;
        for &(pid, parent_pid) in processes {
            if parent_pid == parent
                && pid != parent
                && !excluded.contains(&pid)
                && !tree.contains(&pid)
            {
                tree.push(pid);
            }
        }
    }
    tree
}

/// One engine type on one adapter: `(adapter, engine type)`.
type GpuEngineKey = (String, String);

/// One read's use per engine of one type, keyed by `(physical, engine)`.
type GpuEnginesOfType = BTreeMap<(u32, u32), GpuEngineRoleValues>;

/// Sums and peaks per role for one engine type on one adapter.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct GpuEngineTotals {
    sum: GpuEngineRoleValues,
    peak: GpuEngineRoleValues,
}

/// Everything one session's sampler has read.
#[derive(Debug, Default)]
struct GpuEngineAccumulator {
    samples: u64,
    failed_samples: u64,
    last_failure: Option<String>,
    /// Why no sampling was possible at all.
    unavailable: Option<String>,
    limit_reached: bool,
    /// From the sampler's start to its latest sample.
    span: Duration,
    totals: BTreeMap<GpuEngineKey, GpuEngineTotals>,
    latest: BTreeMap<GpuEngineKey, GpuEngineRoleValues>,
    /// The backend's use of every engine on each adapter, summed over the
    /// session and in the latest read. It picks the adapter to report: a
    /// type's busiest engine can be another process's while the backend
    /// works a different engine of the same type.
    backend_totals: BTreeMap<String, f64>,
    latest_backend: BTreeMap<String, f64>,
    latest_cost: Duration,
    costs_micros: Vec<u64>,
    cost_max_micros: u64,
}

impl GpuEngineAccumulator {
    /// Adds one read of the counter array. For each engine type the busiest
    /// engine (by every process's summed use) is chosen once, and every
    /// role's value is its use of that one engine, capped at 100%; an engine
    /// type absent from the read counts as idle.
    fn add_sample<'a>(
        &mut self,
        rows: impl IntoIterator<Item = (&'a str, f64)>,
        roles: &GpuEngineProcessRoles,
        cost: Duration,
        span: Duration,
    ) {
        let mut engines: BTreeMap<(&str, &str), GpuEnginesOfType> = BTreeMap::new();
        for (name, utilization) in rows {
            let Some(instance) = parse_gpu_engine_instance(name) else {
                continue;
            };
            if !utilization.is_finite() || utilization <= 0.0 {
                continue;
            }
            let values = engines
                .entry((instance.adapter, instance.engine_type))
                .or_default()
                .entry((instance.physical, instance.engine))
                .or_default();
            values[roles.role_of(instance.pid).index()] += utilization;
            values[GpuEngineRole::All.index()] += utilization;
        }
        self.latest.clear();
        self.latest_backend.clear();
        for ((adapter, engine_type), per_engine) in engines {
            let backend_use: f64 = per_engine
                .values()
                .map(|values| values[GpuEngineRole::Backend.index()].min(100.0))
                .sum();
            if backend_use > 0.0 {
                *self.latest_backend.entry(adapter.to_string()).or_default() += backend_use;
                *self.backend_totals.entry(adapter.to_string()).or_default() += backend_use;
            }
            // One physical engine's whole role vector, so the roles in a
            // sample always describe who used the same engine.
            let busiest = per_engine
                .values()
                .max_by(|left, right| {
                    left[GpuEngineRole::All.index()].total_cmp(&right[GpuEngineRole::All.index()])
                })
                .copied()
                .unwrap_or_default();
            let sample = busiest.map(|value| value.min(100.0));
            let key = (adapter.to_string(), engine_type.to_string());
            let totals = self.totals.entry(key.clone()).or_default();
            for (index, value) in sample.iter().enumerate() {
                totals.sum[index] += value;
                totals.peak[index] = totals.peak[index].max(*value);
            }
            self.latest.insert(key, sample);
        }
        self.samples += 1;
        self.span = span;
        self.note_cost(cost);
    }

    fn note_failed_sample(&mut self, error: String, cost: Duration, span: Duration) {
        self.failed_samples += 1;
        self.last_failure = Some(error);
        self.span = span;
        self.note_cost(cost);
    }

    fn note_cost(&mut self, cost: Duration) {
        let micros = u64::try_from(cost.as_micros()).unwrap_or(u64::MAX);
        if self.costs_micros.len() < GPU_ENGINE_COST_SAMPLE_CAPACITY {
            self.costs_micros.push(micros);
        }
        self.cost_max_micros = self.cost_max_micros.max(micros);
        self.latest_cost = cost;
    }

    fn cost_p95_micros(&self) -> u64 {
        if self.costs_micros.is_empty() {
            return 0;
        }
        let mut ordered = self.costs_micros.clone();
        ordered.sort_unstable();
        let rank = ordered
            .len()
            .saturating_mul(95)
            .div_ceil(100)
            .saturating_sub(1);
        ordered[rank]
    }

    fn adapter_count(&self) -> usize {
        let mut adapters: Vec<&str> = self
            .totals
            .keys()
            .map(|(adapter, _)| adapter.as_str())
            .collect();
        adapters.dedup();
        adapters.len()
    }

    /// The `gpu-engine-usage` health event's message.
    fn summary(&self) -> String {
        if self.samples == 0 {
            let reason = self
                .unavailable
                .as_deref()
                .or(self.last_failure.as_deref())
                .unwrap_or("the take ended before the first sample");
            return format!(
                "gpuEngineUsage samples=0 failedSamples={}: {reason}",
                self.failed_samples
            );
        }
        let mut message = format!(
            "gpuEngineUsage samples={} failedSamples={} spanS={} intervalMs={} samplingCostMsP95={:.1} samplingCostMsMax={:.1} adapters={} limitReached={}",
            self.samples,
            self.failed_samples,
            self.span.as_secs(),
            GPU_ENGINE_SAMPLE_INTERVAL.as_millis(),
            micros_to_ms(self.cost_p95_micros()),
            micros_to_ms(self.cost_max_micros),
            self.adapter_count(),
            self.limit_reached,
        );
        if let Some(failure) = &self.last_failure {
            let _ = write!(message, " lastFailure=\"{failure}\"");
        }
        let Some(report) = busiest_adapter(
            &self.backend_totals,
            self.totals.iter().map(|(key, totals)| (key, &totals.sum)),
        ) else {
            message.push_str("; no GPU engine use recorded");
            return message;
        };
        let _ = write!(message, " adapterBasis={}", report.basis());
        message.push_str(if report.backend_observed {
            "; mean/peak % of each type's busiest engine on the adapter the backend used most"
        } else {
            "; no backend GPU use was seen: mean/peak % of each type's busiest engine on the busiest adapter"
        });
        message.push_str("; backend and app include their child processes");
        let adapter = report.adapter;
        let samples = self.samples as f64;
        let mut entries: Vec<(&str, GpuEngineRoleValues, GpuEngineRoleValues)> = self
            .totals
            .iter()
            .filter(|((key_adapter, _), _)| key_adapter == adapter)
            .map(|((_, engine_type), totals)| {
                (
                    engine_type.as_str(),
                    totals.sum.map(|sum| sum / samples),
                    totals.peak,
                )
            })
            .collect();
        sort_engine_types(&mut entries, |(engine_type, mean, _)| {
            (*engine_type, mean[GpuEngineRole::All.index()])
        });
        for (engine_type, mean, peak) in entries {
            if peak[GpuEngineRole::All.index()] < GPU_ENGINE_REPORT_FLOOR_PERCENT {
                continue;
            }
            let _ = write!(message, "; {engine_type}");
            for role in GPU_ENGINE_ROLES {
                let index = role.index();
                if role != GpuEngineRole::All && peak[index] < GPU_ENGINE_REPORT_FLOOR_PERCENT {
                    continue;
                }
                let _ = write!(
                    message,
                    " {}={:.1}/{:.1}",
                    role.label(),
                    mean[index],
                    peak[index]
                );
            }
        }
        message
    }

    /// One log line for the latest sample, on the adapter the backend used
    /// most in it.
    fn latest_line(&self) -> String {
        let mut line = format!(
            "sample={} costMs={:.1}",
            self.samples,
            self.latest_cost.as_secs_f64() * 1000.0
        );
        let Some(report) = busiest_adapter(&self.latest_backend, self.latest.iter()) else {
            line.push_str(" no GPU engine use");
            return line;
        };
        let _ = write!(line, " adapterBasis={}", report.basis());
        let adapter = report.adapter;
        let mut entries: Vec<(&str, GpuEngineRoleValues)> = self
            .latest
            .iter()
            .filter(|((key_adapter, _), _)| key_adapter == adapter)
            .map(|((_, engine_type), values)| (engine_type.as_str(), *values))
            .collect();
        sort_engine_types(&mut entries, |(engine_type, values)| {
            (*engine_type, values[GpuEngineRole::All.index()])
        });
        for (engine_type, values) in entries {
            if values[GpuEngineRole::All.index()] < GPU_ENGINE_REPORT_FLOOR_PERCENT {
                continue;
            }
            let _ = write!(line, "; {engine_type}");
            for role in GPU_ENGINE_ROLES {
                let index = role.index();
                if role != GpuEngineRole::All && values[index] < GPU_ENGINE_REPORT_FLOOR_PERCENT {
                    continue;
                }
                let _ = write!(line, " {}={:.1}", role.label(), values[index]);
            }
        }
        line
    }
}

fn micros_to_ms(micros: u64) -> f64 {
    micros as f64 / 1000.0
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Adds one read to the session's numbers and returns the line to log, if
/// any. The line is built under the lock but written by the caller after it
/// is released: Stop takes the same lock, and a stderr write can block.
fn record_read(
    accumulator: &Mutex<GpuEngineAccumulator>,
    read: Result<Vec<(String, f64)>, String>,
    roles: &GpuEngineProcessRoles,
    cost: Duration,
    span: Duration,
) -> Option<String> {
    let mut accumulator = lock(accumulator);
    match read {
        Ok(rows) => {
            accumulator.add_sample(
                rows.iter().map(|(name, value)| (name.as_str(), *value)),
                roles,
                cost,
                span,
            );
            (accumulator.samples % GPU_ENGINE_LOG_EVERY_SAMPLES == 1)
                .then(|| accumulator.latest_line())
        }
        Err(error) => {
            let first = accumulator.failed_samples == 0;
            let line = first.then(|| format!("a sample failed: {error}"));
            accumulator.note_failed_sample(error, cost, span);
            line
        }
    }
}

/// Which adapter a report reads, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GpuEngineReportAdapter<'a> {
    adapter: &'a str,
    /// True when the backend's own use picked it; false when no backend use
    /// was seen and the busiest adapter overall stands in.
    backend_observed: bool,
}

impl GpuEngineReportAdapter<'_> {
    fn basis(self) -> &'static str {
        if self.backend_observed {
            "backend"
        } else {
            "busiest"
        }
    }
}

/// The adapter with the most backend use on any of its engines, then the
/// most use by anyone of each type's busiest engine.
fn busiest_adapter<'a>(
    backend_use: &'a BTreeMap<String, f64>,
    entries: impl Iterator<Item = (&'a GpuEngineKey, &'a GpuEngineRoleValues)>,
) -> Option<GpuEngineReportAdapter<'a>> {
    let mut per_adapter: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for ((adapter, _), values) in entries {
        per_adapter.entry(adapter.as_str()).or_default().1 += values[GpuEngineRole::All.index()];
    }
    for (adapter, backend) in backend_use {
        per_adapter.entry(adapter.as_str()).or_default().0 += backend;
    }
    per_adapter
        .into_iter()
        .max_by(|(_, left), (_, right)| {
            left.0
                .total_cmp(&right.0)
                .then_with(|| left.1.total_cmp(&right.1))
        })
        .map(|(adapter, (backend_use, _))| GpuEngineReportAdapter {
            adapter,
            backend_observed: backend_use > 0.0,
        })
}

/// 3D first, then by use of all processes, most first.
fn sort_engine_types<T>(entries: &mut [T], key: impl Fn(&T) -> (&str, f64)) {
    entries.sort_by(|left, right| {
        let (left_type, left_use) = key(left);
        let (right_type, right_use) = key(right);
        (right_type == "3D")
            .cmp(&(left_type == "3D"))
            .then_with(|| right_use.total_cmp(&left_use))
            .then_with(|| left_type.cmp(right_type))
    });
}

#[cfg(target_os = "windows")]
pub(crate) use sampler::{begin_session, finish_session};

#[cfg(target_os = "windows")]
mod sampler {
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Performance::{
        PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W,
        PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW,
        PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };
    use windows::core::{PCWSTR, w};

    use super::{
        GPU_ENGINE_MAX_SAMPLING, GPU_ENGINE_SAMPLE_INTERVAL, GpuEngineAccumulator,
        GpuEngineProcessRoles, lock, record_read,
    };

    /// `PDH_FMT_NOCAP100`: windows-rs has no constant for it.
    const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
    /// The env var the app sets to its own pid when it starts the backend.
    const APP_PID_ENV: &str = crate::system_audio_capture_windows::ELECTRON_MAIN_PID_ENV;

    #[derive(Default)]
    struct StopSignal {
        stopped: Mutex<bool>,
        wake: Condvar,
    }

    impl StopSignal {
        fn stop(&self) {
            *lock(&self.stopped) = true;
            self.wake.notify_all();
        }

        /// Waits up to `timeout`; true once stopped.
        fn wait(&self, timeout: Duration) -> bool {
            let guard = lock(&self.stopped);
            let (guard, _) = self
                .wake
                .wait_timeout_while(guard, timeout, |stopped| !*stopped)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard
        }
    }

    struct ActiveSession {
        session_id: String,
        stop: Arc<StopSignal>,
        accumulator: Arc<Mutex<GpuEngineAccumulator>>,
    }

    fn active() -> &'static Mutex<Option<ActiveSession>> {
        static ACTIVE: OnceLock<Mutex<Option<ActiveSession>>> = OnceLock::new();
        ACTIVE.get_or_init(Mutex::default)
    }

    /// Starts sampling for `session_id`. A session that never finished is
    /// dropped: its sampler stops and its numbers are discarded.
    pub(crate) fn begin_session(session_id: &str) {
        let stop = Arc::new(StopSignal::default());
        let accumulator = Arc::new(Mutex::new(GpuEngineAccumulator::default()));
        let spawned = std::thread::Builder::new()
            .name("videorc-gpu-engine-usage".to_string())
            .spawn({
                let stop = Arc::clone(&stop);
                let accumulator = Arc::clone(&accumulator);
                move || run(&stop, &accumulator)
            });
        if let Err(error) = spawned {
            lock(&accumulator).unavailable = Some(format!("the sampler did not start: {error}"));
        }
        let previous = lock(active()).replace(ActiveSession {
            session_id: session_id.to_string(),
            stop,
            accumulator,
        });
        if let Some(previous) = previous {
            previous.stop.stop();
        }
    }

    /// Stops sampling `session_id` and returns its summary, or `None` when
    /// another session (or none) is being sampled. Never waits on the
    /// sampler thread.
    pub(crate) fn finish_session(session_id: &str) -> Option<String> {
        let session = {
            let mut slot = lock(active());
            if slot
                .as_ref()
                .is_none_or(|session| session.session_id != session_id)
            {
                return None;
            }
            slot.take()?
        };
        session.stop.stop();
        let summary = lock(&session.accumulator).summary();
        Some(summary)
    }

    fn run(stop: &StopSignal, accumulator: &Mutex<GpuEngineAccumulator>) {
        let started = Instant::now();
        let backend = std::process::id();
        let app = std::env::var(APP_PID_ENV)
            .ok()
            .and_then(|pid| pid.trim().parse::<u32>().ok())
            .or_else(|| process_snapshot().and_then(|snapshot| snapshot.parent));
        let query = match GpuEngineQuery::open() {
            Ok(query) => query,
            Err(error) => {
                tracing::info!("[gpu-engine-usage] unavailable: {error}");
                lock(accumulator).unavailable = Some(error);
                return;
            }
        };
        // A rate counter needs two reads; this one is the baseline.
        if let Err(error) = query.collect() {
            tracing::info!("[gpu-engine-usage] unavailable: {error}");
            lock(accumulator).unavailable = Some(error);
            return;
        }
        let mut buffer = Vec::new();
        loop {
            if stop.wait(GPU_ENGINE_SAMPLE_INTERVAL) {
                return;
            }
            if started.elapsed() >= GPU_ENGINE_MAX_SAMPLING {
                lock(accumulator).limit_reached = true;
                return;
            }
            let begun = Instant::now();
            let roles = process_snapshot()
                .map(|snapshot| {
                    GpuEngineProcessRoles::from_processes(
                        backend,
                        app,
                        &snapshot.processes,
                        snapshot.compositor,
                    )
                })
                .unwrap_or_else(|| {
                    GpuEngineProcessRoles::from_processes(backend, app, &[], Vec::new())
                });
            let rows = query.collect().and_then(|()| query.read(&mut buffer));
            let cost = begun.elapsed();
            // Logged only after the lock is released (Stop takes it).
            if let Some(line) = record_read(accumulator, rows, &roles, cost, started.elapsed()) {
                tracing::info!("[gpu-engine-usage] {line}");
            }
        }
    }

    /// `\GPU Engine(*)\Utilization Percentage`, closed on drop.
    struct GpuEngineQuery {
        query: PDH_HQUERY,
        counter: PDH_HCOUNTER,
    }

    impl GpuEngineQuery {
        fn open() -> Result<Self, String> {
            let mut query = PDH_HQUERY::default();
            // SAFETY: a null data source is the live system; `query` is a
            // valid out pointer.
            let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
            if status != 0 {
                return Err(format!("PdhOpenQueryW failed with 0x{status:08X}"));
            }
            let mut counter = PDH_HCOUNTER::default();
            // SAFETY: `query` is open and `counter` is a valid out pointer.
            let status = unsafe {
                PdhAddEnglishCounterW(
                    query,
                    w!("\\GPU Engine(*)\\Utilization Percentage"),
                    0,
                    &mut counter,
                )
            };
            if status != 0 {
                // SAFETY: `query` is open and closed once here.
                unsafe { PdhCloseQuery(query) };
                return Err(format!(
                    "the GPU Engine counter could not be added (0x{status:08X})"
                ));
            }
            Ok(Self { query, counter })
        }

        fn collect(&self) -> Result<(), String> {
            // SAFETY: `self.query` is open until drop.
            let status = unsafe { PdhCollectQueryData(self.query) };
            if status != 0 {
                return Err(format!("PdhCollectQueryData failed with 0x{status:08X}"));
            }
            Ok(())
        }

        /// The latest collection's instances with valid values. `buffer` is
        /// reused across reads; `u64` keeps it aligned for the items.
        fn read(&self, buffer: &mut Vec<u64>) -> Result<Vec<(String, f64)>, String> {
            let format = PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100);
            for _ in 0..3 {
                let mut size = u32::try_from(buffer.len().saturating_mul(8)).unwrap_or(u32::MAX);
                let mut count = 0_u32;
                let items = (!buffer.is_empty())
                    .then(|| buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>());
                // SAFETY: `size` is the byte length of `buffer`, which is
                // 8-byte aligned like the items; with no buffer PDH only
                // reports the size it needs.
                let status = unsafe {
                    PdhGetFormattedCounterArrayW(self.counter, format, &mut size, &mut count, items)
                };
                if status == PDH_MORE_DATA {
                    buffer.resize((size as usize).div_ceil(8).max(1), 0);
                    continue;
                }
                if status != 0 {
                    return Err(format!(
                        "PdhGetFormattedCounterArrayW failed with 0x{status:08X}"
                    ));
                }
                if count == 0 || buffer.is_empty() {
                    return Ok(Vec::new());
                }
                // SAFETY: PDH wrote `count` items at the start of `buffer`;
                // their names point into the same buffer, which outlives
                // this borrow.
                let items = unsafe {
                    std::slice::from_raw_parts(
                        buffer.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                        count as usize,
                    )
                };
                let mut rows = Vec::with_capacity(items.len());
                for item in items {
                    let status = item.FmtValue.CStatus;
                    if status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA {
                        continue;
                    }
                    // SAFETY: the name is a NUL-terminated string in
                    // `buffer`.
                    let Ok(name) = (unsafe { item.szName.to_string() }) else {
                        continue;
                    };
                    // SAFETY: the array was formatted as doubles.
                    let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                    rows.push((name, value));
                }
                return Ok(rows);
            }
            Err("the GPU Engine instances kept growing between reads".to_string())
        }
    }

    impl Drop for GpuEngineQuery {
        fn drop(&mut self) {
            // SAFETY: this type owns the query and closes it once.
            unsafe { PdhCloseQuery(self.query) };
        }
    }

    struct ProcessSnapshot {
        parent: Option<u32>,
        compositor: Vec<u32>,
        /// Every process as `(pid, parent pid)`, for the role trees.
        processes: Vec<(u32, u32)>,
    }

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: this type owns the handle and closes it once.
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    /// This process's parent, every `dwm.exe` and every process's parent
    /// pid, from one Toolhelp snapshot. No other process name is read.
    fn process_snapshot() -> Option<ProcessSnapshot> {
        let current = std::process::id();
        // SAFETY: a process snapshot has no preconditions; the handle is
        // closed by `OwnedHandle`.
        let snapshot =
            OwnedHandle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut result = ProcessSnapshot {
            parent: None,
            compositor: Vec::new(),
            processes: Vec::new(),
        };
        // SAFETY: `entry.dwSize` is set as the API requires.
        unsafe { Process32FirstW(snapshot.0, &mut entry) }.ok()?;
        loop {
            result
                .processes
                .push((entry.th32ProcessID, entry.th32ParentProcessID));
            if entry.th32ProcessID == current {
                result.parent = Some(entry.th32ParentProcessID);
            }
            let name_len = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..name_len])
                .eq_ignore_ascii_case("dwm.exe")
            {
                result.compositor.push(entry.th32ProcessID);
            }
            // SAFETY: as above; the error is the end of the list.
            if unsafe { Process32NextW(snapshot.0, &mut entry) }.is_err() {
                return Some(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IGPU: &str = "0x00000000_0x0000D1A3";
    const DGPU: &str = "0x00000000_0x0001F2C4";

    fn name(pid: u32, adapter: &str, engine: u32, engine_type: &str) -> String {
        format!("pid_{pid}_luid_{adapter}_phys_0_eng_{engine}_engtype_{engine_type}")
    }

    fn roles() -> GpuEngineProcessRoles {
        GpuEngineProcessRoles::from_processes(10, Some(20), &[], vec![30])
    }

    fn add(accumulator: &mut GpuEngineAccumulator, rows: &[(String, f64)], span_s: u64) {
        accumulator.add_sample(
            rows.iter().map(|(name, value)| (name.as_str(), *value)),
            &roles(),
            Duration::from_millis(10),
            Duration::from_secs(span_s),
        );
    }

    #[test]
    fn instance_names_parse_with_underscored_engine_types() {
        assert_eq!(
            parse_gpu_engine_instance(
                "pid_1234_luid_0x00000000_0x0000D1A3_phys_0_eng_3_engtype_3D"
            ),
            Some(GpuEngineInstance {
                pid: 1234,
                adapter: IGPU,
                physical: 0,
                engine: 3,
                engine_type: "3D",
            })
        );
        assert_eq!(
            parse_gpu_engine_instance(&name(7, DGPU, 5, "Compute_0"))
                .map(|instance| instance.engine_type),
            Some("Compute_0")
        );
        for malformed in [
            "",
            "luid_0x0_0x1_phys_0_eng_0_engtype_3D",
            "pid_x_luid_0x0_0x1_phys_0_eng_0_engtype_3D",
            "pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_",
            "pid_1_luid__phys_0_eng_0_engtype_3D",
            "pid_1_luid_0x0_0x1_phys_0_engtype_3D",
        ] {
            assert_eq!(parse_gpu_engine_instance(malformed), None, "{malformed}");
        }
    }

    #[test]
    fn processes_sort_into_backend_app_compositor_and_other() {
        let roles = roles();
        assert_eq!(roles.role_of(10), GpuEngineRole::Backend);
        assert_eq!(roles.role_of(20), GpuEngineRole::App);
        assert_eq!(roles.role_of(30), GpuEngineRole::Compositor);
        assert_eq!(roles.role_of(40), GpuEngineRole::Other);
    }

    #[test]
    fn child_processes_count_with_the_backend_or_the_app_that_started_them() {
        // 20 is Electron's main process: it started the backend (10), its
        // GPU process (21) and a renderer (22), whose child is 23. The
        // backend started FFmpeg (11). 40 is unrelated, and 50/51 name each
        // other as parents (a reused pid) without hanging the walk.
        let processes = [
            (20, 1),
            (10, 20),
            (11, 10),
            (21, 20),
            (22, 20),
            (23, 22),
            (40, 1),
            (50, 51),
            (51, 50),
        ];
        let roles = GpuEngineProcessRoles::from_processes(10, Some(20), &processes, vec![30]);
        for pid in [10, 11] {
            assert_eq!(roles.role_of(pid), GpuEngineRole::Backend, "{pid}");
        }
        for pid in [20, 21, 22, 23] {
            assert_eq!(roles.role_of(pid), GpuEngineRole::App, "{pid}");
        }
        assert_eq!(roles.role_of(30), GpuEngineRole::Compositor);
        for pid in [40, 50, 51] {
            assert_eq!(roles.role_of(pid), GpuEngineRole::Other, "{pid}");
        }
        assert_eq!(process_tree(50, &processes, &[]), vec![50, 51]);

        // Without a known app only the backend's tree is named.
        let roles = GpuEngineProcessRoles::from_processes(10, None, &processes, Vec::new());
        assert_eq!(roles.role_of(11), GpuEngineRole::Backend);
        assert_eq!(roles.role_of(21), GpuEngineRole::Other);
    }

    #[test]
    fn every_role_in_a_sample_reads_the_same_physical_engine() {
        // The backend runs 70% on engine 0 and another process 75% on engine
        // 1: a per-role maximum would claim `all=75 backend=70 other=75`.
        let mut accumulator = GpuEngineAccumulator::default();
        add(
            &mut accumulator,
            &[
                (name(10, IGPU, 0, "3D"), 70.0),
                (name(40, IGPU, 1, "3D"), 75.0),
            ],
            5,
        );
        // The backend's use of engine 0 still names this adapter as its own.
        assert_eq!(
            accumulator.latest_line(),
            "sample=1 costMs=10.0 adapterBasis=backend; 3D all=75.0 other=75.0"
        );
        let summary = accumulator.summary();
        assert!(summary.contains(" adapterBasis=backend;"), "{summary}");
        assert!(
            summary.ends_with("; 3D all=75.0/75.0 other=75.0/75.0"),
            "{summary}"
        );
        assert!(!summary.contains("backend="), "{summary}");
    }

    #[test]
    fn the_backends_adapter_is_chosen_by_its_use_of_every_engine() {
        // The iGPU's busiest 3D engine is another process's, while the
        // backend works engine 0 hard; the backend barely touches the dGPU.
        let mut accumulator = GpuEngineAccumulator::default();
        add(
            &mut accumulator,
            &[
                (name(10, IGPU, 0, "3D"), 70.0),
                (name(40, IGPU, 1, "3D"), 75.0),
                (name(10, DGPU, 0, "3D"), 1.0),
            ],
            5,
        );
        assert_eq!(
            accumulator.latest_line(),
            "sample=1 costMs=10.0 adapterBasis=backend; 3D all=75.0 other=75.0"
        );
        let summary = accumulator.summary();
        assert!(summary.contains(" adapterBasis=backend;"), "{summary}");
        assert!(
            summary.ends_with("; 3D all=75.0/75.0 other=75.0/75.0"),
            "{summary}"
        );
        assert!(!summary.contains("1.0/1.0"), "{summary}");

        // The session's totals choose too: the dGPU wins only once the
        // backend has used it more than the iGPU over the whole take.
        add(&mut accumulator, &[(name(10, DGPU, 0, "3D"), 60.0)], 10);
        assert!(
            accumulator
                .latest_line()
                .ends_with("; 3D all=60.0 backend=60.0"),
            "{}",
            accumulator.latest_line()
        );
        let summary = accumulator.summary();
        assert!(
            summary.ends_with("; 3D all=37.5/75.0 other=37.5/75.0"),
            "{summary}"
        );
        add(&mut accumulator, &[(name(10, DGPU, 0, "3D"), 60.0)], 15);
        let summary = accumulator.summary();
        assert!(
            summary.ends_with("; 3D all=40.3/60.0 backend=40.3/60.0"),
            "{summary}"
        );
    }

    #[test]
    fn an_adapter_without_backend_use_is_named_as_the_busiest_not_the_backends() {
        let mut accumulator = GpuEngineAccumulator::default();
        add(&mut accumulator, &[(name(40, DGPU, 0, "3D"), 60.0)], 5);
        let summary = accumulator.summary();
        assert!(summary.contains(" adapterBasis=busiest;"), "{summary}");
        assert!(
            summary.contains("; no backend GPU use was seen: mean/peak % of each type's busiest engine on the busiest adapter;"),
            "{summary}"
        );
        assert!(
            !summary.contains("the adapter the backend used most"),
            "{summary}"
        );

        // Once the backend uses an adapter, that one is reported by name.
        add(
            &mut accumulator,
            &[
                (name(40, DGPU, 0, "3D"), 90.0),
                (name(10, IGPU, 0, "3D"), 5.0),
            ],
            10,
        );
        let summary = accumulator.summary();
        assert!(summary.contains(" adapterBasis=backend;"), "{summary}");
        assert!(
            summary.ends_with("; 3D all=2.5/5.0 backend=2.5/5.0"),
            "{summary}"
        );
    }

    #[test]
    fn a_read_is_recorded_and_its_log_line_returned_with_the_lock_released() {
        let accumulator = Mutex::new(GpuEngineAccumulator::default());
        let line = record_read(
            &accumulator,
            Ok(vec![(name(10, IGPU, 0, "3D"), 40.0)]),
            &roles(),
            Duration::from_millis(3),
            Duration::from_secs(5),
        );
        // The caller logs after the guard is gone: Stop can take it at once.
        assert!(accumulator.try_lock().is_ok());
        assert_eq!(
            line.as_deref(),
            Some("sample=1 costMs=3.0 adapterBasis=backend; 3D all=40.0 backend=40.0")
        );
        // Only every GPU_ENGINE_LOG_EVERY_SAMPLES-th read logs.
        let quiet = record_read(
            &accumulator,
            Ok(Vec::new()),
            &roles(),
            Duration::from_millis(3),
            Duration::from_secs(10),
        );
        assert_eq!(quiet, None);

        let first_failure = record_read(
            &accumulator,
            Err("PdhCollectQueryData failed".to_string()),
            &roles(),
            Duration::from_millis(3),
            Duration::from_secs(15),
        );
        assert_eq!(
            first_failure.as_deref(),
            Some("a sample failed: PdhCollectQueryData failed")
        );
        let second_failure = record_read(
            &accumulator,
            Err("PdhCollectQueryData failed".to_string()),
            &roles(),
            Duration::from_millis(3),
            Duration::from_secs(20),
        );
        assert_eq!(second_failure, None);
        assert!(accumulator.try_lock().is_ok());
        let accumulator = accumulator.into_inner().unwrap();
        assert_eq!(accumulator.samples, 2);
        assert_eq!(accumulator.failed_samples, 2);
    }

    #[test]
    fn summary_reports_the_backends_adapter_by_busiest_engine_without_names() {
        let mut accumulator = GpuEngineAccumulator::default();
        let first = [
            (name(10, IGPU, 0, "3D"), 30.0),
            (name(20, IGPU, 0, "3D"), 10.0),
            (name(30, IGPU, 0, "3D"), 20.0),
            (name(40, IGPU, 0, "3D"), 15.0),
            (name(41, IGPU, 0, "3D"), 5.0),
            // A second 3D engine: the busiest engine of a type counts.
            (name(10, IGPU, 1, "3D"), 2.0),
            (name(10, IGPU, 2, "VideoEncode"), 40.0),
            // The other adapter is busier overall but not the backend's.
            (name(50, DGPU, 0, "3D"), 99.0),
            ("not a GPU engine instance".to_string(), 50.0),
        ];
        accumulator.add_sample(
            first.iter().map(|(name, value)| (name.as_str(), *value)),
            &roles(),
            Duration::from_millis(12),
            Duration::from_secs(5),
        );
        let second = [
            (name(10, IGPU, 0, "3D"), 50.0),
            (name(30, IGPU, 0, "3D"), 70.0),
            (name(10, IGPU, 2, "VideoEncode"), 20.0),
            (name(41, IGPU, 0, "Copy"), 0.2),
        ];
        accumulator.add_sample(
            second.iter().map(|(name, value)| (name.as_str(), *value)),
            &roles(),
            Duration::from_millis(30),
            Duration::from_secs(10),
        );

        let summary = accumulator.summary();
        assert!(
            summary.starts_with(
                "gpuEngineUsage samples=2 failedSamples=0 spanS=10 intervalMs=5000 samplingCostMsP95=30.0 samplingCostMsMax=30.0 adapters=2 limitReached=false adapterBasis=backend;"
            ),
            "{summary}"
        );
        // 3D: sample 1 sums 80 on engine 0, sample 2 sums 120 and caps at 100.
        assert!(
            summary.contains(
                "; 3D all=90.0/100.0 backend=40.0/50.0 app=5.0/10.0 dwm=45.0/70.0 other=10.0/20.0;"
            ),
            "{summary}"
        );
        assert!(
            summary.ends_with("; VideoEncode all=30.0/40.0 backend=30.0/40.0"),
            "{summary}"
        );
        // Under the floor, and never a process name or the other adapter.
        assert!(!summary.contains("Copy"), "{summary}");
        assert!(!summary.contains("99.0"), "{summary}");
        assert!(!summary.contains("pid"), "{summary}");

        assert_eq!(
            accumulator.latest_line(),
            "sample=2 costMs=30.0 adapterBasis=backend; 3D all=100.0 backend=50.0 dwm=70.0; VideoEncode all=20.0 backend=20.0"
        );
    }

    #[test]
    fn summary_without_samples_names_the_reason() {
        let mut accumulator = GpuEngineAccumulator::default();
        assert_eq!(
            accumulator.summary(),
            "gpuEngineUsage samples=0 failedSamples=0: the take ended before the first sample"
        );
        accumulator.unavailable = Some("the GPU Engine counter could not be added".to_string());
        assert_eq!(
            accumulator.summary(),
            "gpuEngineUsage samples=0 failedSamples=0: the GPU Engine counter could not be added"
        );
    }

    #[test]
    fn failed_reads_count_and_keep_the_latest_reason() {
        let mut accumulator = GpuEngineAccumulator::default();
        accumulator.note_failed_sample(
            "PdhCollectQueryData failed with 0x800007D5".to_string(),
            Duration::from_millis(4),
            Duration::from_secs(5),
        );
        accumulator.add_sample(
            [(name(10, IGPU, 0, "3D").as_str(), 10.0)],
            &roles(),
            Duration::from_millis(8),
            Duration::from_secs(10),
        );
        let summary = accumulator.summary();
        assert!(
            summary.contains("samples=1 failedSamples=1 spanS=10"),
            "{summary}"
        );
        assert!(
            summary.contains("lastFailure=\"PdhCollectQueryData failed with 0x800007D5\""),
            "{summary}"
        );
        assert!(summary.contains("samplingCostMsMax=8.0"), "{summary}");
        assert!(
            summary.ends_with("; 3D all=10.0/10.0 backend=10.0/10.0"),
            "{summary}"
        );
    }

    #[test]
    fn sampling_cost_p95_ignores_one_slow_read_in_forty() {
        let mut accumulator = GpuEngineAccumulator::default();
        for _ in 0..39 {
            accumulator.note_cost(Duration::from_millis(10));
        }
        accumulator.note_cost(Duration::from_millis(200));
        assert_eq!(accumulator.cost_p95_micros(), 10_000);
        assert_eq!(accumulator.cost_max_micros, 200_000);
    }
}
