/**
 * Smokes, probes and soaks never open a real camera or microphone unless the
 * run opts in (incident 2026-12-09). This is the scripts' copy of the rule the
 * apps keep in `crates/videorc-app-core/src/smoke/fixture_devices.rs` and
 * `apps/desktop/src/shared/smoke-fixture-devices.ts` (the test checks the ids
 * match): a script that picks a camera or microphone from `devices.list`
 * itself picks it here.
 *
 * A fixture is known by its id, never its name: the dev fixture camera
 * (`VIDEORC_FIXTURE_CAMERA`, which the launcher lists for every debug launch),
 * the numbered cameras beside it (`VIDEORC_FIXTURE_CAMERAS=1..4`, plan 279),
 * the room parity devices, and the backend's synthetic microphone and its
 * alternate.
 */

/** The run's opt-in to real cameras and microphones. */
export const ALLOW_REAL_DEVICES_ENV = 'VIDEORC_SMOKE_ALLOW_REAL_DEVICES'

/**
 * Set by the smoke launcher (`smokeAppEnv`) on every launch: both apps take
 * no first camera or microphone in a run that carries it (debug builds).
 */
export const SMOKE_RUN_ENV = 'VIDEORC_SMOKE_RUN'

/** `camera:avfoundation-native:` + hex(`videorc-fixture-camera`). */
export const FIXTURE_CAMERA_ID =
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d657261'

export const FIXTURE_DEVICE_IDS = Object.freeze([
  FIXTURE_CAMERA_ID,
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d6572612d31',
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d6572612d32',
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d6572612d33',
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d6572612d34',
  'parity-camera',
  'parity-microphone',
  'microphone:coreaudio:4294967295',
  'microphone:coreaudio:4294967294'
])

/** Only exactly `1` opts in. */
export function realDevicesAllowed(env = process.env) {
  return env?.[ALLOW_REAL_DEVICES_ENV] === '1'
}

export function isFixtureDeviceId(id) {
  return typeof id === 'string' && FIXTURE_DEVICE_IDS.includes(id)
}

/**
 * The camera or microphone a script takes from a device list. With `id`: that
 * available device, when it is a fixture or the run allows real devices.
 * Without: the first available fixture, else (only with `allowReal`) the
 * first available one. Null when there is none.
 */
export function pickSmokeDevice(devices, kind, { id, allowReal = realDevicesAllowed() } = {}) {
  const available = (devices ?? []).filter(
    (device) => device?.kind === kind && device?.status === 'available'
  )
  if (id) {
    if (!allowReal && !isFixtureDeviceId(id)) return null
    return available.find((device) => device.id === id) ?? null
  }
  return (
    available.find((device) => isFixtureDeviceId(device.id)) ??
    (allowReal ? (available[0] ?? null) : null)
  )
}

/** Why no device was picked, naming the opt-in. */
export function noSmokeDeviceReason(kind, { allowReal = realDevicesAllowed() } = {}) {
  if (allowReal) return `no available ${kind}`
  return kind === 'camera'
    ? `no fixture camera (a debug build lists it with VIDEORC_FIXTURE_CAMERA); real cameras need ${ALLOW_REAL_DEVICES_ENV}=1`
    : `no fixture microphone; real microphones need ${ALLOW_REAL_DEVICES_ENV}=1`
}

/**
 * For a script that exists to drive real hardware (a physical device smoke,
 * a soak, a probe): refuses to start without the run's opt-in.
 */
export function requireRealDevicesOptIn(what, env = process.env) {
  if (realDevicesAllowed(env)) return
  throw new Error(
    `${what} opens a real camera or microphone; set ${ALLOW_REAL_DEVICES_ENV}=1 for this run to allow it (smokes use fixture devices only, incident 2026-12-09).`
  )
}

/**
 * The launch env that carries this run's opt-in to the app it starts: the
 * launcher passes the opt-in only when a run names it (a value exported in
 * the shell does not count), so a script that opted in hands it on here.
 */
export function realDevicesLaunchEnv(env = process.env) {
  return realDevicesAllowed(env) ? { [ALLOW_REAL_DEVICES_ENV]: '1' } : {}
}
