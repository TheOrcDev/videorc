import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import {
  PROCESS_TABLE_TIMEOUT_MS,
  PROOF_LOOKS,
  SCROLL_INTO_VIEW_MAX_ATTEMPTS,
  SCROLL_INTO_VIEW_SETTLE_MS,
  SWAY_BOUNDS_COMMAND_ROLES,
  buildSwayBoundsCommand,
  buildSwayFocusCommand,
  buildVerdicts,
  collectNodes,
  createRestoreTracker,
  fieldsProblem,
  flatTree,
  focusedKey,
  focusedStop,
  isInside,
  lookParams,
  ownedProcessTree,
  parseOutsideWindowError,
  parseProcessTable,
  runCommandStep,
  runWithCleanup,
  nodeName,
  menuItemTab,
  parseHidIdleTime,
  personIsPresent,
  radioGroupLabels,
  renderSummary,
  rowSpecProblem,
  scrollDeltaForOutsideWindow,
  selectSwayWindow,
  shiftTabExpectation,
  treeProblem,
  waitForQuiet,
  withPreservedClipboard,
  withScrollIntoView,
  platformModifiers,
  playerPictureProblem
} from './parity-proof.mjs'
import {
  ROWS as LIBRARY_ROWS,
  SCENARIOS as LIBRARY_SCENARIOS
} from './parity-proof-library-cloud.mjs'
import {
  ALL_ROWS,
  ALL_SCENARIOS,
  onPlatform,
  PRIVATE_STATES,
  ROWS,
  SCENARIOS
} from './parity-proof-rows.mjs'

const tree = {
  role: 'window',
  children: [
    { role: 'button', label: 'Open Sources', actions: ['focus'] },
    { role: 'heading', label: 'On stream: Demo' },
    { role: 'label', label: '', value: 'Changes save to “Demo” as you make them.' },
    { role: 'switch', label: 'Visible in scene', actions: ['focus'], focused: true },
    { role: 'slider', label: '', value: '50' }
  ]
}

test('a static-text node is named by its value, other nodes by their label', () => {
  assert.equal(nodeName({ role: 'label', label: '', value: 'Words' }), 'Words')
  assert.equal(nodeName({ role: 'button', label: 'Go', value: 'x' }), 'Go')
  assert.equal(nodeName({ role: 'slider', label: '', value: '50' }), '')
  const nodes = collectNodes(tree)
  assert.deepEqual(
    nodes.map((node) => [node.role, node.label, node.focus]),
    [
      ['window', '', false],
      ['button', 'Open Sources', true],
      ['heading', 'On stream: Demo', false],
      ['label', 'Changes save to “Demo” as you make them.', false],
      ['switch', 'Visible in scene', true],
      ['slider', '', false]
    ]
  )
  const lines = flatTree({ tree })
  assert.match(lines[1], /^ {2}button "Open Sources" \[focus\]$/)
  assert.match(lines[4], /switch "Visible in scene" \[FOCUSED\] \[focus\]/)
  assert.equal(focusedStop(tree), 'switch Visible in scene')
  assert.equal(focusedStop({ role: 'window', children: [] }), '(none)')
  assert.equal(focusedStop(null), '(none)')
})

test('a Tab walk tells two stops of the same name apart by their place in the tree', () => {
  // The Destinations page's "Upcoming" tab and the Upcoming/Past switch's "Upcoming" tab, both numbered from 0.
  const tabs = (focusedIndex) => ({
    role: 'window',
    children: [
      {
        role: 'tab-list',
        children: [{ role: 'tab', label: 'Upcoming', id: '1', focused: focusedIndex === 0 }]
      },
      { role: 'button', label: 'Refresh', id: 'upcoming-refresh', focused: focusedIndex === 1 },
      {
        role: 'tab-list',
        children: [{ role: 'tab', label: 'Upcoming', id: '0', focused: focusedIndex === 2 }]
      }
    ]
  })
  assert.equal(focusedStop(tabs(0)), focusedStop(tabs(2)))
  assert.notEqual(focusedKey(tabs(0)), focusedKey(tabs(2)))
  assert.equal(focusedKey(tabs(0)), focusedKey(tabs(0)))
  assert.equal(focusedKey(tabs(1)), '1:button Refresh')
  assert.equal(focusedKey({ role: 'window', children: [] }), '(none)')
})

test('the looks are dark, light and dark with Increase Contrast forced in the app', () => {
  assert.deepEqual([...PROOF_LOOKS], ['dark', 'light', 'contrast'])
  assert.deepEqual(lookParams('contrast'), {
    theme: 'dark',
    increaseContrast: true,
    reduceMotion: null
  })
  assert.deepEqual(lookParams('light'), {
    theme: 'light',
    increaseContrast: false,
    reduceMotion: null
  })
  assert.throws(() => lookParams('sepia'), /Unknown look/)
})

test('the quiet-Mac guard reads HIDIdleTime and treats unknown as a person being there', () => {
  const sample = `    | |   "HIDIdleTime" = 15427879897833\n    | |   "Other" = 1`
  assert.equal(Math.round(parseHidIdleTime(sample)), 15428)
  assert.equal(parseHidIdleTime('nothing here'), null)
  assert.equal(parseHidIdleTime(undefined), null)
  assert.equal(personIsPresent(300), false)
  assert.equal(personIsPresent(119.9), true)
  assert.equal(personIsPresent(null), true)
  assert.equal(personIsPresent(Number.NaN), true)
})

test('waitForQuiet waits while a person is there, then lets the caller go; it gives up at its cap', async () => {
  const idle = [5, 40, 90, 400]
  const logs = []
  const sleeps = []
  const quiet = await waitForQuiet({
    read: () => idle.shift(),
    sleep: async (ms) => sleeps.push(ms),
    log: (line) => logs.push(line),
    label: 'walk'
  })
  assert.equal(quiet, true)
  assert.equal(sleeps.length, 3, 'slept once per busy reading')
  assert.match(
    logs[0],
    /walk: a person may be at the machine \(idle 5 s < 120 s\); not taking focus/
  )
  // Always busy: false once the cap is spent, never true.
  const gaveUp = await waitForQuiet({
    read: () => 1,
    sleep: async () => {},
    maxMs: 60_000,
    pollMs: 15_000
  })
  assert.equal(gaveUp, false)
  // Unknown idle time never counts as quiet.
  assert.equal(
    await waitForQuiet({ read: () => null, sleep: async () => {}, maxMs: 30_000, pollMs: 15_000 }),
    false
  )
})

test('Shift-Tab is expected to retrace the walk, for a cycled and an uncycled walk', () => {
  // Cycled (shorter than the cap): back from the last stop visits the last stop first.
  assert.deepEqual(shiftTabExpectation(['a', 'b', 'c', 'd'], 3, 120), ['d', 'c', 'b'])
  // Uncycled (hit the cap): the walk ends on its last stop, so back starts one before it.
  assert.deepEqual(shiftTabExpectation(['a', 'b', 'c', 'd'], 3, 4), ['c', 'b', 'a'])
})

test('records inside the repo are refused', () => {
  assert.equal(isInside('/repo/records', '/repo'), true)
  assert.equal(isInside('/repo', '/repo'), true)
  assert.equal(isInside('/elsewhere/records', '/repo'), false)
  assert.equal(isInside('/repo-other/records', '/repo'), false)
  assert.equal(isInside('/repo/../out', '/repo'), false)
})

// -- verdicts -----------------------------------------------------------------------------------------------------

