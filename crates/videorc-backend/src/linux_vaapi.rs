//! Linux VAAPI render-node policy (Plan 052).
//!
//! A multi-GPU Linux box can carry a render node whose driver hangs the whole
//! host when it is asked to encode (ogre's T2 MacBook Pro Radeon, 2026-09-24).
//! The backend must therefore never wander from node to node hoping one works.
//! This module owns the three rules that make probing safe:
//!
//! - an explicit pin (`VIDEORC_LINUX_VAAPI_DEVICE`) limits probing to one node;
//! - a crash-safe sentinel is written before each probe and removed after it
//!   returns, so a probe that never came back (the host hung) quarantines that
//!   node on the next start instead of being tried again; a probe that times
//!   out in-process quarantines its node on the spot; and
//! - the driver behind every node is listed in diagnostics so the evidence says
//!   which GPU encoded, without any driver blocklist in the product.
//!
//! The probe itself runs the session's real encode arguments at 1080p30 through
//! the bridge's own filter chain so a probe pass predicts a session pass.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::protocol::{LinuxRenderNodeDiagnostic, LinuxRenderNodeState, VideoSettings};

pub(crate) const DEVICE_PIN_ENV: &str = "VIDEORC_LINUX_VAAPI_DEVICE";
pub(crate) const QUARANTINE_DIRECTORY_NAME: &str = "linux-vaapi";
const PROBE_IN_PROGRESS_FILE: &str = "probe-in-progress.json";
const QUARANTINED_FILE: &str = "quarantined.json";
/// How many probes left their file behind since the computer started. A file
/// of its own: a probe that ends in an error removes its sentinel, and a
/// driver that fails one time and crashes the next must not start over.
const TRIES_FILE: &str = "tries.json";

/// Frames the real-args probe encodes: one keyframe interval at 30 fps is
/// enough to exercise rate control without stalling startup.
pub(crate) const PROBE_FRAMES: u32 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RenderNodeCandidate {
    pub(crate) path: PathBuf,
    pub(crate) driver: Option<String>,
    /// The PCI address behind the node (`0000:01:00.0`), the identity that
    /// survives a reboot. The node number does not: ogre has booted with its
    /// Intel and AMD nodes swapped (2026-10-20).
    pub(crate) device: Option<String>,
}

impl RenderNodeCandidate {
    pub(crate) fn node_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string()
    }

    pub(crate) fn report(
        &self,
        state: LinuxRenderNodeState,
        detail: Option<String>,
    ) -> LinuxRenderNodeDiagnostic {
        LinuxRenderNodeDiagnostic {
            node: self.node_name(),
            driver: self.driver.clone(),
            state,
            detail,
        }
    }

    pub(crate) fn describe(&self) -> String {
        format!(
            "{} ({})",
            self.node_name(),
            self.driver.as_deref().unwrap_or("driver unknown")
        )
    }
}

fn is_render_node_name(name: &str) -> bool {
    name.strip_prefix("renderD")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()))
}

/// `VIDEORC_LINUX_VAAPI_DEVICE`: unset or blank means automatic; otherwise it
/// must name a `/dev/dri/renderD*` node by absolute path. A bad value is a
/// typed startup error, never a silent fallback.
pub(crate) fn parse_device_pin(value: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let path = Path::new(value);
    // A Linux device path: a leading slash rather than `Path::is_absolute`,
    // which is false for `/dev/dri/...` on Windows test builds of this module.
    let node_ok = value.starts_with('/')
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_render_node_name);
    if !node_ok {
        return Err(format!(
            "{DEVICE_PIN_ENV} must name a /dev/dri/renderD* node by absolute path; got {value}"
        ));
    }
    Ok(Some(path.to_path_buf()))
}

/// The driver bound to a render node, read from sysfs
/// (`/sys/class/drm/<node>/device/driver` → `.../drivers/<name>`). `None`
/// when sysfs is unreadable; the node is still probed, the evidence just says
/// "driver unknown".
pub(crate) fn driver_for_node(sysfs_drm_directory: &Path, node_name: &str) -> Option<String> {
    let link = sysfs_drm_directory
        .join(node_name)
        .join("device")
        .join("driver");
    std::fs::read_link(link)
        .ok()?
        .file_name()?
        .to_str()
        .map(str::to_string)
}

/// The PCI address behind a render node, read from sysfs
/// (`/sys/class/drm/<node>/device` → `.../0000:01:00.0`). `None` when sysfs
/// is unreadable; the quarantine can then use the render node name.
pub(crate) fn device_for_node(sysfs_drm_directory: &Path, node_name: &str) -> Option<String> {
    let link = sysfs_drm_directory.join(node_name).join("device");
    std::fs::read_link(link)
        .ok()?
        .file_name()?
        .to_str()
        .map(str::to_string)
}

/// Sorted numbered render nodes with their drivers.
pub(crate) fn render_node_candidates(
    dri_directory: &Path,
    sysfs_drm_directory: &Path,
) -> Vec<RenderNodeCandidate> {
    let mut candidates = std::fs::read_dir(dri_directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            is_render_node_name(name).then(|| RenderNodeCandidate {
                path: entry.path(),
                driver: driver_for_node(sysfs_drm_directory, name),
                device: device_for_node(sysfs_drm_directory, name),
            })
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|a, b| a.path.cmp(&b.path));
    candidates
}

/// Stable material for the performance-check capability key. The previous
/// Linux identity was a constant (`platform=linux;windows-adapter-driver=not-
/// applicable`), so a poisoned `belowFloor` result never went stale across
/// GPU or driver changes (ogre, 2026-09-28).
pub(crate) fn linux_graphics_adapter_driver_identity(
    dri_directory: &Path,
    sysfs_drm_directory: &Path,
) -> String {
    let listed = render_node_candidates(dri_directory, sysfs_drm_directory)
        .into_iter()
        .map(|candidate| {
            format!(
                "{}={}",
                candidate.node_name(),
                candidate.driver.as_deref().unwrap_or("unknown")
            )
        })
        .collect::<Vec<_>>();
    if listed.is_empty() {
        return "linux-render-nodes=none".to_string();
    }
    format!("linux-render-nodes={}", listed.join(","))
}

/// Written before a probe starts; removed when the probe returns. If the file
/// survives a restart, the probe never returned and the node is quarantined.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ProbeSentinel {
    node: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    driver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<String>,
    ffmpeg_path: String,
    started_at_unix_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    process_start_ticks: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    probe_id: Option<u64>,
    /// The start of the computer it belongs to ([`ComputerStart::id`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    boot_id: Option<String>,
    /// 1, or 2 for the new try after one that was left behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tries: Option<u32>,
}

/// This start of the computer. A probe left behind by an earlier one may have
/// frozen it; one left behind by this one did not, only its engine ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComputerStart {
    id: String,
    at_unix_secs: u64,
}

impl ComputerStart {
    /// `None` where Linux does not say: a probe left behind is then never
    /// tried again.
    #[cfg(target_os = "linux")]
    pub(crate) fn current() -> Option<Self> {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        Self::read(&id, &stat)
    }

    #[cfg(any(target_os = "linux", test))]
    fn read(boot_id: &str, stat: &str) -> Option<Self> {
        let id = boot_id.trim();
        let at_unix_secs = stat
            .lines()
            .find_map(|line| line.strip_prefix("btime "))?
            .trim()
            .parse()
            .ok()?;
        (!id.is_empty()).then(|| Self {
            id: id.to_string(),
            at_unix_secs,
        })
    }

    /// Whether a probe that does not name its start began in this one.
    fn covers(&self, probe_started_at_unix_secs: u64) -> bool {
        (self.at_unix_secs.saturating_add(1)..=unix_now()).contains(&probe_started_at_unix_secs)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tries {
    boot_id: String,
    left_behind: u32,
}

static NEXT_PROBE_ID: AtomicU64 = AtomicU64::new(1);
static ACTIVE_PROBES: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(Mutex::default);

fn active_probes() -> std::sync::MutexGuard<'static, HashSet<u64>> {
    ACTIVE_PROBES.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(target_os = "linux")]
fn process_start_ticks(stat_path: &Path) -> Option<u64> {
    // comm (field 2) may contain spaces, ')' or non-UTF-8 bytes.
    let stat = std::fs::read(stat_path).ok()?;
    let end = stat.iter().rposition(|&byte| byte == b')')?;
    let mut fields = std::str::from_utf8(&stat[end + 1..])
        .ok()?
        .split_ascii_whitespace();
    if matches!(fields.next()?, "Z" | "X" | "x") {
        return None;
    }
    // The iterator now starts at field 4. starttime is field 22.
    fields.nth(18)?.parse().ok()
}

impl ProbeSentinel {
    fn is_active(&self) -> bool {
        if self.pid == Some(std::process::id()) {
            #[cfg(target_os = "linux")]
            if self.process_start_ticks != process_start_ticks(Path::new("/proc/self/stat")) {
                return false;
            }
            return self
                .probe_id
                .is_some_and(|id| active_probes().contains(&id));
        }
        #[cfg(target_os = "linux")]
        if let (Some(pid), Some(ticks)) = (self.pid, self.process_start_ticks) {
            return process_start_ticks(Path::new(&format!("/proc/{pid}/stat"))) == Some(ticks);
        }
        false
    }

