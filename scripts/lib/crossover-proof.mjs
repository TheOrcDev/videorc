// The crossover proof's pure parts (plan 260 S5.0, E3): what is seeded, how a
// backend's answers are reduced to what must survive an update, how before and
// after are compared, and when a run counts as the proof (and when it is only a
// dry run). The runner is `scripts/crossover-proof.mjs`.

import { join } from 'node:path'

import { bridgeHandoffProblems } from './gpui-bridge-version.mjs'

/**
 * The web API base a debug backend falls back to (`videorc_api.rs`,
 * `DEV_API_BASE_URL`). Only a build that honours `VIDEORC_API_BASE_URL` compiles
 * that branch in: a release build is pinned to videorc.com, the optimiser drops
 * the dev default, and the literal is not in its binary.
 */
export const DEV_API_BASE_MARKER = 'http://localhost:3000'

/** Whether a backend binary's bytes honour `VIDEORC_API_BASE_URL` (see above). */
export function honoursApiOverride(bytes) {
  return Buffer.from(bytes).includes(DEV_API_BASE_MARKER)
}

/**
 * Before any backend starts: every backend a `--sign-in fake` run spawns must
 * talk to the fake cloud on 127.0.0.1. A release backend reaches videorc.com at
 * start (service flags) and with the fake sign-in's code exchange, so the run is
 * refused before either happens. `backends` are `{ label, path }`; `readFile`
 * is injectable for tests.
 * @returns {string[]} one problem per backend that would reach a real host
 */
export function fakeCloudBackendProblems(backends, readFile) {
  return backends
    .filter(({ path }) => !honoursApiOverride(readFile(path)))
    .map(
      ({ label, path }) =>
        `${label} (${path}) is a release build, pinned to videorc.com: it ignores VIDEORC_API_BASE_URL`
    )
}

/**
 * Every backend a `--sign-in fake` run starts. BEFORE runs `electronBackend`,
 * AFTER the GPUI app's. A real (not synthetic) Electron build is also launched in
 * UPDATE, and its packaged main spawns its OWN bundled backend
 * (`Contents/Resources/videorc-backend`), whatever `--electron-backend` says, so
 * that one is checked too and marked `bundled`.
 */
export function fakeCloudBackends({ synthetic, electronBackend, gpuiBackend, install, exists }) {
  const bundledPath = synthetic ? null : join(install, 'Contents', 'Resources', 'videorc-backend')
  const backends = [
    {
      label: 'the Electron build’s backend (before the update)',
      path: electronBackend,
      bundled: electronBackend === bundledPath
    },
    { label: 'the GPUI app’s backend (after the update)', path: gpuiBackend, bundled: false }
  ]
  if (bundledPath && bundledPath !== electronBackend && exists(bundledPath)) {
    backends.push({
      label:
        'the Electron build’s own bundled backend, which its app starts during the update whatever --electron-backend says',
      path: bundledPath,
      bundled: true
    })
  }
  return backends
}

/**
 * The refusal for a `--sign-in fake` run with a backend that would reach a real
 * host, or null. A bundled release backend cannot be swapped out with
 * `--electron-backend`, so the advice then names the synthetic stand-in instead.
 */
export function fakeCloudRefusal(backends, readFile) {
  const release = backends.filter(({ path }) => !honoursApiOverride(readFile(path)))
  if (release.length === 0) return null
  const problems = fakeCloudBackendProblems(release, readFile)
  const advice = release.some(({ bundled }) => bundled)
    ? 'A real Electron build runs its own bundled backend during the update, and --electron-backend cannot replace it: ' +
      'use --synthetic-electron with debug backends (--electron-backend, --gpui-build), or --sign-in existing in a clean macOS user account (see --owner-steps).'
    : 'Pass debug backends (--electron-backend, --gpui-build), or use --sign-in existing in a clean macOS user account (see --owner-steps).'
  return `--sign-in fake needs backends that talk to the fake cloud on 127.0.0.1, and ${problems.join('; ')}. ${advice}`
}

/** What the rehearsal feed serves a synthetic stand-in when the real versions cannot hand over. */
export const SYNTHETIC_FEED_VERSION = '9.9.9'

/**
 * The version the GPUI feed serves: the GPUI app's own, when the Electron build
 * would be offered it (review I7: plain x.y.z, strictly above). A synthetic
 * Electron stand-in is only a harness, so it gets the rehearsal feed's version
 * instead of a refusal; a real pair that cannot hand over stops the run.
 */
