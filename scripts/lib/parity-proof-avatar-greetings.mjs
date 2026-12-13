// Windows parity proof for Avatar → Greetings (docs/gpui/parity.md P1150-P1161): the section and its switch, the
// "Write greetings with AI" row and its Sidekick → Chat link, the Welcomes and Activity lists with a switch per row
// (Default rows marked), Add a greeting, and a line's editor: its text box with the counter (Escape closes it), Avatar
// state, Platform, Fields, Add variant, Remove greeting and the warning notes.
//
//   pnpm proof:parity --mitm --keywalk --build target/debug --area avatar-greetings \
//     --scenarios scripts/lib/parity-proof-avatar-greetings.mjs \
//     --rows scripts/lib/parity-proof-avatar-greetings.mjs --out <records dir>
//
// Fake settings only, from the backend proxy (`--mitm`): `cohost.settings.get` answers greetings with one line of the
// proof's own (a Raid line), so the editor shows the controls a line of yours has; `cohost.settings.set` is answered
// with the same settings and never stored. A typed field name and the editor's blur save go to the proxy. No switch is
// pressed, Add variant, Remove, the Sidekick link and the Add a greeting choices are never pressed, nothing is said and
// nothing plays: the Greetings section has no sound of its own.

const ok = (payload) => ({ ok: true, payload })

const RAID = {
  id: 'proof-raid',
  kind: 'raid',
  text: 'Thanks for the raid!',
  state: 'talk',
  enabled: true
}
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
    greetings: { enabled: true, ai: true, templates: [RAID] }
  }
}

export const LAUNCH = {
  initOverrides: {
    'cohost.settings.get': ok(SETTINGS),
    'cohost.settings.set': ok(SETTINGS)
  }
}

const GREETINGS = { tab: 'avatar', subTab: 'greetings' }
const ESC = { key: 'Escape', wait: 400 }
const OPEN_RAID = { click: { id: 'avatar-greeting-proof-raid' }, wait: 800 }
const RAID_TEXT = { name: 'Raid greeting text', role: 'multiline-text-input' }
// Opening a line doesn't focus its box (nor in Electron), so Escape goes to the box first. `ui-focus` takes `label`.
const FOCUS_TEXT = {
  cmd: ['ui-focus', { label: 'Raid greeting text', role: 'multiline-text-input' }],
  optional: true,
  wait: 200
}
const CLOSE = [FOCUS_TEXT, ESC]
const FOCUS_FIELD = {
  cmd: ['ui-focus', { label: '{name}  Display name', role: 'button' }],
  optional: true,
  wait: 200
}
// After the Tab walk the page may be scrolled and the box off screen, so a state closes by toggling the row (by id).
// Its `finally` (run after the close too) keeps the focus-and-Escape close, which can't reopen a closed editor.
const CLOSED = { check: { lacks: ['Raid greeting text'], timeoutMs: 4000 } }
const TOGGLE_CLOSE = [OPEN_RAID, CLOSED]

const state = (id, steps, close = [], fin = close) => ({
  id,
  open: GREETINGS,
  steps,
  close,
  finally: fin
})

export const SCENARIOS = [
  // P1150-P1154: the section as the proof's settings have it.
  state('gr-page', []),
  // P1155-P1160: the Raid line's editor.
  state(
    'gr-editor',
    [OPEN_RAID, { check: { has: ['Raid greeting text'], timeoutMs: 4000 } }],
    TOGGLE_CLOSE,
    CLOSE
  ),
  // P1155: Escape closes the editor; the row stays.
  state('gr-editor-esc', [
    OPEN_RAID,
    { check: { has: ['Raid greeting text'], timeoutMs: 4000 } },
    ...CLOSE,
    CLOSED
  ]),
  // P1158: Fields opens the list of template fields.
  state(
    'gr-fields',
    [OPEN_RAID, { click: { name: 'Fields', role: 'button' }, wait: 600 }],
    // After the walk the focus is outside the open field list, which covers the Raid row's centre: focus a field so
    // Escape closes the list, then toggle the row.
    [FOCUS_FIELD, ESC, ...TOGGLE_CLOSE],
    [ESC, ...CLOSE]
  ),
  // P1161: a field name the kind doesn't know shows its note. The blur save goes to the proxy.
  state(
    'gr-warning',
    [
      OPEN_RAID,
      { type: { selector: RAID_TEXT, text: ' {nope}' }, wait: 800 },
      { check: { has: ["{nope} isn't a field and stays as written."], timeoutMs: 4000 } }
    ],
    TOGGLE_CLOSE,
    CLOSE
  ),
  // P1154: Add a greeting lists the kinds with their platforms.
  state('gr-add', [{ click: { name: 'Add a greeting', role: 'combo-box' }, wait: 600 }], [ESC])
]

