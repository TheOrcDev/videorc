import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import net from 'node:net'
import { dirname, join, resolve } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const script = resolve(dirname(fileURLToPath(import.meta.url)), '..', 'linux-headless-lab.sh')
const posix = process.platform !== 'win32'

/** Runs the lab's guard with exactly `env` (plus PATH). */
function guard(env) {
  const result = spawnSync('bash', [script, '--guard'], {
    env: { PATH: process.env.PATH, ...env },
    encoding: 'utf8'
  })
  return { code: result.status, out: `${result.stdout}${result.stderr}` }
}

async function listen(path) {
  const server = net.createServer()
  await new Promise((done, fail) => {
    server.once('error', fail)
    server.listen(path, done)
  })
  return server
}

test(
  'the lab guard refuses a missing display, the host DISPLAY and paths outside the lab',
  { skip: posix ? false : 'the lab is Linux-only; its guard runs under bash' },
  async (t) => {
    // Short: a unix socket path is at most ~104 bytes on macOS.
    const lab = mkdtempSync('/tmp/vlab-')
    const runtime = join(lab, 'runtime')
    mkdirSync(runtime)
    const outside = mkdtempSync('/tmp/vhost-')
    t.after(() => {
      rmSync(lab, { recursive: true, force: true })
      rmSync(outside, { recursive: true, force: true })
    })
    const base = {
      LAB_DIR: lab,
      XDG_RUNTIME_DIR: runtime,
      WAYLAND_DISPLAY: 'wayland-1',
      SWAYSOCK: join(runtime, 'sway-ipc.sock')
    }

    // No lab display yet: refused, never a fallback.
    let r = guard(base)
    assert.equal(r.code, 3, r.out)
    assert.match(r.out, /Wayland socket .* is not up/)

    const servers = [
      await listen(join(runtime, 'wayland-1')),
      await listen(join(runtime, 'sway-ipc.sock')),
      await listen(join(outside, 'wayland-0'))
    ]
    t.after(() => servers.forEach((server) => server.close()))

    r = guard(base)
    assert.equal(r.code, 0, r.out)
    assert.match(r.out, /guard ok/)

    // The host's X server, :0 or any other, is never the lab's.
    r = guard({ ...base, DISPLAY: ':0' })
    assert.equal(r.code, 3, r.out)
    assert.match(r.out, /DISPLAY is set/)

    // A runtime dir or a Wayland socket outside the lab (the host's).
    r = guard({ ...base, XDG_RUNTIME_DIR: outside, WAYLAND_DISPLAY: 'wayland-0' })
    assert.equal(r.code, 3, r.out)
    assert.match(r.out, /not inside the lab/)
    r = guard({ ...base, WAYLAND_DISPLAY: join(outside, 'wayland-0') })
    assert.equal(r.code, 3, r.out)
    assert.match(r.out, /not a socket name/)
    r = guard({ ...base, SWAYSOCK: join(outside, 'wayland-0') })
    assert.equal(r.code, 3, r.out)
    assert.match(r.out, /SWAYSOCK .* is not inside the lab/)
    r = guard({ ...base, WAYLAND_DISPLAY: '' })
    assert.equal(r.code, 3, r.out)
  }
)

// The lab hides the host's X sockets, but an abstract one (@/tmp/.X11-unix/X0)
// would be reachable through the shared network namespace: no harness file
// may hand the app a DISPLAY (2026-12-03 incident, #2842).
const HARNESS_FILES = [
  'scripts/linux-headless-lab.sh',
  'scripts/proof-linux-input.mjs',
  'scripts/backend-mitm.mjs',
  'scripts/lib/input-harness.mjs',
  'scripts/lib/input-proof.mjs',
  'scripts/lib/backend-mitm.mjs'
]

test('no harness file sets DISPLAY', () => {
  const root = resolve(dirname(script), '..')
  const fixtures = readdirSync(join(root, 'scripts/fixtures/linux-input'))
    .filter((name) => name.endsWith('.mjs'))
    .map((name) => `scripts/fixtures/linux-input/${name}`)
  for (const file of [...HARNESS_FILES, ...fixtures]) {
    const text = readFileSync(join(root, file), 'utf8')
    const sets = file.endsWith('.sh')
      ? /(?<![A-Z_{])DISPLAY=|export\s+DISPLAY\b/
      : /(?<![A-Z_])DISPLAY\s*[:=](?!=)|env\.DISPLAY\s*=(?!=)|\[['"]DISPLAY['"]\]\s*=(?!=)/
    assert.doesNotMatch(text, sets, `${file} sets DISPLAY`)
  }
})