export function feedVersionFor({ electronVersion, gpuiVersion, synthetic }) {
  const problems = bridgeHandoffProblems({ bridgeVersion: electronVersion, gpuiVersion })
  if (problems.length === 0) return gpuiVersion
  if (synthetic) return SYNTHETIC_FEED_VERSION
  throw new Error(`The Electron build would never hand over: ${problems.join('; ')}`)
}

/**
 * The environment the installed Electron build runs with for the update step:
 * the backend's (profile already decided), with an inherited auto-update switch,
 * feed override and bridge variable removed first, as the rehearsal does. Then
 * the loopback feed, the bridge variable only for a build without the marker, and
 * the synthetic stand-in's own settings. `constants` come from updater-bridge.ts
 * (`bridgeConstants`), so no script spells the bridge's names.
 */
export function bridgeAppEnv({ env, constants, feedUrl, marked, synthetic, updateOut, home }) {
  const out = { ...env }
  for (const key of [constants.bridgeEnv, constants.feedEnv, 'VIDEORC_DISABLE_AUTO_UPDATE']) {
    delete out[key]
  }
  out[constants.feedEnv] = feedUrl
  if (!marked) out[constants.bridgeEnv] = '1'
  if (synthetic) Object.assign(out, { REHEARSAL_OUT: updateOut, REHEARSAL_HOLD: '1', HOME: home })
  return out
}

/**
 * The settings a run seeds: the shapes the UI store has to carry across (text
 * with non-ASCII, a number, a nested scene library, a large value, a boolean),
 * and a key that is put and then deleted, which must stay deleted. Put and delete
 * are separate batches: one batch cannot do both to a key.
 */
/** The GPUI app's recordings folder key (`keys::RECORDINGS_FOLDER`, plan 262 B1). */
export const RECORDINGS_FOLDER_KEY = 'videorc.recordingsFolder'

export const PROBE_SETTINGS = Object.freeze({
  put: Object.freeze({
    'crossover.theme': 'midnight',
    'crossover.volume': 0.35,
    'crossover.flag': true,
    'crossover.scenes': {
      active: 'a',
      list: [{ id: 'a', name: 'Café ☕', layers: [1, 2, 3], nested: { deep: ['x', { y: null }] } }]
    },
    'crossover.large': 'x'.repeat(100_000),
    'crossover.removed': 'this is deleted before the update',
    // Plan 262 B1: a custom recordings folder as Electron hands it to the GPUI
    // app (main's `recordings-folder-handoff.ts`): a plain path under
    // `videorc.recordingsFolder`, JSON text in a string. The bridge launch in
    // UPDATE has no folder of its own, so it must leave this one alone, and
    // the GPUI app must read it back unchanged.
    [RECORDINGS_FOLDER_KEY]: JSON.stringify({
      path: '/Users/Shared/Videorc Crossover/Takes',
      displayName: 'Takes'
    })
  }),
  delete: Object.freeze(['crossover.removed'])
})

/** The fake cloud's account: what a sign-in is expected to show before and after. */
export const PROBE_ACCOUNT = Object.freeze({
  name: 'Crossover Test',
  email: 'crossover-test@example.invalid',
  token: 'crossover-test-session-token'
})

/**
 * The recording BEFORE puts in the Electron build's Library (imported with its
 * backend, as Library → Import does): the GPUI app's Library must list it after
 * the update, with its file. The title is the file's name, as an import names it.
 */
export const PROBE_RECORDING = Object.freeze({ title: 'crossover-electron-recording' })

/**
 * The Library that must survive (`sessions.list`): every row's id, title, kind,
 * state and file, and whether that file is still on disk. Sorted by id, so the
 * list's own order (newest first) never decides a comparison.
 */
export function libraryView(page, fileExists = () => true) {
  const rows = (page?.items ?? []).map((item) => {
    const file = item.mp4Path ?? item.outputPath ?? null
    return {
      id: String(item.id),
      title: item.title ?? null,
      mode: item.mode ?? null,
      status: item.status ?? null,
      file,
      fileExists: file ? fileExists(file) === true : false
    }
  })
  rows.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
  return { rows, more: Boolean(page?.nextCursor) }
}

const sortedObject = (entries) =>
  Object.fromEntries(Object.entries(entries ?? {}).sort(([a], [b]) => (a < b ? -1 : 1)))

/** The settings that must survive: every entry, never the store's revision. */
export function settingsView(snapshot) {
  return { entries: sortedObject(snapshot?.entries) }
}

/** The sign-in that must survive: who, never anything fetched since. */
export function accountView(account) {
  return {
    status: account?.status ?? null,
    email: account?.email ?? null,
    // The snapshot's own names for the account (`displayName`, `username`).
    displayName: account?.displayName ?? null,
    username: account?.username ?? null
  }
}