    fn quarantine_entry(&self, timeout: Option<Duration>) -> QuarantineEntry {
        QuarantineEntry {
            node: self.node.clone(),
            driver: self.driver.clone(),
            device: self.device.clone(),
            ffmpeg_path: self.ffmpeg_path.clone(),
            probe_started_at_unix_secs: self.started_at_unix_secs,
            quarantined_at_unix_secs: unix_now(),
            timed_out_after_secs: timeout.map(|after| after.as_secs()),
            boot_id: self.boot_id.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuarantineEntry {
    pub(crate) node: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) driver: Option<String>,
    /// The PCI address the node had when it hung. Absent in entries written
    /// before plan 257 S5 and in ones planted by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) device: Option<String>,
    pub(crate) ffmpeg_path: String,
    pub(crate) probe_started_at_unix_secs: u64,
    pub(crate) quarantined_at_unix_secs: u64,
    /// Set when the probe was still running at its deadline and the backend
    /// quarantined the node itself; absent when a stale sentinel was adopted
    /// after the process died mid-probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timed_out_after_secs: Option<u64>,
    /// The start of the computer the probe belongs to. Absent in entries
    /// written before a probe could get a new try.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) boot_id: Option<String>,
}

impl QuarantineEntry {
    pub(crate) fn detail(&self) -> String {
        let outcome = match self.timed_out_after_secs {
            Some(secs) => format!("did not return within {secs} s"),
            None => "never returned".to_string(),
        };
        let mut seen_as = vec![self.node_name().to_string()];
        seen_as.extend(self.driver.clone());
        seen_as.extend(self.device.as_ref().map(|device| format!("PCI {device}")));
        format!(
            "quarantined: a VAAPI probe of this GPU (then {}) started at unix {} and {outcome} (delete {} under the app data directory, or pin the node with {}, to try it again)",
            seen_as.join(", "),
            self.probe_started_at_unix_secs,
            QUARANTINED_FILE,
            DEVICE_PIN_ENV
        )
    }

    /// The bare node name (`renderD129`). The backend writes the bare name,
    /// but an entry planted by hand after a host hang may name the node by
    /// path (`/dev/dri/renderD129`, the form the pin takes); ignoring it
    /// probed the node that hung the host again.
    fn node_name(&self) -> &str {
        Path::new(&self.node)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.node)
    }

    /// Probe order and live backgrounds check one candidate at a time. Keep
    /// their conservative driver fallback when either PCI address is missing
    /// so a legacy entry can still protect a GPU whose render node moved.
    pub(crate) fn matches(&self, candidate: &RenderNodeCandidate) -> bool {
        self.matches_identity(candidate)
            || ((self.device.is_none() || candidate.device.is_none())
                && self.driver.is_some()
                && self.driver == candidate.driver)
    }

    fn matches_identity(&self, candidate: &RenderNodeCandidate) -> bool {
        same_gpu(
            (
                self.node_name(),
                self.driver.as_deref(),
                self.device.as_deref(),
            ),
            (
                candidate.node_name().as_str(),
                candidate.driver.as_deref(),
                candidate.device.as_deref(),
            ),
        )
    }

    /// Whether `newer` makes this entry redundant: the same PCI address, or
    /// (neither knowing one) the same node and driver. Keep older entries
    /// whose identity cannot be confirmed from the newer entry.
    fn superseded_by(&self, newer: &QuarantineEntry) -> bool {
        match (self.device.as_deref(), newer.device.as_deref()) {
            (Some(old), Some(new)) => old == new,
            (None, None) => self.node_name() == newer.node_name() && self.driver == newer.driver,
            _ => false,
        }
    }
}

/// `(node name, driver, PCI address)` of two sightings of a GPU: the most
/// stable identity both sides carry decides.
fn same_gpu(
    (node_a, driver_a, device_a): (&str, Option<&str>, Option<&str>),
    (node_b, driver_b, device_b): (&str, Option<&str>, Option<&str>),
) -> bool {
    if let (Some(a), Some(b)) = (device_a, device_b) {
        return a == b;
    }
    node_a == node_b && !matches!((driver_a, driver_b), (Some(a), Some(b)) if a != b)
}

/// Write via a sibling temp file and rename so a crash mid-write never leaves
/// a half-written sentinel or list (a truncated sentinel would read as "no
/// probe in progress" and forfeit the quarantine).
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    std::fs::write(&temp, bytes)?;
    let result = crate::atomic_file::replace_file(&temp, path);
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// [`write_atomic`], and on the disk when it returns: a computer that freezes
/// a moment later still has it.
fn write_to_disk(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let temp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    let result = std::fs::File::create(&temp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| crate::atomic_file::replace_file(&temp, path))
        .and_then(|()| sync_directory_of(path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn sync_directory_of(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(directory) = path.parent() {
        std::fs::File::open(directory)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

fn read_quarantined(path: &Path) -> Vec<QuarantineEntry> {
    std::fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Vec<QuarantineEntry>>(&raw).ok())
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub(crate) struct ProbeQuarantine {
    directory: PathBuf,
    /// The machine's own list (`~/.videorc/linux-vaapi`), read but never
    /// written by an isolated profile. A host hang is a fact about the
    /// hardware, not the profile: before plan 257 S5 a fresh smoke profile
    /// started with an empty list and, with no pin, would probe the node the
    /// machine had already quarantined.
    machine_directory: Option<PathBuf>,
    /// Set where a probe this start of the computer left behind gets one new
    /// try ([`Self::with_a_new_try`]).
    computer_start: Option<ComputerStart>,
}

impl ProbeQuarantine {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            machine_directory: None,
            computer_start: None,
        }
    }

    /// A probe left behind since the computer started gets one new try before
    /// its node is quarantined. Only for a probe that runs with time limits
    /// on a thread of its own: it can end the engine, never hold it up.
    pub(crate) fn with_a_new_try(mut self, start: Option<ComputerStart>) -> Self {
        self.computer_start = start;
        self
    }

    /// The quarantine the backend uses: this profile's list, plus the
    /// machine's when the profile is isolated.
    pub(crate) fn for_this_profile() -> Self {
        let directory = Self::default_directory();
        let machine_directory = Self::machine_directory().filter(|machine| *machine != directory);
        Self {
            directory,
            machine_directory,
            computer_start: None,
        }
    }

    /// Where the un-isolated profile keeps its list. A unit test never reads
    /// it.
    fn machine_directory() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        Some(directory_beside(
            &crate::storage::platform_default_database_path(),
        ))
    }

    /// Beside the database, so smokes with an isolated
    /// `VIDEORC_DATABASE_PATH` never write the owner's quarantine (they read
    /// it through [`Self::for_this_profile`]).
    pub(crate) fn default_directory() -> PathBuf {
        // A unit test that resolves the encoder without isolating the
        // database must never read or write the developer's real quarantine
        // (the secret store makes the same promise, #974): `cargo test` on
        // the Arch T2 box quarantined its healthy Intel node (#1027).
        #[cfg(test)]
        if std::env::var_os("VIDEORC_DATABASE_PATH").is_none() {
            return unit_test_directory();
        }
        directory_beside(&crate::storage::default_database_path())
    }

    fn sentinel_path(&self) -> PathBuf {
        self.directory.join(PROBE_IN_PROGRESS_FILE)
    }

    fn quarantined_path(&self) -> PathBuf {
        self.directory.join(QUARANTINED_FILE)
    }

    // Serialize the read/compare/unlink with every writer, including other
    // Linux processes. The directory inode stays put across atomic renames.
    #[cfg(target_os = "linux")]
    fn lock_directory(&self) -> std::io::Result<std::fs::File> {
        let directory = std::fs::File::open(&self.directory)?;
        directory.lock()?;
        Ok(directory)
    }

    #[cfg(not(target_os = "linux"))]
    fn lock_directory(&self) -> std::io::Result<std::sync::MutexGuard<'static, ()>> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock()
            .map_err(|_| std::io::Error::other("probe directory lock poisoned"))
    }

    fn read_sentinel(&self) -> std::io::Result<Option<ProbeSentinel>> {
        let sentinel_path = self.sentinel_path();
        let raw = match std::fs::read(&sentinel_path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        serde_json::from_slice(&raw).map(Some).map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "unreadable probe sentinel {}: {error}",
                    sentinel_path.display()
                ),
            )
        })
    }

