import {
  STREAM_OUTPUT_SPLIT_UNAVAILABLE_REASON,
  buildStreamOutputTopologyProbeParams,
  sameTopologyVideoProfile,
  streamOutputTopologyProbeRequestKey,
  streamOutputTopologyResultMatchesRequest,
  streamOutputTopologySplitRejected
} from '@/hooks/use-studio'

import type {
  EncodeBackend,
  PerformanceCheckState,
  StreamOutputTopologyProbeParams,
  StreamOutputTopologyProbeResult,
  StreamingSettings,
  VideoPreset,
  VideoSettings
} from '../../../shared/backend'
import {
  providerStreamOutputPlanOptions,
  resolveProviderStreamOutputPlan,
  simulcastArmed,
  simulcastStreamVideo,
  streamOutputVideoForTarget,
  videoPresets,
  type CaptureConfig,
  type ProviderStreamOutputPlanOptions
} from './capture'
import { formatVideoQuality } from './format-video'
import { streamOutputCheckFailureMessage } from './stream-output-check-message'
import {
  cpuOutputVerdict,
  cpuRecommendation,
  isUntrustedPerformanceCheckResult,
  outputLabel
} from './performance-check'

// Everything a livestream start decides about its own output (plan 090):
// which topology the host can run, whether the recording shares the stream's
// encode, and whether a CPU-encoded stream steps down to what this computer
// measurably holds. Loaded on the first Go Live, never at startup.

/**
 * The one profile a record+stream session can share when the host cannot run
 * a separate encoded stream role: the recording takes the destinations'
 * profile, whether that is above or below its own. Null when the destinations disagree with each other (the backend
 * resolves each destination from its own settings, so a recording override
 * alone cannot make that session share one encode) or when simulcast owns the
 * auxiliary role.
 */
export function sharedEncodeFallbackVideo(
  recording: VideoSettings,
  streaming: StreamingSettings | undefined,
  options: ProviderStreamOutputPlanOptions = {}
): VideoSettings | null {
  if (!streaming?.enabled || !options.recordEnabled || options.simulcastArmed) {
    return null
  }
  const targetVideos = streaming.targets
    .filter((target) => target.enabled)
    .map((target) => streamOutputVideoForTarget(recording, streaming, target))
  const [first] = targetVideos
  if (!first || !targetVideos.every((video) => sameTopologyVideoProfile(video, first))) {
    return null
  }
  // A requested 4K recording must not silently become HD on a shared encoder.
  if (
    Math.min(recording.width, recording.height) >= 2160 &&
    Math.min(first.width, first.height) < Math.min(recording.width, recording.height)
  )
    return null
  // The recording follows the destinations for this session, up or down
  // (plan 0016): planning with the saved recording would keep it as a shared
  // candidate, so a recording below the stream (Linux's default 720p record +
  // 1080p stream, or only a lower bitrate) made every shared plan the
  // recording's and Go Live was refused with no setting that could fix it.
  const shared = resolveProviderStreamOutputPlan({ ...first }, streaming, {
    ...options,
    separateEncodedOutputRoleAvailable: false
  }).streamVideo
  return sameTopologyVideoProfile(shared, first) ? { ...first } : null
}

export interface StreamOutputTopologyRequest {
  params: StreamOutputTopologyProbeParams
  /**
   * Set when the host rejected the separate stream role and sharing one
   * encode changes the recording: it takes this profile for the session. The
   * probe request and `session.start` must both use it.
   */
  sharedFallbackVideo: VideoSettings | null
}

/**
 * The topology a livestream start should probe and run. Starts from the
 * optimistic split request; once the host has rejected that exact split, it
 * re-plans as one shared encode at the destinations' profile instead of
 * leaving the user to match the bitrates by hand.
 */
