import { describe, expect, it } from 'vitest'

import {
  FIXTURE_CAMERA_ID,
  FIXTURE_DEVICE_IDS,
  KNOWN_MISSING_DEVICE_IDS,
  configuredSourcesRefusal,
  fixtureDeviceNames,
  isFixtureDeviceId,
  noSmokeDeviceError,
  pickSmokeDevice,
  realDevicesAllowed,
  refuseExplicitDeviceId
} from './smoke-fixture-devices'

const BUILT_IN = 'camera:avfoundation-native:4d6163426f6f6b'
const REAL_MIC = 'microphone:coreaudio:73'

const device = (id: string, kind: string, status = 'available') => ({ id, kind, status })

// The incident's list: the built-in camera first, the fixture after it.
const incident = [
  device(BUILT_IN, 'camera'),
  device(FIXTURE_CAMERA_ID, 'camera'),
  device(REAL_MIC, 'microphone'),
  device('microphone:coreaudio:4294967295', 'microphone')
]

describe('smoke fixture devices', () => {
  it('names the fixture camera by the hex of its unique id', () => {
    const hex = Buffer.from('videorc-fixture-camera').toString('hex')
    expect(FIXTURE_CAMERA_ID).toBe(`camera:avfoundation-native:${hex}`)
  })

  it('picks only a fixture without an id', () => {
    expect(pickSmokeDevice(incident, 'camera', undefined, false)?.id).toBe(FIXTURE_CAMERA_ID)
    expect(pickSmokeDevice(incident, 'microphone', undefined, false)?.id).toBe(
      'microphone:coreaudio:4294967295'
    )
  })

  it('picks nothing without a fixture, and the error names the opt-in', () => {
    const real = [device(BUILT_IN, 'camera'), device(REAL_MIC, 'microphone')]
    expect(pickSmokeDevice(real, 'camera', undefined, false)).toBeNull()
    expect(pickSmokeDevice(real, 'microphone', undefined, false)).toBeNull()
    expect(noSmokeDeviceError('camera', false)).toMatch(/^No fixture camera/)
    expect(noSmokeDeviceError('camera', false)).toContain('VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1')
    expect(noSmokeDeviceError('microphone', false)).toMatch(/^No fixture microphone/)
  })

  it('skips an unavailable fixture', () => {
    const list = [device(BUILT_IN, 'camera'), device(FIXTURE_CAMERA_ID, 'camera', 'unavailable')]
    expect(pickSmokeDevice(list, 'camera', undefined, false)).toBeNull()
  })

  it('refuses an explicit real id without the opt-in', () => {
    expect(pickSmokeDevice(incident, 'camera', BUILT_IN, false)).toBeNull()
    expect(refuseExplicitDeviceId('camera', BUILT_IN, false)).toContain(BUILT_IN)
    expect(refuseExplicitDeviceId('microphone', REAL_MIC, false)).toContain(
      'VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1'
    )
    for (const id of FIXTURE_DEVICE_IDS) {
      expect(isFixtureDeviceId(id)).toBe(true)
      expect(refuseExplicitDeviceId('camera', id, false)).toBeNull()
    }
    expect(pickSmokeDevice(incident, 'camera', FIXTURE_CAMERA_ID, false)?.id).toBe(
      FIXTURE_CAMERA_ID
    )
  })

  it('allows real devices with the opt-in, still preferring a fixture', () => {
    expect(pickSmokeDevice(incident, 'camera', undefined, true)?.id).toBe(FIXTURE_CAMERA_ID)
    expect(pickSmokeDevice(incident, 'camera', BUILT_IN, true)?.id).toBe(BUILT_IN)
    expect(pickSmokeDevice([device(BUILT_IN, 'camera')], 'camera', undefined, true)?.id).toBe(
      BUILT_IN
    )
  })

  it('opts in only on exactly 1', () => {
    expect(realDevicesAllowed('1')).toBe(true)
    for (const value of [undefined, '', '0', 'true', ' 1']) {
      expect(realDevicesAllowed(value)).toBe(false)
    }
  })

  it('refuses a smoke hook a real id, listed or not, and a name that is no fixture', () => {
    const fixtures = fixtureDeviceNames([
      { id: FIXTURE_CAMERA_ID, name: 'Fixture camera (dev)' },
      { id: BUILT_IN, name: 'MacBook Pro Camera' }
    ])
    expect(fixtures).toEqual(['Fixture camera (dev)'])
    for (const sources of [
      { cameraId: BUILT_IN },
      { cameraId: 'camera:avfoundation:0' },
      { wantedCameraId: BUILT_IN },
      { microphoneId: 'microphone:avfoundation:0' },
      { cameraName: 'MacBook Pro Camera' },
      { wantedCameraName: 'MacBook Pro Camera' },
      { microphoneName: 'MacBook Pro Microphone' },
      // A fixture or known missing id never carries a real name past the
      // check: the reconcile would match the name when the id is absent.
      { microphoneId: KNOWN_MISSING_DEVICE_IDS[0], microphoneName: 'MacBook Pro Microphone' },
      { cameraId: 'parity-camera', cameraName: 'MacBook Pro Camera' },
      { wantedCameraId: FIXTURE_CAMERA_ID, wantedCameraName: 'MacBook Pro Camera' }
    ]) {
      expect(configuredSourcesRefusal(sources, fixtures)).toContain(
        'VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1'
      )
    }
    for (const sources of [
      undefined,
      {},
      { cameraId: null, cameraName: null, cameraOff: true },
      { cameraId: FIXTURE_CAMERA_ID, cameraName: 'Fixture camera (dev)' },
      { cameraName: 'Fixture camera (dev)' },
      { microphoneId: 'parity-microphone', microphoneName: 'Parity microphone' },
      { cameraName: 'Parity camera' },
      { microphoneId: KNOWN_MISSING_DEVICE_IDS[0] },
      { screenId: 'screen:1' }
    ]) {
      expect(configuredSourcesRefusal(sources, fixtures)).toBeNull()
    }
  })

  it('names the lab missing microphones by the hex of their sources', () => {
    const hex = (text: string) => Buffer.from(text).toString('hex')
    expect(KNOWN_MISSING_DEVICE_IDS).toEqual([
      `microphone:linux-pulse:${hex('alsa_input.videorc-harness-missing')}`,
      `microphone:linux-pulse:${hex('lab-no-mic')}`
    ])
  })
})