    fn read_abandoned_probe(&self) -> std::io::Result<Option<QuarantineEntry>> {
        Ok(self
            .read_sentinel()?
            .filter(|pending| !pending.is_active())
            .map(|pending| pending.quarantine_entry(None)))
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn abandoned_pending_probe(&self) -> Option<QuarantineEntry> {
        #[cfg(target_os = "linux")]
        let _guard = {
            let directory = std::fs::File::open(&self.directory).ok()?;
            directory.lock_shared().ok()?;
            directory
        };
        #[cfg(not(target_os = "linux"))]
        let _guard = self.lock_directory().ok()?;
        self.read_abandoned_probe().ok().flatten()
    }

    /// A sentinel left over from a previous process means that process died
    /// mid-probe without running destructors: the host hung or was rebooted,
    /// or the backend was killed or aborted. Move the node into the
    /// quarantine list and report it. (A probe future dropped in-process
    /// clears its own sentinel, see [`ArmedProbe`].)
    pub(crate) fn adopt_stale_sentinel(&self) -> std::io::Result<Option<QuarantineEntry>> {
        let _guard = match self.lock_directory() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if let Some(start) = &self.computer_start {
            self.release_entries_of(start)?;
        }
        let Some(pending) = self.read_sentinel()?.filter(|probe| !probe.is_active()) else {
            return Ok(None);
        };
        if let Some(start) = &self.computer_start
            && self.earns_a_new_try(&pending, start)
        {
            // In this order: the new try is counted before it can begin.
            self.note_one_left_behind(start)?;
            std::fs::remove_file(self.sentinel_path())?;
            return Ok(None);
        }
        let entry = pending.quarantine_entry(None);
        self.add_quarantined(entry.clone())?;
        std::fs::remove_file(self.sentinel_path())?;
        Ok(Some(entry))
    }

    fn earns_a_new_try(&self, left: &ProbeSentinel, start: &ComputerStart) -> bool {
        left.tries.unwrap_or(1) < 2
            && self.left_behind_since(start) == 0
            && match &left.boot_id {
                Some(boot_id) => *boot_id == start.id,
                None => start.covers(left.started_at_unix_secs),
            }
    }

    /// Entries of a version that knew no new try, from this start of the
    /// computer: they get the one a probe left behind gets now.
    fn release_entries_of(&self, start: &ComputerStart) -> std::io::Result<()> {
        let mut entries = read_quarantined(&self.quarantined_path());
        let listed = entries.len();
        entries.retain(|entry| {
            entry.boot_id.is_some()
                || entry.timed_out_after_secs.is_some()
                || !start.covers(entry.probe_started_at_unix_secs)
        });
        if entries.len() == listed || self.left_behind_since(start) > 0 {
            return Ok(());
        }
        self.note_one_left_behind(start)?;
        self.write_quarantined(&entries)
    }

    /// The user asks for the chip again: every entry of this list goes, and
    /// the next probe is the one new try. Returns what went, for
    /// [`Self::put_back`].
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn release_all(&self) -> std::io::Result<Vec<QuarantineEntry>> {
        let _guard = match self.lock_directory() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            result => result?,
        };
        let entries = read_quarantined(&self.quarantined_path());
        if entries.is_empty() {
            return Ok(entries);
        }
        if let Some(start) = &self.computer_start {
            self.note_one_left_behind(start)?;
        }
        self.write_quarantined(&[])?;
        Ok(entries)
    }

    /// The new try the user asked for went wrong: locked out as before.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn put_back(&self, entries: Vec<QuarantineEntry>) -> std::io::Result<()> {
        let _guard = self.lock_directory()?;
        for entry in entries {
            self.add_quarantined(entry)?;
        }
        Ok(())
    }

    /// A list that is there and cannot be read counts as used up.
    fn left_behind_since(&self, start: &ComputerStart) -> u32 {
        match std::fs::read(self.directory.join(TRIES_FILE)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(_) => 1,
            Ok(raw) => match serde_json::from_slice::<Tries>(&raw) {
                Ok(tries) if tries.boot_id == start.id => tries.left_behind,
                Ok(_) => 0,
                Err(_) => 1,
            },
        }
    }

    fn note_one_left_behind(&self, start: &ComputerStart) -> std::io::Result<()> {
        let tries = Tries {
            boot_id: start.id.clone(),
            left_behind: 1,
        };
        write_to_disk(
            &self.directory.join(TRIES_FILE),
            &serde_json::to_vec_pretty(&tries)?,
        )
    }

    fn add_quarantined(&self, entry: QuarantineEntry) -> std::io::Result<()> {
        let mut entries = read_quarantined(&self.quarantined_path());
        entries.retain(|existing| !existing.superseded_by(&entry));
        entries.push(entry);
        self.write_quarantined(&entries)
    }

    /// This profile's list, then every entry of the machine's (when this
    /// profile is isolated); a node is out if any entry matches it. Missing
    /// or unreadable lists read as empty; an unreadable list of this
    /// profile's is replaced the next time a node is quarantined.
    pub(crate) fn quarantined(&self) -> Vec<QuarantineEntry> {
        let mut entries = read_quarantined(&self.quarantined_path());
        if let Some(machine) = &self.machine_directory {
            entries.extend(read_quarantined(&machine.join(QUARANTINED_FILE)));
        }
        entries
    }

    fn write_quarantined(&self, entries: &[QuarantineEntry]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        let json = serde_json::to_vec_pretty(entries)?;
        // A list with a new try is on disk before the file of the probe goes.
        match &self.computer_start {
            Some(_) => write_to_disk(&self.quarantined_path(), &json),
            None => write_atomic(&self.quarantined_path(), &json),
        }
    }

    /// Arm the sentinel for one node. If this fails the caller must not probe:
    /// a probe without a sentinel could hang the host with nothing remembered.
    pub(crate) fn begin_probe(
        &self,
        candidate: &RenderNodeCandidate,
        ffmpeg_path: &str,
    ) -> std::io::Result<ArmedProbe<'_>> {
        std::fs::create_dir_all(&self.directory)?;
        let _guard = self.lock_directory()?;
        if let Some(pending) = self.read_sentinel()? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!(
                    "probe sentinel is already armed for {} (active={})",
                    pending.node,
                    pending.is_active()
                ),
            ));
        }
        let probe_id = NEXT_PROBE_ID.fetch_add(1, Ordering::Relaxed);
        let sentinel = ProbeSentinel {
            pid: Some(std::process::id()),
            #[cfg(target_os = "linux")]
            process_start_ticks: process_start_ticks(Path::new("/proc/self/stat")),
            #[cfg(not(target_os = "linux"))]
            process_start_ticks: None,
            probe_id: Some(probe_id),
            node: candidate.node_name(),
            driver: candidate.driver.clone(),
            device: candidate.device.clone(),
            ffmpeg_path: ffmpeg_path.to_string(),
            started_at_unix_secs: unix_now(),
            boot_id: self.computer_start.as_ref().map(|start| start.id.clone()),
            tries: self
                .computer_start
                .as_ref()
                .map(|start| self.left_behind_since(start) + 1),
        };
        let json = serde_json::to_vec_pretty(&sentinel)?;
        match self.computer_start {
            Some(_) => write_to_disk(&self.sentinel_path(), &json)?,
            None => write_atomic(&self.sentinel_path(), &json)?,
        }
        active_probes().insert(probe_id);
        Ok(ArmedProbe {
            quarantine: self,
            sentinel,
            disarmed: false,
        })
    }

    fn remove_sentinel(&self, owner: &ProbeSentinel) -> std::io::Result<()> {
        if self.read_sentinel()?.is_some_and(|pending| {
            pending.pid == owner.pid
                && pending.process_start_ticks == owner.process_start_ticks
                && pending.probe_id == owner.probe_id
        }) {
            let path = self.sentinel_path();
            std::fs::remove_file(&path)?;
            if self.computer_start.is_some() {
                // It was put on the disk, so its end has to get there too: a
                // power cut must not bring it back. Nobody waits for that.
                let _ = std::thread::Builder::new()
                    .name("probe-cleared".into())
                    .spawn(move || sync_directory_of(&path));
            }
        }
        Ok(())
    }
}

