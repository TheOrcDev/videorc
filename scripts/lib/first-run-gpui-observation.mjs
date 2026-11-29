// The GPUI app's `first-run-state`, `notifications-state` and `ui-tree` mapped
// into the observation `evaluateFirstRunSmokeStep` reads. The shared gate was
// written against Electron's renderer (`[data-first-run-*]` attributes and
// computed styles); every field GPUI actually exposes is read from the live app
// here, and every Electron-only field GPUI does not expose is listed in
// `GPUI_FIRST_RUN_OBSERVATION_SKIPS` so the smoke prints it as a named SKIP
// rather than passing silently. No browser, no filesystem.
import {
  FIRST_RUN_SOURCE_START_PATTERNS,
  firstRunSourceStartLines
} from './first-run-smoke-gate.mjs'

export const GPUI_LIGHT_MORE_CONTRAST_BRIGHTNESS = 0.85

export const GPUI_LAUNCH_QUIET_PASSIVE_WATCH_MS = 6000

/**
 * Every shared-gate observation that has no direct GPUI oracle. The smoke
 * prints each of these as a named SKIP in `report.skips` so nothing passes
 * under a silent constant.
 */
export const GPUI_FIRST_RUN_OBSERVATION_SKIPS = Object.freeze([
  {
    name: 'setup-hides-sidebar',
    reason:
      'KNOWN GAP (observability): GPUI renders setup as a full-window overlay over the mounted workspace; ui-tree does not prove visual occlusion while setup is open (sidebar presence is verified from ui-tree once setup closes)'
  },
  {
    name: 'workspace-before-setup',
    reason:
      'KNOWN GAP (observability): GPUI first-run-state exposes openedEver only, with no pre-setup paint witness for workspaceBeforeSetup'
  },
  {
    name: 'backdrop-look-id',
    reason:
      'KNOWN GAP (observability): GPUI first-run-state does not report the backdrop look identifier (assumed polished)'
  },
  {
    name: 'css-backdrop-filters',
    reason:
      'Electron-only: GPUI draws backdrop tone from Rust shader uniforms (fr.tone) rather than CSS pictureFilter/posterFilter'
  },
  {
    name: 'webgl-context-loss',
    reason:
      'Electron-only: GPUI uses a Metal backdrop player (verified dropped via presentedFrames === null) rather than WebGL contexts'
  },
  {
    name: 'whats-new',
    reason:
      "KNOWN GAP P1433: no automatic What's New in GPUI, so whatsNewOverSetup is vacuously false"
  }
])

const parse = (raw) => {
  if (raw === null || raw === undefined) return null
  try {
    return typeof raw === 'string' ? JSON.parse(raw) : raw
  } catch {
    return null
  }
}

/** The tone as the CSS the gate expects, from the app's tone numbers. */
export function gpuiToneFacts(tone) {
  const light = tone.inverse === true
  const filter = (brightness) => `brightness(${brightness.toFixed(2)})`
  return {
    theme: light ? 'light' : 'dark',
    tone: light ? 'inverse' : 'normal',
    moreContrast: tone.increaseContrast === true,
    pictureFilter: light
      ? tone.brightness < 1
        ? `invert(1) brightness(${tone.brightness.toFixed(2)})`
        : 'invert(1)'
      : 'none',
    posterFilter: light ? 'none' : filter(1 - tone.shaderDim)
  }
}

/**
 * Collects every toast and notification entry text from `notifications-state`,
 * merged with any earlier texts seen in the same launch. Returns `null` when
 * the hook is missing so a broken notifications hook never silently reads `[]`.
 */
export function gpuiNotificationTexts(notifications, seen = []) {
  if (!notifications || notifications.hook !== true) return null
  const out = []
  const add = (text) => {
    if (typeof text !== 'string' || !text.length) return
    if (!out.includes(text)) out.push(text)
  }
  for (const text of seen ?? []) add(text)
  for (const toast of notifications.toasts ?? []) {
    if (typeof toast === 'string') add(toast)
    else add(toast?.text)
  }
  for (const entry of notifications.entries ?? []) {
    if (!entry || typeof entry.title !== 'string') continue
    add(entry.detail ? `${entry.title}: ${entry.detail}` : entry.title)
  }
  return out
}

/**
 * True when `first-run-state` and the painted `ui-tree` agree on whether setup
 * (and its current primary button) or the workspace sidebar is on screen.
 * Used to wait out a 1-frame mid-transition paint window without hiding
 * duplicate primaries (`primaryCount > 1` still returns true so the gate fails
 * on it) or permanent divergence (which fails at deadline with both snapshots).
 */
export function frAndUiTreeAgree(fr, ui) {
  if (!fr || !ui) return false
  if (fr.open === true) {
    if (fr.primary) return typeof ui.primaryCount === 'number' && ui.primaryCount > 0
    return ui.primaryCount === 0
  }
  return ui.sidebarVisible === true
}

/**
 * @param {object} fr `first-run-state`'s answer
 * @param {{recordRaw?: string|null, configRaw?: string|null, registryRaw?: string|null}} stored
 * @param {{
 *   notifications?: object|null,
 *   seenToasts?: string[],
 *   ui?: { sidebarVisible?: boolean, primaryCount?: number }
 * }} runtime
 */
