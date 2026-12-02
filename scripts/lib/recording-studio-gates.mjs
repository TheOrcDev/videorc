import { posix, resolve, win32 } from 'node:path'

/** The FFmpeg the app ships on this platform: the staged macOS build, or the
 * pinned Windows or Linux archive. The camera look parity test must run
 * against it and never against PATH's ffmpeg: a Homebrew GPL build has
 * `eq`, so the test passed while the 0.18.0 bundle could not start a
 * recording with a non-neutral look (`No such filter: 'eq'`). */
export function bundledFfmpegPath({
  repoRoot = resolve(import.meta.dirname, '..', '..'),
  platform = process.platform
} = {}) {
  const bundle =
    platform === 'win32'
      ? ['windows-x64', 'bin', 'ffmpeg.exe']
      : platform === 'linux'
        ? ['linux-x64', 'bin', 'ffmpeg']
        : ['current', 'bin', 'ffmpeg']
  // Join with the target platform's separator, not the host's, so a path
  // computed for another platform (the unit tests do) reads as that one.
  const join = platform === 'win32' ? win32.join : posix.join
  return join(repoRoot, 'vendor', 'ffmpeg', ...bundle)
}

export function buildRecordingStudioGateSteps({
  includeAppSmoke = true,
  includeDeviceSmoke = false,
  bundledFfmpeg = bundledFfmpegPath()
} = {}) {
  const steps = [
    {
      label: 'desktop recording studio unit tests',
      command: 'pnpm',
      args: [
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
      ]
    },
    {
      label: 'script artifact analyzer and A/V sync tests',
      command: 'pnpm',
      args: ['test:scripts']
    },
    {
      label: 'FFmpeg live microphone control probe',
      command: 'pnpm',
      args: ['probe:live-audio-controls']
    },
    {
      label: 'backend live layout tests',
      command: 'cargo',
      args: ['test', '-p', 'videorc-backend', 'live_layout::tests::']
    },
    {
      label: 'backend scene layout tests',
      command: 'cargo',
      args: ['test', '-p', 'videorc-backend', 'scene::tests::']
    },
    {
      label: 'backend recording pipeline tests',
      command: 'cargo',
      args: ['test', '-p', 'videorc-backend', 'recording::tests::']
    },
    {
      // Plan 213 I: the legacy FFmpeg camera look grades on the shipped LGPL
      // bundle within 8/255 of the float law. The test is #[ignore]d because
      // it spawns FFmpeg, so it runs here, pinned to the bundled binary; a
      // missing bundle fails the step instead of falling back to PATH.
      label: 'backend camera look parity against the bundled FFmpeg',
      command: 'cargo',
      args: [
        'test',
        '-p',
        'videorc-backend',
        'recording::tests::camera_look_ffmpeg_lut_agrees_with_float_law',
        '--',
        '--ignored',
        '--exact'
      ],
      env: {
        VIDEORC_BUNDLED_FFMPEG_PATH: bundledFfmpeg
      }
    },
    {
      label: 'backend audio pipeline tests',
      command: 'cargo',
      args: ['test', '-p', 'videorc-backend', 'audio::tests::']
    },
    {
      label: 'backend noise cleanup tests',
      command: 'cargo',
      args: ['test', '-p', 'videorc-backend', 'noise_cleanup::tests::']
    },
    {
      label: 'scene switch recording and stream pixel artifacts',
      command: 'pnpm',
      args: ['smoke:scene-switch-pixels']
    },
    {
      label: 'app scenes, follow the app in front and Hide screen smoke (plan 210)',
      command: 'pnpm',
      args: ['smoke:smart-scenes']
    },
    {
      label: 'separate source recordings fixture take',
      command: 'pnpm',
      args: ['smoke:separate-source-fixture']
    },
    {
      label: 'soundboard fixture press',
      command: 'pnpm',
      args: ['smoke:soundboard-fixture']
    },
    {
      label: 'separate source production session runtime',
      command: 'pnpm',
      args: ['smoke:separate-source-runtime']
    }
  ]

  if (includeAppSmoke) {
    steps.push(
      {
        label: 'freeform editor pointer continuity smoke',
        command: 'pnpm',
        args: ['smoke:freeform-editor']
      },
      {
        label: 'live captions transport contract smoke',
        command: 'pnpm',
        args: ['smoke:captions-contract']
      },
      {
        label: 'live captions mute/gain and record+stream artifact smoke',
        command: 'pnpm',
        args: ['smoke:captions-live']
      },
      {
        label: 'noise cleanup final-artifact smoke',
        command: 'pnpm',
        args: ['smoke:noise-cleanup']
      },
      {
        label: 'dev app all-layout recording artifact smoke',
        command: 'pnpm',
        args: ['smoke:dev']
      },
      {
        // Exercise the real Electron before-quit -> authenticated backend
        // shutdown path while terminal MP4 publication remains blocked beyond
        // the historical 30s process-kill boundary.
        label: 'app quit during recording finalization smoke',
        command: 'pnpm',
        args: ['smoke:app-quit-recording']
      },
      {
        // Instant-record contract: renderer-path Record/Stop cycles must stay
        // inside the calibrated OBS-parity budgets (record-latency-gate.mjs),
        // and every artifact must pass the analyzer + startup-resolution gates.
        label: 'record start/stop latency gate',
        command: 'pnpm',
        args: ['smoke:record-latency:gate']
      },
      {
        // Plan 076: FFmpeg pauses its audio input while video is late; the
        // session audio bus must keep a healthy microphone through it (the
        // owner's 0.9.120 live stream lost it for good).
        label: 'output-stall microphone survival smoke',
        command: 'pnpm',
        args: ['smoke:output-stall']
      },
      {
        label: 'imported screen image recording smoke',
        command: 'pnpm',
        args: ['smoke:screens']
      },
      {
        // Plan 186: banners drawn, moved, routed per leg and blended in the
        // recording and both stream orientations, above a takeover.
        label: 'banners recording and stream smoke',
        command: 'pnpm',
        args: ['smoke:banners']
      },
      {
        // Plan 232: an HTML overlay (a banner whose picture is a web page)
        // alive, blended and see-through in the recording, the stream and
        // both at once, with the network closed to its page. It SKIPs off
        // macOS, naming plan 232 D9.
        label: 'HTML overlay recording and stream smoke',
        command: 'pnpm',
        args: ['smoke:html-overlay']
      },
      {
        // Plan 190: a live background moves in the recording, never freezes,
        // never draws over the stage, uploads nothing per frame, and releases
        // everything when it comes off.
        label: 'live background recording smoke',
        command: 'pnpm',
        args: ['smoke:live-background']
      },
      {
        // The reality gate: real capture config (no synthetic preview scene),
        // isolated backend state, and the first-frame contract at launch. This
        // is the scenario every other preview smoke bypasses via
        // VIDEORC_SMOKE_PREVIEW_MOTION (2026-07-01 incident).
        label: 'real-user launch first-frame contract smoke',
        command: 'pnpm',
        args: ['smoke:preview-real-launch']
      },
      {
        label: 'layout/source preview liveness smoke',
        command: 'pnpm',
        args: ['smoke:layout-source-loop']
      },
      {
        label: 'active-session live layout switch recording smoke',
        command: 'pnpm',
        args: ['smoke:live-layout-switch-recording']
      },
      {
        // #2577: while recording, a switch back to a window scene never
        // completed (the scene going on had been saved with the old
        // window). Every switch between two fixture-window scenes must
        // complete, the take started the app's way (the Studio's Record on
        // GPUI). No latency budget: only switches that never land fail.
        label: 'scene switch back to a window scene while recording probe',
        command: 'pnpm',
        args: ['probe:scene-window-switch:switch-back']
      },
      {
        label: 'comment highlight stream artifact smoke',
        command: 'pnpm',
        args: ['smoke:comment-highlight-stream']
      },
      {
        // Plan 168 S-C5: the animated Buddy pet on a real recording (follow
        // reaction, gaze at the card, talk frames, Motion on and off, sleep).
        label: 'living Buddy pet recording artifact smoke',
        command: 'pnpm',
        args: ['smoke:buddy-pet']
      },
      {
        label: 'detached Comments command relay probe',
        command: 'pnpm',
        args: ['probe:comments-window']
      },
      {
        label: 'backend-owned preview scene commit smoke',
        command: 'pnpm',
        args: ['smoke:preview-scene-commit']
      },
      {
        label: 'preview main pump diagnostics smoke',
        command: 'pnpm',
        args: ['smoke:preview-pump-diagnostics']
      },
      {
        label: 'preview click/focus continuity smoke',
        command: 'pnpm',
        args: ['smoke:preview-click-focus']
      },
      {
        // Combined perceptual contract: native CAMetalLayer continuity while
        // floating/docked windows move, focus/click changes, and rapid layout
        // intent replaces the previous scene without an artificial settle.
        label: 'preview interaction stress smoke',
        command: 'pnpm',
        args: ['smoke:preview-interaction-stress']
      },
      {
        label: 'detached preview lifecycle probe',
        command: 'pnpm',
        args: ['probe:preview-lifecycle']
      },
      {
        // Placement authority: floating open/move/resize/close/reopen plus the
        // docked ("stick") scenario — slot glue, main-window follow, stale-epoch
        // rejection, overlay/scroll occlusion, undock restore.
        label: 'preview window placement + docked stick probe',
        command: 'pnpm',
        args: ['probe:preview-window']
      },
      {
        label: 'detached native preview surface reattach smoke',
        command: 'pnpm',
        args: ['smoke:preview-surface'],
        env: {
          VIDEORC_PREVIEW_SURFACE_MIN_FPS: '30',
          VIDEORC_PREVIEW_SURFACE_MAX_INTERVAL_P95_MS: '120',
          VIDEORC_PREVIEW_SURFACE_MAX_INPUT_TO_PRESENT_P95_MS: '100'
        }
      },
      {
        // With frame polling on, as in a production build: Buddy, Clips and
        // banners change while the native Preview must keep presenting.
        label: 'native preview presentation across overlay changes smoke',
        command: 'pnpm',
        args: ['smoke:preview-overlay-presentation']
      },
      {
        // Plan 212: a performance check never shows in the Preview. Reads the
        // frame main is handed (the lease-free dev oracle) while a real check
        // runs with Clips on, off, and with Record pressed during rung 2.
        label: 'performance check invisible in the Preview smoke',
        command: 'pnpm',
        args: ['smoke:preview-check-invisible']
      },
      {
        label: 'real ScreenCaptureKit screen recording smoke',
        command: 'pnpm',
        args: ['smoke:screen-recording-real'],
        env: {
          VIDEORC_BASELINE_SOURCE_READINESS_MS: '60000'
        }
      },
      {
        label: 'Notes window recording invisibility smoke',
        command: 'pnpm',
        args: ['smoke:notes-window-invisible'],
        env: {
          VIDEORC_BASELINE_SOURCE_READINESS_MS: '60000'
        }
      },
      {
        // Plan 069: System audio through the real ScreenCaptureKit capture:
        // the tone in the file and the stream, a live Off/On at the bus
        // cutover, Off captures nothing, Videorc's own sound excluded. Like
        // the real SCK screen smoke it needs the dev app's Screen Recording
        // grant and fails without it.
        label: 'system audio capture smoke',
        command: 'pnpm',
        args: ['smoke:system-audio']
      }
    )
  }

  if (includeDeviceSmoke) {
    steps.push(
      {
        label: 'real-device preview interaction and recording artifact smoke',
        command: 'pnpm',
        args: ['smoke:preview-interaction-stress:devices']
      },
      {
        label: 'real ScreenCaptureKit live layout switch recording smoke',
        command: 'pnpm',
        args: ['smoke:live-layout-switch-recording:devices']
      },
      {
        label: 'native preview source-complete layout stress recording smoke',
        command: 'pnpm',
        args: ['smoke:recording-native-preview'],
        env: {
          VIDEORC_NATIVE_PREVIEW_SOURCE_COMPLETE_SCENE: '1',
          VIDEORC_NATIVE_PREVIEW_LAYOUT_STRESS_UPDATES: '4'
        }
      }
    )
  }

  return steps
}