export function resolveStreamOutputTopologyRequest(
  captureConfig: CaptureConfig,
  streaming: StreamingSettings,
  suppressCaptionsForSession: boolean,
  rejectedSplitRequestKeys: ReadonlySet<string>
): StreamOutputTopologyRequest {
  const params = buildStreamOutputTopologyProbeParams(
    captureConfig,
    streaming,
    suppressCaptionsForSession
  )
  if (
    params.outputRoles.includes('stream') &&
    rejectedSplitRequestKeys.has(streamOutputTopologyProbeRequestKey(params))
  ) {
    const video = sharedEncodeFallbackVideo(
      captureConfig.video,
      streaming,
      providerStreamOutputPlanOptions({ ...captureConfig, streaming })
    )
    // Captions burned into the stream only need a clean recording beside a
    // captioned stream, which one encode cannot give. Captions that are off
    // only pre-arm the split, and the backend never blocks a start for that.
    const needsCleanRecording =
      captureConfig.captions.enabled &&
      !suppressCaptionsForSession &&
      captureConfig.captions.burnTarget === 'stream'
    if (video && !needsCleanRecording) {
      return {
        params: {
          streamProfile: { ...video },
          recordingProfile: { ...video },
          outputRoles: ['shared']
        },
        sharedFallbackVideo: sameTopologyVideoProfile(video, captureConfig.video) ? null : video
      }
    }
  }
  return { params, sharedFallbackVideo: null }
}

const pixels = (video: Pick<VideoSettings, 'width' | 'height'>): number =>
  video.width * video.height

/** What the measured machine means for a livestream about to start. */
export type SoftwareStreamAdvice =
  | {
      /** The stream goes out at the largest output that held steady. */
      kind: 'step-down'
      /**
       * `encoder`: the CPU encoder can't keep up. `go-live-headroom`: the
       * compositor runs on the CPU and the check found no room for the
       * stream beside the recording, so an untouched default steps down.
       */
      reason: 'encoder' | 'go-live-headroom'
      requested: VideoSettings
      video: VideoSettings
    }
  | {
      /**
       * A stream size the user picked that the CPU compositor has no
       * measured headroom for while live: warn, never move it.
       */
      kind: 'go-live-heavy'
      requested: VideoSettings
      video: VideoSettings
    }
  | {
      /** Nothing held steady, not even the floor: warn, never pretend. */
      kind: 'below-floor'
      floor: VideoSettings
    }

const SOFTWARE_ENCODE_BACKENDS: readonly EncodeBackend[] = [
  'software-open-h264',
  'software-media-foundation',
  'software-x264'
]

/**
 * Plan 090 D2 / B3. Only a session that will encode on the CPU is advised:
 * a hardware encoder's stream profile is the user's call, and a stale or
 * untrusted measurement advises nothing. Portrait streams are left alone;
 * the ladder is landscape.
 */
export function softwareStreamAdvice({
  streamVideo,
  encodeBackend,
  state
}: {
  streamVideo: VideoSettings
  encodeBackend: EncodeBackend | undefined
  state: PerformanceCheckState | undefined
}): SoftwareStreamAdvice | null {
  const result = state?.result
  if (
    !result ||
    state.stale ||
    isUntrustedPerformanceCheckResult(result) ||
    !encodeBackend ||
    !SOFTWARE_ENCODE_BACKENDS.includes(encodeBackend) ||
    streamVideo.width < streamVideo.height
  ) {
    return null
  }
  // The CPU encodes this stream, so the cap and the floor are the CPU
  // ladder's, not the take's (#3117).
  const cpu = cpuRecommendation(result)
  if (cpu.belowFloor) {
    return { kind: 'below-floor', floor: cpu.recommended }
  }
  const recommended = videoPresets[cpu.recommended.preset]
  if (
    cpu.recommended.preset === 'custom' ||
    !recommended ||
    cpuOutputVerdict(streamVideo, result) !== 'too-heavy' ||
    pixels(streamVideo) < pixels(recommended) ||
    streamVideo.fps < recommended.fps ||
    (pixels(streamVideo) === pixels(recommended) && streamVideo.fps === recommended.fps)
  ) {
    return null
  }
  // A stream never goes out above the provider-safe rate, whatever the
  // recording preset of that size uses.
  return {
    kind: 'step-down',
    reason: 'encoder',
    requested: streamVideo,
    video: { ...recommended, bitrateKbps: Math.min(recommended.bitrateKbps, 6000) }
  }
}

const pixelRate = (video: Pick<VideoSettings, 'width' | 'height' | 'fps'>): number =>
  pixels(video) * video.fps

/**
 * Go Live composes the stream beside the recording, and on a CPU compositor
 * that measured about twice a Record of the same size (retest 152: 1080p30
 * Record held 30 fps on an i7-8750H, 1080p30 Go Live ran at 14). The check
 * measures a Record only, so a stream size counts as held while live only
 * when a rung of at least this much more work passed.
 */
