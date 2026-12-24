// A Windows screen ID names one monitor (crates/videorc-backend/src/
// windows_displays.rs). Where that monitor sits, its graphics adapter and
// output number, is only in the listed device's detail.

export const WINDOWS_MONITOR_SCREEN_ID = /^screen:dxgi:monitor:[0-9a-f]{32}$/

export function isWindowsMonitorScreenId(id) {
  return typeof id === 'string' && WINDOWS_MONITOR_SCREEN_ID.test(id)
}

/** `{ adapterLuid, outputIndex }` of a listed Windows screen, or null. */
export function windowsScreenPlace(device) {
  if (!isWindowsMonitorScreenId(device?.id)) return null
  const match = /\(adapter ([0-9a-f]{16}), output (\d+)\)\.$/.exec(device.detail ?? '')
  return match ? { adapterLuid: match[1], outputIndex: Number(match[2]) } : null
}