export function gpuiFirstRunObservation(fr, stored = {}, runtime = {}) {
  const open = fr.open === true
  const tone = gpuiToneFacts(fr.tone)
  const backdrop = fr.backdrop ?? {}
  const rows = (fr.rows ?? []).map((row) => row.state)
  const record = parse(stored.recordRaw ?? fr.record)
  const ui = runtime.ui ?? {}
  const sidebar = open
    ? false
    : typeof ui.sidebarVisible === 'boolean'
      ? ui.sidebarVisible
      : null
  const primaryCount = !open
    ? 0
    : typeof ui.primaryCount === 'number'
      ? ui.primaryCount
      : null
  return {
    setup: open ? 'open' : null,
    mode: open ? fr.mode : null,
    cardStep: open ? fr.step : null,
    position: open ? `${fr.position}/${fr.count}` : undefined,
    rows,
    loading: open && fr.step === 'permissions' && fr.rowsReady !== true,
    sidebar,
    primaryCount,
    primary: fr.primary ?? null,
    whatsNew: false,
    whatsNewOverSetup: false,
    workspaceBeforeSetup: false,
    setupEver: fr.openedEver === true,
    backdrop: open ? (backdrop.mode ?? null) : null,
    reason: backdrop.reason ?? null,
    look: open ? 'polished' : null,
    mountToMovingMs: backdrop.mountToMovingMs ?? null,
    canvasCount: backdrop.presentedFrames === null || backdrop.presentedFrames === undefined ? 0 : 1,
    retainedContextsLost: !open && (backdrop.presentedFrames ?? null) === null,
    theme: tone.theme,
    tone: open ? tone.tone : null,
    moreContrast: tone.moreContrast,
    pictureFilter: tone.pictureFilter,
    posterFilter: tone.posterFilter,
    layout: fr.look?.layoutPreset ?? undefined,
    background: fr.look?.liveBackground ?? undefined,
    goal: fr.goal ?? null,
    record,
    recordRaw: stored.recordRaw ?? fr.record ?? null,
    configRaw: stored.configRaw ?? null,
    config: parse(stored.configRaw),
    registryRaw: stored.registryRaw ?? null,
    registry: parse(stored.registryRaw),
    toasts: gpuiNotificationTexts(runtime.notifications, runtime.seenToasts)
  }
}

export const previewQuiet = (snapshot) =>
  Boolean(snapshot?.camera && snapshot?.screen) &&
  Object.values(snapshot).every(
    (status) => !['starting', 'live'].includes(status.state) && status.framesCaptured === 0
  )

export const samePreviewSources = (before, after) =>
  Boolean(before?.camera && before?.screen && after?.camera && after?.screen) &&
  ['camera', 'screen'].every(
    (kind) =>
      !['starting', 'live'].includes(after[kind].state) ||
      (before[kind].id !== null &&
        before[kind].id === after[kind].id &&
        before[kind].state === after[kind].state)
  )

/** Fails loudly if a previous strict/lenient guard was never finished. */
export function assertNoActiveGuard(guard, context) {
  if (!guard) return
  throw new Error(
    `unfinished no-device-starts guard (${guard.label || 'unnamed'}, allowExistingSources=${guard.allowExistingSources}) before ${context}`
  )
}

export function createFirstRunGuard({
  startMs,
  previewAtOpen,
  allowExistingSources = false,
  label = ''
}) {
  if (!Number.isFinite(startMs)) {
    throw new Error(`createFirstRunGuard(${label || 'unnamed'}) requires a finite startMs`)
  }
  return {
    label,
    startMs,
    previewAtOpen,
    allowExistingSources,
    previewIdleAtOpen: previewQuiet(previewAtOpen)
  }
}

export function buildNoDeviceStartsObservation({
  guard,
  previewBeforeLeave,
  endMs,
  appLines,
  closedObserved = true,
  boundary = 'leave'
}) {
  if (!guard) throw new Error('finishGuard called with no active guard')
  const lines = (appLines ?? [])
    .filter(({ at }) => at >= guard.startMs && at <= endMs)
    .map(({ line }) => line)
  return {
    ...guard,
    boundary,
    previewBeforeLeave,
    previewIdleBeforeLeave: previewQuiet(previewBeforeLeave),
    previewIdentityUnchanged: samePreviewSources(guard.previewAtOpen, previewBeforeLeave),
    endMs,
    closedObserved,
    backendReady: true,
    patterns: FIRST_RUN_SOURCE_START_PATTERNS,
    matches: firstRunSourceStartLines(lines)
  }
}

/**
 * Passive returning-launch quiet check for GPUI: setup stays closed, the
 * workspace sidebar is present, notifications-state is hooked, zero toasts
 * appeared during the watch, and no unknown-error entry landed behind the bell.
 */
export function evaluateGpuiLaunchQuietPassive({
  notifications,
  seenToasts = [],
  watchMs,
  minWatchMs = GPUI_LAUNCH_QUIET_PASSIVE_WATCH_MS,
  setup,
  sidebar
}) {
  const failures = []
  const check = (condition, message) => {
    if (!condition) failures.push(message)
  }
  check(setup === null && sidebar === true, 'expected returning workspace without setup')
  check(notifications?.hook === true, 'notifications-state hook is missing')
  check(
    Number.isFinite(watchMs) && watchMs >= minWatchMs,
    `passive launch-quiet watch was shorter than ${minWatchMs} ms`
  )
  const activeToasts = Array.isArray(notifications?.toasts) ? notifications.toasts : null
  check(
    Array.isArray(activeToasts) && activeToasts.length === 0,
    `toasts appeared on returning launch without input: ${JSON.stringify(activeToasts)}`
  )
  const allTexts = gpuiNotificationTexts(notifications, seenToasts)
  check(
    Array.isArray(allTexts) && allTexts.every((text) => !text.includes('Videorc hit a problem')),
    'an unknown-error notification appeared on returning launch ("Videorc hit a problem")'
  )
  return { pass: failures.length === 0, failures }
}
