// Videorc Remote — the phone page. All protocol work lives in
// remote-client.js; this file is only DOM. Chat text is attacker-controlled
// (anyone can type in a livestream chat): it reaches the page through
// textContent only, never as markup.

import { RemoteClient, deviceFragment, parseFragment } from './remote-client.js'
import {
  NOTES_COPY,
  NOTES_THEME_LABELS,
  applyNotesPayload,
  emptyNotesState,
  findLineForChar,
  nextNotesTheme,
  normalizeNotesSize,
  normalizeNotesTheme,
  prompterStatusLabel,
  splitNotesLines
} from './notes.js'
import { phoneRole, roleAllows, stageKeys } from './stage.js'

const STORAGE_KEY = 'videorc.remote.device'
const NOTES_SIZE_STORAGE_KEY = 'videorc.remote.notes.size'
const NOTES_THEME_STORAGE_KEY = 'videorc.remote.notes.theme'
const MAX_ROWS = 300
const STICK_TO_BOTTOM_PX = 96
const HOLD_TO_STOP_MS = 700
/** Plan 174 I-11: past this, "Reconnecting…" becomes "Can't reach Videorc…". */
const UNREACHABLE_AFTER_MS = 10_000

const PAIR_TEXT =
  'In Videorc on your computer, open Settings → Remote and click “Pair a phone…”. Then scan the code with this phone’s camera.'
const UNREACHABLE_TEXT =
  'Check that this phone is on the same Wi-Fi as your computer, and that Videorc is open with Phone remote on.'

const $ = (id) => document.getElementById(id)
const el = (tag, className, text) => {
  const node = document.createElement(tag)
  if (className) node.className = className
  if (text !== undefined) node.textContent = text
  return node
}

// --- credentials -------------------------------------------------------

function storedCredentials() {
  try {
    return parseFragment(localStorage.getItem(STORAGE_KEY) ?? '')
  } catch {
    return null
  }
}

function rememberCredentials(credentials) {
  const fragment = deviceFragment(credentials)
  try {
    localStorage.setItem(STORAGE_KEY, fragment)
  } catch {
    // Private mode: the URL below still carries the credential.
  }
  // The origin is an IP address; if it changes, storage is gone. A bookmark
  // or home-screen icon made from THIS url keeps working regardless.
  history.replaceState(null, '', fragment)
}

function forgetCredentials() {
  try {
    localStorage.removeItem(STORAGE_KEY)
  } catch {
    // Nothing stored.
  }
  history.replaceState(null, '', location.pathname)
}

function deviceKind() {
  const agent = navigator.userAgent
  return /iPhone/.test(agent)
    ? 'iPhone'
    : /iPad|Macintosh.*Mobile/.test(agent)
      ? 'iPad'
      : /Android/.test(agent)
        ? 'Android'
        : 'Browser'
}

function deviceName() {
  const agent = navigator.userAgent
  const device = deviceKind()
  const browser = /CriOS|Chrome/.test(agent)
    ? 'Chrome'
    : /FxiOS|Firefox/.test(agent)
      ? 'Firefox'
      : /Safari/.test(agent)
        ? 'Safari'
        : ''
  return browser ? `${device} · ${browser}` : device
}

// --- chrome -------------------------------------------------------------

// Plan 174 I-11: a refusal reads as plain words. The desktop's own refusals
// are already copy; the backend's debounce and the transport are not.
function plainMessage(message, fallback) {
  if (typeof message !== 'string' || message === '') return fallback
  if (message.startsWith('Debounced')) return 'Tap again in a moment.'
  return message
}

// Plan 174 I-34: a phone that locks drops off the network, so the first
// pairing says how to keep it awake.
function autoLockTip() {
  const kind = deviceKind()
  if (kind === 'iPhone' || kind === 'iPad') {
    return `Keep this ${kind} awake while you stream: turn off Auto-Lock in Settings → Display & Brightness.`
  }
  if (kind === 'Android') {
    return 'Keep this phone awake while you stream: choose a longer Screen timeout in Settings → Display.'
  }
  return 'Keep this screen awake while you stream. If it sleeps, the remote reconnects when it wakes.'
}

let snackTimer = null
function snack(message) {
  const node = $('snack')
  node.textContent = message
  node.hidden = false
  clearTimeout(snackTimer)
  snackTimer = setTimeout(() => (node.hidden = true), 3500)
}

function showGate(title, text, { actions = false } = {}) {
  cancelHolds()
  releaseWakeLock()
  $('gate-title').textContent = title
  $('gate-text').textContent = text
  $('gate-actions').hidden = !actions
  $('view-gate').hidden = false
  $('view-comments').hidden = true
  $('view-deck').hidden = true
  $('view-notes').hidden = true
  $('tabs').hidden = true
}

