// Parity proof scenarios and rows for Studio runtime alerts (P171-P175: Open Library is pressed and lands on the
// Library; Dismiss is pressed and the notice goes),
// Cloud resume notice + End livestream dialog (P183-P187), and empty Takeover
// state (P269). Uses the debug-only allowlisted `studio-notices-seed` command.

const clearNotices = [{ cmd: ['studio-notices-seed', { clear: true }] }]

export const SCENARIOS = [
  {
    id: 'studio-runtime-failed',
    steps: [
      {
        cmd: [
          'studio-notices-seed',
          {
            clear: true,
            runtimeNotice: 'failed'
          }
        ]
      }
    ],
    finally: clearNotices
  },
  {
    id: 'studio-runtime-audio',
    steps: [
      {
        cmd: [
          'studio-notices-seed',
          {
            clear: true,
            runtimeNotice: 'microphone'
          }
        ]
      }
    ],
    finally: clearNotices
  },
  // P173: Open Library opens the Library (back to the Studio after).
  {
    id: 'studio-runtime-open-library',
    steps: [
      { cmd: ['studio-notices-seed', { clear: true, runtimeNotice: 'failed' }], wait: 600 },
      { click: { id: 'session-runtime-open-library', role: 'button' }, wait: 900 },
      { check: { has: [{ role: 'heading', label: 'Library' }], timeoutMs: 4000 }, wait: 0 }
    ],
    finally: [{ cmd: ['open-tab', { tab: 'studio' }], wait: 800 }, ...clearNotices]
  },
  // P175: Dismiss clears the notice.
  {
    id: 'studio-runtime-dismissed',
    steps: [
      { cmd: ['studio-notices-seed', { clear: true, runtimeNotice: 'failed' }], wait: 600 },
      { click: { id: 'session-runtime-dismiss', role: 'button' }, wait: 600 },
      { check: { lacks: ['Recording stopped unexpectedly'], timeoutMs: 3000 }, wait: 0 }
    ],
    finally: clearNotices
  },
  {
    id: 'studio-cloud-resume-live',
    steps: [
      {
        cmd: [
          'studio-notices-seed',
          {
            clear: true,
            cloudResume: 'live'
          }
        ]
      }
    ],
    finally: clearNotices
  },
  {
    id: 'studio-cloud-resume-waiting',
    steps: [
      {
        cmd: [
          'studio-notices-seed',
          {
            clear: true,
            cloudResume: 'waiting'
          }
        ]
      }
    ],
    finally: clearNotices
  },
  {
    id: 'studio-cloud-end-dialog',
    steps: [
      {
        cmd: [
          'studio-notices-seed',
          {
            clear: true,
            cloudResume: 'live'
          }
        ]
      },
      { click: { name: 'End livestream' } }
    ],
    finally: [
      { click: { name: 'Keep streaming', role: 'button' }, opt: true, wait: 400 },
      { key: 'Escape', wait: 350 },
      ...clearNotices
    ]
  },
  {
    id: 'studio-takeover-empty',
    steps: [
      {
        cmd: [
          'studio-notices-seed',
          {
            clear: true,
            emptyTakeovers: true
          }
        ]
      }
    ],
    finally: clearNotices
  }
]

