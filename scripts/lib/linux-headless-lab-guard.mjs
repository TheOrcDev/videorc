// Linux lab fail-closed checks (plan 260, Linux switch). The input harness's
// fixtures run inside scripts/linux-headless-lab.sh, whose private Sway lives
// under LAB_DIR. A step that could reach a host desktop (a whole-display grim,
// a real polkit prompt) runs only when the environment is the lab's: never on
// the owner's Hyprland, whose XDG_RUNTIME_DIR is /run/user/<uid> and which has
// no LAB_DIR. Each check answers why it refuses, or null.

import { accessSync, constants, realpathSync } from 'node:fs'
import { homedir } from 'node:os'
import { basename, delimiter, dirname, isAbsolute, join, relative, resolve } from 'node:path'

/** Whether `child` is `parent` or inside it (both absolute). */
function inside(child, parent) {
  const path = relative(resolve(parent), resolve(child))
  return path === '' || (!path.startsWith('..') && !isAbsolute(path))
}

/** `path` with symlinks resolved; a path that doesn't exist yet resolves through its nearest parent. */
function realOrSelf(path) {
  const absolute = resolve(path)
  try {
    return realpathSync(absolute)
  } catch {
    const parent = dirname(absolute)
    return parent === absolute ? absolute : join(realOrSelf(parent), basename(absolute))
  }
}

/**
 * Why `env` is not the lab's, or null: LAB_DIR is set, XDG_RUNTIME_DIR is
 * inside it, and a SWAYSOCK, if any, is inside it too.
 */
export function labOnlyProblem(env = process.env) {
  const lab = env.LAB_DIR
  if (!lab || !isAbsolute(lab)) {
    return 'LAB_DIR is not set: this is not the headless lab (scripts/linux-headless-lab.sh)'
  }
  const runtime = env.XDG_RUNTIME_DIR
  if (!runtime || !inside(realOrSelf(runtime), realOrSelf(lab))) {
    return `XDG_RUNTIME_DIR (${runtime || 'unset'}) is not inside the lab (${lab})`
  }
  if (env.SWAYSOCK && !inside(realOrSelf(env.SWAYSOCK), realOrSelf(lab))) {
    return `SWAYSOCK (${env.SWAYSOCK}) is not inside the lab (${lab})`
  }
  return null
}

/** The first executable `name` on `env.PATH`, or null. */
export function onPath(name, env = process.env) {
  for (const dir of String(env.PATH ?? '').split(delimiter)) {
    if (!dir) continue
    const candidate = join(dir, name)
    try {
      accessSync(candidate, constants.X_OK)
      return candidate
    } catch {
      // Not here.
    }
  }
  return null
}

/**
 * Why the `pkexec` the app would run is not the lab's stand-in, or null. The
 * env must be the lab's, and `pkexec` on PATH must resolve inside LAB_DIR,
 * ~/videorc-lab/lab-tools, or be VIDEORC_LAB_PKEXEC_STANDIN: the real one
 * asks polkit for root to load a kernel module.
 */
export function labPkexecProblem(env = process.env, { home = homedir() } = {}) {
  const lab = labOnlyProblem(env)
  if (lab) return lab
  const found = onPath('pkexec', env)
  if (!found) return 'no pkexec on PATH: put the lab stand-in first on PATH'
  const real = realOrSelf(found)
  const allowed = [env.LAB_DIR, join(home, 'videorc-lab', 'lab-tools')]
  if (allowed.some((root) => inside(real, realOrSelf(root)))) return null
  if (env.VIDEORC_LAB_PKEXEC_STANDIN && real === realOrSelf(env.VIDEORC_LAB_PKEXEC_STANDIN)) {
    return null
  }
  return `pkexec on PATH (${real}) is not the lab stand-in: it would ask polkit for root`
}

/** Audio env variables that can point a client at a sound server other than $XDG_RUNTIME_DIR's. */
const AUDIO_SERVER_VARS = Object.freeze(['PIPEWIRE_RUNTIME_DIR', 'PIPEWIRE_REMOTE', 'PULSE_SERVER'])

/**
 * Why sound the app plays could reach the host, or null. The env must be the
 * lab's (so PipeWire's and Pulse's sockets are the lab's, under its
 * XDG_RUNTIME_DIR), and no audio variable may name a server outside LAB_DIR.
 */
export function labAudioProblem(env = process.env) {
  const lab = labOnlyProblem(env)
  if (lab) return lab
  for (const name of AUDIO_SERVER_VARS) {
    const value = env[name]
    if (!value) continue
    const path = value.replace(/^unix:/, '')
    if (!isAbsolute(path) || !inside(realOrSelf(path), realOrSelf(env.LAB_DIR))) {
      return `${name} (${value}) names a sound server outside the lab (${env.LAB_DIR})`
    }
  }
  return null
}
