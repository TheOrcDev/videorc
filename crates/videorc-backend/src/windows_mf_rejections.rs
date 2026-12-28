//! Plan 195 S5: Media Foundation probe rejections remembered across app runs.
//!
//! A record-only Windows start probes the hardware H.264 encoder per canvas
//! rung before anything is sized (`resolve_windows_recordable_video`). On a
//! PC whose Intel MFT rejects every topology, bitrate and canvas (the plan's
//! Iris Xe laptop: `process-output 0x8000FFFF`), each probe costs 1–4 s and
//! the process-lifetime cache forgets them at every launch, so the first
//! start of every run paid seconds for an answer that never changes. This
//! store keeps the rejections in the settings table, keyed by what could
//! change the answer: the GPU driver identity and the app version
//! invalidate the whole set, the encoder preference, profile and topology
//! select an entry, and an entry expires after a week. Successes are never
//! stored; a driver that starts working is found by probing again.
//!
//! An encoder that only answered too slowly ([`is_slow_answer`]) is stored
//! with how often that happened in a row: Record uses it at once, and
//! `windows_encoder_recheck` asks again in the background.
//!
//! Pure: `recording.rs` owns the database handle and the Windows wiring.
use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// `app_settings` key the store lives under (used by the Windows wiring).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const SETTING_KEY: &str = "windows_mf_probe_rejections";
/// A remembered rejection older than this is probed again.
pub(crate) const REJECTION_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Bounded like every stored verdict; the oldest entries make room.
const MAX_ENTRIES: usize = 64;
/// A probe error can quote a whole topology ladder; the store keeps the head.
const MAX_REASON_CHARS: usize = 300;

/// What selects one remembered rejection inside a driver + app version.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RejectionKey {
    /// `auto`, `quick-sync`, `software`: what "no usable GPU encoder" means.
    pub encoder_preference: String,
    /// The output role's capability label (`record`, `stream-horizontal`, …).
    pub topology: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredRejection {
    #[serde(flatten)]
    pub key: RejectionKey,
    pub reason: String,
    /// RFC 3339; an unparsable stamp reads as expired.
    pub rejected_at: String,
    /// How many times in a row the encoder was only too slow; 0 for a real
    /// rejection.
    #[serde(default)]
    pub slow_in_a_row: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredRejections {
    pub driver_identity: String,
    pub app_version: String,
    #[serde(default)]
    pub entries: Vec<StoredRejection>,
}

impl StoredRejections {
    pub(crate) fn empty(driver_identity: &str, app_version: &str) -> Self {
        Self {
            driver_identity: driver_identity.to_string(),
            app_version: app_version.to_string(),
            entries: Vec::new(),
        }
    }

    /// The stored set when it was written for this driver and app version,
    /// with expired entries dropped; otherwise a fresh empty set, so a driver
    /// update or an app update probes everything again. A slow answer an older
    /// build stored as a rejection for the week is dropped too.
    pub(crate) fn adopt(
        stored: Option<Self>,
        driver_identity: &str,
        app_version: &str,
        now: DateTime<Utc>,
    ) -> Self {
        match stored {
            Some(mut stored)
                if stored.driver_identity == driver_identity
                    && stored.app_version == app_version =>
            {
                stored.prune(now);
                stored
                    .entries
                    .retain(|entry| entry.slow_in_a_row > 0 || !is_slow_answer(&entry.reason));
                stored
            }
            _ => Self::empty(driver_identity, app_version),
        }
    }

    /// The remembered reason for `key`, when it has not expired.
    pub(crate) fn lookup(&self, key: &RejectionKey, now: DateTime<Utc>) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| &entry.key == key && !expired(&entry.rejected_at, now))
            .map(|entry| entry.reason.as_str())
    }

    /// Remembers a rejection, replacing an earlier one for the same key.
    #[cfg(test)]
    pub(crate) fn remember(&mut self, key: RejectionKey, reason: &str, now: DateTime<Utc>) {
        self.remember_slow(key, reason, 0, now);
    }

    /// Remembers that the encoder was too slow, `slow_in_a_row` times now.
    pub(crate) fn remember_slow(
        &mut self,
        key: RejectionKey,
        reason: &str,
        slow_in_a_row: u32,
        now: DateTime<Utc>,
    ) {
        self.prune(now);
        self.entries.retain(|entry| entry.key != key);
        self.entries.push(StoredRejection {
            key,
            reason: reason.chars().take(MAX_REASON_CHARS).collect(),
            rejected_at: now.to_rfc3339(),
            slow_in_a_row,
        });
        while self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
    }

    /// Forgets `key`; says whether there was something to forget.
    pub(crate) fn forget(&mut self, key: &RejectionKey) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| &entry.key != key);
        self.entries.len() != before
    }

    /// The slow answers to ask again about: key, when it was asked, and how
    /// many in a row. A driver that never came back may be free after the
    /// restart, so that one is due at once.
    pub(crate) fn slow_answers(&self) -> impl Iterator<Item = (&RejectionKey, DateTime<Utc>, u32)> {
        self.entries
            .iter()
            .filter(|entry| entry.slow_in_a_row > 0)
            .map(|entry| {
                let asked_at = DateTime::parse_from_rfc3339(&entry.rejected_at)
                    .ok()
                    .filter(|_| !entry.reason.contains("stage=deadline"))
                    .map_or(DateTime::UNIX_EPOCH, |at| at.with_timezone(&Utc));
                (&entry.key, asked_at, entry.slow_in_a_row)
            })
    }

    fn prune(&mut self, now: DateTime<Utc>) {
        self.entries
            .retain(|entry| !expired(&entry.rejected_at, now));
        // A duplicate key from an older build keeps its newest entry.
        let mut seen: HashMap<RejectionKey, usize> = HashMap::new();
        let mut keep = vec![true; self.entries.len()];
        for (index, entry) in self.entries.iter().enumerate() {
            if let Some(previous) = seen.insert(entry.key.clone(), index) {
                keep[previous] = false;
            }
        }
        let mut index = 0;
        self.entries.retain(|_| {
            let kept = keep[index];
            index += 1;
            kept
        });
    }
}