/**
 * The grants a backend can see: per device kind, the statuses it lists and its
 * warnings. A camera, microphone or screen the app is not allowed to use shows up
 * here as a different status or a warning, not as a different device count (a
 * hot-plugged camera must not fail the proof), so counts are left out.
 */
export function grantsView(deviceList) {
  const kinds = {}
  for (const device of deviceList?.devices ?? []) {
    const kind = String(device.kind)
    kinds[kind] ??= new Set()
    kinds[kind].add(String(device.status))
  }
  return {
    kinds: sortedObject(
      Object.fromEntries(Object.entries(kinds).map(([kind, set]) => [kind, [...set].sort()]))
    ),
    warnings: [...(deviceList?.warnings ?? [])].map(String).sort()
  }
}

/**
 * JSON with every object's keys sorted, recursively. Object key order carries no
 * meaning, and the backend's own order depends on how it was built: serde_json's
 * `preserve_order` reaches videorc-backend only through a whole-workspace build
 * (gpui-pre turns it on), so a `-p videorc-backend` build reads objects back
 * with sorted keys. Array order still counts.
 */
export function canonicalJson(value) {
  const sort = (item) =>
    Array.isArray(item)
      ? item.map(sort)
      : item && typeof item === 'object'
        ? Object.fromEntries(
            Object.keys(item)
              .sort()
              .map((key) => [key, sort(item[key])])
          )
        : item
  return JSON.stringify(sort(value))
}

export const same = (left, right) => canonicalJson(left) === canonicalJson(right)

/**
 * Before against after, item by item. `ok` only when every item is the same.
 * Every key of the seeded settings is an item (and a deleted one must stay
 * absent); keys the update added or lost are items too.
 */
export function compareStates(before, after) {
  const items = []
  const add = (area, name, was, now) =>
    items.push({ area, name, before: was, after: now, same: same(was, now) })

  const keys = new Set([
    ...Object.keys(before.settings.entries),
    ...Object.keys(after.settings.entries),
    ...PROBE_SETTINGS.delete
  ])
  for (const key of [...keys].sort()) {
    add('settings', key, before.settings.entries[key] ?? null, after.settings.entries[key] ?? null)
  }
  for (const key of ['status', 'email', 'displayName', 'username']) {
    add('sign-in', key, before.account[key], after.account[key])
  }
  const kinds = new Set([...Object.keys(before.grants.kinds), ...Object.keys(after.grants.kinds)])
  for (const kind of [...kinds].sort()) {
    add('grants', kind, before.grants.kinds[kind] ?? null, after.grants.kinds[kind] ?? null)
  }
  add('grants', 'warnings', before.grants.warnings, after.grants.warnings)
  // Every Library row is an item: one the update lost (or hid) reads as null
  // after, one it added as null before.
  const rowsOf = (state) => new Map((state.library?.rows ?? []).map((row) => [row.id, row]))
  const beforeRows = rowsOf(before)
  const afterRows = rowsOf(after)
  for (const id of [...new Set([...beforeRows.keys(), ...afterRows.keys()])].sort()) {
    add('library', id, beforeRows.get(id) ?? null, afterRows.get(id) ?? null)
  }
  add('library', 'more pages', before.library?.more ?? null, after.library?.more ?? null)
  return { items, ok: items.every((item) => item.same) }
}

/** What the seeding must have left, or why it did not: checked before the update. */
export function seedFailures(state) {
  const failures = []
  for (const [key, value] of Object.entries(PROBE_SETTINGS.put)) {
    if (PROBE_SETTINGS.delete.includes(key)) continue
    if (!same(state.settings.entries[key], value)) {
      failures.push(`the setting ${key} did not read back as it was set`)
    }
  }
  for (const key of PROBE_SETTINGS.delete) {
    if (key in state.settings.entries) failures.push(`the deleted setting ${key} is still there`)
  }
  if (state.account.status !== 'signed-in') {
    failures.push(`the account is ${state.account.status ?? 'unknown'}, not signed-in`)
  }
  const probe = (state.library?.rows ?? []).find((row) => row.title === PROBE_RECORDING.title)
  if (!probe) {
    failures.push(`the Library does not list the recording ${PROBE_RECORDING.title}`)
  } else if (probe.status !== 'completed' || !probe.fileExists) {
    failures.push(
      `the recording ${PROBE_RECORDING.title} is ${probe.status}${probe.fileExists ? '' : ' with no file on disk'}`
    )
  }
  return failures
}

/**
 * What `codesign -dvv` printed, as the proof needs it. `developer-id` only with a
 * Developer ID authority and a team; `adhoc` for an ad-hoc signature; `unsigned`
 * when there is none (or codesign could not read one).
 */
