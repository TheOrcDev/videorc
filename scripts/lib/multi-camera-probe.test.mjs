import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import {
  decodeCameraId,
  deliveredFps,
  linuxUsbTopology,
  markdownReport,
  mjpegRate,
  parsePsCpuTimeMs,
  processTreePids,
  usbSpeedClass
} from './multi-camera-probe.mjs'

const hex = (text) => Buffer.from(text, 'utf8').toString('hex')

test('a camera id names its device on each platform', () => {
  assert.deepEqual(decodeCameraId(`camera:linux-v4l2:${hex('/dev/video2')}`), {
    platform: 'linux',
    target: '/dev/video2'
  })
  // A twin's id carries its port after the name (plan 279 M1).
  assert.deepEqual(decodeCameraId(`camera:windows-dshow:${hex('USB Camera')}~1a2b`), {
    platform: 'win32',
    target: 'USB Camera'
  })
  assert.equal(decodeCameraId('camera:srt-input'), null)
})

test('sysfs gives the controller and the speed class, never only the root hub', () => {
  const device = '/sys/devices/pci0000:00/0000:0b:00.3/usb5/5-2/5-2:1.0'
  const files = { '/sys/devices/pci0000:00/0000:0b:00.3/usb5/5-2/speed': '480\n' }
  assert.deepEqual(linuxUsbTopology(device, { read: (path) => files[path] ?? null }), {
    controller: '0000:0b:00.3',
    rootHub: 'usb5',
    speedMbps: 480,
    speedClass: 'usb2'
  })
  assert.equal(linuxUsbTopology('/sys/devices/pci0000:00/0000:03:00.0', { read: () => null }), null)
  assert.equal(usbSpeedClass(5000), 'usb3')
  assert.equal(usbSpeedClass(null), 'unknown')
})

test('CPU time, process tree, rates', () => {
  assert.equal(parsePsCpuTimeMs('0:01.50'), 1500)
  assert.equal(parsePsCpuTimeMs('1-02:03:04'), 93_784_000)
  assert.equal(parsePsCpuTimeMs('nonsense'), null)
  const rows = [
    { pid: 12, ppid: 11 },
    { pid: 11, ppid: 10 },
    { pid: 99, ppid: 1 }
  ]
  assert.deepEqual([...processTreePids(rows, 10)].sort(), [10, 11, 12])
  assert.equal(deliveredFps(30, 330, 10_000), 30)
  assert.equal(deliveredFps(330, 30, 10_000), null)
  assert.deepEqual(mjpegRate({ bytes: 5_000_000, seconds: 4, frames: 120 }), {
    mbps: 10,
    bytesPerFrame: 41667
  })
})

test('the report says what failed', () => {
  const report = markdownReport({
    runs: [
      {
        count: 2,
        cameras: [
          { name: 'A', firstFrameMs: 20, fps: 30, cpuPercent: 4, usb: null },
          { name: 'B', failure: 'no frame in 15 s', usb: { controller: 'c', speedClass: 'usb2' } }
        ]
      }
    ]
  })
  assert.match(report, /\| 2 \| A \| 20 \| 30 \| 4 \| not on USB or not read \| ok \|/)
  assert.match(report, /\| 2 \| B \| - \| - \| - \| c usb2 \| no frame in 15 s \|/)
})

test('the probe opens only fixture cameras unless the run opts in', () => {
  const source = readFileSync(new URL('../probe-multi-camera.mjs', import.meta.url), 'utf8')
  assert.match(source, /realDevicesAllowed\(\)/)
  assert.match(source, /\.\.\.realDevicesLaunchEnv\(\)/)
  assert.match(source, /isFixtureDeviceId/)
})
