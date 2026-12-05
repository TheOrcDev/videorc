// Plan 260 S5.0-X-LINUX: the pure parts of the Linux crossover rehearsal
// (`rehearse-gpui-linux-crossover.mjs`). Linux has no update feed for either
// app (plan 257 S19 unbuilt; `videorc-updater`'s `linux_notice.rs` only says
// a newer version is out), so a streamer crosses over by hand: download the
// GPUI AppImage, run it, delete the Electron one. What must carry over is
// everything the two apps share by design: Electron's `userData`
// (`~/.config/Videorc`, the GPUI app's data folder too, `paths.rs`), the
// backend's database and secrets (`~/.videorc`, the same backend binary
// chooses them), the managed `videorc.desktop` and its `videorc://`
// registration, and a Stream Deck's remote-control pairing.

import { posix } from 'node:path'

/** What a remote-control client sees, reduced to what must carry over. */
export function remoteSnapshot(payload) {
  const describe = payload?.describe ?? {}
  const state = payload?.state ?? {}
  const named = (list) =>
    (Array.isArray(list) ? list : []).map((item) => ({ id: item.id, name: item.name }))
  return {
    savedScenes: named(state.savedScenes),
    banners: named(describe.banners),
    sounds: named(describe.sounds),
    takeovers: named(describe.takeovers),
    layoutPresets: Array.isArray(describe.layoutPresets) ? [...describe.layoutPresets] : [],
    recordEnabled: state.recordEnabled ?? null,
    streamEnabled: state.streamEnabled ?? null
  }
}

/**
 * Why the GPUI app's remote surface (`after`) is not the Electron one
 * (`before`). Each list must match by id and name, in order: the ids are
 * random per profile, so a fresh GPUI profile could never match them.
 */
export function remoteSnapshotProblems(before, after) {
  const problems = []
  for (const key of ['savedScenes', 'banners', 'sounds', 'takeovers']) {
    const a = JSON.stringify(before[key])
    const b = JSON.stringify(after[key])
    if (a !== b) problems.push(`${key} differ: Electron ${a}, GPUI ${b}`)
  }
  if (before.savedScenes.length === 0) {
    problems.push('Electron published no saved scenes: nothing to compare')
  }
  for (const key of ['recordEnabled', 'streamEnabled']) {
    if (before[key] !== after[key]) {
      problems.push(`${key}: Electron ${before[key]}, GPUI ${after[key]}`)
    }
  }
  return problems
}

/** The program a desktop entry's `Exec` runs (its first argument, unquoted). */
export function desktopEntryExecProgram(text) {
  let inMainGroup = false
  for (const rawLine of String(text ?? '').split(/\r?\n/)) {
    const line = rawLine.trim()
    if (line.startsWith('[')) {
      inMainGroup = line === '[Desktop Entry]'
    } else if (inMainGroup && /^Exec\s*=/.test(line)) {
      const exec = line.slice(line.indexOf('=') + 1).trim()
      if (exec.startsWith('"')) {
        let program = ''
        for (let index = 1; index < exec.length; index += 1) {
          const char = exec[index]
          if (char === '\\' && index + 1 < exec.length) {
            program += exec[index + 1]
            index += 1
          } else if (char === '"') {
            return program
          } else {
            program += char
          }
        }
        return null
      }
      return exec.split(/\s+/)[0] || null
    }
  }
  return null
}

/** The default handler `mimeapps.list` names for `mime`, or null. */
export function mimeappsDefault(text, mime) {
  let inDefaults = false
  for (const rawLine of String(text ?? '').split(/\r?\n/)) {
    const line = rawLine.trim()
    if (line.startsWith('[')) {
      inDefaults = line === '[Default Applications]'
    } else if (inDefaults && line.startsWith(`${mime}=`)) {
      return line.slice(mime.length + 1).split(';')[0] || null
    }
  }
  return null
}

/**
 * A throwaway home for both apps: every XDG folder under it, so neither app
 * reads or writes anything of the person running the rehearsal. The display
 * variables come from `base` (the lab's), nothing else of the session does.
 */