/// The sentinel armed for one probe, held for as long as the probe runs.
///
/// Two ways a probe can end without returning look alike from the outside
/// and must not be treated alike:
///
/// - The future was dropped in-process (a test runtime ended, a `timeout`
///   around the session start fired, the runtime shut down at quit). This
///   process is still running Rust code, so the GPU did not take the host
///   down; `Drop` clears the sentinel and the node is simply unproven. Any
///   FFmpeg still running is killed by its own `kill_on_drop`.
/// - The process died without running destructors (the host hung or was
///   rebooted, the backend was SIGKILLed or aborted). No `Drop` runs, the
///   sentinel survives, and the next start adopts it as a quarantine: that
///   is the hang the sentinel exists for.
///
/// A probe that is still running at its deadline is the hang seen from
/// inside the process: [`ArmedProbe::quarantine_timed_out`] writes the
/// quarantine entry before the sentinel is cleared, so a crash between the
/// two still leaves the node remembered.
#[must_use = "dropping the armed probe clears its sentinel"]
pub(crate) struct ArmedProbe<'a> {
    quarantine: &'a ProbeQuarantine,
    sentinel: ProbeSentinel,
    disarmed: bool,
}

impl ArmedProbe<'_> {
    /// The probe returned (pass or reject): the sentinel no longer means a
    /// hang.
    pub(crate) fn finish(mut self) -> std::io::Result<()> {
        self.disarm(None)
    }

    /// The probe was still running `after` its start: quarantine the node
    /// now, then clear the sentinel. The entry carries the deadline so the
    /// diagnostics say "did not return within 20 s" rather than "never
    /// returned".
    pub(crate) fn quarantine_timed_out(
        mut self,
        after: Duration,
    ) -> std::io::Result<QuarantineEntry> {
        let entry = self.sentinel.quarantine_entry(Some(after));
        self.disarm(Some(entry.clone()))?;
        Ok(entry)
    }

    fn disarm(&mut self, entry: Option<QuarantineEntry>) -> std::io::Result<()> {
        let _guard = self.quarantine.lock_directory()?;
        if let Some(entry) = entry {
            self.quarantine.add_quarantined(entry)?;
        }
        self.disarmed = true;
        self.quarantine.remove_sentinel(&self.sentinel)
    }
}

impl Drop for ArmedProbe<'_> {
    fn drop(&mut self) {
        if !self.disarmed {
            // Best effort: the next start adopts a sentinel we could not clear.
            let _ = self.disarm(None);
        }
        if let Some(id) = self.sentinel.probe_id {
            active_probes().remove(&id);
        }
    }
}

/// `<database directory>/linux-vaapi`.
fn directory_beside(database: &Path) -> PathBuf {
    database
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(QUARANTINE_DIRECTORY_NAME)
}

/// One throwaway quarantine per test process, outside every real profile.
#[cfg(test)]
fn unit_test_directory() -> PathBuf {
    std::env::temp_dir()
        .join(format!(
            "videorc-unit-test-linux-vaapi-{}",
            std::process::id()
        ))
        .join(QUARANTINE_DIRECTORY_NAME)
}

