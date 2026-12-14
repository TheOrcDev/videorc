// Asserts the macOS packaging inputs exist before electron-builder runs,
// because missing extraResources inputs should fail loudly before packaging.
// It also runs the bundled ffmpeg and fails closed when a required
// protocol/encoder is absent: 0.9.23 shipped an ffmpeg without TLS (rtmps
// stalled silently), and the repair path shipped for months pointing at a
// GPL encoder the LGPL bundle never had — file-exists checks catch neither.

import { execFileSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { probeMacosFfmpegCapabilities } from './lib/repair-encoder-capabilities.mjs'
import { readOtool } from './check-macos-minos.mjs'
import { MACOS_MINIMUM_SYSTEM_VERSION, minosFromOtool, minosProblems } from './lib/macos-minos.mjs'
import { probeCaptureClock, verifyCaptureClockManifest } from './ffmpeg-capture-clock.mjs'
import {
  CAMERA_EXTENSION_BUILD_DIR,
  loadCameraExtensionIdentifiers
} from './lib/camera-extension-identifiers.mjs'
import { cameraProfileDecision, cameraSkippedLogLine } from './lib/camera-extension-packaging.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')

const inputs = [
  {
    path: join(repoRoot, 'target', 'release', 'videorc-backend'),
    remedy: 'pnpm package:backend:macos'
  },
  {
    path: join(repoRoot, 'target', 'release', 'native_preview_host_helper'),
    remedy: 'pnpm package:backend:macos'
  },
  {
    // Plan 209 S4: the stdio bridge agent apps run.
    path: join(repoRoot, 'target', 'release', 'videorc-mcp'),
    remedy: 'pnpm package:backend:macos'
  },
  {
    path: join(repoRoot, 'target', 'release', 'videorc_native_preview.node'),
    remedy: 'pnpm build:native-preview-addon:release'
  },
  {
    path: join(repoRoot, 'vendor', 'ffmpeg', 'current', 'bin', 'ffmpeg'),
    remedy: 'pnpm ffmpeg:build:macos'
  },
  {
    path: join(repoRoot, 'vendor', 'ffmpeg', 'current', 'bin', 'ffprobe'),
    remedy: 'FFMPEG_REBUILD=1 pnpm ffmpeg:build:macos'
  },
  {
    // Plan 255: the SRT Camera's library.
    path: join(repoRoot, 'vendor', 'libsrt', 'current', 'lib', 'libsrt.dylib'),
    remedy: 'pnpm libsrt:build:macos'
  }
]

// Plan 214 B2: with the app provisioning profile configured the packaging hook
// embeds the Videorc Camera extension, so it must have been built. Without it
// the build skips the camera and says so once, here and in the hook.
const cameraDecision = cameraProfileDecision(process.env)
if (cameraDecision.mode === 'error') {
  console.error(`preflight-macos-package: ${cameraDecision.reason}`)
  process.exit(1)
}
if (cameraDecision.mode === 'embed') {
  const identifiers = loadCameraExtensionIdentifiers(repoRoot)
  inputs.push({
    path: join(
      repoRoot,
      CAMERA_EXTENSION_BUILD_DIR,
      `${identifiers.extensionBundleId}.systemextension`
    ),
    remedy: 'pnpm build:camera-extension'
  })
} else {
  console.log(`preflight-macos-package: ${cameraSkippedLogLine(cameraDecision.reason)}`)
}

const missing = inputs.filter((input) => !existsSync(input.path))
for (const input of missing) {
  console.error(`preflight-macos-package: MISSING ${input.path} - produce it with: ${input.remedy}`)
}
if (missing.length > 0) {
  process.exit(1)
}

const nativePreviewAddon = join(repoRoot, 'target', 'release', 'videorc_native_preview.node')
try {
  execFileSync('lipo', [nativePreviewAddon, '-verify_arch', 'arm64', 'x86_64'], {
    stdio: 'pipe'
  })
} catch (error) {
  console.error(
    `preflight-macos-package: native preview addon is not universal arm64+x86_64: ${
      error instanceof Error ? error.message : String(error)
    }\nRebuild with: pnpm build:native-preview-addon:release`
  )
  process.exit(1)
}

