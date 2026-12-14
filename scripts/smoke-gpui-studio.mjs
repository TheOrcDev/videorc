// Plan 260 Phase 3 (L6): the Studio's preview and session on the GPUI app,
// driven through the UI driver (`scripts/lib/ui-driver.mjs`) the way a person
// uses the page, never through `eval-js`.
//
//   pnpm smoke:gpui-studio
//
// It launches `apps/videorc` (VIDEORC_APP=gpui) on an isolated profile and
// checks, in order:
//
// 1. Isolation: the backend's database, secrets and recordings live in the
//    smoke's own directory. Then the main window's accessibility tree must
//    carry element ids (a debug build): a release build fails here by name.
// 2. Preview: the compositor renders the committed scene
//    (`sceneRevision == frameSceneRevision`) and its frames advance; the
//    preview element is docked and presenting, and on macOS its own window
//    opens and docks back (`preview-window-open` / `-close` / `-state`).
// 3. The Studio page: the Record button (`session-record`) is in the main
//    window's tree and says "Record".
// 4. Session: a smoke run picks no devices, so Record first says why it is
//    blocked (logged when it does). `enable-synthetic-source` turns the test
//    pattern on (the Studio smoke handler, as Electron's switch), and then
//    Space starts a take (the button reads "Stop recording" and
//    `recording.status` is recording), Space stops it, and the take lands in
//    the isolated recordings folder.
//
// Functional contract only: no fps floors (perf stays in its own gates).

import { existsSync } from 'node:fs'
import { mkdtemp } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, relative, resolve } from 'node:path'

import { gpuiAppBinaryPath, launchDevApp } from './lib/app-launcher.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import {
  elementIdSupport,
  missingElementIdsMessage,
  nodeWords,
  previewConverged
} from './lib/gpui-studio-smoke.mjs'
import { createUiDriver } from './lib/ui-driver.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 180000)
const previewBudgetMs = Number(process.env.VIDEORC_GPUI_PREVIEW_BUDGET_MS ?? 20000)
const takeMs = Number(process.env.VIDEORC_GPUI_TAKE_MS ?? 3000)

const RECORD = { role: 'button', id: 'session-record' }
const BLOCKED_REASON = { id: 'session-blocked-reason' }

