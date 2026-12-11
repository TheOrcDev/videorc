// Linux proof of Destinations and Guests lines (plan 260, Linux switch):
// P686 the failure banner's End livestream, P722 a vertical twin's shared
// account line, P752 YouTube's Made for kids switch, P765 the stream quality
// hint, P766 the compatibility warning, P912 the room's limits line and
// P918 a guest's weak connection. Fake destinations, a fake session and the
// gallery's fake room only: no account, no key, no network. Room states and
// target health are pushed through backend-mitm: run with --mitm.
//
//   videorc-lab -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/destinations-guests.mjs --out <dir>
//
// Every check reads the window's accessibility tree.

import { collectNodes } from '../../lib/parity-proof.mjs'

const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')
const find = (tree, test) => collectNodes(tree).find(test)
const named = (tree, label) => find(tree, (n) => n.label === label)
const NOW = '2026-12-05T10:00:00Z'

function target(id, platform, label, extra = {}) {
  return {
    id,
    platform,
    label,
    enabled: true,
    serverUrl: 'rtmp://127.0.0.1:1/live',
    urlMode: 'server-and-key',
    streamKeyPresent: true,
    authMode: 'manual-rtmp',
    outputOrientation: 'horizontal',
    createdAt: NOW,
    updatedAt: NOW,
    ...extra
  }
}
const configure = (config, settleMs = 1000) => ({
  command: 'studio-capture-configure',
  params: { config },
  settleMs
})
const streaming = (targets) => ({
  streamEnabled: true,
  streaming: { enabled: true, mode: 'multi', targets, enabledTargetIds: targets.map((t) => t.id) }
})
const NO_TARGETS = configure({ streaming: { targets: [], enabledTargetIds: [] } }, 500)

// The gallery's open room (crates/videorc-app-core/src/studio/gallery_show_stage.rs),
// pushed as `cloud.state` so one participant can be changed.
const HOST = 'host:sh_gallery_show_stage'
function participant(identity, name, role, extra = {}) {
  return {
    identity,
    name,
    role,
    onStage: true,
    video: true,
    audio: true,
    muted: false,
    screen: false,
    quality: 'good',
    sinceMs: 1000,
    away: false,
    ...extra
  }
}
export function openRoomStatus({ quality = {}, hostShape = 'rounded' } = {}) {
  return {
    phase: 'live',
    entitled: true,
    plan: 'max',
    connected: true,
    show: { id: 'sh_gallery_show_stage', nodeId: 'node_gallery', kind: 'talk' },
    room: {
      phase: 'open',
      doorOpen: true,
      inviteUrl: 'https://videorc.com/guest/galleryShowStage',
      platforms: ['youtube', 'twitch'],
      guests: [
        {
          guestId: 'g_ada',
          name: 'Ada',
          joinedAt: '2026-11-25T12:00:00Z',
          muted: false,
          screenShareAllowed: false
        },
        {
          guestId: 'g_grace',
          name: 'Grace',
          joinedAt: '2026-11-25T12:01:00Z',
          muted: true,
          screenShareAllowed: true
        }
      ],
      participants: [
        participant(HOST, 'You', 'host', { quality: quality[HOST] ?? 'excellent' }),
        participant('g_ada', 'Ada', 'guest', { quality: quality.g_ada ?? 'good', sinceMs: 2000 }),
        participant('g_grace', 'Grace', 'guest', {
          onStage: false,
          video: false,
          muted: true,
          quality: quality.g_grace ?? 'good',
          sinceMs: 3000
        })
      ],
      stage: { layout: 'side-by-side', onStage: [HOST, 'g_ada'], hostShape },
      connected: true,
      client: 'connected',
      limits: { guestsOnStage: 5, roomSize: 10, recordingRetentionDays: 30 },
      stageSet: true,
      live: false
    }
  }
}

