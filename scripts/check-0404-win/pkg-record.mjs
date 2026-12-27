// Records through a package's OWN backend and OWN ffmpeg: test pattern, no camera, microphone or screen, no app.
// node pkg-record.mjs <repo> <backend> <ffmpeg> <outdir>
import { mkdirSync } from 'node:fs'
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
const [repo, backend, ffmpeg, out] = process.argv.slice(2).map((p) => resolve(p))
const { backendEnv } = await import(pathToFileURL(join(repo, 'scripts/lib/backend-process.mjs')).href)
const { runBackendRecordingSmoke } = await import(pathToFileURL(join(repo, 'scripts/smoke-recording-session.mjs')).href)
const profileDir = join(out, 'profile')
mkdirSync(profileDir, { recursive: true })
const env = backendEnv({ profileMode: 'isolated', profileDir, extra: { VIDEORC_BUNDLED_FFMPEG_PATH: ffmpeg, PATH: join(ffmpeg, '..'), VIDEORC_LINUX_H264_ENCODER: process.platform === 'linux' ? 'openh264' : '' } })
const child = spawn(backend, [], { env, stdio: ['ignore', 'pipe', 'pipe'] })
const log = []
const connection = await new Promise((ok, no) => {
  const t = setTimeout(() => no(new Error('no READY in 90 s: ' + log.slice(-8).join(' / '))), 90000)
  child.once('error', no)
  child.once('exit', (code) => no(new Error('backend exited ' + code + ': ' + log.slice(-8).join(' / '))))
  createInterface({ input: child.stderr }).on('line', (l) => log.push(l))
  createInterface({ input: child.stdout }).on('line', (l) => { log.push(l); if (l.startsWith('READY ')) { clearTimeout(t); ok(JSON.parse(l.slice(6))) } })
})
console.log('backend pid', child.pid, 'ready')
try {
  await runBackendRecordingSmoke({ connection, ffmpegPath: ffmpeg, outputDirectory: join(out, 'takes'), recordingMs: 4000, label: 'Package backend',
    scenarios: [{ preset: 'screen-only', label: 'Test pattern', video: { width: 1280, height: 720 } }] })
  const used = log.filter((l) => /ffmpeg/i.test(l) && l.includes(ffmpeg)).length
  console.log('log lines naming the package ffmpeg:', used)
  console.log('camera/microphone lines:', log.filter((l) => /capture-generation. source=camera|microphone armed|Warm microphone/i.test(l)).length)
  console.log('PKG RECORD OK')
} finally { child.removeAllListeners('exit'); child.kill('SIGTERM'); await Promise.race([new Promise((r) => child.once('exit', r)), new Promise((r) => setTimeout(r, 15000))]); if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL') }