export const GO_LIVE_CPU_COMPOSITOR_HEADROOM = 1.5

/** Where an untouched stream lands on a CPU compositor without headroom. */
const GO_LIVE_CPU_COMPOSITOR_DEFAULT: VideoPreset = 'tutorial-720p30'

/**
 * Nobody picked a stream quality: the shipped default (`tutorial-1080p30`;
 * a pick in Destinations saves a `stream-safe-*` preset) and no destination
 * with its own quality.
 */
export function streamQualityUntouched(streaming: StreamingSettings): boolean {
  return (
    streaming.defaultOutputPreset === 'tutorial-1080p30' &&
    streaming.targets.every((target) => !target.enabled || target.outputPreset === undefined)
  )
}

/**
 * Go Live on a CPU compositor (Linux, Windows' CPU fallback). The stream
 * steps down to 720p30 (or the smaller output that held steady) unless the
 * check proved headroom for it; a quality the user picked is only warned
 * about. Encoder-agnostic: the compositor is the bottleneck here. A check
 * where not even the floor held still steps down, to the floor: every
 * larger rung measured worse, so 1080p is the worst choice left.
 */
export function cpuCompositorStreamAdvice({
  streamVideo,
  streaming,
  state
}: {
  streamVideo: VideoSettings
  streaming: StreamingSettings
  state: PerformanceCheckState | undefined
}): SoftwareStreamAdvice | null {
  const result = state?.result
  if (
    !result ||
    state.stale ||
    isUntrustedPerformanceCheckResult(result) ||
    streamVideo.width < streamVideo.height ||
    !result.rungs.some(
      (rung) => rung.compositorBackend === 'cpu' || rung.compositorBackend === 'cpu-fallback'
    ) ||
    result.rungs.some(
      (rung) =>
        rung.verdict === 'passed' &&
        pixelRate(rung.video) >= GO_LIVE_CPU_COMPOSITOR_HEADROOM * pixelRate(streamVideo)
    )
  ) {
    return null
  }
  const fallback = videoPresets[GO_LIVE_CPU_COMPOSITOR_DEFAULT]
  // What the CPU compositor held, not what a take on D3D11 did (#3117).
  const recommended = videoPresets[cpuRecommendation(result).recommended.preset]
  const target =
    recommended && recommended.preset !== 'custom' && pixelRate(recommended) < pixelRate(fallback)
      ? recommended
      : fallback
  if (pixelRate(streamVideo) <= pixelRate(target)) {
    return null
  }
  const video = { ...target, bitrateKbps: Math.min(target.bitrateKbps, 6000) }
  return streamQualityUntouched(streaming)
    ? { kind: 'step-down', reason: 'go-live-headroom', requested: streamVideo, video }
    : { kind: 'go-live-heavy', requested: streamVideo, video }
}

/** Everything the measured machine says about a stream about to start. */
export function streamPerformanceAdvice(options: {
  streamVideo: VideoSettings
  encodeBackend: EncodeBackend | undefined
  streaming: StreamingSettings
  state: PerformanceCheckState | undefined
}): SoftwareStreamAdvice | null {
  return softwareStreamAdvice(options) ?? cpuCompositorStreamAdvice(options)
}

/**
 * The same destinations at the stepped-down profile, for one session. Every
 * enabled landscape destination gets the profile explicitly, so no
 * per-destination or provider default can pull one of them back up. Saved
 * settings are never written.
 */
export function streamingAtSteppedDownProfile(
  streaming: StreamingSettings,
  video: VideoSettings
): StreamingSettings {
  return {
    ...streaming,
    defaultOutputPreset: video.preset,
    defaultBitrateKbps: video.bitrateKbps,
    targets: streaming.targets.map((target) =>
      target.enabled && target.outputOrientation !== 'vertical'
        ? { ...target, outputPreset: video.preset, outputBitrateKbps: video.bitrateKbps }
        : target
    )
  }
}

