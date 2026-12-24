import assert from 'node:assert/strict'
import { test } from 'node:test'
import { isWindowsMonitorScreenId, windowsScreenPlace } from './windows-screen-id.mjs'
import { parseWindowsDxgiOutputDeviceName } from './windows-stream-performance.mjs'

const ID = 'screen:dxgi:monitor:00112233445566778899aabbccddeeff'
const DETAIL = String.raw`Windows DXGI output \\.\DISPLAY2 on Acme GPU (adapter 00000000000003f1, output 1).`

test('a Windows screen ID names a monitor, not a position', () => {
  assert.equal(isWindowsMonitorScreenId(ID), true)
  assert.equal(isWindowsMonitorScreenId('screen:dxgi:00000000000003f1:1'), false)
  assert.equal(isWindowsMonitorScreenId('screen:gdigrab:desktop'), false)
  assert.equal(isWindowsMonitorScreenId(undefined), false)
})

test('its place comes from the listed detail', () => {
  assert.deepEqual(windowsScreenPlace({ id: ID, detail: DETAIL }), {
    adapterLuid: '00000000000003f1',
    outputIndex: 1
  })
  assert.equal(parseWindowsDxgiOutputDeviceName(DETAIL), String.raw`\\.\DISPLAY2`)
  assert.equal(windowsScreenPlace({ id: ID, detail: 'elsewhere' }), null)
  assert.equal(windowsScreenPlace({ id: 'screen:gdigrab:desktop', detail: DETAIL }), null)
})
