// Parity proof scenarios and rows for Avatar onboarding (P1077-P1093) and
// Alive creator (P1133-P1149). Uses local debug-only seeded state via
// `studio-avatar-parity-seed` with strict zero cloud AI spend.

const avatarTab = { tab: 'avatar' }
const CLEAR_SEED = [{ cmd: ['studio-avatar-parity-seed', { clear: true }], wait: 250 }]
const CLOSE_DIALOG = [{ key: 'Escape', wait: 250 }]

const READY_CAPS = {
  cohost: {
    avatar: { enabled: true, remainingToday: 12 },
    pet: { enabled: true, creationsRemainingThisMonth: 2, monthlyLimit: 3 },
    buddyLibrary: { limit: 10, count: 1 }
  }
}

const ZERO_AVATAR_CAPS = {
  cohost: {
    avatar: { enabled: true, remainingToday: 0 },
    pet: { enabled: true, creationsRemainingThisMonth: 2, monthlyLimit: 3 },
    buddyLibrary: { limit: 10, count: 1 }
  }
}

const READY_GATE = {
  signedIn: true,
  entitled: true,
  consented: true,
  capabilities: READY_CAPS
}

const SAMPLE_NOTES = {
  palette: ['mossy stone grey', 'warm amber lantern glow'],
  materials: ['carved granite', 'soft forest moss'],
  proportions: 'Stout round body, big expressive eyes, small stubby arms.',
  asymmetric: [{ feature: 'Small brass lantern', side: 'left' }]
}

const CREATION_NOTES = {
  buildId: 'smoke-build-1',
  step: 'reference',
  expired: false,
  pilotsAllowed: 3,
  sheetsRemaining: 8,
  redosRemaining: 4,
  pilotsUsed: 0,
  notes: SAMPLE_NOTES,
  pilot: null,
  pilotAccepted: false,
  sheets: [],
  build: null,
  running: null
}

const CREATION_PILOT = {
  ...CREATION_NOTES,
  step: 'pilot',
  pilotsUsed: 1,
  pilot: { sheet: 'pilot', version: 1, file: 'sources/pilot-v1.png', opaque: false }
}

const ALL_SHEET_KEYS = [
  'gaze-up2',
  'gaze-up1',
  'gaze-level',
  'gaze-down1',
  'gaze-down2',
  'reactions-a',
  'reactions-b',
  'extras'
]

const ALL_SHEETS_DONE = ALL_SHEET_KEYS.map((sheet) => ({
  sheet,
  version: 1,
  file: `sources/${sheet}-v1.png`,
  opaque: false
}))

const CREATION_BUILD_INCOMPLETE = {
  ...CREATION_PILOT,
  step: 'build',
  pilotAccepted: true,
  sheetsRemaining: 2,
  sheets: [
    { sheet: 'gaze-up1', version: 1, file: 'sources/gaze-up1-v1.png', opaque: true },
    { sheet: 'gaze-level', version: 1, file: 'sources/gaze-level-v1.png', opaque: false },
    { sheet: 'gaze-down1', version: 1, file: 'sources/gaze-down1-v1.png', opaque: false },
    { sheet: 'gaze-down2', version: 1, file: 'sources/gaze-down2-v1.png', opaque: false },
    { sheet: 'reactions-a', version: 1, file: 'sources/reactions-a-v1.png', opaque: false },
    { sheet: 'reactions-b', version: 1, file: 'sources/reactions-b-v1.png', opaque: false }
  ]
}

const CREATION_ALL_SHEETS_READY = {
  ...CREATION_PILOT,
  step: 'build',
  pilotAccepted: true,
  sheetsRemaining: 0,
  sheets: ALL_SHEETS_DONE,
  build: null
}

const CREATION_BUILD_FAILED = {
  ...CREATION_ALL_SHEETS_READY,
  build: {
    state: 'failed',
    fresh: false,
    finishedAt: '2026-11-30T02:00:00Z',
    error: {
      message: 'Could not align poses in Looking ahead.',
      sheet: 'gaze-level'
    }
  }
}

const CREATION_REVIEW = {
  ...CREATION_ALL_SHEETS_READY,
  step: 'review',
  build: {
    state: 'built',
    fresh: true,
    finishedAt: '2026-11-30T02:00:00Z',
    error: null
  }
}

