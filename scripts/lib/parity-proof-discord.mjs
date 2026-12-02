// Parity proof scenarios and rows for Destinations -> Discord view (P877-P895).
// Uses local debug-only seeded snapshots and mock actions so no network traffic
// is ever sent to a real Discord webhook URL.

const destinationsTab = { tab: 'streaming' }
const OPEN_DISCORD_TAB = { click: { name: 'Discord', role: 'tab' }, wait: 350 }
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }

const EMPTY_SNAPSHOT = {
  enabled: true,
  webhooks: [],
  postAs: { kind: 'automatic' },
  identities: [],
  ping: 'off',
  branding: true,
  excludedTargetIds: [],
  linkOverrides: {}
}

const CONNECTED_SNAPSHOT = {
  enabled: true,
  webhooks: [
    {
      id: 'smoke-wh-1',
      name: 'Stream Alerts',
      hint: '…4321',
      lastPost: {
        at: '2026-11-29T23:55:00Z',
        state: 'live',
        messageUrl:
          'https://discord.com/channels/100000000000000000/200000000000000000/300000000000000000'
      }
    }
  ],
  postAs: { kind: 'automatic' },
  identities: [
    {
      name: 'SmokeStreamer',
      postAs: { kind: 'platform', accountId: 'acc-twitch-1' }
    }
  ],
  ping: 'here',
  branding: true,
  excludedTargetIds: [],
  linkOverrides: {}
}

const CONNECTED_PREVIEW = {
  sender: { name: 'SmokeStreamer' },
  links: [
    {
      targetId: 'youtube-default',
      label: 'YouTube',
      linkKind: 'none',
      included: false
    },
    {
      targetId: 'twitch-default',
      label: 'Twitch',
      linkKind: 'typed',
      link: 'https://twitch.tv/smokestreamer',
      included: true
    }
  ]
}

const DELETED_WEBHOOK_SNAPSHOT = {
  ...CONNECTED_SNAPSHOT,
  webhooks: [
    {
      id: 'smoke-wh-deleted',
      name: 'Old Channel',
      hint: '…9999',
      lastError: {
        code: 'webhook-deleted',
        at: '2026-11-29T23:50:00Z'
      }
    }
  ]
}

const MAX_WEBHOOKS_SNAPSHOT = {
  ...CONNECTED_SNAPSHOT,
  webhooks: [
    { id: 'smoke-wh-1', name: 'Stream Alerts', hint: '…4321' },
    { id: 'smoke-wh-2', name: 'VIP Server', hint: '…5678' },
    { id: 'smoke-wh-3', name: 'Community Hub', hint: '…9012' }
  ]
}

const CLEAR_DISCORD = [{ cmd: ['studio-discord-parity-seed', { clear: true }], wait: 250 }]

const closeCancel = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 300 },
  { key: 'Escape', wait: 250 }
]

