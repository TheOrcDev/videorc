// The GPUI app's launch rules on Windows (plan 260 WC-4.1): which files the
// smokes start, which files must sit beside them, and the gate plan that runs
// the app-driven smokes against it (`VIDEORC_APP=gpui`). Pure and platform-aware
// (`path.win32` for Windows paths), so the rules are tested on any host.
//
// What a run needs, and where each part lives:
//   binary        target/<profile>/Videorc.exe (`gpuiAppBinaryPath`), or
//                 VIDEORC_GPUI_APP_BINARY for a prebuilt one.
//   siblings      videorc-backend.exe (the app starts it: "sibling
//                 videorc-backend", apps/videorc/src/app/args.rs) and
//                 videorc-mcp.exe (the agent bridge) in the same folder.
//   user data     VIDEORC_USER_DATA_DIR / VIDEORC_APP_DATA_DIR, set by
//                 `smokeAppEnv`: an isolated profile, never %APPDATA%\Videorc.
//   app-run lock  `requireAppRunLock` (the lock in the user's home folder).
//   stop          `stopProcess` kills the recorded pid's tree with
//                 `taskkill /PID <pid> /T /F`: no POSIX tools, no pattern kills.
import { posix, win32 } from 'node:path'

import { gpuiBinaryNames, gpuiLaunchProblems, gpuiSiblingPaths } from './app-launcher.mjs'

// The pure launch helpers live in app-launcher.mjs (the launcher uses them before
// it spawns); they are re-exported here with the Windows gate plan.
export { gpuiBinaryNames, gpuiLaunchProblems, gpuiSiblingPaths }

/** The FFmpeg tools the smokes read, in a bundled-FFmpeg folder (`vendor/ffmpeg/windows-x64`). */
export function gpuiFfmpegPaths({ ffmpegDir, platform = process.platform }) {
  const api = platform === 'win32' ? win32 : posix
  const ext = platform === 'win32' ? '.exe' : ''
  return {
    ffmpeg: api.join(ffmpegDir, 'bin', `ffmpeg${ext}`),
    ffprobe: api.join(ffmpegDir, 'bin', `ffprobe${ext}`)
  }
}

/** Why a gate step cannot run against the GPUI app, matched by label; null when it can. */
const ELECTRON_ONLY = [
  [/^desktop unit tests$/, 'tests Electron’s renderer and main process (apps/desktop)'],
  [
    /^verify packaged capture worker and source manifests$/,
    'reads Electron’s packaged resources folder (the GPUI package has its own check)'
  ],
  [
    /^packaged recording and bundled-background smoke$/,
    'drives the packaged Electron app (smoke:packaged:bundled has no GPUI form)'
  ],
  [
    // `inspect-packaged-bundled-background` (#2818) answers only in a packaged
    // app, as Electron main does; the rehearsal runs `target/<profile>`, which
    // is never packaged (`smoke::shell::packaged`).
    /^native Windows ScreenOnly D3D11 background-scene smoke$/,
    'needs a packaged GPUI app (inspect-packaged-bundled-background answers only there); the rehearsal runs the cargo build'
  ],
  [
    /^protected physical Windows RTMP matrix \((?:forced D3D11\/MF|automatic default)\)$/,
    'requires an installed, signed Electron NSIS candidate for --gate (VIDEORC_WINDOWS_ACCEPTANCE_EXECUTABLE)'
  ],
  [
    /^strict Windows support-bundle verification$/,
    'verifies the support bundle the Electron smokes write'
  ]
]

export function gpuiGateSkipReason(label) {
  return ELECTRON_ONLY.find(([pattern]) => pattern.test(label))?.[1] ?? null
}

const APP_DRIVEN = (step) =>
  Boolean(step.env?.VIDEORC_PERF_APP_EXECUTABLE) || /process lifecycle/i.test(step.label)

/**
 * The Windows local gates for the GPUI app: the same steps as Electron's
 * (`buildWindowsLocalGateSteps`), with the Electron-only ones skipped by name, a
 * build and a launch check first, and every app-driven smoke pointed at the GPUI
 * binary (`VIDEORC_APP=gpui`, `VIDEORC_PERF_APP_EXECUTABLE`, the bundled FFmpeg).
 * The result is never an acceptance record: it carries `app: 'gpui'` and the
 * runner refuses to mix it with the installed-candidate variables.
 *
 * @param {{steps: object[], binary: string, profile?: 'debug'|'release', ffmpegDir: string, platform?: string}} options
 *   `steps` are the Electron gate steps built with `useExistingCandidate: true`.
 */
