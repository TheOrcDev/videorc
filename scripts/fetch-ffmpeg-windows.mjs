// Provision the pinned Windows x64 trimmed LGPL FFmpeg bundle
// (`vendor/ffmpeg/windows-x64`) built from source under MSYS2 UCRT64 via
// `scripts/build-ffmpeg-windows.mjs` (`vendor/ffmpeg/trimmed-pin.json` +
// `scripts/lib/ffmpeg-trimmed-flags.mjs`). Reuses an already-verified bundle
// when the recipe SHA-256 matches; pass `--force` to rebuild.

import { spawnSync } from 'node:child_process'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

if (process.platform !== 'win32') {
  console.error(
    `fetch-ffmpeg-windows: requires Windows x64 with MSYS2 UCRT64, got ${process.platform}/${process.arch}`
  )
  process.exit(1)
}

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const script = join(repoRoot, 'scripts', 'build-ffmpeg-windows.mjs')
const args = process.argv.slice(2).includes('--force') ? [script, '--force'] : [script]
const result = spawnSync(process.execPath, args, { cwd: repoRoot, stdio: 'inherit' })
if (result.error) {
  console.error(`fetch-ffmpeg-windows: ${result.error.message}`)
  process.exit(1)
}
process.exit(result.status ?? 1)
