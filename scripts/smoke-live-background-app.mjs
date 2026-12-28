// Plan 190 S9: live backgrounds end to end through the dev app (macOS, Linux).
//
// For each case (Silk at 1080p30, Plasma Wave at 4K30, Liquid Chrome at
// 1080p60) the smoke puts the live background on the preview, checks the
// compositor draws the shader, records a few seconds through the encoder
// bridge and samples the artifact with ffmpeg. Plan 193 adds record-and-
// stream cases (`<id>:<record>+stream<stream>`): the stream goes to a local
// RTMP listener and the received stream is checked like the recording. On
// macOS the stream is its own compositor leg, which drew the poster before
// plan 193; its ring must move as much as the recording's. Plan 194 adds one
// recording per new background and record-and-stream cases for Ghost Fibers
// and Dither. Each artifact:
// - the background ring (the stage margin around the screen) moves;
// - it never freezes for more than half a second;
// - the stage (the synthetic screen) is not the background;
// - the poster is never uploaded per frame (immutable uploads stay flat);
// - the guard never falls to the still poster (Half may recover to Full).
// Q186: per-case p50/p95 and the former budgets are information, not gates.
// Then the background comes off and the live programs and scratch drop to 0
// (zero cost when off). The guard may draw at half size on a busy host; a
// fall to the poster fails, so run it on a quiet host (it is load-sensitive). With VIDEORC_LIVE_BACKGROUND_FORCE_STILL=1 (debug
// builds) every case must draw the still poster instead: status `still` with
// reason `forced` and a static ring.
//
// Linux (fix plan 0007): the idle preview's live background is the proof
// surface's WebGL2 canvas, and the idle CPU compositor composes no pixels, so
// it reports none (docs/live-backgrounds.md, Linux "Lifecycle"). The preview
// check reads the proof surface instead, and requires the idle compositor to
// report nothing. A poster there passes only for a host Chromium the launch
// ran without a GPU (`software-gpu`/`no-gpu` under VIDEORC_DISABLE_GPU=1).
// The take is the compositor's (its GLES thread on the pinned render node):
// every status sample must name the case (`forced` when forced), and once it
// stops the idle compositor must report no live background again.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, statSync, writeFileSync } from 'node:fs'
import { loadavg, tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { launchDevApp, smokeAppIsGpui } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import {
  RING_SQUARES,
  SPARSE_RING_MOTION,
  afterTakeLiveBackgroundState,
  busiestRingSquare,
  chromiumGpuDisabled,
  compositorDrawsNoLiveBackground,
  idlePreviewLiveBackgroundReporter,
  liveBackgroundSampleMismatches,
  liveBackgroundContinuityFailures,
  liveBackgroundTimingSummary,
  parseLiveBackgroundGuardReport,
  proofSurfaceLiveBackgroundVerdict,
  sceneCarriesBackground,
  smokeMicrophoneEnv,
  smokeMicrophoneId
} from './lib/live-background-smoke.mjs'
import { analyzeRecording } from './lib/recording-analyzer.mjs'
import { requestSmokeCommand, waitForRendererHook } from './lib/smoke-command-client.mjs'
import { connectBackend, request, sessionSelectsMicrophone } from './smoke-recording-session.mjs'

const outputDirectory = resolve(
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ??
    join(tmpdir(), `videorc-live-background-smoke-${Date.now()}`)
)
const userDataDir =
  process.env.VIDEORC_USER_DATA_DIR ??
  mkdtempSync(join(tmpdir(), 'videorc-live-background-smoke-user-data-'))
const ffmpegPath = process.env.VIDEORC_SMOKE_FFMPEG_PATH ?? 'ffmpeg'
const ffprobePath = process.env.VIDEORC_SMOKE_FFPROBE_PATH ?? 'ffprobe'
const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 120000)
const forced = process.env.VIDEORC_LIVE_BACKGROUND_FORCE_STILL === '1'
// Plan 260 Phase 3: the GPUI preview draws the backend compositor's frames
// (no Chromium proof surface), so the idle compositor reports on every
// platform; its fixture goes through the Studio smoke handler.
const gpuiApp = smokeAppIsGpui()
const idleReporter = gpuiApp ? 'compositor' : idlePreviewLiveBackgroundReporter(process.platform)

/**
 * Informational p95 reference in the app on an M-series Mac (owner decision Q71,
 * 2026-11-26). Plan 190's 1.5 / 3.0 ms came from the hot-GPU microbench
 * (`live_frame_gpu_times`, 70 frames back to back); in the app the live
 * buffer draws once per tick on an otherwise idle GPU, whose clocks drop
 * between ticks, so the same shader measures 3–4× longer (Silk 1.5–2.4 ms at
 * 1080p, the heaviest 4K cases 5–6 ms on a quiet host, 2026-10-31).
 */
