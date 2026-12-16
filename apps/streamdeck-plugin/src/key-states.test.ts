import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  bannerKeyLit,
  buddyKeyIntent,
  buddyKeyLit,
  ringLightKeyIntent,
  ringLightKeyLit,
  layoutKeyLit,
  micKeyLit,
  recordKeyIntent,
  recordKeyLit,
  soundKeyLit,
  streamKeyIntent,
  streamKeyLit,
  streamManagerFrontOrCloseIntent,
  streamManagerScreenKeyAllows,
  streamManagerScreenKeyBlock,
  streamManagerScreenKeyIntent,
  streamManagerScreenKeyNotice,
  streamManagerScreenKeyLit,
  streamManagerScreenKeyTitle,
  streamManagerScreensRemembered,
  systemAudioKeyLit,
  takeoverKeyIntent,
  takeoverKeyLit
} from './key-states.js'

test('the Record key lights while a session records', () => {
  assert.equal(recordKeyLit({ sessionActive: true, recordEnabled: true }), true)
  assert.equal(recordKeyLit({ sessionActive: true, recordEnabled: false }), false)
  assert.equal(recordKeyLit({ sessionActive: false, recordEnabled: true }), false)
  assert.equal(recordKeyLit(null), false)
})

test('the Go Live key lights while a session streams', () => {
  assert.equal(streamKeyLit({ sessionActive: true, streamEnabled: true }), true)
  assert.equal(streamKeyLit({ sessionActive: true, streamEnabled: false }), false)
  assert.equal(streamKeyLit({ sessionActive: false, streamEnabled: true }), false)
  assert.equal(streamKeyLit(null), false)
})

test('the Record key stops only the recording it shows and starts otherwise', () => {
  assert.deepEqual(recordKeyIntent({ sessionActive: true, recordEnabled: true }), {
    kind: 'recordStop'
  })
  assert.deepEqual(recordKeyIntent({ sessionActive: true, recordEnabled: false }), {
    kind: 'recordStart'
  })
  assert.deepEqual(recordKeyIntent(null), { kind: 'recordStart' })
})

test('the Go Live key ends only the livestream it shows and goes live otherwise', () => {
  assert.deepEqual(streamKeyIntent({ sessionActive: true, streamEnabled: true }), {
    kind: 'streamStop'
  })
  assert.deepEqual(streamKeyIntent({ sessionActive: true, streamEnabled: false }), {
    kind: 'streamStart'
  })
  assert.deepEqual(streamKeyIntent(null), { kind: 'streamStart' })
})

test('the Mic key lights while the mic is live', () => {
  assert.equal(micKeyLit({ micMuted: false }), true)
  assert.equal(micKeyLit({ micMuted: true }), false)
  assert.equal(micKeyLit({}), false)
  assert.equal(micKeyLit(null), false)
})

test('the System audio key lights while the session mixes system audio', () => {
  assert.equal(systemAudioKeyLit({ systemAudioAvailable: true, systemAudioOn: true }), true)
  assert.equal(systemAudioKeyLit({ systemAudioAvailable: true, systemAudioOn: false }), false)
  assert.equal(systemAudioKeyLit(null), false)
})

test('a Layout key lights while its layout is on screen', () => {
  assert.equal(layoutKeyLit({ layoutPreset: 'camera-only' }, 'camera-only'), true)
  assert.equal(layoutKeyLit({ layoutPreset: 'screen-only' }, 'camera-only'), false)
  assert.equal(layoutKeyLit({ layoutPreset: 'camera-only' }, undefined), false)
  assert.equal(layoutKeyLit(null, 'camera-only'), false)
})

test('a Takeover key lights while its own takeover shows', () => {
  assert.equal(takeoverKeyLit({ activeTakeoverId: 'brb' }, 'brb'), true)
  assert.equal(takeoverKeyLit({ activeTakeoverId: 'soon' }, 'brb'), false)
  assert.equal(takeoverKeyLit({ activeTakeoverId: null }, 'brb'), false)
  assert.equal(takeoverKeyLit({ activeTakeoverId: 'brb' }, undefined), false)
})

