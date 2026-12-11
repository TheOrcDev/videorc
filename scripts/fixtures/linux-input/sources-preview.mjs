// Linux proof of the Studio Preview's words and the Sources and camera rows
// (plan 260, Linux switch): P141 "Opening preview…" then "Preview failed"
// when the surface is refused (within the 15 s budget) or never answers (at
// its 30 s request deadline), P146 Retry preview, P137 "Waiting for the first frame…" (the
// Studio's card while the Preview window waits for its first frame),
// P138 the performance check's hold label, P414 the screen's facts line and
// P581 the camera's Blur strength. The Preview's first frame is held by
// answering its surface 60 s late through backend-mitm, and the camera is
// the fixture camera: run with --mitm and VIDEORC_FIXTURE_CAMERA.
//
//   VIDEORC_FIXTURE_CAMERA=$PWD/scripts/fixtures/camera-background \
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/sources-preview.mjs --out <dir>
//
// Every check reads the window's accessibility tree, and the Preview's
// checks also its own state (`preview-window-state`). P137 holds the
// Preview's surface for a minute: run it in its own app
// (`--only p137-waiting-first-frame`).

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const find = (tree, test) => collectNodes(tree).find(test)
const named = (tree, label) => find(tree, (n) => n.label === label)
/** The first string value under `key` anywhere in `value`. */
function findKey(value, key) {
  if (!value || typeof value !== 'object') return null
  if (typeof value[key] === 'string' && value[key]) return value[key]
  for (const child of Object.values(value)) {
    const found = findKey(child, key)
    if (found) return found
  }
  return null
}
const words = (state) =>
  `${state?.phase ?? '?'}: "${state?.words?.title ?? ''}" / "${state?.words?.detail ?? ''}"`

// The Preview's surface answered a minute late: its first frame never comes.
const HOLD_FIRST_FRAME = {
  rpc: {
    'preview.surface.create': { delayMs: 60000 },
    'preview.cpu.open': { delayMs: 60000 }
  }
}
// The Preview's surface refused at once, on every attempt.
const REFUSE_SURFACE = {
  'preview.surface.create': {
    ok: false,
    error: { code: 'lab-refused', message: 'The preview surface was refused (lab).' }
  }
}

