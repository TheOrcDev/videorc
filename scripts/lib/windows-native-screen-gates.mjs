import { isWindowsMonitorScreenId } from './windows-screen-id.mjs'

export function selectNativeWindowsScreen(devices) {
  const available = devices.filter(
    (device) => device.kind === 'screen' && device.status === 'available'
  )
  return (
    available.find((device) => isWindowsMonitorScreenId(device.id)) ??
    available.find((device) => device.id === 'screen:gdigrab:desktop') ??
    null
  )
}

export function parseWindowsNativeScreenArgs(argv = []) {
  const values = [...(argv[0] === '--' ? argv.slice(1) : argv)]
  const d3d11 = takeFlag(values, '--d3d11')
  const requireD3d11 = takeFlag(values, '--require-d3d11')
  const expectFallback = takeOption(values, '--expect-fallback')
  // #1067: record a screen scene over the bundled background, so a session
  // with a background proves the D3D11 path (with --require-d3d11) and the
  // background on its first frame.
  const background = takeFlag(values, '--background')
  // #1175: record the scene the renderer sends in scene edit mode, with the
  // screen moved off its preset place, so a moved source proves the D3D11
  // path and its placement from the first frame. Combines with --background.
  const sceneEdit = takeFlag(values, '--scene-edit')
  // #173: stream to a loopback RTMP sink as well (split: record the session
  // profile and stream --stream-preset beside it) or instead (stream-only:
  // the session streams --stream-preset alone).
  const stream = takeOption(values, '--stream')
  const streamPreset = takeOption(values, '--stream-preset')
  if (values.length > 0) {
    throw new Error(`Unknown Windows native-screen argument: ${values[0]}`)
  }
  if (requireD3d11 && !d3d11) {
    throw new Error('--require-d3d11 requires --d3d11.')
  }
  if (expectFallback !== undefined && expectFallback !== 'natural') {
    throw new Error(`--expect-fallback must be natural; received ${expectFallback}.`)
  }
  if (expectFallback === 'natural' && (d3d11 || requireD3d11)) {
    throw new Error('--expect-fallback natural cannot be combined with an explicit D3D11 path.')
  }
  if (stream !== undefined && !WINDOWS_NATIVE_SCREEN_STREAM_MODES.includes(stream)) {
    throw new Error(
      `--stream must be ${WINDOWS_NATIVE_SCREEN_STREAM_MODES.join(' or ')}; received ${stream}.`
    )
  }
  if (streamPreset !== undefined && stream === undefined) {
    throw new Error('--stream-preset requires --stream.')
  }
  if (streamPreset !== undefined && !(streamPreset in WINDOWS_NATIVE_SCREEN_STREAM_PRESETS)) {
    throw new Error(
      `--stream-preset must be one of ${Object.keys(WINDOWS_NATIVE_SCREEN_STREAM_PRESETS).join(', ')}; received ${streamPreset}.`
    )
  }
  return {
    d3d11,
    requireD3d11,
    expectFallback: expectFallback ?? null,
    background,
    sceneEdit,
    stream: stream ?? null,
    streamPreset: stream === undefined ? null : (streamPreset ?? 'stream-safe-1080p30')
  }
}

export const WINDOWS_NATIVE_SCREEN_STREAM_MODES = Object.freeze(['split', 'stream-only'])

/**
 * #173: the stream profiles a native-screen run can send to its loopback
 * sink, as the backend's presets define them. Only the YouTube 4K30 profile
 * may stream past 1080p, and only to a YouTube destination, so the sink is
 * always registered as one.
 */
export const WINDOWS_NATIVE_SCREEN_STREAM_PRESETS = Object.freeze({
  'stream-safe-1080p30': Object.freeze({
    preset: 'stream-safe-1080p30',
    width: 1920,
    height: 1080,
    fps: 30,
    bitrateKbps: 6000
  }),
  'stream-safe-1080p60': Object.freeze({
    preset: 'stream-safe-1080p60',
    width: 1920,
    height: 1080,
    fps: 60,
    bitrateKbps: 6000
  }),
  'stream-youtube-4k30': Object.freeze({
    preset: 'stream-youtube-4k30',
    width: 3840,
    height: 2160,
    fps: 30,
    bitrateKbps: 30000
  })
})

