import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'

import {
  FIXTURE_CAMERA_ID,
  FIXTURE_DEVICE_IDS,
  isFixtureDeviceId,
  noSmokeDeviceReason,
  pickSmokeDevice,
  realDevicesAllowed,
  requireRealDevicesOptIn
} from './smoke-fixture-devices.mjs'

const repo = join(import.meta.dirname, '..', '..')
const BUILT_IN = 'camera:avfoundation-native:4d6163426f6f6b'
const V4L2 = 'camera:linux-v4l2:2f6465762f766964656f30'
const REAL_MIC = 'microphone:coreaudio:73'
const device = (id, kind, status = 'available') => ({ id, name: id, kind, status })

// The incident's list: the built-in camera first, the fixture after it.
const incident = [
  device(BUILT_IN, 'camera'),
  device(V4L2, 'camera'),
  device(FIXTURE_CAMERA_ID, 'camera'),
  device(REAL_MIC, 'microphone'),
  device('microphone:coreaudio:4294967295', 'microphone')
]

test('the fixture camera id is the hex of its unique id', () => {
  const hex = Buffer.from('videorc-fixture-camera').toString('hex')
  assert.equal(FIXTURE_CAMERA_ID, `camera:avfoundation-native:${hex}`)
})

test('the scripts, Electron and GPUI keep the same fixture ids', () => {
  for (const [path, open, close] of [
    [
      'crates/videorc-app-core/src/smoke/fixture_devices.rs',
      'FIXTURE_DEVICE_IDS: &[&str] = &[',
      '];'
    ],
    [
      'apps/desktop/src/shared/smoke-fixture-devices.ts',
      'FIXTURE_DEVICE_IDS: readonly string[] = [',
      ']'
    ]
  ]) {
    const source = readFileSync(join(repo, path), 'utf8')
    assert.ok(source.includes(FIXTURE_CAMERA_ID), `${path} names another fixture camera`)
    const start = source.indexOf(open)
    assert.ok(start >= 0, `${path} has no FIXTURE_DEVICE_IDS`)
    const block = source.slice(start + open.length, source.indexOf(close, start + open.length))
    const ids = block
      .split(',')
      .map((entry) => entry.trim().replace(/^["']|["']$/g, ''))
      .filter(Boolean)
      .map((entry) => (entry === 'FIXTURE_CAMERA_ID' ? FIXTURE_CAMERA_ID : entry))
    assert.deepEqual(ids, [...FIXTURE_DEVICE_IDS], path)
  }
})

test('the Linux lab fixtures still use the missing microphones both apps accept', () => {
  const rust = readFileSync(
    join(repo, 'crates/videorc-app-core/src/smoke/fixture_devices.rs'),
    'utf8'
  )
  const ts = readFileSync(join(repo, 'apps/desktop/src/shared/smoke-fixture-devices.ts'), 'utf8')
  const hex = (text) => Buffer.from(text).toString('hex')
  for (const [fixture, source] of [
    ['standby-microphone.mjs', 'alsa_input.videorc-harness-missing'],
    ['scenes-audio.mjs', 'lab-no-mic']
  ]) {
    const id = `microphone:linux-pulse:${hex(source)}`
    const text = readFileSync(join(repo, 'scripts/fixtures/linux-input', fixture), 'utf8')
    assert.ok(text.includes(source) || text.includes(hex(source)), `${fixture} names ${source}`)
    assert.ok(rust.includes(`"${id}"`), `fixture_devices.rs lacks ${id}`)
    assert.ok(ts.includes(`'${id}'`), `smoke-fixture-devices.ts lacks ${id}`)
  }
})

test('without an id only a fixture is picked, even after real devices', () => {
  assert.equal(pickSmokeDevice(incident, 'camera', { allowReal: false })?.id, FIXTURE_CAMERA_ID)
  assert.equal(
    pickSmokeDevice(incident, 'microphone', { allowReal: false })?.id,
    'microphone:coreaudio:4294967295'
  )
  const real = [device(BUILT_IN, 'camera'), device(REAL_MIC, 'microphone')]
  assert.equal(pickSmokeDevice(real, 'camera', { allowReal: false }), null)
  assert.equal(pickSmokeDevice(real, 'microphone', { allowReal: false }), null)
  assert.equal(
    pickSmokeDevice([device(FIXTURE_CAMERA_ID, 'camera', 'unavailable')], 'camera', {
      allowReal: false
    }),
    null
  )
})

test('an explicit real id is refused without the opt-in', () => {
  assert.equal(pickSmokeDevice(incident, 'camera', { id: BUILT_IN, allowReal: false }), null)
  assert.equal(pickSmokeDevice(incident, 'camera', { id: BUILT_IN, allowReal: true })?.id, BUILT_IN)
  assert.equal(
    pickSmokeDevice(incident, 'camera', { id: FIXTURE_CAMERA_ID, allowReal: false })?.id,
    FIXTURE_CAMERA_ID
  )
})

test('the opt-in allows real devices and still prefers a fixture', () => {
  assert.equal(pickSmokeDevice(incident, 'camera', { allowReal: true })?.id, FIXTURE_CAMERA_ID)
  assert.equal(pickSmokeDevice([device(V4L2, 'camera')], 'camera', { allowReal: true })?.id, V4L2)
})

test('only exactly 1 opts in, and the reasons and refusals name it', () => {
  assert.equal(realDevicesAllowed({ VIDEORC_SMOKE_ALLOW_REAL_DEVICES: '1' }), true)
  for (const value of [undefined, '', '0', 'true', ' 1'])
    assert.equal(realDevicesAllowed({ VIDEORC_SMOKE_ALLOW_REAL_DEVICES: value }), false)
  assert.match(noSmokeDeviceReason('camera', { allowReal: false }), /no fixture camera.*=1/)
  assert.match(noSmokeDeviceReason('microphone', { allowReal: false }), /no fixture microphone/)
  assert.throws(() => requireRealDevicesOptIn('The soak', {}), /VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1/)
  assert.doesNotThrow(() =>
    requireRealDevicesOptIn('The soak', { VIDEORC_SMOKE_ALLOW_REAL_DEVICES: '1' })
  )
  assert.equal(isFixtureDeviceId(undefined), false)
})
