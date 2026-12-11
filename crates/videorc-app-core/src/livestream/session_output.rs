//! P833 / plan 090: what one Go Live session really records and streams at
//! (Electron's `lib/go-live-output.ts`: `sharedEncodeFallbackVideo`,
//! `resolveStreamOutputTopologyRequest`, `streamingAtSteppedDownProfile`,
//! `settleGoLiveSessionOutput`'s decisions, `goLiveSessionOutputNotice`).
//!
//! - **No separate encoder means a shared encode, not a refusal** (plan 088
//!   S6): once the backend rejected a split request, the session is planned
//!   again as one encode at the destinations' profile, and the recording
//!   follows it for this session. Saved Output is never written.
//! - **A stream this computer can't hold steps down** (plan 090 D2): a CPU
//!   encoder or a CPU compositor without measured room moves the stream (and
//!   the one shared encode the recording rides) to what held steady.
//!
//! Everything here is pure: the Studio's settle loop
//! (`Studio::settle_go_live_session_output`) asks the backend and calls
//! [`decide`] with each answer.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use videorc_protocol::{PerformanceCheckState, VideoSettings};

use super::go_live_copy;
use super::go_live_output::{self, OutputAdvice, StepDownReason};
use super::plan::{self, Video};
use super::targets::{self, Target};

/// `STREAM_OUTPUT_SPLIT_UNAVAILABLE_REASON`.
pub use super::lifecycle_copy::SPLIT_UNAVAILABLE;

/// How many requests a settle may make (split → shared, at most one
/// step-down, then the same pair again at the stepped profile).
pub const SETTLE_ATTEMPTS: usize = 8;

/// `VideoSettings` from the plan's video.
pub fn settings(video: &Video) -> Option<VideoSettings> {
    serde_json::from_value(video_json(video)).ok()
}

/// The plan's video from `VideoSettings`.
pub fn video(settings: &VideoSettings) -> Video {
    Video {
        preset: serde_json::to_value(&settings.preset)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| "custom".to_string()),
        width: settings.width,
        height: settings.height,
        fps: settings.fps,
        bitrate_kbps: settings.bitrate_kbps,
    }
}

/// The plan's video as the capture config spells it.
pub fn video_json(video: &Video) -> Value {
    json!({
        "preset": video.preset,
        "width": video.width,
        "height": video.height,
        "fps": video.fps,
        "bitrateKbps": video.bitrate_kbps,
    })
}

/// `sameTopologyVideoProfile`: size, rate and bitrate (never the preset).
pub fn same_profile(a: &Video, b: &Video) -> bool {
    a.width == b.width && a.height == b.height && a.fps == b.fps && a.bitrate_kbps == b.bitrate_kbps
}

fn record_enabled(capture: &Value) -> bool {
    capture["recordEnabled"].as_bool().unwrap_or(false)
}

/// `simulcastArmed` for a Go Live (it always streams).
fn simulcast(capture: &Value, targets: &[Target]) -> bool {
    plan::simulcast_armed(capture, targets, true)
}

/// `streamOutputTopologySplitRejected`: the backend asked for its own
/// stream encode got the raw-frame bridge, which has no second encoder.
pub fn split_rejected(result: &Value) -> bool {
    has_role(result, "stream") && result["effectiveBridgeOutput"].as_str() == Some("raw-yuv420p")
}

fn has_role(value: &Value, role: &str) -> bool {
    value["outputRoles"]
        .as_array()
        .is_some_and(|roles| roles.iter().any(|r| r == role))
}

/// `sharedEncodeFallbackVideo`: the one profile a record+stream session
/// shares when the host can't run a separate stream encode: the
/// destinations' profile, up or down. `None` when the destinations disagree
/// with each other, both orientations stream, or a 4K recording would turn
/// HD on a shared encoder.
pub fn shared_encode_fallback_video(capture: &Value) -> Option<Video> {
    let targets = targets::targets(capture);
    let streaming = plan::streaming_of(capture, &targets);
    if !streaming.enabled || !record_enabled(capture) || simulcast(capture, &targets) {
        return None;
    }
    let recording = plan::recording_video(capture);
    let videos: Vec<Video> = targets
        .iter()
        .filter(|target| target.enabled)
        .map(|target| plan::video_for_target(&recording, &streaming, target))
        .collect();
    let first = videos.first()?.clone();
    if !videos.iter().all(|video| same_profile(video, &first)) {
        return None;
    }
    let short = |video: &Video| video.width.min(video.height);
    if short(&recording) >= 2160 && short(&first) < short(&recording) {
        return None;
    }
    // The recording follows the destinations for this session, so it plans
    // from their profile (a recording below the stream must not keep a
    // shared candidate of its own).
    let shared = plan::resolve(&first, &streaming, true, false, false).stream_video;
    same_profile(&shared, &first).then_some(first)
}