const specs = [
  {
    row: 'P1',
    title: 'Open Sources',
    kind: 'control',
    states: ['studio'],
    label: '^Open Sources$',
    role: 'button'
  },
  { row: 'P2', title: 'Header', kind: 'text', states: ['studio'], label: '^On stream', role: null },
  {
    row: 'P3',
    title: 'Description',
    kind: 'text',
    states: ['studio'],
    label: 'Fills the whole canvas',
    role: null
  },
  {
    row: 'P4',
    title: 'A card',
    kind: 'control',
    states: ['picker'],
    label: '^Calendar',
    role: 'button'
  },
  {
    row: 'P5',
    title: 'No focus',
    kind: 'control',
    states: ['studio'],
    label: '^On stream',
    role: 'heading'
  }
]
const allShots = { dark: true, light: true, contrast: true }
const readState =
  (overrides = {}) =>
  (id) =>
    ({
      studio: { nodes: collectNodes(tree), result: {}, shots: allShots, private: false },
      picker: {
        nodes: [
          {
            role: 'button',
            label: 'Calendar, Inbox from Mail',
            focus: true,
            focused: false,
            depth: 1
          }
        ],
        result: {},
        shots: allShots,
        private: true
      },
      ...overrides
    })[id]

test('a control passes with name, focus action and shots; a text line with its words; a missing node fails', () => {
  const verdicts = buildVerdicts({ rows: specs, readState: readState() })
  const by = Object.fromEntries(verdicts.map((v) => [v.row, v]))
  assert.equal(by.P1.pass, true)
  assert.equal(by.P1.tab, 'not run')
  assert.equal(by.P1.verdict, 'PASS (Tab not run)')
  assert.equal(by.P2.pass, true, 'a text line needs only a node carrying its words')
  assert.equal(by.P2.tab, 'n/a')
  assert.equal(by.P2.verdict, 'PASS')
  assert.equal(by.P3.pass, false)
  assert.match(by.P3.why, /no node with this name in the tree/)
  assert.equal(by.P5.pass, false)
  assert.match(by.P5.why, /node has no focus action/)
})

test('a control row judges the first enabled control of its name, a text row the first node', () => {
  const nodes = [
    {
      role: 'button',
      label: 'Move earlier',
      focus: true,
      enabled: false,
      focused: false,
      depth: 1
    },
    { role: 'button', label: 'Move earlier', focus: true, enabled: true, focused: false, depth: 1 }
  ]
  const verdicts = buildVerdicts({
    rows: [
      {
        row: 'P1',
        title: 'c',
        kind: 'control',
        states: ['s'],
        label: '^Move earlier$',
        role: 'button'
      },
      {
        row: 'P2',
        title: 't',
        kind: 'text',
        states: ['s'],
        label: '^Move earlier$',
        role: 'button'
      }
    ],
    readState: () => ({ nodes, result: {}, shots: allShots, private: false })
  })
  assert.equal(verdicts[0].pass, true, verdicts[0].why)
  assert.equal(verdicts[1].pass, true, verdicts[1].why)
})

// Gap B5: P1353 is proven by the player's picture. A grid of 48 cells, as `session-player-sample` answers.
const read = (litFraction, level) => ({ litFraction, meanLuma: level, grid: Array(48).fill(level) })