/**
 * #173: what a native-screen run asks the session for. Without --stream it
 * records `video`. Split records `video` and streams the preset beside it;
 * stream-only streams the preset as the session profile and records nothing.
 */
export function windowsNativeScreenOutputPlan({ stream = null, streamPreset = null, video }) {
  if (stream === null) {
    return { outputMode: 'record', recordEnabled: true, sessionVideo: video, streamVideo: null }
  }
  const streamVideo = WINDOWS_NATIVE_SCREEN_STREAM_PRESETS[streamPreset]
  if (!streamVideo) throw new Error(`Unknown stream preset ${streamPreset}.`)
  if (stream === 'stream-only') {
    return {
      outputMode: 'stream',
      recordEnabled: false,
      sessionVideo: { ...streamVideo },
      streamVideo: { ...streamVideo }
    }
  }
  if (stream !== 'split') throw new Error(`Unknown stream mode ${stream}.`)
  return {
    outputMode: 'record+stream',
    recordEnabled: true,
    sessionVideo: video,
    streamVideo: { ...streamVideo }
  }
}

/** #1175: where `--scene-edit` puts the screen: the right half, centred. */
export const SCENE_EDIT_SCREEN_TRANSFORM = Object.freeze({
  x: 0.5,
  y: 0.25,
  width: 0.5,
  height: 0.5,
  cropLeft: 0,
  cropTop: 0,
  cropRight: 0,
  cropBottom: 0
})

/** The backend's stage inset for screen-like sources over a background. */
export const SCENE_BACKGROUND_STAGE_INSET = 0.1

/**
 * The sample rectangles (in pixels of a `width`×`height` frame) a
 * `--scene-edit` recording is judged on: `uncovered` lies wholly outside the
 * moved screen, so it shows the canvas fill (the background, or black);
 * `covered` is the screen's box, inset by the same margin. The whole box, not
 * its middle: a desktop's middle is often one flat dark window, while its
 * taskbar, text and edges always vary.
 *
 * `stageInset` mirrors the backend's `scene_source_render_transform`: with a
 * background, a screen is placed in a stage inset by 10% on every side
 * (x' = inset + x * (1 - 2 * inset)), so pass `SCENE_BACKGROUND_STAGE_INSET`.
 */
export function sceneEditFrameRegions(
  width,
  height,
  { transform = SCENE_EDIT_SCREEN_TRANSFORM, stageInset = 0 } = {}
) {
  const margin = Math.round(Math.min(width, height) * 0.04)
  const stage = 1 - 2 * stageInset
  const box = {
    x0: (stageInset + transform.x * stage) * width,
    y0: (stageInset + transform.y * stage) * height,
    x1: (stageInset + (transform.x + transform.width) * stage) * width,
    y1: (stageInset + (transform.y + transform.height) * stage) * height
  }
  return {
    uncovered: {
      x0: margin,
      y0: margin,
      x1: Math.floor(box.x0) - margin,
      y1: height - 1 - margin
    },
    covered: {
      x0: Math.ceil(box.x0) + margin,
      y0: Math.ceil(box.y0) + margin,
      x1: Math.min(width - 1, Math.floor(box.x1) - margin),
      y1: Math.min(height - 1, Math.floor(box.y1) - margin)
    }
  }
}

export function windowsNativeScreenRequiresFinalDiagnostics({
  requireEncodedBridge = false,
  d3d11 = false,
  expectFallback = null
} = {}) {
  return requireEncodedBridge || d3d11 || Boolean(expectFallback)
}

const formatHoldMs = (value) => (Number.isFinite(value) ? value.toFixed(1) : '-')

/**
 * One line naming why the D3D11 texture pool ran short (#1042): which bucket ran
 * out, who held its slots then, and each consumer role's mean/max hold.
 * Returns null when the backend did not report the breakdown.
 */