/// `StreamOutputTopologyRequest`: what to probe, and the profile the
/// recording takes for this session when sharing one encode changes it.
#[derive(Debug, Clone, PartialEq)]
pub struct TopologyRequest {
    pub params: Value,
    pub shared_fallback: Option<Video>,
}

/// `resolveStreamOutputTopologyRequest`: the optimistic split request; once
/// the host rejected that exact split, one shared encode at the
/// destinations' profile. `None` when no check applies (a destination not
/// ready to start: the preflight names it).
pub fn topology_request(
    capture: &Value,
    suppress_captions: bool,
    rejected: &BTreeSet<String>,
) -> Option<TopologyRequest> {
    let params = plan::probe_params(capture, suppress_captions, false)?;
    let key = super::ready::probe_key(&params);
    if has_role(&params, "stream") && rejected.contains(&key) {
        // Captions burned into the stream only need a clean recording beside
        // a captioned stream, which one encode can't give.
        let needs_clean_recording = capture["captions"]["enabled"].as_bool().unwrap_or(false)
            && !suppress_captions
            && capture["captions"]["burnTarget"].as_str() == Some("stream");
        if let Some(video) =
            shared_encode_fallback_video(capture).filter(|_| !needs_clean_recording)
        {
            let recording = plan::recording_video(capture);
            return Some(TopologyRequest {
                params: json!({
                    "streamProfile": video_json(&video),
                    "recordingProfile": video_json(&video),
                    "outputRoles": ["shared"],
                }),
                shared_fallback: (!same_profile(&video, &recording)).then_some(video),
            });
        }
    }
    Some(TopologyRequest {
        params,
        shared_fallback: None,
    })
}

/// `streamingAtSteppedDownProfile`: every enabled landscape destination at
/// the stepped profile, for one session (saved settings never written).
pub fn streaming_at_stepped_down(streaming: &Value, video: &Video) -> Value {
    let mut next = streaming.clone();
    next["defaultOutputPreset"] = json!(video.preset);
    next["defaultBitrateKbps"] = json!(video.bitrate_kbps);
    if let Some(list) = next["targets"].as_array_mut() {
        for target in list.iter_mut() {
            if target["enabled"] == Value::Bool(true) && target["outputOrientation"] != "vertical" {
                target["outputPreset"] = json!(video.preset);
                target["outputBitrateKbps"] = json!(video.bitrate_kbps);
            }
        }
    }
    next
}

/// A step-down this session takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteppedDown {
    pub reason: StepDownReason,
    pub requested: Video,
    pub video: Video,
}

/// `GoLiveSessionOutput`: why the start can't go, or what it records and
/// streams at.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionOutput {
    pub reason: Option<String>,
    /// The recording profile for this session.
    pub video: Video,
    /// The destinations for this session, at their effective profiles.
    pub streaming: Value,
    /// The recording was moved to the stream's profile (no separate encoder).
    pub shared_fallback: Option<Video>,
    /// The stream was moved down to what this computer measurably holds.
    pub stepped_down: Option<SteppedDown>,
    /// Software encoding where not even this floor held steady.
    pub below_floor: Option<Video>,
}

impl SessionOutput {
    /// The output as saved: what a session gets with no check to settle.
    pub fn saved(capture: &Value) -> Self {
        SessionOutput {
            reason: None,
            video: plan::recording_video(capture),
            streaming: capture["streaming"].clone(),
            shared_fallback: None,
            stepped_down: None,
            below_floor: None,
        }
    }

    fn blocked(capture: &Value, reason: String) -> Self {
        SessionOutput {
            reason: Some(reason),
            ..Self::saved(capture)
        }
    }
}

/// One answer's verdict in the settle.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// The split was rejected: remember this key, then ask again (the
    /// request becomes the shared one).
    SplitRejected(String),
    /// The stream steps down: ask again with this session config.
    StepDown { config: Value, stepped: SteppedDown },
    /// The answer for the start.
    Done(SessionOutput),
}

