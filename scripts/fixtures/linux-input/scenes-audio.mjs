// Linux proof of Studio Scenes, the Scene page and Studio audio lines (plan
// 260, Linux switch): P284 and P506 the slow-switch status line (Studio and
// the Scene page), P292 a cut scene name's tooltip, P293 and P463 a scene
// that can't go on (its app isn't open) and its reason, P202 the mute
// shortcut's keys chip and P208 "Level unavailable" while a session runs
// without levels. Fixture scenes and a fake session only. Slow switches are
// held through backend-mitm: run with --mitm, and the fixture camera.
//
//   VIDEORC_FIXTURE_CAMERA=$PWD/scripts/fixtures/camera-background \
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/scenes-audio.mjs --out <dir>
//
// Every check reads the window's accessibility tree. The lab can switch to
// Camera only alone (no screen), so P506 needs an app P284 has not already
// switched (`--only p506-scene-page-switch-status`), and P208 an app without
// the fixture camera (`--only p208-level-unavailable`).

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) =>
  node
    ? `${node.role} "${node.label}"${node.description ? ` (${node.description})` : ''}`
    : 'no node'
const find = (tree, test) => collectNodes(tree).find(test)
const byId = (tree, id) => find(tree, (n) => n.id === id || n.id.endsWith(`::${id}`))
const AT = '2026-12-05T10:00:00Z'

function scene(id, name, shows) {
  return {
    id,
    name,
    createdAt: AT,
    updatedAt: AT,
    shows,
    layouts: {
      horizontal: { layoutPreset: 'screen-only' },
      vertical: { layoutPreset: 'vertical-screen-only' }
    }
  }
}
const BUILT_IN_DISPLAY = { kind: 'display', screenId: '', screenName: 'Built-in Display' }
const LONG_NAME = 'Quarterly planning walkthrough with the whole team and every slide'
const insert = (scenes) => ({ command: 'studio-scene-insert', params: { scenes }, settleMs: 900 })
const remove = (...ids) => ids.map((id) => ({ command: 'studio-scene-delete', params: { id } }))

/** Hovers `selector` and waits for a tooltip; answers its words or null. */
async function tooltipOf(h, selector) {
  const tip = await h.hoverTooltip(selector, { timeoutMs: 4000 })
  return tip.shown ? tip.text : null
}

// A slow switch: the compositor's answer and the scene's apply come 10 s
// late, so the switch sits in "Getting ready…".
const HOLD_SWITCH = {
  rpc: {
    'compositor.status': { delayMs: 10000 },
    'scene.layout.apply_preview': { delayMs: 10000 },
    'scene.layout.apply_live': { delayMs: 10000 }
  }
}

// The fixture camera (VIDEORC_FIXTURE_CAMERA, debug builds only): the lab has
// no screen or camera, and a layout whose source is missing is refused
// before it switches.
const FIXTURE_CAMERA = { command: 'select-camera-device', params: {}, settleMs: 2500 }
// The held switch runs out before the next scenario starts.
const LET_SWITCH_END = [{ clear: true, settleMs: 11000 }]

/** Clicks without waiting for the switch to finish (it is held). */
function clickLater(command, params) {
  const answer = { value: 'pending' }
  command('ui-click', params, 30_000).then(
    (value) => (answer.value = JSON.stringify(value).slice(0, 160)),
    (error) => (answer.value = `error: ${String(error.message).slice(0, 160)}`)
  )
  return answer
}