export function describeTexturePoolPressure(pressure) {
  if (!pressure || typeof pressure !== 'object') return null
  const parts = [
    `bgra=${pressure.bgraExhaustions ?? 0}`,
    `nv12=${pressure.nv12Exhaustions ?? 0}`,
    `renderSkips=${pressure.renderPressureSkips ?? 0}`
  ]
  const holders = Object.entries(pressure.holders ?? {})
    .filter(([, count]) => count > 0)
    .map(([role, count]) => `${role}=${count}`)
  if (holders.length > 0) parts.push(`holders ${holders.join(',')}`)
  const holds = Object.entries(pressure.holds ?? {})
    .filter(([, hold]) => (hold?.releases ?? 0) > 0)
    .map(([role, hold]) => `${role} ${formatHoldMs(hold.meanMs)}/${formatHoldMs(hold.maxMs)}ms`)
  if (holds.length > 0) parts.push(`hold mean/max ${holds.join(', ')}`)
  return parts.join('; ')
}

export function evaluateWindowsNativeScreenD3d11Diagnostics(
  diagnostics,
  { requireOutput = false, expectFallback = null, requireZeroPoolPressure = false } = {}
) {
  const failures = []
  const media = diagnostics?.windowsD3d11Media
  if (!media || typeof media !== 'object') {
    return ['windowsD3d11Media diagnostics were missing']
  }
  if (expectFallback === 'natural') {
    if (media.state !== 'fallback') failures.push(`state=${media.state ?? 'missing'}`)
    if (media.captureBackend !== 'legacy-ffmpeg') {
      failures.push(`captureBackend=${media.captureBackend ?? 'missing'}`)
    }
    if (typeof media.fallbackReason !== 'string' || !media.fallbackReason.trim()) {
      failures.push('fallbackReason=missing')
    }
    return failures
  }

  if (media.state !== 'live') failures.push(`state=${media.state ?? 'missing'}`)
  if (media.captureBackend === 'legacy-ffmpeg' || !media.captureBackend) {
    failures.push(`captureBackend=${media.captureBackend ?? 'missing'}`)
  }
  if ((media.captureReadbackFrames ?? 0) !== 0) {
    failures.push(`captureReadbackFrames=${media.captureReadbackFrames}`)
  }
  if ((media.compositorCpuFallbackFrames ?? 0) !== 0) {
    failures.push(`compositorCpuFallbackFrames=${media.compositorCpuFallbackFrames}`)
  }
  if ((media.encoderSystemMemorySamples ?? 0) !== 0) {
    failures.push(`encoderSystemMemorySamples=${media.encoderSystemMemorySamples}`)
  }
  if ((media.rawVideoCopiedFrames ?? 0) !== 0) {
    failures.push(`rawVideoCopiedFrames=${media.rawVideoCopiedFrames}`)
  }
  if ((media.previewBmpRequests ?? 0) !== 0 || (media.previewBmpBytes ?? 0) !== 0) {
    failures.push(
      `BMP=${media.previewBmpRequests ?? 0} requests/${media.previewBmpBytes ?? 0} bytes`
    )
  }
  if ((media.adapterMismatches ?? 0) !== 0) {
    failures.push(`adapterMismatches=${media.adapterMismatches}`)
  }
  if (requireZeroPoolPressure && (media.texturePoolPressureEvents ?? 0) !== 0) {
    const detail = describeTexturePoolPressure(media.texturePoolPressure)
    failures.push(
      `texturePoolPressureEvents=${media.texturePoolPressureEvents}${detail ? ` (${detail})` : ''}`
    )
  }
  if (typeof media.fallbackReason === 'string' && media.fallbackReason.trim()) {
    failures.push(`fallbackReason=${media.fallbackReason}`)
  }
  if (requireOutput) {
    if (!(media.textureImportFrames > 0)) {
      failures.push(`textureImportFrames=${media.textureImportFrames ?? 0}`)
    }
    if (!(media.encoderGpuSamples > 0)) {
      failures.push(`encoderGpuSamples=${media.encoderGpuSamples ?? 0}`)
    }
  }
  return failures
}

export function nativeWindowsScreenCandidates(devices) {
  const selected = selectNativeWindowsScreen(devices)
  if (!selected) return []
  if (selected.id === 'screen:gdigrab:desktop') return [selected]
  return [
    selected,
    {
      id: 'screen:gdigrab:desktop',
      name: 'Desktop (gdigrab fallback)',
      kind: 'screen',
      status: 'available',
      detail: 'Windows gdigrab fallback used when DXGI Desktop Duplication cannot start.'
    }
  ]
}

const SCREEN_START_TIMEOUT_MS = 20_000