// Plan 255: the backend loads libsrt at run time, so a libsrt staged for
// another architecture (a Rosetta shell, say) would only fail on first use.
const archs = (path) => execFileSync('lipo', ['-archs', path], { encoding: 'utf8' }).trim()
const backendArchs = archs(join(repoRoot, 'target', 'release', 'videorc-backend'))
const libsrtArchs = archs(join(repoRoot, 'vendor', 'libsrt', 'current', 'lib', 'libsrt.dylib'))
if (libsrtArchs !== backendArchs) {
  console.error(
    `preflight-macos-package: libsrt is ${libsrtArchs}, the backend is ${backendArchs}\nRebuild with: LIBSRT_REBUILD=1 pnpm libsrt:build:macos`
  )
  process.exit(1)
}

// dyld refuses a binary whose minos is newer than the running macOS, so an
// ffmpeg or libsrt built for the build host's macOS (0.38.4 shipped minos 26.0)
// fails on every older system the app still installs on.
const minosProblemsFound = minosProblems(
  [
    join(repoRoot, 'vendor', 'ffmpeg', 'current', 'bin', 'ffmpeg'),
    join(repoRoot, 'vendor', 'ffmpeg', 'current', 'bin', 'ffprobe'),
    join(repoRoot, 'vendor', 'libsrt', 'current', 'lib', 'libsrt.dylib')
  ].map((file) => ({
    label: file,
    floor: MACOS_MINIMUM_SYSTEM_VERSION,
    slices: minosFromOtool(readOtool(file))
  }))
)
if (minosProblemsFound.length > 0) {
  for (const problem of minosProblemsFound) console.error(`preflight-macos-package: ${problem}`)
  console.error(
    'Rebuild with: FFMPEG_REBUILD=1 pnpm ffmpeg:build:macos && LIBSRT_REBUILD=1 pnpm libsrt:build:macos'
  )
  process.exit(1)
}

const ffmpegBin = join(repoRoot, 'vendor', 'ffmpeg', 'current', 'bin', 'ffmpeg')
let capabilities
try {
  capabilities = probeMacosFfmpegCapabilities(ffmpegBin, { execFileSync })
  verifyCaptureClockManifest(
    join(repoRoot, 'vendor', 'ffmpeg', 'current'),
    join(repoRoot, 'scripts', 'patches', 'avfoundation-capture-clock.patch')
  )
  probeCaptureClock(ffmpegBin)
} catch (error) {
  console.error(
    `preflight-macos-package: could not run ${ffmpegBin} to probe capabilities: ${
      error instanceof Error ? error.message : String(error)
    }`
  )
  process.exit(1)
}
if (!capabilities.ok) {
  console.error(
    `preflight-macos-package: bundled ffmpeg is missing required capabilities: ${capabilities.missing.join(', ')}.\n` +
      'Refusing to package — an ffmpeg without rtmps/tls stalls livestreams silently, and one ' +
      'without h264_videotoolbox cannot run transcode repairs, and one without afftdn/aac/' +
      'pcm_s16le cannot run Noise Cleanup for every supported container. Rebuild with: pnpm ffmpeg:build:macos'
  )
  process.exit(1)
}
console.log(
  'preflight-macos-package: bundled ffmpeg capability probe passed (rtmp/rtmps/tls, h264_videotoolbox, aac, pcm_s16le, afftdn).'
)

try {
  execFileSync(
    process.execPath,
    [join(repoRoot, 'scripts', 'smoke-noise-cleanup.mjs'), '--require-bundled'],
    {
      env: {
        ...process.env,
        VIDEORC_SMOKE_FFMPEG_PATH: ffmpegBin,
        VIDEORC_SMOKE_FFPROBE_PATH: join(repoRoot, 'vendor', 'ffmpeg', 'current', 'bin', 'ffprobe')
      },
      stdio: 'inherit'
    }
  )
} catch (error) {
  console.error(
    `preflight-macos-package: bundled ffmpeg failed the MP4/MKV Noise Cleanup artifact proof: ${
      error instanceof Error ? error.message : String(error)
    }`
  )
  process.exit(1)
}

console.log('preflight-macos-package: all macOS packaging inputs present.')