export const SCENARIOS = [
  // Avatar onboarding dialog (P1077-P1093)
  {
    id: 'avatar-onboarding-step1-ready',
    open: avatarTab,
    steps: [
      {
        cmd: ['studio-avatar-parity-seed', { ...READY_GATE, onboarding: { open: true, step: 1 } }],
        wait: 400
      },
      // The first scene after the tab opens can catch the tab's own library sync, which keeps the gallery disabled.
      { gone: 'Syncing' }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-gate-sign-in',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            signedIn: false,
            entitled: false,
            consented: false,
            onboarding: { open: true, step: 1 }
          }
        ],
        wait: 350
      }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-gate-premium',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          { signedIn: true, entitled: false, consented: false, onboarding: { open: true, step: 1 } }
        ],
        wait: 350
      }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-gate-cloud-ai',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          { signedIn: true, entitled: true, consented: false, onboarding: { open: true, step: 1 } }
        ],
        wait: 350
      }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-gate-allowance',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            signedIn: true,
            entitled: true,
            consented: true,
            capabilities: ZERO_AVATAR_CAPS,
            onboarding: { open: true, step: 1 }
          }
        ],
        wait: 350
      }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-step2-describe',
    open: avatarTab,
    steps: [
      {
        cmd: ['studio-avatar-parity-seed', { ...READY_GATE, onboarding: { open: true, step: 1 } }],
        wait: 350
      },
      { click: { name: 'Create my own', role: 'button' }, wait: 350 },
      { click: { name: 'A tiny dragon in a hoodie', role: 'button' }, wait: 300 }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-step2-picture',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          { ...READY_GATE, onboarding: { open: true, step: 2, withPicture: true } }
        ],
        wait: 400
      }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-step3-personality',
    open: avatarTab,
    steps: [
      {
        cmd: ['studio-avatar-parity-seed', { ...READY_GATE, onboarding: { open: true, step: 2 } }],
        wait: 350
      },
      { click: { name: 'A tiny dragon in a hoodie', role: 'button' }, wait: 250 },
      { click: { name: 'Next', role: 'button' }, wait: 350 },
      {
        cmd: [
          'ui-set-value',
          {
            role: 'text-input',
            label: 'Name',
            within: { role: 'dialog', label: 'Give it a personality' },
            value: 'Spark'
          }
        ],
        wait: 250
      }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-step4-summary-failure',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            onboarding: { open: true, step: 2, failureCode: 'generation-failed' }
          }
        ],
        wait: 350
      },
      { click: { name: 'A tiny dragon in a hoodie', role: 'button' }, wait: 250 },
      { click: { name: 'Next', role: 'button' }, wait: 350 },
      {
        cmd: [
          'ui-set-value',
          {
            role: 'text-input',
            label: 'Name',
            within: { role: 'dialog', label: 'Give it a personality' },
            value: 'Spark'
          }
        ],
        wait: 250
      },
      { key: 'Enter', wait: 350 }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-step4-draft',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            onboarding: { open: true, step: 4, draft: true, draftName: 'Spark' }
          }
        ],
        wait: 450
      }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-onboarding-delete-confirm',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            onboarding: { open: true, step: 4, draft: true, draftName: 'Spark' }
          }
        ],
        wait: 400
      },
      { click: { name: 'Delete…', role: 'button' }, wait: 350 }
    ],
    close: [
      { key: 'Escape', wait: 200 },
      { key: 'Escape', wait: 200 }
    ],
    finally: CLEAR_SEED
  },

  // Alive creator (P1133-P1149)
  {
    id: 'avatar-creator-picture-persona',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          { ...READY_GATE, creator: { open: true, reference: 'persona' } }
        ],
        wait: 400
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-picture-upload',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          { ...READY_GATE, creator: { open: true, reference: 'persona' } }
        ],
        wait: 350
      },
      { click: { name: 'Upload', role: 'radio-button' }, wait: 300 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-notes',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_NOTES,
              problem: ['failed', 'Could not reach the cloud service. Try again.']
            }
          }
        ],
        wait: 400
      },
      { click: { name: 'Add a feature', role: 'button' }, wait: 300 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-expired',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: { ...CREATION_NOTES, expired: true }
            }
          }
        ],
        wait: 350
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-pilot',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_PILOT,
              syntheticPilot: true
            }
          }
        ],
        wait: 400
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-poses',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_BUILD_INCOMPLETE,
              sheetErrors: { 'gaze-up2': 'Sheet drawing interrupted.' }
            }
          }
        ],
        wait: 400
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-moves-ready',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_ALL_SHEETS_READY
            }
          }
        ],
        wait: 350
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-moves-building',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_ALL_SHEETS_READY,
              pending: 'build',
              build: {
                buildId: 'smoke-build-1',
                step: 'cutting',
                sheet: 'gaze-level',
                done: 3,
                total: 8
              }
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 450 }, wait: 200 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-moves-failed',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_BUILD_FAILED
            }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 450 }, wait: 200 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-check',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_REVIEW,
              syntheticAtlas: true,
              markAllExceptFirst: true
            }
          }
        ],
        wait: 400
      },
      { click: { name: 'Looks right, Looking up', role: 'button' }, wait: 300 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-save',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_REVIEW,
              syntheticAtlas: true,
              markAll: true,
              naming: true
            }
          }
        ],
        wait: 400
      }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'avatar-creator-cancel-confirm',
    open: avatarTab,
    steps: [
      {
        cmd: [
          'studio-avatar-parity-seed',
          {
            ...READY_GATE,
            creator: {
              open: true,
              creation: CREATION_NOTES
            }
          }
        ],
        wait: 350
      },
      { click: { name: 'Cancel creation', role: 'button' }, wait: 350 }
    ],
    close: CLOSE_DIALOG,
    finally: CLEAR_SEED
  }
]