/** Unit-test steps: the desktop vitest run and `pnpm test:scripts`. */
export function isRecordingStudioUnitTestStep(step) {
  return (
    step.command === 'pnpm' && (step.args.includes('test') || step.args.includes('test:scripts'))
  )
}

/**
 * What an app smoke runs against: the app (`VIDEORC_APP=gpui`), a prebuilt
 * GPUI binary from its own target dir, the backend profile, the MCP bridge
 * and a prebuilt backend test binary. The launcher reads them from the
 * ambient environment, so the unit tests must not see them.
 */
export const RECORDING_STUDIO_APP_TARGET_ENV = [
  'VIDEORC_APP',
  'VIDEORC_GPUI_APP_BINARY',
  'VIDEORC_DEV_BACKEND_PROFILE',
  'VIDEORC_SMOKE_AGENT_BRIDGE',
  'VIDEORC_BACKEND_TEST_EXECUTABLE'
]

/**
 * The environment one gate step runs with. `VIDEORC_APP=gpui pnpm
 * smoke:recording-studio` runs the gate on the GPUI app (with
 * VIDEORC_GPUI_APP_BINARY for a build in its own target dir), but the unit
 * tests read those variables as ambient input: the launcher tests then expect
 * the GPUI build at that path, and 21 of them fail. Unit-test steps run
 * without the app-target variables, as they do in CI; app smokes keep them.
 */
export function recordingStudioStepEnv(step, baseEnv, extra = {}) {
  const env = { ...baseEnv, ...step.env, ...extra }
  if (isRecordingStudioUnitTestStep(step)) {
    for (const name of RECORDING_STUDIO_APP_TARGET_ENV) delete env[name]
  }
  return env
}

export function formatRecordingStudioGatePlan({ steps }) {
  const lines = ['recording-studio-gates: plan']
  for (const [index, step] of steps.entries()) {
    lines.push(`${index + 1}. ${step.label}: ${formatCommand(step)}`)
  }
  return lines.join('\n')
}

function formatCommand(step) {
  const env = step.env
    ? `${Object.keys(step.env)
        .map((name) => `${name}=${step.env[name]}`)
        .join(' ')} `
    : ''
  return `${env}${step.command} ${step.args.join(' ')}`
}
