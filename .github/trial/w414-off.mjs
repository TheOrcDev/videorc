// Trial only, never merged (W414): Screen Off, Hide screen and a third pick,
// each pressed some milliseconds after a pick between two still windows, in
// 25 ms steps. The program picture is read all the time through the engine's
// sampler; the old capture's real end is the engine's own line for it.
import { rmSync, writeFileSync } from 'node:fs'
import { requestSmokeCommand } from '../../scripts/lib/smoke-command-client.mjs'
import { request } from '../../scripts/smoke-recording-session.mjs'

const TRIAL = '/tmp/videorc-trial-w414'
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
// What is on its way through the compositor when the answer comes.
const PIPELINE_MS = 100
const centre = { rects: [{ x: 0.3, y: 0.3, w: 0.4, h: 0.4 }] }
const near = (a, b) => a.every((value, index) => Math.abs(value - b[index]) < 24)

export async function runOffRuns({ smoke, ws, sampleWs, renderer, targets, backendLog, waitForScreenLive, log }) {
  const command = (name, params) => requestSmokeCommand(smoke, name, params, { timeoutMs: 60_000 })
  const pick = (target) =>
    command('select-screen-device', { sourceId: target.windowId, settleMs: 0 })
  const look = async () => {
    const answer = await request(sampleWs, 5_000, 'preview.debug.sample', centre)
    const { r, g, b } = answer.samples[0]
    return { atMs: Date.now(), frameId: answer.frameId, rgb: [r, g, b] }
  }
  const settle = async (target) => {
    await pick(target)
    await waitForScreenLive(target.windowId)
    await sleep(700)
  }
  // Each window's own look on the program, taken while it stands.
  const looks = {}
  for (const key of ['beta', 'gamma', 'alpha']) {
    await settle(targets[key])
    looks[key] = (await look()).rgb
  }
  log(`looks ${JSON.stringify(looks)}`)
  if (near(looks.alpha, looks.beta) || near(looks.alpha, looks.gamma) || near(looks.beta, looks.gamma)) {
    throw new Error(`the three windows look alike on the program: ${JSON.stringify(looks)}`)
  }
  const nameOf = (rgb) => Object.keys(looks).find((key) => near(rgb, looks[key])) ?? 'none'

  const rows = []
  const run = async (action, delayMs, trial = '') => {
    await settle(targets.alpha)
    if (trial) writeFileSync(TRIAL, trial)
    const logFrom = backendLog.length
    const seen = []
    let sampling = true
    const sampler = (async () => {
      let last = null
      while (sampling) {
        const sample = await look().catch(() => null)
        if (sample && sample.frameId !== last) {
          last = sample.frameId
          seen.push({ ...sample, name: nameOf(sample.rgb) })
        }
        await sleep(5)
      }
    })()
    const pickedAt = Date.now()
    const picked = pick(targets.beta).then(
      () => null,
      (error) => String(error?.message ?? error)
    )
    await sleep(delayMs)
    const pressedAt = Date.now()
    let error = null
    try {
      if (action === 'off') await command('select-screen-device', { off: true })
      else if (action === 'third') await pick(targets.gamma)
      else await request(ws, 10_000, 'screen.hide', { reason: 'you' })
    } catch (failure) {
      error = String(failure?.message ?? failure)
    }
    const answeredAt = Date.now()
    await sleep(trial ? 7_500 : 1_500)
    const pickError = await picked
    sampling = false
    await sampler
    rmSync(TRIAL, { force: true })
    const after = seen.filter((sample) => sample.atMs > answeredAt + PIPELINE_MS)
    const lines = backendLog.slice(logFrom).filter((line) => line.text.includes('[capture-generation]'))
    const ends = lines.filter((line) => line.text.includes('stop_join_ms=') && line.atMs >= pressedAt)
    const screen = await request(ws, 5_000, 'preview.screen.status')
    const wrong = after.filter((sample) =>
      action === 'third' ? ['alpha', 'beta'].includes(sample.name) : sample.name !== 'none'
    )
    const gammaAt = seen.find((sample) => sample.name === 'gamma')?.atMs
    const row = {
      action,
      delayMs,
      trial,
      error,
      pickError,
      answeredMs: answeredAt - pressedAt,
      // The last picture of a window after the press, and how late.
      lastWindowMs: Math.max(
        0,
        ...seen
          .filter((s) => s.atMs > pressedAt && (action === 'third' ? ['alpha', 'beta'] : Object.keys(looks)).includes(s.name))
          .map((s) => s.atMs - pressedAt)
      ),
      wrong: wrong.length,
      captureEndedMs: ends.length ? ends.at(-1).atMs - pressedAt : null,
      gammaMs: gammaAt == null ? null : gammaAt - pressedAt,
      screen: `${screen.state}:${screen.sourceId ?? '-'}`,
      samplesAfter: after.length,
      order: seen.map((s) => s.name).filter((name, index, all) => name !== all[index - 1]).join('>'),
      lines: lines.map((line) => `${line.atMs - pickedAt} ${line.text.split('[capture-generation]')[1]}`)
    }
    if (action === 'hide') {
      await request(ws, 10_000, 'screen.show', {})
      const until = Date.now() + 6_000
      const shownAt = Date.now()
      while (Date.now() < until && nameOf((await look()).rgb) !== 'beta') await sleep(20)
      row.backAfterShowMs = nameOf((await look()).rgb) === 'beta' ? Date.now() - shownAt : null
    }
    rows.push(row)
    log(
      `off-run ${action} +${delayMs} ${trial || '-'}: wrong ${row.wrong}/${row.samplesAfter}, last window ${row.lastWindowMs} ms, ended ${row.captureEndedMs} ms, third ${row.gammaMs} ms, ${row.screen}, ${row.order} ${error ?? ''}`
    )
  }
  for (const action of ['off', 'hide', 'third']) {
    for (let delayMs = 0; delayMs <= 400; delayMs += 25) await run(action, delayMs)
  }
  // A full restart whose window list comes 5 s late.
  for (const action of ['off', 'third', 'hide']) {
    for (const delayMs of [300, 1_500, 3_000]) await run(action, delayMs, 'restart,slowlist')
  }
  return rows
}
