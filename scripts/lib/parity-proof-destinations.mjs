// Parity proof scenarios and rows for Destinations:
// YouTube consent dialog (P730-P733), Category combobox (P753-P757),
// Thumbnail field (P758-P763), and Chat command dialog (P808-P813).

const destinationsTab = { tab: 'streaming' }

const YOUTUBE_CREDS = [
  {
    platform: 'youtube',
    ready: true,
    clientIdSource: 'default'
  }
]

const TWITCH_ACCOUNT = [
  {
    id: 'smoke-twitch-acc',
    platform: 'twitch',
    accountId: 'smoke-twitch-1',
    accountLabel: 'SmokeTwitch',
    status: 'connected'
  }
]

// The thumbnail field shows only while a YouTube destination is on, and takes a file only once the YouTube account
// is signed in (Electron's `ThumbnailField`, `disabled={disabled || !youtubeSignedIn}`).
const YOUTUBE_ACCOUNT = [
  {
    id: 'smoke-youtube-acc',
    platform: 'youtube',
    accountId: 'smoke-youtube-1',
    accountLabel: 'SmokeYouTube',
    status: 'connected'
  }
]

const CATEGORY_RESULTS = [
  { id: '509658', name: 'Just Chatting' },
  { id: '1469308723', name: 'Software and Game Development' }
]

const YOUTUBE_OAUTH_TARGET = {
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streaming: {
          targets: [
            {
              id: 'youtube-default',
              platform: 'youtube',
              label: 'YouTube',
              enabled: true,
              authMode: 'oauth'
            },
            {
              id: 'twitch-default',
              platform: 'twitch',
              label: 'Twitch',
              enabled: false
            }
          ]
        }
      }
    }
  ],
  wait: 300
}

// The category picker is inside Twitch's own details row, which opens by itself only when the row has an issue: open
// it unless the picker is already showing.
const OPEN_TWITCH_DETAILS = {
  cmd: ['ui-click', { id: 'stream-details-twitch', role: 'button' }],
  unless: 'Choose a category…',
  wait: 400
}

const ENABLE_TWITCH_TARGET = {
  cmd: [
    'studio-capture-configure',
    {
      config: {
        streaming: {
          targets: [
            {
              id: 'youtube-default',
              platform: 'youtube',
              label: 'YouTube',
              enabled: true,
              authMode: 'oauth'
            },
            {
              id: 'twitch-default',
              platform: 'twitch',
              label: 'Twitch',
              enabled: true,
              authMode: 'oauth'
            }
          ]
        }
      }
    }
  ],
  wait: 350
}

const DISABLE_TWITCH_TARGET = YOUTUBE_OAUTH_TARGET

const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 200 }

const CLEAR_SEED = [
  {
    cmd: ['studio-destinations-parity-seed', { clear: true, clearChatCommands: true }],
    wait: 300
  },
  DISABLE_TWITCH_TARGET
]

const closeCancel = [
  { click: { name: 'Cancel', role: 'button' }, opt: true, wait: 350 },
  { key: 'Escape', wait: 250 }
]

const closeCategoryPopover = [
  {
    cmd: ['ui-set-value', { role: 'text-input', label: 'Search categories…', value: '' }],
    optional: true,
    wait: 200
  },
  { key: 'Escape', wait: 300 }
]

const LONG_X_REPLY =
  'I am learning Go because it builds fast native tools and keeps concurrent services straightforward to read and ship every single day now.'

