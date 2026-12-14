// Parity proof scenarios and rows for Avatar → Look (P1102-P1126, the lines not proved yet on Windows): Still or
// Alive, the living preview, its pause and Test, the Test dialog, the Still poses, a new look being drawn and waiting
// (Redo, Use as my avatar, Delete…), Make it Alive, the Alive gate and cloud-AI consent, the moves list, Create,
// Import moves…, Remove and the moves' errors.
//
//   pnpm proof:parity --mitm --build <dir> --area avatar-look \
//     --scenarios scripts/lib/parity-proof-avatar-look.mjs \
//     --rows scripts/lib/parity-proof-avatar-look.mjs --out <records dir>
//
// Fake data only, answered by the backend proxy (`--mitm`): the account, Premium and the web's allowances, the moves
// list, the persona's source and worn pack, and a new look's draft or job. Nothing is drawn, created, kept, deleted,
// removed or imported: the consent dialog, Delete… and Remove are cancelled, Redo, Use as my avatar, Create and the
// draft's Cancel are never pressed, and neither is Import moves…. Its key I is pressed on Windows only (`av-key-i`):
// the folder picker it opens is found by UI Automation and closed (its window's Close, never a typed key), so
// no folder is chosen. No reaction is
// pressed: the Test dialog only changes its state with the digit key 2, and the preview is never clicked. Still and
// Alive are pressed and pressed back; the proof profile wears its built-in moves again after each.

const AVATAR = { tab: 'avatar' }
const ESC = { key: 'Escape', wait: 400 }
const ok = (payload) => ({ ok: true, payload })
const fail = (code) => ({ ok: false, error: { code, message: 'Proof: no network.' } })
const NAME = 'Flint'
const BUILT_IN = 'bundled:buddy'
const IMPORTED = 'proof-moves'

// The page reads the account, the packs, the look, the persona and the allowances again on `account.changed`.
const RELOAD = { event: 'account.changed', payload: {}, wait: 2500 }
const CLEAR = [{ mitmClear: true, wait: 100 }, RELOAD]
const answer = (overrides) => [{ mitm: overrides, wait: 100 }, RELOAD]
const CONSENT = (consent) => ({ cmd: ['studio-ai-consent', { consent }], wait: 600 })
const click = (name, role = 'button', wait = 900) => ({ click: { name, role }, wait })
const opt = (name, role = 'button', wait = 700) => ({ click: { name, role }, opt: true, wait })
// The Look sits below the avatar's card: from the top, a fixed distance down.
const TOP = { scroll: { dy: -3000 }, wait: 300 }
const DOWN = [TOP, { scroll: { dy: 1300 }, wait: 600 }]
const TO_STILL = click('Still', 'radio-button', 1500)
const BACK_TO_ALIVE = [...DOWN, opt('Alive', 'radio-button', 1500)]

