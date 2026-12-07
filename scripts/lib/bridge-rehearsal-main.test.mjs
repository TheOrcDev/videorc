// The bridge rehearsal's app main (bridge-rehearsal-main.cjs), run under plain
// Node with a stand-in `electron` module and a stand-in updater: what the
// crossover proof relies on when it quits the synthetic Electron build.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const scratch = mkdtempSync(join(tmpdir(), 'videorc-bridge-main-test-'))
after(() => rmSync(scratch, { recursive: true, force: true }))

// Electron's app as far as the main uses it: quit() runs before-quit, then quit,
// then ends the process, as Electron does, and the process stays up until then.
const FAKE_ELECTRON = `const { EventEmitter } = require('node:events')
const app = new EventEmitter()
app.isPackaged = true
app.getVersion = () => '0.1.0'
app.whenReady = () => Promise.resolve()
app.quit = () => {
  app.emit('before-quit')
  app.emit('quit')
  setImmediate(() => process.exit(0))
}
// Electron's event loop runs until the app quits; plain Node's would end here.
setInterval(() => {}, 60_000)
module.exports = { app, autoUpdater: new EventEmitter() }
`
// The updater settles ("downloaded") 100 ms after it starts.
const FAKE_UPDATER = `let phase = 'checking'
exports.initAutoUpdater = () => { setTimeout(() => { phase = 'downloaded' }, 100) }
exports.setBridgeBanners = () => {}
exports.updaterDiagnostics = () => ({ status: { phase }, recentEvents: [{ level: 'info', message: 'stand-in' }] })
`

let count = 0
function layout() {
  const root = join(scratch, `run-${count++}`)
  mkdirSync(join(root, 'node_modules', 'electron'), { recursive: true })
  writeFileSync(join(root, 'node_modules', 'electron', 'index.js'), FAKE_ELECTRON)
  mkdirSync(join(root, 'app'))
  copyFileSync(
    fileURLToPath(new URL('./bridge-rehearsal-main.cjs', import.meta.url)),
    join(root, 'app', 'main.cjs')
  )
  writeFileSync(join(root, 'app', 'updater.cjs'), FAKE_UPDATER)
  const out = join(root, 'out')
  mkdirSync(out)
  return { main: join(root, 'app', 'main.cjs'), out }
}

function start(main, out, extra = {}) {
  const child = spawn(process.execPath, [main], {
    env: { PATH: process.env.PATH, REHEARSAL_OUT: out, ...extra },
    stdio: ['ignore', 'pipe', 'pipe']
  })
  const exited = new Promise((resolve) =>
    child.once('exit', (code, signal) => resolve({ code, signal }))
  )
  return { child, exited }
}

const verdictOf = (out) => JSON.parse(readFileSync(join(out, 'verdict.json'), 'utf8'))

// Windows has no catchable SIGTERM: child.kill('SIGTERM') ends the process at
// once, so the graceful quit these two prove (the macOS bridge's path) cannot run.
const CATCHABLE_SIGTERM = {
  skip:
    process.platform === 'win32' &&
    'POSIX only: Windows has no catchable SIGTERM (the bridge rehearsal is the macOS bridge)'
}

test(
  'held: SIGTERM inside the post-settle window is a graceful quit that writes the verdict',
  CATCHABLE_SIGTERM,
  async () => {
    const { main, out } = layout()
    const { child, exited } = start(main, out, { REHEARSAL_HOLD: '1' })
    // Settled at ~100 ms; the main waits 4 s after that before it would go on.
    await new Promise((r) => setTimeout(r, 600))
    child.kill('SIGTERM')
    const { code, signal } = await exited
    assert.equal(signal, null, 'a signal is a quit, not a kill')
    assert.equal(code, 0)
    assert.equal(existsSync(join(out, 'before-quit')), true)
    const verdict = verdictOf(out)
    assert.equal(verdict.isPackaged, true)
    assert.equal(verdict.status.phase, 'downloaded')
    assert.deepEqual(verdict.events, [{ level: 'info', message: 'stand-in' }])
  }
)

test('held: it stays up after the check settles until it is quit', CATCHABLE_SIGTERM, async () => {
  const { main, out } = layout()
  const { child, exited } = start(main, out, { REHEARSAL_HOLD: '1' })
  await new Promise((r) => setTimeout(r, 4800))
  assert.equal(child.exitCode, null)
  assert.equal(existsSync(join(out, 'verdict.json')), false)
  child.kill('SIGTERM')
  await exited
  assert.equal(verdictOf(out).settled, true)
})

test('a rehearsal quits by itself after the check settles, with the same verdict and marker', async () => {
  const { main, out } = layout()
  const { exited } = start(main, out)
  const { code } = await exited
  assert.equal(code, 0)
  assert.equal(existsSync(join(out, 'before-quit')), true)
  const verdict = verdictOf(out)
  assert.equal(verdict.settled, true)
  assert.equal(verdict.nativeChecksBeforeQuit, 0)
  assert.equal(verdict.nativeChecks, 0)
})
