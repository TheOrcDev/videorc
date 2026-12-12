// Windows parity proof for Sidekick → Voice (docs/gpui/parity.md P1212-P1217): the off alert and its Go to Overview,
// the paused lines, Commands ("What you can say"), the wake-word switch, "Before Sidekick removes a comment", and
// Remove messages with a row per connected platform and its fix button.
//
//   node scripts/parity-proof.mjs --mitm --build target/debug --area sidekick-voice \
//     --scenarios scripts/lib/parity-proof-sidekick-voice.mjs \
//     --rows scripts/lib/parity-proof-sidekick-voice.mjs --out <records dir>
//
// Fake data only, from the backend proxy (`--mitm`): a signed-in Premium account with Sidekick Live and its settings.
// Sidekick Live off is a pushed `cohost.settings.changed`; the paused lines a pushed `cohost.state` naming its own
// session (so it replaces the backend's, and is replaced again after). The Remove messages rows are the debug
// destinations seed's accounts: YouTube without its moderation scope (Reconnect) and Kick with it (ready). Reconnect is
// never pressed, so no sign-in opens. The wake-word switch and the removal choice are pressed and put back; their
// writes go to the proxy (`cohost.settings.set` answered, never stored). No microphone opens, nothing goes live and
// nothing plays.

const ok = (payload) => ({ ok: true, payload })

const SETTINGS = {
  enabled: true,
  sensitivity: 'balanced',
  listen: false,
  tone: 'friendly',
  rules: [],
  autoHighlight: false,
  voiceHighlight: true,
  wakeWordRequired: true,
  removeConfirm: 'confirm',
  autoChat: {
    talk: 'bubble',
    answers: { enabled: true, cooldownSeconds: 60 },
    banter: { enabled: false, cooldownSeconds: 300 },
    greetings: { enabled: true, ai: true }
  }
}

export const LAUNCH = {
  initOverrides: {
    'account.get': ok({ status: 'signed-in', username: 'proof', displayName: 'Proof Person' }),
    'entitlements.get': {
      patch: {
        tier: 'premium',
        capabilities: [
          { featureId: 'live-cohost', state: 'enabled' },
          { featureId: 'cloud-ai', state: 'enabled' }
        ]
      }
    },
    'ui.settings.get': { patch: { entries: { 'videorc.aiConsent': '1' } } },
    'cohost.settings.get': ok(SETTINGS)
  }
}

const VOICE = { tab: 'ai', subTab: 'voice' }
// The page reads its settings again on `cohost.settings.changed` (the payload is only the cue), so each change is the
// proxy's answer to that read, then the cue. Never `mitmClear`: the launch answers (Premium, signed in) go with it.
const READS = (settings) => [
  {
    mitm: { 'cohost.settings.get': ok(settings), 'cohost.settings.set': ok(settings) },
    wait: 100
  },
  { event: 'cohost.settings.changed', payload: settings, wait: 1200 }
]
const LIVE_OFF = READS({ ...SETTINGS, enabled: false })
const AS_LAUNCHED = READS(SETTINGS)
const STATE_EVENT = (availability) => ({
  event: 'cohost.state',
  payload: {
    sessionId: 'proof-voice',
    enabled: true,
    status: 'active',
    tickSeq: 1,
    ...(availability ? { commandAvailability: availability } : {})
  },
  wait: 1000
})
const PAUSED = STATE_EVENT({ voiceCommands: 'paused', remove: 'paused' })
const RUNNING = STATE_EVENT({ voiceCommands: 'on', remove: 'on' })

const YOUTUBE = {
  id: 'youtube-proof',
  platform: 'youtube',
  accountId: 'UC-proof',
  accountLabel: 'Proof channel',
  accountHandle: '@proofchannel',
  status: 'connected',
  scopes: []
}
const KICK = {
  id: 'kick-proof',
  platform: 'kick',
  accountId: 'kick-proof',
  accountLabel: 'ProofKick',
  accountHandle: 'proofkick',
  status: 'connected',
  scopes: ['moderation:chat_message:manage']
}
const READY = ['youtube', 'twitch', 'kick', 'x'].map((platform) => ({
  platform,
  ready: true,
  missing: []
}))
const ACCOUNTS = {
  cmd: [
    'studio-destinations-parity-seed',
    { clear: true, credentials: READY, accounts: [YOUTUBE, KICK] }
  ],
  wait: 1000
}
const NO_ACCOUNTS = {
  cmd: ['studio-destinations-parity-seed', { clear: true }],
  optional: true,
  wait: 600
}

const BELOW = { scroll: { label: 'Remove messages', dy: 800 }, opt: true, wait: 500 }
const switchChecked = async (command, name) => {
  const answer = await command('ui-find', { label: name, role: 'switch' })
  return answer?.element?.checked
}