let activeView = 'comments'
function showView(view) {
  if (view === 'notes' && !notesState.allowed) view = 'comments'
  if (view !== 'deck') cancelHolds()
  activeView = view
  $('view-gate').hidden = true
  $('tabs').hidden = false
  $('view-comments').hidden = view !== 'comments'
  $('view-deck').hidden = view !== 'deck'
  $('view-notes').hidden = view !== 'notes'
  for (const tab of $('tabs').querySelectorAll('button')) {
    tab.setAttribute('aria-pressed', String(tab.dataset.view === view))
  }
  if (view === 'comments') scrollToBottom()
  if (view === 'notes') {
    void acquireWakeLock()
    syncNotesPrompterScroll({ instant: true })
  } else {
    releaseWakeLock()
  }
}

const STATUS_TEXT = {
  connecting: 'Connecting…',
  reconnecting: 'Reconnecting…',
  unreachable: 'Can’t reach Videorc…',
  connected: 'Connected',
  unpaired: 'Not paired',
  idle: 'Offline'
}

// --- connection ---------------------------------------------------------

let everConnected = false
let unreachable = false
let unreachableTimer = null

function isConnected() {
  return client?.status === 'connected'
}

/**
 * Offline honesty (plan 174 I-11): every control is disabled while the phone
 * is not connected, the first connection shows a connecting screen instead of
 * a blank page, and after 10 s the words change to "Can't reach Videorc…".
 */
function paintConnection(status) {
  const trying = status === 'connecting' || status === 'reconnecting'
  if (!trying) {
    clearTimeout(unreachableTimer)
    unreachableTimer = null
    unreachable = false
  } else if (unreachableTimer === null && !unreachable) {
    unreachableTimer = setTimeout(() => {
      unreachableTimer = null
      unreachable = true
      paintConnection(client?.status ?? 'idle')
    }, UNREACHABLE_AFTER_MS)
  }
  const shown = trying && unreachable ? 'unreachable' : status
  $('status').dataset.status = shown
  $('status').textContent = STATUS_TEXT[shown] ?? STATUS_TEXT.idle
  $('offline-text').textContent = UNREACHABLE_TEXT
  $('offline').hidden = !(everConnected && trying && unreachable)
  if (!everConnected && trying) {
    if (unreachable) showGate('Can’t reach Videorc…', UNREACHABLE_TEXT, { actions: true })
    else showGate('Connecting to Videorc…', 'This takes a moment.')
  }
  const offline = status !== 'connected'
  for (const row of rows.values()) row.disabled = offline
}

// --- comments -----------------------------------------------------------

const rows = new Map()
let highlight = { phase: 'idle' }
let pendingId = null
let unseen = 0
let highlightTimer = null

const commentsView = $('view-comments')
const commentsList = $('comments')

function nearBottom() {
  return (
    commentsView.scrollHeight - commentsView.scrollTop - commentsView.clientHeight <
    STICK_TO_BOTTOM_PX
  )
}

function scrollToBottom() {
  commentsView.scrollTop = commentsView.scrollHeight
  unseen = 0
  $('jump').hidden = true
}

function messageText(message) {
  if (message.messageText) return message.messageText
  return (message.fragments ?? []).map((fragment) => fragment.text).join('')
}

// Up to two initials, as the desktop's monogram avatar (chat-avatar.tsx).
function initials(name) {
  const words = (name ?? '').trim().split(/\s+/).filter(Boolean)
  return (
    words
      .slice(0, 2)
      .map((word) => [...word][0].toUpperCase())
      .join('') || '?'
  )
}

// The platform mark closes the row on the far right. YouTube rows carry
// YouTube's official icon file, unmodified and 20 px tall (plan 165, Google's
// ToS report III.F.2a). X rows carry X's mark from its partner kit, white on
// the black tile like X's own app-icon lockup (plan 167). Other platforms
// keep a letter tile.
function platformGlyph(platform) {
  if (platform === 'youtube') {
    const glyph = el('span', 'glyph')
    glyph.dataset.platform = 'youtube'
    // The viewBox crops the file to the mark's own bounds, so the 20 px box
    // is the visible icon (the same framing as the desktop's YoutubeIcon).
    const svg = 'http://www.w3.org/2000/svg'
    const icon = document.createElementNS(svg, 'svg')
    icon.setAttribute('viewBox', '102.6875 119.167969 396 277.402343')
    icon.setAttribute('class', 'youtube-icon')
    icon.setAttribute('role', 'img')
    icon.setAttribute('aria-label', 'YouTube')
    const image = document.createElementNS(svg, 'image')
    image.setAttribute('href', '/youtube-icon.svg')
    image.setAttribute('width', '602.187')
    image.setAttribute('height', '515.868')
    icon.append(image)
    glyph.append(icon)
    return glyph
  }
  if (platform === 'x') {
    const glyph = el('span', 'glyph')
    glyph.dataset.platform = 'x'
    const icon = el('img', 'x-mark')
    icon.src = '/x-logo.svg'
    icon.alt = 'X'
    icon.draggable = false
    glyph.append(icon)
    return glyph
  }
  const glyph = el('span', 'glyph', (platform ?? '?').slice(0, 1).toUpperCase())
  glyph.dataset.platform = platform ?? ''
  return glyph
}

