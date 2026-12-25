import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { delimiter, join } from 'node:path'
import test from 'node:test'

const SYSTEM = '/usr/lib/libSystem.B.dylib'
const checks = [
  { script: 'build-ffmpeg-macos.sh', from: 'for tool in ffmpeg ffprobe; do\n', to: '\ndone\n' },
  { script: 'build-libsrt-macos.sh', from: '# Fail closed: the packaged app', to: '\nfi\n' }
]

for (const { script, from, to } of checks) {
  test(
    `${script} stops on a Homebrew link and on an otool that fails`,
    { skip: process.platform === 'win32' && 'the check is a bash script for macOS' },
    async () => {
      const source = await readFile(new URL(`../${script}`, import.meta.url), 'utf8')
      const start = source.indexOf(from)
      const end = source.indexOf(to, start)
      assert.ok(start > 0 && end > start, `the link check of ${script} moved`)
      const options = source.match(/^set -.*$/m)[0]
      const check = `${options}\n${source.slice(start, end + to.length)}echo STAGED\n`

      const directory = await mkdtemp(join(tmpdir(), 'videorc-link-check-'))
      try {
        await writeFile(
          join(directory, 'otool'),
          '#!/usr/bin/env bash\nprintf \'%s:\\n\\t%s (compatibility version 1.0.0)\\n\' "$2" "$LIBRARY"\nexit "$OTOOL_EXIT"\n',
          { mode: 0o755 }
        )
        for (const [library, otoolExit, staged] of [
          [SYSTEM, 0, true],
          ['/opt/homebrew/lib/libX11.6.dylib', 0, false],
          ['/usr/local/lib/libxcb.1.dylib', 0, false],
          [SYSTEM, 1, false]
        ]) {
          const { status, stdout } = spawnSync('bash', ['-c', check], {
            encoding: 'utf8',
            env: {
              ...process.env,
              DYLIB: '/build/libsrt.dylib',
              INSTALL_DIR: '/build',
              LIBRARY: library,
              OTOOL_EXIT: String(otoolExit),
              PATH: `${directory}${delimiter}${process.env.PATH}`
            }
          })
          const label = `${library}, otool exits ${otoolExit}`
          assert.equal(status, staged ? 0 : 1, label)
          assert.equal(stdout, staged ? 'STAGED\n' : '', label)
        }
      } finally {
        await rm(directory, { recursive: true, force: true })
      }
    }
  )
}
