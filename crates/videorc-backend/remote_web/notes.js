// Read-only Notes view on the phone remote: pure helpers over the pushed
// `remote.notes` payload so Node unit tests hold every safety rule directly.
//
// Notes text never touches localStorage, sessionStorage or URLs. Display
// preferences (text size and theme override) are the only things stored on the
// phone.

export const NOTES_SIZES = ['sm', 'md', 'lg', 'xl']
export const NOTES_THEMES = ['auto', 'dark', 'light']

export const NOTES_SIZE_LABELS = {
  sm: 'S',
  md: 'M',
  lg: 'L',
  xl: 'XL'
}

export const NOTES_THEME_LABELS = {
  auto: 'Auto',
  dark: 'Dark',
  light: 'Light'
}

export const NOTES_COPY = {
  empty: 'No notes yet. Type in Notes on your computer to read them here.',
  truncated: 'Showing the first part of a very long note.',
  clearedSnack: 'Notes cleared from this phone.',
  followDesktop: 'Follow desktop',
  following: 'Following desktop',
  playing: 'Playing',
  paused: 'Paused',
  counting: 'Get ready',
  ended: 'End'
}

export function normalizeNotesSize(value, fallback = 'lg') {
  return NOTES_SIZES.includes(value) ? value : fallback
}

export function normalizeNotesTheme(value) {
  return NOTES_THEMES.includes(value) ? value : 'auto'
}

export function nextNotesTheme(current) {
  const index = NOTES_THEMES.indexOf(normalizeNotesTheme(current))
  return NOTES_THEMES[(index + 1) % NOTES_THEMES.length]
}

export function emptyNotesState() {
  return {
    allowed: false,
    text: '',
    truncated: false,
    fontScale: 'lg',
    prompter: null
  }
}

/**
 * Fold an incoming `remote.notes` event payload into the phone's in-memory
 * state. Any refusal, turn-off, revoke or malformed payload wipes the text at
 * once so stale notes can never linger in memory or on screen.
 *
 * Position-only teleprompter ticks omit `text` to avoid resending the full
 * script at 4 Hz; when `previous` is already allowed, keep its rendered text
 * and font scale while updating `prompter`.
 */
export function applyNotesPayload(payload, previous = null) {
  if (!payload || payload.allowed !== true || payload.cleared === true) {
    return emptyNotesState()
  }
  const hasPrevious = previous?.allowed === true
  const hasText = typeof payload.text === 'string'
  const text = hasText ? payload.text : hasPrevious ? previous.text : ''
  const truncated = hasText
    ? Boolean(payload.truncated)
    : hasPrevious
      ? Boolean(previous.truncated)
      : false
  const fontScale =
    payload.fontScale !== undefined
      ? normalizeNotesSize(payload.fontScale, 'lg')
      : hasPrevious
        ? normalizeNotesSize(previous.fontScale, 'lg')
        : 'lg'
  const prompter = normalizePrompter(payload.prompter)
  return {
    allowed: true,
    text,
    truncated,
    fontScale,
    prompter
  }
}

export function normalizePrompter(raw) {
  if (!raw || typeof raw !== 'object') return null
  const state = raw.state
  if (!['counting', 'playing', 'paused', 'ended'].includes(state)) return null
  const placeChars = Number.isFinite(raw.placeChars) ? Math.max(0, Math.floor(raw.placeChars)) : 0
  const progress = Number.isFinite(raw.progress)
    ? Math.max(0, Math.min(1000, Math.round(raw.progress)))
    : 0
  const wordsPerMinute = Number.isFinite(raw.wordsPerMinute)
    ? Math.max(0, Math.round(raw.wordsPerMinute))
    : 150
  const count =
    state === 'counting' && Number.isFinite(raw.count) && raw.count > 0
      ? Math.floor(raw.count)
      : null
  return { state, placeChars, progress, wordsPerMinute, count }
}

/**
 * Split note text into lines with exact character offsets `[start, end]`,
 * preserving blank lines so the phone's layout matches the desktop script
 * and teleprompter character offsets map cleanly to DOM nodes.
 */
export function splitNotesLines(text) {
  if (!text) return []
  const lines = []
  let start = 0
  while (start <= text.length) {
    const nl = text.indexOf('\n', start)
    const rawEnd = nl === -1 ? text.length : nl
    const hasCr = rawEnd > start && text.charCodeAt(rawEnd - 1) === 13
    const line = text.slice(start, hasCr ? rawEnd - 1 : rawEnd)
    lines.push({ text: line, start, end: rawEnd, blank: line.trim().length === 0 })
    if (nl === -1) break
    start = nl + 1
  }
  return lines
}

/**
 * Find the line index holding `placeChars` (clamped to valid lines).
 */
export function findLineForChar(lines, placeChars) {
  if (!lines.length) return -1
  const target = Math.max(0, placeChars)
  for (let i = 0; i < lines.length; i++) {
    if (target <= lines[i].end) return i
  }
  return lines.length - 1
}

/**
 * Short status label for the Notes toolbar while the desktop teleprompter is
 * active, or null while editing.
 */
export function prompterStatusLabel(prompter) {
  if (!prompter) return null
  switch (prompter.state) {
    case 'counting':
      return prompter.count ? `${NOTES_COPY.counting} · ${prompter.count}` : NOTES_COPY.counting
    case 'playing':
      return prompter.wordsPerMinute
        ? `${NOTES_COPY.playing} · ${prompter.wordsPerMinute} wpm`
        : NOTES_COPY.playing
    case 'paused':
      return NOTES_COPY.paused
    case 'ended':
      return NOTES_COPY.ended
    default:
      return null
  }
}
