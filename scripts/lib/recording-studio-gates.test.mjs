import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'

import {
  buildRecordingStudioGateSteps,
  bundledFfmpegPath,
  formatRecordingStudioGatePlan,
  RECORDING_STUDIO_APP_TARGET_ENV,
  recordingStudioStepEnv
} from './recording-studio-gates.mjs'

describe('recordingStudioStepEnv', () => {
  const steps = buildRecordingStudioGateSteps()
  const byArg = (arg) => steps.find((step) => step.args.includes(arg))
  const base = {
    VIDEORC_APP: 'gpui',
    VIDEORC_GPUI_APP_BINARY: '/t/Videorc',
    VIDEORC_DEV_BACKEND_PROFILE: 'release',
    VIDEORC_SMOKE_AGENT_BRIDGE: '/t/videorc-mcp',
    VIDEORC_BACKEND_TEST_EXECUTABLE: '/t/videorc_backend-hash',
    PATH: '/bin'
  }
  const out = { VIDEORC_SMOKE_OUTPUT_DIR: '/e/01' }

  it('runs the unit tests without the app-target variables, which they read as ambient input', () => {
    for (const arg of ['test', 'test:scripts']) {
      const env = recordingStudioStepEnv(byArg(arg), base, out)
      for (const name of RECORDING_STUDIO_APP_TARGET_ENV) assert.equal(name in env, false, name)
      assert.equal(env.PATH, '/bin')
      assert.equal(env.VIDEORC_SMOKE_OUTPUT_DIR, '/e/01')
    }
  })

  it('keeps the app choice for app smokes and the step env on top', () => {
    const env = recordingStudioStepEnv(byArg('smoke:dev'), base, out)
    assert.equal(env.VIDEORC_APP, 'gpui')
    for (const name of RECORDING_STUDIO_APP_TARGET_ENV) assert.equal(env[name], base[name], name)
    const surface = byArg('smoke:preview-surface')
    assert.equal(
      recordingStudioStepEnv(surface, base).VIDEORC_PREVIEW_SURFACE_MIN_FPS,
      surface.env.VIDEORC_PREVIEW_SURFACE_MIN_FPS
    )
    assert.equal(base.VIDEORC_APP, 'gpui', 'the base env is not changed')
  })
})