// X's own verified checks (plan 167), X's kit files. The projection sends a
// word; anything but these three shows no check.
const VERIFIED_CHECKS = {
  blue: 'Verified on X',
  business: 'Verified organization on X',
  government: 'Government account on X'
}

function verifiedCheck(verified) {
  if (!Object.prototype.hasOwnProperty.call(VERIFIED_CHECKS, verified)) return null
  const check = el('img', 'verified')
  check.src = `/x-verified-${verified}.svg`
  check.alt = VERIFIED_CHECKS[verified]
  check.title = VERIFIED_CHECKS[verified]
  check.draggable = false
  return check
}

function buildRow(message) {
  const row = el('button', 'comment')
  row.type = 'button'
  row.disabled = !isConnected()
  row.dataset.id = message.id
  row.dataset.kind = message.eventType ?? 'message'
  const glyph = platformGlyph(message.platform)
  const meta = el('span', 'meta')
  meta.append(el('span', 'author', message.authorName ?? ''))
  const check = verifiedCheck(message.authorVerified)
  if (check) meta.append(check)
  const role = (message.authorRoles ?? []).find((value) =>
    ['owner', 'broadcaster', 'moderator'].includes(value)
  )
  if (role) meta.append(el('span', 'role', role === 'moderator' ? 'mod' : 'host'))
  if (message.amountText) meta.append(el('span', 'amount', message.amountText))
  const avatar = el('span', 'avatar', initials(message.authorName))
  avatar.setAttribute('aria-hidden', 'true')
  row.append(avatar, meta, glyph, el('span', 'text', messageText(message)))
  if (message.isDeleted) row.dataset.deleted = 'true'
  return row
}

function upsertMessage(message, { scroll = true } = {}) {
  const stick = nearBottom()
  const existing = rows.get(message.id)
  const row = buildRow(message)
  // Real list semantics (plan 174 I-12): each button sits in its own item.
  const item = el('li')
  item.append(row)
  if (existing) existing.parentElement.replaceWith(item)
  else commentsList.append(item)
  rows.set(message.id, row)
  while (rows.size > MAX_ROWS) {
    const [oldestId, oldest] = rows.entries().next().value
    oldest.parentElement.remove()
    rows.delete(oldestId)
  }
  $('comments-empty').hidden = true
  paintHighlight()
  if (!scroll || existing) return
  if (stick || activeView !== 'comments') scrollToBottom()
  else {
    unseen += 1
    $('jump').textContent = `↓ ${unseen} new`
    $('jump').hidden = false
  }
}

function resetMessages(messages) {
  rows.clear()
  commentsList.replaceChildren()
  $('comments-empty').hidden = messages.length > 0
  for (const message of messages) upsertMessage(message, { scroll: false })
  scrollToBottom()
}

/** "On stream" is only ever painted from the backend-confirmed highlight. */
function paintHighlight() {
  const msLeft = highlight.expiresAt ? Date.parse(highlight.expiresAt) - Date.now() : null
  // The backend's clear event is authoritative. If it was missed (a network
  // blip at the wrong moment) the card is gone from the stream anyway — never
  // leave a stale "On stream" badge behind.
  if (highlight.phase === 'live' && msLeft !== null && msLeft < -1500) {
    highlight = { phase: 'idle' }
    renderDeck()
  }
  const liveId = highlight.phase === 'live' ? highlight.messageId : null
  const secondsLeft = msLeft === null ? null : Math.max(0, Math.ceil(msLeft / 1000))
  for (const [id, row] of rows) {
    const isLive = id === liveId
    row.dataset.live = String(isLive)
    row.setAttribute('aria-pressed', String(isLive))
    row.dataset.pending = String(id === pendingId && !isLive)
    const meta = row.querySelector('.meta')
    let badge = meta.querySelector('.onstream')
    if (isLive) {
      if (!badge) meta.append((badge = el('span', 'onstream')))
      // The desktop's words (plan 174 I-14): "On stream", like Stream Manager.
      badge.textContent = secondsLeft === null ? 'On stream' : `On stream ${secondsLeft}s`
    } else badge?.remove()
  }
  clearInterval(highlightTimer)
  highlightTimer = liveId ? setInterval(paintHighlight, 500) : null
}

// --- deck ---------------------------------------------------------------

let describe = null
let state = null
// Plan 267 P3: `producer` hides the keys the desktop would refuse.
let role = 'full'
let sessionControl = null
// Plan 267 review: each person's key by identity, kept across redraws while
// nothing about it changed or while it is held, so a state tick during the
// hold never cancels a spotlight.
let personKeys = new Map()
const holdOwners = new Map()

function cancelHolds() {
  for (const owner of holdOwners.values()) owner.cancel()
}

function retireKey(node) {
  holdOwners.get(node)?.dispose()
  holdOwners.delete(node)
}