// Q186: these historical numbers never decide pass/fail.
const TIMING_REFERENCE_MS = { 1080: 2.75, 2160: 6.0 }
const CASES = (
  process.env.VIDEORC_LIVE_BACKGROUND_SMOKE_CASES ??
  [
    'silk:1080p30',
    'plasma-wave:2160p30',
    'liquid-chrome:1080p60',
    // Plan 193: one profile for both (the same-profile stream leg), the
    // owner's 4K30 recording with a 1080p30 stream, and Line Waves' thin
    // lines drawn from a 4K frame into the 1080p stream.
    'silk:1080p30+stream1080p30',
    'liquid-chrome:2160p30+stream1080p30',
    'line-waves:2160p30+stream1080p30',
    // Plan 194: one recording each; Dither at 4K (it renders at full size),
    // and two splits: Ghost Fibers' instanced dots and Dither's per-pixel
    // cells drawn from a 4K frame into the 1080p stream.
    'beams:1080p30',
    'color-bends:1080p30',
    'dither:2160p30',
    'ferrofluid:1080p30',
    'ghost-fibers:1080p60',
    'ghost-fibers:2160p30+stream1080p30',
    'dither:2160p30+stream1080p30',
    // One recording each, and Dot Field's marks from the 4K recording's
    // frame (2048 × 1152) into the 1080p stream.
    'veils:1080p30',
    'smoke:1080p30',
    'topography:1080p30',
    'dot-field:1080p30',
    'dot-field:2160p30+stream1080p30',
    // Pixel Valley draws its squares at full size, also in 4K.
    'pixel-valley:1080p30',
    'pixel-valley:2160p30+stream1080p30',
    'rainy-window:1080p30',
    // The ones that keep pictures between frames.
    'canyon:1080p30',
    'cloudbank:1080p30',
    'frost:1080p30',
    'canyon:2160p30+stream1080p30'
  ].join(',')
)
  .split(',')
  .map((entry) => {
    const [id, profiles] = entry.split(':')
    const match = /^(\d+)p(\d+)(?:\+stream(\d+)p(\d+))?$/.exec(profiles ?? '')
    assert(match, `bad case ${entry}`)
    const height = Number(match[1])
    const streamHeight = match[3] ? Number(match[3]) : null
    return {
      id,
      look:
        {
          silk: 'satin',
          'plasma-wave': 'plasma',
          'liquid-chrome': 'polished',
          'line-waves': 'silk',
          beams: 'studio',
          'color-bends': 'default',
          dither: 'classic',
          ferrofluid: 'studio',
          'ghost-fibers': 'violet',
          veils: 'cold-veil',
          smoke: 'wisps',
          topography: 'night-lines',
          'dot-field': 'night-relief',
          'pixel-valley': 'dusk',
          'rainy-window': 'evening',
          canyon: 'sandstone',
          cloudbank: 'storm-light',
          frost: 'blue-ice',
          'sea-villa': 'daylight',
          'robot-room': 'neon'
        }[id] ?? null,
      width: widthFor(height),
      height,
      fps: Number(match[2]),
      stream: streamHeight
        ? { width: widthFor(streamHeight), height: streamHeight, fps: Number(match[4]) }
        : null,
      // 6 s at every size. A 4K take arms the Preview's compositor in place
      // at a new size, so the guard settles 2 s and judges its first 4K
      // window about 4 s in; status publishes every 2 s, so a 4 s take read
      // only the p95 the 1080p Preview had before the arm (2026-11-26).
      seconds: 6
    }
  })
/** The stage margin per side at Visibility 20 is 10 %; the ring is sampled inside it. */
const RING = { x: 0.01, y: 0.15, w: 0.07, h: 0.7 }
const STAGE = { x: 0.4, y: 0.4, w: 0.2, h: 0.2 }
/**
 * Plan 193: a square of the ring, sampled finer (64 × 64, five a second), to
 * compare the recording with the stream at one scale. Line Waves' thin lines
 * average away in the 16 × 16 ring thumbnail; here they still show.
 */
const RING_SQUARE = RING_SQUARES[0].rect
const RTMP_BASE_PORT = Number(process.env.VIDEORC_LIVE_BACKGROUND_RTMP_PORT ?? 19841)
const RTMP_BIND_MS = 1500

const LAYOUT = {
  layoutPreset: 'screen-only',
  cameraTransformMode: 'preset',
  cameraTransform: null,
  cameraCorner: 'bottom-right',
  cameraSize: 'medium',
  cameraShape: 'rectangle',
  cameraMargin: 32,
  cameraFit: 'fill',
  cameraMirror: false,
  cameraZoom: 100,
  cameraOffsetX: 0,
  cameraOffsetY: 0,
  sideBySideSplit: '70-30',
  sideBySideCameraSide: 'right'
}

mkdirSync(outputDirectory, { recursive: true })

