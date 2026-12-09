// Visual + AccessKit parity proof scenarios and rows for Stream Manager:
// - Panes & shortcuts: P952-P956
// - Composer & offline marker context: P971-P982
// - Sidekick pane, cards, behaviour chips, and Person card: P990-P1006
// - Co-host triage list & status pill accessibility + Shift+Backspace chip: P1259, P1261, P1262, P1268
//
// Live behavioral checks (OS window P1551 per-screen frame persistence across 2 processes,
// P1559 Shift+Cmd+J close + Cmd+1..9/Shift+Cmd+N/J/C aux-window key forwarding, P955 Cmd+J/F/L,
// P956 auto-reveal, P973 offline /marker /help /sidekick /clip /hide /show execution, P976 Edit chat
// commands, P1003 behaviour chip navigation, and P992-P1000 live Sidekick cards) are additionally
// verified end-to-end by `scripts/smoke-sm-cards-composer-parity.mjs` and
// `scripts/smoke-gpui-stream-manager-cards.mjs`.

const OPEN_SM_WIDE = [
  { cmd: ['comments-window-open'], wait: 350 },
  { cmd: ['comments-window-set-bounds', { x: 100, y: 80, width: 1120, height: 700 }], wait: 300 }
]

const CLEAR_SM = [
  { key: 'Escape', wait: 150 },
  { cmd: ['stream-manager-cards-composer-seed', { clear: true }], optional: true, wait: 250 }
]