const control = (row, title, states, label, role) => ({
  row,
  title,
  kind: 'control',
  states,
  label,
  role
})
const text = (row, title, states, label, role = null) => ({
  row,
  title,
  kind: 'text',
  states,
  label,
  ...(role ? { role } : {})
})

const PAGE = ['gr-page']
const EDITOR = ['gr-editor']

export const ROWS = [
  text('P1150', 'Section "Greetings"', PAGE, '^Greetings$', 'heading'),
  text(
    'P1150',
    'Its line',
    PAGE,
    ' says when someone chats for the first time, follows, subs or raids\\.'
  ),
  control('P1150', '"Greetings" switch', PAGE, '^Greetings$', 'switch'),
  text('P1151', '"Write greetings with AI" row', PAGE, '^Write greetings with AI$'),
  text(
    'P1151',
    'Its line',
    PAGE,
    "^On: Sidekick writes each greeting in .+'s voice, with your line as the example\\.$"
  ),
  control('P1151', '"Sidekick → Chat"', PAGE, '^Sidekick → Chat$', 'button'),
  text('P1152', 'List "Welcomes"', PAGE, '^Welcomes$'),
  text('P1152', 'A welcome row', PAGE, '^First-time chatters$'),
  control('P1152', 'Its switch', PAGE, '^First-time chatters welcome on$', 'switch'),
  text('P1153', 'List "Activity"', PAGE, '^Activity$'),
  text('P1153', 'A Default row', PAGE, '^Follow$'),
  text('P1153', 'Its "Default" mark', PAGE, '^Default$'),
  control('P1153', 'Its switch', PAGE, '^Follow greeting on$', 'switch'),
  control('P1153', "A line of yours' switch", PAGE, '^Raid greeting on$', 'switch'),
  control('P1154', '"Add a greeting…"', PAGE, '^Add a greeting$', 'combo-box'),
  text('P1154', 'Its choices', ['gr-add'], '^Follow  Twitch, Kick, X$'),
  control('P1155', 'The text box', EDITOR, '^Raid greeting text$', 'multiline-text-input'),
  text('P1155', 'Its counter', EDITOR, '^\\d+/\\d+$'),
  text('P1155', 'Escape closes it, the row stays', ['gr-editor-esc'], '^Raid greeting on$'),
  control('P1156', '"Talk"', EDITOR, '^Talk$', 'radio-button'),
  control('P1156', '"Laugh"', EDITOR, '^Laugh$', 'radio-button'),
  control('P1156', '"Think"', EDITOR, '^Think$', 'radio-button'),
  control('P1157', '"Platform"', EDITOR, '^Platform$', 'combo-box'),
  control('P1158', '"Fields"', EDITOR, '^Fields$', 'button'),
  text('P1158', 'A field in its list', ['gr-fields'], '^\\{name\\}  '),
  control('P1159', '"Add variant"', EDITOR, '^Add variant', 'button'),
  control('P1160', '"Remove greeting"', EDITOR, '^Remove greeting$', 'button'),
  text(
    'P1161',
    'The unknown-field note',
    ['gr-warning'],
    '^\\{nope\\} isn.t a field and stays as written\\.$'
  )
]