export function crossoverEnv(home, base = {}) {
  const env = {
    HOME: home,
    XDG_CONFIG_HOME: posix.join(home, '.config'),
    XDG_DATA_HOME: posix.join(home, '.local/share'),
    XDG_CACHE_HOME: posix.join(home, '.cache'),
    XDG_STATE_HOME: posix.join(home, '.local/state'),
    // No Secret Service in a lab: Electron would ask for gnome-libsecret.
    LANG: base.LANG ?? 'C.UTF-8'
  }
  for (const key of [
    'PATH',
    'XDG_RUNTIME_DIR',
    'WAYLAND_DISPLAY',
    'DISPLAY',
    'XDG_SESSION_TYPE',
    'XDG_CURRENT_DESKTOP',
    'DBUS_SESSION_BUS_ADDRESS',
    'TMPDIR'
  ]) {
    if (base[key]) env[key] = base[key]
  }
  return env
}

/**
 * The UI settings an Electron install that finished (skipped) first-run
 * setup holds (`completeFirstRun` in `lib/first-run.ts`).
 */
export function firstRunSkippedEntries(updatedAt) {
  return {
    'videorc.firstRun': JSON.stringify({
      version: 2,
      status: 'skipped',
      step: 'permissions',
      goal: null,
      updatedAt
    }),
    'videorc.onboardingComplete': 'permissions-v1'
  }
}

/** Refuses the caller's own home: the rehearsal only ever runs in a throwaway one. */
export function throwawayHomeProblem(home, realHome) {
  if (!home || !posix.isAbsolute(home)) return '--home must be an absolute path'
  const normal = posix.normalize(home).replace(/\/+$/, '')
  const real = posix.normalize(realHome ?? '').replace(/\/+$/, '')
  if (normal === real || real.startsWith(`${normal}/`)) {
    return `--home ${home} is (or holds) your own home: give a new, empty folder`
  }
  return null
}

/**
 * The mean brightness (0 to 1, Rec. 709 luma) of a binary PPM (`P6`, maxval
 * 255), as `grim -t ppm` writes one. A light theme's window reads well above
 * a dark one's; the rehearsal compares the GPUI window with Electron's.
 */
export function ppmMeanLuma(buffer) {
  let offset = 0
  const tokens = []
  while (tokens.length < 4) {
    while (offset < buffer.length && /\s/.test(String.fromCharCode(buffer[offset]))) offset += 1
    if (buffer[offset] === 0x23) {
      while (offset < buffer.length && buffer[offset] !== 0x0a) offset += 1
      continue
    }
    let token = ''
    while (offset < buffer.length && !/\s/.test(String.fromCharCode(buffer[offset]))) {
      token += String.fromCharCode(buffer[offset])
      offset += 1
    }
    tokens.push(token)
  }
  offset += 1
  const [magic, width, height, maxval] = [
    tokens[0],
    Number(tokens[1]),
    Number(tokens[2]),
    Number(tokens[3])
  ]
  if (magic !== 'P6' || maxval !== 255 || !(width > 0) || !(height > 0)) {
    throw new Error(`not an 8-bit P6 PPM (${tokens.join(' ')})`)
  }
  const pixels = width * height
  if (buffer.length - offset < pixels * 3) throw new Error('the PPM is cut short')
  let sum = 0
  for (let index = 0; index < pixels; index += 1) {
    const at = offset + index * 3
    sum += 0.2126 * buffer[at] + 0.7152 * buffer[at + 1] + 0.0722 * buffer[at + 2]
  }
  return sum / pixels / 255
}

/** A window that reads as the light theme (mean luma over one half). */
export const LIGHT_THEME_MIN_LUMA = 0.5

/**
 * Whether a dock ties `window` (Sway's `app_id` on Wayland, `WM_CLASS` on
 * X11) to the launcher entry `videorc.desktop`: by the entry's file name or
 * its `StartupWMClass` (GNOME's and KDE's rules). A window that matches
 * neither shows a generic icon beside a pinned Videorc.
 */
export function windowMatchesEntry(window, entryText, fileName = 'videorc.desktop') {
  const windowClass = window?.appId ?? window?.x11Class ?? null
  if (!windowClass) return false
  let wmClass = null
  let inMainGroup = false
  for (const rawLine of String(entryText ?? '').split(/\r?\n/)) {
    const line = rawLine.trim()
    if (line.startsWith('[')) inMainGroup = line === '[Desktop Entry]'
    else if (inMainGroup && line.startsWith('StartupWMClass=')) wmClass = line.slice(15).trim()
  }
  return windowClass === fileName.replace(/\.desktop$/, '') || windowClass === wmClass
}
