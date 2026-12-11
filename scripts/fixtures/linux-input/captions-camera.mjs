// Linux proof of the Captions page, the Captions reader and Videorc Camera's
// row on Output (plan 260, Linux switch): P638 Allowance, P642 the live
// strip, P648 the reader's notice, P649 its feed, P650 its alignment and
// text size, P671 the camera's status line, P674 Load module with its
// command and Copy, P675 the camera's error line. Captions and camera states
// are forced through backend-mitm (fixture words, no gateway, no module
// loaded): run with --mitm. P674's Load runs `pkexec` from PATH: put the
// lab's stand-in first on PATH (it logs, waits 3 s and exits 126), never the
// real one. P674 refuses with a failed check, clicking nothing, unless this is
// the lab (LAB_DIR, XDG_RUNTIME_DIR inside it) and pkexec on PATH resolves
// inside LAB_DIR or ~/videorc-lab/lab-tools, or is VIDEORC_LAB_PKEXEC_STANDIN
// (scripts/lib/linux-headless-lab-guard.mjs).
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/captions-camera.mjs --out <dir>
//
// Every check reads the window's accessibility tree.

import { labPkexecProblem } from '../../lib/linux-headless-lab-guard.mjs'
import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const find = (tree, test) => collectNodes(tree).find(test)
const named = (tree, label) => find(tree, (n) => n.label === label)
/** A labelled node of the raw tree with its bounds (collectNodes keeps none). */
function withBounds(tree, label) {
  let found = null
  const walk = (node) => {
    if (!node || found) return
    if (node.label === label) found = node
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree?.tree ?? tree)
  return found
}
const sleepMs = (ms) => new Promise((done) => setTimeout(done, ms))
/** The reader's tree: its first frame takes a few seconds to reach the driver. */
async function readerTree(ui) {
  for (let i = 0; ; i += 1) {
    try {
      return await ui.tree({ window: 'captions' })
    } catch (error) {
      if (i >= 10 || !/did not arrive/.test(String(error?.message))) throw error
      await sleepMs(800)
    }
  }
}
/** Opens Output fresh (another page first), so it re-reads the camera's status. */
async function openOutput(ui, sleep) {
  await ui.openTab('studio')
  await sleep(500)
  await ui.openTab('recording')
  await sleep(1500)
}

const ok = (payload) => ({ ok: true, payload })
const line = (seq, text, kind = 'final', session = 'lab-captions') => ({
  event: 'captions.update',
  payload: { sessionClientId: session, seq, kind, text }
})
// Each scenario starts from an empty feed.
const CLEARED = { event: 'captions.cleared', payload: {}, settleMs: 300 }
// Captions on Linux stop themselves outside a room (captions_preflight): the
// stop is answered so the pushed state stays.
const HOLD_STATE = { rpc: { 'captions.stop': ok({}) } }
const status = (payload) => ({ event: 'captions.status', payload, settleMs: 300 })

const camera = (payload) => ({ on: true, available: true, ...payload })

export const launch = {
  // P638: the allowance the page reads when it opens.
  initOverrides: { 'captions.status.get': ok({ state: 'idle', remainingSeconds: 74040 }) }
}

