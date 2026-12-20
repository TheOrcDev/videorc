// Plan 267 P2: the phone remote's Stage group over `state.room`.

import assert from 'node:assert/strict'
import { test } from 'node:test'

import { readFileSync } from 'node:fs'

import {
  PRODUCER_INTENT_KINDS,
  STAGE_COPY,
  phoneRole,
  roleAllows,
  stageKeys
} from '../../crates/videorc-backend/remote_web/stage.js'

const room = {
  layout: 'side-by-side',
  layouts: [
    { id: 'solo', label: 'Solo', enabled: false, reason: 'Solo shows one person.' },
    { id: 'side-by-side', label: 'Side by side', enabled: true },
    {
      id: 'screen-people',
      label: 'Screen + people',
      enabled: false,
      reason: 'Share a screen first'
    },
    { id: 'spotlight', label: 'Spotlight', enabled: true }
  ],
  people: [
    { identity: 'host:sh_1', name: 'Host', host: true, onStage: true, spotlight: false },
    { identity: 'g_bo', name: 'Bo', host: false, onStage: true, spotlight: true },
    { identity: 'g_cy', name: 'Cy', host: false, onStage: false, spotlight: false }
  ]
}

test('no talk show open: no Stage group', () => {
  assert.equal(stageKeys(undefined), null)
  assert.equal(stageKeys(null), null)
  assert.equal(stageKeys({}), null)
})

test('layouts: the one shown is lit, a blocked one is off with its reason', () => {
  const { layouts } = stageKeys(room)
  assert.deepEqual(
    layouts.map(({ id, on, disabled }) => [id, on, disabled]),
    [
      ['solo', false, true],
      ['side-by-side', true, false],
      ['screen-people', false, true],
      ['spotlight', false, false]
    ]
  )
  assert.equal(layouts[0].hint, 'Solo shows one person.')
  assert.deepEqual(layouts[3].intent, { kind: 'roomLayout', layout: 'spotlight' })
})

test('people: the host first and never sent off, a tap moves a guest, a hold spotlights', () => {
  const { people } = stageKeys(room)
  assert.deepEqual(
    people.map(({ identity, on }) => [identity, on]),
    [
      ['host:sh_1', true],
      ['g_bo', true],
      ['g_cy', false]
    ]
  )
  const [host, bo, cy] = people
  assert.equal(host.tap, null)
  assert.deepEqual(host.hold, { kind: 'roomSpotlight', identity: 'host:sh_1' })
  assert.deepEqual(bo.tap, { kind: 'roomPersonOff', identity: 'g_bo' })
  // Bo is spotlit: the name says so and a hold clears it.
  assert.equal(bo.name, `Bo · ${STAGE_COPY.spotlight}`)
  assert.deepEqual(bo.hold, { kind: 'roomSpotlight' })
  assert.deepEqual(cy.tap, { kind: 'roomPersonOn', identity: 'g_cy' })
  assert.equal(cy.hold, null)
  assert.equal(cy.hint, STAGE_COPY.tapToBringOn)
  // A short tap on the host (hold-only) says how to spotlight, never "stop".
  assert.equal(host.holdHint, STAGE_COPY.holdToSpotlight)
  assert.equal(bo.holdHint, STAGE_COPY.holdToClear)
})

test('a full stage: backstage keys are off and say why', () => {
  const full = { ...room, bringOnBlocked: 'The stage is full: up to 1 guest on stage.' }
  const cy = stageKeys(full).people[2]
  assert.equal(cy.disabled, true)
  assert.equal(cy.hint, 'The stage is full: up to 1 guest on stage.')
  // Sending someone off is never blocked.
  assert.equal(stageKeys(full).people[1].disabled, false)
})

test('a producer may send the picture keys only; anything but producer is full', () => {
  assert.equal(phoneRole({ role: 'producer' }), 'producer')
  assert.equal(phoneRole({}), 'full')
  assert.equal(phoneRole(undefined), 'full')
  assert.equal(phoneRole({ role: 'viewer' }), 'full')
  for (const kind of ['roomLayout', 'bannerShow', 'commentHighlight', 'screenHide']) {
    assert.equal(roleAllows('producer', kind), true, kind)
  }
  for (const kind of ['recordStart', 'streamStop', 'micToggle', 'screenShow', 'screenHideToggle']) {
    assert.equal(roleAllows('producer', kind), false, kind)
    assert.equal(roleAllows('full', kind), true, kind)
  }
})

test('the page and the desktop name the same producer keys', () => {
  const rust = readFileSync(
    new URL('../../crates/videorc-backend/src/remote_lan.rs', import.meta.url),
    'utf8'
  )
  const block = rust.match(/pub const PRODUCER_INTENT_KINDS: &\[&str\] = &\[([\s\S]*?)\];/)
  assert.ok(block, 'PRODUCER_INTENT_KINDS is in remote_lan.rs')
  const kinds = [...block[1].matchAll(/"([A-Za-z]+)"/g)].map((match) => match[1])
  assert.deepEqual(kinds, PRODUCER_INTENT_KINDS)
})

test('a spotlit host says a hold clears it', () => {
  const spotlitHost = {
    ...room,
    people: room.people.map((person) => ({ ...person, spotlight: person.host }))
  }
  const host = stageKeys(spotlitHost).people[0]
  assert.equal(host.hint, STAGE_COPY.hostHintSpotlit)
  assert.deepEqual(host.hold, { kind: 'roomSpotlight' })
  assert.equal(host.holdHint, STAGE_COPY.holdToClear)
})
