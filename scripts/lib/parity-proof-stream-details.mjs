// Parity proof scenarios and rows for Stream details → Details for each destination (P738, P739,
// P740, P744, P746), with the Needs attention state of a row whose own title has an issue. Fake
// destinations on an isolated profile; only i-needs-attention saves, and its close saves back.

const destinationsTab = { tab: 'streaming' }

const configure = (targets) => ({
  cmd: ['studio-capture-configure', { config: { streaming: { targets } } }],
  wait: 700
})
const manual = (id, platform, label) => ({
  id,
  platform,
  label,
  enabled: true,
  authMode: 'manual-rtmp',
  serverUrl: 'rtmp://127.0.0.1/live',
  streamKeyPresent: true
})
const custom = manual('custom-proof', 'custom', 'Custom RTMP')
const natives = [
  manual('youtube-proof', 'youtube', 'YouTube'),
  manual('twitch-proof', 'twitch', 'Twitch'),
  manual('kick-proof', 'kick', 'Kick'),
  manual('x-proof', 'x', 'X')
]
const SCROLL_TOP = { scroll: { dy: -3000 }, wait: 250 }
const toDetails = { scroll: { dy: 450 }, wait: 450 }
const restore = [configure([custom])]

export const SCENARIOS = [
  {
    id: 'i-none-on',
    open: destinationsTab,
    steps: [SCROLL_TOP, configure([custom]), toDetails],
    finally: restore
  },
  {
    id: 'i-rows-closed',
    open: destinationsTab,
    steps: [SCROLL_TOP, configure(natives), toDetails],
    finally: restore
  },
  {
    id: 'i-youtube-custom-and-kids',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      configure(natives),
      toDetails,
      { cmd: ['ui-click', { id: 'stream-details-youtube', role: 'button' }], wait: 500 },
      {
        cmd: ['ui-click', { label: 'Custom title and description for YouTube', role: 'switch' }],
        wait: 400
      },
      { cmd: ['ui-click', { label: 'Made for kids', role: 'switch' }], wait: 500 }
    ],
    // The next look replays the steps: put both switches back and close the row.
    close: [
      { cmd: ['ui-click', { label: 'Made for kids', role: 'switch' }], optional: true, wait: 300 },
      {
        cmd: ['ui-click', { label: 'Custom title and description for YouTube', role: 'switch' }],
        optional: true,
        wait: 300
      },
      {
        cmd: ['ui-click', { id: 'stream-details-youtube', role: 'button' }],
        optional: true,
        wait: 400
      }
    ],
    finally: restore
  },
  {
    id: 'i-twitch-language',
    open: destinationsTab,
    steps: [
      SCROLL_TOP,
      configure(natives),
      toDetails,
      { cmd: ['ui-click', { id: 'stream-details-twitch', role: 'button' }], wait: 500 },
      { click: { role: 'combo-box', name: 'Twitch Language' }, wait: 400 },
      // The first option, always on screen in the list (German sits below its fold).
      { click: { role: 'list-box-option', name: 'Arabic' }, wait: 500 }
    ],
    close: [
      { key: 'Escape', wait: 200 },
      {
        cmd: ['ui-click', { id: 'stream-details-twitch', role: 'button' }],
        optional: true,
        wait: 400
      }
    ],
    finally: [{ key: 'Escape', wait: 200 }, ...restore]
  }
]