const caseResults = []
let currentCase = null
let collectGuardReports = false
let offStateClean = false
let appStopped = false
let stopApp = async () => {}
try {
  const launch = await launchDevApp({
    env: {
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_PREVIEW_MOTION: '1',
      VIDEORC_SMOKE_DISABLE_NATIVE_MICROPHONE: '0',
      ...smokeMicrophoneEnv(process.platform),
      VIDEORC_SMOKE_STATE_DIR: outputDirectory,
      VIDEORC_SMOKE_OUTPUT_DIR: outputDirectory,
      VIDEORC_USER_DATA_DIR: userDataDir,
      VIDEORC_DATABASE_PATH: join(userDataDir, 'videorc.sqlite3')
    },
    timeoutMs,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    onLine: (line) => {
      console.log(line)
      const report = parseLiveBackgroundGuardReport(line)
      if (collectGuardReports && report && report.id === currentCase?.id) {
        currentCase.guardReports.push(report)
      }
    }
  })
  stopApp = launch.stop
  const ws = await connectBackend(launch.connections['backend-ready'], timeoutMs)
  const smoke = launch.connections['preview-motion-ready']
  try {
    // Clips is on by default (plan 181): at launch the renderer arms a
    // buffer-only session with the app's own scene, and a Record hands over
    // from it. That scene holds whatever camera the Mac has, which the dev
    // app can't read, so the start is refused. This smoke records its own
    // scene: turn the switch off first, as the record-latency smoke does.
    // The renderer mounts after main's markers; on a slow machine well after.
    if (gpuiApp) {
      const clipsOff = await requestSmokeCommand(
        smoke,
        'studio-replay-buffer',
        { armed: false },
        { timeoutMs }
      )
      assert.equal(clipsOff?.armed, false, 'the clip buffer did not switch off')
    } else {
      await waitForRendererHook(smoke, '__videorcSmokeSetReplayBuffer', { timeoutMs })
      const clipsOff = await requestSmokeCommand(
        smoke,
        'eval-js',
        { code: 'return window.__videorcSmokeSetReplayBuffer?.(false) ?? null' },
        { timeoutMs }
      )
      assert.equal(clipsOff?.result, true, 'the renderer has no clip buffer smoke hook')
    }
    await waitFor(
      async () => (await request(ws, timeoutMs, 'replay.status'))?.state === 'off',
      'the clip buffer to turn off'
    )
    await requestSmokeCommand(smoke, 'enable-synthetic-source', { settleMs: 0 }, { timeoutMs })
    // The Studio refuses scene and source changes, with a toast, until its
    // own backend link is up, its scene is loaded and the first
    // recording.status has landed ("Videorc is reconnecting", "Checking the
    // current session…"). The hooks above are there before that: 3 of 10
    // runs set the fixture up ~2.8 s after launch, inside that window, and
    // the apply was refused (2026-11-23).
    if (gpuiApp) await prepareGpuiFixture()
    else await prepareRendererFixture()
    // The GPUI Preview window opens on macOS; elsewhere it stays docked in the
    // Studio, where the compositor renders it all the same.
    if (!gpuiApp || process.platform === 'darwin') {
      await requestSmokeCommand(smoke, 'preview-window-open', {}, { timeoutMs })
    }
    await waitFor(async () => (await status()).framesRendered > 0, 'the first preview frame')

    // Zero cost when off: before any live background, nothing is built.
    const before = await status()
    assert.equal(before.framePipeline?.liveBackgroundPrograms ?? 0, 0, 'no live program while off')
    assert.equal(before.framePipeline?.liveBackgroundScratchBytes ?? 0, 0, 'no scratch while off')
    assert.equal(before.liveBackground, undefined, 'no live status while off')

    for (const [index, testCase] of CASES.entries()) {
      currentCase = {
        case: caseLabel(testCase),
        id: testCase.id,
        status: 'RUNNING',
        guardReports: [],
        ...liveBackgroundTimingSummary(null, [], TIMING_REFERENCE_MS[testCase.height])
      }
      caseResults.push(currentCase)
      try {
        await runCase(testCase, index)
        currentCase.status = 'PASS'
      } catch (error) {
        currentCase.status = 'FAIL'
        currentCase.error = error?.message ?? String(error)
        console.error(`Live background case FAIL: ${currentCase.case}: ${currentCase.error}`)
        // Finish a failed take before trying the next case. A cleanup failure
        // aborts the run; a case failure stays red in the final summary.
        collectGuardReports = false
        await request(ws, timeoutMs, 'session.stop')
      }
    }

    // Off again: the programs and scratch are released.
    await applyPreview(null, CASES[0])
    await waitFor(async () => {
      const current = await status()
      return (
        current.liveBackground === undefined &&
        (current.framePipeline?.liveBackgroundPrograms ?? 0) === 0 &&
        (current.framePipeline?.liveBackgroundScratchBytes ?? 0) === 0
      )
    }, 'the live background to release its programs and scratch')
    offStateClean = true
    const failed = caseResults.filter((result) => result.status !== 'PASS')
    assert.equal(
      failed.length,
      0,
      `${failed.length} live background cases failed: ${failed.map((result) => result.case).join(', ')}`
    )
    console.log('Live background smoke PASS')
  } finally {
    await request(ws, timeoutMs, 'session.stop').catch(() => {})
    ws.close()
  }

  /** Electron: the on-stream scene edited to the screen-only test pattern, Camera Off. */
  async function prepareRendererFixture() {
    await waitFor(async () => {
      const { result } = await requestSmokeCommand(
        smoke,
        'eval-js',
        { code: 'return window.__videorcSmokeScenePresets?.state?.() ?? null' },
        { timeoutMs }
      )
      return (
        result?.canSave === true &&
        result.diagnostics.wsStatus === 'connected' &&
        result.diagnostics.hasScene === true &&
        result.diagnostics.sourceStatusKnown === true
      )
    }, 'the Studio connected with its scene loaded')
    // A scene owns the fixture too (D2/D9): a later renderer resync must
    // restore this screen-only pattern, not a camera-enabled default. Each
    // step reads the hook again: it is rebuilt every render, and an old one
    // holds that render's closures.
    const prepared = await requestSmokeCommand(
      smoke,
      'eval-js',
      {
        code: `
      const hook = () => window.__videorcSmokeScenePresets;
      const library = JSON.parse(window.__videorcUiSettings?.getItem('videorc.scenes.v2'));
      const scene = library.scenes.find((entry) => entry.id === library.onStreamId);
      scene.shows = {kind: 'test-pattern'};
      scene.layouts.horizontal.layoutPreset = 'screen-only';
      if (!await hook().edit(scene)) throw new Error('Fixture scene edit refused');
      await hook().pickCameraOff();
      if (!await hook().apply(scene.id)) throw new Error('Fixture scene apply refused');
      return hook().state();
    `
      },
      { timeoutMs }
    )
    await waitFor(async () => {
      const { result } = await requestSmokeCommand(
        smoke,
        'eval-js',
        { code: 'return window.__videorcSmokeScenePresets.state()' },
        { timeoutMs }
      )
      return (
        result.canSave &&
        result.visual.sources.cameraOff === true &&
        !result.visual.sources.cameraId &&
        result.visual.sources.testPattern === true &&
        result.visual.layout.layoutPreset === 'screen-only'
      )
    }, 'the renderer-owned screen-only pattern with Camera Off')
    assert(prepared.result.activeId, 'the fixture must keep a scene on stream')
  }

  /** GPUI: the same fixture through the Studio smoke handler: Camera Off, the
   * screen-only layout over the test pattern, saved as a scene and on stream. */
  async function prepareGpuiFixture() {
    await waitFor(async () => {
      const state = await requestSmokeCommand(smoke, 'studio-state', {}, { timeoutMs })
      const scenes = await requestSmokeCommand(smoke, 'studio-scenes-state', {}, { timeoutMs })
      return (
        state?.bootstrapped === true &&
        state?.connection?.state === 'connected' &&
        scenes?.loaded === true &&
        !scenes?.readOnly
      )
    }, 'the Studio connected with its scene loaded')
    await requestSmokeCommand(
      smoke,
      'select-camera-device',
      { off: true, settleMs: 0 },
      { timeoutMs }
    )
    await requestSmokeCommand(
      smoke,
      'select-layout-preset',
      { preset: 'screen-only', settleMs: 0 },
      { timeoutMs }
    )
    const saved = await requestSmokeCommand(
      smoke,
      'studio-scene-save',
      { name: 'Live background fixture' },
      { timeoutMs }
    )
    assert(saved?.applied, `the fixture scene did not go on stream: ${JSON.stringify(saved)}`)
    await waitFor(async () => {
      const scenes = await requestSmokeCommand(smoke, 'studio-scenes-state', {}, { timeoutMs })
      const visual = scenes?.visual
      return (
        scenes?.onStreamId === saved.id &&
        visual?.cameraOff === true &&
        !visual?.cameraId &&
        visual?.testPattern === true &&
        visual?.layoutPreset === 'screen-only'
      )
    }, 'the Studio-owned screen-only pattern with Camera Off')
  }

  async function runCase(testCase, index) {
    const label = caseLabel(testCase)
    const background = liveBackground(testCase)
    await applyPreview(background, testCase)
    if (idleReporter === 'proof-surface') {
      await waitForProofSurfaceLiveBackground(testCase, background)
    } else {
      await waitForIdleCompositorLiveBackground(testCase, background)
    }

    const scene = await request(ws, timeoutMs, 'scene.get')
    const capability = await requestSmokeCommand(
      smoke,
      'authorize-smoke-resource',
      { path: outputDirectory, kind: 'output-directory' },
      { timeoutMs }
    )
    // Plan 193: a stream case sends its stream to a local RTMP listener.
    const target = testCase.stream ? rtmpTarget(testCase, index) : null
    const listener = target ? spawnRtmpListener(target) : null
    let started
    let stopped
    let late
    const samples = []
    try {
      if (listener) {
        await sleep(RTMP_BIND_MS) // Deliberate: ffmpeg must be listening before the session dials.
        assert.equal(
          listener.process.exitCode,
          null,
          `${label}: the local RTMP listener exited: ${listener.stderr.join('').trim()}`
        )
      }
      collectGuardReports = true
      started = await request(ws, timeoutMs, 'session.start', {
        ...sessionParams(capability.capabilityId, testCase, target),
        scene: {
          ...scene,
          background,
          outputs: scene.outputs.map((output) => ({
            ...output,
            ...(output.kind === 'stream' && testCase.stream
              ? testCase.stream
              : { width: testCase.width, height: testCase.height, fps: testCase.fps })
          }))
        }
      })
      assert(
        started.state === 'recording' || (target && started.state === 'streaming'),
        `${label}: the session must record, got ${started.state}`
      )
      await sleep(1500) // Deliberate: past the start transient before sampling uploads.
      const until = Date.now() + testCase.seconds * 1000
      while (Date.now() < until) {
        samples.push(await status())
        await sleep(500)
      }
      late = await status()
      collectGuardReports = false
      Object.assign(
        currentCase,
        liveBackgroundTimingSummary(
          late.liveBackground,
          currentCase.guardReports.filter(
            (report) => report.width === testCase.width && report.height === testCase.height
          ),
          TIMING_REFERENCE_MS[testCase.height]
        ),
        { endRendering: late.liveBackground?.rendering ?? null }
      )
      console.log(`${label}: at the end of the take ${JSON.stringify(late.liveBackground)}`)
      stopped = await request(ws, timeoutMs, 'session.stop')
    } finally {
      await stopRtmpListener(listener)
    }
    const path = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 120000 })
    if (idleReporter === 'proof-surface') {
      // Composition stopped: the GLES thread stops and takes the take's status
      // down while the scene keeps the live background. The idle preview is
      // the proof surface's again. A scene the app re-committed without the
      // background clears any status by itself: put this one back and judge
      // the status with the background in the scene.
      let idle
      let state
      let appliedAt = Date.now()
      let reapplied = 0
      // Evidence: whether the take's status was seen outliving it (`stale`).
      const states = []
      await waitFor(
        async () => {
          idle = await status()
          state = afterTakeLiveBackgroundState(idle, background.assetId)
          if (states.at(-1) !== state) states.push(state)
          if (state === 'displaced' && Date.now() - appliedAt > 1500 && reapplied < 5) {
            reapplied += 1
            console.log(
              `${label}: the app displaced the preview scene after the take; applying again`
            )
            await applyPreview(background, testCase)
            appliedAt = Date.now()
          }
          return state === 'clear'
        },
        () =>
          `${label}: the stopped take to leave no live background in status; last ${JSON.stringify({
            states,
            liveBackground: idle?.liveBackground,
            programs: idle?.framePipeline?.liveBackgroundPrograms,
            scratchBytes: idle?.framePipeline?.liveBackgroundScratchBytes
          })}`
      )
      console.log(
        `${label}: after the take the scene keeps the background and status none (${states.join(' -> ')}; re-applied ${reapplied}x)`
      )
    }

    // The guard may halve the internal size on a busy host (it still moves);
    // falling back to the poster mid-recording fails. A record-and-stream
    // session starts a new compositor run, whose status carries no live
    // background until its first 2 s diagnostic window: skip only those
    // leading samples (the artifacts below judge the pixels from 1 s on).
    const firstReported = samples.findIndex((sample) => sample.liveBackground !== undefined)
    assert(firstReported >= 0, `${label}: no status sample reported the live background`)
    // Samples are 0.5 s apart from 1.5 s in; the first window ends by 2 s, so
    // more than 3 s without status is a real gap, not the window.
    assert(
      firstReported <= 6,
      `${label}: the live background was missing from status for ${firstReported} samples`
    )
    if (firstReported > 0) {
      console.log(
        `${label}: ${firstReported}/${samples.length} samples came before the new run's first status`
      )
    }
    const continuityFailures = liveBackgroundContinuityFailures(
      [...samples.slice(firstReported), late],
      {
        forced,
        guardReports: currentCase.guardReports
      }
    )
    assert.deepEqual(continuityFailures, [], `${label}: ${continuityFailures.join('; ')}`)
    if (idleReporter === 'proof-surface') {
      // The idle Linux preview has no compositor report to name the case: the
      // take's run is where its id (and a forced still's reason) is checked.
      const mismatched = liveBackgroundSampleMismatches(samples.slice(firstReported), {
        id: testCase.id,
        forced
      })
      assert.equal(
        mismatched.length,
        0,
        `${label}: status named another live background: ${JSON.stringify(mismatched.map((sample) => sample.liveBackground))}`
      )
    }
    const halved = samples.filter((sample) => sample.liveBackground?.rendering === 'half').length
    currentCase.halfSamples = halved
    currentCase.statusSamples = samples.length
    if (halved > 0) {
      console.log(`${label}: the guard drew at half size for ${halved}/${samples.length} samples`)
    }
    // The uploads baseline is the first status the session's run published.
    const early = samples[firstReported]
    assert.equal(
      late.framePipeline.immutableTextureUploads,
      early.framePipeline.immutableTextureUploads,
      `${label}: immutable texture uploads grew while the live background showed`
    )
    if (!forced) {
      assert(late.framePipeline.liveBackgroundPrograms > 0, 'the live programs are counted')
      assert(
        Number.isFinite(currentCase.p95Ms) && currentCase.p95Ms >= 0,
        `${label}: missing or invalid p95 timing diagnostic`
      )
    }
    console.log(
      `${label}: p50 ${currentCase.p50Ms ?? 'n/a'} ms (${currentCase.p50Source}), p95 ${currentCase.p95Ms ?? 'n/a'} ms (reference ${currentCase.referenceMs}, informational only), load ${loadavg()[0].toFixed(1)}`
    )
    verifyArtifact(path, testCase, `${label} recording`)
    const quality = await analyzeRecording(path, {
      ffmpegPath,
      ffprobePath,
      intendedFps: testCase.fps,
      expectAudio: true,
      microphoneAvailable: sessionSelectsMicrophone({
        microphoneId: smokeMicrophoneId(process.platform)
      }),
      gates: { requireMotion: false }
    })
    assert(quality.verdict.pass, `${path}: ${quality.verdict.failures.join('; ')}`)
    if (target) verifyStream(path, target.receivedPath, testCase, label)
    console.log(`Live background case OK: ${label}`)
  }

  /** macOS: the idle preview's compositor draws the live background and reports it. */
  async function waitForIdleCompositorLiveBackground(testCase, background) {
    let appliedAt = Date.now()
    const expected = forced ? 'still' : 'shader'
    let seen
    let reapplied = 0
    await waitFor(
      async () => {
        seen = await status()
        // The previous case's background can still be reporting for a moment
        // (plan 194's cases run back to back): wait for this one's id too.
        if (
          seen.liveBackground?.rendering === expected &&
          seen.liveBackground?.id === testCase.id
        ) {
          return true
        }
        // Until the preview first shows the app's own committed scene, main's
        // first-frame watchdog re-commits that scene over this smoke's
        // (`resync-scene`), and the compositor loses the live background.
        // Put it back (the recording below passes its scene explicitly).
        if (!seen.liveBackground && Date.now() - appliedAt > 1500 && reapplied < 5) {
          reapplied += 1
          console.log(`${testCase.id}: the app displaced the preview scene; applying again`)
          await applyPreview(background, testCase)
          appliedAt = Date.now()
        }
        return false
      },
      () =>
        `${testCase.id} to render as ${expected}; last ${JSON.stringify({
          liveBackground: seen?.liveBackground,
          programs: seen?.framePipeline?.liveBackgroundPrograms,
          scratchBytes: seen?.framePipeline?.liveBackgroundScratchBytes,
          backend: seen?.backend,
          framesRendered: seen?.framesRendered,
          sceneRevision: seen?.sceneRevision,
          sceneSources: seen?.sceneSources?.map((source) => [source.kind, source.id, source.state])
        })}`
    )
    const live = (await status()).liveBackground
    assert.equal(live.id, testCase.id)
    if (forced) assert.equal(live.reason, 'forced', 'a forced still names its reason')
  }

  /**
   * Linux (fix plan 0007): the proof surface draws the idle preview's live
   * background and reports it; the idle compositor composes no pixels and
   * reports none. A poster passes only when the launch turned Chromium's GPU
   * off (this host's SwiftShader), and holds no canvas.
   */
  async function waitForProofSurfaceLiveBackground(testCase, background) {
    const gpuDisabled = chromiumGpuDisabled(process.env)
    let appliedAt = Date.now()
    let reapplied = 0
    let inspected
    let seen
    let verdict = null
    await waitFor(
      async () => {
        inspected = await requestSmokeCommand(
          smoke,
          'inspect-native-preview-live-background',
          {},
          { timeoutMs }
        )
        verdict = proofSurfaceLiveBackgroundVerdict(inspected?.liveBackground, testCase, {
          gpuDisabled
        })
        if (verdict) return true
        seen = await status()
        // Only a scene without this background was displaced; a surface that
        // is still starting keeps the background in the scene.
        if (
          !sceneCarriesBackground(seen, background.assetId) &&
          Date.now() - appliedAt > 1500 &&
          reapplied < 5
        ) {
          reapplied += 1
          console.log(`${testCase.id}: the app displaced the preview scene; applying again`)
          await applyPreview(background, testCase)
          appliedAt = Date.now()
        }
        return false
      },
      () =>
        `${testCase.id} on the proof surface; last ${JSON.stringify({
          inspected,
          sceneRevision: seen?.sceneRevision,
          sceneSources: seen?.sceneSources?.map((source) => [source.kind, source.id, source.state])
        })}`
    )
    const live = inspected.liveBackground
    assert.notEqual(
      verdict,
      'failed',
      `${testCase.id}: the proof surface shows the poster (gpu ${gpuDisabled ? 'off' : 'on'}): ${JSON.stringify(live)}`
    )
    assert.equal(
      inspected.canvasCount,
      verdict === 'shader' ? 1 : 0,
      `${testCase.id}: the proof surface's canvases: ${JSON.stringify(inspected)}`
    )
    if (verdict === 'host-still') {
      console.log(
        `${testCase.id}: the proof surface shows the poster (${live.reason}: ${live.detail ?? 'n/a'}); this host's Chromium runs without a GPU, so the idle preview cannot move here. The take below checks the shader.`
      )
    } else {
      console.log(`${testCase.id}: the proof surface draws the shader (${live.renderer ?? 'n/a'})`)
    }
    await waitFor(
      async () => compositorDrawsNoLiveBackground((seen = await status())),
      () =>
        `the idle compositor to report no live background (it composes no pixels on Linux); last ${JSON.stringify(
          {
            liveBackground: seen?.liveBackground,
            programs: seen?.framePipeline?.liveBackgroundPrograms,
            scratchBytes: seen?.framePipeline?.liveBackgroundScratchBytes
          }
        )}`
    )
  }

  /**
   * Plan 193: the received stream moves like the recording. Before plan 193 the
   * stream leg drew the poster, so its ring was still while the recording's
   * moved; the cross-check fails a stream that shows a still on either leg.
   */
  function verifyStream(recordingPath, streamPath, testCase, label) {
    verifyArtifact(streamPath, testCase, `${label} stream`)
    const size = probeVideoSize(streamPath)
    assert.deepEqual(
      size,
      { width: testCase.stream.width, height: testCase.stream.height },
      `${label}: the received stream is ${JSON.stringify(size)}`
    )
    // Both legs on the same square: the ring square, or, when that one is
    // dark on the recording (Ghost Fibers' dots, 2026-11-26), the
    // recording's busiest margin square.
    let square = { name: RING_SQUARES[0].name, rect: RING_SQUARE }
    let recordingMotion = squareMotion(recordingPath, square.rect)
    if (!forced && recordingMotion <= 1) {
      const busiest = busiestRingSquare(measureRingSquares(recordingPath))
      if (busiest && busiest.motion > recordingMotion) {
        square = busiest
        recordingMotion = busiest.motion
      }
    }
    const streamMotion = squareMotion(streamPath, square.rect)
    console.log(
      `${label}: ${square.name} ring square motion recording ${recordingMotion.toFixed(2)}, stream ${streamMotion.toFixed(2)} per 0.2 s`
    )
    if (forced) {
      assert(
        streamMotion < 0.75,
        `${streamPath}: a forced still must not move on the stream (${streamMotion})`
      )
      return
    }
    const ratio = streamMotion / Math.max(recordingMotion, 0.01)
    assert(
      ratio >= 0.5 && ratio <= 2,
      `${label}: the stream's ring moves ${streamMotion.toFixed(2)} against the recording's ${recordingMotion.toFixed(2)} (ratio ${ratio.toFixed(2)}, want 0.5–2)`
    )
  }

  function verifyArtifact(path, testCase, label) {
    assert(path && existsSync(path) && statSync(path).size > 0, `missing artifact ${path}`)
    const ring = grayTimeline(path, RING)
    const stage = grayTimeline(path, STAGE)
    const steps = ring.slice(1).map((frame, index) => meanAbsDiff(frame, ring[index]))
    const motion = steps.reduce((sum, value) => sum + value, 0) / steps.length
    console.log(`${label}: ring motion ${motion.toFixed(2)} per 0.5 s`)
    if (forced) {
      assert(motion < 0.75, `${path}: a forced still must not move (ring motion ${motion})`)
    } else {
      // Line Waves' thin lines average away in the 16 × 16 thumbnail (about
      // 1 per 0.5 s); the finer square still sees them (about 3.7 per 0.2 s).
      const fine = motion > 1 ? null : squareMotion(path)
      // Plan 194: Beams drifts slowly over a dark ring at Calm (about 0.2 per
      // 0.5 s), but across the take the ring still changes (about 3 in 5 s).
      const drift = motion > 1 || fine > 1 ? null : ringDrift(path)
      // Ghost Fibers' dots on black can leave the ring strip and its square
      // dark for a whole take (2026-11-26): judge the busiest margin square.
      const sparse =
        motion > 1 || fine > 1 || drift > 1.5 ? null : busiestRingSquare(measureRingSquares(path))
      console.log(
        `${label}: ring square ${fine?.toFixed(2)}, drift across the take ${drift?.toFixed(2)}${sparse ? `, busiest square ${sparse.name} ${sparse.motion.toFixed(2)}` : ''}`
      )
      assert(
        motion > 1 || fine > 1 || drift > 1.5 || sparse?.motion > SPARSE_RING_MOTION,
        `${path}: the live background ring does not move (motion ${motion}, square ${fine}, drift ${drift}, busiest square ${sparse?.name} ${sparse?.motion})`
      )
      // A slow background (Beams, Color Bends: every frame changes, by 0.03
      // to 0.2) stays under freezedetect's noise floor for half a second; a
      // stall still shows over two. A sparse one is watched where it moves.
      const freezes = freezeStarts(path, sparse?.rect ?? RING, motion < 2 ? 2 : 0.5)
      assert.equal(freezes.length, 0, `${path}: the ring froze at ${freezes.join(', ')} s`)
    }
    // The stage shows the synthetic screen, never the background.
    const stageVsRing = meanAbsDiff(stage.at(-1), ring.at(-1))
    assert(stageVsRing > 8, `${path}: the stage looks like the background (${stageVsRing})`)
  }

  async function applyPreview(background, testCase) {
    await request(ws, timeoutMs, 'scene.layout.apply_preview', {
      sources: { testPattern: true },
      layout: LAYOUT,
      video: {
        preset: 'custom',
        width: testCase.width,
        height: testCase.height,
        fps: testCase.fps,
        bitrateKbps: 6000
      },
      ...(background ? { background } : {})
    })
  }

  async function status() {
    return request(ws, 4000, 'compositor.status')
  }

  async function waitFor(check, what) {
    const deadline = Date.now() + timeoutMs
    while (!(await check())) {
      if (Date.now() >= deadline) {
        assert.fail(`Timed out waiting for ${typeof what === 'function' ? what() : what}`)
      }
      await sleep(100)
    }
  }
} finally {
  collectGuardReports = false
  try {
    await stopApp()
    appStopped = true
  } finally {
    const summary = {
      status:
        appStopped &&
        offStateClean &&
        caseResults.length === CASES.length &&
        caseResults.every((result) => result.status === 'PASS')
          ? 'PASS'
          : 'FAIL',
      requestedCases: CASES.length,
      completedCases: caseResults.length,
      offStateClean,
      appStopped,
      forced,
      timingGated: false,
      cases: caseResults
    }
    writeFileSync(
      join(outputDirectory, 'live-background-summary.json'),
      JSON.stringify(summary, null, 2) + '\n'
    )
    console.log(
      'Live background summary (timings informational; p50 n/a when no transition log exposes it):'
    )
    console.table(
      caseResults.map((result) => ({
        case: result.case,
        status: result.status,
        p50Ms: result.p50Ms ?? 'n/a',
        p95Ms: result.p95Ms ?? 'n/a',
        referenceMs: result.referenceMs,
        endRendering: result.endRendering ?? 'n/a',
        halfSamples: result.halfSamples ?? 'n/a'
      }))
    )
  }
}

