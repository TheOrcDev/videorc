import { describe, expect, it } from 'vitest'

import {
  assertPermissionShortcutSupported,
  buildRuntimeInfo,
  smokeDeviceDefaultsWithheld,
  normalizeRuntimeGpuDevices,
  permissionTargetPath,
  permissionUrlForPane
} from './runtime-info'

describe('runtime info helpers', () => {
  it('strips packaged app executable paths to the app bundle', () => {
    expect(permissionTargetPath('/Applications/Videorc.app/Contents/MacOS/Videorc')).toBe(
      '/Applications/Videorc.app'
    )
  })

  it('keeps Electron development paths and names the permission target Electron', () => {
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Electron.app/Contents/MacOS/Electron',
      env: {}
    })

    expect(info).toMatchObject({
      isPackaged: false,
      permissionTargetName: 'Electron',
      permissionTargetPath: '/Applications/Electron.app',
      capturePermissionTargetName: 'Electron',
      capturePermissionTargetPath: '/Applications/Electron.app'
    })
  })

  it('trusts app.isPackaged over the macOS-only execPath heuristic', () => {
    // Linux dev Electron has no `Electron.app` in its path; the heuristic
    // alone called it packaged and auto-ran the performance check.
    const linuxDev = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/home/orcdev/videorc/node_modules/electron/dist/electron',
      isPackaged: false,
      platform: 'linux',
      env: {}
    })
    expect(linuxDev.isPackaged).toBe(false)

    const windowsPackaged = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: 'C:\\Program Files\\Videorc\\Videorc.exe',
      isPackaged: true,
      platform: 'win32',
      env: {}
    })
    expect(windowsPackaged.isPackaged).toBe(true)
  })

  it('reports the backend helper as the capture permission target when provided', () => {
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Electron.app/Contents/MacOS/Electron',
      captureExecPath: '/Users/orcdev/projects/videorc/target/debug/videorc-backend',
      env: {}
    })

    expect(info).toMatchObject({
      isPackaged: false,
      permissionTargetName: 'Electron',
      permissionTargetPath: '/Applications/Electron.app',
      capturePermissionTargetName: 'videorc-backend',
      capturePermissionTargetPath: '/Users/orcdev/projects/videorc/target/debug/videorc-backend'
    })
  })

  it('reports the packaged backend helper as the capture permission target', () => {
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      captureExecPath: '/Applications/Videorc.app/Contents/Resources/videorc-backend',
      env: {}
    })

    expect(info).toMatchObject({
      isPackaged: true,
      permissionTargetName: 'Videorc',
      permissionTargetPath: '/Applications/Videorc.app',
      capturePermissionTargetName: 'videorc-backend',
      capturePermissionTargetPath: '/Applications/Videorc.app/Contents/Resources/videorc-backend'
    })
  })

  it('reflects main-process env flags without renderer process access', () => {
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      env: {
        VIDEORC_NATIVE_PREVIEW_SURFACE: '0',
        VIDEORC_SMOKE_PREVIEW_MOTION: '1',
        VIDEORC_SMOKE_SKIP_FIRST_RUN: '1',
        VIDEORC_DISABLE_AUTO_PREVIEW: '1',
        VIDEORC_DISABLE_AUTO_SOURCE_PREVIEW: '1',
        VIDEORC_SMOKE_NATIVE_PREVIEW_SUSPENDED: '1',
        VIDEORC_NOTES_WINDOW: '1',
        VIDEORC_NOTES_RECORDING_OVERLAY: '1',
        VIDEORC_COMMENTS_WINDOW: '1',
        VIDEORC_COMMENTS_RECORDING_OVERLAY: '1',
        VIDEORC_WINDOWS_LIVE_AUDIO_SMOKE: '1',
        VIDEORC_WINDOWS_D3D11_PREVIEW_SMOKE: '1'
      }
    })

    expect(info).toMatchObject({
      isPackaged: true,
      permissionTargetName: 'Videorc',
      capturePermissionTargetName: 'Videorc',
      nativePreviewSurfaceProofEnabled: false,
      notesWindowEnabled: true,
      notesWindowRecordingOverlayAllowed: true,
      commentsWindowEnabled: true,
      commentsWindowRecordingOverlayAllowed: true,
      previewSmokeMode: true,
      firstRunSuppressed: true,
      windowsLiveAudioSmokeMode: true,
      windowsD3d11PreviewSmokeMode: true,
      disableAutoPreview: true,
      disableAutoSourcePreview: true,
      nativePreviewSurfaceStageSuspended: true
    })
  })

  it('withholds device defaults in a smoke run unless it opts in to real devices', () => {
    const base = {
      appVersion: '1.0.0',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc'
    }
    expect(buildRuntimeInfo({ ...base, env: {} }).smokeDeviceDefaultsWithheld).toBe(false)
    expect(
      buildRuntimeInfo({ ...base, smokeCommandServerEnabled: true, env: {} })
        .smokeDeviceDefaultsWithheld
    ).toBe(true)
    expect(
      buildRuntimeInfo({
        ...base,
        smokeCommandServerEnabled: true,
        env: { VIDEORC_SMOKE_ALLOW_REAL_DEVICES: '1' }
      }).smokeDeviceDefaultsWithheld
    ).toBe(false)
    expect(
      smokeDeviceDefaultsWithheld(true, true, { VIDEORC_SMOKE_ALLOW_REAL_DEVICES: 'true' })
    ).toBe(true)
  })

  it('withholds for any smoke launcher run in a dev build, server or not (round 2)', () => {
    // The launcher's marker alone: no command server, no preview motion.
    expect(smokeDeviceDefaultsWithheld(false, false, { VIDEORC_SMOKE_RUN: '1' })).toBe(true)
    expect(
      smokeDeviceDefaultsWithheld(false, false, {
        VIDEORC_SMOKE_RUN: '1',
        VIDEORC_SMOKE_ALLOW_REAL_DEVICES: '1'
      })
    ).toBe(false)
    // A packaged build ignores the marker (only its harness server counts).
    expect(smokeDeviceDefaultsWithheld(false, true, { VIDEORC_SMOKE_RUN: '1' })).toBe(false)
    expect(smokeDeviceDefaultsWithheld(false, false, { VIDEORC_SMOKE_RUN: '0' })).toBe(false)
    expect(smokeDeviceDefaultsWithheld(false, false, {})).toBe(false)
    expect(
      buildRuntimeInfo({
        appVersion: '1.0.0',
        execPath: '/x/Electron.app/Contents/MacOS/Electron',
        isPackaged: false,
        env: { VIDEORC_SMOKE_RUN: '1' }
      }).smokeDeviceDefaultsWithheld
    ).toBe(true)
  })

  it.each([undefined, '0', 'true', '1'])(
    'suppresses first-run only for the explicit 1 flag: %s',
    (flag) => {
      const info = buildRuntimeInfo({
        appVersion: '1.0.0',
        execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
        env: { VIDEORC_SMOKE_SKIP_FIRST_RUN: flag }
      })
      expect(info.firstRunSuppressed).toBe(flag === '1')
    }
  )

  it('enables Notes, Comments, and recording overlays by default after artifact gates', () => {
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      env: {}
    })

    expect(info).toMatchObject({
      notesWindowEnabled: true,
      notesWindowRecordingOverlayAllowed: true,
      commentsWindowEnabled: true,
      commentsWindowRecordingOverlayAllowed: true
    })
  })

  it('allows Notes, Comments, and recording overlays to be disabled by env kill switches', () => {
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      env: {
        VIDEORC_NOTES_WINDOW: '0',
        VIDEORC_NOTES_RECORDING_OVERLAY: '0',
        VIDEORC_COMMENTS_WINDOW: '0',
        VIDEORC_COMMENTS_RECORDING_OVERLAY: '0'
      }
    })

    expect(info).toMatchObject({
      notesWindowEnabled: false,
      notesWindowRecordingOverlayAllowed: false,
      commentsWindowEnabled: false,
      commentsWindowRecordingOverlayAllowed: false
    })
  })

  it('carries persisted backend crash records into the bundle-bound runtime info', () => {
    const crash = {
      at: '2026-08-23T10:00:00.000Z',
      generation: 2,
      code: null,
      signal: 'SIGKILL',
      attempt: 1,
      uptimeMs: 12_345,
      intentional: false,
      stderrTail: ['{"panic":"boom","location":"main.rs:1","thread":"main"}']
    }
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      backendCrashes: [crash],
      env: {}
    })

    // Contract pinned by the support bundle: rendererDiagnostics.runtimeInfo
    // is forwarded verbatim, so the record shape IS the bundle shape.
    expect(info.backendCrashes).toEqual([crash])
    expect(info.backendCrashes).not.toBe([crash])
    expect(JSON.parse(JSON.stringify(info)).backendCrashes).toEqual([crash])
    expect(Object.keys(crash).sort()).toEqual([
      'at',
      'attempt',
      'code',
      'generation',
      'intentional',
      'signal',
      'stderrTail',
      'uptimeMs'
    ])
  })

  it('defaults backendCrashes to an empty list so the bundle field is always present', () => {
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      env: {}
    })
    expect(info.backendCrashes).toEqual([])
  })

  it('carries the Preview watchdog decisions into the bundle (plan 216 D3)', () => {
    const decision = {
      at: '2026-11-03T14:51:40.000Z',
      watch: 'presenter' as const,
      decision: 'presenter-retired' as const,
      reason: 'Native preview presenting watchdog requested a clean presenter.',
      evidence: { driverKind: 'helper-process', hadDriver: true, fallbackWindowShown: true }
    }
    const info = buildRuntimeInfo({
      appVersion: '9.9.9-test',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      firstFrameDecisions: [decision],
      env: {}
    })
    expect(JSON.parse(JSON.stringify(info)).firstFrameDecisions).toEqual([decision])
    expect(
      buildRuntimeInfo({
        appVersion: '9.9.9-test',
        execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
        env: {}
      }).firstFrameDecisions
    ).toEqual([])
  })

  it('carries the updater status and its last lines into the bundle', () => {
    const updater = {
      status: { phase: 'error' as const, message: 'signature check timed out' },
      recentEvents: [
        { at: '2026-11-11T04:43:30.000Z', level: 'warn' as const, message: 'check failed' }
      ]
    }
    const base = { appVersion: '0.21.0', execPath: 'C:\\Videorc\\Videorc.exe', env: {} }
    expect(buildRuntimeInfo({ ...base, updater }).updater).toEqual(updater)
    expect(buildRuntimeInfo(base)).not.toHaveProperty('updater')
  })

  it('surfaces the running app version', () => {
    const info = buildRuntimeInfo({
      appVersion: '1.2.3',
      execPath: '/Applications/Videorc.app/Contents/MacOS/Videorc',
      platform: 'win32',
      arch: 'x64',
      osRelease: '10.0.22631',
      gpuInfo: {
        gpuDevice: [
          {
            vendorId: 4318,
            deviceId: 9348,
            active: true,
            vendorString: 'NVIDIA',
            deviceString: 'NVIDIA RTX'
          }
        ]
      },
      env: {}
    })

    expect(info.version).toBe('1.2.3')
    expect(info.platform).toBe('win32')
    expect(info.arch).toBe('x64')
    expect(info.osRelease).toBe('10.0.22631')
    expect(info.gpuDevices).toEqual([
      {
        vendorId: 4318,
        deviceId: 9348,
        active: true,
        vendor: 'NVIDIA',
        description: 'NVIDIA RTX'
      }
    ])
    expect(info.gpuFallback).toEqual({
      source: 'none',
      reason: null,
      crashCount: 0,
      updatedAt: null,
      retryScheduled: false,
      retryAttempts: 0
    })
  })

  it('carries the main window material and paint verdict only when given', () => {
    const base = { appVersion: '1.2.3', execPath: 'C:\\Videorc\\Videorc.exe', env: {} }
    expect(buildRuntimeInfo(base)).not.toHaveProperty('windowGlass')
    const windowGlass = {
      kind: 'solid',
      reason: 'paint-check-blank',
      paintCheck: 'blank',
      style: null,
      styleRequested: 'material'
    } as const
    expect(buildRuntimeInfo({ ...base, windowGlass }).windowGlass).toEqual(windowGlass)
  })

  it('names why global shortcuts cannot work only when main found a reason', () => {
    const base = { appVersion: '1.2.3', execPath: '/opt/Videorc/videorc', env: {} }
    expect(buildRuntimeInfo(base)).not.toHaveProperty('globalShortcutsUnavailable')
    expect(buildRuntimeInfo({ ...base, globalShortcutsUnavailable: null })).not.toHaveProperty(
      'globalShortcutsUnavailable'
    )
    expect(
      buildRuntimeInfo({ ...base, globalShortcutsUnavailable: 'No key grab here.' })
        .globalShortcutsUnavailable
    ).toBe('No key grab here.')
  })

  it('carries the Linux keyring only when main measured one (plan 257 S18)', () => {
    const base = { appVersion: '1.2.3', execPath: '/opt/Videorc/videorc', env: {} }
    expect(buildRuntimeInfo(base)).not.toHaveProperty('linuxKeyring')
    expect(buildRuntimeInfo({ ...base, linuxKeyring: null })).not.toHaveProperty('linuxKeyring')
    const keyring = { backend: 'basic_text', available: false, userPasswordStore: null }
    expect(buildRuntimeInfo({ ...base, linuxKeyring: keyring }).linuxKeyring).toEqual(keyring)
  })

  it('surfaces graphics fallback evidence and recovery state', () => {
    const info = buildRuntimeInfo({
      appVersion: '1.2.3',
      execPath: 'C:\\Program Files\\Videorc\\Videorc.exe',
      platform: 'win32',
      hardwareAccelerationDisabled: true,
      gpuFallback: {
        source: 'persisted',
        reason: 'gpu-process-crashes',
        crashCount: 2,
        updatedAt: '2026-07-20T00:00:00.000Z',
        retryScheduled: true,
        retryAttempts: 1
      },
      env: {}
    })

    expect(info).toMatchObject({
      hardwareAccelerationDisabled: true,
      gpuFallback: {
        source: 'persisted',
        reason: 'gpu-process-crashes',
        retryScheduled: true,
        retryAttempts: 1
      }
    })
  })

  it('drops malformed GPU entries from runtime diagnostics', () => {
    expect(
      normalizeRuntimeGpuDevices({
        gpuDevice: [
          null,
          {},
          {
            vendorId: '0x8086',
            deviceId: '0x9a49',
            active: false,
            deviceString: 'Intel Iris Xe'
          }
        ]
      })
    ).toEqual([
      {
        vendorId: '0x8086',
        deviceId: '0x9a49',
        active: false,
        description: 'Intel Iris Xe'
      }
    ])
  })

  it('supports permission shortcuts on macOS and Windows, rejects the rest', () => {
    expect(() => assertPermissionShortcutSupported('darwin')).not.toThrow()
    expect(() => assertPermissionShortcutSupported('win32')).not.toThrow()
    expect(() => assertPermissionShortcutSupported('linux')).toThrow(
      'Permission shortcuts are only available on macOS and Windows.'
    )
  })

  it('falls back to the privacy pane for unknown permission panes', () => {
    expect(permissionUrlForPane('camera', 'darwin')).toContain('Privacy_Camera')
    expect(permissionUrlForPane('unknown' as never, 'darwin')).toBe(
      permissionUrlForPane('privacy', 'darwin')
    )
  })

  it('maps panes to ms-settings URIs on Windows', () => {
    expect(permissionUrlForPane('camera', 'win32')).toBe('ms-settings:privacy-webcam')
    expect(permissionUrlForPane('microphone', 'win32')).toBe('ms-settings:privacy-microphone')
    // Windows has no per-app screen permission — screen-recording falls back
    // to the privacy hub rather than a dedicated pane.
    expect(permissionUrlForPane('screen-recording', 'win32')).toBe('ms-settings:privacy')
  })
})
