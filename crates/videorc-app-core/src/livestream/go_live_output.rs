//! Plan 090's word on the stream before Go Live (P833): Electron's
//! `lib/go-live-output.ts` (`softwareStreamAdvice`,
//! `cpuCompositorStreamAdvice`, `streamPerformanceAdvice`,
//! `streamQualityUntouched`, `goLiveStepDownDescription`) and the dialog's
//! `GoLiveOutputAdvice` alert.
//!
//! The advice reads the output check this Go Live settled (its stream
//! profile and encode backend, kept on `GoLiveState::output_check`) and the
//! performance check's measurement. Only a stream this computer encodes or
//! composes on the CPU is advised; a hardware encoder's profile is the
//! streamer's call.
//!
//! What the start does about it (the step-down, the shared encode) is
//! `session_output`'s settle; [`go_live_alert`] says it in the dialog.

use serde_json::{Value, json};
use videorc_protocol::{
    CompositorBackend, PerformanceCheckRungVerdict, PerformanceCheckState, VideoSettings,
};

use super::go_live_copy;
use crate::studio::capture_config::VIDEO_PRESETS;
use crate::studio::inspector::format_video_quality;
use crate::studio::performance_check::{
    OutputVerdict, cpu_output_verdict, cpu_recommendation, is_untrusted,
};

/// `SOFTWARE_ENCODE_BACKENDS`.
const SOFTWARE_ENCODE_BACKENDS: [&str; 3] = [
    "software-open-h264",
    "software-media-foundation",
    "software-x264",
];

/// `GO_LIVE_CPU_COMPOSITOR_HEADROOM`: a stream size counts as held while
/// live only when a rung of at least this much more work passed.
pub const GO_LIVE_CPU_COMPOSITOR_HEADROOM: f64 = 1.5;
/// `GO_LIVE_CPU_COMPOSITOR_DEFAULT`.
const GO_LIVE_CPU_COMPOSITOR_DEFAULT: &str = "tutorial-720p30";
/// A stream never goes out above the provider-safe rate.
const PROVIDER_SAFE_KBPS: u32 = 6000;

/// Why a stream would step down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepDownReason {
    /// The CPU encoder can't keep up.
    Encoder,
    /// The compositor runs on the CPU and the check found no room for the
    /// stream beside the recording; the quality was never picked.
    GoLiveHeadroom,
}

/// `SoftwareStreamAdvice`.
#[derive(Debug, Clone, PartialEq)]
pub enum OutputAdvice {
    StepDown {
        reason: StepDownReason,
        requested: VideoSettings,
        video: VideoSettings,
    },
    /// A stream size the streamer picked that the CPU compositor has no
    /// measured headroom for while live: warn, never move it.
    GoLiveHeavy {
        requested: VideoSettings,
        video: VideoSettings,
    },
    /// Nothing held steady, not even the floor.
    BelowFloor { floor: VideoSettings },
}

/// `outputLabel`: "1080p · 30 fps".
pub fn output_label(video: &VideoSettings) -> String {
    format_video_quality(video.width, video.height, video.fps)
}

fn pixels(video: &VideoSettings) -> u64 {
    u64::from(video.width) * u64::from(video.height)
}

fn pixel_rate(video: &VideoSettings) -> f64 {
    pixels(video) as f64 * f64::from(video.fps)
}

