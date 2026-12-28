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
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d6572612d31',
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d6572612d32',
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d6572612d33',
  'camera:avfoundation-native:766964656f72632d666978747572652d63616d6572612d34',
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

/**
 * Microphone ids the Linux lab's fixtures name because no device has them
 * (PulseAudio sources that do not exist): they open nothing. Kept equal to
 * `KNOWN_MISSING_DEVICE_IDS` in the Rust copy.
 */
export const KNOWN_MISSING_DEVICE_IDS: readonly string[] = [
  // hex("alsa_input.videorc-harness-missing")
  'microphone:linux-pulse:616c73615f696e7075742e766964656f72632d6861726e6573732d6d697373696e67',
  // hex("lab-no-mic")
  'microphone:linux-pulse:6c61622d6e6f2d6d6963'
]

/**
 * The names the fixture devices carry (camera_fixture.rs
 * `FIXTURE_CAMERA_NAME`, `roomFixtureDevices`); kept equal to the Rust copy.
 */
export const FIXTURE_DEVICE_NAMES: readonly string[] = [
  'Fixture camera (dev)',
  'Parity camera',
  'Parity microphone',
  'Alternate parity microphone'
]

const SOURCE_PICK_FIELDS = [
  ['cameraId', 'cameraName', 'camera'],
  ['wantedCameraId', 'wantedCameraName', 'camera'],
  ['microphoneId', 'microphoneName', 'microphone']
] as const

function configurableId(id: string): boolean {
  return isFixtureDeviceId(id) || KNOWN_MISSING_DEVICE_IDS.includes(id)
}

/**
 * A smoke hook's check of the sources it is about to apply (the run did not
 * opt in): every camera or microphone id is a fixture (or a known missing
 * one), and every name goes with such an id or is a fixture device's name.
 * Null when it may be applied, else the refusal. The id is refused listed or
 * not: the backend opens an unlisted id it can parse (`camera:avfoundation:0`).
 */
export function configuredSourcesRefusal(
  sources: Readonly<Record<string, unknown>> | null | undefined,
  fixtureNames: readonly string[]
): string | null {
  if (!sources) return null
  for (const [idKey, nameKey, kind] of SOURCE_PICK_FIELDS) {
    const id = typeof sources[idKey] === 'string' ? (sources[idKey] as string) : undefined
    if (id && !configurableId(id)) {
      return `Refused real ${kind} ${id} (${idKey}): smokes use fixture devices only; real devices need ${ALLOW_REAL_DEVICES_ENV}=1.`
    }
    const name = sources[nameKey]
    // Checked whatever id goes with it: with the id missing from the list
    // (a known missing one, unseeded parity devices) the reconcile falls back
    // to matching the name.
    if (
      typeof name === 'string' &&
      name &&
      !FIXTURE_DEVICE_NAMES.includes(name) &&
      !fixtureNames.includes(name)
    ) {
      return `Refused ${kind} name ${JSON.stringify(name)} (${nameKey}): it is no fixture device's name, so it could match a real one; real devices need ${ALLOW_REAL_DEVICES_ENV}=1.`
    }
  }
  return null
}

/** The names of the fixture devices in a device list. */
export function fixtureDeviceNames(devices: readonly { id: string; name: string }[]): string[] {
  return devices.filter((device) => isFixtureDeviceId(device.id)).map((device) => device.name)
}