function liveBackground({ id, look }) {
  return {
    assetId: `live-${id}-${look}`,
    managedAssetPath: `videorc-asset://background/live-${id}-${look}.webp`,
    fit: 'fill',
    scale: 100,
    offsetX: 0,
    offsetY: 0,
    blurPx: 0,
    dimPercent: 0,
    saturationPercent: 100,
    vignettePercent: 0,
    visibilityPercent: 20,
    live: { id, look, motion: 'calm' }
  }
}

function sessionParams(outputDirectoryCapability, testCase, target) {
  const params = {
    sources: { testPattern: true, microphoneId: smokeMicrophoneId(process.platform) },
    layout: LAYOUT,
    output: {
      recordEnabled: true,
      streamEnabled: Boolean(target),
      outputDirectoryCapability,
      video: {
        preset: 'custom',
        width: testCase.width,
        height: testCase.height,
        fps: testCase.fps,
        bitrateKbps: testCase.height > 1080 ? 20000 : 8000
      },
      rtmp: target
        ? { preset: 'custom', serverUrl: target.serverUrl, streamKey: target.streamKey }
        : { preset: 'custom', serverUrl: '', streamKey: '' }
    }
  }
  if (!target) return params
  // Plan 193: one custom RTMP destination at a stream-safe preset, the shape
  // the comment-highlight stream smoke uses.
  const timestamp = '2026-01-01T00:00:00.000Z'
  const preset = `stream-safe-${testCase.stream.height}p${testCase.stream.fps}`
  return {
    ...params,
    streaming: {
      enabled: true,
      mode: 'single',
      targets: [
        {
          id: target.id,
          platform: 'custom',
          label: target.label,
          enabled: true,
          serverUrl: target.serverUrl,
          urlMode: 'server-and-key',
          streamKey: target.streamKey,
          streamKeyPresent: true,
          authMode: 'manual-rtmp',
          outputPreset: preset,
          outputBitrateKbps: 6000,
          createdAt: timestamp,
          updatedAt: timestamp
        }
      ],
      selectedTargetId: target.id,
      defaultOutputPreset: preset,
      defaultBitrateKbps: 6000,
      enabledTargetIds: [target.id]
    },
    captions: { burnTarget: 'off', position: 'bottom', textSize: 'm' }
  }
}