async function main() {
  const stateDir = resolve(
    process.env.VIDEORC_SMOKE_STATE_DIR ?? (await mkdtemp(join(tmpdir(), 'videorc-gpui-studio-')))
  )
  const app = await launchDevApp({
    env: {
      VIDEORC_APP: 'gpui',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_STATE_DIR: stateDir,
      VIDEORC_USER_DATA_DIR: join(stateDir, 'profile')
    },
    timeoutMs,
    requiredMarkers: ['preview-motion-ready', 'backend-ready'],
    onLine: (line) => {
      if (process.env.VIDEORC_SMOKE_VERBOSE === '1') console.log(line)
    }
  })
  const smoke = app.connections['preview-motion-ready']
  const ws = await connectBackend(app.connections['backend-ready'], timeoutMs)
  const rpc = (method, params = {}) => request(ws, 15000, method, params)
  const ui = createUiDriver(smoke, { app: 'gpui' })
  try {
    // 1. Isolation.
    const isolation = await requestSmokeCommand(smoke, 'inspect-backend-state-isolation', {})
    if (isolation?.isolated !== true) {
      throw new Error(
        `gpui-studio: FAIL — backend state is not isolated: ${JSON.stringify(isolation)}`
      )
    }
    console.log('gpui-studio: isolated profile ✓')

    // 1b. Element ids: the selectors below match GPUI element ids, which
    // gpui-pre puts in the accessibility tree only in a debug build. A
    // release build would pass the preview and then time out at Record, so
    // stop here with the cause. A tree that never shows content is left to
    // the Record wait below.
    const idsDeadline = Date.now() + 15000
    let ids = 'not-ready'
    while (ids === 'not-ready' && Date.now() < idsDeadline) {
      ids = elementIdSupport(await ui.tree().catch(() => null))
      if (ids === 'not-ready') await new Promise((done) => setTimeout(done, 250))
    }
    if (ids === 'no-ids') throw new Error(missingElementIdsMessage(gpuiAppBinaryPath()))
    if (ids === 'ids') console.log('gpui-studio: accessibility tree has element ids ✓')

    // 2. Preview.
    const first = await rpc('compositor.status')
    let latest = first
    const deadline = Date.now() + previewBudgetMs
    while (!previewConverged(first, latest)) {
      if (Date.now() > deadline) {
        throw new Error(
          `gpui-studio: FAIL — the preview did not converge in ${previewBudgetMs} ms: ` +
            JSON.stringify({ first, latest })
        )
      }
      await new Promise((done) => setTimeout(done, 250))
      latest = await rpc('compositor.status')
    }
    console.log(
      `gpui-studio: preview renders scene ${latest.sceneRevision}, ` +
        `${latest.framesRendered - first.framesRendered} new frames ✓`
    )

    // 2b. The preview element itself: docked in the Studio and presenting,
    // then (macOS) its own window opened and docked back.
    const previewState = (command = 'preview-window-state') =>
      requestSmokeCommand(smoke, command, {})
    const waitPreview = async (what, holds) => {
      const until = Date.now() + previewBudgetMs
      let seen = await previewState('inspect-native-preview-runtime')
      while (!holds(seen)) {
        if (Date.now() > until) {
          throw new Error(`gpui-studio: FAIL — the preview never ${what}: ${JSON.stringify(seen)}`)
        }
        await new Promise((done) => setTimeout(done, 250))
        seen = await previewState()
      }
      return seen
    }
    await waitPreview(
      'presented docked',
      (seen) => seen?.mode === 'docked' && seen?.phase === 'presenting'
    )
    console.log('gpui-studio: preview docked and presenting ✓')
    if (process.platform === 'darwin') {
      await previewState('preview-window-open')
      await waitPreview('opened its own window', (seen) => seen?.floatingOpen === true)
      await previewState('preview-window-close')
      await waitPreview(
        'docked back',
        (seen) => seen?.mode === 'docked' && seen?.floatingOpen === false
      )
      console.log('gpui-studio: Preview window opened and docked back ✓')
    }

    // 3. The Studio page.
    const record = await ui.waitFor(RECORD, { timeoutMs: 15000 })
    const recordWords = nodeWords(record)
    if (!/\bRecord\b/.test(recordWords)) {
      throw new Error(`gpui-studio: FAIL — the Record button says "${recordWords}".`)
    }
    console.log('gpui-studio: Studio page with Record ✓')

    // 4. Session.
    const blockedReason = () =>
      ui
        .waitFor(BLOCKED_REASON, { timeoutMs: 1000 })
        .then((node) => nodeWords(node))
        .catch(() => null)
    const before = await blockedReason()
    if (before) console.log(`gpui-studio: without a source Record says "${before}" ✓`)
    await requestSmokeCommand(smoke, 'studio-replay-buffer', { armed: false }).catch(
      () => undefined
    )
    await requestSmokeCommand(smoke, 'enable-synthetic-source', { settleMs: 500 })
    const state = await requestSmokeCommand(smoke, 'studio-state', {})
    if (state?.testPattern !== true) {
      throw new Error(`gpui-studio: FAIL — the test pattern is not on: ${JSON.stringify(state)}`)
    }
    const blocked = await blockedReason()
    if (blocked) {
      throw new Error(`gpui-studio: FAIL — Record is blocked with the test pattern on: ${blocked}`)
    }
    console.log('gpui-studio: test pattern on, Record enabled ✓')
    // The Record button's own name says the session (its node is a button,
    // not a label). The Clips ring stays off: it would read as a session.
    const waitRecordSays = async (words, timeoutMs) => {
      const until = Date.now() + timeoutMs
      let said = ''
      while (Date.now() < until) {
        said = nodeWords(await ui.waitFor(RECORD, { timeoutMs }))
        if (words.test(said)) return said
        await new Promise((done) => setTimeout(done, 100))
      }
      throw new Error(`gpui-studio: FAIL — Record says "${said}", expected ${words}.`)
    }
    await ui.press('Space')
    await waitRecordSays(/^Stop recording\b/, 15000)
    // The button flips as the start is asked for; the backend follows.
    const recordingState = async (holds, timeoutMs) => {
      const until = Date.now() + timeoutMs
      let seen = await rpc('recording.status')
      while (!holds(seen) && Date.now() < until) {
        await new Promise((done) => setTimeout(done, 250))
        seen = await rpc('recording.status')
      }
      return seen
    }
    const started = await recordingState((seen) => seen?.state === 'recording', 15000)
    if (started?.state !== 'recording') {
      throw new Error(`gpui-studio: FAIL — Space did not start a take: ${JSON.stringify(started)}`)
    }
    console.log(`gpui-studio: Space started take ${started.sessionId} ✓`)
    await new Promise((done) => setTimeout(done, takeMs))
    await ui.press('Space')
    await waitRecordSays(/^Record\b/, 30000)
    const stopped = await recordingState((seen) => seen?.state !== 'recording', 30000)
    if (stopped?.state === 'recording') {
      throw new Error(`gpui-studio: FAIL — Space did not stop the take: ${JSON.stringify(stopped)}`)
    }
    // The MKV is finalized into an MP4 after the stop.
    const output = await resolveFinalRecordingPath({ started, stopped, timeoutMs: 60000 }).catch(
      () => stopped?.outputPath ?? started?.outputPath
    )
    if (!output || !existsSync(output)) {
      throw new Error(`gpui-studio: FAIL — the take's file is missing: ${output}`)
    }
    if (relative(stateDir, output).startsWith('..')) {
      throw new Error(`gpui-studio: FAIL — the take left the smoke's directory: ${output}`)
    }
    console.log(`gpui-studio: Space stopped the take; ${output} ✓`)
  } finally {
    ws.close()
    await app.stop()
  }
}

main().then(
  () => console.log('gpui-studio: PASS'),
  (error) => {
    console.error(error?.stack ?? String(error))
    process.exitCode = 1
  }
)