test('a Takeover key hides its own takeover and switches from any other', () => {
  assert.deepEqual(takeoverKeyIntent({ activeTakeoverId: 'brb' }, 'brb'), {
    kind: 'takeoverHide'
  })
  assert.deepEqual(takeoverKeyIntent({ activeTakeoverId: 'soon' }, 'brb'), {
    kind: 'takeoverShow',
    assetId: 'brb'
  })
  assert.deepEqual(takeoverKeyIntent({ activeTakeoverId: null }, 'brb'), {
    kind: 'takeoverShow',
    assetId: 'brb'
  })
  assert.equal(takeoverKeyIntent({ activeTakeoverId: null }, undefined), null)
})

test('a takeover key with none picked still hides the one that shows', () => {
  assert.deepEqual(takeoverKeyIntent({ activeTakeoverId: 'brb' }, undefined), {
    kind: 'takeoverHide'
  })
})

test('Banner and Sound keys light while theirs shows or plays', () => {
  const describe = {
    banners: [
      { id: 'b1', name: 'Sponsor', shown: true },
      { id: 'b2', name: 'Socials', shown: false }
    ],
    sounds: [
      { id: 's1', name: 'Airhorn', playing: true },
      { id: 's2', name: 'Applause', playing: false }
    ]
  }
  assert.equal(bannerKeyLit(describe, 'b1'), true)
  assert.equal(bannerKeyLit(describe, 'b2'), false)
  assert.equal(bannerKeyLit(describe, 'gone'), false)
  assert.equal(bannerKeyLit(null, 'b1'), false)
  assert.equal(soundKeyLit(describe, 's1'), true)
  assert.equal(soundKeyLit(describe, 's2'), false)
  assert.equal(soundKeyLit(describe, undefined), false)
})

test('the Buddy key lights while Buddy Live is on, and a press toggles it', () => {
  assert.equal(buddyKeyLit({ buddyLive: true }), true)
  assert.equal(buddyKeyLit({ buddyLive: false }), false)
  assert.equal(buddyKeyLit({}), false)
  assert.equal(ringLightKeyLit({ ringLight: true }), true)
  assert.equal(ringLightKeyLit({}), false, 'an app without the ring light')
  assert.deepEqual(ringLightKeyIntent(), { kind: 'ringLightToggle' })
  assert.equal(buddyKeyLit(null), false)
  assert.deepEqual(buddyKeyIntent(), { kind: 'buddyLiveToggle' })
})

const SCREENS = { presentingScreen: '1', monitorScreen: '2' }
const on = (screenId: string | null, extra: Record<string, unknown> = {}) => ({
  windows: { comments: screenId !== null },
  streamManager: { screenId, visible: true, hiddenFromStream: false, ...extra }
})

test('the Stream Manager Screen key is on while viewers see the window (plan 230)', () => {
  assert.equal(streamManagerScreenKeyLit(on('1'), SCREENS), true)
  assert.equal(streamManagerScreenKeyLit(on('2'), SCREENS), false)
  assert.equal(streamManagerScreenKeyLit(on('3'), SCREENS), false)
  assert.equal(streamManagerScreenKeyLit(on('1', { hiddenFromStream: true }), SCREENS), false)
  assert.equal(streamManagerScreenKeyLit(on('1', { visible: false }), SCREENS), false)
  assert.equal(streamManagerScreenKeyLit(on(null), SCREENS), false)
  assert.equal(streamManagerScreenKeyLit(on('1'), {}), false)
  assert.equal(streamManagerScreenKeyLit(null, SCREENS), false)
})

test('the Stream Manager Screen key sends both screens, or alerts', () => {
  assert.deepEqual(streamManagerScreenKeyIntent(SCREENS), {
    kind: 'streamManagerScreenSwap',
    presentingScreen: '1',
    monitorScreen: '2'
  })
  assert.equal(streamManagerScreenKeyIntent({}), null)
  assert.equal(streamManagerScreenKeyIntent({ presentingScreen: '1' }), null)
  assert.equal(streamManagerScreenKeyIntent({ presentingScreen: '1', monitorScreen: '' }), null)
  assert.equal(streamManagerScreenKeyIntent({ presentingScreen: '1', monitorScreen: '1' }), null)
  assert.deepEqual(streamManagerFrontOrCloseIntent(), { kind: 'streamManagerFrontOrClose' })
})