test('a black slot or a frozen picture fails the player picture; a lit, moving one passes', () => {
  assert.equal(playerPictureProblem({ samples: [read(0.9, 120), read(0.9, 128)] }), null)
  // Black (or only the video ground): nothing lit, whatever moves.
  assert.match(
    playerPictureProblem({ samples: [read(0, 3), read(0, 7)] }),
    /the slot is black in read 1 \(0\.0% lit/
  )
  assert.match(
    playerPictureProblem({ samples: [read(0.9, 120), read(0.01, 5)] }),
    /black in read 2/
  )
  // Lit but frozen.
  assert.match(
    playerPictureProblem({ samples: [read(0.9, 120), read(0.9, 120.5)] }),
    /did not move between reads/
  )
  // Too few reads, a read that failed, a run that read nothing.
  assert.match(playerPictureProblem({ samples: [read(0.9, 120)] }), /1 read\(s\), 2 needed/)
  assert.match(playerPictureProblem(undefined), /0 read\(s\)/)
  assert.match(
    playerPictureProblem({ samples: [{ error: 'no-player' }, read(0.9, 120)] }),
    /read 1: no-player/
  )
  assert.match(playerPictureProblem({ error: 'socket closed' }), /no picture read: socket closed/)
  assert.match(
    playerPictureProblem({ samples: [read(0.9, 120), { litFraction: 0.9, grid: [1] }] }),
    /no grids to compare/
  )
})

test('a picture row needs the moving picture as well as its node', () => {
  const nodes = [{ role: 'group', label: 'Recording player', focus: true, enabled: true, depth: 1 }]
  const row = {
    row: 'P1353',
    title: 'player',
    kind: 'text',
    states: ['p'],
    label: '^Recording player$',
    role: 'group',
    picture: true
  }
  const verdict = (picture) =>
    buildVerdicts({
      rows: [row],
      readState: () => ({ nodes, result: { picture }, shots: allShots, private: false })
    })[0]
  assert.equal(verdict({ samples: [read(0.8, 90), read(0.8, 100)] }).pass, true)
  const black = verdict({ samples: [read(0, 7), read(0, 7)] })
  assert.equal(black.pass, false)
  assert.match(black.why, /the slot is black/)
  // The tree alone (the old proof) no longer passes the line.
  assert.equal(verdict(undefined).pass, false)
})

test('P1353 is proven by picture on macOS and Windows and its state plays a real take', () => {
  const rows = LIBRARY_ROWS.filter((row) => row.row === 'P1353')
  for (const platform of ['darwin', 'win32']) {
    const here = rows.filter((row) => onPlatform(row, platform))
    assert.equal(here.length, 1, platform)
    assert.equal(here[0].picture, true, platform)
    const [state] = here[0].states
    const scenario = LIBRARY_SCENARIOS.find((entry) => entry.id === state)
    assert.ok(scenario?.picture, `${state} reads the picture`)
    assert.ok(onPlatform(scenario, platform), `${state} runs on ${platform}`)
    assert.ok(
      scenario.steps.some((step) => step.cmd?.[0] === 'studio-record'),
      'a real take, not a seed'
    )
    assert.ok(scenario.steps.some((step) => step.click?.name === 'Play'))
  }
  // Linux has no window capture yet: its line is the tree's, and says so.
  const linux = rows.filter((row) => onPlatform(row, 'linux'))
  assert.equal(linux.length, 1)
  assert.equal(linux[0].picture, undefined)
  assert.match(linux[0].title, /no window capture on Linux/)
})

test('a private state is cited by name only: no node label and no error text is quoted', () => {
  const verdicts = buildVerdicts({
    rows: specs,
    readState: readState({
      picker: {
        nodes: [
          {
            role: 'button',
            label: 'Calendar, Inbox from Mail',
            focus: true,
            focused: false,
            depth: 1
          }
        ],
        result: { error: 'Timed out waiting for label "Finder, 2 windows"' },
        shots: allShots,
        private: true
      }
    })
  })
  const card = verdicts.find((v) => v.row === 'P4')
  assert.equal(card.node, 'button (name checked, not quoted: private state)')
  assert.equal(card.why, 'state not reached')
  const summary = renderSummary({ title: 'T', verdicts, runName: 'run' })
  assert.doesNotMatch(summary, /Inbox from Mail|Finder, 2 windows/)
})

test('missing shots and an unreached state fail the line; the Tab column is judged on its own', () => {
  const missing = buildVerdicts({
    rows: [specs[0]],
    readState: readState({
      studio: {
        nodes: collectNodes(tree),
        result: {},
        shots: { dark: true, light: false, contrast: false },
        private: false
      }
    })
  })[0]
  assert.equal(missing.pass, false)
  assert.match(missing.why, /missing shot: light, contrast/)

  const walk = (tabWalk, extra = {}) =>
    buildVerdicts({
      rows: [specs[0]],
      readState: readState({
        studio: {
          nodes: collectNodes(tree),
          result: { tabWalk, ...extra },
          shots: allShots,
          private: false
        }
      })
    })[0]
  assert.equal(walk(['button Search', 'button Open Sources']).tab, 'reached')
  assert.equal(walk(['button Search', 'button Open Sources']).verdict, 'PASS')
  assert.equal(walk(['(none)']).tab, 'UNPROVEN')
  assert.equal(walk(['(none)']).verdict, 'PASS (Tab UNPROVEN)')
  const never = walk(['button Search', 'button Sign in'])
  assert.equal(never.tab, 'not reached')
  assert.equal(never.pass, false)
  assert.match(never.why, /Tab walk never reached it/)
  assert.equal(walk(['x', 'y'], { tabWalkSkipped: 'a person was there' }).tab, 'skipped')
})

test('the default row set is the 45 I18 lines plus the C5 lines, each in a scenario, and the private states are the pickers', () => {
  // 63 lines. Six Scene lines (P513, P515, P540, P595, P607, P608) show their parts in several states, so they have
  // several rows each: a line passes only when every one of its rows does.
  assert.equal(ALL_ROWS.length, 78)
  assert.equal(new Set(ALL_ROWS.map((row) => row.row)).size, 63)
  // Each platform leaves out the lines that are n/a there: the picker's Apps group (P305, P490) and Follow the app in front (P624) are macOS only, and the
  // Scene canvas docks the live preview (P540) on macOS and Linux only, so Windows also skips the docked scenario.
  const left = (platform) =>
    ALL_ROWS.filter((row) => !onPlatform(row, platform)).map((row) => row.row)
  assert.deepEqual(left('darwin'), [])
  assert.deepEqual(left('linux'), ['P305', 'P490', 'P624'])
  assert.deepEqual(left('win32'), ['P305', 'P490', 'P624', 'P540', 'P540'])
  const leftScenarios = (platform) =>
    ALL_SCENARIOS.filter((scenario) => !onPlatform(scenario, platform)).map(
      (scenario) => scenario.id
    )
  assert.deepEqual(leftScenarios('linux'), [])
  assert.deepEqual(leftScenarios('win32'), ['sc-preview-docked'])
  assert.deepEqual(
    ROWS,
    ALL_ROWS.filter((row) => onPlatform(row))
  )
  assert.deepEqual(
    SCENARIOS,
    ALL_SCENARIOS.filter((scenario) => onPlatform(scenario))
  )
  const perLine = Object.groupBy(ALL_ROWS, (row) => row.row)
  assert.deepEqual(
    Object.fromEntries(
      Object.entries(perLine)
        .filter(([, rows]) => rows.length > 1)
        .map(([line, rows]) => [line, rows.length])
    ),
    { P513: 3, P515: 4, P540: 2, P595: 2, P607: 4, P608: 6 }
  )
  const scenarioIds = new Set(ALL_SCENARIOS.map((scenario) => scenario.id))
  for (const row of ALL_ROWS) {
    assert.ok(['control', 'text', 'menu-item'].includes(row.kind), row.row)
    assert.doesNotThrow(() => new RegExp(row.label), row.row)
    for (const state of row.states) assert.ok(scenarioIds.has(state), `${row.row}: ${state}`)
  }
  for (const id of PRIVATE_STATES) assert.ok(scenarioIds.has(id), id)
  assert.deepEqual([...PRIVATE_STATES].toSorted(), [
    'add-scene',
    'add-scene-two',
    'change-screen',
    'sc-add-two',
    'sc-change'
  ])
})

// -- the command line ----------------------------------------------------------------------------------------------

const script = resolve(import.meta.dirname, '..', 'parity-proof.mjs')

test('--summarize builds the summary from records, deletes private/, and refuses records inside the repo', () => {
  const out = mkdtempSync(join(tmpdir(), 'parity-proof-test-'))
  try {
    const run = join(out, 'run')
    mkdirSync(join(run, 'private'), { recursive: true })
    const state = (dir, id, nodes) => {
      writeFileSync(
        join(dir, `${id}-tree.json`),
        JSON.stringify({ role: 'window', children: nodes })
      )
      writeFileSync(join(dir, `${id}-result.json`), JSON.stringify({ id }))
      for (const look of PROOF_LOOKS) writeFileSync(join(dir, `${id}-${look}.png`), 'x')
    }
    state(run, 'studio-idle', [{ role: 'button', label: 'Open Sources', actions: ['focus'] }])
    state(join(run, 'private'), 'add-scene', [
      { role: 'button', label: 'Notes, Secret Window Title', actions: ['focus'] }
    ])
    execFileSync(process.execPath, [script, '--summarize', run, '--out', out], { encoding: 'utf8' })
    const summary = readFileSync(join(run, 'summary.md'), 'utf8')
    assert.match(summary, /^# Parity proof sweep/m)
    assert.match(summary, /\| P249 \| "Open Sources" cog \| control \| studio-idle \|/)
    assert.doesNotMatch(summary, /Secret Window Title/)
    assert.equal(existsSync(join(run, 'private')), false, 'private/ is deleted with the summary')
    // A second --summarize never replaces the summary the first wrote, unless --overwrite says so.
    const again = spawnSync(process.execPath, [script, '--summarize', run, '--out', out], {
      encoding: 'utf8'
    })
    assert.notEqual(again.status, 0)
    assert.match(again.stderr, /summary\.md exists/)
    execFileSync(process.execPath, [script, '--summarize', run, '--out', out, '--overwrite'], {
      encoding: 'utf8'
    })
    const rows = JSON.parse(readFileSync(join(run, 'summary.json'), 'utf8'))
    assert.equal(rows.find((row) => row.row === 'P249').pass, true)
    assert.equal(rows.length, ROWS.length)

    const refused = spawnSync(
      process.execPath,
      [script, '--summarize', run, '--out', join(import.meta.dirname, 'records')],
      {
        encoding: 'utf8'
      }
    )
    assert.notEqual(refused.status, 0)
    assert.match(refused.stderr, /Records go outside the repo/)
  } finally {
    rmSync(out, { recursive: true, force: true })
  }
})

test('--keep-private keeps the private folder', () => {
  const out = mkdtempSync(join(tmpdir(), 'parity-proof-test-'))
  try {
    const run = join(out, 'run')
    mkdirSync(join(run, 'private'), { recursive: true })
    execFileSync(process.execPath, [script, '--summarize', run, '--out', out, '--keep-private'], {
      encoding: 'utf8'
    })
    assert.equal(existsSync(join(run, 'private')), true)
  } finally {
    rmSync(out, { recursive: true, force: true })
  }
})

test('a radio group is one Tab stop: reaching any radio of the group counts for all of them', () => {
  const radio = (label, depth = 2) => ({
    role: 'radio-button',
    label,
    focus: true,
    focused: false,
    depth
  })
  const nodes = [
    { role: 'radio-group', label: 'Screen framing', focus: false, focused: false, depth: 1 },
    radio('Fill'),
    radio('Fit'),
    { role: 'button', label: 'Other', focus: true, focused: false, depth: 1 },
    radio('Alone', 1)
  ]
  assert.deepEqual(radioGroupLabels(nodes, 1), ['Fill', 'Fit'])
  assert.deepEqual(radioGroupLabels(nodes, 2), ['Fill', 'Fit'])
  assert.deepEqual(radioGroupLabels(nodes, 3), ['Other'])
  assert.deepEqual(radioGroupLabels(nodes, 4), ['Alone'])
  // A tab list is one Tab stop too; tabs and radios never join one group.
  const tab = (label) => ({ role: 'tab', label, focus: true, focused: false, depth: 2 })
  const tabs = [
    { role: 'tab-list', label: '', focus: false, focused: false, depth: 1 },
    tab('Local'),
    tab('Cloud'),
    { ...radio('Near'), depth: 2 }
  ]
  assert.deepEqual(radioGroupLabels(tabs, 2), ['Local', 'Cloud'])
  assert.deepEqual(radioGroupLabels(tabs, 3), ['Near'])
  const spec = {
    row: 'P327',
    title: 'Fill / Fit',
    kind: 'control',
    states: ['s'],
    label: '^Fill$',
    role: 'radio-button'
  }
  const verdict = (walk) =>
    buildVerdicts({
      rows: [spec],
      readState: () => ({ nodes, result: { tabWalk: walk }, shots: allShots, private: false })
    })[0]
  assert.equal(
    verdict(['button Search', 'radio-button Fit']).tab,
    'reached',
    'the selected radio is the stop'
  )
  assert.equal(verdict(['button Search', 'button Other']).tab, 'not reached')
})

test('a menu item passes on the WAI-ARIA menu pattern: named, its trigger is a Tab stop, the arrow walk visits it', () => {
  const base = {
    label: 'Rename…',
    triggerLabel: 'Actions for Demo',
    triggerWalk: ['button Search', 'button Actions for Demo']
  }
  assert.equal(
    menuItemTab({ ...base, walk: ['menu-item Rename…', 'menu-item Change screen…'] }),
    'reached'
  )
  assert.equal(menuItemTab({ ...base, walk: undefined }), 'not run')
  assert.equal(
    menuItemTab({ ...base, walk: ['(none)', '(none)'] }),
    'UNPROVEN',
    'no highlight signal in the tree'
  )
  // The 2026-11-29 sweep: only the menu container was ever the focused node. That is no per-item signal, not a failure.
  assert.equal(menuItemTab({ ...base, walk: ['menu', 'menu', 'menu'] }), 'UNPROVEN')
  assert.equal(menuItemTab({ ...base, walk: ['menu-item Duplicate'] }), 'not reached')
  assert.equal(
    menuItemTab({ ...base, walk: ['menu-item Rename…'], triggerWalk: ['button Search'] }),
    'trigger not reached'
  )
  // The trigger is only judged when its state walked Tab.
  assert.equal(
    menuItemTab({ ...base, walk: ['menu-item Rename…'], triggerWalk: undefined }),
    'reached'
  )

  const spec = {
    row: 'P468',
    title: 'Rename…',
    kind: 'menu-item',
    states: ['menu'],
    label: '^Rename…$',
    role: 'menu-item',
    trigger: { state: 'idle', label: 'Actions for Demo' }
  }
  const item = { role: 'menu-item', label: 'Rename…', focus: false, focused: false, depth: 1 }
  const read = (menuWalk, triggerWalk) => (id) =>
    id === 'menu'
      ? { nodes: [item], result: { menuWalk }, shots: allShots, private: false }
      : { nodes: [], result: { tabWalk: triggerWalk }, shots: allShots, private: false }
  const ok = buildVerdicts({
    rows: [spec],
    readState: read(['menu-item Rename…'], ['button Actions for Demo'])
  })[0]
  assert.equal(ok.pass, true, 'a menu item needs no focus action of its own')
  assert.equal(ok.verdict, 'PASS')
  const bad = buildVerdicts({
    rows: [spec],
    readState: read(['menu-item Delete'], ['button Actions for Demo'])
  })[0]
  assert.equal(bad.pass, false)
  assert.match(bad.why, /arrow walk never highlighted it/)
  const unproven = buildVerdicts({
    rows: [spec],
    readState: read(['(none)'], ['button Actions for Demo'])
  })[0]
  assert.equal(unproven.verdict, 'PASS (arrows UNPROVEN)')
})

test('a state whose window could not be captured says so instead of a bare missing shot', () => {
  const spec = {
    row: 'P1',
    title: 'Pin',
    kind: 'control',
    states: ['notes'],
    label: '^Keep on top$',
    role: 'button'
  }
  const node = { role: 'button', label: 'Keep on top', focus: true, focused: false, depth: 1 }
  const verdict = buildVerdicts({
    rows: [spec],
    readState: () => ({
      nodes: [node],
      result: { shotsUnavailable: ['notes-dark: could not create image from window'] },
      shots: { dark: false, light: false, contrast: false },
      private: false
    })
  })[0]
  assert.equal(verdict.pass, false)
  assert.match(
    verdict.why,
    /missing shot: dark, light, contrast \(the window could not be captured\)/
  )
})

test('a control that is disabled in the swept state reads DISABLED, not a regression, and never passes', () => {
  const spec = {
    row: 'P555',
    title: 'Nudge up',
    kind: 'control',
    states: ['s'],
    label: '^Nudge source up$',
    role: 'button'
  }
  const nudge = (enabled) => ({
    role: 'button',
    label: 'Nudge source up',
    focus: enabled,
    focused: false,
    enabled,
    depth: 1
  })
  const verdict = (node, walk) =>
    buildVerdicts({
      rows: [spec],
      readState: () => ({
        nodes: [node],
        result: { tabWalk: walk },
        shots: allShots,
        private: false
      })
    })[0]
  // Enabled and Tab-reached: passes as before.
  assert.equal(verdict(nudge(true), ['button Search', 'button Nudge source up']).verdict, 'PASS')
  // Disabled (no focus action, not a Tab stop): DISABLED with the way out, not 'no focus action' or 'never reached'.
  const disabled = verdict(nudge(false), ['button Search', 'button Sign in'])
  assert.equal(disabled.verdict, 'DISABLED')
  assert.equal(disabled.pass, false)
  assert.equal(disabled.tab, 'disabled')
  assert.match(disabled.why, /disabled in this state: sweep a state where it is enabled/)
  assert.doesNotMatch(disabled.why, /focus action|never reached/)
  // A dump from before the disabled readings has no `enabled: false`: nothing changes for it.
  assert.equal(collectNodes({ role: 'button', label: 'x' })[0].enabled, true)
  assert.match(flatTree({ role: 'button', label: 'x', enabled: false }).join('\n'), /\[disabled\]/)
})

test('a scenario cleanup runs after success, after a throwing body, and never masks the body error', async () => {
  const ran = []
  assert.deepEqual(
    await runWithCleanup(
      async () => ran.push('body'),
      async () => ran.push('cleanup')
    ),
    {}
  )
  assert.deepEqual(ran, ['body', 'cleanup'])

  ran.length = 0
  const failed = await runWithCleanup(
    async () => {
      throw new Error('step failed')
    },
    async () => ran.push('cleanup')
  )
  assert.equal(failed.error.message, 'step failed')
  assert.deepEqual(ran, ['cleanup'])

  const both = await runWithCleanup(
    async () => {
      throw new Error('step failed')
    },
    async () => {
      throw new Error('restore failed')
    }
  )
  assert.equal(both.error.message, 'step failed')
  assert.equal(both.cleanupError.message, 'restore failed')
})

test('a row can require a description and a disabled node: the reason a disabled button gives (P607)', () => {
  const dump = (button) =>
    collectNodes({
      role: 'window',
      children: [{ role: 'button', label: 'Bring to front', ...button }]
    })
  const verdict = (button, extra = {}) =>
    buildVerdicts({
      rows: [
        {
          row: 'P607',
          title: 'Bring to front, disabled, with its reason',
          kind: 'text',
          states: ['s'],
          label: '^Bring to front$',
          role: 'button',
          disabled: true,
          description: '^This banner is already in front\\.$',
          ...extra
        }
      ],
      readState: () => ({ nodes: dump(button), result: {}, shots: allShots, private: false })
    })[0]
  const good = { enabled: false, description: 'This banner is already in front.' }
  assert.equal(
    collectNodes({ role: 'button', label: 'x', description: 'why' })[0].description,
    'why'
  )
  assert.equal(collectNodes({ role: 'button', label: 'x' })[0].description, '')
  assert.equal(verdict(good).pass, true)
  // Enabled: the reason is moot, and the line says so.
  const enabled = verdict({ ...good, enabled: true })
  assert.equal(enabled.pass, false)
  assert.match(enabled.why, /node is not disabled/)
  // Disabled with no description, or another one: the reason is not there for a screen reader.
  for (const description of [undefined, '', 'Something else.']) {
    const result = verdict({ enabled: false, description })
    assert.equal(result.pass, false, String(description))
    assert.match(result.why, /node has no matching description/)
  }
  // A row that asks for neither is judged as before.
  assert.equal(
    verdict({ enabled: true }, { description: undefined, disabled: undefined }).pass,
    true
  )
})

test('an optional command step that throws is skipped, a plain one still fails, and a failing finally reports cleanupError', async () => {
  const boom = async () => {
    throw new Error('Notes window is not open.')
  }
  const calls = []
  const ok = async (name, params) => calls.push([name, params])

  await runCommandStep({ cmd: ['x'], optional: true }, boom)
  await assert.rejects(runCommandStep({ cmd: ['x'] }, boom), /not open/)
  await runCommandStep({ cmd: ['set', { enabled: true }], optional: true }, ok)
  assert.deepEqual(calls, [['set', { enabled: true }]])
  // `detach`: sent without waiting for its answer; a failure is dropped.
  let release
  const held = (name, params) =>
    new Promise((resolve, reject) => {
      calls.push([name, params])
      release = () => reject(new Error('held then refused'))
    })
  await runCommandStep({ cmd: ['press', { label: 'Demo' }], detach: true }, held)
  await new Promise((resolve) => setImmediate(resolve))
  assert.deepEqual(calls.at(-1), ['press', { label: 'Demo' }])
  release()

  // The scenario shape: a non-optional step in finally that throws is a cleanupError;
  // an optional one is not.
  const failing = await runWithCleanup(
    async () => {},
    () => runCommandStep({ cmd: ['restore'] }, boom)
  )
  assert.match(failing.cleanupError.message, /not open/)
  assert.deepEqual(
    await runWithCleanup(
      async () => {},
      () => runCommandStep({ cmd: ['restore'], optional: true }, boom)
    ),
    {}
  )
})

test('a row spec with id pins the exact node when another control shares its label', () => {
  const tree = {
    role: 'window',
    children: [
      { id: 'Shell::settings', role: 'button', label: 'Settings', actions: [] },
      { id: 'camera-background-settings', role: 'button', label: 'Settings', actions: ['focus'] }
    ]
  }
  const [verdict] = buildVerdicts({
    rows: [
      {
        row: 'P262',
        title: '"Settings" button',
        kind: 'control',
        states: ['popover'],
        id: 'camera-background-settings',
        label: '^Settings$',
        role: 'button'
      }
    ],
    readState: () => ({
      nodes: collectNodes(tree),
      result: { tabWalk: ['button Off', 'button Settings'] },
      shots: { dark: true, light: true, contrast: true }
    })
  })
  assert.equal(verdict.verdict, 'PASS')
  assert.equal(verdict.tab, 'reached')
})

test('withPreservedClipboard saves before and restores in finally even after an error', async () => {
  let clipboard = 'owner-secret'
  await withPreservedClipboard({
    enabled: true,
    read: () => clipboard,
    write: (value) => {
      clipboard = value
    },
    body: async () => {
      clipboard = 'Grace: Second row for arrow navigation.'
    }
  })
  assert.equal(clipboard, 'owner-secret')

  await assert.rejects(
    withPreservedClipboard({
      enabled: true,
      read: () => clipboard,
      write: (value) => {
        clipboard = value
      },
      body: async () => {
        clipboard = 'clobbered'
        throw new Error('boom')
      }
    }),
    /boom/
  )
  assert.equal(clipboard, 'owner-secret')

  let wrote = false
  await withPreservedClipboard({
    enabled: true,
    read: () => null,
    write: () => {
      wrote = true
    },
    body: async () => {}
  })
  assert.equal(wrote, false)
})

test('selectSwayWindow picks the main or secondary Videorc window by pid and role', () => {
  const swayTree = {
    nodes: [
      {
        pid: 999,
        name: 'Other App',
        rect: { x: 0, y: 0, width: 1920, height: 1080 }
      },
      {
        pid: 1234,
        name: 'Videorc - Studio',
        rect: { x: 0, y: 0, width: 1280, height: 1080 }
      }
    ],
    floating_nodes: [
      {
        id: 42,
        pid: 1234,
        name: 'Notes',
        rect: { x: 1300, y: 40, width: 420, height: 560 }
      },
      {
        id: 77,
        pid: 1234,
        name: 'Stream Manager',
        rect: { x: 1280, y: 0, width: 640, height: 1080 }
      }
    ]
  }
  assert.deepEqual(selectSwayWindow(swayTree, { pid: 1234 })?.rect, {
    x: 0,
    y: 0,
    width: 1280,
    height: 1080
  })
  assert.deepEqual(selectSwayWindow(swayTree, { pid: 1234, role: 'notes' })?.rect, {
    x: 1300,
    y: 40,
    width: 420,
    height: 560
  })
  assert.equal(selectSwayWindow(swayTree, { pid: 1234, role: 'notes' })?.id, 42)
  assert.deepEqual(selectSwayWindow(swayTree, { pid: 1234, role: 'comments' })?.rect, {
    x: 1280,
    y: 0,
    width: 640,
    height: 1080
  })
  assert.equal(selectSwayWindow(swayTree, { pid: 1234, role: 'comments' })?.id, 77)
  assert.equal(selectSwayWindow(swayTree, { pid: 5555 }), null)
  assert.equal(selectSwayWindow(null, { pid: 1234 }), null)
})

test('buildSwayBoundsCommand and buildSwayFocusCommand format clamped Wayland Sway commands', () => {
  assert.equal(SWAY_BOUNDS_COMMAND_ROLES['comments-window-set-bounds'], 'comments')
  assert.equal(
    buildSwayBoundsCommand(77, { x: 100, y: 80, width: 1120, height: 700 }),
    '[con_id=77] floating enable, resize set width 1120 px height 700 px, move position 100 px 80 px'
  )
  assert.equal(
    buildSwayBoundsCommand(77, { x: 2500, y: -20, width: 520, height: 640 }),
    '[con_id=77] floating enable, resize set width 520 px height 640 px, move position 1400 px 0 px'
  )
  assert.equal(buildSwayBoundsCommand(null, { width: 500, height: 400 }), null)
  assert.equal(buildSwayBoundsCommand(77, { width: NaN, height: 400 }), null)
  assert.equal(buildSwayFocusCommand(77), '[con_id=77] focus')
  assert.equal(buildSwayFocusCommand(null), null)
})

test("the scenarios' ⌘ is Ctrl off macOS", () => {
  assert.deepEqual(platformModifiers(['Meta'], 'darwin'), ['Meta'])
  assert.deepEqual(platformModifiers(['Meta', 'Shift'], 'linux'), ['Control', 'Shift'])
  assert.deepEqual(platformModifiers(['cmd'], 'win32'), ['Control'])
  assert.deepEqual(platformModifiers(['Alt'], 'linux'), ['Alt'])
  assert.deepEqual(platformModifiers(undefined, 'linux'), [])
})

test('a words row passes only when the tree carries every word, as plain text', () => {
  const nodes = [
    { role: 'tab', label: 'Activity · On stream · 99+', depth: 1 },
    { role: 'tab', label: 'Sidekick · 1', depth: 1 },
    { role: 'label', label: '10/120', depth: 1 }
  ]
  const judge = (spec) =>
    buildVerdicts({
      rows: [{ row: 'P9', title: 'Words', kind: 'text', states: ['s'], ...spec }],
      readState: () => ({ nodes, result: {}, shots: allShots, private: false })
    })[0]

  const all = judge({ words: ['Activity · On stream · 99+', 'Sidekick · 1', '/120'] })
  assert.equal(all.pass, true)
  assert.equal(all.node, 'tab "Activity · On stream · 99+"')

  const one = judge({ words: ['Sidekick · 1', 'Local · current session'] })
  assert.equal(one.pass, false)
  assert.equal(one.why, 'words not in the tree: "Local · current session"')

  // `+` is not a regex quantifier here: "99+" must be in the label as written.
  assert.equal(judge({ words: ['On stream · 999'] }).pass, false)
  assert.equal(judge({ words: ['Sidekick · 1'], role: 'button' }).pass, false)
})

test('a row with neither label nor words fails instead of matching every node', () => {
  const nodes = [{ role: 'label', label: 'Anything', depth: 1 }]
  const verdict = buildVerdicts({
    rows: [{ row: 'P9', title: 'Nothing', kind: 'text', states: ['s'] }],
    readState: () => ({ nodes, result: {}, shots: allShots, private: false })
  })[0]
  assert.equal(verdict.pass, false)
  assert.equal(verdict.verdict, 'FAIL')
  assert.equal(verdict.node, '(none)')
  assert.match(verdict.why, /no label or words/)
  const control = buildVerdicts({
    rows: [{ row: 'P9', title: 'Role only', kind: 'control', states: ['s'], role: 'check-box' }],
    readState: () => ({ nodes, result: {}, shots: allShots, private: false })
  })[0]
  assert.equal(control.pass, false)
  assert.match(control.why, /no label or words/)
  assert.match(rowSpecProblem({ states: ['s'], words: [] }), /non-empty strings/)
  assert.match(rowSpecProblem({ states: ['s'], label: '' }), /label must be a non-empty string/)
  assert.equal(rowSpecProblem({ states: ['s'], words: ['x'] }), null)
})

test('every row of every parity-proof area file names a label or words', async () => {
  const files = readdirSync(import.meta.dirname).filter((name) =>
    /^parity-proof-.*\.mjs$/.test(name)
  )
  assert.ok(files.length > 1)
  for (const name of files) {
    // A file URL, not a bare path: Windows rejects `C:\\...` as an ESM specifier.
    const area = await import(pathToFileURL(join(import.meta.dirname, name)).href)
    for (const spec of area.ROWS ?? area.default ?? []) {
      assert.equal(rowSpecProblem(spec), null, `${name} ${spec.row} ${spec.title}`)
    }
  }
})

test('label and words are judged on the same state: a label in one state and the words in another fail', () => {
  const nodes = {
    s1: [{ role: 'label', label: 'Sending…', depth: 1 }],
    s2: [{ role: 'heading', label: 'Composer', depth: 1 }]
  }
  const verdict = buildVerdicts({
    rows: [
      {
        row: 'P9',
        title: 'Split',
        kind: 'text',
        states: ['s1', 's2'],
        label: '^Composer$',
        words: ['Sending…']
      }
    ],
    readState: (id) => ({ nodes: nodes[id], result: {}, shots: allShots, private: false })
  })[0]
  assert.equal(verdict.pass, false)
  assert.equal(verdict.verdict, 'FAIL')
  assert.equal(verdict.node, '(none)')
  assert.equal(verdict.state, 's1')
  assert.equal(verdict.why, 'no node with this name in the tree')

  // A later state that carries both passes, citing that state.
  nodes.s2.push({ role: 'label', label: 'Sending…', depth: 1 })
  const later = buildVerdicts({
    rows: [
      {
        row: 'P9',
        title: 'Split',
        kind: 'text',
        states: ['s1', 's2'],
        label: '^Composer$',
        words: ['Sending…']
      }
    ],
    readState: (id) => ({ nodes: nodes[id], result: {}, shots: allShots, private: false })
  })[0]
  assert.equal(later.pass, true)
  assert.equal(later.state, 's2')
})

test('a row with no states is refused without reading an undefined state', () => {
  const asked = []
  const verdict = buildVerdicts({
    rows: [{ row: 'P9', title: 'No states', kind: 'text', words: ['x'] }],
    readState: (id) => {
      asked.push(id)
      return undefined
    }
  })[0]
  assert.equal(verdict.pass, false)
  assert.match(verdict.why, /no states/)
  assert.deepEqual(asked, [])
  assert.match(rowSpecProblem({ states: ['s'], words: ['x'], label: 7 }), /label must be/)
  assert.match(rowSpecProblem({ states: ['s'], words: ['x'], label: '' }), /label must be/)
})

// W198: the sweep reaps the apps it launched by pid. On Windows a parent pid outlives its parent and pids are reused
// at once, so the walk must never reach a process the app could not have started.
test('parseProcessTable reads ps rows and Windows rows with creation times', () => {
  assert.deepEqual(parseProcessTable('  10   1\n 11 10\n'), [
    { pid: 10, ppid: 1, created: null },
    { pid: 11, ppid: 10, created: null }
  ])
  assert.deepEqual(
    parseProcessTable('0 0 \r\n4 0 1700000000000\r\nnoise\r\n812 4 1700000000500\r\n'),
    [
      { pid: 0, ppid: 0, created: null },
      { pid: 4, ppid: 0, created: 1700000000000 },
      { pid: 812, ppid: 4, created: 1700000000500 }
    ]
  )
})

test('ownedProcessTree on Windows skips an old process whose dead parent once had the app pid', () => {
  // The app got pid 600, a number a dead launcher of the runner once held: the runner (700) still names 600 as its
  // parent, and its worker (701) hangs under it. The backend (601) is the app's own.
  const table = [
    { pid: 700, ppid: 600, created: 1_000 },
    { pid: 701, ppid: 700, created: 1_100 },
    { pid: 600, ppid: 50, created: 10_000 },
    { pid: 601, ppid: 600, created: 10_400 },
    { pid: 602, ppid: 601, created: 10_900 }
  ]
  assert.deepEqual(
    ownedProcessTree(table, 600, { rootAlive: true, notBefore: 9_990, requireTimes: true }),
    [600, 601, 602]
  )
})

test('ownedProcessTree on Windows never takes the stranger that reused a dead app pid', () => {
  // The seeding app (pid 600) ran 10_000..20_000 and left an orphan (601). Later pid 600 went to a service host
  // (created 50_000) with its own child (603).
  const table = [
    { pid: 600, ppid: 4, created: 50_000 },
    { pid: 603, ppid: 600, created: 50_100 },
    { pid: 601, ppid: 600, created: 10_400 },
    { pid: 700, ppid: 600, created: 1_000 }
  ]
  assert.deepEqual(
    ownedProcessTree(table, 600, {
      rootAlive: false,
      notBefore: 9_990,
      exitedAt: 20_000,
      requireTimes: true
    }),
    [601]
  )
  // Without an exit time there is no safe window: nothing.
  assert.deepEqual(
    ownedProcessTree(table, 600, { rootAlive: false, notBefore: 9_990, requireTimes: true }),
    []
  )
})

test('ownedProcessTree on Windows takes no row without a creation time', () => {
  const table = [
    { pid: 600, ppid: 4, created: 10_000 },
    { pid: 601, ppid: 600, created: null }
  ]
  assert.deepEqual(
    ownedProcessTree(table, 600, { rootAlive: true, notBefore: 9_000, requireTimes: true }),
    [600]
  )
})

test('ownedProcessTree off Windows walks a live app and names nothing for an exited one', () => {
  const table = [
    { pid: 600, ppid: 1, created: null },
    { pid: 601, ppid: 600, created: null },
    { pid: 602, ppid: 601, created: null },
    { pid: 603, ppid: 1, created: null }
  ]
  assert.deepEqual(
    ownedProcessTree(table, 600, { rootAlive: true, requireTimes: false }),
    [600, 601, 602]
  )
  assert.deepEqual(ownedProcessTree(table, 600, { rootAlive: false, requireTimes: false }), [])
})

// W198b (review nit): a hung WMI query must not hold the sweep's cleanup.
test('the process table query has a timeout on every platform', () => {
  assert.ok(PROCESS_TABLE_TIMEOUT_MS > 0 && PROCESS_TABLE_TIMEOUT_MS <= 60_000)
  const source = readFileSync(new URL('../parity-proof.mjs', import.meta.url), 'utf8')
  const body = source.slice(source.indexOf('const processTable = () =>'))
  const calls = body
    .slice(0, body.indexOf('return parseProcessTable'))
    .split('execFileSync(')
    .slice(1)
  assert.equal(calls.length, 2)
  for (const call of calls)
    assert.match(call, /timeout: PROCESS_TABLE_TIMEOUT_MS,\s*killSignal: 'SIGKILL'/)
})

// W202: a 1028×749 Windows runner puts the Scene inspector below the fold; pointer steps scroll it into view.
test('parseOutsideWindowError and scrollDeltaForOutsideWindow parse GPUI viewport refusals', () => {
  const below = parseOutsideWindowError(
    'Show in recording is outside the window (996, 1493 in 1028×749); scroll it into view first.'
  )
  assert.deepEqual(below, { x: 996, y: 1493, width: 1028, height: 749 })
  assert.deepEqual(scrollDeltaForOutsideWindow(below), { dx: 0, dy: 1119 })

  const above = parseOutsideWindowError(
    'Timing is outside the window (618, -120 in 1028x749); scroll it into view first.'
  )
  assert.deepEqual(above, { x: 618, y: -120, width: 1028, height: 749 })
  assert.deepEqual(scrollDeltaForOutsideWindow(above), { dx: 0, dy: -494 })

  const right = parseOutsideWindowError(
    'Chip is outside the window (1400, 300 in 1028×749); scroll it into view first.'
  )
  assert.deepEqual(scrollDeltaForOutsideWindow(right), { dx: 886, dy: 0 })

  // Clamped step for very large offsets.
  assert.deepEqual(scrollDeltaForOutsideWindow({ x: 400, y: 9000, width: 1028, height: 749 }), {
    dx: 0,
    dy: 4000
  })

  // Already inside, zero viewport, or unrelated errors produce null.
  assert.equal(scrollDeltaForOutsideWindow({ x: 400, y: 300, width: 1028, height: 749 }), null)
  assert.equal(
    parseOutsideWindowError('Timed out waiting: label "Bring to front" is disabled.'),
    null
  )
  assert.equal(
    parseOutsideWindowError(
      'X is outside the window (10, 20 in 0×749); scroll it into view first.'
    ),
    null
  )
  assert.equal(parseOutsideWindowError(null), null)
})

test('withScrollIntoView scrolls an off-screen target into view and succeeds without touching other errors', async () => {
  // Already in view: zero scrolls, zero sleeps.
  const scrolls = []
  const sleeps = []
  const immediate = await withScrollIntoView(async () => 'ok', {
    scroll: async (delta) => scrolls.push(delta),
    sleep: async (ms) => sleeps.push(ms)
  })
  assert.equal(immediate, 'ok')
  assert.deepEqual(scrolls, [])
  assert.deepEqual(sleeps, [])

  // Below a 1028×749 window (e.g. Timing at y = 1761, capped at maxScroll = 1216): scrolls down and clicks.
  let scrollTop = 0
  const maxScroll = 1216
  let clicks = 0
  const result = await withScrollIntoView(
    async () => {
      clicks += 1
      const y = 1761 - scrollTop
      if (y < 0 || y >= 749) {
        throw new Error(
          `Timing is outside the window (618, ${y} in 1028×749); scroll it into view first.`
        )
      }
      return { clicked: true, y }
    },
    {
      scroll: async ({ dy }) => {
        scrolls.push(dy)
        scrollTop = Math.max(0, Math.min(maxScroll, scrollTop + dy))
      },
      sleep: async (ms) => sleeps.push(ms)
    }
  )
  assert.deepEqual(result, { clicked: true, y: 545 })
  assert.equal(clicks, 2)
  assert.deepEqual(scrolls, [1387])
  assert.deepEqual(sleeps, [SCROLL_INTO_VIEW_SETTLE_MS])

  // Above the window (negative y): scrolls up and clicks.
  scrolls.length = 0
  scrollTop = 900
  const up = await withScrollIntoView(
    async () => {
      const y = 120 - scrollTop
      if (y < 0 || y >= 749) {
        throw new Error(
          `Select Highlight is outside the window (408, ${y} in 1028×749); scroll it into view first.`
        )
      }
      return { clicked: true, y }
    },
    {
      scroll: async ({ dy }) => {
        scrolls.push(dy)
        scrollTop = Math.max(0, Math.min(maxScroll, scrollTop + dy))
      },
      sleep: async () => {}
    }
  )
  assert.equal(up.clicked, true)
  assert.ok(scrolls.length === 1 && scrolls[0] < 0)

  // Non-viewport error (e.g. disabled button): rethrown at once, zero scrolls.
  scrolls.length = 0
  await assert.rejects(
    withScrollIntoView(
      async () => {
        throw new Error('Timed out waiting: label "Bring to front" is disabled.')
      },
      { scroll: async (delta) => scrolls.push(delta), sleep: async () => {} }
    ),
    /is disabled/
  )
  assert.deepEqual(scrolls, [])
})

test('withScrollIntoView stops early when stuck and respects maxAttempts when still off-screen', async () => {
  // Unscrollable target (same coordinates after every scroll): stops after 2 scrolls instead of 12.
  const stuckScrolls = []
  await assert.rejects(
    withScrollIntoView(
      async () => {
        throw new Error(
          'Hide is outside the window (984, 1397 in 1028×749); scroll it into view first.'
        )
      },
      { scroll: async (delta) => stuckScrolls.push(delta), sleep: async () => {} }
    ),
    /outside the window/
  )
  assert.equal(stuckScrolls.length, 2)

  // Target that keeps creeping without reaching the window: strictly capped at maxAttempts.
  let y = 5000
  const creepingScrolls = []
  await assert.rejects(
    withScrollIntoView(
      async () => {
        y -= 10
        throw new Error(
          `Timing is outside the window (618, ${y} in 1028×749); scroll it into view first.`
        )
      },
      {
        scroll: async (delta) => creepingScrolls.push(delta),
        sleep: async () => {},
        maxAttempts: 4
      }
    ),
    /outside the window/
  )
  assert.equal(creepingScrolls.length, 4)
  assert.ok(SCROLL_INTO_VIEW_MAX_ATTEMPTS > 0 && SCROLL_INTO_VIEW_MAX_ATTEMPTS <= 20)
})

test('sc-banner-front clicks Bring to front without opt and restores banner order in close', () => {
  const scenario = ALL_SCENARIOS.find((entry) => entry.id === 'sc-banner-front')
  assert.ok(scenario)
  const frontStep = scenario.steps.find((step) => step.click?.name === 'Bring to front')
  assert.ok(frontStep)
  assert.notEqual(frontStep.opt, true, 'opt would swallow an outside-the-window refusal')
  assert.ok(
    scenario.close?.some((step) => step.click?.name === 'Send to back'),
    'restores banner order so every look starts from the back'
  )
})

test('fieldsProblem matches nested fields, patterns and number bounds', () => {
  const state = { notesOpen: true, page: 'Settings', bounds: { width: 960, height: 660 } }
  assert.equal(fieldsProblem(state, { notesOpen: true, page: /^Settings$/ }), null)
  assert.equal(fieldsProblem(state, { bounds: { width: { min: 950, max: 970 } } }), null)
  assert.equal(fieldsProblem(state, { notesOpen: false }), 'notesOpen is true, wanted false')
  assert.equal(
    fieldsProblem(state, { bounds: { height: { max: 600 } } }),
    'bounds.height is 660, wanted {"max":600}'
  )
  // A missing field never passes a bound or a pattern.
  assert.match(fieldsProblem(state, { frame: { title: /Videorc/ } }), /^frame\.title is undefined/)
  assert.match(fieldsProblem({}, { width: { min: 0 } }), /^width is undefined/)
})

test('treeProblem checks a control is enabled or disabled, and names a missing one', () => {
  const tree = {
    role: 'window',
    label: 'Studio – Videorc',
    children: [
      { role: 'button', label: 'Stop all', id: 'soundboard-stop-all', enabled: false },
      { role: 'button', label: 'Play Ding', enabled: true }
    ]
  }
  assert.equal(treeProblem(tree, { disabled: ['Stop all'], enabled: ['Play Ding'] }), null)
  assert.equal(treeProblem(tree, { enabled: ['Stop all'] }), '"Stop all" is disabled')
  assert.equal(
    treeProblem(tree, { disabled: [{ id: 'soundboard-stop-all' }, 'Play Ding'] }),
    '"Play Ding" is enabled'
  )
  assert.equal(treeProblem(tree, { disabled: ['Stop'] }), '"Stop" is not in the tree')
})

test('treeProblem matches a RegExp against labels and names it when missing', () => {
  const tree = {
    role: 'window',
    label: 'Sidekick – Videorc',
    children: [
      { role: 'text', label: '0:04', id: 'player-position-time' },
      { role: 'button', label: 'Pause', enabled: true }
    ]
  }
  assert.equal(treeProblem(tree, { has: [/^0:0[45]$/], enabled: [/^Pause$/] }), null)
  assert.equal(treeProblem(tree, { has: [/^0:1[01]$/] }), '"/^0:1[01]$/" is not in the tree')
  assert.equal(treeProblem(tree, { lacks: [/^0:0/] }), '"/^0:0/" is still in the tree')
})

test('treeProblem names the label that is missing, still there, or the wrong focus', () => {
  const tree = {
    role: 'window',
    label: 'Sources – Videorc',
    children: [
      { role: 'heading', label: 'Sources', focused: true, actions: ['focus'] },
      { role: 'button', label: 'Search', id: 'sidebar-search', actions: ['focus'] }
    ]
  }
  // By id, whatever the node's words.
  assert.equal(treeProblem(tree, { has: [{ id: 'sidebar-search' }] }), null)
  assert.equal(treeProblem(tree, { has: [{ id: 'gone' }] }), '"#gone" is not in the tree')
  assert.equal(
    treeProblem(tree, { lacks: [{ id: 'sidebar-search' }] }),
    '"#sidebar-search" is still in the tree'
  )
  assert.equal(
    treeProblem(tree, { has: ['Search'], lacks: ['Notes'], focused: 'heading Sources' }),
    null
  )
  assert.equal(treeProblem(tree, { has: ['Notes'] }), '"Notes" is not in the tree')
  assert.equal(treeProblem(tree, { lacks: ['Search'] }), '"Search" is still in the tree')
  // By role too: the button named Search is not a dialog named Search.
  assert.equal(treeProblem(tree, { lacks: [{ role: 'dialog', label: 'Search' }] }), null)
  assert.equal(
    treeProblem(tree, { has: [{ role: 'dialog', label: 'Search' }] }),
    '"dialog Search" is not in the tree'
  )
  assert.equal(
    treeProblem(tree, { focused: 'button Search' }),
    'the focus is on heading Sources, wanted button Search'
  )
})

test('a look that throws after Bring to front landed still sends the banner back, once (P607)', async () => {
  const scenario = ALL_SCENARIOS.find((entry) => entry.id === 'sc-banner-front')
  const frontStep = scenario.steps.find((step) => step.click?.name === 'Bring to front')
  assert.ok(
    frontStep.restore?.some((step) => step.click?.name === 'Send to back'),
    'the step names its restore'
  )
  // The tracker as the script drives it: `landed` after each click that landed, `closed`
  // after `close` ran, `take` in the scenario's cleanup.
  const sweep = async (looks) => {
    const restores = createRestoreTracker()
    const clicked = []
    const click = (step) => {
      clicked.push(step.click.name)
      restores.landed(step)
    }
    const outcome = await runWithCleanup(
      async () => {
        for (const look of looks) {
          for (const step of scenario.steps) click(step)
          if (look === 'throws') throw new Error('Timed out waiting: the look failed')
          for (const step of scenario.close) click(step)
          restores.closed()
        }
      },
      async () => {
        for (const step of restores.take()) click(step)
      }
    )
    return { clicked, outcome }
  }

  const thrown = await sweep(['dark', 'throws'])
  assert.match(thrown.outcome.error.message, /the look failed/)
  assert.equal(thrown.clicked.at(-1), 'Send to back', 'the cleanup sends the banner back')
  assert.equal(
    thrown.clicked.filter((name) => name === 'Send to back').length,
    2,
    "the first look's close, then the cleanup's restore"
  )

  const clean = await sweep(['dark', 'light'])
  assert.equal(clean.outcome.error, undefined)
  assert.equal(
    clean.clicked.filter((name) => name === 'Send to back').length,
    2,
    'no restore after a close already sent it back'
  )
})

test('a restore tracker restores a step that landed twice once, and nothing after closed', () => {
  const restore = [{ click: { name: 'Send to back' } }]
  const step = { click: { name: 'Bring to front' }, restore }
  const restores = createRestoreTracker()
  restores.landed({ click: { name: 'Select banner-lower-third' } })
  assert.deepEqual(restores.take(), [], 'a step with no restore arms nothing')
  restores.landed(step)
  restores.landed(step)
  assert.deepEqual(restores.take(), restore)
  assert.deepEqual(restores.take(), [], 'take empties the tracker')
  restores.landed(step)
  restores.closed()
  assert.deepEqual(restores.take(), [])
})