export const SCENARIOS = [
  {
    id: 'discord-loading',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      { cmd: ['studio-discord-parity-seed', { loading: true }], wait: 350 }
    ],
    finally: CLEAR_DISCORD
  },
  {
    id: 'discord-load-error',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      {
        cmd: [
          'studio-discord-parity-seed',
          {
            error: "Couldn't read the Discord settings. Reopen Destinations to try again."
          }
        ],
        wait: 350
      }
    ],
    finally: CLEAR_DISCORD
  },
  {
    id: 'discord-empty-connect',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      { cmd: ['studio-discord-parity-seed', { snapshot: EMPTY_SNAPSHOT }], wait: 350 },
      {
        cmd: [
          'ui-set-value',
          {
            role: 'text-input',
            label: 'Webhook URL',
            value: 'https://discord.com/api/webhooks/123456789012345678/smoke-fake-token'
          }
        ],
        wait: 300
      }
    ],
    close: [
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Webhook URL', value: '' }],
        optional: true,
        wait: 200
      }
    ],
    finally: CLEAR_DISCORD
  },
  {
    id: 'discord-connecting',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      {
        cmd: ['studio-discord-parity-seed', { snapshot: EMPTY_SNAPSHOT, connecting: true }],
        wait: 350
      }
    ],
    finally: CLEAR_DISCORD
  },
  {
    id: 'discord-connected-main',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      {
        cmd: [
          'studio-discord-parity-seed',
          {
            snapshot: CONNECTED_SNAPSHOT,
            preview: CONNECTED_PREVIEW,
            sessionActive: true
          }
        ],
        wait: 400
      }
    ],
    finally: CLEAR_DISCORD
  },
  {
    id: 'discord-add-another',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      {
        cmd: [
          'studio-discord-parity-seed',
          {
            snapshot: CONNECTED_SNAPSHOT,
            preview: CONNECTED_PREVIEW
          }
        ],
        wait: 350
      },
      { click: { name: 'Add webhook…', role: 'button' }, wait: 350 }
    ],
    close: closeCancel,
    finally: [...closeCancel, ...CLEAR_DISCORD]
  },
  {
    id: 'discord-deleted-replace',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      {
        cmd: [
          'studio-discord-parity-seed',
          {
            snapshot: DELETED_WEBHOOK_SNAPSHOT,
            preview: CONNECTED_PREVIEW
          }
        ],
        wait: 350
      }
    ],
    finally: CLEAR_DISCORD
  },
  {
    id: 'discord-max-webhooks',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      {
        cmd: [
          'studio-discord-parity-seed',
          {
            snapshot: MAX_WEBHOOKS_SNAPSHOT,
            preview: CONNECTED_PREVIEW
          }
        ],
        wait: 350
      }
    ],
    finally: CLEAR_DISCORD
  },
  {
    id: 'discord-link-editor',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      {
        cmd: [
          'studio-discord-parity-seed',
          {
            snapshot: CONNECTED_SNAPSHOT,
            preview: CONNECTED_PREVIEW
          }
        ],
        wait: 350
      },
      { scroll: { dy: 450 }, wait: 300 },
      { click: { name: 'Add link…', role: 'button' }, wait: 350 }
    ],
    close: closeCancel,
    finally: [...closeCancel, ...CLEAR_DISCORD]
  },
  {
    id: 'discord-remove-confirm',
    open: destinationsTab,
    steps: [
      OPEN_DISCORD_TAB,
      SCROLL_TOP,
      {
        cmd: [
          'studio-discord-parity-seed',
          {
            snapshot: CONNECTED_SNAPSHOT,
            preview: CONNECTED_PREVIEW
          }
        ],
        wait: 350
      },
      { click: { name: 'Remove', role: 'button' }, wait: 400 }
    ],
    close: closeCancel,
    finally: [...closeCancel, ...CLEAR_DISCORD]
  }
]