/** What one Go Live session will actually record and stream at, and why. */
export interface GoLiveSessionOutput {
  /** Why the start cannot proceed; null when it can. */
  reason: string | null
  /** The recording profile for this session. */
  video: VideoSettings
  /** The destinations for this session, at their effective profile. */
  streaming: StreamingSettings
  /** The recording was moved to the stream's profile (no separate encoder). */
  sharedFallbackVideo: VideoSettings | null
  /** The stream was moved down to what this computer measurably holds. */
  steppedDown: Extract<SoftwareStreamAdvice, { kind: 'step-down' }> | null
  /** Software encoding on a computer where not even this floor held steady. */
  belowFloor: VideoSettings | null
}

export interface GoLiveSessionOutputDeps {
  captureConfig: CaptureConfig
  streaming: StreamingSettings
  suppressCaptionsForSession: boolean
  performanceCheck: PerformanceCheckState | undefined
  /** Split requests this backend has already rejected. */
  rejectedSplitKeys: () => ReadonlySet<string>
  noteRejectedSplit: (requestKey: string) => void
  /** The request the idle check owns: its verdict also feeds the Livestream panel. */
  isSavedRequest: (requestKey: string) => boolean
  /** The idle check's probe: joins a running check and updates the panel. */
  probeSaved: (params: StreamOutputTopologyProbeParams) => Promise<StreamOutputTopologyProbeResult>
  /**
   * Verdicts for profiles other than the saved one (the shared fallback, a
   * stepped-down stream). Asked for without touching the idle check, which
   * keeps describing the saved settings. A verdict depends only on the
   * request and this backend, so it is remembered until the next re-check.
   */
  sessionResults: Map<string, StreamOutputTopologyProbeResult>
  request: (params: StreamOutputTopologyProbeParams) => Promise<StreamOutputTopologyProbeResult>
}

async function probeForSession(
  deps: GoLiveSessionOutputDeps,
  params: StreamOutputTopologyProbeParams
): Promise<StreamOutputTopologyProbeResult> {
  const requestKey = streamOutputTopologyProbeRequestKey(params)
  if (deps.isSavedRequest(requestKey)) {
    return deps.probeSaved(params)
  }
  const cached = deps.sessionResults.get(requestKey)
  if (cached) {
    return cached
  }
  const result = await deps.request(params)
  if (!streamOutputTopologyResultMatchesRequest(result, params)) {
    throw new Error('The livestream check came back for different settings. Check again.')
  }
  deps.sessionResults.set(requestKey, result)
  return result
}

/**
 * Waits for the output check instead of refusing while it runs, takes the
 * shared-encode fallback when the host rejects the split, and steps a
 * software-encoded stream down. Returns why the start cannot proceed, or
 * exactly what the session must record and stream at.
 */