fn preset_name(video: &VideoSettings) -> String {
    serde_json::to_value(&video.preset)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// `videoPresets[name]`.
fn preset_video(name: &str) -> Option<VideoSettings> {
    let (_, width, height, fps, kbps) = VIDEO_PRESETS.iter().find(|preset| preset.0 == name)?;
    serde_json::from_value(json!({
        "preset": name,
        "width": width,
        "height": height,
        "fps": fps,
        "bitrateKbps": kbps,
    }))
    .ok()
}

fn provider_safe(video: VideoSettings) -> VideoSettings {
    VideoSettings {
        bitrate_kbps: video.bitrate_kbps.min(PROVIDER_SAFE_KBPS),
        ..video
    }
}

/// `softwareStreamAdvice` (plan 090 D2/B3): a stream the CPU encodes, when
/// the trusted, fresh measurement says it can't hold it. Portrait streams
/// are left alone; the ladder is landscape.
pub fn software_stream_advice(
    stream_video: &VideoSettings,
    encode_backend: Option<&str>,
    state: Option<&PerformanceCheckState>,
) -> Option<OutputAdvice> {
    let state = state?;
    let result = state.result.as_ref()?;
    if state.stale
        || is_untrusted(result)
        || !encode_backend.is_some_and(|backend| SOFTWARE_ENCODE_BACKENDS.contains(&backend))
        || stream_video.width < stream_video.height
    {
        return None;
    }
    // The CPU encodes this stream, so the cap and the floor are the CPU
    // ladder's, not the take's (#3117).
    let (cpu_recommended, cpu_below_floor) = cpu_recommendation(result);
    if cpu_below_floor {
        return Some(OutputAdvice::BelowFloor {
            floor: cpu_recommended,
        });
    }
    let name = preset_name(&cpu_recommended);
    let recommended = preset_video(&name).filter(|_| name != "custom")?;
    if cpu_output_verdict(stream_video, Some(result)) != OutputVerdict::TooHeavy
        || pixels(stream_video) < pixels(&recommended)
        || stream_video.fps < recommended.fps
        || (pixels(stream_video) == pixels(&recommended) && stream_video.fps == recommended.fps)
    {
        return None;
    }
    Some(OutputAdvice::StepDown {
        reason: StepDownReason::Encoder,
        requested: stream_video.clone(),
        video: provider_safe(recommended),
    })
}

/// `streamQualityUntouched`: the shipped default and no destination with
/// its own quality.
pub fn stream_quality_untouched(streaming: &Value) -> bool {
    streaming["defaultOutputPreset"] == "tutorial-1080p30"
        && streaming["targets"].as_array().is_none_or(|targets| {
            targets.iter().all(|target| {
                target["enabled"] != Value::Bool(true) || target["outputPreset"].is_null()
            })
        })
}

/// `cpuCompositorStreamAdvice`: Go Live on a CPU compositor (Linux,
/// Windows' CPU fallback) without measured headroom for the stream.
pub fn cpu_compositor_stream_advice(
    stream_video: &VideoSettings,
    streaming: &Value,
    state: Option<&PerformanceCheckState>,
) -> Option<OutputAdvice> {
    let state = state?;
    let result = state.result.as_ref()?;
    let cpu = |rung: &videorc_protocol::PerformanceCheckRung| {
        matches!(
            rung.compositor_backend,
            Some(CompositorBackend::Cpu | CompositorBackend::CpuFallback)
        )
    };
    if state.stale
        || is_untrusted(result)
        || stream_video.width < stream_video.height
        || !result.rungs.iter().any(cpu)
        || result.rungs.iter().any(|rung| {
            rung.verdict == PerformanceCheckRungVerdict::Passed
                && pixel_rate(&rung.video)
                    >= GO_LIVE_CPU_COMPOSITOR_HEADROOM * pixel_rate(stream_video)
        })
    {
        return None;
    }
    let fallback = preset_video(GO_LIVE_CPU_COMPOSITOR_DEFAULT)?;
    // What the CPU compositor held, not what a take on D3D11 did (#3117).
    let name = preset_name(&cpu_recommendation(result).0);
    let target = preset_video(&name)
        .filter(|recommended| name != "custom" && pixel_rate(recommended) < pixel_rate(&fallback))
        .unwrap_or(fallback);
    if pixel_rate(stream_video) <= pixel_rate(&target) {
        return None;
    }
    let video = provider_safe(target);
    Some(if stream_quality_untouched(streaming) {
        OutputAdvice::StepDown {
            reason: StepDownReason::GoLiveHeadroom,
            requested: stream_video.clone(),
            video,
        }
    } else {
        OutputAdvice::GoLiveHeavy {
            requested: stream_video.clone(),
            video,
        }
    })
}

/// `streamPerformanceAdvice`.
pub fn stream_performance_advice(
    stream_video: &VideoSettings,
    encode_backend: Option<&str>,
    streaming: &Value,
    state: Option<&PerformanceCheckState>,
) -> Option<OutputAdvice> {
    software_stream_advice(stream_video, encode_backend, state)
        .or_else(|| cpu_compositor_stream_advice(stream_video, streaming, state))
}

/// The dialog's advice for this Go Live (`streamPerformanceAdvice` once the
/// output check is ready, never while both orientations stream): the
/// check's stream profile and encode backend, the sent streaming settings
/// and the measurement.
pub fn go_live_advice(
    output_check: Option<&Value>,
    simulcast: bool,
    sent_streaming: &Value,
    state: Option<&PerformanceCheckState>,
) -> Option<OutputAdvice> {
    if simulcast {
        return None;
    }
    let check = output_check?;
    let stream_video: VideoSettings =
        serde_json::from_value(check["streamProfile"].clone()).ok()?;
    stream_performance_advice(
        &stream_video,
        check["effectiveEncodeBackend"].as_str(),
        sent_streaming,
        state,
    )
}

/// One `GoLiveOutputAdvice` alert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputAlert {
    /// `warning` (it may stutter) or the default (advice).
    pub warning: bool,
    pub title: String,
    pub description: String,
}

