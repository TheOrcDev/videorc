// Trial, never merged: does a click on Point's switch right after the start
// get lost because the row moves, or because the app drops it?
//
// Each round starts the app afresh, allows cloud AI and clicks the switch once,
// exactly as `turnPointOn` in smoke-point-app.mjs does. Then it follows the
// switch for 3 s: its place, whether it shows "on", what the app kept and what
// the backend holds. After a lost click it clicks once more, now that the page
// is still: that says whether the switch works at all, and is never counted as
// a pass. Every second round waits 5 s before the click, for comparison.
import { randomUUID } from 'node:crypto'
import { chmodSync, mkdirSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { launchDevApp } from './lib/app-launcher.mjs'
import { QUIET_CAMERA } from './lib/blind-spots-capture.mjs'
import { startFakeCaptionService } from './lib/fake-caption-service.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { createUiDriver } from './lib/ui-driver.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

process.env.VIDEORC_APP ||= 'gpui'
const rounds = Number(process.argv[2] ?? 12)
const root = resolve(process.env.VIDEORC_PROBE_DIR ?? join(tmpdir(), `point-switch-${Date.now()}`))
const POINT_SWITCH = { gpui: { label: 'Point', role: 'button' } }
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
const place = (element) =>
  element?.bounds ? { x: element.bounds.x, y: element.bounds.y, on: element.checked ?? null } : null
const results = []

for (let round = 1; round <= rounds; round += 1) {
  const result = { round, waitedMs: round % 2 ? 0 : 5000 }
  try {
    await probe(result)
  } catch (error) {
    result.error = String(error?.message ?? error).slice(0, 600)
  }
  results.push(result)
  console.log(`[point-switch] ${JSON.stringify(result)}`)
}
mkdirSync(root, { recursive: true })
writeFileSync(join(root, 'point-switch.json'), JSON.stringify(results, null, 2))
for (const waitedMs of [0, 5000]) {
  const of = results.filter((result) => result.waitedMs === waitedMs)
  const count = (verdict) => of.filter((result) => result.verdict === verdict).length
  console.log(
    `[point-switch] click after ${waitedMs} ms: ${of.length} rounds, ${count('on')} on, ` +
      `${count('never reached the switch')} never reached the switch, ` +
      `${count('kept, not handed over')} kept but not handed over, ` +
      `${of.filter((result) => result.error).length} errors, ` +
      `${of.filter((result) => result.movedAfterClick).length} with a switch that moved after the click`
  )
}

async function probe(result) {
  const dir = join(root, `round-${result.round}`)
  const userData = join(dir, 'user-data')
  const camera = join(dir, 'camera')
  for (const each of [userData, camera]) mkdirSync(each, { recursive: true })
  writeFileSync(join(camera, 'fixture.json'), JSON.stringify(QUIET_CAMERA))
  const session = `point-switch-${randomUUID()}`
  const secrets = join(userData, 'videorc-secrets.json')
  writeFileSync(secrets, JSON.stringify({ 'account:videorc:session': session }))
  chmodSync(secrets, 0o600)
  const fake = await startFakeCaptionService({
    smokeSessionToken: session,
    smokeRealtimeToken: `point-switch-${randomUUID()}`,
    autoTranscript: false,
    chunkText: ''
  })
  let launch
  let ws
  try {
    launch = await launchDevApp({
      timeoutMs: 90_000,
      requiredMarkers: ['backend-ready', 'preview-motion-ready'],
      onLine: (line) => {
        if (/panicked|ERROR|\[videorc-app\] Point|Point: /.test(line)) console.log(line)
      },
      env: {
        VIDEORC_APP_DATA_DIR: userData,
        VIDEORC_USER_DATA_DIR: userData,
        VIDEORC_SMOKE_STATE_DIR: dir,
        VIDEORC_SMOKE_OUTPUT_DIR: dir,
        VIDEORC_SMOKE_COMMAND_SERVER: '1',
        VIDEORC_ENABLE_SMOKE_RPC: '1',
        VIDEORC_PREMIUM_FEATURES: '1',
        VIDEORC_API_BASE_URL: fake.httpOrigin,
        VIDEORC_CAPTION_CONTRACT_TEST: '1',
        VIDEORC_FIXTURE_CAMERA: camera,
        VIDEORC_SMOKE_DISABLE_NATIVE_MICROPHONE: '0'
      }
    })
    const readyAt = performance.now()
    const smoke = launch.connections['preview-motion-ready']
    const ready = launch.connections['backend-ready']
    ws = await connectBackend({ ...ready, token: ready.adminToken ?? ready.token }, 30_000)
    const ask = (method, params) => request(ws, 30_000, method, params)
    const ui = createUiDriver(smoke)
    await requestSmokeCommand(smoke, 'studio-ai-consent', { consent: true }, { timeoutMs: 30_000 })
    await ask('point.get')
    if (result.waitedMs) await sleep(result.waitedMs)

    const { element } = await ui.click(POINT_SWITCH)
    const clickedAt = performance.now()
    result.clickedMsAfterReady = Math.round(clickedAt - readyAt)
    result.atClick = place(element)
    result.path = []
    while (performance.now() - clickedAt < 3000) {
      const now = place(await ui.waitFor(POINT_SWITCH))
      const last = result.path.at(-1)
      if (!last || last.x !== now?.x || last.y !== now?.y || last.on !== now?.on) {
        result.path.push({ ms: Math.round(performance.now() - clickedAt), ...now })
      }
      await sleep(40)
    }
    const from = result.atClick
    result.movedAfterClick = result.path.some(({ x, y }) => x !== from?.x || y !== from?.y)
    const { entries } = await ask('ui.settings.get')
    const kept = JSON.parse(entries['videorc.settings'] ?? '{}').point?.enabled === true
    const { enabled } = await ask('point.get')
    result.verdict = enabled
      ? 'on'
      : kept || result.path.at(-1)?.on
        ? 'kept, not handed over'
        : 'never reached the switch'
    if (!enabled) {
      await ui.click(POINT_SWITCH)
      await sleep(1000)
      result.secondClickTurnsItOn = (await ask('point.get')).enabled
    }
  } finally {
    ws?.close()
    await launch?.stop()
    await fake.close()
  }
}