// A signed-in Premium account; cloud AI and the web's avatar and moves allowances.
// Key I's folder picker on Windows: a Videorc-owned `#32770` dialog whose OK button reads "Import moves" (the prompt),
// found by UI Automation and closed (its window's Close, which is Cancel). It throws when no such dialog shows.
const CANCEL_IMPORT_PICKER = `
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [Windows.Automation.AutomationElement]
$root = $A::RootElement
# Only the launched app's own dialog: another Videorc (another profile) may have one open too.
$appPid = [int]$env:VIDEORC_PROOF_APP_PID
$deadline = (Get-Date).AddSeconds(10)
$dialog = $null
while (-not $dialog -and (Get-Date) -lt $deadline) {
  $all = $root.FindAll([Windows.Automation.TreeScope]::Descendants,
    (New-Object Windows.Automation.PropertyCondition($A::ClassNameProperty, '#32770')))
  foreach ($window in $all) { if ($window.Current.ProcessId -eq $appPid) { $dialog = $window; break } }
  if (-not $dialog) { Start-Sleep -Milliseconds 250 }
}
if (-not $dialog) {
  $seen = ($root.FindAll([Windows.Automation.TreeScope]::Children, [Windows.Automation.Condition]::TrueCondition) |
    Where-Object { $_.Current.ProcessId -eq $appPid } | ForEach-Object { "$($_.Current.ClassName)/$($_.Current.Name)" }) -join '; '
  throw "no folder picker; Videorc windows: $seen"
}
$byId = { param($id) $dialog.FindFirst([Windows.Automation.TreeScope]::Descendants,
  (New-Object Windows.Automation.PropertyCondition($A::AutomationIdProperty, $id))) }
$ok = & $byId '1'
"ok=$($ok.Current.Name)"
# Only the Import moves picker is closed; any other dialog is left as it is.
if ($ok.Current.Name -ne 'Import moves') { throw "not the Import moves picker (OK says '$($ok.Current.Name)')" }
# Closing the dialog is its Cancel.
$dialog.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
`
const KEY_I_PICKER = {
  run: async ({ command, sleep, appPid }) => {
    if (!appPid) throw new Error("the app's process id is unknown")
    const { execFileSync } = await import('node:child_process')
    // While the picker is open the button says it is importing.
    const importing = await command('ui-find', { label: 'Importing…' }).catch(() => null)
    let answer
    try {
      answer = execFileSync(
        'pwsh',
        ['-NoProfile', '-NonInteractive', '-Command', CANCEL_IMPORT_PICKER],
        {
          encoding: 'utf8',
          env: { ...process.env, VIDEORC_PROOF_APP_PID: String(appPid) },
          stdio: ['ignore', 'pipe', 'pipe']
        }
      )
    } catch (error) {
      throw new Error(
        `the picker: ${String(error.stderr ?? error.message)
          .replace(/\x1b\[[0-9;]*m/g, '')
          .trim()}`
      )
    }
    if (!/ok=Import moves/.test(answer)) throw new Error(`the picker's OK button: ${answer.trim()}`)
    if (!importing) throw new Error('"Importing…" was not shown while the picker was open')
    await sleep(1200)
  }
}

const SIGNED_IN = {
  'account.get': ok({ status: 'signed-in' }),
  'entitlements.get': {
    patch: {
      tier: 'premium',
      capabilities: [
        { featureId: 'live-cohost', state: 'enabled' },
        { featureId: 'cloud-ai', state: 'enabled' }
      ]
    }
  },
  'ai.capabilities.get': ok({
    cohost: {
      avatar: { enabled: true, remainingToday: 12 },
      pet: { enabled: true, creationsRemainingThisMonth: 2, monthlyLimit: 3 }
    }
  })
}
const pack = (packId, name, source, gazeCount = 30) => ({
  packId,
  name,
  gazeCount,
  reactions: ['wave', 'nod'],
  source
})
// P1120: the radio group's radios, the one checked (`worn`) and the one focused (`focused`), read from the tree.
const MOVES_WORN = (worn, focused) => ({
  run: async ({ command }) => {
    const radios = []
    const walk = (node) => {
      if (!node || typeof node !== 'object') return
      if (
        node.role === 'radio-button' &&
        [NAME, 'Proof moves'].some((n) => node.label?.startsWith(n))
      )
        radios.push(node)
      for (const child of node.children ?? []) walk(child)
    }
    const answer = await command('ui-tree', {})
    walk(answer?.tree ?? answer)
    const checked = radios.filter((radio) => radio.checked === true).map((radio) => radio.label)
    const focusedNow = radios.filter((radio) => radio.focused === true).map((radio) => radio.label)
    const named = (labels, name) => labels.length === 1 && labels[0].startsWith(name)
    if (radios.length !== 2 || !named(checked, worn) || !named(focusedNow, focused)) {
      throw new Error(
        `P1120: want ${worn} worn and ${focused} focused, got ${JSON.stringify({ radios: radios.length, checked, focusedNow })}`
      )
    }
    console.log(`proof: P1120 ${worn} worn, ${focused} focused`)
  }
})
const DRAFT = { draft: { requestId: 'proof-look', images: {}, failed: {} } }
const RUNNING = { running: { requestId: 'proof-look', kind: 'create', state: 'idle' } }