export function gpuiWindowsGateSteps({
  steps,
  binary,
  profile = 'debug',
  ffmpegDir,
  platform = 'win32'
}) {
  const { ffmpeg, ffprobe } = gpuiFfmpegPaths({ ffmpegDir, platform })
  const build = {
    label: 'build the GPUI app and its backend',
    stopOnFail: true,
    command: 'cargo',
    args: [
      'build',
      ...(profile === 'release' ? ['--release'] : []),
      '-p',
      'videorc-backend',
      '-p',
      'videorc-app'
    ]
  }
  const launchCheck = {
    label: 'check the GPUI app and the files beside it',
    stopOnFail: true,
    command: 'node',
    // The binary goes in the environment, never on the command line: the runner
    // starts steps through cmd.exe on Windows, which splits a path with spaces and
    // runs & | ^ % in it. The environment also marks this an app step, so a failed
    // build makes it moot (gpuiStepDecision) instead of running against a stale
    // binary.
    args: ['scripts/check-gpui-launch.mjs'],
    env: { VIDEORC_APP: 'gpui', VIDEORC_GPUI_APP_BINARY: binary }
  }
  const converted = steps.map((step) => {
    const reason = gpuiGateSkipReason(step.label)
    if (reason) return { ...step, skip: reason }
    if (!APP_DRIVEN(step)) return step
    const env = { ...step.env, VIDEORC_APP: 'gpui', VIDEORC_GPUI_APP_BINARY: binary }
    if (env.VIDEORC_PERF_APP_EXECUTABLE) env.VIDEORC_PERF_APP_EXECUTABLE = binary
    if (env.VIDEORC_SMOKE_FFMPEG_PATH) env.VIDEORC_SMOKE_FFMPEG_PATH = ffmpeg
    if (env.VIDEORC_SMOKE_FFPROBE_PATH) env.VIDEORC_SMOKE_FFPROBE_PATH = ffprobe
    if (profile === 'release') env.VIDEORC_DEV_BACKEND_PROFILE = 'release'
    return { ...step, env }
  })
  // The backend-only steps (Rust tests, clippy) come first, as they do for
  // Electron; the build and the launch check sit before the first app-driven step.
  const firstApp = converted.findIndex((step) => !step.skip && APP_DRIVEN(step))
  const at = firstApp === -1 ? converted.length : firstApp
  return [...converted.slice(0, at), build, launchCheck, ...converted.slice(at)]
}

/**
 * What the runner does with a step: run it, or skip it and say why. A step the
 * GPUI app cannot take is skipped by name (`step.skip`); every app-driven step
 * after a failed build or launch check is skipped as moot.
 */
export function gpuiStepDecision(step, stoppedAt = null) {
  if (stoppedAt && step.env?.VIDEORC_APP === 'gpui') {
    return { action: 'skip', reason: `not run: ${stoppedAt.label} failed` }
  }
  if (step.skip) return { action: 'skip', reason: step.skip }
  return { action: 'run' }
}

/**
 * The per-smoke report and the run's verdict, from the manifest's steps. Failed
 * only when a step failed: skipped steps are named, never counted as passes.
 */
export function gpuiRunVerdict(steps) {
  const count = (status) => steps.filter((step) => step.status === status).length
  const lines = steps.map((step) => {
    const note = step.skipReason
      ? ` (${step.skipReason})`
      : step.error
        ? ` (${step.error.message})`
        : ''
    return `${step.status.padEnd(8)} ${step.label}${note}`
  })
  const failed = count('failed')
  const blocked = count('blocked')
  return {
    status: failed > 0 ? 'failed' : blocked > 0 ? 'blocked' : 'passed',
    passed: count('passed'),
    failed,
    blocked,
    skipped: count('skipped'),
    lines
  }
}

/**
 * Why a started app's `ui-tree` answer does not show its main window, or null
 * when it does (a `window` root with a size). W198b: the files-only check
 * passed while the debug app could not create its DirectX renderer and never
 * opened a window; `check-gpui-launch --launch` starts it and asks.
 */
export function mainWindowProblem(tree) {
  if (!tree || typeof tree !== 'object') return 'the app answered ui-tree with no tree'
  if (tree.role !== 'window')
    return `the ui-tree root is a ${tree.role ?? 'nameless'} node, not a window`
  const { width, height } = tree.bounds ?? {}
  if (!(width > 0 && height > 0)) return `the main window has no size (${width}x${height})`
  return null
}
