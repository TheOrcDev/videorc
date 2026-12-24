// Provision the pinned Linux x64 trimmed LGPL FFmpeg bundle
// (`vendor/ffmpeg/linux-x64`) built from source via
// `scripts/build-ffmpeg-linux.sh` (`vendor/ffmpeg/trimmed-pin.json` +
// `scripts/lib/ffmpeg-trimmed-flags.mjs`). Reuses an already-verified bundle
// when the recipe SHA-256 matches; pass `--force` to rebuild.

import { spawnSync } from 'node:child_process'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

if (process.platform !== 'linux' || process.arch !== 'x64') {
  console.error(
    `fetch-ffmpeg-linux: requires Linux x64, got ${process.platform}/${process.arch}`
  )
  process.exit(1)
}

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const script = join(repoRoot, 'scripts', 'build-ffmpeg-linux.sh')
const args = process.argv.slice(2).includes('--force') ? [script, '--force'] : [script]
const result = spawnSync('bash', args, { cwd: repoRoot, stdio: 'inherit' })
if (result.error) {
  console.error(`fetch-ffmpeg-linux: ${result.error.message}`)
  process.exit(1)
}
process.exit(result.status ?? 1)
