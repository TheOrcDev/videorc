// Linux proof of the Go Live dialog lines (plan 260, Linux switch). Fake
// destinations go in through `studio-capture-configure`; the dialog's
// preflight, output check, measurement and overlay switches through the
// debug-only `studio-go-live {action: "seed"}` (no platform call). The
// provider page Reconnect opens is captured (`interceptUrls`), never opened.
//
//   scripts/linux-headless-lab.sh pnpm proof:linux-input -- \
//     --mitm --scenarios scripts/fixtures/linux-input/go-live.mjs --out <dir>
//
// Every check reads the window's accessibility tree. Fake data only: no
// account, no stream key, nothing leaves the lab.

import { collectNodes } from '../../lib/parity-proof.mjs'

const nodes = (tree) => collectNodes(tree)
const find = (tree, test) => nodes(tree).find(test)
const labelled = (tree, pattern) => find(tree, (n) => pattern.test(n.label ?? ''))
const check = (row, pass, detail) => ({ row, pass: Boolean(pass), detail })
const said = (node) => (node ? `${node.role} "${node.label}"` : 'no node')

const NOW = '2026-12-04T10:00:00Z'
/** A fake destination: a stream key that is never real, a loopback URL. */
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
function destination(t, extra = {}) {
  return {
    targetId: t.id,
    platform: t.platform,
    label: t.label,
    authMode: t.authMode,
    ready: true,
    message: '',
    chatRead: 'unavailable',
    chatWrite: 'unavailable',
    chatMessage: '',
    ...extra
  }
}
function video(preset, width, height, fps, bitrateKbps) {
  return { preset, width, height, fps, bitrateKbps }
}

/** The capture config's streaming, these destinations on. */
const configure = (targets, extra = {}, { record = true } = {}) => ({
  command: 'studio-capture-configure',
  params: {
    config: {
      streamEnabled: true,
      recordEnabled: record,
      streaming: {
        enabled: true,
        mode: 'multi',
        defaultBitrateKbps: 6000,
        defaultOutputPreset: 'stream-safe-1080p30',
        targets,
        enabledTargetIds: targets.map((t) => t.id),
        ...extra
      }
    }
  },
  settleMs: 800
})
const seed = (params) => ({
  command: 'studio-go-live',
  params: { action: 'seed', ...params },
  settleMs: 1200
})
const close = [
  { command: 'ui-key', params: { key: 'Escape' } },
  { command: 'studio-go-live', params: { action: 'cancel' } }
]

const youtubeOauth = target('yt', 'youtube', 'YouTube', { authMode: 'oauth' })
const signInAgain = {
  valid: false,
  destinations: [
    destination(youtubeOauth, {
      ready: false,
      accountLabel: 'Orc channel',
      message: 'Sign in to YouTube again.'
    })
  ],
  issues: []
}