describe('buildRecordingStudioGateSteps', () => {
  it('covers studio unit tests, script A/V tests, backend studio modules, and app smoke', () => {
    const steps = buildRecordingStudioGateSteps()
    const labels = steps.map((step) => step.label)

    assert.deepEqual(labels, [
      'desktop recording studio unit tests',
      'script artifact analyzer and A/V sync tests',
      'FFmpeg live microphone control probe',
      'backend live layout tests',
      'backend scene layout tests',
      'backend recording pipeline tests',
      'backend camera look parity against the bundled FFmpeg',
      'backend audio pipeline tests',
      'backend noise cleanup tests',
      'scene switch recording and stream pixel artifacts',
      'app scenes, follow the app in front and Hide screen smoke (plan 210)',
      'separate source recordings fixture take',
      'soundboard fixture press',
      'separate source production session runtime',
      'freeform editor pointer continuity smoke',
      'live captions transport contract smoke',
      'live captions mute/gain and record+stream artifact smoke',
      'noise cleanup final-artifact smoke',
      'dev app all-layout recording artifact smoke',
      'app quit during recording finalization smoke',
      'record start/stop latency gate',
      'output-stall microphone survival smoke',
      'imported screen image recording smoke',
      'banners recording and stream smoke',
      'HTML overlay recording and stream smoke',
      'live background recording smoke',
      'real-user launch first-frame contract smoke',
      'layout/source preview liveness smoke',
      'active-session live layout switch recording smoke',
      'scene switch back to a window scene while recording probe',
      'comment highlight stream artifact smoke',
      'living Buddy pet recording artifact smoke',
      'detached Comments command relay probe',
      'backend-owned preview scene commit smoke',
      'preview main pump diagnostics smoke',
      'preview click/focus continuity smoke',
      'preview interaction stress smoke',
      'detached preview lifecycle probe',
      'preview window placement + docked stick probe',
      'detached native preview surface reattach smoke',
      'native preview presentation across overlay changes smoke',
      'performance check invisible in the Preview smoke',
      'real ScreenCaptureKit screen recording smoke',
      'Notes window recording invisibility smoke',
      'system audio capture smoke'
    ])
    assert.deepEqual(steps[0].args, [
      '--filter',
      '@videorc/desktop',
      'test',
      'capture.test.ts',
      'caption-overlay.test.ts',
      'captions-ui.test.ts',
      'background-assets.test.ts',
      'session-params.test.ts',
      'studio-health.test.ts',
      'noise-cleanup-view.test.ts',
      'library-noise-cleanup.test.ts',
      'studio-provider.integration.test.ts',
      'backend-rpc-contract.test.ts',
      'native-preview-present-policy.test.ts',
      'native-preview-first-frame.test.ts',
      'backend-isolation.test.ts'
    ])
    assert.deepEqual(steps[1].args, ['test:scripts'])
    assert.deepEqual(steps[2].args, ['probe:live-audio-controls'])
    assert.deepEqual(steps[6].args, [
      'test',
      '-p',
      'videorc-backend',
      'recording::tests::camera_look_ffmpeg_lut_agrees_with_float_law',
      '--',
      '--ignored',
      '--exact'
    ])
    assert.equal(steps[6].env.VIDEORC_BUNDLED_FFMPEG_PATH, bundledFfmpegPath())
    assert.deepEqual(steps.at(-30).args, ['smoke:captions-contract'])
    assert.deepEqual(steps.at(-29).args, ['smoke:captions-live'])
    assert.deepEqual(steps.at(-28).args, ['smoke:noise-cleanup'])
    assert.deepEqual(steps.at(-27).args, ['smoke:dev'])
    assert.deepEqual(steps.at(-26).args, ['smoke:app-quit-recording'])
    assert.deepEqual(steps.at(-25).args, ['smoke:record-latency:gate'])
    assert.deepEqual(steps.at(-24).args, ['smoke:output-stall'])
    assert.deepEqual(steps.at(-23).args, ['smoke:screens'])
    assert.deepEqual(steps.at(-22).args, ['smoke:banners'])
    assert.deepEqual(steps.at(-21).args, ['smoke:html-overlay'])
    assert.deepEqual(steps.at(-20).args, ['smoke:live-background'])
    assert.deepEqual(steps.at(-19).args, ['smoke:preview-real-launch'])
    assert.deepEqual(steps.at(-18).args, ['smoke:layout-source-loop'])
    assert.deepEqual(steps.at(-17).args, ['smoke:live-layout-switch-recording'])
    assert.deepEqual(steps.at(-16).args, ['probe:scene-window-switch:switch-back'])
    assert.deepEqual(steps.at(-15).args, ['smoke:comment-highlight-stream'])
    assert.deepEqual(steps.at(-14).args, ['smoke:buddy-pet'])
    assert.deepEqual(steps.at(-13).args, ['probe:comments-window'])
    assert.deepEqual(steps.at(-12).args, ['smoke:preview-scene-commit'])
    assert.deepEqual(steps.at(-11).args, ['smoke:preview-pump-diagnostics'])
    assert.deepEqual(steps.at(-10).args, ['smoke:preview-click-focus'])
    assert.deepEqual(steps.at(-9).args, ['smoke:preview-interaction-stress'])
    assert.deepEqual(steps.at(-8).args, ['probe:preview-lifecycle'])
    assert.deepEqual(steps.at(-7).args, ['probe:preview-window'])
    assert.deepEqual(steps.at(-6).args, ['smoke:preview-surface'])
    assert.equal(steps.at(-6).env.VIDEORC_PREVIEW_SURFACE_MIN_FPS, '30')
    assert.equal(steps.at(-6).env.VIDEORC_PREVIEW_SURFACE_MAX_INTERVAL_P95_MS, '120')
    assert.equal(steps.at(-6).env.VIDEORC_PREVIEW_SURFACE_MAX_INPUT_TO_PRESENT_P95_MS, '100')
    assert.deepEqual(steps.at(-5).args, ['smoke:preview-overlay-presentation'])
    assert.deepEqual(steps.at(-4).args, ['smoke:preview-check-invisible'])
    assert.deepEqual(steps.at(-3).args, ['smoke:screen-recording-real'])
    assert.equal(steps.at(-3).env.VIDEORC_BASELINE_SOURCE_READINESS_MS, '60000')
    assert.deepEqual(steps.at(-2).args, ['smoke:notes-window-invisible'])
    assert.equal(steps.at(-2).env.VIDEORC_BASELINE_SOURCE_READINESS_MS, '60000')
    assert.deepEqual(steps.at(-1).args, ['smoke:system-audio'])
  })

  it('pins the camera look parity test to the bundled FFmpeg, never PATH (plan 213 I)', () => {
    const steps = buildRecordingStudioGateSteps({
      includeAppSmoke: false,
      bundledFfmpeg: '/bundle/bin/ffmpeg'
    })
    const parity = steps.find((step) => /camera look parity/.test(step.label))
    assert.ok(parity)
    assert.equal(parity.command, 'cargo')
    assert.ok(parity.args.includes('--ignored'))
    assert.ok(parity.args.includes('--exact'))
    assert.deepEqual(parity.env, { VIDEORC_BUNDLED_FFMPEG_PATH: '/bundle/bin/ffmpeg' })
    assert.equal(
      bundledFfmpegPath({ repoRoot: '/repo', platform: 'darwin' }),
      '/repo/vendor/ffmpeg/current/bin/ffmpeg'
    )
    assert.equal(
      bundledFfmpegPath({ repoRoot: '/repo', platform: 'linux' }),
      '/repo/vendor/ffmpeg/linux-x64/bin/ffmpeg'
    )
    assert.match(
      bundledFfmpegPath({ repoRoot: 'C:\\repo', platform: 'win32' }),
      /windows-x64[\\/]bin[\\/]ffmpeg\.exe$/
    )
  })

  it('can include the heavier native preview layout-stress smoke', () => {
    const steps = buildRecordingStudioGateSteps({ includeDeviceSmoke: true })
    const interactionDeviceSmoke = steps.at(-3)
    const liveLayoutDeviceSmoke = steps.at(-2)
    const deviceSmoke = steps.at(-1)

    assert.equal(
      interactionDeviceSmoke.label,
      'real-device preview interaction and recording artifact smoke'
    )
    assert.deepEqual(interactionDeviceSmoke.args, ['smoke:preview-interaction-stress:devices'])
    assert.equal(
      liveLayoutDeviceSmoke.label,
      'real ScreenCaptureKit live layout switch recording smoke'
    )
    assert.deepEqual(liveLayoutDeviceSmoke.args, ['smoke:live-layout-switch-recording:devices'])
    assert.equal(deviceSmoke.label, 'native preview source-complete layout stress recording smoke')
    assert.deepEqual(deviceSmoke.args, ['smoke:recording-native-preview'])
    assert.equal(deviceSmoke.env.VIDEORC_NATIVE_PREVIEW_SOURCE_COMPLETE_SCENE, '1')
    assert.equal(deviceSmoke.env.VIDEORC_NATIVE_PREVIEW_LAYOUT_STRESS_UPDATES, '4')
  })

  it('formats commands for dry-run evidence', () => {
    const report = formatRecordingStudioGatePlan({
      steps: buildRecordingStudioGateSteps({ includeDeviceSmoke: true })
    })

    assert.match(report, /recording-studio-gates: plan/)
    assert.match(report, /capture\.test\.ts/)
    assert.match(report, /test:scripts/)
    assert.match(report, /probe:live-audio-controls/)
    assert.match(report, /live_layout::tests::/)
    assert.match(
      report,
      // The checkout path may contain spaces (C:\Users\...\Web Projects).
      /VIDEORC_BUNDLED_FFMPEG_PATH=.+ cargo test -p videorc-backend recording::tests::camera_look_ffmpeg_lut_agrees_with_float_law -- --ignored --exact/
    )
    assert.match(report, /smoke:freeform-editor/)
    assert.match(report, /smoke:captions-contract/)
    assert.match(report, /smoke:captions-live/)
    assert.match(report, /noise_cleanup::tests::/)
    assert.match(report, /smoke:noise-cleanup/)
    assert.match(report, /smoke:dev/)
    assert.match(report, /smoke:app-quit-recording/)
    assert.match(report, /smoke:screens/)
    assert.match(report, /smoke:layout-source-loop/)
    assert.match(report, /smoke:live-layout-switch-recording/)
    assert.match(report, /smoke:comment-highlight-stream/)
    assert.match(report, /smoke:buddy-pet/)
    assert.match(report, /probe:comments-window/)
    assert.match(report, /smoke:preview-scene-commit/)
    assert.match(report, /smoke:preview-pump-diagnostics/)
    assert.match(report, /smoke:preview-click-focus/)
    assert.match(report, /smoke:preview-interaction-stress/)
    assert.match(report, /probe:preview-lifecycle/)
    assert.match(report, /probe:preview-window/)
    assert.match(report, /smoke:preview-surface/)
    assert.match(report, /smoke:preview-overlay-presentation/)
    assert.match(report, /smoke:preview-check-invisible/)
    assert.match(report, /smoke:screen-recording-real/)
    assert.match(report, /VIDEORC_BASELINE_SOURCE_READINESS_MS=60000/)
    assert.match(report, /smoke:notes-window-invisible/)
    assert.match(report, /smoke:system-audio/)
    assert.match(report, /VIDEORC_PREVIEW_SURFACE_MAX_INPUT_TO_PRESENT_P95_MS=100/)
    assert.match(report, /VIDEORC_NATIVE_PREVIEW_SOURCE_COMPLETE_SCENE=1/)
    assert.match(report, /VIDEORC_NATIVE_PREVIEW_LAYOUT_STRESS_UPDATES=4/)
    assert.match(report, /pnpm smoke:live-layout-switch-recording:devices/)
    assert.match(report, /pnpm smoke:preview-interaction-stress:devices/)
    assert.match(report, /pnpm smoke:recording-native-preview/)
  })

  it('resolves every package command in the complete local release gate', () => {
    const { scripts } = JSON.parse(
      readFileSync(new URL('../../package.json', import.meta.url), 'utf8')
    )
    const commands = [...scripts['smoke:local-gates'].matchAll(/(?:^|&&)\s*pnpm\s+([a-z][\w:-]*)/g)]
    assert.ok(commands.length > 0)
    for (const [, command] of commands) {
      assert.equal(typeof scripts[command], 'string', `Missing package script: ${command}`)
    }
  })

  it('keeps normal and device interaction-stress entrypoints available', () => {
    const packageJson = JSON.parse(
      readFileSync(new URL('../../package.json', import.meta.url), 'utf8')
    )

    assert.equal(
      packageJson.scripts['smoke:freeform-editor'],
      'node scripts/smoke-freeform-editor-app.mjs'
    )
    assert.equal(
      packageJson.scripts['smoke:preview-interaction-stress'],
      'node scripts/smoke-preview-interaction-stress-app.mjs'
    )
    assert.equal(
      packageJson.scripts['smoke:preview-interaction-stress:devices'],
      'node scripts/run-with-env.mjs --platform=darwin VIDEORC_PREVIEW_INTERACTION_DEVICE_SMOKE=1 -- node scripts/smoke-preview-interaction-stress-app.mjs'
    )
    assert.equal(packageJson.scripts['smoke:noise-cleanup'], 'node scripts/smoke-noise-cleanup.mjs')
    assert.equal(
      packageJson.scripts['smoke:app-quit-recording'],
      'node scripts/smoke-app-quit-recording-finalization.mjs'
    )
    assert.equal(
      packageJson.scripts['probe:live-audio-controls'],
      'node scripts/probe-live-audio-controls.mjs'
    )
    assert.equal(
      packageJson.scripts['smoke:noise-cleanup:bundled'],
      'node scripts/smoke-noise-cleanup.mjs --require-bundled'
    )

    for (const relativePath of [
      '../preflight-macos-package.mjs',
      '../preflight-windows-package.mjs'
    ]) {
      const source = readFileSync(new URL(relativePath, import.meta.url), 'utf8')
      assert.match(source, /smoke-noise-cleanup\.mjs/)
      assert.match(source, /--require-bundled/)
      assert.match(source, /pcm_s16le/)
    }
  })

  it('keeps the live app-quit finalization barrier and terminal artifact checks maintained', () => {
    const source = readFileSync(
      new URL('../smoke-app-quit-recording-finalization.mjs', import.meta.url),
      'utf8'
    )

    assert.match(source, /const MINIMUM_HOLD_MS = 30_000/)
    assert.match(source, /'authorize-smoke-resource'/)
    assert.match(source, /outputDirectoryCapability/)
    assert.match(source, /'session\.start'/)
    assert.match(source, /requestSmokeCommand\(smoke, 'app-quit'/)
    assert.match(source, /Electron begins teardown/)
    assert.match(source, /recovery\.value\.status, 'completed'/)
    // Instant stop (instant-record P2): the row is committed before the
    // background export, so the held row is completed + finalizing.
    assert.match(source, /heldDatabaseRow\.status, 'completed'/)
    assert.match(source, /heldDatabaseRow\.finalization_state, 'finalizing'/)
    assert.match(source, /completedRow\.finalization_state, 'finalized'/)
    assert.match(source, /completedRow\.status, 'completed'/)
    assert.match(source, /remainingRecoveryRecords/)
    assert.match(source, /analyzeRecording\(mp4Path/)
    assert.match(source, /ffprobePath: realFfprobe/)
    assert.match(source, /expectAudio: true/)
    assert.match(source, /waitForCleanProcessState/)
  })

  it('runs the live audio control probe against bundled FFmpeg on hosted Windows', () => {
    const workflow = readFileSync(
      new URL('../../.github/workflows/windows.yml', import.meta.url),
      'utf8'
    )
    const buildStep = workflow.indexOf('run: pnpm dist:desktop:windows')
    const probeStep = workflow.indexOf('run: pnpm probe:live-audio-controls')

    assert.notEqual(buildStep, -1)
    assert.ok(probeStep > buildStep)
    assert.match(
      workflow,
      /VIDEORC_SMOKE_FFMPEG_PATH: \$\{\{ github\.workspace \}\}\\apps\\desktop\\release\\win-unpacked\\resources\\ffmpeg\\bin\\ffmpeg\.exe/
    )

    const probe = readFileSync(new URL('../probe-live-audio-controls.mjs', import.meta.url), 'utf8')
    assert.match(probe, /const productionStatsPeriodSeconds = 2/)
    assert.match(probe, /const productionReplyTimeoutMs = 5000/)
    assert.match(probe, /'-nostats',\s*'-stats_period',\s*String\(productionStatsPeriodSeconds\)/)
    assert.match(probe, /'-progress',\s*'pipe:1'/)
    assert.match(probe, /protocol\.push\('stdout', chunk\)/)
    assert.match(probe, /protocol\.push\('stderr', chunk\)/)
    assert.match(probe, /latencyMs < productionReplyTimeoutMs/)
    assert.match(
      probe,
      /latencyMs >= productionStatsPeriodSeconds \* 1000 - acknowledgementCadenceJitterMs/
    )
  })

  it('waits for the finalized MP4 before analyzing the device interaction recording', () => {
    const source = readFileSync(
      new URL('../smoke-preview-interaction-stress-app.mjs', import.meta.url),
      'utf8'
    )

    assert.match(
      source,
      /import \{ resolveFinalRecordingPath \} from '.\/lib\/final-recording-path\.mjs'/
    )
    assert.match(source, /await resolveFinalRecordingPath\(\{/)
  })

  it('resolves finalized recordings in both Windows live-audio recording flows', () => {
    const source = readFileSync(
      new URL('../smoke-windows-live-audio-controls-app.mjs', import.meta.url),
      'utf8'
    )
    const scenarioFlow = source.slice(
      source.indexOf('async function runScenario'),
      source.indexOf('async function applyAndHold')
    )
    const stopRaceFlow = source.slice(
      source.indexOf('async function runStopRace'),
      source.indexOf('function sessionParams')
    )

    assert.match(
      source,
      /import \{ resolveFinalRecordingPath \} from '.\/lib\/final-recording-path\.mjs'/
    )
    for (const flow of [scenarioFlow, stopRaceFlow]) {
      assert.match(flow, /await resolveFinalRecordingPath\(\{[\s\S]*?started,[\s\S]*?stopped,/)
      assert.match(
        flow,
        /recordingStatusEvents,[\s\S]*?healthEvents,[\s\S]*?stopRequestedAt,[\s\S]*?timeoutMs/
      )
    }
    assert.match(source, /recordingStatusEvents\.push\(\{ \.\.\.message\.payload, receivedAt \}\)/)
    assert.match(source, /healthEvents\.push\(\{ \.\.\.message\.payload, receivedAt \}\)/)
  })

  it('keeps deterministic FIFO pressure and microphone-loss artifact coverage maintained', () => {
    const matrixSource = readFileSync(
      new URL('../smoke-recording-matrix-app.mjs', import.meta.url),
      'utf8'
    )
    assert.match(matrixSource, /VIDEORC_TEST_VT_FIFO_PAUSE_AFTER_FRAMES/)
    assert.match(matrixSource, /VIDEORC_TEST_VT_FIFO_PAUSE_MS/)
    const fifoPauseMs = Number(
      matrixSource.match(/VIDEORC_TEST_VT_FIFO_PAUSE_MS:\s*'(\d+)'/)?.[1] ?? 0
    )
    assert.ok(
      fifoPauseMs >= 600,
      `FIFO pressure smoke must exceed the reported 528ms queue age (found ${fifoPauseMs}ms)`
    )
    assert.match(matrixSource, /evaluateTransientFifoPressure/)
    assert.match(matrixSource, /requireTransientFifoPressure: true/)
    assert.match(matrixSource, /encoderBridgeOutputQueueHighWaterFrames/)
    assert.match(matrixSource, /encoderBridgeOutputQueueOldestFrameAgeHighWaterMs/)
    assert.match(matrixSource, /encoderBridgeOutputPressureRecoveryEvents/)
    assert.match(matrixSource, /encoderBridgeEncodedAccessUnitDroppedFrames/)
    assert.match(matrixSource, /sessions\.healthEvents\.list/)
    assert.match(matrixSource, /transient-fifo-ffmpeg-exit-zero/)

    const captionsSource = readFileSync(
      new URL('../smoke-captions-live-app.mjs', import.meta.url),
      'utf8'
    )
    assert.match(captionsSource, /audio\.test\.disconnect/)
    assert.match(captionsSource, /microphone-input-lost/)
    assert.match(captionsSource, /evaluateMicrophoneLossContinuity/)
    assert.match(captionsSource, /postLossAudio/)
    // The smoke records and streams: its notice is the livestream's (plan 174 B-6, S2.2).
    assert.match(captionsSource, /Microphone stopped: livestream continues with silence/)
    assert.match(captionsSource, /data-testid=\"session-runtime-notice\"/)
    assert.match(captionsSource, /notice\?\.getAttribute\('role'\) === 'alert'/)
  })
})