test('the Stream Manager Screen key names where the window is', () => {
  const title = (state: Parameters<typeof streamManagerScreenKeyTitle>[0]) =>
    streamManagerScreenKeyTitle(state, true, SCREENS)
  assert.equal(title(on('1')), 'Present')
  assert.equal(title(on('1', { hiddenFromStream: true })), 'Hidden')
  assert.equal(title(on('2')), 'Monitor')
  assert.equal(title(on('2', { hiddenFromStream: true })), 'Monitor')
  assert.equal(title(on('3')), 'Away')
  assert.equal(title(on('3', { hiddenFromStream: true })), 'Away')
  for (const closed of [on(null), on('1', { visible: false }), on('2', { visible: false }), null]) {
    assert.equal(title(closed), 'Closed')
  }
  assert.equal(streamManagerScreenKeyTitle(on('1'), true, {}), 'Pick\nscreens')
  const connected = {
    screens: [
      { id: '1', name: 'A' },
      { id: '2', name: 'B' }
    ]
  }
  assert.equal(streamManagerScreenKeyTitle(on('1'), true, SCREENS, connected), 'Present')
  assert.equal(
    streamManagerScreenKeyTitle(on('1'), true, SCREENS, { screens: [{ id: '1', name: 'A' }] }),
    'Pick\nscreens'
  )
  assert.equal(
    streamManagerScreenKeyTitle(on('1'), true, { presentingScreen: '1', monitorScreen: '1' }),
    'Pick\nscreens'
  )
  assert.equal(streamManagerScreenKeyTitle(on('1'), false, SCREENS), 'Videorc\noffline')
})

test('the Stream Manager Screen key asks for an update from an older Videorc (plan 230)', () => {
  // An older app's describe has no screen list and knows neither intent.
  const older = { windows: ['notes', 'comments', 'preview'] }
  assert.equal(streamManagerScreenKeyBlock(older), 'update')
  assert.equal(streamManagerScreenKeyTitle(on('1'), true, SCREENS, older), 'Update\nVideorc')
  assert.equal(streamManagerScreenKeyTitle(on('1'), true, {}, older), 'Update\nVideorc')
  assert.equal(streamManagerScreenKeyTitle(on('1'), false, SCREENS, older), 'Videorc\noffline')
  assert.equal(streamManagerScreenKeyAllows('update', 'tap'), false)
  assert.equal(streamManagerScreenKeyAllows('update', 'hold'), false)
  assert.match(streamManagerScreenKeyNotice('update') ?? '', /Update Videorc/)
  // Before describe arrives nothing is blocked, and an empty list is a list.
  assert.equal(streamManagerScreenKeyBlock(null), null)
  assert.equal(streamManagerScreenKeyBlock({ screens: [] }), null)
  assert.equal(streamManagerScreenKeyTitle(on('1'), true, SCREENS, null), 'Present')
  assert.equal(streamManagerScreenKeyNotice(null), null)
  assert.equal(streamManagerScreenKeyAllows(null, 'tap'), true)
  assert.equal(streamManagerScreenKeyAllows(null, 'hold'), true)
})

test('the Stream Manager Screen key says a tap cannot move it on Wayland (plan 230)', () => {
  const wayland = {
    screens: [
      { id: '1', name: 'A' },
      { id: '2', name: 'B' }
    ],
    screenMoves: 'wayland' as const
  }
  assert.equal(streamManagerScreenKeyBlock(wayland), 'wayland')
  assert.equal(streamManagerScreenKeyTitle(on('1'), true, SCREENS, wayland), 'Not on\nWayland')
  assert.equal(streamManagerScreenKeyAllows('wayland', 'tap'), false)
  assert.equal(streamManagerScreenKeyAllows('wayland', 'hold'), true)
  assert.match(streamManagerScreenKeyNotice('wayland') ?? '', /Wayland/)
  assert.equal(streamManagerScreenKeyBlock({ ...wayland, screenMoves: 'supported' }), null)
})

import { sceneActionIntent, sceneActionOptions } from './key-states.js'