function widthFor(height) {
  return Math.round((height * 16) / 9)
}

function caseLabel({ id, height, fps, stream }) {
  return `${id} ${height}p${fps}${stream ? ` + stream ${stream.height}p${stream.fps}` : ''}`
}

function rtmpTarget(testCase, index) {
  const port = RTMP_BASE_PORT + index
  const streamKey = `live-background-${index}`
  return {
    id: `live-background-${index}`,
    label: `Local ${caseLabel(testCase)}`,
    serverUrl: `rtmp://127.0.0.1:${port}/live`,
    streamKey,
    listenUrl: `rtmp://127.0.0.1:${port}/live/${streamKey}`,
    receivedPath: join(outputDirectory, `stream-received-${index}-${testCase.id}.flv`)
  }
}

function spawnRtmpListener(target) {
  const stderr = []
  const child = spawn(
    ffmpegPath,
    [
      '-y',
      '-nostdin',
      '-hide_banner',
      '-loglevel',
      'error',
      '-listen',
      '1',
      '-i',
      target.listenUrl,
      '-c',
      'copy',
      '-f',
      'flv',
      target.receivedPath
    ],
    { stdio: ['ignore', 'ignore', 'pipe'] }
  )
  child.stderr.setEncoding('utf8')
  child.stderr.on('data', (text) => stderr.push(text))
  return { process: child, stderr }
}