/// `MF_E_UNSUPPORTED_D3D_TYPE` from `SetOutputType` is how the NVIDIA H.264
/// MFT says every GPU encoder session is taken (the consumer driver caps
/// concurrent NVENC sessions; another app, or this one's retired encoders,
/// can hold them). It says nothing about the profile, so it is never
/// remembered as a rejection and earns a retry once sessions are freed.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn is_encoder_session_exhaustion(failure: &str) -> bool {
    failure.contains("set-output-type HRESULT=0xC00D6D76")
}

/// The probe stages that end because a wait ran out, not because the encoder
/// answered with an error: no input credit, no reusable surface, a drain that
/// never finished, or the whole probe past its deadline.
const SLOW_STAGES: [&str; 6] = [
    "need-input",
    "d3d11-need-input",
    "d3d11-surface-pool",
    "d3d11-cpu-upload-surface-pool",
    "drain",
    "deadline",
];

/// Whether any attempt in `failure` ended because the encoder answered too
/// slowly. A game or another export on the same chip does that to a healthy
/// encoder, so it is no verdict on the profile. One slow attempt is enough in
/// a ladder: the topology that was slow may be the one that works. A stage
/// that carries an HRESULT is an error, whatever its name.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn is_slow_answer(failure: &str) -> bool {
    let mut words = failure.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let Some(stage) = word.strip_prefix("stage=") else {
            continue;
        };
        if SLOW_STAGES.contains(&stage.trim_end_matches([':', ';']))
            && !words
                .peek()
                .is_some_and(|next| next.starts_with("HRESULT="))
        {
            return true;
        }
    }
    false
}

/// What a failed probe says about the encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) enum FailureMemory {
    /// Every encoder session was taken: nothing is remembered.
    None,
    /// Too slow: remembered until the background check has a better answer.
    UntilRecheck,
    /// The encoder can't: the store, for [`REJECTION_TTL`].
    Week,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn failure_memory(failure: &str) -> FailureMemory {
    if is_encoder_session_exhaustion(failure) {
        FailureMemory::None
    } else if is_slow_answer(failure) {
        FailureMemory::UntilRecheck
    } else {
        FailureMemory::Week
    }
}