export const scenarios = [
  {
    id: 'p141-refused-surface',
    rows: [
      { row: 'P141', title: 'Preview failed when the surface is refused', verb: 'force-state' }
    ],
    act: async (_h, { ui, sleep, command, mitm }) => {
      await ui.openTab('library')
      await sleep(2500)
      await mitm.set(REFUSE_SURFACE)
      await ui.openTab('studio')
      const t0 = Date.now()
      const seen = []
      let state = null
      while (state?.phase !== 'fallback' && Date.now() - t0 < 40_000) {
        await sleep(1000)
        state = await command('preview-window-state')
        if (seen.at(-1) !== state?.phase) seen.push(state?.phase)
      }
      const after = Math.round((Date.now() - t0) / 1000)
      const failedTitle = named(await ui.tree(), 'Preview failed')
      return {
        checks: [
          check(
            'P141',
            state?.phase === 'fallback' && failedTitle,
            `surface refused every time: phases ${seen.join(' → ')}; after ${after} s: ${words(state)} (${said(failedTitle)})`
          )
        ]
      }
    },
    cleanup: [{ clear: true }, { command: 'preview-retry', settleMs: 3000 }]
  },
  {
    id: 'p141-p146-preview-failed-and-retry',
    rows: [
      {
        row: 'P141',
        title: 'Preview states ("Opening preview…", "Preview failed")',
        verb: 'force-state'
      },
      { row: 'P146', title: '"Retry preview"', verb: 'click' }
    ],
    act: async (_h, { ui, sleep, command, mitm }) => {
      // The Preview rests while no page shows it; it opens again (held) when
      // the Studio comes back, and its surface never answers.
      await ui.openTab('library')
      await sleep(2500)
      await mitm.set(HOLD_FIRST_FRAME.rpc)
      await ui.openTab('studio')
      const t0 = Date.now()
      let opening = await command('preview-window-state')
      for (let i = 0; i < 20 && opening?.phase === 'presenting'; i += 1) {
        await sleep(500)
        opening = await command('preview-window-state')
      }
      const openingNode = named(await ui.tree(), 'Opening preview…')
      // The surface's request times out (30 s): "Preview failed".
      let failed = opening
      while (failed?.phase !== 'fallback' && Date.now() - t0 < 50_000) {
        await sleep(1000)
        failed = await command('preview-window-state')
      }
      const failedAfter = Math.round((Date.now() - t0) / 1000)
      let tree = await ui.tree()
      const failedTitle = named(tree, 'Preview failed')
      const retry = find(tree, (n) => n.role === 'button' && n.label === 'Retry preview')
      // Retry asks again: "Opening preview…" until that attempt fails too.
      if (retry) await command('ui-click', { label: 'Retry preview', role: 'button' })
      await sleep(1200)
      const retried = await command('preview-window-state')
      tree = await ui.tree()
      const reopening = named(tree, 'Opening preview…')
      return {
        checks: [
          check(
            'P141',
            openingNode && failed?.phase === 'fallback' && failedTitle,
            `surface held: ${words(opening)} (${said(openingNode)}); after ${failedAfter} s: ${words(failed)} (${said(failedTitle)})`
          ),
          check(
            'P146',
            retry && ['disconnected', 'starting', 'healing'].includes(retried?.phase) && reopening,
            `${said(retry)} pressed: ${words(retried)} (${said(reopening)})`
          )
        ]
      }
    },
    cleanup: [{ clear: true }, { command: 'preview-retry', settleMs: 3000 }]
  },
  {
    id: 'p137-waiting-first-frame',
    rows: [{ row: 'P137', title: '"Waiting for the first frame…"', verb: 'force-state' }],
    act: async (_h, { ui, sleep, command, mitm }) => {
      // The Preview rests while no page shows it; it opens again (held) when
      // the Studio comes back.
      await ui.openTab('library')
      await sleep(2500)
      await mitm.set(HOLD_FIRST_FRAME.rpc)
      await ui.openTab('studio')
      let held = await command('preview-window-state')
      for (let i = 0; i < 10 && held?.phase === 'presenting'; i += 1) {
        await sleep(500)
        held = await command('preview-window-state')
      }
      const opening = named(await ui.tree(), 'Opening preview…')
      // Retry starts it over (starting: the first frame on its way), and the
      // Preview window opens while that frame is still to come: the Studio's
      // card says what that window waits for.
      await command('preview-retry')
      await sleep(300)
      await command('preview-window-open')
      await sleep(1500)
      const tree = await ui.tree()
      const away = await command('preview-window-state')
      const waiting = named(tree, 'Waiting for the first frame…')
      const awayTitle = named(tree, 'Preview is open in its own window')
      return {
        checks: [
          check(
            'P137',
            waiting && awayTitle,
            `held: ${words(held)} (${said(opening)}); the Preview window open, no frame yet: ${words(away)} (${said(awayTitle)}, ${said(waiting)})`
          )
        ]
      }
    },
    cleanup: [
      { clear: true },
      { command: 'preview-window-close', settleMs: 800 },
      { command: 'preview-retry', settleMs: 2000 }
    ]
  },
  {
    id: 'p138-checking-label',
    rows: [{ row: 'P138', title: 'Checking spinner label', verb: 'force-state' }],
    setup: [
      { rpc: { 'performance.check.run': { ok: true, payload: { running: true, stale: false } } } }
    ],
    act: async (_h, { ui, sleep, command, mitm }) => {
      await ui.openTab('studio')
      await sleep(4000)
      await command('studio-performance-check').catch(() => {})
      await sleep(800)
      const first = find(
        await ui.tree(),
        (n) => n.role === 'status' && /^Checking this computer/.test(n.label ?? '')
      )
      await mitm.push('performance.check.progress', {
        rungIndex: 0,
        rungCount: 3,
        video: { preset: 'stream-1080p30', width: 1920, height: 1080, fps: 30, bitrateKbps: 6000 }
      })
      await sleep(700)
      const rung = find(
        await ui.tree(),
        (n) => n.role === 'status' && /^Checking this computer/.test(n.label ?? '')
      )
      return {
        checks: [
          check(
            'P138',
            first && rung,
            `the check running: ${said(first)}; on its first rung: ${said(rung)}`
          )
        ]
      }
    },
    cleanup: [
      {
        event: 'performance.check.completed',
        payload: { running: false, stale: false },
        settleMs: 500
      }
    ]
  },
  {
    id: 'p414-screen-facts',
    rows: [{ row: 'P414', title: 'Screen facts line', verb: 'force-state' }],
    setup: [
      {
        command: 'studio-capture-configure',
        params: { config: { sources: { screenId: 'screen:portal:monitor' } } },
        settleMs: 800
      }
    ],
    act: async (_h, { ui, sleep, mitm }) => {
      await ui.openTab('sources')
      await sleep(1200)
      await mitm.push('preview.screen.status', {
        state: 'live',
        nativeWidth: 2560,
        nativeHeight: 1440
      })
      await sleep(700)
      const facts = named(await ui.tree(), '2560 × 1440')
      return { checks: [check('P414', facts, `a live 2560 × 1440 share: ${said(facts)}`)] }
    },
    cleanup: [
      { command: 'studio-capture-configure', params: { config: { sources: { screenId: null } } } }
    ]
  },
  {
    id: 'p581-blur-strength',
    rows: [
      {
        row: 'P581',
        title: '"Blur strength" slider (marks "Slight" / "Strong")',
        verb: 'force-state'
      }
    ],
    setup: [{ command: 'select-camera-device', params: {}, settleMs: 2500 }],
    act: async (_h, { ui, sleep, command }) => {
      // The fixture camera's id (camera_fixture.rs `fixture_camera_device_id`).
      const cameraId =
        findKey(await command('studio-state'), 'cameraId') ??
        `camera:avfoundation-native:${Buffer.from('videorc-fixture-camera').toString('hex')}`
      if (cameraId) {
        await command('studio-put-setting', {
          key: 'cameraBackgrounds',
          value: { [cameraId]: { mode: 'blur', blurPct: 60 } }
        })
      }
      await ui.openTab('layout')
      await sleep(1200)
      const stages = await command('scene-stage-state').catch(() => null)
      const camera = (stages?.stages ?? stages?.items ?? []).find((s) =>
        /camera/i.test(`${s.kind ?? ''} ${s.id ?? ''}`)
      )
      if (camera) await command('scene-stage-select', { id: camera.id })
      else await command('ui-click', { label: 'Select Camera', role: 'button' }).catch(() => {})
      await sleep(1200)
      const tree = await ui.tree()
      const slider = find(tree, (n) => n.role === 'slider' && n.label === 'Blur strength')
      const slight = named(tree, 'Slight')
      const strong = named(tree, 'Strong')
      return {
        checks: [
          check(
            'P581',
            slider && slight && strong,
            `camera ${cameraId ?? 'unknown'} blurred at 60%: ${said(slider)}, marks ${said(slight)} and ${said(strong)}`
          )
        ]
      }
    },
    cleanup: [{ command: 'studio-put-setting', params: { key: 'cameraBackgrounds', value: {} } }]
  }
]