const state = (id, steps, close = [], fin = close) => ({
  id,
  open: VOICE,
  steps,
  close,
  finally: fin
})

export const SCENARIOS = [
  // P1214, P1215, P1216: Sidekick Live on, voice commands running.
  state('sv-on', []),
  // P1212: Sidekick Live off: one alert above both columns, with Go to Overview.
  state('sv-off', LIVE_OFF, AS_LAUNCHED),
  // P1212: Go to Overview opens the Overview tab.
  state(
    'sv-go-overview',
    [
      // Each look starts on Voice: the last one ended on Overview.
      { click: { name: 'Voice', role: 'tab' }, wait: 800 },
      ...LIVE_OFF,
      { click: { name: 'Go to Overview', role: 'button' }, wait: 1000 },
      { check: { has: ['Sidekick Live'] } }
    ],
    AS_LAUNCHED
  ),
  // P1213: Videorc paused voice commands and removing messages.
  state('sv-paused', [PAUSED], [RUNNING]),
  // P1215: the wake-word switch writes the setting and shows it; put back.
  state(
    'sv-wake-word',
    [
      // Each look starts from the launch settings: the last one left the switch off.
      ...AS_LAUNCHED,
      { mitm: { 'cohost.settings.set': ok({ ...SETTINGS, wakeWordRequired: false }) }, wait: 100 },
      {
        run: async ({ command, sleep }) => {
          const name = 'Commands need “Sidekick” first'
          const before = await switchChecked(command, name)
          await command('ui-click', { label: name, role: 'switch', timeoutMs: 4000 })
          let after = before
          for (let i = 0; i < 20 && after === before; i += 1) {
            await sleep(250)
            after = await switchChecked(command, name)
          }
          if (typeof before !== 'boolean' || after === before)
            throw new Error(`The wake-word switch didn't change: ${before} -> ${after}`)
        },
        wait: 300
      }
    ],
    AS_LAUNCHED
  ),
  // P1216: the 5-second countdown, and its limits line; put back to Confirm first.
  state(
    'sv-countdown',
    [
      ...AS_LAUNCHED,
      {
        mitm: { 'cohost.settings.set': ok({ ...SETTINGS, removeConfirm: 'countdown' }) },
        wait: 100
      },
      { click: { name: '5-second countdown', role: 'radio-button' }, wait: 1200 },
      {
        check: {
          has: [
            'A removal runs after 5 seconds unless you cancel; on YouTube it waits 20 seconds for your answer. ' +
              "At most 10 removals a minute. If the platform can't remove it, Sidekick hides it in Videorc and " +
              'tells you viewers may still see it.'
          ]
        }
      }
    ],
    AS_LAUNCHED
  ),
  // P1217: YouTube needs a reconnect (its fix button); Kick is ready.
  state('sv-remove', [ACCOUNTS, BELOW], [NO_ACCOUNTS])
]

export const PRIVATE_STATES = Object.freeze([])

const control = (row, title, states, label, role, extra = {}) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role,
  ...extra
})
const text = (row, title, states, label, role = null, extra = {}) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  role,
  ...extra
})
const ON = ['sv-on']

export const ROWS = [
  text('P1212', 'Off alert', ['sv-off'], '^Turn on Sidekick Live to use voice commands\\.$'),
  control('P1212', '"Go to Overview"', ['sv-off'], '^Go to Overview$', 'button'),
  text(
    'P1213',
    'Paused: voice commands',
    ['sv-paused'],
    '^Voice commands are paused by Videorc\\.$'
  ),
  text(
    'P1213',
    'Paused: removing messages',
    ['sv-paused'],
    '^Removing messages is paused by Videorc\\.$'
  ),
  text('P1214', 'Section "Commands"', ON, '^Commands$'),
  text('P1214', '"What you can say"', ON, '^What you can say$'),
  text('P1214', 'Command "Highlight"', ON, '^Highlight$'),
  control(
    'P1215',
    '"Commands need “Sidekick” first" switch',
    ['sv-wake-word'],
    '^Commands need “Sidekick” first$',
    'switch'
  ),
  text('P1216', '"Before Sidekick removes a comment"', ON, '^Before Sidekick removes a comment$'),
  control('P1216', '"Confirm first"', ON, '^Confirm first$', 'radio-button'),
  control(
    'P1216',
    '"5-second countdown"',
    ['sv-countdown'],
    '^5-second countdown$',
    'radio-button'
  ),
  text('P1217', 'Section "Remove messages"', ['sv-remove'], '^Remove messages$'),
  control(
    'P1217',
    'YouTube fix "Reconnect"',
    ['sv-remove'],
    '^Reconnect YouTube to let Sidekick remove messages\\.$',
    'button'
  ),
  text('P1217', 'Kick ready', ['sv-remove'], '^Kick$')
]
