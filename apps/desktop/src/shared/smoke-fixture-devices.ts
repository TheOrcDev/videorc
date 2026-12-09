/**
 * Smokes never open a real camera or microphone unless the run opts in
 * (incident 2026-12-09: `select-camera-device` with no id took the first
 * camera, the Mac's built-in one). The Rust copy of this rule is
 * `crates/videorc-app-core/src/smoke/fixture_devices.rs`; keep the ids equal.
 *
 * A fixture is known by its id, never its name: the dev fixture camera
 * (`VIDEORC_FIXTURE_CAMERA`, camera_fixture.rs `fixture_camera_device_id`),
 * the room parity devices `roomFixtureDevices` seeds, and the backend's
 * synthetic microphone and its alternate (audio.rs
 * `CAPTION_CONTRACT_TEST_DEVICE_ID`).
 */

/** The run's opt-in to real cameras and microphones. */
export const ALLOW_REAL_DEVICES_ENV = 'VIDEORC_SMOKE_ALLOW_REAL_DEVICES'

/** `camera:avfoundation-native:` + hex(`videorc-fixture-camera`). */
export const FIXTURE_CAMERA_ID =
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d657261'

export const FIXTURE_DEVICE_IDS: readonly string[] = [
  FIXTURE_CAMERA_ID,
  'parity-camera',
  'parity-microphone',
  'microphone:coreaudio:4294967295',
  'microphone:coreaudio:4294967294'
]

type SmokeDeviceKind = 'camera' | 'microphone'

interface SmokeDevice {
  id: string
  kind: string
  status: string
}

/** Only exactly `1` opts in. */
export function realDevicesAllowed(value: string | undefined): boolean {
  return value === '1'
}

export function isFixtureDeviceId(id: string): boolean {
  return FIXTURE_DEVICE_IDS.includes(id)
}

/** The refusal of an explicit real id, or null when it may be picked. */
export function refuseExplicitDeviceId(
  kind: SmokeDeviceKind,
  id: string,
  allowReal: boolean
): string | null {
  if (allowReal || isFixtureDeviceId(id)) return null
  return `Refused real ${kind} ${id}: smokes use fixture devices only; real devices need ${ALLOW_REAL_DEVICES_ENV}=1.`
}

/** The error when nothing could be picked without an id. */
export function noSmokeDeviceError(kind: SmokeDeviceKind, allowReal: boolean): string {
  if (allowReal) return `No ${kind} device available to select.`
  return kind === 'camera'
    ? `No fixture camera to select (run a debug build with VIDEORC_FIXTURE_CAMERA set); real devices need ${ALLOW_REAL_DEVICES_ENV}=1.`
    : `No fixture microphone to select; real devices need ${ALLOW_REAL_DEVICES_ENV}=1.`
}

/**
 * The device a smoke picker takes. With `id`: that available device, when it
 * is a fixture or the run allows real devices. Without: the first available
 * fixture, else (only with `allowReal`) the first available one.
 */
export function pickSmokeDevice<T extends SmokeDevice>(
  devices: readonly T[],
  kind: SmokeDeviceKind,
  id: string | undefined,
  allowReal: boolean
): T | null {
  const available = devices.filter(
    (device) => device.kind === kind && device.status === 'available'
  )
  if (id) {
    if (refuseExplicitDeviceId(kind, id, allowReal)) return null
    return available.find((device) => device.id === id) ?? null
  }
  return (
    available.find((device) => isFixtureDeviceId(device.id)) ??
    (allowReal ? (available[0] ?? null) : null)
  )
}