/**
 * Starts the candidates in turn and returns the first whose capture goes live.
 * At launch the Studio starts the same screen for Clips. When its start comes
 * second it replaces the smoke's, which then answers `starting`. That is a
 * screen on its way, not one that cannot start: it gets its time before the
 * next candidate is tried.
 */
export async function startFirstLiveWindowsScreen(
  candidates,
  {
    start,
    readStatus,
    stop,
    timeoutMs = SCREEN_START_TIMEOUT_MS,
    now = Date.now,
    sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
  }
) {
  const failures = []
  for (const candidate of candidates) {
    const isCandidate = (status) => !status?.sourceId || status.sourceId === candidate.id
    let status = await start(candidate)
    const deadline = now() + timeoutMs
    while (status?.state === 'starting' && isCandidate(status) && now() < deadline) {
      await sleep(100)
      status = await readStatus()
    }
    if (status?.state === 'live' && isCandidate(status)) return { screen: candidate, failures }
    const other = isCandidate(status) ? '' : ` (${status.sourceId})`
    failures.push(`${candidate.id}: ${status?.state}${other} ${status?.message ?? ''}`.trim())
    await stop()
  }
  return { screen: null, failures }
}

function takeFlag(values, name) {
  const matches = values.reduce((count, value) => count + (value === name ? 1 : 0), 0)
  if (matches > 1) throw new Error(`${name} may be supplied only once.`)
  if (matches === 0) return false
  values.splice(values.indexOf(name), 1)
  return true
}

function takeOption(values, name) {
  const indexes = values
    .map((value, index) => (value === name ? index : -1))
    .filter((index) => index >= 0)
  if (indexes.length > 1) throw new Error(`${name} may be supplied only once.`)
  if (indexes.length === 0) return undefined
  const index = indexes[0]
  const value = values[index + 1]
  if (value === undefined || value.startsWith('--')) {
    throw new Error(`${name} requires a value.`)
  }
  values.splice(index, 2)
  return value
}

export function windowsNativeScreenPerformanceBudgetContext({
  metadata,
  scenario = 'windows-proof-recording',
  timing
} = {}) {
  return {
    scenario,
    hardwareClass: metadata?.hardwareClass ?? null,
    profileClass: metadata?.profileClass ?? null,
    buildMode: metadata?.buildMode ?? null,
    operatingSystem: metadata?.operatingSystem ?? null,
    timing: timing ?? null,
    candidatePayloadSha256: metadata?.packagePayload?.sha256 ?? null
  }
}

export function nativeWindowsScreenRecordingActive(
  evidence,
  sourceId,
  { outputMode = 'record', sessionId = null } = {}
) {
  const { diagnostics, compositor, recording } = evidence ?? {}
  const sourceEntry = diagnostics?.sourceRegistry?.entries?.find(
    (entry) => entry?.key?.kind === 'screen' && entry?.key?.id === sourceId
  )
  // A session that streams reports either live state; one that only
  // records is `recording`.
  const liveStates = outputMode === 'record' ? ['recording'] : ['recording', 'streaming']
  // #2974: when the started session is known, only its own samples count.
  const ownSession =
    !sessionId || (diagnostics?.sessionId === sessionId && recording?.sessionId === sessionId)
  return (
    ownSession &&
    diagnostics?.activeOutputMode === outputMode &&
    liveStates.includes(recording?.state) &&
    (nativeWindowsCompositorUsesScreen(compositor, sourceId) ||
      nativeWindowsD3d11MediaEncodingActive(diagnostics)) &&
    sourceEntry?.status === 'live'
  )
}

export function nativeWindowsD3d11MediaEncodingActive(diagnostics) {
  const media = diagnostics?.windowsD3d11Media
  return (
    diagnostics?.encoderBridgeEncodedOutputInputSubtype === 'NV12-D3D11' ||
    (media?.state === 'live' &&
      (media.encoderGpuSamples ?? 0) > 0 &&
      (media.encoderSystemMemorySamples ?? 0) === 0 &&
      (media.rawVideoCopiedFrames ?? 0) === 0)
  )
}