export const ROWS = [
  {
    row: 'P171',
    title: 'Runtime alert (destructive, role=alert)',
    kind: 'text',
    states: ['studio-runtime-failed'],
    id: 'session-runtime-notice',
    label: '^Recording stopped unexpectedly$',
    role: 'alert'
  },
  {
    row: 'P171',
    title: 'Runtime alert backend failure message',
    kind: 'text',
    states: ['studio-runtime-failed'],
    id: 'session-runtime-message',
    label: '^Recording stopped because the encoder hit a disk error\\.$',
    role: null
  },
  {
    row: 'P171',
    title: 'Runtime alert (warning, role=alert)',
    kind: 'text',
    states: ['studio-runtime-audio'],
    id: 'session-runtime-notice',
    label: "^Microphone audio couldn't be recorded$",
    role: 'alert'
  },
  {
    row: 'P171',
    title: 'Runtime alert microphone warning message',
    kind: 'text',
    states: ['studio-runtime-audio'],
    id: 'session-runtime-message',
    label: '^Your microphone stopped sending audio during the recording\\.$',
    role: null
  },
  {
    row: 'P172',
    title: '"Open Audio" button on microphone runtime alert',
    kind: 'control',
    states: ['studio-runtime-audio'],
    id: 'session-runtime-open-audio',
    label: '^Open Audio$',
    role: 'button'
  },
  {
    row: 'P174',
    title: '"Show in Finder" reveal button on failed recording alert',
    kind: 'control',
    states: ['studio-runtime-failed'],
    id: 'session-runtime-reveal',
    label: '^Show in (Finder|Explorer|folder)$',
    role: 'button'
  },
  {
    row: 'P173',
    title: '"Open Library" on the failed recording alert',
    kind: 'control',
    states: ['studio-runtime-failed'],
    id: 'session-runtime-open-library',
    label: '^Open Library$',
    role: 'button'
  },
  {
    row: 'P173',
    title: 'Pressed, the Library opens',
    kind: 'text',
    states: ['studio-runtime-open-library'],
    label: '^Library$',
    role: 'heading'
  },
  {
    row: 'P175',
    title: '"Dismiss" on the failed recording alert',
    kind: 'control',
    states: ['studio-runtime-failed'],
    id: 'session-runtime-dismiss',
    label: '^Dismiss$',
    role: 'button'
  },
  {
    row: 'P175',
    title: 'Pressed, the notice goes (the Studio stays)',
    kind: 'text',
    states: ['studio-runtime-dismissed'],
    label: '^Record$',
    role: 'button'
  },
  {
    row: 'P183',
    title: 'Notice "You\'re still live through Videorc Cloud."',
    kind: 'text',
    states: ['studio-cloud-resume-live'],
    id: 'cloud-resume-notice',
    label: "^You're still live through Videorc Cloud\\.$",
    role: 'status'
  },
  {
    row: 'P183',
    title: 'Cloud resume notice detail line',
    kind: 'text',
    states: ['studio-cloud-resume-live'],
    id: 'cloud-resume-detail',
    label: '^Your guests are still on\\. Viewers see Be right back until you resume\\.$',
    role: null
  },
  {
    row: 'P184',
    title: 'Continue pointer text (selectable)',
    kind: 'text',
    states: ['studio-cloud-resume-waiting'],
    id: 'cloud-continue-pointer',
    label: '^On your phone, open videorc\\.com/live/continue\\.$',
    role: 'status'
  },
  {
    row: 'P185',
    title: '"Resume" action on live cloud show',
    kind: 'control',
    states: ['studio-cloud-resume-live'],
    id: 'cloud-resume',
    label: '^Resume$',
    role: 'button'
  },
  {
    row: 'P185',
    title: '"Continue here" action on waiting cloud show',
    kind: 'control',
    states: ['studio-cloud-resume-waiting'],
    id: 'cloud-resume',
    label: '^Continue here$',
    role: 'button'
  },
  {
    row: 'P186',
    title: '"End livestream" action opens confirmation',
    kind: 'control',
    states: ['studio-cloud-resume-live'],
    id: 'cloud-end',
    label: '^End livestream$',
    role: 'button'
  },
  {
    row: 'P187',
    title: 'Dialog "End livestream?"',
    kind: 'text',
    states: ['studio-cloud-end-dialog'],
    label: '^End livestream\\?$',
    role: 'dialog'
  },
  {
    row: 'P187',
    title: 'Dialog "Keep streaming" cancel action',
    kind: 'control',
    states: ['studio-cloud-end-dialog'],
    id: 'shell-confirm-cancel',
    label: '^Keep streaming$',
    role: 'button'
  },
  {
    row: 'P187',
    title: 'Dialog "End livestream" confirm action',
    kind: 'control',
    states: ['studio-cloud-end-dialog'],
    id: 'shell-confirm-action',
    label: '^End livestream$',
    role: 'button'
  },
  {
    row: 'P269',
    title: 'Empty "No takeovers yet." text',
    kind: 'text',
    states: ['studio-takeover-empty'],
    label: '^No takeovers yet\\.$',
    role: null
  },
  {
    row: 'P269',
    title: '"Add in Images" empty-state action',
    kind: 'control',
    states: ['studio-takeover-empty'],
    id: 'takeover-add-in-images',
    label: '^Add in Images$',
    role: 'button'
  }
]