export const scenarios = [
  {
    id: 'p638-allowance',
    rows: [{ row: 'P638', title: 'Allowance row', verb: 'force-state' }],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('captions')
      await sleep(1200)
      const row = find(await ui.tree(), (n) => /^Allowance/.test(n.label ?? ''))
      return {
        checks: [
          check(
            'P638',
            row?.label === 'Allowance, 1,234 min left this month',
            `74,040 s left: ${said(row)}`
          )
        ]
      }
    }
  },
  {
    id: 'p642-live-strip',
    rows: [{ row: 'P642', title: 'Live strip ("Listening…" / lines)', verb: 'force-state' }],
    setup: [HOLD_STATE, status({ state: 'listening', desiredEnabled: true })],
    act: async (_h, { ui, sleep, mitm }) => {
      await ui.openTab('captions')
      await sleep(1000)
      // Listening with no line yet: the strip says so.
      const listening = named(await ui.tree(), 'Listening…')
      for (const step of [
        line(1, 'Welcome back to the stream.'),
        line(2, 'Today we build a tiny synth.'),
        line(3, 'First, the oscillator.'),
        line(4, 'It runs at four hundred forty', 'partial')
      ]) {
        await mitm.push(step.event, step.payload)
        await sleep(200)
      }
      await sleep(600)
      const tree = await ui.tree()
      const lines = [
        'Today we build a tiny synth.',
        'First, the oscillator.',
        'It runs at four hundred forty'
      ].map((text) => named(tree, text))
      const oldest = named(tree, 'Welcome back to the stream.')
      const announced = find(
        tree,
        (n) => n.role === 'status' && /First, the oscillator\./.test(n.label ?? '')
      )
      return {
        checks: [
          check(
            'P642',
            listening && lines.every(Boolean) && !oldest && announced,
            `${said(listening)}; last three lines ${lines.map(said).join(', ')}; oldest ${oldest ? 'still shown' : 'gone'}; newest final announced: ${said(announced)}`
          )
        ]
      }
    }
  },
  {
    id: 'p648-reader-notice',
    window: 'captions',
    rows: [
      { row: 'P648', title: 'Reader notice line (status, alert on failure)', verb: 'force-state' }
    ],
    setup: [
      HOLD_STATE,
      CLEARED,
      status({ state: 'idle' }),
      { command: 'captions-window-open', settleMs: 1500 }
    ],
    act: async (_h, { ui, sleep, mitm }) => {
      const read = async () =>
        find(await readerTree(ui), (n) => /(^|::)captions-reader-notice$/.test(n.id))
      const off = await read()
      await mitm.push('captions.status', { state: 'starting', desiredEnabled: true })
      await sleep(600)
      const starting = await read()
      await mitm.push('captions.status', {
        state: 'error',
        message: 'The captions service hung up.'
      })
      await sleep(600)
      const failed = await read()
      return {
        checks: [
          check(
            'P648',
            off?.role === 'status' &&
              off.label ===
                'Live captions are off. Turn them on in Captions, then record or go live.' &&
              starting?.label === 'Starting captions…' &&
              failed?.role === 'alert' &&
              failed.label === 'The captions service hung up.',
            `idle: ${said(off)}; starting: ${said(starting)}; error: ${said(failed)}`
          )
        ]
      }
    },
    cleanup: [{ command: 'captions-window-close' }]
  },
  {
    id: 'p649-reader-feed',
    window: 'captions',
    rows: [
      { row: 'P649', title: 'Reader feed (last 8 lines, newest larger)', verb: 'force-state' }
    ],
    setup: [
      HOLD_STATE,
      status({ state: 'listening', desiredEnabled: true }),
      CLEARED,
      ...Array.from({ length: 10 }, (_, i) =>
        line(i + 1, `Caption line ${i + 1}.`, 'final', 'lab-feed')
      ),
      { command: 'captions-window-open', settleMs: 1500 }
    ],
    act: async (_h, { ui }) => {
      const tree = await readerTree(ui)
      const shown = Array.from({ length: 10 }, (_, i) => named(tree, `Caption line ${i + 1}.`))
      const kept = shown.slice(2).every(Boolean) && !shown[0] && !shown[1]
      const newest = withBounds(tree, 'Caption line 10.')?.bounds?.height ?? 0
      const older = withBounds(tree, 'Caption line 9.')?.bounds?.height ?? 0
      const announced = find(
        tree,
        (n) => n.role === 'status' && n.label === 'Final caption: Caption line 10.'
      )
      return {
        checks: [
          check(
            'P649',
            kept && newest > older && announced,
            `ten finals pushed: lines 3–10 shown ${kept ? 'yes' : 'no'} (1–2 ${shown[0] || shown[1] ? 'still shown' : 'gone'}); newest ${newest.toFixed(0)} px tall vs ${older.toFixed(0)} px; ${said(announced)}`
          )
        ]
      }
    },
    cleanup: [{ command: 'captions-window-close' }]
  },
  {
    id: 'p650-reader-alignment-size',
    window: 'captions',
    rows: [
      { row: 'P650', title: 'Reader top/bottom alignment and text size', verb: 'force-state' }
    ],
    setup: [
      HOLD_STATE,
      status({ state: 'listening', desiredEnabled: true }),
      CLEARED,
      line(1, 'Older caption.', 'final', 'lab-align'),
      line(2, 'Newest caption.', 'final', 'lab-align'),
      { command: 'captions-window-open', settleMs: 1500 }
    ],
    act: async (_h, { ui, sleep, command }) => {
      const at = async (position, textSize) => {
        await command('studio-capture-configure', { config: { captions: { position, textSize } } })
        await sleep(900)
        const tree = await readerTree(ui)
        const node = withBounds(tree, 'Newest caption.')
        const state = await command('captions-window-state')
        const win = { y: 0, height: state?.contentBounds?.height ?? 0 }
        return { node, win, b: node?.bounds }
      }
      const top = await at('top', 's')
      const bottom = await at('bottom', 'l')
      const mid = (r) => (r.b ? r.b.y + r.b.height / 2 - (r.win?.y ?? 0) : null)
      const half = (bottom.win?.height ?? top.win?.height ?? 0) / 2
      const pass =
        top.b && bottom.b && mid(top) < half && mid(bottom) > half && bottom.b.height > top.b.height
      return {
        checks: [
          check(
            'P650',
            pass,
            `top + small: newest line at y ${mid(top)?.toFixed(0)} of ${(half * 2).toFixed(0)}, ${top.b?.height?.toFixed(0)} px tall; bottom + large: y ${mid(bottom)?.toFixed(0)}, ${bottom.b?.height?.toFixed(0)} px tall`
          )
        ]
      }
    },
    cleanup: [
      {
        command: 'studio-capture-configure',
        params: { config: { captions: { position: 'bottom', textSize: 'm' } } }
      },
      { command: 'captions-window-close' }
    ]
  },
  {
    id: 'p671-camera-status-line',
    rows: [{ row: 'P671', title: 'Videorc Camera status line', verb: 'force-state' }],
    setup: [
      { rpc: { 'virtualCamera.status': ok(camera({ state: 'ready', platformStep: 'ready' })) } }
    ],
    act: async (_h, { ui, sleep, mitm }) => {
      await openOutput(ui, sleep)
      const words = []
      const read = async () => {
        const tree = await ui.tree()
        return find(
          tree,
          (n) =>
            /Videorc Camera|choose Videorc Camera|In use by|Stopped\.|password/.test(
              n.label ?? ''
            ) &&
            n.role === 'label' &&
            !/^Videorc Camera$/.test(n.label)
        )
      }
      const ready = await read()
      words.push(said(ready))
      await mitm.push('virtualCamera.changed', camera({ state: 'streaming', viewers: 2 }))
      await sleep(700)
      const inUse = find(await ui.tree(), (n) => n.label === 'In use by 2 apps')
      await mitm.push(
        'virtualCamera.changed',
        camera({ state: 'needs-approval', platformStep: 'needs-approval' })
      )
      await sleep(700)
      const waiting = find(await ui.tree(), (n) => n.label === 'Waiting for your password…')
      await mitm.push(
        'virtualCamera.changed',
        camera({ state: 'unavailable', message: 'The module went away.' })
      )
      await sleep(700)
      const stopped = find(await ui.tree(), (n) =>
        /^Stopped\. The module went away\.$/.test(n.label ?? '')
      )
      // Back to ready for the shots.
      await mitm.push('virtualCamera.changed', camera({ state: 'ready', platformStep: 'ready' }))
      await sleep(700)
      return {
        checks: [
          check(
            'P671',
            ready?.label === 'Ready · choose Videorc Camera in the other app' &&
              inUse &&
              waiting &&
              stopped,
            `ready: ${words[0]}; streaming: ${said(inUse)}; needs approval: ${said(waiting)}; unavailable: ${said(stopped)}`
          )
        ]
      }
    }
  },
  {
    id: 'p674-load-module',
    rows: [
      {
        row: 'P674',
        title: 'Load module ("Loading…") + install command with Copy / Copied',
        verb: 'click'
      }
    ],
    setup: [
      {
        rpc: {
          'virtualCamera.status': ok(
            camera({
              state: 'needs-setup',
              platformStep: 'needs-setup',
              message: 'sudo pacman -S v4l2loopback-dkms'
            })
          )
        }
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      // Load module runs `pkexec` from PATH: the real one asks polkit for
      // root to load a kernel module. Fail closed: no click unless this is
      // the lab and its pkexec is the stand-in.
      const refused = labPkexecProblem(process.env)
      if (refused) {
        return { checks: [check('P674', false, `refused, nothing clicked: ${refused}`)] }
      }
      await openOutput(ui, sleep)
      let tree = await ui.tree()
      const load = named(tree, 'Load module')
      const commandLine = named(tree, 'sudo pacman -S v4l2loopback-dkms')
      await command('ui-click', { label: 'Copy', role: 'button' })
      await sleep(300)
      const copied = named(await ui.tree(), 'Copied')
      await command('ui-click', { label: 'Load module', role: 'button' })
      await sleep(800)
      tree = await ui.tree()
      const loading = named(tree, 'Loading…')
      // The stand-in exits 126 after 3 s: the cancelled words come back.
      await sleep(3500)
      const cancelled = find(await ui.tree(), (n) => /Loading was cancelled/.test(n.label ?? ''))
      return {
        checks: [
          check(
            'P674',
            load?.role === 'button' && commandLine && copied && loading && cancelled,
            `${said(load)}; command ${said(commandLine)}; after Copy ${said(copied)}; after Load ${said(loading)}; pkexec exit 126: ${said(cancelled)}`
          )
        ]
      }
    }
  },
  {
    id: 'p675-camera-error-line',
    rows: [{ row: 'P675', title: 'Videorc Camera error line', verb: 'click' }],
    setup: [
      {
        rpc: {
          'virtualCamera.status': ok({ on: false, available: true, state: 'off' }),
          'virtualCamera.set': {
            ok: false,
            error: { code: 'lab-error', message: 'The camera could not start (lab).' }
          }
        }
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await openOutput(ui, sleep)
      const first = await ui.tree()
      const before = named(first, 'The camera could not start (lab).')
      const switchBefore = find(first, (n) => n.role === 'switch' && n.label === 'Videorc Camera')
      await command('ui-click', { label: 'Videorc Camera', role: 'switch' })
      let error = null
      for (let i = 0; i < 12 && !error; i += 1) {
        await sleep(500)
        error = find(
          await ui.tree(),
          (n) => n.role === 'alert' && n.label === 'The camera could not start (lab).'
        )
      }
      const switchAfter = find(
        await ui.tree(),
        (n) => n.role === 'switch' && n.label === 'Videorc Camera'
      )
      return {
        checks: [
          check(
            'P675',
            !before && error && switchAfter?.enabled,
            `before: ${before ? 'shown' : 'none'}, switch ${switchBefore?.enabled ? 'enabled' : 'disabled'}; after the switch fails: ${said(error)}; switch ${switchAfter?.enabled ? 'enabled again' : 'still busy'}`
          )
        ]
      }
    }
  }
]