export const SCENARIOS = [
  {
    id: 'dest-youtube-consent-initial',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      YOUTUBE_OAUTH_TARGET,
      {
        cmd: ['studio-destinations-parity-seed', { clear: true, credentials: YOUTUBE_CREDS }],
        wait: 300
      },
      { click: { name: 'Connect YouTube', role: 'button' }, wait: 450 }
    ],
    close: closeCancel,
    finally: [...closeCancel, ...CLEAR_SEED]
  },
  {
    id: 'dest-youtube-consent-accepted',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      YOUTUBE_OAUTH_TARGET,
      {
        cmd: ['studio-destinations-parity-seed', { clear: true, credentials: YOUTUBE_CREDS }],
        wait: 300
      },
      { click: { name: 'Connect YouTube', role: 'button' }, wait: 450 },
      {
        click: {
          name: 'I agree to the Videorc and YouTube terms and want to connect my YouTube account.',
          role: 'check-box'
        },
        wait: 350
      }
    ],
    close: closeCancel,
    finally: [...closeCancel, { click: { name: 'YouTube' }, opt: true, wait: 250 }, ...CLEAR_SEED]
  },
  {
    id: 'dest-category-empty',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      ENABLE_TWITCH_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            accounts: TWITCH_ACCOUNT,
            categorySearch: { pending: false, results: CATEGORY_RESULTS }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 600 }, wait: 350 },
      OPEN_TWITCH_DETAILS,
      { click: { name: 'Choose a category…', role: 'button' }, wait: 400 }
    ],
    close: closeCategoryPopover,
    finally: [...closeCategoryPopover, ...CLEAR_SEED]
  },
  {
    id: 'dest-category-searching',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      ENABLE_TWITCH_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            accounts: TWITCH_ACCOUNT,
            categorySearch: { pending: true, results: [] }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 600 }, wait: 350 },
      OPEN_TWITCH_DETAILS,
      { click: { name: 'Choose a category…', role: 'button' }, wait: 400 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Search categories…', value: 'co' }],
        wait: 500
      }
    ],
    close: closeCategoryPopover,
    finally: [...closeCategoryPopover, ...CLEAR_SEED]
  },
  {
    id: 'dest-category-no-match',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      ENABLE_TWITCH_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            accounts: TWITCH_ACCOUNT,
            categorySearch: { pending: false, results: CATEGORY_RESULTS }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 600 }, wait: 350 },
      OPEN_TWITCH_DETAILS,
      { click: { name: 'Choose a category…', role: 'button' }, wait: 400 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Search categories…', value: 'zzzz' }],
        wait: 550
      }
    ],
    close: closeCategoryPopover,
    finally: [...closeCategoryPopover, ...CLEAR_SEED]
  },
  {
    id: 'dest-category-results-and-clear',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      ENABLE_TWITCH_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            accounts: TWITCH_ACCOUNT,
            categorySearch: { pending: false, results: CATEGORY_RESULTS },
            twitchCategory: { id: '509658', name: 'Just Chatting' }
          }
        ],
        wait: 350
      },
      { scroll: { dy: 600 }, wait: 350 },
      { ...OPEN_TWITCH_DETAILS, unless: 'Just Chatting' },
      { click: { name: 'Just Chatting', role: 'button' }, wait: 400 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Search categories…', value: 'dev' }],
        wait: 550
      }
    ],
    close: closeCategoryPopover,
    finally: [...closeCategoryPopover, ...CLEAR_SEED]
  },
  {
    id: 'dest-thumbnail-empty',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      YOUTUBE_OAUTH_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          { clear: true, accounts: YOUTUBE_ACCOUNT, thumbnailAssetId: null, thumbnailError: null }
        ],
        wait: 350
      },
      { scroll: { dy: 450 }, wait: 350 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'dest-thumbnail-preview-16x9',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      YOUTUBE_OAUTH_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            accounts: YOUTUBE_ACCOUNT,
            thumbnailAssetId: 'smoke-thumb-16x9',
            thumbnailError: null
          }
        ],
        wait: 400
      },
      { scroll: { dy: 450 }, wait: 400 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'dest-thumbnail-non-16x9',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      YOUTUBE_OAUTH_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            accounts: YOUTUBE_ACCOUNT,
            thumbnailAssetId: 'smoke-thumb-square',
            thumbnailError: null
          }
        ],
        wait: 400
      },
      { scroll: { dy: 450 }, wait: 400 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'dest-thumbnail-missing-and-error',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      {
        cmd: [
          'studio-destinations-parity-seed',
          {
            clear: true,
            thumbnailAssetId: 'smoke-thumb-missing',
            thumbnailError: 'Choose a JPEG or PNG image.'
          }
        ],
        wait: 400
      },
      { scroll: { dy: 450 }, wait: 400 }
    ],
    finally: CLEAR_SEED
  },
  {
    id: 'dest-chat-command-add',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      YOUTUBE_OAUTH_TARGET,
      {
        cmd: [
          'studio-destinations-parity-seed',
          { clear: true, accounts: YOUTUBE_ACCOUNT, clearChatCommands: true }
        ],
        wait: 300
      },
      { scroll: { dy: 600 }, wait: 350 },
      { click: { name: 'Add command…', role: 'button' }, wait: 450 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Name', value: '!go' }],
        wait: 250
      },
      {
        cmd: [
          'ui-set-value',
          { role: 'text-input', label: 'Description', value: "why I'm learning Go" }
        ],
        wait: 250
      },
      {
        cmd: [
          'ui-set-value',
          { role: 'multiline-text-input', label: 'Reply', value: LONG_X_REPLY }
        ],
        wait: 350
      }
    ],
    close: closeCancel,
    finally: [...closeCancel, ...CLEAR_SEED]
  },
  {
    id: 'dest-chat-command-edit',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      {
        cmd: ['studio-destinations-parity-seed', { clear: true, clearChatCommands: true }],
        wait: 300
      },
      { scroll: { dy: 600 }, wait: 350 },
      { click: { name: 'Add command…', role: 'button' }, wait: 450 },
      {
        cmd: ['ui-set-value', { role: 'text-input', label: 'Name', value: '!go' }],
        wait: 250
      },
      {
        cmd: [
          'ui-set-value',
          { role: 'text-input', label: 'Description', value: "why I'm learning Go" }
        ],
        wait: 250
      },
      {
        cmd: [
          'ui-set-value',
          { role: 'multiline-text-input', label: 'Reply', value: 'Check the pinned link.' }
        ],
        wait: 250
      },
      { click: { name: 'Reply', role: 'multiline-text-input' }, wait: 200 },
      { key: 'Enter', mods: ['Meta'], wait: 600 },
      { click: { name: '!go' }, wait: 450 }
    ],
    close: [
      ...closeCancel,
      {
        cmd: ['studio-destinations-parity-seed', { clearChatCommands: true }],
        wait: 300
      }
    ],
    finally: [...closeCancel, ...CLEAR_SEED]
  }
]