function retireSessionControl() {
  if (sessionControl) retireKey(sessionControl.node)
  sessionControl = null
}

// Keep retained controls attached: removing and re-inserting a held button can
// lose its release route in the browser. Every removed hold owner is disposed.
function updateKeys(container, nodes) {
  for (const node of [...container.children]) {
    if (!nodes.includes(node)) {
      retireKey(node)
      node.remove()
    }
  }
  nodes.forEach((node, index) => {
    const current = container.children[index]
    if (current !== node) container.insertBefore(node, current ?? null)
  })
}

function key({
  name,
  hint,
  on = false,
  toggle = false,
  accent,
  disabled = false,
  onTap,
  onHold,
  holdHint = 'Hold to stop.'
}) {
  const node = el('button', 'key')
  node.type = 'button'
  node.disabled = disabled || !isConnected()
  node.dataset.on = String(on)
  // A key that stays on (a scene, a takeover, system audio) says so to a
  // screen reader too (plan 174 I-12).
  if (toggle) node.setAttribute('aria-pressed', String(on))
  // Plan 208 D8: `primary` is the chrome primary, `record` the red LED, lit
  // while it is on (a recording or livestream runs).
  if (accent) node.dataset.accent = accent
  if (accent === 'record' && on) node.dataset.lit = ''
  node.append(el('span', 'name', name))
  if (hint) node.append(el('span', 'hint', hint))
  if (!onHold) {
    node.addEventListener('click', onTap)
    return node
  }
  node.append(el('span', 'hold'))
  // A key that also taps (a person on the Stage, plan 267) taps from the
  // keyboard too: Enter and Space click with no pointer (`detail` 0). A
  // hold is never a keyboard action, so Stop stays a deliberate hold.
  if (onTap) {
    node.addEventListener('click', (event) => {
      if (event.detail === 0) onTap()
    })
  }
  let timer = null
  let pointerId = null
  let retired = false
  const available = () =>
    !retired &&
    node.isConnected &&
    !node.disabled &&
    client?.status === 'connected' &&
    activeView === 'deck' &&
    document.visibilityState === 'visible'
  const cancel = () => {
    clearTimeout(timer)
    timer = null
    pointerId = null
    node.dataset.holding = 'false'
  }
  holdOwners.set(node, {
    cancel,
    dispose: () => {
      retired = true
      cancel()
    }
  })
  node.addEventListener('pointerdown', (event) => {
    if (pointerId !== null || !available()) return
    pointerId = event.pointerId
    node.dataset.holding = 'true'
    timer = setTimeout(() => {
      timer = null
      node.dataset.holding = 'false'
      // Keep the pointer owned until release: repeated down events must not
      // re-arm the same gesture after it has already sent its single intent.
      if (available()) onHold()
    }, HOLD_TO_STOP_MS)
  })
  for (const type of ['pointerup', 'pointerleave', 'pointercancel']) {
    node.addEventListener(type, (event) => {
      if (event.pointerId !== pointerId) return
      // A key that also taps (a person on the Stage, plan 267) takes a short
      // press as its tap; a hold-only key says how to use it.
      if (timer !== null && type === 'pointerup') {
        if (onTap) onTap()
        else snack(holdHint)
      }
      cancel()
    })
  }
  node.addEventListener('contextmenu', (event) => event.preventDefault())
  return node
}

async function send(intent) {
  const result = await client.intent(intent)
  if (!result.ok) snack(plainMessage(result.message, 'That didn’t work. Try again.'))
}

