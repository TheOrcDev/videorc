// Linux proof of the Show stage lines (plan 260, Linux switch): the room's
// looks come from the harness-only `gallery-seed-show-stage` fixture (no
// LiveKit, no cloud, no account), a takeover from a pushed backend event.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --mitm --scenarios scripts/fixtures/linux-input/show-stage.mjs --out <dir>
//
// Every check reads the window's accessibility tree. Fake data only.

import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { deflateSync } from 'node:zlib'

import { collectNodes } from '../../lib/parity-proof.mjs'

const nodes = (tree) => collectNodes(tree)
const find = (tree, test) => nodes(tree).find(test)
const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const idIs = (id) => (node) => String(node.id ?? '').includes(id)

/** A plain PNG (one colour) without an image library: the takeover's picture. */
function solidPng(width, height, [r, g, b]) {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1
    return c >>> 0
  })
  const crc = (buf) => {
    let c = 0xffffffff
    for (const byte of buf) c = crcTable[(c ^ byte) & 0xff] ^ (c >>> 8)
    return (c ^ 0xffffffff) >>> 0
  }
  const chunk = (type, data) => {
    const length = Buffer.alloc(4)
    length.writeUInt32BE(data.length)
    const body = Buffer.concat([Buffer.from(type), data])
    const sum = Buffer.alloc(4)
    sum.writeUInt32BE(crc(body))
    return Buffer.concat([length, body, sum])
  }
  const header = Buffer.alloc(13)
  header.writeUInt32BE(width, 0)
  header.writeUInt32BE(height, 4)
  header.set([8, 2, 0, 0, 0], 8)
  const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(width * 3)])
  for (let x = 0; x < width; x++) row.set([r, g, b], 1 + x * 3)
  const raw = Buffer.concat(Array.from({ length: height }, () => row))
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', header),
    chunk('IDAT', deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0))
  ])
}

let takeoverPath = null

/** The takeover's picture, in the profile (the app reads an absolute path). */
export function setup({ profileDir }) {
  takeoverPath = join(profileDir, 'harness-takeover.png')
  writeFileSync(takeoverPath, solidPng(640, 360, [196, 64, 160]))
}

const seed = (kind) => ({ command: 'gallery-seed-show-stage', params: { kind }, settleMs: 2500 })
const unseed = [{ command: 'gallery-seed-show-stage', params: { kind: 'none' } }]

async function onStudio(ui, sleep) {
  await ui.openTab('studio')
  await sleep(500)
}

