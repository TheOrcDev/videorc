// Pure helpers of `pnpm probe:multi-camera` (plan 279 M2a).
import { readFileSync, readdirSync, realpathSync } from 'node:fs'
import { posix } from 'node:path'

// Every path here is Linux's (/sys, /proc), also when the tests run on Windows.
const { basename, dirname, join } = posix

const LINUX_CAMERA_PREFIX = 'camera:linux-v4l2:'
const WINDOWS_CAMERA_PREFIX = 'camera:windows-dshow:'
const MACOS_CAMERA_PREFIX = 'camera:avfoundation-native:'

/** What the id names: a device node, a DirectShow name or a macOS unique id. */
export function decodeCameraId(id) {
  for (const [platform, prefix] of [
    ['linux', LINUX_CAMERA_PREFIX],
    ['win32', WINDOWS_CAMERA_PREFIX],
    ['darwin', MACOS_CAMERA_PREFIX]
  ]) {
    if (typeof id !== 'string' || !id.startsWith(prefix)) continue
    const hex = id.slice(prefix.length).split('~')[0]
    if (!/^([0-9a-f]{2})+$/i.test(hex)) return null
    return { platform, target: Buffer.from(hex, 'hex').toString('utf8') }
  }
  return null
}

/** USB speed in Mbit/s, in the plan's two budget classes. */
export function usbSpeedClass(mbps) {
  if (!Number.isFinite(mbps) || mbps <= 0) return 'unknown'
  return mbps >= 5000 ? 'usb3' : 'usb2'
}

/**
 * The USB controller and speed behind a sysfs device folder: walk up to the
 * USB device (the folder with `speed`) and to its root hub (`usbN`). Null for
 * a device that is not on USB.
 */
export function linuxUsbTopology(deviceDirectory, { read = readText } = {}) {
  let directory = deviceDirectory
  let mbps = null
  while (directory && directory !== dirname(directory)) {
    if (mbps === null) {
      const text = read(join(directory, 'speed'))
      if (text !== null) mbps = Number(text.trim())
    }
    if (/^usb\d+$/.test(basename(directory))) {
      return {
        // The folder above the root hub is the controller. USB 2 and USB 3
        // have a root hub each on one controller, so the hub is not enough.
        controller: basename(dirname(directory)),
        rootHub: basename(directory),
        speedMbps: mbps,
        speedClass: usbSpeedClass(mbps)
      }
    }
    directory = dirname(directory)
  }
  return null
}

export function linuxCameraTopology(cameraId) {
  const decoded = decodeCameraId(cameraId)
  if (decoded?.platform !== 'linux') return null
  try {
    const node = basename(realpathSync(decoded.target))
    return linuxUsbTopology(realpathSync(`/sys/class/video4linux/${node}/device`))
  } catch {
    return null
  }
}

function readText(path) {
  try {
    return readFileSync(path, 'utf8')
  } catch {
    return null
  }
}

/** `[[DD-]HH:]MM:SS[.cc]` from `ps -o time=`, in milliseconds. */
export function parsePsCpuTimeMs(text) {
  const match = /^(?:(\d+)-)?(?:(\d+):)?(\d+):(\d+(?:\.\d+)?)$/.exec(String(text ?? '').trim())
  if (!match) return null
  const [days, hours, minutes, seconds] = match.slice(1).map((part) => Number(part ?? 0))
  return Math.round((((days * 24 + hours) * 60 + minutes) * 60 + seconds) * 1000)
}

/** The process and every descendant, from `{ pid, ppid }` rows. */
export function processTreePids(rows, rootPid) {
  const found = new Set([rootPid])
  let grew = true
  while (grew) {
    grew = false
    for (const { pid, ppid } of rows) {
      if (found.has(ppid) && !found.has(pid)) {
        found.add(pid)
        grew = true
      }
    }
  }
  return found
}

/** `/proc` rows for Linux: pid, parent and CPU clock ticks. */
export function linuxProcessRows(root = '/proc') {
  const rows = []
  for (const name of readdirSync(root)) {
    if (!/^\d+$/.test(name)) continue
    const text = readText(join(root, name, 'stat'))
    if (!text) continue
    const rest = text
      .slice(text.lastIndexOf(')') + 1)
      .trim()
      .split(/\s+/)
    rows.push({
      pid: Number(name),
      ppid: Number(rest[1]),
      ticks: Number(rest[11]) + Number(rest[12])
    })
  }
  return rows
}

/** Frames per second between two `preview.camera.status` counts. */
export function deliveredFps(before, after, elapsedMs) {
  if (![before, after, elapsedMs].every(Number.isFinite)) return null
  if (elapsedMs <= 0 || after < before) return null
  return round((after - before) / (elapsedMs / 1000), 2)
}

/**
 * The measured rate of one MJPEG mode from FFmpeg's `-c copy -f data` size.
 * `mbps` is what the camera put on the bus for this scene, not a maximum.
 */
export function mjpegRate({ bytes, seconds, frames }) {
  if (![bytes, seconds].every((value) => Number.isFinite(value) && value > 0)) return null
  return {
    mbps: round((bytes * 8) / seconds / 1e6, 2),
    bytesPerFrame: frames > 0 ? Math.round(bytes / frames) : null
  }
}

/** One line per camera, for the terminal and docs/acceptance. */
export function markdownReport(evidence) {
  const lines = [
    '| Cameras open | Camera | First frame (ms) | fps | CPU (% of one core) | USB | Result |',
    '| --- | --- | --- | --- | --- | --- | --- |'
  ]
  for (const run of evidence.runs) {
    for (const camera of run.cameras) {
      const usb = camera.usb
        ? `${camera.usb.controller ?? '?'} ${camera.usb.speedClass}`
        : 'not on USB or not read'
      lines.push(
        `| ${run.count} | ${camera.name} | ${camera.firstFrameMs ?? '-'} | ${camera.fps ?? '-'} | ${camera.cpuPercent ?? '-'} | ${usb} | ${camera.failure ?? 'ok'} |`
      )
    }
  }
  if (evidence.mjpegRates?.length) {
    lines.push(
      '',
      '| Camera | MJPEG mode | Mbit/s | Bytes per frame |',
      '| --- | --- | --- | --- |'
    )
    for (const rate of evidence.mjpegRates) {
      lines.push(
        `| ${rate.name} | ${rate.width}x${rate.height}@${rate.fps} | ${rate.mbps ?? rate.failure} | ${rate.bytesPerFrame ?? '-'} |`
      )
    }
  }
  return lines.join('\n')
}

export function round(value, digits = 1) {
  if (!Number.isFinite(value)) return null
  const scale = 10 ** digits
  return Math.round(value * scale) / scale
}