/// `GoLiveOutputAdvice`: what this computer changes about the stream before
/// it starts. A warning when nothing held ("This computer may not keep up")
/// or a picked quality has no room ("… may stutter while live"); the
/// step-down the session takes ("Streaming at …"); or the recording riding
/// the stream's one encode ("Recording will match the stream"). Quiet when
/// the saved settings go out as is. `stepped` and `shared` are the settled
/// session's (`session_output`); `record` is whether this Go Live records.
pub fn go_live_alert(
    advice: Option<&OutputAdvice>,
    stepped: Option<&super::session_output::SteppedDown>,
    shared: Option<&super::plan::Video>,
    record: bool,
) -> Option<OutputAlert> {
    match advice {
        Some(OutputAdvice::BelowFloor { floor }) => {
            return Some(OutputAlert {
                warning: true,
                title: go_live_copy::MAY_NOT_KEEP_UP.to_string(),
                description: go_live_copy::below_floor_advice(&output_label(floor)),
            });
        }
        Some(OutputAdvice::GoLiveHeavy { requested, video }) => {
            return Some(OutputAlert {
                warning: true,
                title: go_live_copy::may_stutter_live(&output_label(requested)),
                description: go_live_copy::go_live_heavy_advice(&output_label(video)),
            });
        }
        _ => {}
    }
    let label =
        |video: &super::plan::Video| format_video_quality(video.width, video.height, video.fps);
    if let Some(stepped) = stepped {
        let description = match stepped.reason {
            StepDownReason::GoLiveHeadroom => format!(
                "{}{}",
                super::session_output::step_down_description(stepped),
                if record {
                    go_live_copy::RECORDING_USES_IT_TOO
                } else {
                    ""
                }
            ),
            StepDownReason::Encoder => {
                go_live_copy::encoder_step_down_dialog(&label(&stepped.requested), record)
            }
        };
        return Some(OutputAlert {
            warning: false,
            title: go_live_copy::streaming_at(&label(&stepped.video)),
            description,
        });
    }
    shared.filter(|_| record).map(|shared| OutputAlert {
        warning: false,
        title: go_live_copy::RECORDING_MATCHES_STREAM.to_string(),
        description: go_live_copy::shared_encode_dialog(&shared.quality()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_protocol::{PerformanceCheckResult, PerformanceCheckRung};

    fn video(preset: &str) -> VideoSettings {
        preset_video(preset).unwrap()
    }

    fn rung(preset: &str, verdict: PerformanceCheckRungVerdict, cpu: bool) -> PerformanceCheckRung {
        serde_json::from_value(json!({
            "video": video(preset),
            "verdict": verdict,
            "compositorBackend": if cpu { "cpu" } else { "metal" },
            "reasons": [],
        }))
        .unwrap()
    }

    fn state(
        recommended: &str,
        below_floor: bool,
        rungs: Vec<PerformanceCheckRung>,
    ) -> PerformanceCheckState {
        let result: PerformanceCheckResult = serde_json::from_value(json!({
            "capabilityKey": "performance-check-v2:test",
            "checkedAt": "2026-12-03T00:00:00Z",
            "appVersion": "0.0.0",
            "durationMs": 1,
            "recommended": video(recommended),
            "belowFloor": below_floor,
            "rungs": rungs,
        }))
        .unwrap();
        serde_json::from_value(json!({ "running": false, "stale": false, "result": result }))
            .unwrap()
    }

    /// #3117 review: the software cap and the Go Live headroom are the CPU's
    /// evidence. Where the check also measured the take's D3D11 path and it
    /// disagrees, they still read each rung's own verdict.
    #[test]
    fn the_cpus_readers_keep_the_cpu_verdict_beside_a_d3d11_one() {
        use PerformanceCheckRungVerdict::{Failed, Passed};
        let on_both = |preset: &str, cpu, d3d11| {
            let mut both = rung(preset, cpu, true);
            both.d3d11 = Some(Box::new(rung(preset, d3d11, false)));
            both
        };
        // The CPU holds 1080p30, a take on D3D11 only 720p30.
        let measured = state(
            "tutorial-720p30",
            false,
            vec![
                on_both("tutorial-1080p30", Passed, Failed),
                on_both("tutorial-720p30", Passed, Passed),
            ],
        );
        assert_eq!(
            software_stream_advice(
                &video("stream-safe-1080p30"),
                Some("software-x264"),
                Some(&measured)
            ),
            None,
            "the CPU held 1080p30, so a software stream at it is left alone"
        );
        // The CPU's 1080p30 pass is 2.25x a 720p30 stream: headroom.
        let untouched = json!({ "defaultOutputPreset": "tutorial-1080p30", "targets": [] });
        assert_eq!(
            cpu_compositor_stream_advice(&video("tutorial-720p30"), &untouched, Some(&measured)),
            None
        );

        // Review of #3120: the recommendation itself differs. A take holds
        // 1080p30 on D3D11; the CPU compositor holds only 540p30.
        let cpu_weaker = state(
            "tutorial-1080p30",
            false,
            vec![
                on_both("tutorial-1080p30", Failed, Passed),
                rung("tutorial-720p30", Failed, true),
                rung("tutorial-540p30", Passed, true),
            ],
        );
        let stepped_to = |advice: Option<OutputAdvice>| match advice {
            Some(OutputAdvice::StepDown { reason, video, .. }) => {
                Some((reason, video.width, video.height, video.fps))
            }
            _ => None,
        };
        // The take's 1080p30 used to leave this software stream alone, and
        // to cap a 4K request at 1080p30, which the CPU cannot hold.
        for stream in ["stream-safe-1080p30", "record-4k30"] {
            assert_eq!(
                stepped_to(software_stream_advice(
                    &video(stream),
                    Some("software-x264"),
                    Some(&cpu_weaker)
                )),
                Some((StepDownReason::Encoder, 960, 540, 30)),
                "{stream}"
            );
        }
        // Go Live: the smaller output the CPU held, not the 720p30 default.
        assert_eq!(
            stepped_to(cpu_compositor_stream_advice(
                &video("tutorial-1080p30"),
                &untouched,
                Some(&cpu_weaker)
            )),
            Some((StepDownReason::GoLiveHeadroom, 960, 540, 30))
        );

        // The CPU compositor holds 1080p30; a take on D3D11 only 540p30.
        let cpu_stronger = state(
            "tutorial-540p30",
            false,
            vec![
                on_both("tutorial-1080p30", Passed, Failed),
                on_both("tutorial-720p30", Passed, Failed),
                on_both("tutorial-540p30", Passed, Passed),
            ],
        );
        assert_eq!(
            software_stream_advice(
                &video("stream-safe-1080p30"),
                Some("software-x264"),
                Some(&cpu_stronger)
            ),
            None,
            "the take's 540p30 is no cap for a stream the CPU held"
        );
        // No headroom for a 1080p30 stream: 720p30, not the take's 540p30.
        assert_eq!(
            stepped_to(cpu_compositor_stream_advice(
                &video("tutorial-1080p30"),
                &untouched,
                Some(&cpu_stronger)
            )),
            Some((StepDownReason::GoLiveHeadroom, 1280, 720, 30))
        );

        // Nothing held on the CPU: its floor, though a take held 720p30.
        let cpu_nothing = state(
            "tutorial-720p30",
            false,
            vec![
                on_both("tutorial-720p30", Failed, Passed),
                rung("tutorial-540p30", Failed, true),
            ],
        );
        assert!(matches!(
            software_stream_advice(
                &video("stream-safe-1080p30"),
                Some("software-x264"),
                Some(&cpu_nothing)
            ),
            Some(OutputAdvice::BelowFloor { floor }) if (floor.width, floor.height) == (960, 540)
        ));
    }

    /// P833: a CPU encoder that can't hold the stream; nothing held at all.
    #[test]
    fn a_software_encoder_that_cant_keep_up_warns() {
        use PerformanceCheckRungVerdict::{Failed, Passed};
        let measured = state(
            "tutorial-720p30",
            false,
            vec![
                rung("tutorial-1080p30", Failed, false),
                rung("tutorial-720p30", Passed, false),
            ],
        );
        let stream = video("stream-safe-1080p30");
        let advice = software_stream_advice(&stream, Some("software-x264"), Some(&measured));
        assert!(matches!(
            advice,
            Some(OutputAdvice::StepDown {
                reason: StepDownReason::Encoder,
                ..
            })
        ));
        // The advice alone says nothing: the settled session's step-down does.
        assert_eq!(go_live_alert(advice.as_ref(), None, None, true), None);
        let Some(OutputAdvice::StepDown {
            requested,
            video: held,
            ..
        }) = &advice
        else {
            unreachable!()
        };
        let stepped = super::super::session_output::SteppedDown {
            reason: StepDownReason::Encoder,
            requested: super::super::session_output::video(requested),
            video: super::super::session_output::video(held),
        };
        assert_eq!(
            go_live_alert(advice.as_ref(), Some(&stepped), None, true),
            Some(OutputAlert {
                warning: false,
                title: "Streaming at 720p · 30 fps".into(),
                description: "This computer can't encode 1080p · 30 fps in real time, so this session uses the largest output that held steady in its performance check, for the recording too. Your saved settings stay as they are.".into(),
            })
        );
        // A hardware encoder's stream is the streamer's call.
        assert_eq!(
            software_stream_advice(&stream, Some("video-toolbox"), Some(&measured)),
            None
        );

        let floor = state(
            "tutorial-540p30",
            true,
            vec![rung("tutorial-540p30", Failed, false)],
        );
        let advice = software_stream_advice(&stream, Some("software-open-h264"), Some(&floor));
        let alert = go_live_alert(advice.as_ref(), None, None, true).unwrap();
        assert_eq!(alert.title, "This computer may not keep up");
        assert_eq!(
            alert.description,
            "Nothing held steady in its performance check, not even 540p · 30 fps. Viewers will likely see a stuttering picture. Close other apps, or check again in Output."
        );
    }

    /// P833: a CPU compositor without headroom: a picked quality is warned
    /// about; the untouched default steps down ("Streaming at …").
    #[test]
    fn a_cpu_compositor_without_headroom_warns_it_may_stutter() {
        use PerformanceCheckRungVerdict::Passed;
        let measured = state(
            "tutorial-1080p30",
            false,
            vec![rung("tutorial-1080p30", Passed, true)],
        );
        let stream = video("stream-safe-1080p30");
        let picked = json!({ "defaultOutputPreset": "stream-safe-1080p30", "targets": [] });
        let advice = cpu_compositor_stream_advice(&stream, &picked, Some(&measured));
        assert!(matches!(advice, Some(OutputAdvice::GoLiveHeavy { .. })));
        let alert = go_live_alert(advice.as_ref(), None, None, true).unwrap();
        assert_eq!(alert.title, "1080p · 30 fps may stutter while live");
        assert_eq!(
            alert.description,
            "Going live takes about twice the work of a recording on this computer, and its performance check found no room for that. Viewers may see a stuttering picture. 720p · 30 fps holds steady."
        );

        let untouched = json!({
            "defaultOutputPreset": "tutorial-1080p30",
            "targets": [{ "enabled": true, "outputPreset": null }],
        });
        assert!(stream_quality_untouched(&untouched));
        let advice = cpu_compositor_stream_advice(&stream, &untouched, Some(&measured));
        assert!(matches!(
            advice,
            Some(OutputAdvice::StepDown {
                reason: StepDownReason::GoLiveHeadroom,
                ..
            })
        ));
        let stepped = super::super::session_output::SteppedDown {
            reason: StepDownReason::GoLiveHeadroom,
            requested: super::super::session_output::video(&stream),
            video: super::super::session_output::video(&video("tutorial-720p30")),
        };
        let alert = go_live_alert(advice.as_ref(), Some(&stepped), None, true).unwrap();
        assert_eq!(alert.title, "Streaming at 720p · 30 fps");
        assert_eq!(
            alert.description,
            "Going live takes about twice the work of a recording on this computer, so this session streams at 720p · 30 fps. Pick 1080p · 30 fps in Destinations → Output quality to stream at it anyway. The recording uses it too."
        );

        // A GPU compositor, or a rung with the headroom, says nothing.
        let gpu = state(
            "tutorial-1080p30",
            false,
            vec![rung("tutorial-1080p30", Passed, false)],
        );
        assert_eq!(
            cpu_compositor_stream_advice(&stream, &picked, Some(&gpu)),
            None
        );
        let roomy = state(
            "tutorial-1440p30",
            false,
            vec![rung("tutorial-1440p30", Passed, true)],
        );
        assert_eq!(
            cpu_compositor_stream_advice(&stream, &picked, Some(&roomy)),
            None
        );
    }

    #[test]
    fn the_dialog_reads_the_kept_output_check_and_stays_quiet_otherwise() {
        use PerformanceCheckRungVerdict::Passed;
        let measured = state(
            "tutorial-1080p30",
            false,
            vec![rung("tutorial-1080p30", Passed, true)],
        );
        let picked = json!({ "defaultOutputPreset": "stream-safe-1080p30", "targets": [] });
        let check = json!({
            "streamProfile": video("stream-safe-1080p30"),
            "effectiveEncodeBackend": "software-x264",
            "outputRoles": ["shared"],
        });
        assert!(go_live_advice(Some(&check), false, &picked, Some(&measured)).is_some());
        // Both orientations, no check yet, or no measurement: nothing.
        assert_eq!(
            go_live_advice(Some(&check), true, &picked, Some(&measured)),
            None
        );
        assert_eq!(go_live_advice(None, false, &picked, Some(&measured)), None);
        assert_eq!(go_live_advice(Some(&check), false, &picked, None), None);
        assert_eq!(go_live_alert(None, None, None, true), None);
        // The recording rides the stream's one encode (only while it records).
        let shared = super::super::plan::Video::preset("stream-safe-1080p30").unwrap();
        assert_eq!(
            go_live_alert(None, None, Some(&shared), true),
            Some(OutputAlert {
                warning: false,
                title: "Recording will match the stream".into(),
                description: "This computer can't encode a separate recording while streaming, so both use 1080p · 30 fps · 6 Mbps for this session.".into(),
            })
        );
        assert_eq!(go_live_alert(None, None, Some(&shared), false), None);
    }
}