// A destination whose own title has an issue (the backend's one per-destination check: a custom
// title can't be empty): its row keeps the Needs attention mark and stays open even when its header
// is pressed (P738). A covered window draws each change only on the next input, so a neutral hover
// follows each step.
const HOVER = { cmd: ['ui-hover', { label: 'Destinations', role: 'button' }], wait: 400 }
const YOUTUBE_HEADER = {
  cmd: ['ui-click', { id: 'stream-details-youtube', role: 'button' }],
  wait: 500
}
const CUSTOM_SWITCH = {
  cmd: ['ui-click', { label: 'Custom title and description for YouTube', role: 'switch' }],
  wait: 400
}
// Save sits at the top of Stream details; saving closes the rows, so the walk comes back down.
const SAVE_DETAILS = [
  { scroll: { dy: -3000 }, wait: 400 },
  HOVER,
  { cmd: ['ui-click', { id: 'stream-details-save', role: 'button' }], wait: 1500 },
  HOVER,
  toDetails,
  HOVER
]
SCENARIOS.push({
  id: 'i-needs-attention',
  open: destinationsTab,
  steps: [
    SCROLL_TOP,
    configure(natives),
    toDetails,
    HOVER,
    YOUTUBE_HEADER,
    HOVER,
    // Custom title on, its own title left empty, then Save.
    CUSTOM_SWITCH,
    HOVER,
    ...SAVE_DETAILS,
    // Pressing the header doesn't close a row with an issue.
    YOUTUBE_HEADER,
    HOVER
  ],
  // The next look replays the steps from a clean start: custom title off and saved, which clears
  // the issue and closes the row. No header press here: it would leave the row open, and the next
  // look's press would close it.
  close: [{ ...CUSTOM_SWITCH, optional: true }, HOVER, ...SAVE_DETAILS],
  finally: restore
})

export const ROWS = [
  {
    row: 'P739',
    title: '"Turn on YouTube, Twitch, Kick or X…" line',
    kind: 'text',
    states: ['i-none-on'],
    label: '^Turn on YouTube, Twitch, Kick or X in Destinations to set details for each\\.$',
    role: null
  },
  {
    row: 'P738',
    title: '"Details for each destination" accordion',
    kind: 'text',
    states: ['i-rows-closed'],
    label: '^Details for each destination$',
    role: 'group'
  },
  {
    row: 'P738',
    title: 'YouTube row with its summary',
    kind: 'control',
    states: ['i-rows-closed'],
    label: '^YouTube, Shared title · ',
    role: 'button'
  },
  {
    row: 'P738',
    title: 'X row with its summary',
    kind: 'control',
    states: ['i-rows-closed'],
    label: '^X, Shared title · Announces$',
    role: 'button'
  },
  {
    row: 'P740',
    title: '"Custom title and description" switch',
    kind: 'control',
    states: ['i-youtube-custom-and-kids'],
    label: '^Custom title and description for YouTube$',
    role: 'switch'
  },
  {
    row: 'P740',
    title: 'Custom on: the YouTube title box',
    kind: 'control',
    states: ['i-youtube-custom-and-kids'],
    label: '^YouTube Title$',
    role: 'text-input'
  },
  {
    row: 'P744',
    title: '"Made for kids" switch',
    kind: 'control',
    states: ['i-youtube-custom-and-kids'],
    label: '^Made for kids$',
    role: 'switch'
  },
  {
    row: 'P744',
    title: 'Its effect: the row summary says Own title and Made for kids',
    kind: 'text',
    states: ['i-youtube-custom-and-kids'],
    label: '^YouTube, Own title · .* · Made for kids$',
    role: 'button'
  },
  {
    row: 'P746',
    title: 'Twitch "Language" select',
    kind: 'control',
    states: ['i-twitch-language'],
    label: '^Twitch Language$',
    role: null
  },
  {
    row: 'P746',
    title: 'Its effect: the Twitch summary carries the language',
    kind: 'text',
    states: ['i-twitch-language'],
    label: '^Twitch, Shared title · ar$',
    role: 'button'
  },
  {
    row: 'P738',
    title: 'A row with a title issue: the Needs attention mark, and it stays open',
    kind: 'text',
    states: ['i-needs-attention'],
    label: '^YouTube, Own title · Private, Needs attention$',
    role: 'button'
  },
  {
    row: 'P738',
    title: "The open row's title issue",
    kind: 'text',
    states: ['i-needs-attention'],
    label: '^Customized destination title cannot be empty\\.$',
    role: null
  }
]