async function stopRtmpListener(listener) {
  const child = listener?.process
  if (!child?.pid || child.exitCode !== null) return
  // The listener ends by itself when the session closes its RTMP connection.
  await waitForExit(child, 3000)
  if (child.exitCode !== null) return
  child.kill('SIGTERM')
  await waitForExit(child, 1000)
  if (child.exitCode === null) child.kill('SIGKILL')
  await waitForExit(child, 1000)
}

function waitForExit(child, timeout) {
  if (child.exitCode !== null) return Promise.resolve()
  return new Promise((resolveWait) => {
    const timer = setTimeout(resolveWait, timeout)
    child.once('exit', () => {
      clearTimeout(timer)
      resolveWait()
    })
  })
}

function probeVideoSize(path) {
  const probe = spawnSync(
    ffprobePath,
    [
      '-v',
      'error',
      '-select_streams',
      'v:0',
      '-show_entries',
      'stream=width,height',
      '-of',
      'csv=p=0:s=x',
      path
    ],
    { encoding: 'utf8' }
  )
  const match = /^(\d+)x(\d+)/.exec(String(probe.stdout).trim())
  return match ? { width: Number(match[1]), height: Number(match[2]) } : null
}

/** Plan 193: mean frame-to-frame change of a ring square, 64 × 64 at 5 per second. */
function squareMotion(path, rect = RING_SQUARE) {
  const frames = grayTimeline(path, rect, { size: 64, fps: 5 })
  const steps = frames.slice(1).map((frame, index) => meanAbsDiff(frame, frames[index]))
  return steps.reduce((sum, value) => sum + value, 0) / steps.length
}

