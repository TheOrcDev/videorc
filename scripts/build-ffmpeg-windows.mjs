import { existsSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

if (process.platform !== 'win32') {
  throw new Error('Build trimmed Windows FFmpeg on Windows with MSYS2 UCRT64.')
}
const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const msys = process.env.VIDEORC_MSYS2_ROOT ?? 'C:\\msys64'
const bash = join(msys, 'usr', 'bin', 'bash.exe')
if (!existsSync(bash)) {
  throw new Error(
    'MSYS2 UCRT64 is required to build trimmed Windows FFmpeg. Set VIDEORC_MSYS2_ROOT to an existing MSYS2 installation with make, pkgconf, patch, GCC, and NASM.'
  )
}
const extraArgs = process.argv.slice(2).includes('--force') ? ' --force' : ''
const result = spawnSync(
  bash,
  ['--login', '-c', `exec /usr/bin/bash "$(cygpath -u "$VIDEORC_FFMPEG_RECIPE")"${extraArgs}`],
  {
    cwd: repo,
    stdio: 'inherit',
    env: {
      ...process.env,
      MSYSTEM: 'UCRT64',
      CHERE_INVOKING: '1',
      VIDEORC_NODE_EXECUTABLE: process.execPath,
      VIDEORC_FFMPEG_RECIPE: join(repo, 'scripts', 'build-ffmpeg-windows.sh')
    }
  }
)
if (result.error) throw result.error
process.exit(result.status ?? 1)
