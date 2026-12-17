// Gaps B4: package:gpui:windows refuses a staged Windows backend that cannot
// hold the talk show's room, and both GPUI Windows workflows build the
// backend with the room.
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import { load } from 'js-yaml'

import {
  BACKEND_ROOM_BUILD,
  CAPABILITIES_FLAG,
  backendRoomProblems,
  probeBackendRoom
} from './gpui-windows-backend-room.mjs'

const repo = new URL('../../', import.meta.url)
const read = (file) => readFile(new URL(file, repo), 'utf8')
const answer = (fields) => ({
  status: 0,
  stdout: `${JSON.stringify({ schemaVersion: 1, debugBuild: false, backendCrateVersion: '0.39.2', ...fields })}\n`,
  stderr: ''
})

test('a release backend with the room passes', () => {
  const { problems, capabilities } = backendRoomProblems(answer({ backendRoom: true }))
  assert.deepEqual(problems, [])
  assert.equal(capabilities.backendRoom, true)
})

test('a backend without the room is refused, naming the build that has it', () => {
  const { problems } = backendRoomProblems(answer({ backendRoom: false }))
  assert.equal(problems.length, 1)
  assert.match(problems[0], /backend:false/)
  assert.ok(problems[0].includes(BACKEND_ROOM_BUILD))
})

test('a backend from before the backendRoom field is refused', () => {
  const { problems } = backendRoomProblems(answer({}))
  assert.equal(problems.length, 1)
  assert.match(problems[0], /backendRoom undefined/)
})

test('a debug backend is refused even with the room', () => {
  const { problems } = backendRoomProblems(answer({ backendRoom: true, debugBuild: true }))
  assert.equal(problems.length, 1)
  assert.match(problems[0], /debug build/)
})

test('a probe that fails, exits non-zero or prints no JSON is refused', () => {
  assert.match(
    backendRoomProblems({ status: null, error: new Error('spawn ENOENT') }).problems[0],
    /could not run/
  )
  assert.match(
    backendRoomProblems({ status: 1, stdout: '', stderr: 'Error: boom\n' }).problems[0],
    /exited 1 \(Error: boom\)/
  )
  assert.match(
    backendRoomProblems({ status: 0, stdout: 'hello\n', stderr: '' }).problems[0],
    /no capability JSON/
  )
})

test('the probe runs the backend with only the capability flag', () => {
  const calls = []
  const { problems } = probeBackendRoom('C:\\stage\\videorc-backend.exe', (file, args, options) => {
    calls.push({ file, args, options })
    return answer({ backendRoom: true })
  })
  assert.deepEqual(problems, [])
  assert.deepEqual(calls[0].args, [CAPABILITIES_FLAG])
  assert.equal(calls[0].options.windowsHide, true)
  assert.ok(calls[0].options.timeout > 0)
})

test('the backend prints backendRoom from the backend_room cfg', async () => {
  const rust = await read('crates/videorc-backend/src/windows_mf_probe.rs')
  assert.ok(rust.includes(`Some("${CAPABILITIES_FLAG}")`))
  assert.match(rust, /"backendRoom": cfg!\(backend_room\)/)
})

test('the GPUI Windows backend script builds the room; the shared package:backend is unchanged', async () => {
  const scripts = JSON.parse(await read('package.json')).scripts
  assert.equal(
    scripts['package:backend:gpui:windows'],
    'cargo build --release --locked -p videorc-backend -p videorc-wer-helper --features videorc-backend/windows-room'
  )
  // Electron's Windows and Linux packages keep the backend they had.
  assert.equal(
    scripts['package:backend'],
    'cargo build --release -p videorc-backend -p videorc-wer-helper'
  )
  // The static CRT libwebrtc needs comes from .cargo/config.toml (W199), not RUSTFLAGS.
  assert.match(
    await read('.cargo/config.toml'),
    /\[target\.x86_64-pc-windows-msvc\]\s*\nrustflags = \["-C", "target-feature=\+crt-static"\]/
  )
})

test('both GPUI Windows release builds use the room backend and no RUSTFLAGS', async () => {
  const gpuiWindows = load(await read('.github/workflows/gpui-windows.yml'))
  const release = gpuiWindows.jobs['gpui-windows'].steps.find((step) => step.id === 'release-build')
  const sign = load(await read('.github/workflows/sign-windows-alpha.yml'))
  const staging = sign.jobs['gpui-build'].steps.find((step) =>
    /^Build unsigned GPUI staging payload/.test(step.name)
  )
  for (const step of [release, staging]) {
    assert.match(step.run, /pnpm package:backend:gpui:windows\b/, step.name)
    assert.doesNotMatch(step.run, /pnpm package:backend\s*\n/, step.name)
    assert.doesNotMatch(JSON.stringify(step), /RUSTFLAGS/, step.name)
  }
  // The Electron jobs of the sign workflow keep their own backend recipe.
  for (const [name, job] of Object.entries(sign.jobs)) {
    if (name.startsWith('gpui-')) continue
    assert.doesNotMatch(JSON.stringify(job), /package:backend:gpui:windows/, name)
  }
})

test('package:gpui:windows probes the staged backend on Windows', async () => {
  const script = await read('scripts/package-gpui-windows.mjs')
  assert.match(script, /probeBackendRoom\(path\.join\(partial, BACKEND\)\)/)
  assert.match(script, /process\.platform === 'win32'/)
})