function renderDeck() {
  if (!describe || !state) return
  const streaming = state.streamEnabled
  $('live').hidden = !(state.sessionActive && streaming)
  // Plan 174 I-34: recording without a livestream shows REC.
  $('rec').hidden = !(state.sessionActive && !streaming)
  const connected = isConnected()

  const action = streaming
    ? state.sessionActive
      ? 'streamStop'
      : 'streamStart'
    : state.sessionActive
      ? 'recordStop'
      : 'recordStart'
  // A producer runs the picture, never the session or the host's devices:
  // no session key at all, so no hold owner is left behind (plan 267 review).
  const producer = role === 'producer'
  if (
    producer ||
    sessionControl?.action !== action ||
    sessionControl?.sessionState !== state.sessionState ||
    sessionControl?.connected !== connected
  ) {
    retireSessionControl()
  }
  const session = producer
    ? null
    : state.sessionActive
      ? (sessionControl?.node ??
        key({
          name: streaming ? 'End livestream' : 'Stop recording',
          hint: 'Hold to stop',
          on: true,
          accent: 'record',
          onHold: () => send({ kind: action })
        }))
      : key({
          name: streaming ? 'Go Live' : 'Record',
          hint: streaming && state.recordEnabled ? 'Stream + record' : 'Tap to start',
          // Like the desktop: Record is the unlit LED, Go Live the chrome primary.
          accent: streaming ? 'primary' : 'record',
          onTap: () => send({ kind: action })
        })
  if (session) {
    sessionControl = { action, sessionState: state.sessionState, connected, node: session }
  }
  // Plan 174 I-13: the key names the state, and a muted microphone never
  // lights up red (red means recording or on air).
  const mic = key({
    name: state.micMuted ? 'Mic muted' : 'Mic on',
    hint: state.micMuted ? 'Tap to unmute' : 'Tap to mute',
    onTap: () => send({ kind: 'micToggle' })
  })
  // Plan 069: only while the desktop can capture it, like the Studio row. The
  // phone sees an on/off boolean and nothing else about system audio.
  const systemAudio = state.systemAudioAvailable
    ? key({
        name: 'System audio',
        hint: state.systemAudioOn ? 'On' : 'Off',
        on: state.systemAudioOn,
        toggle: true,
        onTap: () => send({ kind: 'systemAudioToggle' })
      })
    : null
  const comments = key({
    name: 'Take off stream',
    hint: highlight.phase === 'live' ? 'On stream now' : 'Nothing on stream',
    disabled: highlight.phase !== 'live',
    onTap: () => send({ kind: 'commentHighlightClear' })
  })
  updateKeys(
    $('deck-main'),
    (producer ? [comments] : [session, mic, systemAudio, comments]).filter((node) => node !== null)
  )

  // Plan 267 P2: the talk-show stage while a room is open. The desktop
  // applies each key with the Show stage's rules and says why it refuses.
  const stage = stageKeys(state.room)
  for (const id of ['stage-label', 'deck-layouts', 'people-label', 'deck-people']) {
    $(id).hidden = stage === null
  }
  updateKeys(
    $('deck-layouts'),
    (stage?.layouts ?? []).map((layout) =>
      key({
        name: layout.name,
        hint: layout.hint,
        on: layout.on,
        toggle: true,
        disabled: layout.disabled,
        onTap: () => send(layout.intent)
      })
    )
  )
  const keptPeople = new Map()
  const people = (stage?.people ?? []).map((person) => {
    const signature = JSON.stringify([person, connected])
    const kept = personKeys.get(person.identity)
    const node =
      kept && (kept.signature === signature || kept.node.dataset.holding === 'true')
        ? kept.node
        : key({
            name: person.name,
            hint: person.hint,
            on: person.on,
            toggle: true,
            disabled: person.disabled,
            onTap: person.tap ? () => send(person.tap) : undefined,
            onHold: person.hold ? () => send(person.hold) : undefined,
            holdHint: person.holdHint
          })
    keptPeople.set(person.identity, {
      signature: kept?.node === node ? kept.signature : signature,
      node
    })
    return node
  })
  personKeys = keptPeople
  updateKeys($('deck-people'), people)

  const savedScenes = state.savedScenes ?? []
  $('scenes-label').hidden = savedScenes.length === 0
  $('deck-scenes').replaceChildren(
    ...savedScenes.map(({ id, name }) =>
      key({
        name,
        on: state.activeSavedSceneId === id,
        toggle: true,
        onTap: () => send({ kind: 'sceneApply', sceneId: id })
      })
    )
  )

  const takeovers = describe.takeovers ?? []
  $('takeovers-label').hidden = false
  $('deck-takeovers').replaceChildren(
    key({
      name: state.screenHidden ? 'Screen hidden' : 'Hide screen',
      on: Boolean(state.screenHidden),
      toggle: true,
      // A producer hides and never shows: only the host puts it back.
      disabled: !roleAllows(role, 'screenHideToggle') && Boolean(state.screenHidden),
      onTap: () =>
        send({ kind: roleAllows(role, 'screenHideToggle') ? 'screenHideToggle' : 'screenHide' })
    }),
    ...takeovers.map((takeover) => {
      const on = state.activeTakeoverId === takeover.id
      return key({
        name: takeover.name,
        hint: on ? 'Showing. Tap to hide' : undefined,
        on,
        toggle: true,
        onTap: () =>
          send(on ? { kind: 'takeoverHide' } : { kind: 'takeoverShow', assetId: takeover.id })
      })
    })
  )

  // Plan 186: banners by name only (never an image or a path), each its own
  // explicit show or hide, from the `shown` describe carries.
  const banners = describe.banners ?? []
  $('banners-label').hidden = banners.length === 0
  $('deck-banners').replaceChildren(
    ...banners.map((banner) =>
      key({
        name: banner.name,
        hint: banner.shown ? 'Showing. Tap to hide' : undefined,
        on: banner.shown,
        toggle: true,
        onTap: () => send({ kind: banner.shown ? 'bannerHide' : 'bannerShow', bannerId: banner.id })
      })
    )
  )

  // Plan 189: the soundboard by name only (never a file, a path or audio).
  // A tap is a press, so each sound plays the way its mode says on the
  // desktop; Stop all sounds stops every one.
  const sounds = describe.sounds ?? []
  $('sounds-label').hidden = sounds.length === 0
  $('deck-sounds').replaceChildren(
    ...sounds.map((sound) =>
      key({
        name: sound.name,
        hint: sound.playing ? 'Playing' : undefined,
        on: sound.playing,
        onTap: () => send({ kind: 'soundPlay', soundId: sound.id })
      })
    ),
    ...(sounds.length
      ? [
          key({
            name: 'Stop all sounds',
            disabled: !sounds.some((sound) => sound.playing),
            onTap: () => send({ kind: 'soundStop' })
          })
        ]
      : [])
  )
}