export function parseCodesign(text) {
  const teamId = /^TeamIdentifier=(.+)$/m.exec(text)?.[1]?.trim() ?? null
  const team = teamId && teamId !== 'not set' ? teamId : null
  if (/not signed at all/i.test(text) || !/^Signature|^Identifier=/m.test(text)) {
    return { signature: 'unsigned', teamId: null, authority: null }
  }
  if (/^Signature=adhoc/m.test(text)) return { signature: 'adhoc', teamId: null, authority: null }
  const authority = /^Authority=(Developer ID Application:.+)$/m.exec(text)?.[1]?.trim() ?? null
  return { signature: authority && team ? 'developer-id' : 'other', teamId: team, authority }
}

/**
 * Whether a run is the proof the plan asks for (S5.0: an installed, signed Electron
 * build updates into a signed GPUI app with every setting, grant and sign-in kept,
 * in a clean macOS user account). Anything less is a dry run, and the reasons say
 * what is missing. The comparison itself is judged apart (`compareStates`).
 */
export function qualification({ electron, gpui, swap, signIn, profileMode }) {
  const reasons = []
  if (electron.synthetic) reasons.push('the Electron build is a synthetic stand-in, not a release')
  if (electron.signature !== 'developer-id') {
    reasons.push(`the Electron build is ${electron.signature}, not Developer ID signed`)
  }
  if (gpui.signature !== 'developer-id') {
    reasons.push(`the GPUI app is ${gpui.signature}, not Developer ID signed`)
  }
  if (electron.bundleId !== gpui.bundleId) {
    reasons.push(
      `the bundle ids differ (${electron.bundleId} and ${gpui.bundleId}): Squirrel swaps in only the id it runs as`
    )
  }
  if (electron.teamId !== gpui.teamId || !electron.teamId) {
    reasons.push(`the team ids differ or are missing (${electron.teamId} and ${gpui.teamId})`)
  }
  if (swap !== 'real') {
    reasons.push(
      swap === 'simulated'
        ? 'the swap was simulated (the installer refused the update), not made by the installer'
        : `the installer did not swap the app (${swap})`
    )
  }
  if (signIn !== 'existing') {
    reasons.push('sign-in used the fake cloud; the proof signs in a real test account by hand')
  }
  if (profileMode !== 'account') {
    reasons.push('it ran in an isolated profile of this account, not a clean macOS user account')
  }
  return { qualifies: reasons.length === 0, reasons }
}

/** Exactly what the owner's signed run needs, in order. Printed by `--owner-steps`. */
export function ownerSteps() {
  return [
    'Two builds with the SAME bundle id and the SAME team, both Developer ID signed and notarized:',
    '  a. Electron: a build that contains the bridge code (main after the B5 fix, #2612). The bridge release adds its',
    '     marker file (S5.5); a build without it is run as the bridge by this harness through the rehearsal variable',
    '     and a loopback feed, which that code accepts. Cut it with the videorc-release skill (the owner runs releases).',
    '  b. GPUI: pnpm package:gpui:macos, then scripts/sign-gpui-macos.mjs with the release identity, notarized, with',
    '     the Electron app’s bundle id (dev.theorcdev.videorc) and a version above the Electron build’s.',
    'A clean macOS user account (System Settings > Users & Groups > Add User > Standard). Never your own profile.',
    '  Log in to it, with these two builds and this repository (or the scripts folder and Node) readable there.',
    'In that account, install and open the Electron build once by hand, from a folder that is not /Applications:',
    '  grant Screen Recording, Camera and Microphone when it asks, and sign in with a real TEST account (not yours).',
    '  Quit it. The harness reads this state as the “before”; it cannot grant or sign in on a signed build (a',
    '  release backend is pinned to videorc.com, so the fake cloud does not apply).',
    'Run, in that account:',
    '  node scripts/crossover-proof.mjs --electron <Electron Videorc.app> --gpui-app <GPUI Videorc.app> \\',
    '    --profile-mode account --sign-in existing --ack-clean-account --no-simulate-swap',
    'Expect macOS to ask once whether Terminal may control or install; allow it. The run installs the Electron build',
    '  in its own folder, lets it update into the GPUI app through a feed on 127.0.0.1 (nothing is published),',
    '  then reads settings, sign-in, grants and the Library (a recording it imports first) again with the GPUI',
    '  app’s backend and compares them.',
    'Afterwards, open the swapped app in that account and look: still signed in, Privacy & Security still lists the',
    '  same Screen Recording, Camera and Microphone entries (scripts cannot read the TCC database). Keep report.md.',
    'Then delete the account. The run is the proof only when report.md says QUALIFYING RUN.'
  ]
}