test('Scene actions list scenes in order and preserve legacy settings on the wire (D14)', () => {
  const state = {
    savedScenes: [
      { id: 'figma', name: 'Figma' },
      { id: 'pause', name: 'Break' }
    ]
  }
  assert.deepEqual(sceneActionOptions(state), [
    { value: 'figma', label: 'Figma' },
    { value: 'pause', label: 'Break' }
  ])
  assert.deepEqual(sceneActionIntent({ sceneId: 'figma', layoutPreset: 'screen-only' }), {
    kind: 'sceneApply',
    sceneId: 'figma'
  })
  assert.deepEqual(sceneActionIntent({ layoutPreset: 'screen-only' }), {
    kind: 'sceneApply',
    layoutPreset: 'screen-only'
  })
  assert.equal(sceneActionIntent({}), null)
})

import { readFileSync } from 'node:fs'
import { sceneActionTitle } from './key-states.js'

// Plan 231 review #8: an old key names the layout it asks for, never the
// scene on stream; two old keys with different layouts read differently.
test('an old Scene key is titled by its own layout until a scene is chosen', () => {
  const state = {
    savedScenes: [
      { id: 'figma', name: 'Figma' },
      { id: 'pause', name: 'Break' }
    ],
    activeSavedSceneId: 'figma'
  }
  const screenOnly = sceneActionTitle(state, { layoutPreset: 'screen-only' }, true)
  const cameraOnly = sceneActionTitle(state, { layoutPreset: 'camera-only' }, true)
  assert.equal(screenOnly, 'Screen\nonly')
  assert.equal(cameraOnly, 'Camera\nonly')
  assert.notEqual(screenOnly, cameraOnly)
  for (const title of [screenOnly, cameraOnly]) assert.doesNotMatch(title, /Figma|ON/)
  assert.equal(sceneActionTitle(state, { layoutPreset: 'vertical-split' }, true), 'Split')
  assert.equal(sceneActionTitle(state, { layoutPreset: 'not-a-layout' }, true), 'Scene')
  assert.equal(sceneActionTitle(state, {}, true), 'Scene')
  // A chosen scene is its name, ON while on stream; the old layout no longer counts.
  assert.equal(
    sceneActionTitle(state, { sceneId: 'figma', layoutPreset: 'camera-only' }, true),
    'Figma\nON'
  )
  assert.equal(sceneActionTitle(state, { sceneId: 'pause' }, true), 'Break')
  assert.equal(sceneActionTitle(state, { sceneId: 'gone' }, true), 'Scene')
  assert.equal(sceneActionTitle(state, { layoutPreset: 'screen-only' }, false), 'Videorc\noffline')
})

// Plan 231 review #9: the Scene inspector says scenes, never "saved scenes" or presets.
test('the Scene inspector hints say scenes from Videorc', () => {
  const html = readFileSync(new URL('../ui/property-inspector.html', import.meta.url), 'utf8')
  for (const action of ['saved-scene', 'scene-apply']) {
    const block = html.slice(html.indexOf(`'com.videorc.streamdeck.${action}'`))
    const hint = /hint: '([^']*)'/.exec(block)?.[1] ?? ''
    assert.match(hint, /^Scenes from Videorc/)
    assert.doesNotMatch(hint, /saved scene|preset/i)
  }
  assert.doesNotMatch(html, /saved scenes|presets come/i)
})

const PICKED = {
  presentingScreen: '5',
  presentingScreenName: 'DELL U2723QE',
  monitorScreen: '6',
  monitorScreenName: 'DELL U2311H'
}

test('a re-plugged screen keeps the Stream Manager Screen key by its name', () => {
  // macOS gave the U2723QE a new display id when it came back.
  const screens = [
    { id: '9', name: 'DELL U2723QE' },
    { id: '6', name: 'DELL U2311H' }
  ]
  assert.deepEqual(streamManagerScreensRemembered(PICKED, screens), {
    ...PICKED,
    presentingScreen: '9'
  })
})

test('a saved id that is still connected always keeps the key', () => {
  // Another screen took the saved name: the connected id stays and learns.
  const swapped = [
    { id: '6', name: 'DELL U2723QE' },
    { id: '5', name: 'DELL U2311H' }
  ]
  assert.deepEqual(streamManagerScreensRemembered(PICKED, swapped), {
    ...PICKED,
    presentingScreenName: 'DELL U2311H',
    monitorScreenName: 'DELL U2723QE'
  })
})