// A banner shown or hidden (plan 186) or a sound that starts or stops (plan
// 189) changes describe, not state, and every change the desktop publishes
// arrives as remote.state: re-read describe after each one, one read at a
// time, keeping the newer state from events.
let describeReading = false
let describeStale = false
async function refreshDescribe() {
  if (describeReading) {
    describeStale = true
    return
  }
  describeReading = true
  try {
    const answer = await client?.describe()
    if (answer?.describe) {
      describe = answer.describe
      renderDeck()
    }
  } catch {
    // The next remote.state reads it again.
  } finally {
    describeReading = false
    if (describeStale) {
      describeStale = false
      void refreshDescribe()
    }
  }
}

/** The renderer publishes describe/state shortly AFTER it connects. */
async function loadDescribe(attempt = 0) {
  try {
    const answer = await client.describe()
    if (answer.describe && answer.state) {
      describe = answer.describe
      state = answer.state
      renderDeck()
      return
    }
  } catch {
    // Falls through to the retry.
  }
  if (client.status === 'connected' && attempt < 20) {
    setTimeout(() => loadDescribe(attempt + 1), 1000)
  }
}

// --- notes (read-only) --------------------------------------------------

let notesState = emptyNotesState()
let notesRenderedText = null
let notesRenderedLines = []
let notesFollowing = true
let notesProgrammaticScrollUntil = 0
let notesUserSize = readStoredNotesSize()
let notesTheme = readStoredNotesTheme()
let wakeLock = null

function readStoredNotesSize() {
  try {
    const raw = localStorage.getItem(NOTES_SIZE_STORAGE_KEY)
    return raw ? normalizeNotesSize(raw, null) : null
  } catch {
    return null
  }
}

function readStoredNotesTheme() {
  try {
    return normalizeNotesTheme(localStorage.getItem(NOTES_THEME_STORAGE_KEY))
  } catch {
    return 'auto'
  }
}

function applyThemePreference(theme) {
  notesTheme = normalizeNotesTheme(theme)
  if (notesTheme === 'auto') delete document.documentElement.dataset.theme
  else document.documentElement.dataset.theme = notesTheme
  $('notes-theme').textContent = NOTES_THEME_LABELS[notesTheme]
  try {
    localStorage.setItem(NOTES_THEME_STORAGE_KEY, notesTheme)
  } catch {
    // Private mode.
  }
}

function effectiveNotesSize() {
  return notesUserSize ?? notesState.fontScale ?? 'lg'
}

function paintNotesSize() {
  const size = effectiveNotesSize()
  $('notes-content').dataset.size = size
  for (const btn of $('notes-sizes').querySelectorAll('button')) {
    btn.setAttribute('aria-pressed', String(btn.dataset.notesSize === size))
  }
}

function setUserNotesSize(size) {
  notesUserSize = normalizeNotesSize(size, 'lg')
  try {
    localStorage.setItem(NOTES_SIZE_STORAGE_KEY, notesUserSize)
  } catch {
    // Private mode.
  }
  paintNotesSize()
  syncNotesPrompterScroll({ instant: true })
}

async function acquireWakeLock() {
  if (activeView !== 'notes' || !notesState.allowed || document.visibilityState !== 'visible') {
    return
  }
  if (wakeLock || !navigator.wakeLock?.request) return
  try {
    wakeLock = await navigator.wakeLock.request('screen')
    wakeLock.addEventListener?.('release', () => {
      wakeLock = null
    })
  } catch {
    // HTTP origins or older browsers may decline Wake Lock; the auto-lock tip
    // already explains how to keep the screen on.
  }
}

function releaseWakeLock() {
  const held = wakeLock
  wakeLock = null
  if (held) void held.release?.().catch(() => {})
}

function clearNotesOnPhone({ notify = false } = {}) {
  const wasOnNotes = activeView === 'notes'
  const hadNotes = notesState.allowed || notesRenderedText !== null
  notesState = emptyNotesState()
  notesRenderedText = null
  notesRenderedLines = []
  notesFollowing = true
  $('notes-content').replaceChildren()
  $('notes-truncated').hidden = true
  $('notes-empty').hidden = true
  $('notes-prompter-pill').hidden = true
  $('notes-guide').hidden = true
  $('notes-follow').hidden = true
  $('tab-notes').hidden = true
  $('tabs').dataset.notes = 'false'
  releaseWakeLock()
  if (wasOnNotes) showView('comments')
  if (notify && hadNotes && wasOnNotes) snack(NOTES_COPY.clearedSnack)
}