export const ROWS = [
  // P877-P881
  {
    row: 'P877',
    title: 'Header "Discord announcements"',
    kind: 'text',
    states: ['discord-loading'],
    label: '^Discord announcements$',
    role: 'label'
  },
  {
    row: 'P878',
    title: '"Loading Discord settings…" status line',
    kind: 'text',
    states: ['discord-loading'],
    label: '^Loading Discord settings…$',
    role: 'label'
  },
  {
    row: 'P878',
    title: 'Discord load error alert',
    kind: 'text',
    states: ['discord-load-error'],
    label: "^Couldn't read the Discord settings\\. Reopen Destinations to try again\\.$",
    role: 'alert'
  },
  {
    row: 'P879',
    title: '"Webhook URL" input',
    kind: 'control',
    states: ['discord-empty-connect'],
    label: '^Webhook URL$',
    role: 'text-input'
  },
  {
    row: 'P880',
    title: '"Connect" button enabled with valid webhook URL',
    kind: 'control',
    states: ['discord-empty-connect'],
    label: '^Connect$',
    role: 'button'
  },
  {
    row: 'P880',
    title: '"Connecting…" pending button state',
    kind: 'text',
    states: ['discord-connecting'],
    label: '^Connecting…$',
    role: 'button'
  },
  {
    row: 'P881',
    title: '"Cancel" button when adding another webhook',
    kind: 'control',
    states: ['discord-add-another'],
    label: '^Cancel$',
    role: 'button'
  },

  // P882-P887
  {
    row: 'P882',
    title: 'Connected webhook name ("Stream Alerts")',
    kind: 'text',
    states: ['discord-connected-main'],
    label: '^Stream Alerts$',
    role: 'label'
  },
  {
    row: 'P882',
    title: 'Connected webhook channel hint ("Posts to its channel · …4321")',
    kind: 'text',
    states: ['discord-connected-main'],
    label: '^Posts to its channel · …4321$',
    role: 'label'
  },
  {
    row: 'P882',
    title: 'Connected webhook last post line',
    kind: 'text',
    states: ['discord-connected-main'],
    label: '^Last post .+, still live\\.$',
    role: 'label'
  },
  {
    row: 'P883',
    title: '"Send test message" button',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Send test message$',
    role: 'button'
  },
  {
    row: 'P884',
    title: '"Remove" button',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Remove$',
    role: 'button'
  },
  {
    row: 'P885',
    title: '"View in Discord" button',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^View in Discord$',
    role: 'button'
  },
  {
    row: 'P886',
    title: '"Add webhook…" button',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Add webhook…$',
    role: 'button'
  },
  {
    row: 'P886',
    title: 'Max webhooks reason line',
    kind: 'text',
    states: ['discord-max-webhooks'],
    label: '^You can connect up to 3 webhooks\\. Remove one to add another\\.$',
    role: 'label'
  },
  {
    row: 'P887',
    title: '"Another webhook URL" input',
    kind: 'control',
    states: ['discord-add-another'],
    label: '^Another webhook URL$',
    role: 'text-input'
  },
  {
    row: 'P887',
    title: '"New webhook URL" input when webhook deleted',
    kind: 'control',
    states: ['discord-deleted-replace'],
    label: '^New webhook URL$',
    role: 'text-input'
  },

  // P888-P895
  {
    row: 'P888',
    title: '"Announce when I go live" switch',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Announce when I go live$',
    role: 'switch'
  },
  {
    row: 'P889',
    title: '"Post as" select',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Post as$',
    role: 'combo-box'
  },
  {
    row: 'P890',
    title: '"Ping" segmented ("@here" selected stop)',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^@here$',
    role: 'radio-button'
  },
  {
    row: 'P890',
    title: '"No ping" option present',
    kind: 'text',
    states: ['discord-connected-main'],
    label: '^No ping$',
    role: 'radio-button'
  },
  {
    row: 'P890',
    title: '"@everyone" option present',
    kind: 'text',
    states: ['discord-connected-main'],
    label: '^@everyone$',
    role: 'radio-button'
  },
  {
    row: 'P891',
    title: '"Videorc footer" switch',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Videorc footer$',
    role: 'switch'
  },
  {
    row: 'P892',
    title: '"Links in the post" heading',
    kind: 'text',
    states: ['discord-connected-main'],
    label: '^Links in the post$',
    role: 'heading'
  },
  {
    row: 'P892',
    title: '"Link Twitch in the post" switch',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Link Twitch in the post$',
    role: 'switch'
  },
  {
    row: 'P893',
    title: '"Add link…" button on unlinked destination',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Add link…$',
    role: 'button'
  },
  {
    row: 'P893',
    title: 'Edit pencil ("Type a link for Twitch")',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Type a link for Twitch$',
    role: 'button'
  },
  {
    row: 'P893',
    title: 'Remove typed link X ("Remove the typed link for Twitch")',
    kind: 'control',
    states: ['discord-connected-main'],
    label: '^Remove the typed link for Twitch$',
    role: 'button'
  },
  {
    row: 'P893',
    title: 'Link input ("YouTube link") in inline editor',
    kind: 'control',
    states: ['discord-link-editor'],
    label: '^YouTube link$',
    role: 'text-input'
  },
  {
    row: 'P893',
    title: '"Save" button in inline link editor',
    kind: 'control',
    states: ['discord-link-editor'],
    label: '^Save$',
    role: 'button'
  },
  {
    row: 'P893',
    title: '"Cancel" button in inline link editor',
    kind: 'control',
    states: ['discord-link-editor'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P894',
    title: '"Changes apply to your next stream." live notice',
    kind: 'text',
    states: ['discord-connected-main'],
    label: '^Changes apply to your next stream\\.$',
    role: 'label'
  },
  {
    row: 'P895',
    title: 'Dialog "Remove the Stream Alerts webhook?"',
    kind: 'text',
    states: ['discord-remove-confirm'],
    label: '^Remove the Stream Alerts webhook\\?$',
    role: 'dialog'
  },
  {
    row: 'P895',
    title: '"Remove webhook" destructive confirm button',
    kind: 'control',
    states: ['discord-remove-confirm'],
    label: '^Remove webhook$',
    role: 'button'
  }
]