fn expired(rejected_at: &str, now: DateTime<Utc>) -> bool {
    let Ok(at) = DateTime::parse_from_rfc3339(rejected_at) else {
        return true;
    };
    let age = now.signed_duration_since(at.with_timezone(&Utc));
    match age.to_std() {
        Ok(age) => age > REJECTION_TTL,
        // A stamp more than a minute in the future: the clock was set back,
        // so the entry's age is unknown and it is probed again.
        Err(_) => age.num_seconds() < -60,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn key(height: u32) -> RejectionKey {
        RejectionKey {
            encoder_preference: "auto".into(),
            topology: "record".into(),
            width: height * 16 / 9,
            height,
            fps: 30,
            bitrate_kbps: 6_000,
        }
    }

    fn at(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, day, 12, 0, 0).unwrap()
    }

    #[test]
    fn remembers_lookups_and_expires_after_a_week() {
        let mut store = StoredRejections::empty("intel-iris-xe/31.0.101", "0.9.151");
        assert_eq!(store.lookup(&key(1080), at(1)), None);
        store.remember(key(1080), "process-output 0x8000FFFF", at(1));
        assert_eq!(
            store.lookup(&key(1080), at(1)),
            Some("process-output 0x8000FFFF")
        );
        assert_eq!(
            store.lookup(&key(720), at(1)),
            None,
            "another profile is not answered"
        );
        assert_eq!(
            store.lookup(&key(1080), at(7)),
            Some("process-output 0x8000FFFF")
        );
        assert_eq!(
            store.lookup(&key(1080), at(9)),
            None,
            "a week later it is probed again"
        );
        // Remembering again replaces the entry and its stamp.
        store.remember(key(1080), "set-input-type 0xC00D36B4", at(9));
        assert_eq!(store.entries.len(), 1);
        assert_eq!(
            store.lookup(&key(1080), at(10)),
            Some("set-input-type 0xC00D36B4")
        );
    }

    #[test]
    fn adopt_keeps_the_set_for_the_same_driver_and_app_and_drops_it_otherwise() {
        let mut stored = StoredRejections::empty("driver-a", "0.9.151");
        stored.remember(key(1080), "rejected", at(1));
        // An entry written eight days before the load, as an older run left it.
        stored.entries.push(StoredRejection {
            key: key(720),
            reason: "rejected".into(),
            rejected_at: (at(2) - chrono::Duration::days(8)).to_rfc3339(),
            slow_in_a_row: 0,
        });
        let same = StoredRejections::adopt(Some(stored.clone()), "driver-a", "0.9.151", at(2));
        assert_eq!(
            same.entries.len(),
            1,
            "the expired 720p entry is pruned on load"
        );
        assert_eq!(same.lookup(&key(1080), at(2)), Some("rejected"));
        let new_driver =
            StoredRejections::adopt(Some(stored.clone()), "driver-b", "0.9.151", at(2));
        assert!(new_driver.entries.is_empty());
        assert_eq!(new_driver.driver_identity, "driver-b");
        let new_app = StoredRejections::adopt(Some(stored), "driver-a", "0.9.152", at(2));
        assert!(new_app.entries.is_empty());
        assert_eq!(new_app.app_version, "0.9.152");
        let none = StoredRejections::adopt(None, "driver-a", "0.9.151", at(2));
        assert_eq!(none, StoredRejections::empty("driver-a", "0.9.151"));
    }

    #[test]
    fn encoder_session_exhaustion_is_recognized_at_either_output_type_stage() {
        assert!(is_encoder_session_exhaustion(
            "Media Foundation hardware H.264 probe rejected every activation for 640x360@30 2000kbps: Media Foundation probe stage=set-output-type HRESULT=0xC00D6D76 encoder=\"NVIDIA H.264 Encoder MFT\" input=<unset> profile=640x360@30 2000kbps"
        ));
        assert!(is_encoder_session_exhaustion(
            "Media Foundation probe stage=d3d11-set-output-type HRESULT=0xC00D6D76 (the encoder refused a new session) encoder=\"NVIDIA H.264 Encoder MFT\""
        ));
        assert!(!is_encoder_session_exhaustion(
            "Media Foundation probe stage=set-input-type HRESULT=0xC00D6D76 encoder=\"NVIDIA H.264 Encoder MFT\""
        ));
        assert!(!is_encoder_session_exhaustion(
            "Media Foundation probe stage=process-output HRESULT=0x8000FFFF encoder=\"Intel Quick Sync Video H.264 Encoder MFT\""
        ));
    }

    /// `text` as the real probe reports it: through the topology ladder's
    /// shortening, then cut to what the store keeps.
    fn shortened(attempts: [&str; 2]) -> String {
        use crate::windows_d3d11_encoder_contract::{
            MediaFoundationInputTopology, compact_media_foundation_probe_failures,
        };
        let [auto, system_memory] = attempts.map(str::to_string);
        let summary = compact_media_foundation_probe_failures(
            (3840, 2160, 60, 45_000),
            &[
                (MediaFoundationInputTopology::Auto, auto),
                (MediaFoundationInputTopology::SystemMemory, system_memory),
            ],
        );
        summary.chars().take(MAX_REASON_CHARS).collect()
    }

    const HARD: &str = "Media Foundation probe stage=process-output HRESULT=0x8000FFFF (a driver bug) encoder=\"Intel Quick Sync Video H.264 Encoder MFT\" input=NV12 profile=3840x2160@60 45000kbps";

    #[test]
    fn every_wait_that_ran_out_reads_as_a_slow_answer_after_the_shortening() {
        for text in [
            "Media Foundation probe stage=need-input encoder=\"NVIDIA H.264 Encoder MFT\" input=NV12 profile=3840x2160@60 45000kbps: no input credit within 3000ms",
            "Media Foundation probe stage=drain encoder=\"NVIDIA H.264 Encoder MFT\" input=NV12 profile=3840x2160@60 45000kbps: bounded drain did not complete in 5000ms (pending timestamps=1)",
            "Media Foundation probe stage=d3d11-surface-pool encoder=\"NVIDIA H.264 Encoder MFT\" input=NV12-D3D11 profile=3840x2160@60 45000kbps: no reusable surface within 3000ms",
            "Media Foundation probe stage=d3d11-cpu-upload-surface-pool encoder=\"NVIDIA H.264 Encoder MFT\" input=NV12-D3D11 profile=3840x2160@60 45000kbps: no reusable surface within 3000ms",
            "Media Foundation probe stage=d3d11-need-input encoder=\"NVIDIA H.264 Encoder MFT\" input=NV12 profile=3840x2160@60 45000kbps: no input credit within 3000ms",
        ] {
            assert!(is_slow_answer(text), "{text}");
            for reason in [
                shortened([text, text]),
                // Slow in one topology, a real error in the other: the slow
                // one may be the one that works.
                shortened([text, HARD]),
                shortened([HARD, text]),
            ] {
                assert_eq!(
                    failure_memory(&reason),
                    FailureMemory::UntilRecheck,
                    "{reason}"
                );
            }
        }
        assert!(is_slow_answer(
            "Media Foundation hardware probe stage=deadline: the GPU encoder did not answer within 30 s"
        ));
    }

    #[test]
    fn a_broken_encoder_never_reads_as_a_slow_one() {
        // The Iris Xe laptop the store was built for.
        let iris_xe = shortened([HARD, HARD]);
        assert!(iris_xe.contains("stage=process-output HRESULT=0x8000FFFF"));
        assert_eq!(failure_memory(&iris_xe), FailureMemory::Week, "{iris_xe}");
        for text in [
            "Media Foundation probe stage=drain-command HRESULT=0x8000FFFF encoder=\"X\" input=NV12 profile=1920x1080@30 6000kbps",
            "Media Foundation probe stage=drain HRESULT=0x887A0005 encoder=\"X\" input=NV12 profile=1920x1080@30 6000kbps",
            "Media Foundation probe stage=drain-lost-frames encoder=\"X\" input=NV12 profile=1920x1080@30 6000kbps: the drain completed without 1 submitted frame(s)",
            "Media Foundation probe stage=timestamp-order encoder=\"X\" input=NV12 profile=1920x1080@30 6000kbps: expected PTS 0, got 1",
            "Media Foundation probe stage=enumerate encoder=<none> input=<unset> profile=1920x1080@30 6000kbps: no hardware H.264 MFT was available",
            "Media Foundation hardware probe produced no IDR for 1920x1080@30 6000kbps",
        ] {
            assert!(!is_slow_answer(text), "{text}");
            let reason = shortened([text, text]);
            assert_eq!(failure_memory(&reason), FailureMemory::Week, "{reason}");
        }
        assert_eq!(
            failure_memory(
                "Media Foundation probe stage=set-output-type HRESULT=0xC00D6D76 encoder=\"NVIDIA H.264 Encoder MFT\""
            ),
            FailureMemory::None
        );
    }

    #[test]
    fn a_slow_answer_an_older_build_stored_for_the_week_is_dropped_on_load() {
        const SLOW: &str = "Media Foundation probe stage=need-input encoder=\"NVIDIA H.264 Encoder MFT\" input=NV12 profile=1920x1080@30 6000kbps: no input credit within 3000ms";
        let mut stored = StoredRejections::empty("driver-a", "0.40.0");
        stored.remember(key(1080), &shortened([SLOW, SLOW]), at(1));
        stored.remember(key(720), &shortened([HARD, HARD]), at(1));
        let adopted = StoredRejections::adopt(Some(stored), "driver-a", "0.40.0", at(2));
        assert_eq!(adopted.lookup(&key(1080), at(2)), None);
        assert!(adopted.lookup(&key(720), at(2)).is_some());
        assert_eq!(adopted.slow_answers().count(), 0);
    }

    #[test]
    fn record_gets_the_last_slow_answer_at_once_also_when_it_is_due_again() {
        const SLOW: &str = "Media Foundation probe stage=need-input encoder=\"X\" input=NV12 profile=1920x1080@30 6000kbps: no input credit within 3000ms";
        const STUCK: &str = "Media Foundation hardware probe stage=deadline: the GPU encoder did not answer within 30 s";
        let mut stored = StoredRejections::empty("driver-a", "0.40.0");
        stored.remember_slow(key(1080), SLOW, 2, at(1));
        stored.remember_slow(key(1440), STUCK, 1, at(1));
        stored.remember(key(720), HARD, at(1));
        // The next app run, a day later: both are long due.
        let json = serde_json::to_string(&stored).unwrap();
        let stored = serde_json::from_str(&json).unwrap();
        let mut store = StoredRejections::adopt(Some(stored), "driver-a", "0.40.0", at(2));
        assert_eq!(store.lookup(&key(1080), at(2)), Some(SLOW));
        assert_eq!(store.lookup(&key(1440), at(2)), Some(STUCK));
        assert_eq!(
            store.slow_answers().collect::<Vec<_>>(),
            [
                (&key(1080), at(1), 2),
                (&key(1440), DateTime::UNIX_EPOCH, 1)
            ]
        );
        // The background check found it working.
        assert!(store.forget(&key(1080)));
        assert!(!store.forget(&key(1080)));
        assert_eq!(store.lookup(&key(1080), at(2)), None);
        assert!(store.lookup(&key(720), at(2)).is_some());
    }

    #[test]
    fn a_store_an_older_build_wrote_still_loads() {
        let old = r#"{"driverIdentity":"d","appVersion":"1","entries":[{"encoderPreference":"auto","topology":"record","width":1920,"height":1080,"fps":30,"bitrateKbps":6000,"reason":"stage=process-output HRESULT=0x8000FFFF","rejectedAt":"2026-10-01T12:00:00+00:00"}]}"#;
        let store: StoredRejections = serde_json::from_str(old).unwrap();
        assert_eq!(store.entries[0].slow_in_a_row, 0);
        assert!(store.lookup(&key(1080), at(2)).is_some());
    }

    #[test]
    fn the_store_stays_bounded_and_round_trips_through_json() {
        let mut store = StoredRejections::empty("driver-a", "0.9.151");
        for height in 0..(MAX_ENTRIES as u32 + 10) {
            store.remember(key(height), &"x".repeat(1_000), at(1));
        }
        assert_eq!(store.entries.len(), MAX_ENTRIES);
        assert!(
            store
                .entries
                .iter()
                .all(|entry| entry.reason.len() == MAX_REASON_CHARS)
        );
        assert_eq!(store.lookup(&key(0), at(1)), None, "the oldest made room");
        assert!(store.lookup(&key(MAX_ENTRIES as u32 + 9), at(1)).is_some());
        let json = serde_json::to_string(&store).unwrap();
        let back: StoredRejections = serde_json::from_str(&json).unwrap();
        assert_eq!(back, store);
        assert!(json.contains("\"encoderPreference\":\"auto\""), "{json}");
        assert!(
            json.contains("\"rejectedAt\":\"2026-10-01T12:00:00+00:00\""),
            "{json}"
        );
        // An unparsable stamp reads as expired, never as a panic.
        let mut broken = store.clone();
        broken.entries[0].rejected_at = "yesterday".into();
        let first = broken.entries[0].key.clone();
        assert_eq!(broken.lookup(&first, at(1)), None);
    }
}