// The last look's close has run before `finally`: a close that toggles passes `fin` without itself.
const scenario = (id, steps, close = [], fin = CLEAR) => ({
  id,
  open: AVATAR,
  steps,
  close,
  finally: [...fin, TOP]
})

export const SCENARIOS = [
  // P1102, P1104, P1106, P1107, P1119 (signed out), P1120, P1123: the proof profile wears its built-in moves.
  scenario('av-alive', [], [], []),
  // P1107: key T opens Test from inside the Look (the pause pressed first, then pressed back).
  scenario(
    'av-key-t',
    [...DOWN, click(`Pause ${NAME}`, 'button', 600), { key: 't', wait: 1200 }],
    [ESC, ...DOWN, opt(`Play ${NAME}`, 'button', 600)],
    []
  ),
  // P1108: key I opens the moves folder picker (Windows only: its dialog is found and cancelled).
  {
    ...scenario(
      'av-key-i',
      [...DOWN, click(`Pause ${NAME}`, 'button', 600), { key: 'i', wait: 1500 }, KEY_I_PICKER],
      [...DOWN, opt(`Play ${NAME}`, 'button', 600)]
    ),
    platforms: ['win32']
  },
  // P1109-P1112: the Test dialog; the digit key 2 picks Talking.
  scenario('av-test', [...DOWN, click('Test', 'button', 1500), { key: '2', wait: 800 }], [ESC], []),
  // P1113: Still, the current look's four poses.
  scenario('av-still', [...DOWN, TO_STILL], BACK_TO_ALIVE, []),
  // P1118: a persona with its own picture, under Still, offers Make it Alive.
  scenario(
    'av-make-alive',
    answer({
      'cohost.settings.get': {
        patch: { persona: { source: 'uploaded', avatar: { kind: 'still' } } }
      }
    })
  ),
  // P1119, P1126: signed in to Premium without cloud AI: the gate asks for it, and its dialog.
  scenario('av-consent-gate', [CONSENT(false), ...answer(SIGNED_IN)]),
  scenario(
    'av-consent-dialog',
    [CONSENT(false), ...answer(SIGNED_IN), ...DOWN, click('Allow cloud AI', 'button', 1000)],
    [opt('Not now', 'button', 600), ESC]
  ),
  // P1122: everything allowed, Create is ready.
  scenario(
    'av-create-ready',
    [CONSENT(true), ...answer(SIGNED_IN)],
    [],
    [...CLEAR, CONSENT(false)]
  ),
  // P1125: the moves can't be listed.
  scenario('av-packs-error', answer({ 'cohost.pet.list': fail('network') })),
  // P1121: no moves at all.
  scenario('av-packs-empty', answer({ 'cohost.pet.list': ok([]) })),
  // P1124, P1105: imported moves worn; Remove asks and is kept. The imported pack has no files, so the preview fails.
  scenario(
    'av-imported',
    [
      ...answer({
        'cohost.pet.list': ok([
          pack(BUILT_IN, NAME, 'videorc-creator', 36),
          pack(IMPORTED, 'Proof moves', 'page-pet-import')
        ]),
        'cohost.settings.get': {
          patch: { persona: { avatar: { kind: 'alive', packId: IMPORTED } } }
        }
      })
    ],
    []
  ),
  // P1120: the moves are one radio group. The imported pack is worn (checked); Up from it moves focus to Flint and
  // wears nothing (Electron's arrows only move focus; Enter, Space or a click wears).
  scenario(
    'av-moves-keys',
    [
      ...answer({
        'cohost.pet.list': ok([
          pack(BUILT_IN, NAME, 'videorc-creator', 36),
          pack(IMPORTED, 'Proof moves', 'page-pet-import')
        ]),
        'cohost.settings.get': {
          patch: { persona: { avatar: { kind: 'alive', packId: IMPORTED } } }
        }
      }),
      ...DOWN,
      { cmd: ['ui-focus', { label: 'Proof moves', role: 'radio-button' }], wait: 400 },
      MOVES_WORN('Proof moves', 'Proof moves'),
      { key: 'ArrowUp', wait: 600 },
      MOVES_WORN('Proof moves', NAME),
      { key: 'ArrowDown', wait: 600 },
      MOVES_WORN('Proof moves', 'Proof moves')
    ],
    []
  ),
  scenario(
    'av-remove-ask',
    [
      ...answer({
        'cohost.pet.list': ok([
          pack(BUILT_IN, NAME, 'videorc-creator', 36),
          pack(IMPORTED, 'Proof moves', 'page-pet-import')
        ]),
        'cohost.settings.get': {
          patch: { persona: { avatar: { kind: 'alive', packId: IMPORTED } } }
        }
      }),
      ...DOWN,
      click('Remove', 'button', 1000)
    ],
    [opt('Keep it', 'button', 600), ESC]
  ),
  // P1103: a new look waits under Still while Alive is worn.
  scenario(
    'av-draft-alive',
    [CONSENT(true), ...answer({ ...SIGNED_IN, 'cohost.avatar.draft.get': ok(DRAFT) })],
    [],
    [...CLEAR, CONSENT(false)]
  ),
  // P1115, P1116: Switch to Still shows the new look: Redo and Use as my avatar.
  scenario(
    'av-draft-still',
    [
      CONSENT(true),
      ...answer({ ...SIGNED_IN, 'cohost.avatar.draft.get': ok(DRAFT) }),
      ...DOWN,
      click('Switch to Still', 'button', 1500)
    ],
    BACK_TO_ALIVE,
    [...CLEAR, CONSENT(false)]
  ),
  // P1117: its Delete… asks, and is kept.
  scenario(
    'av-draft-delete',
    [
      CONSENT(true),
      ...answer({ ...SIGNED_IN, 'cohost.avatar.draft.get': ok(DRAFT) }),
      ...DOWN,
      click('Switch to Still', 'button', 1500),
      { scroll: { dy: 400 }, wait: 600 },
      click('Delete…', 'button', 1000)
    ],
    [opt('Keep it', 'button', 600), ESC, ...BACK_TO_ALIVE],
    [...CLEAR, CONSENT(false)]
  ),
  // P1114: a new look being drawn, under Still.
  scenario(
    'av-working',
    [
      CONSENT(true),
      ...answer({ ...SIGNED_IN, 'cohost.avatar.draft.get': ok(RUNNING) }),
      ...DOWN,
      click('Switch to Still', 'button', 1500)
    ],
    BACK_TO_ALIVE,
    [...CLEAR, CONSENT(false)]
  )
]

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
const ALIVE = ['av-alive']
const TEST = ['av-test']