const RECORDING_4K_STEP_DOWN: &str = "This computer can't preserve the selected 4K recording while streaming. Choose 1080p recording or turn off streaming.";
const VERTICAL_NEEDS_MATCHING: &str = "The recording and horizontal stream must use matching quality when also streaming vertically. Use one stream orientation or match their quality.";

/// What stays the same across one settle's attempts.
#[derive(Debug, Clone, Copy)]
pub struct Settle<'a> {
    /// The saved capture config, with the sent streaming.
    pub saved: &'a Value,
    pub suppress_captions: bool,
    /// The split keys known rejected.
    pub rejected: &'a BTreeSet<String>,
    pub performance: Option<&'a PerformanceCheckState>,
}

/// The settle loop's body (`settleGoLiveSessionOutput` from the probe's
/// answer on): `config` is this attempt's capture config (stepped video and
/// streaming once a step-down was taken), `stepped` the step-down taken.
pub fn decide(
    settle: &Settle<'_>,
    config: &Value,
    request: &TopologyRequest,
    result: &Value,
    stepped: Option<&SteppedDown>,
) -> Step {
    let Settle {
        saved,
        suppress_captions,
        rejected,
        performance,
    } = *settle;
    if split_rejected(result) {
        let key = super::ready::probe_key(&request.params);
        let mut next = rejected.clone();
        next.insert(key.clone());
        // No shared plan for this session either: say what to change.
        if topology_request(config, suppress_captions, &next)
            .is_some_and(|again| has_role(&again.params, "stream"))
        {
            return Step::Done(SessionOutput::blocked(saved, SPLIT_UNAVAILABLE.to_string()));
        }
        return Step::SplitRejected(key);
    }
    let config_targets = targets::targets(config);
    let simulcast = simulcast(config, &config_targets);
    let saved_recording = plan::recording_video(saved);
    let recording_4k =
        record_enabled(saved) && saved_recording.width.min(saved_recording.height) >= 2160;
    let mut advice = if simulcast {
        None
    } else {
        serde_json::from_value::<VideoSettings>(request.params["streamProfile"].clone())
            .ok()
            .and_then(|stream| {
                go_live_output::stream_performance_advice(
                    &stream,
                    result["effectiveEncodeBackend"].as_str(),
                    &config["streaming"],
                    performance,
                )
            })
    };
    // A headroom step-down is a default, not a necessity: it never refuses a
    // 4K recording that ran before.
    if recording_4k
        && matches!(
            advice,
            Some(OutputAdvice::StepDown {
                reason: StepDownReason::GoLiveHeadroom,
                ..
            })
        )
    {
        advice = None;
    }
    if let Some(OutputAdvice::StepDown {
        reason,
        requested,
        video: target,
    }) = &advice
    {
        if recording_4k {
            return Step::Done(SessionOutput::blocked(
                saved,
                RECORDING_4K_STEP_DOWN.to_string(),
            ));
        }
        if stepped.is_none() {
            // One encode on the CPU: the recording shares the stepped profile.
            let target = video(target);
            let mut next = config.clone();
            next["streaming"] = streaming_at_stepped_down(&config["streaming"], &target);
            next["video"] = video_json(&target);
            return Step::StepDown {
                config: next,
                stepped: SteppedDown {
                    reason: *reason,
                    requested: video(requested),
                    video: target,
                },
            };
        }
    }
    let session_video = request
        .shared_fallback
        .clone()
        .unwrap_or_else(|| plan::recording_video(config));
    let streaming = plan::streaming_of(config, &config_targets);
    let resolved_plan = plan::resolve(
        &session_video,
        &streaming,
        record_enabled(config),
        simulcast,
        has_role(&request.params, "stream"),
    );
    let mut resolved: Vec<(String, Video)> = resolved_plan
        .targets
        .iter()
        .map(|(id, _, _, video)| (id.clone(), video.clone()))
        .collect();
    if simulcast {
        let vertical = plan::simulcast_video(&session_video, &streaming);
        for target in config_targets
            .iter()
            .filter(|target| target.enabled && target.vertical())
        {
            match resolved.iter_mut().find(|(id, _)| *id == target.id) {
                Some(entry) => entry.1 = vertical.clone(),
                None => resolved.push((target.id.clone(), vertical.clone())),
            }
        }
        if record_enabled(config)
            && !resolved_plan.targets.is_empty()
            && !same_profile(&session_video, &resolved_plan.stream_video)
        {
            return Step::Done(SessionOutput::blocked(
                saved,
                VERTICAL_NEEDS_MATCHING.to_string(),
            ));
        }
    }
    let effective = |id: &str| resolved.iter().find(|(rid, _)| rid == id).map(|(_, v)| v);
    let needs_overrides = config_targets.iter().any(|target| {
        effective(&target.id).is_some_and(|effective| {
            !same_profile(
                &plan::video_for_target(&session_video, &streaming, target),
                effective,
            )
        })
    });
    let mut session_streaming = config["streaming"].clone();
    if needs_overrides && let Some(list) = session_streaming["targets"].as_array_mut() {
        for target in list.iter_mut() {
            let id = target["id"].as_str().unwrap_or_default().to_string();
            if let Some(effective) = effective(&id) {
                target["outputPreset"] = json!(effective.preset);
                target["outputBitrateKbps"] = json!(effective.bitrate_kbps);
            }
        }
    }
    Step::Done(SessionOutput {
        reason: None,
        video: session_video,
        streaming: session_streaming,
        shared_fallback: if stepped.is_none() {
            request.shared_fallback.clone()
        } else {
            None
        },
        stepped_down: stepped.cloned(),
        below_floor: match &advice {
            Some(OutputAdvice::BelowFloor { floor }) => Some(video(floor)),
            _ => None,
        },
    })
}