export const SCENARIOS = [
  // P953, P954, P971, P977, P978, P979, P980, P982:
  // Wide right tabs with badges/dots + composer To: menu, voice status, notice + Undo,
  // Sidekick draft hint, Retry, and Sending... delivery badge.
  {
    id: 'sm-wide-composer-status',
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            rightPane: 'activity',
            tabUnseen: {
              chat: { count: 4, incomplete: false },
              activity: 120,
              sidekick: 2,
              activityOnStream: true
            },
            composer: {
              writableProviders: ['twitch', 'youtube', 'x'],
              markerAvailable: true,
              draft: 'Thanks for stopping by!',
              sidekickDraft: true,
              voiceStatus: { state: 'starting' },
              notice: 'Marker saved at 2:05 · Boss fight',
              savedMarker: true,
              sendingText: 'Hello stream!',
              failedSend: {
                platform: 'youtube',
                reason: 'Chat disconnected',
                restoreDraft: false
              }
            },
            sidekick: { status: 'listening' }
          }
        ],
        wait: 400
      }
    ],
    close: [],
    finally: CLEAR_SM
  },

  // P952, P954, P972, P973, P974, P975:
  // Below-Wide tabs (Chat / Activity / Sidekick) with unseen badges ("New", "99+") +
  // /marker mode tag ("Local · current session"), n/120 counter, and "Run local command" Send button.
  {
    id: 'sm-narrow-tabs-marker-mode',
    window: 'stream-manager',
    steps: [
      { cmd: ['comments-window-open'], wait: 350 },
      {
        cmd: ['comments-window-set-bounds', { x: 100, y: 80, width: 760, height: 640 }],
        wait: 300
      },
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            pane: 'chat',
            tabUnseen: {
              chat: { count: 0, incomplete: false },
              activity: 105,
              sidekick: 1,
              activityOnStream: true
            },
            composer: {
              markerAvailable: true,
              draft: '/marker Great play'
            },
            sidekick: { status: 'listening' }
          }
        ],
        wait: 400
      }
    ],
    close: [],
    finally: CLEAR_SM
  },

  // P972, P975, P976, P981:
  // Bare "!" completions showing named !commands + "Edit chat commands…" and Sidekick-off nudge.
  {
    id: 'sm-composer-completions-nudge',
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            composer: {
              writableProviders: ['twitch'],
              draft: '!',
              chatCommands: [
                { name: 'discord', description: 'Join our Discord' },
                { name: 'go', description: 'Why Go?' }
              ]
            },
            sidekick: { nudge: true }
          }
        ],
        wait: 400
      }
    ],
    close: [],
    finally: CLEAR_SM
  },

  // P974: Over-limit chat draft (>140 chars for X) showing warning icon + counter.
  {
    id: 'sm-composer-over-limit',
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            composer: {
              writableProviders: ['x'],
              draft:
                'This message intentionally exceeds the one hundred forty character limit enforced when sending to X chat so the over-limit counter and warning icon are proven cleanly.'
            }
          }
        ],
        wait: 400
      }
    ],
    close: [],
    finally: CLEAR_SM
  },

  // P990-P1003, P953, P954:
  // Sidekick pane active with header, Live switch, cards stack ("N waiting", chooser,
  // removal timer card, proposed post, milestone, linked card, reconnect row),
  // talk segmented control, and clickable behaviour chips.
  {
    id: 'sm-sidekick-cards',
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            rightPane: 'sidekick',
            tabUnseen: {
              chat: { count: 0, incomplete: false },
              activity: 0,
              sidekick: 2,
              activityOnStream: false
            },
            sidekick: {
              status: 'listening',
              live: true,
              cards: true
            }
          }
        ],
        wait: 450
      }
    ],
    close: [],
    finally: CLEAR_SM
  },

  // P1005 & P1259, P1261, P1262, P1268:
  // Sidekick Co-host triage pane active with focusable status pill + unread badge,
  // focusable triage list + question/flag rows, "Answered from About you" label,
  // "Remove from chat" with Shift+Backspace chip, and "Say something" input.
  {
    id: 'sm-cohost-triage',
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            rightPane: 'sidekick',
            sidekick: {
              status: 'listening',
              live: true,
              triage: true
            }
          }
        ],
        wait: 450
      }
    ],
    close: [],
    finally: CLEAR_SM
  },

  // P1006 (Wide >=640 px): Person card popover with "About {name}" + "View Premium" locked alert.
  {
    id: 'sm-person-card-popover',
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            personCard: { open: true, name: 'Casey' }
          }
        ],
        wait: 400
      }
    ],
    close: [],
    finally: CLEAR_SM
  },

  // P1006 (Narrow <640 px): Person card "About {name}" dialog.
  {
    id: 'sm-person-card-narrow-dialog',
    window: 'stream-manager',
    steps: [
      { cmd: ['comments-window-open'], wait: 350 },
      {
        cmd: ['comments-window-set-bounds', { x: 100, y: 80, width: 520, height: 640 }],
        wait: 300
      },
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            personCard: { open: true, name: 'Casey' }
          }
        ],
        wait: 400
      }
    ],
    close: [],
    finally: CLEAR_SM
  },

  // P1006: Forget person confirmation dialog mounted outside the popover.
  {
    id: 'sm-person-card-forget-dialog',
    window: 'stream-manager',
    steps: [
      ...OPEN_SM_WIDE,
      {
        cmd: [
          'stream-manager-cards-composer-seed',
          {
            clear: true,
            personCard: { open: false, name: 'Casey', forget: 'person' }
          }
        ],
        wait: 400
      }
    ],
    close: [],
    finally: CLEAR_SM
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  // Panes & badges (P952-P954)
  // WAI-ARIA Tabs use roving tabindex: the active tab is a Tab stop (kind: 'control'),
  // while sibling tabs in the same tablist are reached via Arrow keys and verified in the tree.
  {
    row: 'P952',
    title: 'Below-Wide Chat tab (active)',
    kind: 'control',
    states: ['sm-narrow-tabs-marker-mode'],
    role: 'tab',
    label: '^Chat'
  },
  {
    row: 'P952',
    title: 'Below-Wide Activity and Sidekick tabs',
    kind: 'text',
    states: ['sm-narrow-tabs-marker-mode'],
    words: ['Activity · On stream · 99+', 'Sidekick · 1']
  },
  {
    row: 'P953',
    title: 'Wide right Activity tab (active)',
    kind: 'control',
    states: ['sm-wide-composer-status'],
    role: 'tab',
    label: '^Activity · On stream · 99\\+'
  },
  {
    row: 'P953',
    title: 'Wide right Sidekick tab (active)',
    kind: 'control',
    states: ['sm-sidekick-cards'],
    role: 'tab',
    label: '^Sidekick · 2'
  },
  {
    row: 'P954',
    title: 'Tab 99+ unseen badge and On stream dot',
    kind: 'control',
    states: ['sm-wide-composer-status'],
    role: 'tab',
    label: 'Activity · On stream · 99\\+'
  },
  {
    row: 'P954',
    title: 'Sidekick tab unseen count and listening dot',
    kind: 'control',
    states: ['sm-sidekick-cards'],
    role: 'tab',
    label: 'Sidekick · 2'
  },

  // Composer (P971-P982)
  {
    row: 'P971',
    title: 'Composer To: All send-to menu trigger',
    kind: 'control',
    states: ['sm-wide-composer-status'],
    role: 'button',
    label: '^Send to: All$'
  },
  {
    row: 'P972',
    title: 'Composer mode tag Local · current session',
    kind: 'text',
    states: ['sm-narrow-tabs-marker-mode'],
    words: ['Local · current session']
  },
  {
    row: 'P973',
    title: 'Composer message input',
    kind: 'control',
    states: ['sm-wide-composer-status'],
    role: 'text-input',
    label: '^Message or local command$'
  },
  {
    row: 'P974',
    title: 'Marker 10/120 character counter',
    kind: 'text',
    states: ['sm-narrow-tabs-marker-mode'],
    words: ['10/120']
  },
  {
    row: 'P974',
    title: 'Over-limit X character counter',
    kind: 'text',
    states: ['sm-composer-over-limit'],
    words: ['/140']
  },
  {
    row: 'P975',
    title: 'Send button local command aria label',
    kind: 'control',
    states: ['sm-narrow-tabs-marker-mode'],
    role: 'button',
    label: '^Run local command$'
  },
  {
    row: 'P975',
    title: 'Send button all writable destinations aria label',
    kind: 'control',
    states: ['sm-wide-composer-status'],
    role: 'button',
    label: '^Send message to all writable destinations$'
  },
  {
    row: 'P976',
    title: 'Named !commands and Edit chat commands… completion',
    kind: 'text',
    states: ['sm-composer-completions-nudge'],
    words: ['!discord', '!go', 'Edit chat commands…']
  },
  {
    row: 'P977',
    title: 'Marker voice status line',
    kind: 'text',
    states: ['sm-wide-composer-status'],
    words: ['Sidekick is connecting to hear marker commands…']
  },
  {
    row: 'P978',
    title: 'Composer notice line and Undo button',
    kind: 'control',
    states: ['sm-wide-composer-status'],
    role: 'button',
    label: '^Undo$'
  },
  {
    row: 'P979',
    title: "Sidekick's draft hint",
    kind: 'text',
    states: ['sm-wide-composer-status'],
    words: ["Sidekick's draft.", 'sends it.']
  },
  {
    row: 'P980',
    title: 'Failed send Retry button',
    kind: 'control',
    states: ['sm-wide-composer-status'],
    role: 'button',
    label: '^Retry where the send failed$'
  },
  {
    row: 'P981',
    title: 'Sidekick-off nudge Turn on and Dismiss buttons',
    kind: 'control',
    states: ['sm-composer-completions-nudge'],
    role: 'button',
    label: '^Turn on$'
  },
  {
    row: 'P982',
    title: 'Sending… delivery badge',
    kind: 'text',
    states: ['sm-wide-composer-status'],
    words: ['Sending…']
  },

  // Sidekick pane & cards (P990-P1006)
  {
    row: 'P990',
    title: 'Sidekick header and Alpha badge',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    words: ['Sidekick', 'Alpha']
  },
  {
    row: 'P991',
    title: 'Sidekick Live switch',
    kind: 'control',
    states: ['sm-sidekick-cards'],
    role: 'switch',
    label: '^Sidekick Live$'
  },
  {
    row: 'P992',
    title: 'N waiting counter',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    words: ['waiting']
  },
  {
    row: 'P994',
    title: 'Which comment did you mean? chooser',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    words: ['Which comment did you mean?']
  },
  {
    row: 'P996',
    title: 'Removal confirmation card',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    words: ["Remove quinn_x's message from Twitch?"]
  },
  {
    row: 'P997',
    title: 'Proposed post card',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    words: ['wants to post']
  },
  {
    row: 'P998',
    title: 'Milestone card Show on stream button',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    words: ['milestone', 'Show on stream']
  },
  {
    row: 'P999',
    title: 'Linked A and B card',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    words: ['Linked']
  },
  {
    row: 'P1000',
    title: 'Reconnect Twitch moderation row',
    kind: 'control',
    states: ['sm-sidekick-cards'],
    role: 'button',
    label: '^Reconnect Twitch to let Sidekick remove messages\\.$'
  },
  // P1002 is the talk control itself: its radio group named "{name} talks" and its three radios. Plain words matched
  // anything (the stage image's "Clock: Off air" carried "Off"), so each check names the role it reads.
  {
    row: 'P1002',
    title: 'Talk mode segmented control named Grum talks',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    role: 'radio-group',
    label: '^Grum talks$'
  },
  {
    row: 'P1002',
    title: 'Talk mode Bubble option (the selected stop)',
    kind: 'control',
    states: ['sm-sidekick-cards'],
    role: 'radio-button',
    label: '^Bubble$'
  },
  {
    row: 'P1002',
    title: 'Talk mode Off option',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    role: 'radio-button',
    label: '^Off$'
  },
  {
    row: 'P1002',
    title: 'Talk mode Suggest option',
    kind: 'text',
    states: ['sm-sidekick-cards'],
    role: 'radio-button',
    label: '^Suggest$'
  },
  {
    row: 'P1003',
    title: 'Clickable Greetings behaviour chip',
    kind: 'control',
    states: ['sm-sidekick-cards'],
    role: 'button',
    label: '^Greetings '
  },
  {
    row: 'P1005',
    title: 'Say something on stream input',
    kind: 'control',
    states: ['sm-cohost-triage'],
    role: 'text-input',
    label: '^Say something as '
  },
  {
    row: 'P1006',
    title: 'Person card popover View Premium button',
    kind: 'control',
    states: ['sm-person-card-popover'],
    role: 'button',
    label: '^View Premium$'
  },
  {
    row: 'P1006',
    title: 'Person card narrow dialog title',
    kind: 'text',
    states: ['sm-person-card-narrow-dialog'],
    words: ['About Casey']
  },
  {
    row: 'P1006',
    title: 'Person card Forget confirm dialog',
    kind: 'text',
    states: ['sm-person-card-forget-dialog'],
    words: ['Forget Casey?']
  },

  // Co-host triage accessibility & Shift+Backspace chip (P1259, P1261, P1262, P1268)
  {
    row: 'P1259',
    title: 'Co-host status pill interactive button',
    kind: 'control',
    states: ['sm-cohost-triage'],
    role: 'button',
    label: '^1 question$'
  },
  // One open question reads in the singular (both apps once had "1 new questions"); the label is exact, so the plural
  // never passes again.
  {
    row: 'P1259',
    title: 'Co-host status pill unread badge a11y node',
    kind: 'text',
    states: ['sm-cohost-triage'],
    role: 'status',
    label: '^1 new question$'
  },
  {
    row: 'P1261',
    title: 'Co-host triage list role and focusable container',
    kind: 'control',
    states: ['sm-cohost-triage'],
    role: 'list',
    label: 'Sidekick questions and flags'
  },
  {
    row: 'P1262',
    title: 'Answered from About you icon accessibility label',
    kind: 'text',
    states: ['sm-cohost-triage'],
    words: ['Answered from About you']
  },
  {
    row: 'P1268',
    title: 'Flagged row Remove from chat button with Shift+Backspace chip',
    kind: 'control',
    states: ['sm-cohost-triage'],
    role: 'button',
    label: '^Remove from chat$'
  }
]