export const ROWS = [
  text('P1102', 'Section "Look"', ALIVE, '^Look$'),
  control('P1102', '"Still"', ALIVE, '^Still$', 'radio-button'),
  control('P1102', '"Alive"', ALIVE, '^Alive$', 'radio-button'),
  text(
    'P1103',
    'Alert "A new look … waiting under Still"',
    ['av-draft-alive'],
    `^A new look for ${NAME} is waiting under Still\\.$`
  ),
  control('P1103', '"Switch to Still"', ['av-draft-alive'], '^Switch to Still$', 'button'),
  control('P1104', 'Living preview', ALIVE, '^Avatar preview', null),
  text('P1105', 'Preview error', ['av-imported'], '.', null, { id: 'avatar-preview-error' }),
  control('P1106', `"Pause ${NAME}"`, ALIVE, `^Pause ${NAME}$`, 'button'),
  control('P1107', '"Test"', ALIVE, '^Test$', 'button'),
  text('P1107', 'Key T opens Test', ['av-key-t'], `^Test ${NAME}$`),
  control(
    'P1108',
    'Key I opened the picker; cancelled, nothing imports',
    ['av-key-i'],
    '^Import moves…$',
    'button',
    {
      platforms: ['win32']
    }
  ),
  text('P1109', `Dialog "Test ${NAME}"`, TEST, `^Test ${NAME}$`),
  text('P1110', '"State"', TEST, '^State$', 'radio-group'),
  control('P1110', '"Idle 1"', TEST, '^Idle 1$', 'radio-button'),
  control('P1110', '"Talking 2"', TEST, '^Talking 2$', 'radio-button'),
  control('P1111', 'Reaction "Surprised"', TEST, '^Surprised$', 'button'),
  control(
    'P1112',
    '"Show the bubble while Talking"',
    TEST,
    '^Show the bubble while Talking$',
    'switch'
  ),
  text('P1113', '"Current look"', ['av-still'], '^Current look$'),
  text('P1113', 'Pose "Idle"', ['av-still'], '^Idle$'),
  text('P1113', 'Pose "Laugh"', ['av-still'], '^Laugh$'),
  text('P1113', 'Badge "Default"', ['av-still'], '^Default$'),
  text('P1114', '"Making the new look…"', ['av-working'], '^Making'),
  control('P1114', '"Cancel"', ['av-working'], '^Cancel$', 'button'),
  control('P1115', '"Redo · 1 image"', ['av-draft-still'], '^Redo · 1 image$', 'button'),
  control('P1116', '"Use as my avatar"', ['av-draft-still'], '^Use as my avatar', 'button'),
  text('P1117', 'Confirm "Delete the new look?"', ['av-draft-delete'], '^Delete the new look\\?$'),
  control('P1117', '"Keep it"', ['av-draft-delete'], '^Keep it$', 'button'),
  control('P1117', '"Delete look"', ['av-draft-delete'], '^Delete look$', 'button'),
  control('P1118', '"Make it Alive"', ['av-make-alive'], '^Make it Alive$', 'button'),
  text(
    'P1119',
    'Gate "Sign in to create an Alive avatar."',
    ALIVE,
    '^Sign in to create an Alive avatar\\.$'
  ),
  text(
    'P1119',
    'Gate "Allow cloud AI to create…"',
    ['av-consent-gate'],
    '^Allow cloud AI to create an Alive avatar\\.$'
  ),
  control('P1119', '"Allow cloud AI"', ['av-consent-gate'], '^Allow cloud AI$', 'button'),
  text('P1120', '"Moves"', ALIVE, '^Moves$'),
  control('P1120', `Radio "${NAME}"`, ALIVE, `^${NAME}`, 'radio-button'),
  text('P1120', 'Radio group "Your moves"', ALIVE, '^Your moves$', 'radio-group'),
  // The arrows move focus between the radios and wear nothing (the state fails otherwise).
  control(
    'P1120',
    'Up and Down move between moves',
    ['av-moves-keys'],
    '^Proof moves',
    'radio-button'
  ),
  text('P1120', '"Wearing"', ALIVE, '^Wearing$'),
  text('P1121', '"No moves yet…"', ['av-packs-empty'], '^No moves yet\\.'),
  control('P1122', '"Create"', ['av-create-ready'], '^Create$', 'button'),
  text('P1122', '"2 of 3 left this month"', ['av-create-ready'], '^2 of 3 left this month$'),
  control('P1123', '"Import moves…"', ALIVE, '^Import moves…', 'button'),
  control('P1124', '"Remove"', ['av-imported'], '^Remove$', 'button'),
  text('P1124', 'Confirm "Remove Proof moves?"', ['av-remove-ask'], '^Remove Proof moves\\?$'),
  control('P1124', '"Keep it"', ['av-remove-ask'], '^Keep it$', 'button'),
  text('P1125', '"Couldn\'t list your moves"', ['av-packs-error'], "^Couldn't list your moves$"),
  text('P1126', 'Dialog "Allow cloud AI"', ['av-consent-dialog'], '^Allow cloud AI$', 'dialog'),
  control('P1126', '"Not now"', ['av-consent-dialog'], '^Not now$', 'button')
]