export function nativeWindowsCompositorUsesScreen(compositor, sourceId) {
  const visibleTakeover = compositor?.sceneSources?.some(
    (source) => source?.kind === 'screen-image' && source?.visible === true
  )
  const sceneSource = compositor?.sceneSources?.find(
    (source) =>
      source?.kind === 'screen' &&
      source?.deviceId === sourceId &&
      source?.visible === true &&
      source?.state === 'referenced'
  )
  const liveSource = compositor?.sources?.find(
    (source) =>
      source?.kind === 'screen' &&
      source?.sourceId === sourceId &&
      source?.state === 'live' &&
      Number.isSafeInteger(source?.sequence) &&
      source.sequence > 0
  )
  return (
    compositor?.state === 'live' &&
    compositor?.sceneLayout?.layoutPreset === 'screen-only' &&
    compositor?.sceneRevision != null &&
    compositor?.frameSceneRevision === compositor.sceneRevision &&
    visibleTakeover !== true &&
    sceneSource != null &&
    liveSource != null
  )
}

export function assertWindowsGraphicsCaptureTexture(status) {
  if (status?.state !== 'live' || status?.d3d11TextureAvailable !== true) {
    throw new Error(
      `Windows Graphics Capture did not retain a D3D11 source texture: ${JSON.stringify(status)}`
    )
  }
  if (
    !Number.isSafeInteger(status.framesCaptured) ||
    status.framesCaptured < 1 ||
    !Number.isSafeInteger(status.actualWidth) ||
    status.actualWidth < 1 ||
    !Number.isSafeInteger(status.actualHeight) ||
    status.actualHeight < 1
  ) {
    throw new Error(
      `Windows Graphics Capture texture evidence is incomplete: ${JSON.stringify(status)}`
    )
  }
}

export function assertBmpHeaders(headers, status) {
  if (
    headers['x-videorc-frame-transport'] !== 'latest-bgra-bmp' ||
    typeof headers['x-videorc-frame-generation'] !== 'string' ||
    headers['x-videorc-frame-generation'].length === 0 ||
    !Number.isSafeInteger(Number(headers['x-videorc-frame-sequence'])) ||
    Number(headers['x-videorc-frame-sequence']) < 0
  ) {
    throw new Error(`BMP preview cursor/transport headers are invalid: ${JSON.stringify(headers)}`)
  }
  if (status !== 200) {
    return
  }
  for (const name of [
    'x-videorc-frame-width',
    'x-videorc-frame-height',
    'x-videorc-frame-stride',
    'x-videorc-pixel-format'
  ]) {
    if (!headers[name]) {
      throw new Error(`BMP preview response is missing ${name}.`)
    }
  }
  if (headers['content-type'] !== 'image/bmp' || headers['x-videorc-pixel-format'] !== 'bgra8') {
    throw new Error(`BMP preview response types are invalid: ${JSON.stringify(headers)}`)
  }
}

export function assertNonblankBmp(bytes, headers) {
  if (bytes.length < 58 || bytes.subarray(0, 2).toString('ascii') !== 'BM') {
    throw new Error(`BMP preview payload is invalid or truncated (${bytes.length} bytes).`)
  }
  const pixelOffset = bytes.readUInt32LE(10)
  const width = bytes.readInt32LE(18)
  const height = Math.abs(bytes.readInt32LE(22))
  const bitsPerPixel = bytes.readUInt16LE(28)
  if (
    width !== Number(headers['x-videorc-frame-width']) ||
    height !== Number(headers['x-videorc-frame-height']) ||
    bitsPerPixel !== 32 ||
    bytes.length < pixelOffset + width * height * 4
  ) {
    throw new Error(
      `BMP header/payload mismatch: width=${width}, height=${height}, bpp=${bitsPerPixel}, bytes=${bytes.length}.`
    )
  }
  const pixels = bytes.subarray(pixelOffset)
  let minimum = 255
  let maximum = 0
  const sampleCount = Math.min(1024, width * height)
  for (let index = 0; index < sampleCount; index += 1) {
    const pixelIndex = Math.floor((index * (width * height - 1)) / Math.max(1, sampleCount - 1)) * 4
    for (let channel = 0; channel < 3; channel += 1) {
      const value = pixels[pixelIndex + channel] ?? 0
      minimum = Math.min(minimum, value)
      maximum = Math.max(maximum, value)
    }
  }
  if (maximum - minimum < 8 || maximum < 16) {
    throw new Error(
      `BMP preview decoded as blank/constant: range=${maximum - minimum}, max=${maximum}.`
    )
  }
}