const TWIN_1 = 'DELL U2723QE 1 (2560 × 1440)'
const TWIN_2 = 'DELL U2723QE 2 (2560 × 1440)'
const TWINS = {
  presentingScreen: '5',
  presentingScreenName: TWIN_1,
  monitorScreen: '8',
  monitorScreenName: TWIN_2
}

test("twin monitors' numbered labels never move the key", () => {
  // Videorc numbers two monitors of one model and size by their order.
  const same = [
    { id: '5', name: TWIN_1 },
    { id: '8', name: TWIN_2 }
  ]
  assert.equal(streamManagerScreensRemembered(TWINS, same), null)
  // The order flipped (a new main display, a re-plug) and both ids are still
  // connected: each saved label now names the other twin, and the key stays.
  const flipped = [
    { id: '8', name: TWIN_1 },
    { id: '5', name: TWIN_2 }
  ]
  assert.equal(streamManagerScreensRemembered(TWINS, flipped), null)
  assert.equal(streamManagerScreenKeyTitle(on('5'), true, TWINS, { screens: flipped }), 'Present')
  // A twin came back with a new id: its numbered label is no proof, so the
  // key reads Pick screens rather than guess.
  const replugged = [
    { id: '9', name: TWIN_1 },
    { id: '8', name: TWIN_2 }
  ]
  assert.equal(streamManagerScreensRemembered(TWINS, replugged), null)
  assert.equal(
    streamManagerScreenKeyTitle(on('8'), true, TWINS, { screens: replugged }),
    'Pick\nscreens'
  )
  // A key picked before names learns a numbered label, never moves by it.
  assert.deepEqual(
    streamManagerScreensRemembered({ presentingScreen: '5', monitorScreen: '8' }, same),
    TWINS
  )
  // A saved real name is not traded for a numbered one when a twin arrives.
  const named = { ...TWINS, presentingScreenName: 'DELL U2723QE' }
  assert.equal(streamManagerScreensRemembered(named, same), null)
})

test('a key picked before names learns them while its screens are connected', () => {
  const screens = [
    { id: '1', name: 'Built-in Retina Display' },
    { id: '2', name: 'DELL U2311H' }
  ]
  assert.deepEqual(streamManagerScreensRemembered(SCREENS, screens), {
    ...SCREENS,
    presentingScreenName: 'Built-in Retina Display',
    monitorScreenName: 'DELL U2311H'
  })
  // A connected screen whose label changed is relearned.
  assert.deepEqual(
    streamManagerScreensRemembered({ ...PICKED, monitorScreenName: 'DELL U2311H (old)' }, [
      { id: '5', name: 'DELL U2723QE' },
      { id: '6', name: 'DELL U2311H' }
    ]),
    PICKED
  )
})

test('nothing to remember returns null', () => {
  const screens = [
    { id: '5', name: 'DELL U2723QE' },
    { id: '6', name: 'DELL U2311H' }
  ]
  assert.equal(streamManagerScreensRemembered(PICKED, screens), null)
  assert.equal(streamManagerScreensRemembered(PICKED, undefined), null, 'no describe yet')
  assert.equal(streamManagerScreensRemembered(PICKED, []), null)
  assert.equal(streamManagerScreensRemembered({}, screens), null, 'nothing picked')
})

test('a screen that is gone with no name match stays picked as it was', () => {
  const screens = [
    { id: '1', name: 'Built-in Retina Display' },
    { id: '6', name: 'DELL U2311H' }
  ]
  assert.equal(streamManagerScreensRemembered(PICKED, screens), null)
  assert.equal(streamManagerScreenKeyTitle(on('6'), true, PICKED, { screens }), 'Pick\nscreens')
})

test("Videorc's numbered labels for unnamed screens never move the key", () => {
  // "Screen 2" counts screens in order, so after a re-plug it can be another one.
  const saved = {
    presentingScreen: '10',
    presentingScreenName: 'Screen 1',
    monitorScreen: '11',
    monitorScreenName: 'Screen 2'
  }
  const reordered = [
    { id: '11', name: 'Screen 1' },
    { id: '10', name: 'Screen 2' }
  ]
  assert.equal(streamManagerScreensRemembered(saved, reordered), null)
  assert.equal(streamManagerScreensRemembered(saved, [{ id: '12', name: 'Screen 1' }]), null)
})