function renderNotesLines(text) {
  if (notesRenderedText === text) return
  notesRenderedText = text
  notesRenderedLines = splitNotesLines(text)
  const container = $('notes-content')
  container.replaceChildren()
  for (let i = 0; i < notesRenderedLines.length; i++) {
    const line = notesRenderedLines[i]
    const p = el('p', line.blank ? 'notes-line notes-blank' : 'notes-line')
    p.dataset.line = String(i)
    // Always textContent, never innerHTML.
    p.textContent = line.blank ? '\u00a0' : line.text
    container.append(p)
  }
}

function syncNotesPrompterScroll({ instant = false } = {}) {
  const prompter = notesState.prompter
  const scrollEl = $('notes-scroll')
  if (!prompter || !notesState.allowed || !notesFollowing || activeView !== 'notes') return
  const lineIndex = findLineForChar(notesRenderedLines, prompter.placeChars)
  let targetTop = 0
  const node = lineIndex >= 0 ? $('notes-content').children[lineIndex] : null
  if (node) {
    const line = notesRenderedLines[lineIndex]
    const within =
      line.end > line.start
        ? Math.max(0, Math.min(1, (prompter.placeChars - line.start) / (line.end - line.start)))
        : 0
    const anchorY = node.offsetTop + node.offsetHeight * within
    // Place the desktop reading line inside the upper reading guide band (~22%).
    targetTop = Math.max(0, anchorY - scrollEl.clientHeight * 0.22)
  } else {
    const maxScroll = Math.max(0, scrollEl.scrollHeight - scrollEl.clientHeight)
    targetTop = (prompter.progress / 1000) * maxScroll
  }
  notesProgrammaticScrollUntil = Date.now() + 350
  scrollEl.scrollTo({
    top: targetTop,
    behavior:
      instant || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth'
  })
}

function paintNotesPrompterLines() {
  const prompter = notesState.prompter
  const children = $('notes-content').children
  if (!prompter || !notesState.allowed) {
    for (const node of children) {
      delete node.dataset.active
      delete node.dataset.past
    }
    return
  }
  const activeIndex = findLineForChar(notesRenderedLines, prompter.placeChars)
  for (let i = 0; i < children.length; i++) {
    const node = children[i]
    node.dataset.active = String(i === activeIndex)
    node.dataset.past = String(activeIndex >= 0 && i < activeIndex)
  }
}

function handleNotesUpdate(payload) {
  const wasAllowed = notesState.allowed
  const hadPrompter = Boolean(notesState.prompter)
  const next = applyNotesPayload(payload)
  if (!next.allowed) {
    clearNotesOnPhone({ notify: wasAllowed })
    return
  }
  notesState = next
  $('tab-notes').hidden = false
  $('tabs').dataset.notes = 'true'
  paintNotesSize()

  const hasText = next.text.trim().length > 0
  renderNotesLines(next.text)
  $('notes-empty').textContent = NOTES_COPY.empty
  $('notes-empty').hidden = hasText
  $('notes-truncated').textContent = NOTES_COPY.truncated
  $('notes-truncated').hidden = !next.truncated

  const prompter = next.prompter
  const pillText = prompterStatusLabel(prompter)
  $('notes-prompter-pill').textContent = pillText ?? ''
  $('notes-prompter-pill').hidden = !pillText
  $('notes-guide').hidden = !prompter
  $('notes-scroll').dataset.prompter = prompter ? 'true' : 'false'
  paintNotesPrompterLines()

  if (!prompter) {
    notesFollowing = true
    $('notes-follow').hidden = true
  } else {
    if (!hadPrompter) notesFollowing = true
    $('notes-follow').hidden = notesFollowing
    syncNotesPrompterScroll({ instant: !hadPrompter })
  }
}

// --- wiring -------------------------------------------------------------

let client = null

/**
 * "Forget this computer" (plan 174 I-34): drops this phone's key for Videorc.
 * The computer still lists the phone until it is removed there, which the
 * confirmation says; the phone has no way to remove itself.
 */
function forgetComputer() {
  const confirmed = window.confirm(
    'Forget this computer? This phone stops controlling Videorc until you pair it again. To remove it from Videorc too, open Settings → Remote on your computer.'
  )
  if (!confirmed) return
  const current = client
  client = null
  current?.close()
  clearNotesOnPhone()
  forgetCredentials()
  everConnected = false
  paintConnection('unpaired')
  $('offline').hidden = true
  $('tip').hidden = true
  $('live').hidden = true
  $('rec').hidden = true
  showGate('Pair this phone', PAIR_TEXT)
}