export const scenarios = [
  {
    id: 'p686-failure-banner-end-livestream',
    rows: [{ row: 'P686', title: '"End livestream" in the failure banner', verb: 'click' }],
    setup: [
      configure(streaming([target('yt', 'youtube', 'YouTube')])),
      {
        command: 'os-integration-parity-seed',
        params: { liveSessionStopTest: true },
        settleMs: 800
      },
      {
        event: 'stream.targets',
        payload: {
          sessionId: 'smoke-live-session',
          targets: [
            {
              targetId: 'yt',
              label: 'YouTube',
              state: 'failed',
              message: 'The ingest refused the stream (lab).'
            }
          ]
        },
        settleMs: 800
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('live')
      await sleep(1200)
      const tree = await ui.tree()
      const banner = find(
        tree,
        (n) => n.role === 'alert' && n.label === 'Some destinations aren’t on air'
      )
      const end = named(tree, 'End livestream')
      await command('ui-click', { label: 'End livestream', role: 'button' })
      await sleep(900)
      const dialog = find(await ui.tree(), (n) => n.label === 'End livestream?')
      return {
        checks: [
          check(
            'P686',
            banner && end?.role === 'button' && dialog,
            `a failed target while live: ${said(banner)} with ${said(end)}; after End livestream: ${said(dialog)}`
          )
        ]
      }
    },
    restore: async (_h, { ui, sleep, command }) => {
      if (!find(await ui.tree(), (n) => n.label === 'End livestream?')) {
        await command('ui-click', { label: 'End livestream', role: 'button' }).catch(() => {})
        await sleep(700)
      }
    },
    cleanup: [
      {
        command: 'os-integration-parity-seed',
        params: { liveSessionStopTest: false },
        settleMs: 500
      },
      NO_TARGETS
    ]
  },
  {
    id: 'p722-shared-account-line',
    rows: [{ row: 'P722', title: '"Same account and channel as {label}."', verb: 'click' }],
    setup: [
      configure(
        streaming([
          target('yt', 'youtube', 'YouTube', {
            authMode: 'oauth',
            streamKeyPresent: false,
            serverUrl: ''
          }),
          target('yt-v', 'youtube', 'YouTube Vertical', {
            authMode: 'oauth',
            streamKeyPresent: false,
            serverUrl: '',
            outputOrientation: 'vertical'
          })
        ])
      ),
      {
        command: 'studio-destinations-parity-seed',
        // The lab has no Secret Service, so YouTube's credentials read "not
        // ready" and the card would fall back to a stream key: they are
        // seeded ready, as on a desktop with a keyring.
        params: {
          accounts: [
            {
              platform: 'youtube',
              accountId: 'UC-lab',
              accountLabel: 'Lab channel',
              status: 'connected'
            }
          ],
          credentials: [{ platform: 'youtube', ready: true }]
        },
        settleMs: 800
      }
    ],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('live')
      await sleep(1000)
      let line = named(await ui.tree(), 'Same account and channel as YouTube.')
      const tries = []
      for (const open of [
        () => command('ui-click', { id: 'dest-yt-v' }),
        () => ui.press('Enter'),
        () => ui.press('Space')
      ]) {
        if (line) break
        tries.push(
          await open().then(
            () => 'ok',
            (error) => String(error.message).slice(0, 80)
          )
        )
        await sleep(900)
        line = named(await ui.tree(), 'Same account and channel as YouTube.')
      }
      return {
        checks: [
          check(
            'P722',
            line,
            `the vertical twin's card: ${said(line)} (opened by ${tries.join(', ') || 'default'})`
          )
        ]
      }
    },
    cleanup: [
      { command: 'studio-destinations-parity-seed', params: { accounts: [], credentials: [] } },
      NO_TARGETS
    ]
  },
  {
    id: 'p752-made-for-kids',
    rows: [{ row: 'P752', title: '"Made for kids" switch', verb: 'click' }],
    setup: [configure(streaming([target('yt', 'youtube', 'YouTube')]))],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('live')
      await sleep(1500)
      const details = find(
        await ui.tree(),
        (n) => /^YouTube, /.test(n.label ?? '') && n.role === 'button'
      )
      if (details) await command('ui-click', { label: details.label, role: 'button' })
      await sleep(900)
      let kids = find(await ui.tree(), (n) => n.role === 'switch' && n.label === 'Made for kids')
      const before = kids ? JSON.stringify(kids) : null
      if (kids) {
        await command('ui-click', { label: 'Made for kids', role: 'switch' })
        await sleep(600)
        kids = find(await ui.tree(), (n) => n.role === 'switch' && n.label === 'Made for kids')
      }
      return {
        checks: [
          check(
            'P752',
            details && kids && before,
            `stream details ${said(details)}; ${said(kids)} in YouTube's details`
          )
        ]
      }
    },
    cleanup: [NO_TARGETS]
  },
  {
    id: 'p765-quality-hint',
    rows: [{ row: 'P765', title: 'Stream quality hint', verb: 'force-state' }],
    setup: [
      configure({ ...streaming([target('yt', 'youtube', 'YouTube')]) }),
      configure({ streaming: { defaultOutputPreset: 'tutorial-720p30' } })
    ],
    act: async (_h, { ui, sleep, command }) => {
      await ui.openTab('live')
      await sleep(1200)
      const custom = find(await ui.tree(), (n) =>
        /^Using a saved custom profile\./.test(n.label ?? '')
      )
      await command('studio-capture-configure', {
        config: { streaming: { defaultOutputPreset: 'stream-youtube-4k30' } }
      })
      await sleep(1000)
      const fourK = find(await ui.tree(), (n) =>
        /^4K needs normal latency on YouTube\./.test(n.label ?? '')
      )
      return {
        checks: [
          check(
            'P765',
            custom && fourK,
            `a saved custom profile: ${said(custom)}; YouTube 4K: ${said(fourK)}`
          )
        ]
      }
    },
    cleanup: [configure({ streaming: { defaultOutputPreset: 'stream-1080p30' } }, 300), NO_TARGETS]
  },
  {
    id: 'p766-compatibility-warning',
    rows: [{ row: 'P766', title: 'Compatibility warning alert', verb: 'force-state' }],
    setup: [
      configure({
        ...streaming([target('yt', 'youtube', 'YouTube')]),
        recordEnabled: true,
        video: { preset: 'record-4k30', width: 3840, height: 2160, fps: 30, bitrateKbps: 30000 }
      })
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('live')
      await sleep(1200)
      const tree = await ui.tree()
      const alert = find(
        tree,
        (n) => n.role === 'alert' && /destinations-compatibility$/.test(n.id)
      )
      const words = find(tree, (n) => /destinations-compatibility-text$/.test(n.id))
      return {
        checks: [
          check(
            'P766',
            alert && words?.label,
            `a 4K recording while streaming: ${said(alert)} reading ${said(words)}`
          )
        ]
      }
    },
    cleanup: [
      configure(
        {
          video: { preset: 'stream-1080p30', width: 1920, height: 1080, fps: 30, bitrateKbps: 6000 }
        },
        300
      ),
      NO_TARGETS
    ]
  },
  {
    id: 'p912-room-limits',
    rows: [{ row: 'P912', title: 'Guests limits line', verb: 'force-state' }],
    setup: [{ command: 'gallery-seed-show-stage', params: { kind: 'open' }, settleMs: 1500 }],
    act: async (_h, { ui, sleep }) => {
      await ui.openTab('guests')
      await sleep(1200)
      const line = named(await ui.tree(), 'Up to 5 guests on stage, 10 people in the room.')
      return { checks: [check('P912', line, `an open room with Max's limits: ${said(line)}`)] }
    },
    cleanup: [{ command: 'gallery-seed-show-stage', params: { kind: 'none' }, settleMs: 500 }]
  },
  {
    id: 'p918-weak-connection',
    rows: [{ row: 'P918', title: 'Connection dot (weak connection)', verb: 'force-state' }],
    setup: [
      { command: 'gallery-seed-show-stage', params: { kind: 'open' }, settleMs: 1200 },
      {
        event: 'cloud.state',
        payload: openRoomStatus({ quality: { g_ada: 'poor' } }),
        settleMs: 800
      }
    ],
    act: async (_h, { ui, sleep, mitm }) => {
      await ui.openTab('guests')
      await sleep(1200)
      let weak = named(await ui.tree(), 'Weak connection')
      if (!weak) {
        // The real backend's own cloud.state may have landed after the push.
        await mitm.push('cloud.state', openRoomStatus({ quality: { g_ada: 'poor' } }))
        await sleep(800)
        weak = named(await ui.tree(), 'Weak connection')
      }
      const dot = find(await ui.tree(), (n) => /guests-quality-g_ada$/.test(n.id))
      return {
        checks: [
          check(
            'P918',
            weak,
            `Ada on a poor connection: ${said(weak)}${dot ? ` (dot ${dot.id})` : ''}`
          )
        ]
      }
    },
    cleanup: [{ command: 'gallery-seed-show-stage', params: { kind: 'none' }, settleMs: 500 }]
  }
]