/// Which nodes get probed, and the diagnostics rows for the ones that do not.
/// A pin narrows probing to that one node and overrides its quarantine (the
/// operator asked for it by name); without a pin, quarantined nodes are never
/// touched.
pub(crate) fn plan_probe_order(
    candidates: &[RenderNodeCandidate],
    pin: Option<&Path>,
    quarantined: &[QuarantineEntry],
) -> Result<(Vec<RenderNodeCandidate>, Vec<LinuxRenderNodeDiagnostic>), String> {
    let mut to_probe = Vec::new();
    let mut reports = Vec::new();
    if let Some(pin) = pin {
        let Some(pinned) = candidates.iter().find(|candidate| candidate.path == pin) else {
            return Err(format!(
                "{DEVICE_PIN_ENV} names {}, which is not a render node on this machine (available: {})",
                pin.display(),
                if candidates.is_empty() {
                    "none".to_string()
                } else {
                    candidates
                        .iter()
                        .map(RenderNodeCandidate::describe)
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ));
        };
        for candidate in candidates {
            if candidate.path == pin {
                continue;
            }
            reports.push(candidate.report(
                LinuxRenderNodeState::Skipped,
                Some(format!("not the node pinned by {DEVICE_PIN_ENV}")),
            ));
        }
        to_probe.push(pinned.clone());
        return Ok((to_probe, reports));
    }
    for candidate in candidates {
        if let Some(entry) = quarantined.iter().find(|entry| entry.matches(candidate)) {
            reports.push(candidate.report(LinuxRenderNodeState::Quarantined, Some(entry.detail())));
            continue;
        }
        to_probe.push(candidate.clone());
    }
    Ok((to_probe, reports))
}

/// The profile the probe encodes. 1080p30 at the tutorial bitrate is the
/// contract the L1.5 acceptance measures.
pub(crate) fn probe_video_settings() -> VideoSettings {
    VideoSettings {
        preset: crate::protocol::VideoPreset::Tutorial1080p30,
        width: 1920,
        height: 1080,
        fps: 30,
        bitrate_kbps: 8000,
    }
}

/// The bridge feeds RGBA raw frames, stamps BT.709 video-range on them and
/// converts to NV12 before `hwupload`
/// (`bridge_recording_video_filter_for_encoder`); the probe mirrors that
/// exactly so the driver sees the same upload path a session uses.
pub(crate) fn probe_filter(video: &VideoSettings) -> String {
    format!(
        "setpts=PTS-STARTPTS,fps={},setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv,format=nv12,hwupload",
        video.fps.max(1)
    )
}

/// FFmpeg arguments for a real-args VAAPI probe. `encode_args` are the
/// session's own H.264 arguments for the VAAPI platform, appended verbatim.
pub(crate) fn probe_args(
    device: &Path,
    video: &VideoSettings,
    encode_args: &[String],
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-vaapi_device".to_string(),
        device.display().to_string(),
        "-f".to_string(),
        "lavfi".to_string(),
        "-i".to_string(),
        format!(
            "color=c=black:s={}x{}:r={},format=rgba",
            video.width,
            video.height,
            video.fps.max(1)
        ),
        "-vf".to_string(),
        probe_filter(video),
        "-frames:v".to_string(),
        PROBE_FRAMES.to_string(),
        "-an".to_string(),
    ];
    args.extend(encode_args.iter().cloned());
    args.extend(["-f".to_string(), "null".to_string(), "-".to_string()]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn fixture_directory(label: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("videorc-linux-vaapi-{label}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).expect("create fixture directory");
        directory
    }

    fn candidate(node: &str, driver: Option<&str>) -> RenderNodeCandidate {
        RenderNodeCandidate {
            path: PathBuf::from("/dev/dri").join(node),
            driver: driver.map(str::to_string),
            device: None,
        }
    }

    #[test]
    fn the_quarantine_directory_sits_beside_the_database() {
        let directory = directory_beside(Path::new("/profile/videorc.sqlite3"));
        assert_eq!(directory, PathBuf::from("/profile/linux-vaapi"));
        assert_eq!(
            directory.file_name().and_then(|name| name.to_str()),
            Some(QUARANTINE_DIRECTORY_NAME)
        );
    }

    #[test]
    fn a_unit_test_never_sees_the_real_quarantine() {
        let directory = ProbeQuarantine::default_directory();
        let database = crate::storage::default_database_path();
        if std::env::var_os("VIDEORC_DATABASE_PATH").is_some() {
            // The test run isolated its database by hand; the quarantine
            // follows it.
            assert_eq!(directory, directory_beside(&database));
            return;
        }
        assert_eq!(directory, unit_test_directory());
        assert!(directory.starts_with(std::env::temp_dir()));
        assert_ne!(directory, directory_beside(&database));
    }

    #[test]
    fn device_pin_is_optional_and_must_name_a_render_node() {
        assert_eq!(parse_device_pin(None), Ok(None));
        assert_eq!(parse_device_pin(Some("  ")), Ok(None));
        assert_eq!(
            parse_device_pin(Some("/dev/dri/renderD128")),
            Ok(Some(PathBuf::from("/dev/dri/renderD128")))
        );
        assert!(parse_device_pin(Some("renderD128")).is_err());
        assert!(parse_device_pin(Some("/dev/dri/card0")).is_err());
        assert!(parse_device_pin(Some("/dev/dri/renderD")).is_err());
    }

    // The sysfs driver link is a symlink; Windows test builds of this module
    // (it is cfg(test) everywhere) have no std::os::unix.
    #[cfg(unix)]
    #[test]
    fn candidates_list_numbered_render_nodes_with_their_sysfs_driver() {
        let dri = fixture_directory("dri");
        let sysfs = fixture_directory("sysfs");
        for name in ["renderD129", "card0", "renderD128", "renderDnope"] {
            std::fs::File::create(dri.join(name)).expect("create render-node fixture");
        }
        // sysfs: renderD128/device -> .../0000:00:02.0, whose driver link
        // names i915.
        let drivers = sysfs.join("drivers");
        std::fs::create_dir_all(drivers.join("i915")).expect("create driver dir");
        let pci = sysfs.join("devices").join("0000:00:02.0");
        std::fs::create_dir_all(&pci).expect("pci device dir");
        std::fs::create_dir_all(sysfs.join("renderD128")).expect("node dir");
        std::os::unix::fs::symlink(&pci, sysfs.join("renderD128").join("device"))
            .expect("device symlink");
        std::os::unix::fs::symlink(drivers.join("i915"), pci.join("driver"))
            .expect("driver symlink");

        let candidates = render_node_candidates(&dri, &sysfs);
        assert_eq!(
            candidates,
            vec![
                RenderNodeCandidate {
                    path: dri.join("renderD128"),
                    driver: Some("i915".to_string()),
                    device: Some("0000:00:02.0".to_string()),
                },
                RenderNodeCandidate {
                    path: dri.join("renderD129"),
                    driver: None,
                    device: None,
                },
            ]
        );
        assert_eq!(candidates[0].describe(), "renderD128 (i915)");
        assert_eq!(candidates[1].describe(), "renderD129 (driver unknown)");
        assert_eq!(
            linux_graphics_adapter_driver_identity(&dri, &sysfs),
            "linux-render-nodes=renderD128=i915,renderD129=unknown"
        );

        std::fs::remove_dir_all(dri).ok();
        std::fs::remove_dir_all(sysfs).ok();
    }

    #[test]
    fn linux_gpu_identity_is_none_when_there_are_no_render_nodes() {
        let dri = fixture_directory("empty-dri");
        let sysfs = fixture_directory("empty-sysfs");
        assert_eq!(
            linux_graphics_adapter_driver_identity(&dri, &sysfs),
            "linux-render-nodes=none"
        );
        std::fs::remove_dir_all(dri).ok();
        std::fs::remove_dir_all(sysfs).ok();
    }

    #[test]
    fn a_leftover_sentinel_quarantines_that_node_and_only_that_node() {
        let directory = fixture_directory("quarantine");
        let quarantine = ProbeQuarantine::new(directory.clone());
        let amd = candidate("renderD129", Some("amdgpu"));
        let intel = candidate("renderD128", Some("i915"));

        assert_eq!(
            quarantine.adopt_stale_sentinel().expect("no sentinel"),
            None
        );
        assert!(quarantine.quarantined().is_empty());

        // A legacy sentinel has no owner fields.
        std::fs::write(quarantine.sentinel_path(),
            r#"{"node":"renderD129","driver":"amdgpu","ffmpegPath":"/opt/ffmpeg","startedAtUnixSecs":1}"#
        ).unwrap();
        let adopted = quarantine
            .adopt_stale_sentinel()
            .expect("adopt the sentinel")
            .expect("a stale sentinel is a quarantine");
        assert_eq!(adopted.node, "renderD129");
        assert_eq!(adopted.driver.as_deref(), Some("amdgpu"));
        assert_eq!(adopted.ffmpeg_path, "/opt/ffmpeg");
        assert!(!directory.join(PROBE_IN_PROGRESS_FILE).exists());
        assert_eq!(quarantine.quarantined(), vec![adopted.clone()]);
        // Adopting again is a no-op.
        assert_eq!(
            quarantine.adopt_stale_sentinel().expect("no sentinel"),
            None
        );

        let (to_probe, reports) = plan_probe_order(
            &[intel.clone(), amd.clone()],
            None,
            &quarantine.quarantined(),
        )
        .expect("plan");
        assert_eq!(to_probe, vec![intel.clone()]);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].node, "renderD129");
        assert_eq!(reports[0].state, LinuxRenderNodeState::Quarantined);
        assert!(
            reports[0]
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("never returned"))
        );

        // A probe that returns leaves nothing behind.
        quarantine
            .begin_probe(&intel, "/opt/ffmpeg")
            .expect("arm")
            .finish()
            .expect("disarm");
        assert_eq!(
            quarantine.adopt_stale_sentinel().expect("no sentinel"),
            None
        );

        std::fs::remove_dir_all(directory).ok();
    }

    /// The engine starts and finds what the last one left behind.
    fn next_start(directory: &Path, start: &ComputerStart) -> (ProbeQuarantine, bool) {
        let quarantine =
            ProbeQuarantine::new(directory.to_path_buf()).with_a_new_try(Some(start.clone()));
        let locked_out = quarantine.adopt_stale_sentinel().unwrap().is_some()
            || !quarantine.quarantined().is_empty();
        (quarantine, locked_out)
    }

    /// Begin a probe, and end the engine before it is over.
    fn killed_during_a_probe(quarantine: &ProbeQuarantine) -> ProbeSentinel {
        let node = candidate("renderD128", Some("amdgpu"));
        let probe = quarantine.begin_probe(&node, "gles").unwrap();
        let left = std::fs::read(quarantine.sentinel_path()).unwrap();
        drop(probe);
        std::fs::write(quarantine.sentinel_path(), &left).unwrap();
        serde_json::from_slice(&left).unwrap()
    }

    fn computer_start(id: &str, at_unix_secs: u64) -> ComputerStart {
        ComputerStart {
            id: id.into(),
            at_unix_secs,
        }
    }

    #[test]
    fn an_engine_that_ends_during_a_probe_gets_one_new_try_and_no_more() {
        let directory = fixture_directory("new-try");
        let today = computer_start("today", unix_now() - 3_600);

        let (first, locked_out) = next_start(&directory, &today);
        assert!(!locked_out);
        let left = killed_during_a_probe(&first);
        assert_eq!(
            (left.boot_id.as_deref(), left.tries),
            (Some("today"), Some(1))
        );

        let (second, locked_out) = next_start(&directory, &today);
        assert!(!locked_out, "the computer did not freeze: one new try");
        let left = killed_during_a_probe(&second);
        assert_eq!(left.tries, Some(2));

        for _ in 0..3 {
            let (_, locked_out) = next_start(&directory, &today);
            assert!(locked_out, "a driver that ends the engine makes no loop");
        }
        // Not after the computer starts again either.
        let tomorrow = computer_start("tomorrow", unix_now() - 60);
        assert!(next_start(&directory, &tomorrow).1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_new_try_that_fails_without_ending_the_engine_is_still_the_only_one() {
        let directory = fixture_directory("new-try-error");
        let today = computer_start("today", unix_now() - 3_600);
        killed_during_a_probe(&next_start(&directory, &today).0);

        // The driver says no this time, and ends the engine the next.
        let (again, locked_out) = next_start(&directory, &today);
        assert!(!locked_out);
        let node = candidate("renderD128", Some("amdgpu"));
        drop(again.begin_probe(&node, "gles").unwrap());
        assert!(!again.sentinel_path().exists());
        killed_during_a_probe(&again);
        assert!(next_start(&directory, &today).1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_probe_from_before_the_computer_started_locks_the_chip_out() {
        let directory = fixture_directory("other-start");
        let yesterday = computer_start("yesterday", unix_now() - 90_000);
        killed_during_a_probe(&next_start(&directory, &yesterday).0);
        let today = computer_start("today", unix_now() - 60);
        assert!(next_start(&directory, &today).1, "it may have frozen");
        assert!(next_start(&directory, &today).1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_file_without_a_note_counts_by_the_time_it_was_written() {
        let now = unix_now();
        let today = computer_start("today", now - 3_600);
        for (written_at, stays_locked) in [
            (now - 7_200, true),
            (now - 3_600, true),
            (now - 60, false),
            // A clock that was wrong proves nothing.
            (now + 7_200, true),
        ] {
            // The probe's own file, and the list 0.40 made of one.
            for (name, text) in [
                (
                    PROBE_IN_PROGRESS_FILE,
                    format!(
                        r#"{{"node":"renderD128","ffmpegPath":"gles","startedAtUnixSecs":{written_at}}}"#
                    ),
                ),
                (
                    QUARANTINED_FILE,
                    format!(
                        r#"[{{"node":"renderD128","ffmpegPath":"gles","probeStartedAtUnixSecs":{written_at},"quarantinedAtUnixSecs":{written_at}}}]"#
                    ),
                ),
            ] {
                let directory = fixture_directory("no-note");
                std::fs::write(directory.join(name), text).unwrap();
                let (quarantine, locked_out) = next_start(&directory, &today);
                assert_eq!(locked_out, stays_locked, "{name} at {written_at}");
                if !locked_out {
                    assert_eq!(killed_during_a_probe(&quarantine).tries, Some(2));
                    assert!(next_start(&directory, &today).1);
                }
                std::fs::remove_dir_all(directory).unwrap();
            }
        }
    }

    #[test]
    fn asking_for_the_chip_again_gives_one_try() {
        let directory = fixture_directory("asked");
        let today = computer_start("today", unix_now() - 60);
        let none = next_start(&directory, &today).0.release_all().unwrap();
        assert!(none.is_empty());
        std::fs::write(
            directory.join(PROBE_IN_PROGRESS_FILE),
            r#"{"node":"renderD128","ffmpegPath":"gles","startedAtUnixSecs":1}"#,
        )
        .unwrap();
        let (quarantine, locked_out) = next_start(&directory, &today);
        assert!(locked_out);
        // A try that fails while the engine lives: as if nobody had asked.
        let released = quarantine.release_all().unwrap();
        assert_eq!(released.len(), 1);
        assert!(!next_start(&directory, &today).1);
        quarantine.put_back(released).unwrap();
        let (quarantine, locked_out) = next_start(&directory, &today);
        assert!(locked_out);
        // One that takes the engine with it.
        assert_eq!(quarantine.release_all().unwrap().len(), 1);
        let (quarantine, locked_out) = next_start(&directory, &today);
        assert!(!locked_out);
        killed_during_a_probe(&quarantine);
        assert!(next_start(&directory, &today).1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn other_probes_keep_their_rule_and_their_file() {
        let directory = fixture_directory("no-new-try");
        let quarantine = ProbeQuarantine::new(directory.clone());
        let left = killed_during_a_probe(&quarantine);
        assert_eq!((left.boot_id, left.tries), (None, None));
        assert!(quarantine.adopt_stale_sentinel().unwrap().is_some());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_computer_start_is_read_from_linux() {
        let read = ComputerStart::read("2f61-ab\n", "cpu 1 2\nbtime 1797492243\nprocesses 7\n");
        assert_eq!(read, Some(computer_start("2f61-ab", 1_797_492_243)));
        assert_eq!(ComputerStart::read("\n", "btime 5\n"), None);
        assert_eq!(ComputerStart::read("a", "cpu 1\n"), None);
        #[cfg(target_os = "linux")]
        assert!(ComputerStart::current().is_some());
    }

    #[test]
    fn pending_machine_probe_is_read_only_and_only_abandoned_probes_count() {
        let directory = fixture_directory("machine-pending");
        let machine = ProbeQuarantine::new(directory.clone());
        let node = candidate("renderD129", Some("amdgpu"));
        let probe = machine.begin_probe(&node, "gles").unwrap();
        let path = machine.sentinel_path();
        let bytes = std::fs::read(&path).unwrap();
        #[cfg(target_os = "linux")]
        {
            let mut previous_process = probe.sentinel.clone();
            previous_process.process_start_ticks = Some(
                previous_process
                    .process_start_ticks
                    .unwrap()
                    .wrapping_add(1),
            );
            assert!(!previous_process.is_active());
        }
        assert_eq!(machine.abandoned_pending_probe(), None);
        assert_eq!(machine.adopt_stale_sentinel().unwrap(), None);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        probe.finish().unwrap();

        std::fs::write(&path, &bytes).unwrap();
        let entry = machine.abandoned_pending_probe().unwrap();
        assert!(entry.matches(&node));
        assert_eq!(entry.ffmpeg_path, "gles");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn begin_probe_refuses_to_overwrite_an_unresolved_sentinel() {
        let directory = fixture_directory("overlapping");
        let quarantine = ProbeQuarantine::new(directory.clone());
        let node = candidate("renderD128", Some("i915"));

        // An active probe blocks any second probe from overwriting its sentinel.
        let first = quarantine.begin_probe(&node, "gles").unwrap();
        let Err(err) = quarantine.begin_probe(&node, "gles") else {
            panic!("active probe must block a second begin_probe");
        };
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(
            quarantine.read_sentinel().unwrap().as_ref(),
            Some(&first.sentinel)
        );
        assert_eq!(quarantine.adopt_stale_sentinel().unwrap(), None);

        // Defense in depth: a mismatched owner never removes the live sentinel.
        let mut wrong_owner = first.sentinel.clone();
        wrong_owner.probe_id = wrong_owner.probe_id.map(|id| id.wrapping_add(1));
        quarantine.remove_sentinel(&wrong_owner).unwrap();
        assert_eq!(
            quarantine.read_sentinel().unwrap().as_ref(),
            Some(&first.sentinel)
        );

        // Finishing or dropping releases the sentinel so a later probe succeeds.
        first.finish().unwrap();
        assert!(!quarantine.sentinel_path().exists());

        let second = quarantine.begin_probe(&node, "gles").unwrap();
        let stale_bytes = std::fs::read(quarantine.sentinel_path()).unwrap();
        drop(second);
        assert!(!quarantine.sentinel_path().exists());

        // An unadopted abandoned sentinel also blocks arming until adopted.
        std::fs::write(quarantine.sentinel_path(), stale_bytes).unwrap();
        let Err(err) = quarantine.begin_probe(&node, "gles") else {
            panic!("unadopted sentinel must block begin_probe");
        };
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(quarantine.adopt_stale_sentinel().unwrap().is_some());
        let third = quarantine.begin_probe(&node, "gles").unwrap();
        drop(third);
        assert!(!quarantine.sentinel_path().exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_foreign_probe_requires_a_live_process_with_matching_start_ticks() {
        use std::process::{Command, Stdio};

        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let ticks = process_start_ticks(Path::new(&format!("/proc/{pid}/stat")));
        let mut sentinel = ProbeSentinel {
            node: "renderD128".into(),
            driver: None,
            device: None,
            ffmpeg_path: "gles".into(),
            started_at_unix_secs: 0,
            pid: Some(pid),
            process_start_ticks: ticks,
            probe_id: Some(1),
            boot_id: None,
            tries: None,
        };
        let matching = sentinel.is_active();
        sentinel.process_start_ticks = ticks.map(|value| value.wrapping_add(1));
        let reused_pid = sentinel.is_active();
        // wait closes the pipe, which lets cat exit and be reaped.
        child.wait().unwrap();
        sentinel.process_start_ticks = ticks;
        assert!(matching);
        assert!(!reused_pid);
        assert!(!sentinel.is_active());
    }

    #[test]
    fn a_probe_dropped_in_process_leaves_no_sentinel_to_adopt() {
        // The resolve future was cancelled (a test runtime ended, a timeout
        // around start_session fired): this process is alive, so the node
        // did not hang the host and must not be quarantined at the next
        // start. The Arch T2 box lost its healthy Intel node this way.
        let directory = fixture_directory("cancelled");
        let quarantine = ProbeQuarantine::new(directory.clone());
        let intel = candidate("renderD128", Some("i915"));

        let armed = quarantine
            .begin_probe(&intel, "/opt/ffmpeg")
            .expect("arm the sentinel");
        assert!(directory.join(PROBE_IN_PROGRESS_FILE).exists());
        drop(armed);
        assert!(!directory.join(PROBE_IN_PROGRESS_FILE).exists());
        assert_eq!(
            quarantine.adopt_stale_sentinel().expect("no sentinel"),
            None
        );
        assert!(quarantine.quarantined().is_empty());

        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_timed_out_probe_is_quarantined_on_the_spot_and_says_so() {
        let directory = fixture_directory("timed-out");
        let quarantine = ProbeQuarantine::new(directory.clone());
        let amd = candidate("renderD129", Some("amdgpu"));
        let intel = candidate("renderD128", Some("i915"));

        let entry = quarantine
            .begin_probe(&amd, "/opt/ffmpeg")
            .expect("arm the sentinel")
            .quarantine_timed_out(Duration::from_secs(20))
            .expect("quarantine the node");
        assert_eq!(entry.node, "renderD129");
        assert_eq!(entry.timed_out_after_secs, Some(20));
        assert!(entry.detail().contains("did not return within 20 s"));
        assert!(!directory.join(PROBE_IN_PROGRESS_FILE).exists());
        assert_eq!(quarantine.quarantined(), vec![entry.clone()]);
        // Nothing is left for the next start to adopt; the list already
        // carries the node.
        assert_eq!(
            quarantine.adopt_stale_sentinel().expect("no sentinel"),
            None
        );

        // The next start plans around it without a pin.
        let (to_probe, reports) = plan_probe_order(
            &[intel.clone(), amd.clone()],
            None,
            &quarantine.quarantined(),
        )
        .expect("plan");
        assert_eq!(to_probe, vec![intel]);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].state, LinuxRenderNodeState::Quarantined);

        // An entry written by an older backend (no timeout field) still
        // reads, and a second quarantine of the same node replaces it.
        std::fs::write(
            directory.join(QUARANTINED_FILE),
            r#"[{"node": "renderD129", "driver": "amdgpu", "ffmpegPath": "/opt/ffmpeg", "probeStartedAtUnixSecs": 1, "quarantinedAtUnixSecs": 2}]"#,
        )
        .expect("plant the older entry");
        let older = quarantine.quarantined();
        assert_eq!(older.len(), 1);
        assert_eq!(older[0].timed_out_after_secs, None);
        assert!(older[0].detail().contains("never returned"));
        quarantine
            .begin_probe(&amd, "/opt/ffmpeg")
            .expect("arm")
            .quarantine_timed_out(Duration::from_secs(20))
            .expect("quarantine again");
        assert_eq!(quarantine.quarantined().len(), 1);
        assert_eq!(quarantine.quarantined()[0].timed_out_after_secs, Some(20));

        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_pin_probes_only_that_node_and_overrides_its_quarantine() {
        let intel = candidate("renderD128", Some("i915"));
        let amd = candidate("renderD129", Some("amdgpu"));
        let quarantined = vec![QuarantineEntry {
            node: "renderD129".to_string(),
            driver: Some("amdgpu".to_string()),
            device: None,
            ffmpeg_path: "/opt/ffmpeg".to_string(),
            probe_started_at_unix_secs: 1,
            quarantined_at_unix_secs: 2,
            timed_out_after_secs: None,
            boot_id: None,
        }];

        let (to_probe, reports) = plan_probe_order(
            &[intel.clone(), amd.clone()],
            Some(Path::new("/dev/dri/renderD128")),
            &quarantined,
        )
        .expect("plan");
        assert_eq!(to_probe, vec![intel.clone()]);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].state, LinuxRenderNodeState::Skipped);

        let (to_probe, reports) = plan_probe_order(
            &[intel.clone(), amd.clone()],
            Some(Path::new("/dev/dri/renderD129")),
            &quarantined,
        )
        .expect("an explicit pin overrides quarantine");
        assert_eq!(to_probe, vec![amd]);
        assert_eq!(reports[0].node, "renderD128");

        let error = plan_probe_order(&[intel], Some(Path::new("/dev/dri/renderD130")), &[])
            .expect_err("a pin must name a real node");
        assert!(error.contains("renderD130"));
        assert!(error.contains("renderD128 (i915)"));
    }

    #[test]
    fn a_quarantine_planted_by_hand_with_the_node_path_is_never_probed() {
        // docs/linux-dev-loop.md: after a host hang, plant the entry by hand.
        // This is the file an operator wrote on the Arch T2 box; the AMD node
        // was probed anyway and hung the GPU again (retest 153, 2026-11-02).
        let directory = fixture_directory("planted");
        std::fs::write(
            directory.join(QUARANTINED_FILE),
            r#"[{"node": "/dev/dri/renderD129", "driver": "amdgpu", "ffmpegPath": "/opt/ffmpeg", "probeStartedAtUnixSecs": 1, "quarantinedAtUnixSecs": 2}]"#,
        )
        .expect("plant the entry");
        let quarantined = ProbeQuarantine::new(directory.clone()).quarantined();
        std::fs::remove_dir_all(directory).ok();
        let intel = candidate("renderD128", Some("i915"));
        let amd = candidate("renderD129", Some("amdgpu"));

        let (to_probe, reports) =
            plan_probe_order(&[intel.clone(), amd], None, &quarantined).expect("plan");
        assert_eq!(to_probe, vec![intel]);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].node, "renderD129");
        assert_eq!(reports[0].state, LinuxRenderNodeState::Quarantined);
    }

    fn gpu(node: &str, driver: &str, device: &str) -> RenderNodeCandidate {
        RenderNodeCandidate {
            path: PathBuf::from("/dev/dri").join(node),
            driver: Some(driver.to_string()),
            device: Some(device.to_string()),
        }
    }

    #[test]
    fn the_quarantine_follows_the_gpu_when_the_node_numbers_swap() {
        // ogre's file as it is on the box (2026-11-02): renderD129, amdgpu,
        // no PCI address. On 2026-10-20 the box booted with the AMD GPU on
        // renderD128 and Intel on renderD129. Matched by number, that list
        // blocked Intel and let auto probe the AMD node that hangs the host.
        let directory = fixture_directory("swapped");
        std::fs::write(
            directory.join(QUARANTINED_FILE),
            r#"[{"node": "/dev/dri/renderD129", "driver": "amdgpu", "ffmpegPath": "/opt/ffmpeg", "probeStartedAtUnixSecs": 1, "quarantinedAtUnixSecs": 2}]"#,
        )
        .expect("plant ogre's entry");
        let quarantined = ProbeQuarantine::new(directory.clone()).quarantined();
        std::fs::remove_dir_all(directory).ok();

        let usual = [
            gpu("renderD128", "i915", "0000:00:02.0"),
            gpu("renderD129", "amdgpu", "0000:01:00.0"),
        ];
        let swapped = [
            gpu("renderD128", "amdgpu", "0000:01:00.0"),
            gpu("renderD129", "i915", "0000:00:02.0"),
        ];
        for (boot, nodes, intel, amd) in [
            ("usual", &usual, &usual[0], &usual[1]),
            ("swapped", &swapped, &swapped[1], &swapped[0]),
        ] {
            let (to_probe, reports) = plan_probe_order(nodes, None, &quarantined).expect("plan");
            assert_eq!(
                to_probe,
                vec![intel.clone()],
                "{boot} boot probes Intel only"
            );
            assert_eq!(reports.len(), 1, "{boot}");
            assert_eq!(reports[0].node, amd.node_name(), "{boot}");
            assert_eq!(reports[0].driver.as_deref(), Some("amdgpu"), "{boot}");
            assert_eq!(
                reports[0].state,
                LinuxRenderNodeState::Quarantined,
                "{boot}"
            );
            assert!(
                reports[0]
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("then renderD129, amdgpu")),
                "{boot}: {:?}",
                reports[0].detail
            );
        }
    }

    #[test]
    fn a_quarantine_written_now_names_the_pci_address_and_matches_by_it() {
        let directory = fixture_directory("pci");
        let quarantine = ProbeQuarantine::new(directory.clone());
        let first_amd = gpu("renderD129", "amdgpu", "0000:01:00.0");
        let probe = quarantine.begin_probe(&first_amd, "/opt/ffmpeg").unwrap();
        let sentinel = std::fs::read(quarantine.sentinel_path()).unwrap();
        probe.finish().unwrap();
        // Restore the on-disk record with its original, now inactive probe ID.
        std::fs::write(quarantine.sentinel_path(), sentinel).unwrap();
        let entry = quarantine
            .adopt_stale_sentinel()
            .expect("adopt")
            .expect("a stale sentinel is a quarantine");
        assert_eq!(entry.device.as_deref(), Some("0000:01:00.0"));
        assert!(entry.detail().contains("PCI 0000:01:00.0"));
        std::fs::remove_dir_all(directory).ok();

        // Two GPUs on one driver: only the one at the hung address is out.
        let second_amd = gpu("renderD130", "amdgpu", "0000:05:00.0");
        let moved_first_amd = gpu("renderD128", "amdgpu", "0000:01:00.0");
        assert!(entry.matches(&moved_first_amd));
        assert!(!entry.matches(&second_amd));
        let (to_probe, reports) = plan_probe_order(
            &[moved_first_amd, second_amd.clone()],
            None,
            std::slice::from_ref(&entry),
        )
        .expect("plan");
        assert_eq!(to_probe, vec![second_amd]);
        assert_eq!(reports[0].node, "renderD128");

        // The hung GPU moved and lost its sysfs PCI link. Its driver still
        // identifies it on a machine with only one AMD GPU.
        let moved_amd = candidate("renderD140", Some("amdgpu"));
        let intel = candidate("renderD129", Some("i915"));
        let (to_probe, reports) = plan_probe_order(
            &[intel.clone(), moved_amd],
            None,
            std::slice::from_ref(&entry),
        )
        .expect("plan");
        assert_eq!(to_probe, vec![intel]);
        assert_eq!(reports[0].node, "renderD140");

        // The single-candidate live-background check takes the conservative
        // driver fallback without PCI information.
        assert!(entry.matches(&candidate("renderD140", Some("amdgpu"))));
        assert!(!entry.matches(&candidate("renderD129", Some("i915"))));
        assert!(entry.matches(&candidate("renderD129", None)));
        assert!(!entry.matches(&candidate("renderD128", None)));
    }

    #[test]
    fn distinct_pci_addresses_keep_two_amd_gpus_isolated() {
        let rx_6600m = gpu("renderD128", "amdgpu", "0000:03:00.0");
        let renoir = gpu("renderD129", "amdgpu", "0000:05:00.0");
        let entry = QuarantineEntry {
            node: rx_6600m.node_name(),
            driver: rx_6600m.driver.clone(),
            device: rx_6600m.device.clone(),
            ffmpeg_path: "/opt/ffmpeg".to_string(),
            probe_started_at_unix_secs: 1,
            quarantined_at_unix_secs: 2,
            timed_out_after_secs: None,
            boot_id: None,
        };

        let (to_probe, reports) = plan_probe_order(
            &[rx_6600m.clone(), renoir.clone()],
            None,
            std::slice::from_ref(&entry),
        )
        .expect("plan");
        assert_eq!(to_probe, vec![renoir.clone()]);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].node, "renderD128");
        assert_eq!(reports[0].state, LinuxRenderNodeState::Quarantined);

        let swapped_renoir = gpu("renderD128", "amdgpu", "0000:05:00.0");
        let swapped_rx_6600m = gpu("renderD129", "amdgpu", "0000:03:00.0");
        let (to_probe, reports) = plan_probe_order(
            &[swapped_renoir.clone(), swapped_rx_6600m],
            None,
            std::slice::from_ref(&entry),
        )
        .expect("plan");
        assert_eq!(to_probe, vec![swapped_renoir]);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].node, "renderD129");
        assert_eq!(reports[0].state, LinuxRenderNodeState::Quarantined);
    }

    #[test]
    fn a_missing_pci_address_fails_safe_across_same_driver_gpus() {
        let rx_6600m = gpu("renderD128", "amdgpu", "0000:03:00.0");
        let renoir = gpu("renderD129", "amdgpu", "0000:05:00.0");
        let precise = QuarantineEntry {
            node: rx_6600m.node_name(),
            driver: rx_6600m.driver.clone(),
            device: rx_6600m.device.clone(),
            ffmpeg_path: "/opt/ffmpeg".to_string(),
            probe_started_at_unix_secs: 1,
            quarantined_at_unix_secs: 2,
            timed_out_after_secs: None,
            boot_id: None,
        };
        let legacy = QuarantineEntry {
            device: None,
            ..precise.clone()
        };

        let (to_probe, reports) =
            plan_probe_order(&[rx_6600m, renoir], None, &[legacy]).expect("plan");
        assert!(to_probe.is_empty());
        assert_eq!(reports.len(), 2);
        assert!(
            reports
                .iter()
                .all(|report| report.state == LinuxRenderNodeState::Quarantined)
        );

        // The GPUs swapped node numbers, and the quarantined GPU lost its
        // sysfs PCI link. The other GPU still has a distinct PCI address.
        let swapped_renoir = gpu("renderD128", "amdgpu", "0000:05:00.0");
        let swapped_rx_without_pci = candidate("renderD129", Some("amdgpu"));
        let (to_probe, reports) = plan_probe_order(
            &[swapped_renoir.clone(), swapped_rx_without_pci],
            None,
            &[precise],
        )
        .expect("plan");
        assert_eq!(to_probe, vec![swapped_renoir]);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].node, "renderD129");
        assert_eq!(reports[0].state, LinuxRenderNodeState::Quarantined);
    }

    #[test]
    fn an_isolated_profile_reads_the_machine_quarantine_but_never_writes_it() {
        let profile = fixture_directory("isolated-profile");
        let machine = fixture_directory("machine");
        let machine_list = r#"[{"node": "renderD129", "driver": "amdgpu", "ffmpegPath": "/opt/ffmpeg", "probeStartedAtUnixSecs": 1, "quarantinedAtUnixSecs": 2}]"#;
        std::fs::write(machine.join(QUARANTINED_FILE), machine_list).expect("machine list");
        let quarantine = ProbeQuarantine {
            directory: profile.clone(),
            machine_directory: Some(machine.clone()),
            computer_start: None,
        };
        let intel = gpu("renderD128", "i915", "0000:00:02.0");
        let amd = gpu("renderD129", "amdgpu", "0000:01:00.0");

        let (to_probe, reports) =
            plan_probe_order(&[intel.clone(), amd], None, &quarantine.quarantined()).expect("plan");
        assert_eq!(to_probe, vec![intel.clone()]);
        assert_eq!(reports[0].state, LinuxRenderNodeState::Quarantined);

        // A hang inside the isolated profile lands in its own list only.
        quarantine
            .begin_probe(&intel, "/opt/ffmpeg")
            .expect("arm")
            .quarantine_timed_out(Duration::from_secs(20))
            .expect("quarantine");
        assert_eq!(
            std::fs::read_to_string(machine.join(QUARANTINED_FILE)).expect("machine list"),
            machine_list
        );
        assert_eq!(read_quarantined(&profile.join(QUARANTINED_FILE)).len(), 1);
        assert_eq!(quarantine.quarantined().len(), 2);

        // A unit test never reads a real machine list.
        assert_eq!(ProbeQuarantine::for_this_profile().machine_directory, None);

        std::fs::remove_dir_all(profile).ok();
        std::fs::remove_dir_all(machine).ok();
    }

    #[test]
    fn a_precise_entry_for_another_gpu_never_drops_a_wider_legacy_entry() {
        // GPU A hung under a backend that wrote no PCI address. A pin then
        // let GPU B (same driver, other address) be probed, and it timed out.
        let directory = fixture_directory("legacy-kept");
        std::fs::write(
            directory.join(QUARANTINED_FILE),
            r#"[{"node": "renderD129", "driver": "amdgpu", "ffmpegPath": "/opt/ffmpeg", "probeStartedAtUnixSecs": 1, "quarantinedAtUnixSecs": 2}]"#,
        )
        .expect("plant the legacy entry");
        let quarantine = ProbeQuarantine::new(directory.clone());
        let gpu_a = gpu("renderD129", "amdgpu", "0000:01:00.0");
        let gpu_b = gpu("renderD130", "amdgpu", "0000:05:00.0");
        quarantine
            .begin_probe(&gpu_b, "/opt/ffmpeg")
            .expect("arm")
            .quarantine_timed_out(Duration::from_secs(20))
            .expect("quarantine B");
        assert_eq!(quarantine.quarantined().len(), 2);
        let intel = gpu("renderD128", "i915", "0000:00:02.0");
        let (to_probe, _) = plan_probe_order(
            &[intel.clone(), gpu_a, gpu_b.clone()],
            None,
            &quarantine.quarantined(),
        )
        .expect("plan");
        assert_eq!(to_probe, vec![intel]);

        // B hanging again replaces only B's own entry.
        quarantine
            .begin_probe(&gpu_b, "/opt/ffmpeg")
            .expect("arm")
            .quarantine_timed_out(Duration::from_secs(20))
            .expect("quarantine B again");
        assert_eq!(quarantine.quarantined().len(), 2);
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn every_machine_entry_stays_in_the_merged_list() {
        // The profile knows GPU B precisely; the machine's legacy amdgpu
        // entry must still keep out a third amdgpu GPU.
        let profile = fixture_directory("merge-profile");
        let machine = fixture_directory("merge-machine");
        std::fs::write(
            profile.join(QUARANTINED_FILE),
            r#"[{"node": "renderD130", "driver": "amdgpu", "device": "0000:05:00.0", "ffmpegPath": "/opt/ffmpeg", "probeStartedAtUnixSecs": 1, "quarantinedAtUnixSecs": 2}]"#,
        )
        .expect("profile list");
        std::fs::write(
            machine.join(QUARANTINED_FILE),
            r#"[{"node": "renderD129", "driver": "amdgpu", "ffmpegPath": "/opt/ffmpeg", "probeStartedAtUnixSecs": 1, "quarantinedAtUnixSecs": 2}]"#,
        )
        .expect("machine list");
        let quarantine = ProbeQuarantine {
            directory: profile.clone(),
            machine_directory: Some(machine.clone()),
            computer_start: None,
        };
        let third = gpu("renderD131", "amdgpu", "0000:07:00.0");
        let intel = gpu("renderD128", "i915", "0000:00:02.0");
        let (to_probe, _) =
            plan_probe_order(&[intel.clone(), third], None, &quarantine.quarantined())
                .expect("plan");
        assert_eq!(to_probe, vec![intel]);
        std::fs::remove_dir_all(profile).ok();
        std::fs::remove_dir_all(machine).ok();
    }

    #[test]
    fn probe_args_mirror_the_bridge_upload_path_and_append_the_real_encode_args() {
        let video = probe_video_settings();
        let encode_args = vec![
            "-c:v".to_string(),
            "h264_vaapi".to_string(),
            "-rc_mode".to_string(),
            "VBR".to_string(),
        ];
        let args = probe_args(Path::new("/dev/dri/renderD128"), &video, &encode_args);
        let joined = args.join(" ");
        assert!(joined.starts_with("-hide_banner -loglevel error -vaapi_device /dev/dri/renderD128 -f lavfi -i color=c=black:s=1920x1080:r=30,format=rgba -vf setpts=PTS-STARTPTS,fps=30,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv,format=nv12,hwupload -frames:v 30 -an -c:v h264_vaapi -rc_mode VBR"));
        assert!(joined.ends_with("-f null -"));
    }
}