export const scenarios = [
  {
    id: 'p821-reconnect',
    rows: [
      { row: 'P821', title: '"Reconnect YouTube…"', verb: 'force-state' },
      {
        row: 'P838',
        title: 'Disabled reason "No destination is ready. Fix one above, then go live."',
        verb: 'hover'
      }
    ],
    setup: [configure([youtubeOauth]), seed({ preflight: signInAgain })],
    act: async (h, { ui, sleep }) => {
      await sleep(500)
      const tree = await ui.tree()
      const reconnect = find(tree, (n) => n.role === 'button' && n.label === 'Reconnect YouTube…')
      const tip = await h.hoverTooltip({ id: 'go-live-confirm' })
      return {
        checks: [
          check('P821', reconnect, `YouTube signed out of its account: ${said(reconnect)}`),
          check(
            'P838',
            tip.shown && tip.text === 'No destination is ready. Fix one above, then go live.',
            tip.shown ? `hover on Go live: tooltip "${tip.text}"` : 'no tooltip on Go live'
          )
        ]
      }
    },
    restore: (h) => h.hoverTooltip({ id: 'go-live-confirm' }),
    cleanup: close
  },
  {
    id: 'p821-check-again',
    rows: [{ row: 'P821', title: '"Reconnect YouTube…" then "Check again"', verb: 'click' }],
    setup: [
      { command: 'os-integration-parity-seed', params: { interceptUrls: true } },
      configure([youtubeOauth]),
      seed({ preflight: signInAgain })
    ],
    act: async (_h, { ui, sleep }) => {
      await ui.click({ name: 'Reconnect YouTube…', role: 'button' })
      await sleep(1200)
      const again = find(await ui.tree(), (n) => n.role === 'button' && n.label === 'Check again')
      return {
        checks: [check('P821', again, `after Reconnect YouTube… (page captured): ${said(again)}`)]
      }
    },
    cleanup: close
  },
  {
    id: 'p831-p832-advice',
    rows: [
      { row: 'P831', title: '"Streaming both orientations" alert', verb: 'force-state' },
      { row: 'P832', title: '"Publish in Live Producer" alert', verb: 'force-state' }
    ],
    setup: (() => {
      const targets = [
        target('custom', 'custom', 'Custom RTMP'),
        target('tt', 'tiktok', 'TikTok', {
          outputOrientation: 'vertical',
          outputBitrateKbps: 4500
        }),
        target('fb', 'facebook', 'Facebook')
      ]
      return [
        configure(targets),
        seed({
          preflight: { valid: true, destinations: targets.map((t) => destination(t)), issues: [] },
          outputCheck: { effectiveBridgeOutput: 'nv12' }
        })
      ]
    })(),
    act: async (_h, { ui, sleep }) => {
      await sleep(500)
      const tree = await ui.tree()
      const both = labelled(tree, /^Streaming both orientations/)
      const bothWords = labelled(
        tree,
        /^The horizontal scene streams to your landscape destinations/
      )
      const producer = labelled(tree, /^Publish in Live Producer/)
      const step = labelled(tree, /Live Producer/i)
      return {
        checks: [
          check('P831', both && bothWords, `${said(both)}; ${said(bothWords)}`),
          check(
            'P832',
            producer,
            `${said(producer)}${step && step !== producer ? `; ${said(step)}` : ''}`
          )
        ]
      }
    },
    cleanup: close
  },
  {
    id: 'p828-plan-lock',
    rows: [{ row: 'P828', title: 'Entitlement LockAlert', verb: 'force-state' }],
    setup: (() => {
      const targets = ['a', 'b', 'c', 'd', 'e', 'f'].map((id) =>
        target(`custom-${id}`, 'custom', `Custom ${id.toUpperCase()}`)
      )
      return [
        configure(targets),
        seed({
          preflight: { valid: true, destinations: targets.map((t) => destination(t)), issues: [] }
        })
      ]
    })(),
    act: async (_h, { ui, sleep }) => {
      await sleep(500)
      const tree = await ui.tree()
      const lock = find(
        tree,
        (n) =>
          /alert|status/.test(n.role) &&
          /\b5\b/.test(n.label ?? '') &&
          /destination/i.test(n.label ?? '')
      )
      const confirm = find(tree, (n) => n.role === 'button' && /^Go live/.test(n.label ?? ''))
      return {
        checks: [
          check(
            'P828',
            lock,
            `six destinations on a plan that sends to five: ${said(lock)}; primary ${said(confirm)}`
          )
        ]
      }
    },
    cleanup: close
  },
  {
    id: 'p833-p834-output-and-overlays',
    rows: [
      { row: 'P833', title: 'Output advice "This computer may not keep up"', verb: 'force-state' },
      { row: 'P834', title: '"Overlays this time" alert', verb: 'force-state' }
    ],
    setup: (() => {
      const targets = [target('custom', 'custom', 'Custom RTMP')]
      const floor = video('tutorial-540p30', 960, 540, 30, 2500)
      return [
        configure(targets),
        seed({
          preflight: { valid: true, destinations: targets.map((t) => destination(t)), issues: [] },
          outputCheck: {
            streamProfile: video('stream-safe-1080p30', 1920, 1080, 30, 6000),
            effectiveEncodeBackend: 'software-open-h264',
            outputRoles: ['shared']
          },
          performance: {
            running: false,
            stale: false,
            result: {
              capabilityKey: 'performance-check-v2:harness',
              checkedAt: NOW,
              appVersion: '0.0.0',
              durationMs: 1,
              recommended: floor,
              belowFloor: true,
              rungs: [{ video: floor, verdict: 'failed', compositorBackend: 'cpu', reasons: [] }]
            }
          },
          overlayLayout: { chat: { showOnStream: true, showInRecording: false } }
        })
      ]
    })(),
    act: async (_h, { ui, sleep }) => {
      await sleep(500)
      const tree = await ui.tree()
      const keepUp = labelled(tree, /^This computer may not keep up/)
      const keepUpWords = labelled(tree, /^Nothing held steady in its performance check/)
      const overlays = labelled(tree, /^Overlays this time/)
      const overlayWords = labelled(
        tree,
        /Both the stream and the recording will include .*: this computer shares one encode for them\./
      )
      return {
        checks: [
          check('P833', keepUp && keepUpWords, `${said(keepUp)}; ${said(keepUpWords)}`),
          check('P834', overlays && overlayWords, `${said(overlays)}; ${said(overlayWords)}`)
        ]
      }
    },
    cleanup: close
  },
  {
    id: 'p840-privacy-step',
    rows: [
      {
        row: 'P840',
        title: 'Privacy confirm ("Go live private?" / "Change privacy" / "Go back")',
        verb: 'click'
      }
    ],
    setup: (() => {
      const yt = target('yt', 'youtube', 'YouTube')
      // Recording off: should the step not ask, the press must not write a
      // take into the profile's default folder (the stream URL is loopback
      // inside the lab's own network namespace).
      return [
        configure([yt], {}, { record: false }),
        seed({ preflight: { valid: true, destinations: [destination(yt)], issues: [] } })
      ]
    })(),
    act: async (_h, { ui, sleep }) => {
      await sleep(500)
      // As a streamer does: a title (YouTube needs one), then Unlisted.
      await ui.type({ name: 'Title', role: 'text-input' }, 'Harness show')
      await ui.click({ name: 'Unlisted', role: 'radio-button' })
      await sleep(600)
      const before = await ui.tree()
      const line = labelled(before, /^Unlisted\. /)
      await ui.click({ id: 'go-live-confirm' })
      await sleep(900)
      const tree = await ui.tree()
      const confirm = find(
        tree,
        (n) => /dialog/.test(n.role) && /^Go live (unlisted|private)\?/.test(n.label ?? '')
      )
      const buttons = nodes(tree)
        .filter(
          (n) =>
            n.role === 'button' &&
            /^(Go live (unlisted|private)|Change privacy|Go back)$/.test(n.label ?? '')
        )
        .map((n) => n.label)
      return {
        checks: [
          check(
            'P840',
            confirm &&
              buttons.some((b) => /^Go live (unlisted|private)$/.test(b)) &&
              buttons.some((b) => /^(Change privacy|Go back)$/.test(b)),
            `the privacy line ${said(line)}; Go live asks: ${said(confirm)} [${buttons.join(', ')}]`
          )
        ]
      }
    },
    // Never go live: back out of the step, then out of the dialog.
    cleanup: [{ command: 'ui-key', params: { key: 'Escape' } }, ...close]
  }
]