export const scenarios = [
  {
    id: 'p284-studio-switch-status',
    rows: [{ row: 'P284', title: 'Studio Scenes: switch status line', verb: 'force-state' }],
    setup: [FIXTURE_CAMERA, HOLD_SWITCH],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('studio')
      await sleep(1200)
      const target = { label: 'Camera only' }
      // A layout switch (the lab has no screen, so a saved scene's strict
      // source check refuses it before it is sent); its apply is held 10 s.
      const clicked = { value: 'layout camera-only' }
      command('studio-scene-layout', { patch: { layoutPreset: 'camera-only' } }, 30_000).catch(
        () => {}
      )
      let line = null
      for (let i = 0; i < 16 && !line; i += 1) {
        await sleep(400)
        line = byId(await ui.tree(), 'scene-switch-status')
      }
      return {
        checks: [
          check(
            'P284',
            line?.role === 'status' && line.label.startsWith(`${target.label} · `),
            `switching to ${target.label}, held: ${said(line)} (click: ${clicked.value})`
          )
        ]
      }
    },
    cleanup: LET_SWITCH_END
  },
  {
    id: 'p506-scene-page-switch-status',
    rows: [{ row: 'P506', title: 'Scene page Layout: switch status line', verb: 'click' }],
    setup: [FIXTURE_CAMERA, HOLD_SWITCH],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('layout')
      await sleep(1500)
      const target = { label: 'Camera only' }
      // The Layout section's preset, pressed as a person does; its apply is
      // held 10 s.
      const clicked = clickLater(command, { label: 'Camera only', role: 'radio-button' })
      let line = null
      for (let i = 0; i < 16 && !line; i += 1) {
        await sleep(400)
        line = byId(await ui.tree(), 'scene-switch-status')
      }
      return {
        checks: [
          check(
            'P506',
            line?.role === 'status' && line.label.includes(' · '),
            `switching to ${target?.label}, held: ${said(line)} (click: ${clicked.value})`
          )
        ]
      }
    },
    cleanup: LET_SWITCH_END
  },
  {
    id: 'p292-cut-name-tooltip',
    rows: [{ row: 'P292', title: 'Scene card: truncation tooltip', verb: 'hover' }],
    setup: [insert([scene('lab-long', LONG_NAME, BUILT_IN_DISPLAY)])],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(1500)
      const tip = await tooltipOf(h, { name: LONG_NAME, role: 'button' })
      return {
        checks: [
          check(
            'P292',
            tip && tip.startsWith(LONG_NAME),
            `hovering the cut card: tooltip ${tip ? `"${tip}"` : 'none'}`
          )
        ]
      }
    },
    restore: async (h) => {
      await h.hoverTooltip({ name: LONG_NAME, role: 'button' }, { timeoutMs: 3000 })
    },
    cleanup: remove('lab-long')
  },
  {
    id: 'p293-p463-app-not-open',
    rows: [
      { row: 'P293', title: 'Scene card: disabled reason tooltip', verb: 'hover' },
      { row: 'P463', title: 'Scene list: disabled-row tooltip', verb: 'hover' }
    ],
    setup: [
      insert([
        scene('lab-figma', 'Figma', {
          kind: 'app',
          bundleId: 'com.figma.Desktop',
          name: 'Figma',
          follows: false
        })
      ])
    ],
    act: async (h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(1500)
      const card = await tooltipOf(h, { name: 'Figma', role: 'button' })
      await ui.openTab('layout')
      await sleep(1500)
      const row = await tooltipOf(h, { name: 'Figma', role: 'list-item' })
      return {
        checks: [
          check(
            'P293',
            card === 'Figma isn’t open' || card === "Figma isn't open",
            `Studio card: tooltip ${card ? `"${card}"` : 'none'}`
          ),
          check(
            'P463',
            row === 'Figma isn’t open' || row === "Figma isn't open",
            `Scene page row: tooltip ${row ? `"${row}"` : 'none'}`
          )
        ]
      }
    },
    restore: async (h) => {
      await h.hoverTooltip({ name: 'Figma', role: 'list-item' }, { timeoutMs: 3000 })
    },
    cleanup: remove('lab-figma')
  },
  {
    id: 'p202-mute-shortcut-chip',
    rows: [{ row: 'P202', title: 'Mute shortcut keys chip', verb: 'force-state' }],
    setup: [
      {
        command: 'studio-put-setting',
        params: { key: 'globalShortcuts', value: { micToggle: 'Control+Alt+M' } },
        settleMs: 800
      }
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(1200)
      const chip = find(await ui.tree(), (n) => n.label === 'Ctrl+Alt+M')
      return { checks: [check('P202', chip, `micToggle Control+Alt+M: ${said(chip)}`)] }
    },
    cleanup: [{ command: 'studio-put-setting', params: { key: 'globalShortcuts', value: {} } }]
  },
  {
    id: 'p208-level-unavailable',
    rows: [{ row: 'P208', title: 'Session level unavailable line', verb: 'force-state' }],
    setup: [
      {
        command: 'studio-capture-configure',
        params: {
          config: { sources: { microphoneId: 'microphone:linux-pulse:6c61622d6e6f2d6d6963' } }
        },
        settleMs: 600
      },
      {
        command: 'os-integration-parity-seed',
        params: { liveSessionStopTest: true },
        settleMs: 2500
      }
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('studio')
      await sleep(1500)
      const line = find(
        await ui.tree(),
        (n) =>
          n.label === 'Level unavailable. The meter shows only what your recording and stream hear.'
      )
      return { checks: [check('P208', line, `a session with no audio levels: ${said(line)}`)] }
    },
    cleanup: [{ command: 'os-integration-parity-seed', params: { liveSessionStopTest: false } }]
  }
]