export const PRIVATE_STATES = Object.freeze([])

export const ROWS = [
  // Avatar onboarding dialog (P1077-P1093)
  {
    row: 'P1077',
    title: 'Step 1 title "Meet your avatar"',
    kind: 'text',
    states: ['avatar-onboarding-step1-ready'],
    label: '^Meet your avatar$',
    role: 'dialog'
  },
  {
    row: 'P1077',
    title: 'Step 2 title "Describe it"',
    kind: 'text',
    states: ['avatar-onboarding-step2-describe'],
    label: '^Describe it$',
    role: 'dialog'
  },
  {
    row: 'P1077',
    title: 'Step 3 title "Give it a personality"',
    kind: 'text',
    states: ['avatar-onboarding-step3-personality'],
    label: '^Give it a personality$',
    role: 'dialog'
  },
  {
    row: 'P1077',
    title: 'Step 4 title "Create your avatar"',
    kind: 'text',
    states: ['avatar-onboarding-step4-summary-failure'],
    label: '^Create your avatar$',
    role: 'dialog'
  },
  {
    row: 'P1078',
    title: 'Step 1 gallery card "Use this one"',
    kind: 'control',
    states: ['avatar-onboarding-step1-ready'],
    label: '^Use this one, ',
    role: 'button'
  },
  {
    row: 'P1079',
    title: 'Step 1 "Create my own" button',
    kind: 'control',
    states: ['avatar-onboarding-step1-ready'],
    label: '^Create my own$',
    role: 'button'
  },
  {
    row: 'P1080',
    title: 'Step 2 "What does it look like?" textarea',
    kind: 'control',
    states: ['avatar-onboarding-step2-describe'],
    label: '^What does it look like\\?$',
    role: 'multiline-text-input'
  },
  {
    row: 'P1080',
    title: 'Step 2 example chip "A tiny dragon in a hoodie"',
    kind: 'control',
    states: ['avatar-onboarding-step2-describe'],
    label: '^A tiny dragon in a hoodie$',
    role: 'button'
  },
  {
    row: 'P1081',
    title: 'Step 2 "Choose a picture" button',
    kind: 'control',
    states: ['avatar-onboarding-step2-describe'],
    label: '^Choose a picture$',
    role: 'button'
  },
  {
    row: 'P1081',
    title: 'Step 2 "Remove" button with picture attached',
    kind: 'control',
    states: ['avatar-onboarding-step2-picture'],
    label: '^Remove$',
    role: 'button',
    id: 'avatar-onboarding-picture-remove'
  },
  {
    row: 'P1082',
    title: 'Step 3 "Name" input',
    kind: 'control',
    states: ['avatar-onboarding-step3-personality'],
    label: '^Name$',
    role: 'text-input'
  },
  {
    row: 'P1082',
    title: 'Step 3 "Personality" textarea',
    kind: 'control',
    states: ['avatar-onboarding-step3-personality'],
    label: '^Personality$',
    role: 'multiline-text-input'
  },
  {
    row: 'P1082',
    title: 'Step 3 "About you (optional)" textarea',
    kind: 'control',
    states: ['avatar-onboarding-step3-personality'],
    label: '^About you \\(optional\\)$',
    role: 'multiline-text-input'
  },
  {
    row: 'P1083',
    title: '"Back" button',
    kind: 'control',
    states: ['avatar-onboarding-step2-describe'],
    label: '^Back$',
    role: 'button'
  },
  {
    row: 'P1084',
    title: '"Skip for now" button',
    kind: 'control',
    states: ['avatar-onboarding-step3-personality'],
    label: '^Skip for now$',
    role: 'button'
  },
  {
    row: 'P1085',
    title: '"Next" button',
    kind: 'control',
    states: ['avatar-onboarding-step2-describe'],
    label: '^Next$',
    role: 'button'
  },
  {
    row: 'P1086',
    title: 'Step 4 summary "Look" row',
    kind: 'text',
    states: ['avatar-onboarding-step4-summary-failure'],
    label: '^Look: A tiny dragon in a hoodie$',
    role: 'group'
  },
  {
    row: 'P1086',
    title: 'Step 4 summary "Name" row (after Enter from Step 3)',
    kind: 'text',
    states: ['avatar-onboarding-step4-summary-failure'],
    label: '^Name: Spark$',
    role: 'group'
  },
  {
    row: 'P1086',
    title: 'Step 4 summary "Personality" row',
    kind: 'text',
    states: ['avatar-onboarding-step4-summary-failure'],
    label: '^Personality: ',
    role: 'group'
  },
  {
    row: 'P1086',
    title: 'Step 4 summary "About you" row',
    kind: 'text',
    states: ['avatar-onboarding-step4-summary-failure'],
    label: '^About you: ',
    role: 'group'
  },
  {
    row: 'P1087',
    title: '"Create my avatar" button',
    kind: 'control',
    states: ['avatar-onboarding-step4-summary-failure'],
    label: '^Create my avatar$',
    role: 'button'
  },
  {
    row: 'P1088',
    title: 'Draft live preview line "The new look, alive. Click it to react."',
    kind: 'text',
    states: ['avatar-onboarding-step4-draft'],
    label: '^The new look, alive\\. Click it to react\\.$',
    role: 'label'
  },
  {
    row: 'P1089',
    title: '"Make it Alive" button',
    kind: 'control',
    states: ['avatar-onboarding-step4-draft'],
    label: '^Make it Alive$',
    role: 'button'
  },
  {
    row: 'P1089',
    title: '"Use as my avatar" button',
    kind: 'control',
    states: ['avatar-onboarding-step4-draft'],
    label: '^Use as my avatar$',
    role: 'button'
  },
  {
    row: 'P1090',
    title: '"Delete…" button on draft',
    kind: 'control',
    states: ['avatar-onboarding-step4-draft'],
    label: '^Delete…$',
    role: 'button'
  },
  {
    row: 'P1090',
    title: 'Delete confirm "Delete Spark" button',
    kind: 'control',
    states: ['avatar-onboarding-delete-confirm'],
    label: '^Delete Spark$',
    role: 'button'
  },
  {
    row: 'P1090',
    title: 'Delete confirm "Keep it" button',
    kind: 'control',
    states: ['avatar-onboarding-delete-confirm'],
    label: '^Keep it$',
    role: 'button'
  },
  {
    row: 'P1091',
    title: '"Start a new one" button',
    kind: 'control',
    states: ['avatar-onboarding-step4-draft'],
    label: '^Start a new one$',
    role: 'button'
  },
  {
    row: 'P1092',
    title: 'Gate alert: Sign in',
    kind: 'control',
    states: ['avatar-onboarding-gate-sign-in'],
    label: '^Sign in$',
    role: 'button',
    id: 'avatar-onboarding-gate-action'
  },
  {
    row: 'P1092',
    title: 'Gate alert: View Premium',
    kind: 'control',
    states: ['avatar-onboarding-gate-premium'],
    label: '^View Premium$',
    role: 'button',
    id: 'avatar-onboarding-gate-action'
  },
  {
    row: 'P1092',
    title: 'Gate alert: Allow cloud AI',
    kind: 'control',
    states: ['avatar-onboarding-gate-cloud-ai'],
    label: '^Allow cloud AI$',
    role: 'button',
    id: 'avatar-onboarding-gate-action'
  },
  {
    row: 'P1092',
    title: 'Gate alert: daily allowance used',
    kind: 'text',
    states: ['avatar-onboarding-gate-allowance'],
    label: "^You've used today's images\\. You get more tomorrow\\.$",
    id: 'avatar-onboarding-gate'
  },
  {
    row: 'P1093',
    title: 'Failure alert "Couldn\'t draw the pictures…"',
    kind: 'text',
    states: ['avatar-onboarding-step4-summary-failure'],
    label: "^Couldn't draw the pictures\\."
  },

  // Alive creator (P1133-P1149)
  {
    row: 'P1133',
    title: 'Creator "Back" button',
    kind: 'control',
    states: ['avatar-creator-picture-persona'],
    label: '^Back$',
    role: 'button'
  },
  {
    row: 'P1133',
    title: 'Creator title "Create an Alive avatar"',
    kind: 'text',
    states: ['avatar-creator-picture-persona'],
    label: '^Create an Alive avatar$',
    role: 'label'
  },
  {
    row: 'P1133',
    title: 'Creator allowance line "2 of 3 left this month"',
    kind: 'text',
    states: ['avatar-creator-picture-persona'],
    label: '^2 of 3 left this month$',
    role: 'label'
  },
  {
    row: 'P1134',
    title: 'Step list group + steps (Picture/First poses/All poses/Check/Save)',
    kind: 'text',
    states: ['avatar-creator-picture-persona'],
    label: '^First poses$',
    role: 'label'
  },
  {
    row: 'P1134',
    title: 'Step list "All poses" label',
    kind: 'text',
    states: ['avatar-creator-picture-persona'],
    label: '^All poses$',
    role: 'label'
  },
  {
    row: 'P1134',
    title: 'Step list "Check" label',
    kind: 'text',
    states: ['avatar-creator-picture-persona'],
    label: '^Check$',
    role: 'label'
  },
  {
    row: 'P1135',
    title: 'Expired alert + "Start a new one" button',
    kind: 'control',
    states: ['avatar-creator-expired'],
    label: '^Start a new one$',
    role: 'button'
  },
  {
    row: 'P1136',
    title: '"My avatar\'s picture" segment',
    kind: 'control',
    states: ['avatar-creator-picture-persona'],
    label: "^My avatar's picture$",
    role: 'radio-button'
  },
  {
    row: 'P1136',
    title: '"Upload" segment',
    kind: 'control',
    states: ['avatar-creator-picture-upload'],
    label: '^Upload$',
    role: 'radio-button'
  },
  {
    row: 'P1137',
    title: '"New avatar…" button',
    kind: 'control',
    states: ['avatar-creator-picture-persona'],
    label: '^New avatar…$',
    role: 'button'
  },
  {
    row: 'P1137',
    title: '"Choose a picture…" button',
    kind: 'control',
    states: ['avatar-creator-picture-upload'],
    label: '^Choose a picture…$',
    role: 'button'
  },
  {
    row: 'P1138',
    title: '"Its colors are" input',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: '^Its colors are$',
    role: 'text-input'
  },
  {
    row: 'P1138',
    title: '"It\'s made of" input',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: "^It's made of$",
    role: 'text-input'
  },
  {
    row: 'P1138',
    title: '"Its proportions" textarea',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: '^Its proportions$',
    role: 'multiline-text-input'
  },
  {
    row: 'P1139',
    title: '"Feature 1" input',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: '^Feature 1$',
    role: 'text-input'
  },
  {
    row: 'P1139',
    title: '"Side of feature 1" select',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: '^Side of feature 1$',
    role: 'combo-box'
  },
  {
    row: 'P1139',
    title: '"Remove feature 1" button',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: '^Remove feature 1$',
    role: 'button'
  },
  {
    row: 'P1140',
    title: '"Add a feature" button + added "Feature 2"',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: '^Feature 2$',
    role: 'text-input'
  },
  {
    row: 'P1141',
    title: '"Use another picture" button',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: '^Use another picture$',
    role: 'button'
  },
  {
    row: 'P1142',
    title: '"First poses" pilot image',
    kind: 'text',
    states: ['avatar-creator-pilot'],
    label: '^First poses: Neutral, Turned left, Turned right, Laughing$',
    role: 'image'
  },
  {
    row: 'P1142',
    title: '"Draw them again (2 left)" button',
    kind: 'control',
    states: ['avatar-creator-pilot'],
    label: '^Draw them again \\(2 left\\)$',
    role: 'button'
  },
  {
    row: 'P1143',
    title: '"Poses" sheet "Try again" button on failed sheet',
    kind: 'control',
    states: ['avatar-creator-poses'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P1143',
    title: '"Poses" sheet "Redo" button on opaque sheet',
    kind: 'control',
    states: ['avatar-creator-poses'],
    label: '^Redo$',
    role: 'button'
  },
  {
    row: 'P1144',
    title: '"Moves" progress bar ("Making the moves")',
    kind: 'text',
    states: ['avatar-creator-moves-building'],
    label: '^Making the moves$',
    role: 'progress-indicator'
  },
  {
    row: 'P1144',
    title: '"Moves" failure "Redo Looking ahead" button',
    kind: 'control',
    states: ['avatar-creator-moves-failed'],
    label: '^Redo Looking ahead$',
    role: 'button'
  },
  {
    row: 'P1145',
    title: '"Check" row "Looks right" button',
    kind: 'control',
    states: ['avatar-creator-check'],
    label: '^Looks right, Looking up$',
    role: 'button'
  },
  {
    row: 'P1145',
    title: '"Check" row "Redo row" button',
    kind: 'control',
    states: ['avatar-creator-check'],
    label: '^Redo row, Looking up$',
    role: 'button'
  },
  {
    row: 'P1145',
    title: '"Check" counter "8 of 8 rows look right"',
    kind: 'text',
    states: ['avatar-creator-check'],
    label: '^8 of 8 rows look right$',
    role: 'label'
  },
  {
    row: 'P1146',
    title: '"Name it": "Name of the moves" input',
    kind: 'control',
    states: ['avatar-creator-save'],
    label: '^Name of the moves$',
    role: 'text-input'
  },
  {
    row: 'P1146',
    title: '"Name it": "Back to Check" button',
    kind: 'control',
    states: ['avatar-creator-save'],
    label: '^Back to Check$',
    role: 'button'
  },
  {
    row: 'P1147',
    title: 'Primary action "Read the picture"',
    kind: 'control',
    states: ['avatar-creator-picture-persona'],
    label: '^Read the picture$',
    role: 'button'
  },
  {
    row: 'P1147',
    title: 'Primary action "Looks like my avatar"',
    kind: 'control',
    states: ['avatar-creator-pilot'],
    label: '^Looks like my avatar$',
    role: 'button'
  },
  {
    row: 'P1147',
    title: 'Primary action "Draw the poses"',
    kind: 'control',
    states: ['avatar-creator-poses'],
    label: '^Draw the poses$',
    role: 'button'
  },
  {
    row: 'P1147',
    title: 'Primary action "Make the moves"',
    kind: 'control',
    states: ['avatar-creator-moves-ready'],
    label: '^Make the moves$',
    role: 'button'
  },
  {
    row: 'P1147',
    title: 'Primary action "Name it"',
    kind: 'control',
    states: ['avatar-creator-check'],
    label: '^Name it$',
    role: 'button'
  },
  {
    row: 'P1147',
    title: 'Primary action "Save and wear it"',
    kind: 'control',
    states: ['avatar-creator-save'],
    label: '^Save and wear it$',
    role: 'button'
  },
  {
    row: 'P1148',
    title: '"Cancel creation" button',
    kind: 'control',
    states: ['avatar-creator-notes'],
    label: '^Cancel creation$',
    role: 'button'
  },
  {
    row: 'P1148',
    title: 'Cancel confirm "Cancel this creation?" dialog',
    kind: 'text',
    states: ['avatar-creator-cancel-confirm'],
    label: '^Cancel this creation\\?$',
    role: 'dialog'
  },
  {
    row: 'P1148',
    title: 'Cancel confirm "Keep it" button',
    kind: 'control',
    states: ['avatar-creator-cancel-confirm'],
    label: '^Keep it$',
    role: 'button'
  },
  {
    row: 'P1149',
    title: 'Creator problem alert',
    kind: 'text',
    states: ['avatar-creator-notes'],
    label: '^Could not reach the cloud service\\. Try again\\.$'
  }
]