export function requiredBmpPreviewAdvances(screen) {
  // GitHub-hosted Windows runners expose the Microsoft Basic Render Driver,
  // which has no physical compositor/GPU cadence. Keep proving that the BMP
  // surface advances through recording, but do not apply the physical-GPU
  // five-frame expectation to this explicitly identified software renderer.
  return /microsoft basic render driver/i.test(screen?.detail ?? '') ? 3 : 5
}

export function windowsNativeScreenRecordingArtifactGates(screen) {
  const hostedSoftwareRenderer = /microsoft basic render driver/i.test(screen?.detail ?? '')
  return {
    requireMotion: false,
    ...(hostedSoftwareRenderer
      ? {
          // The hosted Basic Render Driver consistently records around
          // 29.25fps for a requested 30fps session. Keep artifact proof
          // strict on real GPUs while allowing that documented software-host
          // floor (5% still catches material drops or cadence regressions).
          frameCountTolerance: 0.05,
          cadenceMismatchTolerancePct: 5
        }
      : {})
  }
}

/**
 * #1042: one line naming where the D3D11 media thread spent its slowest
 * moment. Capture polling, compose, the camera upload and the preview share
 * that one thread, so a stall in any of them delays all of them. Each Media
 * Foundation encoder runs on a worker thread of its own; its calls are named
 * apart. Returns null for a backend that does not report stage timings.
 */
export function formatWindowsD3d11MediaStageTimings(media) {
  const timings = media?.mediaStageTimings
  if (!timings || typeof timings !== 'object') return null
  const ms = (value) => (Number.isFinite(value) ? value.toFixed(1) : 'n/a')
  const loop = timings.slowestLoop ?? {}
  const compose = timings.slowestCompose ?? {}
  const parts = [
    `slowest loop ${ms(loop.totalMs)}ms (capture ${ms(loop.capturePollMs)}, compose ${ms(loop.composeMs)}, ` +
      `encoder hand-off ${ms(loop.encoderSubmitMs)}, ` +
      `present ${ms(loop.previewPresentMs)}, other ${ms(loop.otherCommandMs)}; ${loop.commands ?? 0} commands)`,
    `slowest compose ${ms(compose.totalMs)}ms (device lock wait ${ms(compose.deviceLockWaitMs)}, ` +
      `camera upload ${ms(compose.cameraUploadMs)}, encoded pass ${ms(compose.encodedPassMs)}, ` +
      `NV12 ${ms(compose.nv12PassMs)}, fence signal ${ms(compose.fenceSignalMs)})`,
    `worst device lock wait ${ms(timings.deviceLockWait?.maxMs)}ms`,
    `encoder worker: ProcessInput p95 ${ms(timings.encoderProcessInput?.p95Ms)}/max ${ms(timings.encoderProcessInput?.maxMs)}ms, ` +
      `ProcessOutput max ${ms(timings.encoderProcessOutput?.maxMs)}ms, ` +
      `queue wait p95 ${ms(timings.encoderQueueWait?.p95Ms)}/max ${ms(timings.encoderQueueWait?.maxMs)}ms, ` +
      `input hold p95 ${ms(timings.encoderInputHold?.p95Ms)}/max ${ms(timings.encoderInputHold?.maxMs)}ms`,
    `encoder refusals: ${timings.encoderCreditRefusals ?? 0} without input credit, ` +
      `${timings.encoderCapacityRefusals ?? 0} at the in-flight cap (max in flight ${timings.encoderMaxInFlight ?? 0}), ` +
      `${timings.encoderDroppedInputs ?? 0} dropped on the worker`
  ]
  if (timings.gpu) {
    parts.push(
      `GPU compose p95 ${ms(timings.gpu.total?.p95Ms)}/max ${ms(timings.gpu.total?.maxMs)}ms, ` +
        `GPU completion latency p95 ${ms(timings.gpu.completionLatency?.p95Ms)}/max ${ms(timings.gpu.completionLatency?.maxMs)}ms`
    )
  }
  return `D3D11 media stages (#1042): ${parts.join('; ')}`
}