/** Every margin square's motion, for `busiestRingSquare`. */
function measureRingSquares(path) {
  return RING_SQUARES.map((square) => ({ ...square, motion: squareMotion(path, square.rect) }))
}

/** Plan 194: how far the ring moves from the take's first sample to its last (64 × 64). */
function ringDrift(path) {
  const frames = grayTimeline(path, RING, { size: 64, fps: 2 })
  return meanAbsDiff(frames[0], frames.at(-1))
}

/** A grey thumbnail of a rect (16×16, every 0.5 s unless told otherwise). */
function grayTimeline(path, rect, { size = 16, fps = 2 } = {}) {
  const result = spawnSync(
    ffmpegPath,
    [
      '-hide_banner',
      '-loglevel',
      'error',
      '-i',
      path,
      '-vf',
      `fps=${fps},crop=iw*${rect.w}:ih*${rect.h}:iw*${rect.x}:ih*${rect.y},scale=${size}:${size},format=gray`,
      '-f',
      'rawvideo',
      'pipe:1'
    ],
    { encoding: null, maxBuffer: 64 * 1024 * 1024 }
  )
  assert(
    result.status === 0,
    `${path}: ffmpeg failed (status ${result.status}, signal ${result.signal}, ${result.error?.message ?? 'spawned'}): ${result.stderr?.toString() ?? ''}`
  )
  const frameBytes = size * size
  const frames = []
  for (let offset = 0; offset + frameBytes <= result.stdout.length; offset += frameBytes) {
    frames.push(result.stdout.subarray(offset, offset + frameBytes))
  }
  assert(frames.length >= fps + 2, `${path}: too few frames sampled (${frames.length})`)
  // Skip the first second (start transient).
  return frames.slice(fps)
}

function meanAbsDiff(a, b) {
  let sum = 0
  for (let index = 0; index < a.length; index += 1) sum += Math.abs(a[index] - b[index])
  return sum / a.length
}

/** freezedetect over the ring: any freeze longer than `seconds` (half a second). */
function freezeStarts(path, rect, seconds = 0.5) {
  const result = spawnSync(
    ffmpegPath,
    [
      '-hide_banner',
      '-i',
      path,
      '-vf',
      `crop=iw*${rect.w}:ih*${rect.h}:iw*${rect.x}:ih*${rect.y},freezedetect=n=0.002:d=${seconds}`,
      '-map',
      '0:v',
      '-f',
      'null',
      '-'
    ],
    { encoding: 'utf8' }
  )
  return [...result.stderr.matchAll(/freeze_start: ([\d.]+)/g)]
    .map((match) => Number(match[1]))
    .filter((start) => start > 1)
}

function sleep(ms) {
  return new Promise((resolveSleep) => setTimeout(resolveSleep, ms))
}