function start() {
  const credentials = parseFragment(location.hash) ?? storedCredentials()
  if (!credentials) {
    showGate('Pair this phone', PAIR_TEXT)
    $('status').dataset.status = 'unpaired'
    $('status').textContent = STATUS_TEXT.unpaired
    return
  }
  if (credentials.kind === 'pair') {
    // Get the single-use secret out of the address bar and history at once.
    history.replaceState(null, '', location.pathname)
  }

  const current = new RemoteClient({
    url: `ws://${location.host}/ws`,
    credentials,
    deviceName: deviceName()
  })
  client = current
  // Events from a client this page has forgotten change nothing.
  const own =
    (listener) =>
    (...args) => {
      if (client === current) listener(...args)
    }
  current.on(
    'paired',
    own((paired) => {
      rememberCredentials(paired)
      $('tip-text').textContent = autoLockTip()
      $('tip').hidden = false
    })
  )
  current.on(
    'status',
    own(({ status, detail }) => {
      if (status !== 'connected') retireSessionControl()
      if (status === 'connected') {
        everConnected = true
        role = phoneRole(detail)
        if (detail?.notesAllowed === false) clearNotesOnPhone()
      }
      paintConnection(status)
      renderDeck()
      if (status === 'connected') {
        showView(activeView)
        void loadDescribe()
        void current.chatSnapshot().catch(() => {})
      } else if (status === 'unpaired') {
        clearNotesOnPhone()
        forgetCredentials()
        everConnected = false
        showGate('Scan a new code', detail?.message ?? 'This phone is no longer paired.')
      }
    })
  )
  current.on(
    'state',
    own((next) => {
      state = next
      if (!describe) void loadDescribe()
      else void refreshDescribe()
      renderDeck()
    })
  )
  current.on(
    'chat.message',
    own((message) => upsertMessage(message))
  )
  current.on('chat.reset', own(resetMessages))
  current.on(
    'highlight',
    own((next) => {
      highlight = next ?? { phase: 'idle' }
      if (highlight.phase !== 'idle') pendingId = null
      if (highlight.phase === 'failed' && highlight.reason) snack(highlight.reason)
      paintHighlight()
      renderDeck()
    })
  )
  current.on('notes', own(handleNotesUpdate))
  current.connect().catch(() => {})
}

commentsList.addEventListener('click', async (event) => {
  const row = event.target.closest('.comment')
  if (!row || row.disabled || !isConnected()) return
  const id = row.dataset.id
  const isLive = highlight.phase === 'live' && highlight.messageId === id
  pendingId = isLive ? null : id
  paintHighlight()
  const result = await client.intent(
    isLive ? { kind: 'commentHighlightClear' } : { kind: 'commentHighlight', messageId: id }
  )
  if (pendingId === id) pendingId = null
  if (!result.ok) snack(plainMessage(result.message, 'Couldn’t put that message on stream.'))
  paintHighlight()
})

commentsView.addEventListener('scroll', () => {
  if (nearBottom()) {
    unseen = 0
    $('jump').hidden = true
  }
})
$('jump').addEventListener('click', scrollToBottom)
$('tip-dismiss').addEventListener('click', () => ($('tip').hidden = true))
// Try again and Forget this computer sit in the offline banner, the
// can't-reach screen and the Controls footer.
document.addEventListener('click', (event) => {
  const action = event.target.closest?.('[data-action]')?.dataset.action
  if (action === 'retry') {
    // Back to "Reconnecting…" for another 10 s, so the tap visibly does something.
    clearTimeout(unreachableTimer)
    unreachableTimer = null
    unreachable = false
    client?.reconnectNow()
    if (client) paintConnection(client.status)
  } else if (action === 'forget') forgetComputer()
})
$('tabs').addEventListener('click', (event) => {
  const view = event.target.closest('button')?.dataset.view
  if (view) showView(view)
})
$('notes-sizes').addEventListener('click', (event) => {
  const size = event.target.closest('button')?.dataset.notesSize
  if (size) setUserNotesSize(size)
})
$('notes-theme').addEventListener('click', () => {
  applyThemePreference(nextNotesTheme(notesTheme))
})
$('notes-follow').addEventListener('click', () => {
  notesFollowing = true
  $('notes-follow').hidden = true
  syncNotesPrompterScroll({ instant: false })
})
const markNotesManualScroll = () => {
  if (!notesState.prompter || !notesFollowing) return
  if (Date.now() < notesProgrammaticScrollUntil) return
  notesFollowing = false
  $('notes-follow').hidden = false
}
$('notes-scroll').addEventListener('wheel', markNotesManualScroll, { passive: true })
$('notes-scroll').addEventListener('touchmove', markNotesManualScroll, { passive: true })

// A phone that slept or changed network reconnects the moment it is looked at.
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState !== 'visible') {
    cancelHolds()
    releaseWakeLock()
  }
  if (document.visibilityState === 'visible') {
    if (client?.status === 'reconnecting') client.reconnectNow()
    if (activeView === 'notes') void acquireWakeLock()
  }
})
window.addEventListener('pagehide', () => {
  cancelHolds()
  releaseWakeLock()
})

applyThemePreference(notesTheme)
paintNotesSize()
start()