/// "1080p · 30 fps" (`outputLabel`).
fn label(video: &Video) -> String {
    targets::format_quality(video.width, video.height, video.fps)
}

/// `goLiveStepDownDescription`.
pub fn step_down_description(stepped: &SteppedDown) -> String {
    match stepped.reason {
        StepDownReason::GoLiveHeadroom => {
            go_live_copy::headroom_step_down(&label(&stepped.video), &label(&stepped.requested))
        }
        StepDownReason::Encoder => go_live_copy::encoder_step_down(&label(&stepped.requested)),
    }
}

/// `goLiveSessionOutputNotice`: the one notice a session shows when its
/// output differs from the saved settings.
pub fn session_output_notice(output: &SessionOutput) -> Option<(String, String)> {
    if let Some(stepped) = &output.stepped_down {
        return Some((
            go_live_copy::streaming_at(&label(&stepped.video)),
            step_down_description(stepped),
        ));
    }
    output.shared_fallback.as_ref().map(|shared| {
        (
            go_live_copy::RECORDING_MATCHES_STREAM_NOTICE.to_string(),
            go_live_copy::shared_encode_notice(&shared.quality()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_protocol::{PerformanceCheckResult, PerformanceCheckRungVerdict};

    fn target(id: &str, extra: Value) -> Value {
        let mut target = json!({
            "id": id,
            "platform": "twitch",
            "label": id,
            "enabled": true,
            "authMode": "manual-rtmp",
            "serverUrl": "rtmp://127.0.0.1/live",
            "streamKeyPresent": true,
            "status": { "state": "ready" },
        });
        if let (Some(target), Some(extra)) = (target.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                target.insert(key.clone(), value.clone());
            }
        }
        target
    }

    fn capture(recording: (&str, u32, u32, u32, u32), targets: Vec<Value>, preset: &str) -> Value {
        let ids: Vec<Value> = targets.iter().map(|t| t["id"].clone()).collect();
        json!({
            "recordEnabled": true,
            "streamEnabled": true,
            "layout": { "layoutPreset": "screen-camera-right" },
            "captions": { "enabled": false },
            "video": {
                "preset": recording.0, "width": recording.1, "height": recording.2,
                "fps": recording.3, "bitrateKbps": recording.4,
            },
            "streaming": {
                "enabled": true,
                "defaultOutputPreset": preset,
                "defaultBitrateKbps": 6000,
                "enabledTargetIds": ids,
                "targets": targets,
            },
        })
    }

    fn ready(params: &Value, bridge: &str, backend: &str) -> Value {
        json!({
            "streamProfile": params["streamProfile"],
            "outputRoles": params["outputRoles"],
            "effectiveBridgeOutput": bridge,
            "effectiveEncodeBackend": backend,
            "probeState": "passed",
        })
    }

    /// Plan 088 S6: a rejected split becomes one shared encode at the
    /// destinations' profile; the recording follows it for this session.
    #[test]
    fn a_rejected_split_shares_one_encode_at_the_destinations_profile() {
        // A 1440p recording beside a 1080p stream asks for a split.
        let saved = capture(
            ("tutorial-1440p30", 2560, 1440, 30, 8000),
            vec![target("tw", json!({}))],
            "stream-safe-1080p30",
        );
        let none = BTreeSet::new();
        let request = topology_request(&saved, false, &none).unwrap();
        assert_eq!(
            request.params["outputRoles"],
            json!(["recording", "stream"])
        );
        assert_eq!(request.shared_fallback, None);
        let rejected = ready(&request.params, "raw-yuv420p", "software-x264");
        let step = decide(
            &Settle {
                saved: &saved,
                suppress_captions: false,
                rejected: &none,
                performance: None,
            },
            &saved,
            &request,
            &rejected,
            None,
        );
        let Step::SplitRejected(key) = step else {
            panic!("the split is rejected, got {step:?}");
        };
        let keys = BTreeSet::from([key]);
        let shared = topology_request(&saved, false, &keys).unwrap();
        assert_eq!(shared.params["outputRoles"], json!(["shared"]));
        assert_eq!(shared.params["streamProfile"]["height"], json!(1080));
        assert_eq!(shared.params["recordingProfile"]["height"], json!(1080));
        let answer = ready(&shared.params, "raw-yuv420p", "software-x264");
        let Step::Done(output) = decide(
            &Settle {
                saved: &saved,
                suppress_captions: false,
                rejected: &keys,
                performance: None,
            },
            &saved,
            &shared,
            &answer,
            None,
        ) else {
            panic!("the shared plan goes");
        };
        assert_eq!(output.reason, None);
        assert_eq!((output.video.width, output.video.height), (1920, 1080));
        let fallback = output
            .shared_fallback
            .clone()
            .expect("the recording follows");
        assert_eq!(fallback.height, 1080);
        assert_eq!(
            session_output_notice(&output),
            Some((
                "Recording will match the stream.".to_string(),
                "This computer can't encode a separate recording while streaming, so both use 1080p · 30 fps · 6 Mbps.".to_string()
            ))
        );
    }

    /// No shared plan exists when the destinations disagree: the start says
    /// what to change.
    #[test]
    fn destinations_that_disagree_keep_the_split_refusal() {
        let saved = capture(
            ("tutorial-1440p30", 2560, 1440, 30, 8000),
            vec![
                target("tw", json!({})),
                target(
                    "kick",
                    json!({ "platform": "kick", "outputPreset": "tutorial-720p30" }),
                ),
            ],
            "stream-safe-1080p30",
        );
        assert_eq!(shared_encode_fallback_video(&saved), None);
        let none = BTreeSet::new();
        let request = topology_request(&saved, false, &none).unwrap();
        let rejected = ready(&request.params, "raw-yuv420p", "software-x264");
        match decide(
            &Settle {
                saved: &saved,
                suppress_captions: false,
                rejected: &none,
                performance: None,
            },
            &saved,
            &request,
            &rejected,
            None,
        ) {
            Step::Done(output) => assert_eq!(output.reason.as_deref(), Some(SPLIT_UNAVAILABLE)),
            step => panic!("expected the refusal, got {step:?}"),
        }
    }

    fn measured(recommended: &str, cpu: bool) -> PerformanceCheckState {
        let preset = Video::preset(recommended).unwrap();
        let result: PerformanceCheckResult = serde_json::from_value(json!({
            "capabilityKey": "performance-check-v2:test",
            "checkedAt": "2026-12-03T00:00:00Z",
            "appVersion": "0.0.0",
            "durationMs": 1,
            "recommended": video_json(&preset),
            "belowFloor": false,
            "rungs": [
                { "video": video_json(&Video::preset("tutorial-1080p30").unwrap()),
                  "verdict": if cpu { "passed" } else { "failed" },
                  "compositorBackend": if cpu { "cpu" } else { "metal" } },
                { "video": video_json(&preset), "verdict": "passed",
                  "compositorBackend": if cpu { "cpu" } else { "metal" } },
            ],
        }))
        .unwrap();
        let _ = PerformanceCheckRungVerdict::Passed;
        serde_json::from_value(json!({ "running": false, "stale": false, "result": result }))
            .unwrap()
    }

    /// Plan 090 D2: a CPU encoder that can't hold 1080p steps the stream
    /// (and the recording that shares its encode) down to what held.
    #[test]
    fn a_software_encoder_steps_the_stream_down_to_what_held() {
        let saved = capture(
            ("tutorial-1080p30", 1920, 1080, 30, 6000),
            vec![target("tw", json!({}))],
            "stream-safe-1080p30",
        );
        let none = BTreeSet::new();
        let perf = measured("tutorial-720p30", false);
        let request = topology_request(&saved, false, &none).unwrap();
        let answer = ready(&request.params, "nv12", "software-x264");
        let Step::StepDown { config, stepped } = decide(
            &Settle {
                saved: &saved,
                suppress_captions: false,
                rejected: &none,
                performance: Some(&perf),
            },
            &saved,
            &request,
            &answer,
            None,
        ) else {
            panic!("a step-down");
        };
        assert_eq!(stepped.reason, StepDownReason::Encoder);
        assert_eq!((stepped.video.width, stepped.video.fps), (1280, 30));
        assert_eq!(config["video"]["height"], json!(720));
        assert_eq!(
            config["streaming"]["targets"][0]["outputPreset"],
            json!("tutorial-720p30")
        );
        // Again at the stepped profile: the start's answer.
        let again = topology_request(&config, false, &none).unwrap();
        assert_eq!(again.params["streamProfile"]["height"], json!(720));
        let answer = ready(&again.params, "nv12", "software-x264");
        let Step::Done(output) = decide(
            &Settle {
                saved: &saved,
                suppress_captions: false,
                rejected: &none,
                performance: Some(&perf),
            },
            &config,
            &again,
            &answer,
            Some(&stepped),
        ) else {
            panic!("done");
        };
        assert_eq!(output.reason, None);
        assert_eq!(output.video.height, 720);
        assert_eq!(
            output.streaming["targets"][0]["outputPreset"],
            json!("tutorial-720p30")
        );
        assert_eq!(output.shared_fallback, None);
        assert_eq!(
            session_output_notice(&output),
            Some((
                "Streaming at 720p · 30 fps".to_string(),
                "This computer can't encode 1080p · 30 fps in real time, so this session uses the largest output that held steady in its performance check.".to_string()
            ))
        );
        // A 4K recording is never stepped down silently.
        let four_k = capture(
            ("record-4k30", 3840, 2160, 30, 30000),
            vec![target("tw", json!({}))],
            "stream-safe-1080p30",
        );
        let request = topology_request(&four_k, false, &none).unwrap();
        let answer = ready(&request.params, "nv12", "software-x264");
        match decide(
            &Settle {
                saved: &four_k,
                suppress_captions: false,
                rejected: &none,
                performance: Some(&perf),
            },
            &four_k,
            &request,
            &answer,
            None,
        ) {
            Step::Done(output) => {
                assert_eq!(output.reason.as_deref(), Some(RECORDING_4K_STEP_DOWN))
            }
            step => panic!("expected the 4K refusal, got {step:?}"),
        }
    }

    #[test]
    fn a_hardware_encoder_or_a_held_stream_goes_out_as_saved() {
        let saved = capture(
            ("tutorial-1080p30", 1920, 1080, 30, 6000),
            vec![target("tw", json!({}))],
            "stream-safe-1080p30",
        );
        let none = BTreeSet::new();
        let perf = measured("tutorial-720p30", false);
        let request = topology_request(&saved, false, &none).unwrap();
        let answer = ready(&request.params, "nv12", "video-toolbox");
        let Step::Done(output) = decide(
            &Settle {
                saved: &saved,
                suppress_captions: false,
                rejected: &none,
                performance: Some(&perf),
            },
            &saved,
            &request,
            &answer,
            None,
        ) else {
            panic!("done");
        };
        assert_eq!(output.reason, None);
        assert_eq!(output.video.height, 1080);
        assert_eq!(output.stepped_down, None);
        assert_eq!(session_output_notice(&output), None);
    }

    #[test]
    fn the_stepped_streaming_keeps_vertical_and_off_destinations() {
        let streaming = json!({
            "defaultOutputPreset": "stream-safe-1080p30",
            "targets": [
                { "id": "a", "enabled": true },
                { "id": "v", "enabled": true, "outputOrientation": "vertical", "outputPreset": "vertical-1080x1920" },
                { "id": "off", "enabled": false },
            ],
        });
        let next =
            streaming_at_stepped_down(&streaming, &Video::preset("tutorial-720p30").unwrap());
        assert_eq!(next["defaultOutputPreset"], json!("tutorial-720p30"));
        assert_eq!(next["defaultBitrateKbps"], json!(4000));
        assert_eq!(next["targets"][0]["outputPreset"], json!("tutorial-720p30"));
        assert_eq!(
            next["targets"][1]["outputPreset"],
            json!("vertical-1080x1920")
        );
        assert!(next["targets"][2].get("outputPreset").is_none());
    }
}
