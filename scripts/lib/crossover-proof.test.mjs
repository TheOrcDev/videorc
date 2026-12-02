import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import { bridgeConstants } from './bridge-rehearsal.mjs'

import {
  accountView,
  compareStates,
  grantsView,
  ownerSteps,
  parseCodesign,
  PROBE_SETTINGS,
  qualification,
  seedFailures,
  settingsView
} from './crossover-proof.mjs'

const goodState = () => ({
  settings: settingsView({
    entries: Object.fromEntries(
      Object.entries(PROBE_SETTINGS.put).filter(([key]) => !PROBE_SETTINGS.delete.includes(key))
    ),
    revision: 7
  }),
  account: accountView({
    status: 'signed-in',
    email: 'a@example.invalid',
    displayName: 'A',
    username: 'a',
    plan: 'x'
  }),
  grants: grantsView({
    devices: [
      { kind: 'screen', status: 'available' },
      { kind: 'screen', status: 'available' },
      { kind: 'camera', status: 'available' }
    ],
    warnings: ['b', 'a']
  })
})

test('the views keep what must survive and drop what may move', () => {
  const state = goodState()
  assert.equal('revision' in state.settings, false)
  assert.deepEqual(state.account, {
    status: 'signed-in',
    email: 'a@example.invalid',
    displayName: 'A',
    username: 'a'
  })
  // Device counts are left out (a hot-plugged camera must not fail the proof).
  assert.deepEqual(state.grants, {
    kinds: { camera: ['available'], screen: ['available'] },
    warnings: ['a', 'b']
  })
})

test('an unchanged profile compares clean, item by item', () => {
  const result = compareStates(goodState(), goodState())
  assert.equal(result.ok, true)
  assert.ok(
    result.items.some((item) => item.area === 'settings' && item.name === 'crossover.large')
  )
  assert.ok(result.items.some((item) => item.area === 'sign-in' && item.name === 'email'))
  assert.ok(result.items.some((item) => item.area === 'grants' && item.name === 'warnings'))
})

test('each kind of loss is its own failed item', () => {
  const lostSetting = goodState()
  delete lostSetting.settings.entries['crossover.theme']
  assert.deepEqual(
    compareStates(goodState(), lostSetting)
      .items.filter((item) => !item.same)
      .map((item) => item.name),
    ['crossover.theme']
  )

  const signedOut = goodState()
  signedOut.account = accountView({ status: 'signed-out' })
  assert.deepEqual(
    compareStates(goodState(), signedOut)
      .items.filter((item) => !item.same)
      .map((item) => item.name),
    ['status', 'email', 'displayName', 'username']
  )

  const lostGrant = goodState()
  lostGrant.grants = grantsView({
    devices: [{ kind: 'screen', status: 'available' }],
    warnings: ['The camera is not allowed.']
  })
  const failed = compareStates(goodState(), lostGrant).items.filter((item) => !item.same)
  assert.deepEqual(
    failed.map((item) => `${item.area}:${item.name}`),
    ['grants:camera', 'grants:warnings']
  )
})

test('a deleted setting that comes back is a failure', () => {
  const resurrected = goodState()
  resurrected.settings.entries['crossover.removed'] = 'back'
  const failed = compareStates(goodState(), resurrected).items.filter((item) => !item.same)
  assert.deepEqual(
    failed.map((item) => item.name),
    ['crossover.removed']
  )
})

test('a seeding that did not land is refused before the update', () => {
  assert.deepEqual(seedFailures(goodState()), [])
  const broken = goodState()
  broken.settings.entries['crossover.volume'] = 1
  broken.settings.entries['crossover.removed'] = 'still here'
  broken.account = accountView({ status: 'signed-out' })
  assert.deepEqual(seedFailures(broken), [
    'the setting crossover.volume did not read back as it was set',
    'the deleted setting crossover.removed is still there',
    'the account is signed-out, not signed-in'
  ])
})

test('codesign output is read as ad-hoc, Developer ID, or unsigned', () => {
  assert.deepEqual(
    parseCodesign('Identifier=dev.example\nSignature=adhoc\nTeamIdentifier=not set\n'),
    { signature: 'adhoc', teamId: null, authority: null }
  )
  assert.deepEqual(
    parseCodesign(
      'Identifier=dev.example\nAuthority=Developer ID Application: Someone (ABCDE12345)\nAuthority=Apple Root CA\nTeamIdentifier=ABCDE12345\n'
    ),
    {
      signature: 'developer-id',
      teamId: 'ABCDE12345',
      authority: 'Developer ID Application: Someone (ABCDE12345)'
    }
  )
  assert.equal(parseCodesign('code object is not signed at all').signature, 'unsigned')
  assert.equal(parseCodesign('').signature, 'unsigned')
  // A team without a Developer ID authority (a development certificate) is not enough.
  assert.equal(
    parseCodesign('Identifier=x\nAuthority=Apple Development: A (X)\nTeamIdentifier=ABCDE12345\n')
      .signature,
    'other'
  )
})

const signed = (bundleId = 'dev.example.videorc', teamId = 'ABCDE12345') => ({
  bundleId,
  teamId,
  signature: 'developer-id',
  synthetic: false
})

test('only a signed pair, a real swap, a real account and a clean account qualify', () => {
  assert.deepEqual(
    qualification({
      electron: signed(),
      gpui: signed(),
      swap: 'real',
      signIn: 'existing',
      profileMode: 'account'
    }),
    { qualifies: true, reasons: [] }
  )
})

test('every missing requirement of a dry run is named', () => {
  const dry = qualification({
    electron: { ...signed(), synthetic: true, signature: 'adhoc', teamId: null },
    gpui: { ...signed('dev.example.gpui-try'), signature: 'adhoc', teamId: null },
    swap: 'simulated',
    signIn: 'fake',
    profileMode: 'isolated'
  })
  assert.equal(dry.qualifies, false)
  const text = dry.reasons.join('\n')
  for (const part of [
    /synthetic/,
    /Electron build is adhoc/,
    /GPUI app is adhoc/,
    /bundle ids differ/,
    /team ids differ or are missing/,
    /swap was simulated/,
    /fake cloud/,
    /isolated profile/
  ]) {
    assert.match(text, part)
  }
})

test('a swap the installer refused or never tried is not a swap', () => {
  const base = {
    electron: signed(),
    gpui: signed(),
    signIn: 'existing',
    profileMode: 'account'
  }
  assert.match(
    qualification({ ...base, swap: 'refused' }).reasons.join(),
    /did not swap the app \(refused\)/
  )
  assert.match(qualification({ ...base, swap: 'none' }).reasons.join(), /\(none\)/)
  // Two builds on different teams cannot pass the installer's check either.
  assert.match(
    qualification({
      ...base,
      gpui: signed('dev.example.videorc', 'ZZZZZ99999'),
      swap: 'real'
    }).reasons.join(),
    /team ids differ/
  )
})

test('the owner’s steps never spell the bridge’s marker or variable (the packaging guard)', () => {
  const text = ownerSteps().join('\n')
  assert.match(text, /clean macOS user account/)
  assert.match(text, /--profile-mode account/)
  // The names come from the module that owns them: no script spells either one.
  const { markerFile, bridgeEnv } = bridgeConstants(
    readFileSync(new URL('../../apps/desktop/src/main/updater-bridge.ts', import.meta.url), 'utf8')
  )
  assert.equal(text.includes(markerFile), false)
  assert.equal(text.includes(bridgeEnv), false)
})