export async function settleGoLiveSessionOutput(
  deps: GoLiveSessionOutputDeps
): Promise<GoLiveSessionOutput> {
  let config = deps.captureConfig
  let streaming = deps.streaming
  let steppedDown: Extract<SoftwareStreamAdvice, { kind: 'step-down' }> | null = null
  let interrupted = false
  const blocked = (reason: string): GoLiveSessionOutput => ({
    reason,
    video: deps.captureConfig.video,
    streaming: deps.streaming,
    sharedFallbackVideo: null,
    steppedDown: null,
    belowFloor: null
  })
  const resolve = (): ReturnType<typeof resolveStreamOutputTopologyRequest> =>
    resolveStreamOutputTopologyRequest(
      config,
      streaming,
      deps.suppressCaptionsForSession,
      deps.rejectedSplitKeys()
    )
  // Bounded: split → shared, at most one step-down, then the same pair again
  // at the stepped profile.
  for (let attempt = 0; attempt < 8; attempt += 1) {
    const request = resolve()
    let result: StreamOutputTopologyProbeResult
    try {
      result = await probeForSession(deps, request.params)
    } catch (error) {
      // A newer check for another profile superseded this one; ask once more.
      if (error instanceof Error && error.name === 'AbortError' && !interrupted) {
        interrupted = true
        continue
      }
      return blocked(`Livestream output check failed: ${streamOutputCheckFailureMessage(error)}`)
    }
    if (streamOutputTopologySplitRejected(result)) {
      deps.noteRejectedSplit(streamOutputTopologyProbeRequestKey(request.params))
      if (resolve().params.outputRoles.includes('stream')) {
        return blocked(STREAM_OUTPUT_SPLIT_UNAVAILABLE_REASON)
      }
      continue
    }
    const recording4k =
      deps.captureConfig.recordEnabled &&
      Math.min(deps.captureConfig.video.width, deps.captureConfig.video.height) >= 2160
    let advice = simulcastArmed({ ...config, streaming })
      ? null
      : streamPerformanceAdvice({
          streamVideo: request.params.streamProfile,
          encodeBackend: result.effectiveEncodeBackend,
          streaming,
          state: deps.performanceCheck
        })
    // A headroom step-down is a default, not a necessity: it never refuses a
    // 4K recording that ran before.
    if (advice?.kind === 'step-down' && advice.reason === 'go-live-headroom' && recording4k) {
      advice = null
    }
    if (advice?.kind === 'step-down' && recording4k) {
      return blocked(
        "This computer can't preserve the selected 4K recording while streaming. Choose 1080p recording or turn off streaming."
      )
    }
    if (advice?.kind === 'step-down' && !steppedDown) {
      // One encode on the CPU: the recording shares the stepped profile.
      steppedDown = advice
      streaming = streamingAtSteppedDownProfile(streaming, advice.video)
      config = { ...config, video: advice.video, streaming }
      continue
    }
    const video = request.sharedFallbackVideo ?? config.video
    const plan = resolveProviderStreamOutputPlan(video, streaming, {
      ...providerStreamOutputPlanOptions(config),
      separateEncodedOutputRoleAvailable: request.params.outputRoles.includes('stream')
    })
    const resolved = new Map(plan.targets.map((output) => [output.target?.id, output.video]))
    if (simulcastArmed({ ...config, streaming })) {
      const vertical = simulcastStreamVideo(video, streaming)
      for (const target of streaming.targets) {
        if (target.enabled && target.outputOrientation === 'vertical')
          resolved.set(target.id, vertical)
      }
      if (
        config.recordEnabled &&
        plan.targets.length &&
        !sameTopologyVideoProfile(video, plan.streamVideo)
      ) {
        return blocked(
          'The recording and horizontal stream must use matching quality when also streaming vertically. Use one stream orientation or match their quality.'
        )
      }
    }
    const needsOverrides = streaming.targets.some((target) => {
      const effective = resolved.get(target.id)
      return (
        effective &&
        !sameTopologyVideoProfile(streamOutputVideoForTarget(video, streaming, target), effective)
      )
    })
    const effectiveStreaming = needsOverrides
      ? {
          ...streaming,
          targets: streaming.targets.map((target) => {
            const effective = resolved.get(target.id)
            return effective
              ? {
                  ...target,
                  outputPreset: effective.preset,
                  outputBitrateKbps: effective.bitrateKbps
                }
              : target
          })
        }
      : streaming
    return {
      reason: null,
      video,
      streaming: effectiveStreaming,
      sharedFallbackVideo:
        !steppedDown && request.sharedFallbackVideo ? request.sharedFallbackVideo : null,
      steppedDown,
      belowFloor: advice?.kind === 'below-floor' ? advice.floor : null
    }
  }
  return blocked("Livestream output check didn't settle. Try Go Live again.")
}

/** The one notice a session shows when its output differs from the saved settings. */
export function goLiveSessionOutputNotice(
  output: Pick<GoLiveSessionOutput, 'steppedDown' | 'sharedFallbackVideo'>
): { title: string; description: string } | null {
  if (output.steppedDown) {
    return {
      title: `Streaming at ${outputLabel(output.steppedDown.video)}`,
      description: goLiveStepDownDescription(output.steppedDown)
    }
  }
  if (output.sharedFallbackVideo) {
    const shared = output.sharedFallbackVideo
    return {
      title: 'Recording will match the stream.',
      description: `This computer can't encode a separate recording while streaming, so both use ${formatVideoQuality(shared, { bitrate: true })}.`
    }
  }
  return null
}

/** Why a session streams below its saved quality, in one sentence. */
export function goLiveStepDownDescription(
  advice: Extract<SoftwareStreamAdvice, { kind: 'step-down' }>
): string {
  return advice.reason === 'go-live-headroom'
    ? `Going live takes about twice the work of a recording on this computer, so this session streams at ${outputLabel(advice.video)}. Pick ${outputLabel(advice.requested)} in Destinations → Output quality to stream at it anyway.`
    : `This computer can't encode ${outputLabel(advice.requested)} in real time, so this session uses the largest output that held steady in its performance check.`
}