export const scenarios = [
  {
    id: 'p362-joining',
    rows: [{ row: 'P362', title: '"Joining the room…" pill', verb: 'force-state' }],
    setup: [seed('joining')],
    act: async (_h, { ui, sleep }) => {
      await onStudio(ui, sleep)
      const pill = find(await ui.tree(), idIs('show-stage-joining-status'))
      return {
        checks: [
          check(
            'P362',
            pill?.role === 'status' && pill.label === 'Joining the room…',
            `host connecting: ${said(pill)}`
          )
        ]
      }
    },
    cleanup: unseed
  },
  {
    id: 'p362-reconnecting',
    rows: [{ row: 'P362', title: '"Reconnecting…" pill', verb: 'force-state' }],
    setup: [seed('reconnecting')],
    act: async (_h, { ui, sleep }) => {
      await onStudio(ui, sleep)
      const pill = find(await ui.tree(), idIs('show-stage-joining-status'))
      return {
        checks: [
          check(
            'P362',
            pill?.role === 'status' && pill.label === 'Reconnecting…',
            `host reconnecting: ${said(pill)}`
          )
        ]
      }
    },
    cleanup: unseed
  },
  {
    id: 'p363-no-picture',
    rows: [
      { row: 'P363', title: 'Tile state "No picture yet"', verb: 'force-state' },
      { row: 'P370', title: 'Layout reasons line', verb: 'force-state' },
      { row: 'P372', title: 'Screens empty text', verb: 'force-state' }
    ],
    setup: [seed('open')],
    act: async (_h, { ui, sleep }) => {
      await onStudio(ui, sleep)
      const tree = await ui.tree()
      const waiting = nodes(tree).filter(idIs('tile-waiting-'))
      const reasons = find(tree, (n) => /^Solo shows one person\./.test(n.label ?? ''))
      const empty = find(
        tree,
        (n) =>
          n.label ===
          'Nobody is sharing a screen. A guest can share theirs once you allow it on their row.'
      )
      return {
        checks: [
          check(
            'P363',
            waiting.length === 2 && waiting.every((n) => n.label === 'No picture yet'),
            `stage tiles without a frame: ${waiting.map(said).join(', ') || 'none'}`
          ),
          check('P370', reasons, `layout reasons: ${said(reasons)}`),
          check('P372', empty, `Screens, nobody sharing: ${said(empty)}`)
        ]
      }
    },
    cleanup: unseed
  },
  {
    id: 'p363-waiting-screen',
    rows: [{ row: 'P363', title: 'Tile state "Waiting for the screen"', verb: 'force-state' }],
    setup: [seed('screens')],
    act: async (_h, { ui, sleep }) => {
      await onStudio(ui, sleep)
      const screen = find(await ui.tree(), (n) => /^tile-waiting-.*-Screen$/.test(n.id ?? ''))
      return {
        checks: [
          check(
            'P363',
            screen?.label === 'Waiting for the screen',
            `the host's screen tile, no frame yet: ${said(screen)}`
          )
        ]
      }
    },
    cleanup: unseed
  },
  {
    id: 'p363-back-in-a-moment',
    rows: [{ row: 'P363', title: 'Tile state "Back in a moment"', verb: 'force-state' }],
    setup: [seed('away')],
    act: async (_h, { ui, sleep }) => {
      await onStudio(ui, sleep)
      const away = find(await ui.tree(), idIs('tile-away-g_ada'))
      return {
        checks: [
          check(
            'P363',
            away?.label === 'Back in a moment',
            `Ada's camera stopped sending: ${said(away)}`
          )
        ]
      }
    },
    cleanup: unseed
  },
  {
    // P376 is n/a on Linux: the backend always lists the two portal entries
    // (unavailable when no portal answers, as in the lab), so the list is
    // never empty. This state proves that reason.
    id: 'p376-linux-never-empty',
    rows: [
      {
        row: 'P376',
        title: 'n/a on Linux: the share list always holds the portal entries',
        verb: 'click'
      }
    ],
    setup: [seed('open')],
    act: async (_h, { ui, sleep }) => {
      await onStudio(ui, sleep)
      await ui.click({ id: 'show-stage-share' })
      await sleep(2500)
      const tree = await ui.tree()
      const empty = find(tree, idIs('no-screens-to-share'))
      const dialog = find(tree, (n) => n.role === 'dialog' && /Share a screen/.test(n.label ?? ''))
      const portal = nodes(tree)
        .filter((n) => n.role === 'button' && /^(Screen|Window) \(portal\)$/.test(n.label ?? ''))
        .map((n) => n.label)
      return {
        checks: [
          check(
            'P376',
            dialog && portal.length === 2 && !empty,
            `Share screen… with no portal in the lab: ${said(dialog)} lists [${portal.join(', ')}]; empty line ${said(empty)}`
          )
        ]
      }
    },
    cleanup: [{ command: 'ui-key', params: { key: 'Escape' } }, ...unseed]
  },
  {
    id: 'p391-program-overlays',
    rows: [
      { row: 'P391', title: 'Graphics/avatar overlays + failure text', verb: 'force-state' },
      { row: 'P392', title: 'Reason/status lines', verb: 'force-state' },
      { row: 'P393', title: 'Opt-in chips', verb: 'force-state' }
    ],
    setup: [seed('program')],
    act: async (_h, { ui, sleep }) => {
      await onStudio(ui, sleep)
      const tree = await ui.tree()
      const graphics = find(tree, idIs('show-stage-program-graphics'))
      const avatar = find(
        tree,
        (n) => n.id === 'show-stage-avatar' || /show-stage-avatar$/.test(n.id ?? '')
      )
      const avatarReason = find(tree, idIs('show-stage-avatar-reason'))
      const scene = find(tree, idIs('show-stage-scene-status'))
      const chips = find(tree, idIs('show-stage-program-opt-ins'))
      const chipWords = nodes(tree)
        .filter((n) => /^text:(Avatar|Graphics) (on|off)$/.test(n.id ?? ''))
        .map((n) => n.label)
      return {
        checks: [
          check(
            'P391',
            /^Graphics on the program preview: \d+$/.test(graphics?.label ?? '') &&
              avatar &&
              /couldn.t be drawn/.test(avatarReason?.label ?? ''),
            `${said(graphics)}; ${said(avatar)}; failure ${said(avatarReason)}`
          ),
          check(
            'P392',
            avatarReason?.role === 'status' && scene?.role === 'status',
            `${said(avatarReason)}; ${said(scene)}`
          ),
          check(
            'P393',
            chips?.role === 'button' &&
              /Open Guests$/.test(chips.label) &&
              chipWords.includes('Avatar on') &&
              chipWords.includes('Graphics on'),
            `${said(chips)} with chips [${chipWords.join(', ')}]`
          )
        ]
      }
    }
  },
  {
    id: 'p393-opt-ins-open-guests',
    rows: [{ row: 'P393', title: 'Opt-in chips → Guests', verb: 'click' }],
    act: async (_h, { ui, sleep }) => {
      await ui.click({ id: 'show-stage-program-opt-ins' })
      await sleep(1000)
      const title = String((await ui.tree())?.label ?? '')
      return {
        checks: [check('P393', /^Guests /.test(title), `after the chips' click: "${title}"`)]
      }
    },
    cleanup: unseed
  },
  {
    id: 'p387-takeover-muted',
    rows: [
      { row: 'P387', title: 'Takeover muted badge', verb: 'force-state' },
      { row: 'P391', title: 'Takeover picture on the program', verb: 'force-state' }
    ],
    setup: [seed('program')],
    act: async (h, { ui, sleep }) => {
      await onStudio(ui, sleep)
      await h.force({
        event: 'screens.active.changed',
        payload: { id: 'harness-takeover', imagePath: takeoverPath },
        settleMs: 1500
      })
      const tree = await ui.tree()
      const badge = find(tree, idIs('show-stage-program-muted'))
      const picture = find(tree, idIs('show-stage-program-takeover'))
      return {
        checks: [
          check(
            'P387',
            badge?.role === 'status' && /^Muted for takeover\. /.test(badge.label),
            `takeover on air: ${said(badge)}`
          ),
          check(
            'P391',
            picture?.label === 'Takeover on the program',
            `takeover picture: ${said(picture)}`
          )
        ]
      }
    },
    cleanup: [{ event: 'screens.active.changed', payload: null }, ...unseed]
  }
]