export const ROWS = [
  // YouTube consent dialog (P730-P733)
  {
    row: 'P730',
    title: 'Dialog "Connect YouTube to Videorc"',
    kind: 'text',
    states: ['dest-youtube-consent-initial'],
    label: '^Connect YouTube to Videorc$',
    role: 'dialog'
  },
  {
    row: 'P731',
    title: '"Privacy Policy" link button',
    kind: 'control',
    states: ['dest-youtube-consent-initial'],
    label: '^Privacy Policy$',
    role: 'button'
  },
  {
    row: 'P731',
    title: '"Videorc Terms" link button',
    kind: 'control',
    states: ['dest-youtube-consent-initial'],
    label: '^Videorc Terms$',
    role: 'button'
  },
  {
    row: 'P731',
    title: '"YouTube Terms" link button',
    kind: 'control',
    states: ['dest-youtube-consent-initial'],
    label: '^YouTube Terms$',
    role: 'button'
  },
  {
    row: 'P731',
    title: '"Google Privacy" link button',
    kind: 'control',
    states: ['dest-youtube-consent-initial'],
    label: '^Google Privacy$',
    role: 'button'
  },
  {
    row: 'P732',
    title: '"I agree to the Videorc and YouTube terms…" checkbox',
    kind: 'control',
    states: ['dest-youtube-consent-initial', 'dest-youtube-consent-accepted'],
    label: '^I agree to the Videorc and YouTube terms and want to connect my YouTube account\\.$',
    role: 'check-box'
  },
  {
    row: 'P733',
    title: '"Cancel" button in YouTube consent dialog',
    kind: 'control',
    states: ['dest-youtube-consent-initial'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P733',
    title: '"Continue to Google" button enabled after consent checkbox',
    kind: 'control',
    states: ['dest-youtube-consent-accepted'],
    label: '^Continue to Google$',
    role: 'button'
  },

  // Category combobox (P753-P757)
  {
    row: 'P753',
    title: 'Trigger "Choose a category…"',
    kind: 'control',
    states: ['dest-category-empty'],
    label: '^Choose a category…$',
    role: 'button'
  },
  {
    row: 'P754',
    title: '"Search categories…" input',
    kind: 'control',
    states: ['dest-category-results-and-clear'],
    label: '^Search categories…$',
    role: 'text-input'
  },
  {
    row: 'P755',
    title: 'Category result item "Software and Game Development"',
    kind: 'control',
    states: ['dest-category-results-and-clear'],
    label: '^Software and Game Development$',
    role: 'button'
  },
  {
    row: 'P756',
    title: '"Clear category" button',
    kind: 'control',
    states: ['dest-category-results-and-clear'],
    label: '^Clear category$',
    role: 'button'
  },
  {
    row: 'P757',
    title: 'Status "Type 2 or more letters to search."',
    kind: 'text',
    states: ['dest-category-empty'],
    label: '^Type 2 or more letters to search\\.$',
    role: null
  },
  {
    row: 'P757',
    title: 'Status "Searching…"',
    kind: 'text',
    states: ['dest-category-searching'],
    label: '^Searching…$',
    role: null
  },
  {
    row: 'P757',
    title: 'Status "No categories match."',
    kind: 'text',
    states: ['dest-category-no-match'],
    label: '^No categories match\\.$',
    role: null
  },

  // Thumbnail field (P758-P763)
  {
    row: 'P758',
    title: 'Thumbnail preview image ("Livestream thumbnail")',
    kind: 'text',
    states: ['dest-thumbnail-preview-16x9'],
    label: '^Livestream thumbnail$',
    role: 'image'
  },
  {
    row: 'P759',
    title: '"Choose thumbnail…" button when no thumbnail set',
    kind: 'control',
    states: ['dest-thumbnail-empty'],
    label: '^Choose thumbnail…$',
    role: 'button'
  },
  {
    row: 'P759',
    title: '"Replace thumbnail…" button when thumbnail set',
    kind: 'control',
    states: ['dest-thumbnail-preview-16x9'],
    label: '^Replace thumbnail…$',
    role: 'button'
  },
  {
    row: 'P760',
    title: '"Remove thumbnail" button',
    kind: 'control',
    states: ['dest-thumbnail-preview-16x9'],
    label: '^Remove thumbnail$',
    role: 'button'
  },
  {
    row: 'P761',
    title: '"The thumbnail file is missing. Choose it again." notice',
    kind: 'text',
    states: ['dest-thumbnail-missing-and-error'],
    label: '^The thumbnail file is missing\\. Choose it again\\.$',
    role: null
  },
  {
    row: 'P762',
    title: '"This image isn\'t 16:9. YouTube will add bars." aspect warning',
    kind: 'text',
    states: ['dest-thumbnail-non-16x9'],
    label: "^This image isn't 16:9\\. YouTube will add bars\\.$",
    role: null
  },
  {
    row: 'P763',
    title: 'Thumbnail import error alert line',
    kind: 'text',
    states: ['dest-thumbnail-missing-and-error'],
    label: '^Choose a JPEG or PNG image\\.$',
    role: 'alert'
  },

  // Chat command dialog (P808-P813)
  {
    row: 'P808',
    title: 'Dialog title "Add command"',
    kind: 'text',
    states: ['dest-chat-command-add'],
    label: '^Add command$',
    role: 'dialog'
  },
  {
    row: 'P808',
    title: 'Dialog title "Edit !go"',
    kind: 'text',
    states: ['dest-chat-command-edit'],
    label: '^Edit !go$',
    role: 'dialog'
  },
  {
    row: 'P809',
    title: '"!" prefix addon on Name field',
    kind: 'text',
    states: ['dest-chat-command-add'],
    label: '^!$',
    role: null
  },
  {
    row: 'P809',
    title: '"Name" input',
    kind: 'control',
    states: ['dest-chat-command-add'],
    label: '^Name$',
    role: 'text-input'
  },
  {
    row: 'P810',
    title: '"Description" input',
    kind: 'control',
    states: ['dest-chat-command-add'],
    label: '^Description$',
    role: 'text-input'
  },
  {
    row: 'P811',
    title: '"Reply" textarea',
    kind: 'control',
    states: ['dest-chat-command-add'],
    label: '^Reply$',
    role: 'multiline-text-input'
  },
  {
    row: 'P811',
    title: 'Reply room counter ("33 characters left")',
    kind: 'text',
    states: ['dest-chat-command-add'],
    label: '^\\d+ characters? left$',
    role: null
  },
  {
    row: 'P811',
    title: '"X gets this in 2 posts." note',
    kind: 'text',
    states: ['dest-chat-command-add'],
    label: '^X gets this in 2 posts\\.$',
    role: null
  },
  {
    row: 'P812',
    title: '"Preview" label',
    kind: 'text',
    states: ['dest-chat-command-add'],
    label: '^Preview$',
    role: 'label'
  },
  {
    row: 'P812',
    title: 'Preview "@viewer" mention + reply preview',
    kind: 'text',
    states: ['dest-chat-command-add'],
    label: '^@viewer I am learning Go because',
    role: 'group'
  },
  {
    row: 'P813',
    title: '"Cancel" button in Chat command dialog',
    kind: 'control',
    states: ['dest-chat-command-add'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P813',
    title: '"Save" button in Chat command dialog',
    kind: 'control',
    states: ['dest-chat-command-add'],
    label: '^Save$',
    role: 'button'
  }
]
