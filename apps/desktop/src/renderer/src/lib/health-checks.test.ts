import { describe, expect, it } from 'vitest'

import type { DiagnosticStats, StreamTargetRuntime } from '@/lib/backend'

import {
  RECORDING_AT_RISK_ADVICE,
  cameraCheck,
  cameraLowFrameRateAdvice,
  cameraNoVideoAdvice,
  checkNeedsAttention,
  destinationsCheck,
  encoderCheck,
  fileRepairCheck,
  healthChecks,
  healthVerdict,
  logLevelLabel,
  logTruncationNote,
  memoryCheck,
  permissionWarnings,
  pipelineStageLabel,
  pipelineStateWords,
  previewCheck,
  previewPathCheck,
  previewSourceCheck,
  previewSpeedCheck,
  type PreviewSpeedInput,
  slowdownAdvice,
  slowdownCheck,
  sourcesCheck,
  type HealthCheck,
  type HealthChecksInput
} from './health-checks'

// Plan 174 S3.18 (I-4, I-25, V-7): Health's checks are words with a tone,
// transitional states are neutral, and one verdict leads the page.

const check = (id: HealthCheck['id'], label: string, tone: HealthCheck['tone']): HealthCheck => ({
  id,
  label,
  value: 'Value',
  tone
})

describe('healthVerdict', () => {
  it('says everything looks healthy when nothing is amber or red', () => {
    expect(
      healthVerdict({
        checks: [check('recording', 'Recording', 'good'), check('memory', 'Memory', 'neutral')]
      })
    ).toEqual({ variant: 'success', title: 'Everything looks healthy', description: null })
  })

  it('counts and names what needs attention, warnings first', () => {
    expect(
      healthVerdict({
        checks: [
          check('encoder', 'Encoder', 'warn'),
          check('rendering', 'Rendering', 'good'),
          check('destinations', 'Destinations', 'warn')
        ],
        warnings: ['Camera permission'],
        advice: 'Lower the bitrate.'
      })
    ).toEqual({
      variant: 'warning',
      title: '3 things need attention: Camera permission, Encoder, Destinations',
      description: 'Lower the bitrate.'
    })
  })

  it('agrees in the singular and turns red when a check is red', () => {
    expect(healthVerdict({ checks: [check('recording', 'Recording', 'error')] })).toMatchObject({
      variant: 'destructive',
      title: '1 thing needs attention: Recording'
    })
  })

  it('never lets a neutral, in-passing state count', () => {
    expect(checkNeedsAttention({ tone: 'neutral' })).toBe(false)
    expect(checkNeedsAttention({ tone: 'good' })).toBe(false)
    expect(checkNeedsAttention({ tone: 'warn' })).toBe(true)
    expect(checkNeedsAttention({ tone: 'error' })).toBe(true)
  })
})

describe('Health check words', () => {
  it('names the slowdown in words, measuring as neutral', () => {
    expect(slowdownCheck('audio')).toEqual({ value: 'Microphone', tone: 'warn' })
    expect(slowdownCheck('unknown')).toEqual({ value: 'Measuring…', tone: 'neutral' })
    expect(slowdownCheck('none')).toEqual({ value: 'None found', tone: 'good' })
    expect(slowdownAdvice('none')).toBeNull()
    expect(slowdownAdvice('encoder')).toContain('slower than real time')
    expect(RECORDING_AT_RISK_ADVICE).toContain('Technical details')
  })

  it('says dropped frames with a real plural', () => {
    const stats = { droppedFrames: 12 } as DiagnosticStats
    expect(encoderCheck(stats, null)).toEqual({ value: '12 dropped frames', tone: 'warn' })
    expect(encoderCheck({ droppedFrames: 1 } as DiagnosticStats, null).value).toBe(
      '1 dropped frame'
    )
    expect(encoderCheck({ droppedFrames: 0, encoderSpeed: 1 } as DiagnosticStats, null)).toEqual({
      value: '1.00×',
      tone: 'good'
    })
    expect(encoderCheck({ droppedFrames: 0 } as DiagnosticStats, null)).toEqual({
      value: 'Idle',
      tone: 'neutral'
    })
  })

  it('keeps transitional states neutral, not amber (I-4)', () => {
    expect(fileRepairCheck({ ffmpegMaintenanceRunning: true } as DiagnosticStats)).toEqual({
      value: 'Running',
      tone: 'neutral'
    })
    expect(previewCheck({ state: 'connecting' }, { state: 'live' }, { state: 'live' })).toEqual({
      value: 'Connecting…',
      tone: 'neutral'
    })
    expect(previewCheck({ state: 'unavailable' }, { state: 'live' }, { state: 'live' }).tone).toBe(
      'warn'
    )
    expect(previewSourceCheck('source-missing')).toEqual({ value: 'Not running', tone: 'neutral' })
    expect(previewSourceCheck('permission-needed')).toEqual({
      value: 'Needs permission',
      tone: 'error'
    })
    expect(pipelineStateWords('starting')).toEqual({ value: 'Starting…', tone: 'neutral' })
    expect(pipelineStateWords('finalizing')).toEqual({ value: 'Finishing…', tone: 'neutral' })
    expect(pipelineStateWords('failed')).toEqual({ value: 'Failed', tone: 'error' })
  })

  it('names a camera that is on but sends no video (plan 216 D2)', () => {
    // The streamer's bundle: Live, no frame ever, past the grace.
    const silent = { state: 'live' as const, noVideo: true }
    expect(cameraCheck(silent)).toEqual({ value: 'No video', tone: 'warn' })
    expect(cameraCheck({ state: 'live' })).toEqual(previewSourceCheck('live'))
    expect(cameraCheck({ state: 'starting', noVideo: true })).toEqual(
      previewSourceCheck('starting')
    )
    expect(cameraNoVideoAdvice(silent, 'MacBook Pro Camera')).toBe(
      "MacBook Pro Camera isn't sending video. Close other apps that use it, or choose another camera in Sources."
    )
    expect(cameraNoVideoAdvice(silent, undefined)).toMatch(/^Your camera isn't sending video\./)
    expect(cameraNoVideoAdvice({ state: 'live' }, 'MacBook Pro Camera')).toBeNull()
    const verdict = healthVerdict({
      checks: [{ id: 'camera', label: 'Camera', ...cameraCheck(silent) }],
      advice: cameraNoVideoAdvice(silent, 'MacBook Pro Camera')
    })
    expect(verdict.title).toBe('1 thing needs attention: Camera')
    expect(verdict.description).toContain("MacBook Pro Camera isn't sending video.")
  })

  it('names a live camera held under its rate (issue #1271)', () => {
    const live = { state: 'live' as const }
    const low = { fps: 15.08, expectedFps: 30 }
    expect(cameraCheck(live, low)).toEqual({ value: '15 of 30 fps', tone: 'warn' })
    expect(cameraCheck(live, null)).toEqual(previewSourceCheck('live'))
    // No video outranks slow, and a camera that isn't live isn't slow.
    expect(cameraCheck({ state: 'live', noVideo: true }, low)).toEqual({
      value: 'No video',
      tone: 'warn'
    })
    expect(cameraCheck({ state: 'starting' }, low)).toEqual(previewSourceCheck('starting'))
    expect(cameraLowFrameRateAdvice(live, low, 'Microsoft LifeCam HD-3000')).toBe(
      'Microsoft LifeCam HD-3000 is sending 15 of 30 fps. More light usually helps.'
    )
    expect(cameraLowFrameRateAdvice(live, null, 'Microsoft LifeCam HD-3000')).toBeNull()
    expect(cameraLowFrameRateAdvice({ state: 'live', noVideo: true }, low, 'Cam')).toBeNull()
    const verdict = healthVerdict({
      checks: [{ id: 'camera', label: 'Camera', ...cameraCheck(live, low) }],
      advice: cameraLowFrameRateAdvice(live, low, 'Microsoft LifeCam HD-3000')
    })
    expect(verdict.title).toBe('1 thing needs attention: Camera')
    expect(verdict.description).toContain('is sending 15 of 30 fps.')
  })

  it('counts destinations in glossary words', () => {
    const target = (state: StreamTargetRuntime['state']): StreamTargetRuntime => ({
      targetId: state,
      platform: 'youtube',
      label: state,
      state
    })
    expect(destinationsCheck([])).toEqual({ value: 'Idle', tone: 'neutral' })
    expect(destinationsCheck([target('live'), target('ready')])).toEqual({
      value: '1 of 2 on air',
      tone: 'good'
    })
    expect(destinationsCheck([target('connecting')])).toEqual({
      value: '1 connecting',
      tone: 'neutral'
    })
    expect(destinationsCheck([target('failed'), target('live')]).tone).toBe('warn')
  })

  it('names the preview path without jargon, and never calls the fallback window native', () => {
    expect(previewPathCheck('native-surface', 'cametal-layer', undefined, 'darwin')).toEqual({
      value: 'Native',
      tone: 'good'
    })
    expect(previewPathCheck('native-surface', 'none', undefined, 'darwin')).toEqual({
      value: 'Native, unconfirmed',
      tone: 'warn'
    })
    expect(
      previewPathCheck('electron-proof-surface', 'electron-browser-window', undefined, 'win32')
    ).toEqual({ value: 'Fallback window', tone: 'warn' })
    expect(previewPathCheck(undefined, undefined)).toEqual({ value: 'Off', tone: 'neutral' })
  })

  // Plan 257 S3: the proof surface is the Linux Preview path; it is healthy
  // there, but still never called native.
  it('names the Linux proof surface the app window, healthy and not native', () => {
    expect(
      previewPathCheck(
        'electron-proof-surface',
        'electron-browser-window',
        'proof-surface',
        'linux'
      )
    ).toEqual({ value: 'App window', tone: 'good' })
  })

  it('shows the placeholder for memory it could not read', () => {
    expect(memoryCheck(undefined)).toEqual({ value: '–', tone: 'neutral' })
    expect(memoryCheck(3 * 1024 * 1024 * 1024).tone).toBe('error')
  })

  it('names pipeline stages and log levels in words (V-7)', () => {
    expect(pipelineStageLabel('muxer')).toBe('File writer')
    expect(pipelineStageLabel('video-encoder')).toBe('Video encoder')
    expect(logLevelLabel('info')).toBe('Info')
    expect(logLevelLabel('warn')).toBe('Warning')
    expect(logLevelLabel('error')).toBe('Error')
    expect(logLevelLabel('debug-trace')).toBe('Debug trace')
  })

  it('says when a log was cut, and says nothing when it was not (I-25)', () => {
    expect(logTruncationNote(120, 342)).toBe('Showing the last 120 of 342 lines.')
    expect(logTruncationNote(40, 40)).toBeNull()
  })
})

describe('permissionWarnings', () => {
  it('asks once per permission, skips dismissed events and those with nothing to do', () => {
    const events = [
      { id: 'a', permissionPane: 'camera' as const, createdAt: '2026-10-11T10:00:00Z' },
      { id: 'b', permissionPane: 'camera' as const, createdAt: '2026-10-11T10:05:00Z' },
      { id: 'c', permissionPane: 'microphone' as const, createdAt: '2026-10-11T10:01:00Z' },
      { id: 'd', permissionPane: 'screen-recording' as const, createdAt: '2026-10-11T10:02:00Z' },
      { id: 'e', permissionPane: null, createdAt: '2026-10-11T10:03:00Z' }
    ]
    expect(
      permissionWarnings(events, (pane) => pane !== 'screen-recording', new Set(['c']))
    ).toEqual([{ pane: 'camera', eventIds: ['a', 'b'], createdAt: '2026-10-11T10:05:00Z' }])
  })
})

// #981: "Dropping frames" is present tense. It reads the drop window, never
// the run totals, so a static screen's idle frames and one old drop never
// keep Sources amber.
describe('sourcesCheck', () => {
  const healthy = {
    deviceDisconnected: false,
    duplicateCaptureSources: [],
    previewCameraDroppedFrames: 0,
    previewScreenDroppedFrames: 5_065,
    captureFps: 30,
    targetFps: 30
  } as unknown as DiagnosticStats

  it('is healthy on run totals alone', () => {
    expect(sourcesCheck(healthy, { capture: false })).toEqual({ value: 'Healthy', tone: 'good' })
  })

  it('says Dropping frames while the window says so', () => {
    expect(sourcesCheck(healthy, { capture: true })).toEqual({
      value: 'Dropping frames',
      tone: 'warn'
    })
  })

  it('keeps the device and duplicate-capture words ahead of drops', () => {
    expect(sourcesCheck({ ...healthy, deviceDisconnected: true }, { capture: true })).toEqual({
      value: 'Device disconnected',
      tone: 'error'
    })
    expect(
      sourcesCheck({ ...healthy, duplicateCaptureSources: ['Screen'] }, { capture: true })
    ).toEqual({ value: 'Captured twice', tone: 'warn' })
  })

  it('still says Capture slow from the frame rate', () => {
    expect(sourcesCheck({ ...healthy, captureFps: 20 }, { capture: false })).toEqual({
      value: 'Capture slow',
      tone: 'warn'
    })
  })
})

describe('healthChecks on Linux (plan 257 S18)', () => {
  const input = (platform: string): HealthChecksInput => ({
    diagnosticStats: {
      bottleneck: 'none',
      duplicateCaptureSources: []
    } as unknown as DiagnosticStats,
    expectsCamera: false,
    expectsScreen: false,
    nativePreviewSurfaceEnabled: false,
    platform,
    previewCameraStatus: { state: 'idle' } as unknown as HealthChecksInput['previewCameraStatus'],
    previewLiveStatus: { state: 'idle' } as unknown as HealthChecksInput['previewLiveStatus'],
    previewScreenStatus: { state: 'idle' } as unknown as HealthChecksInput['previewScreenStatus'],
    previewSurfaceStatus: {} as HealthChecksInput['previewSurfaceStatus'],
    recentStreamDrops: { capture: 0 } as unknown as HealthChecksInput['recentStreamDrops'],
    streamHealth: null,
    streamTargets: [],
    linuxDesktop: {
      keyring: { backend: 'basic_text', available: false, userPasswordStore: null },
      desktop: {
        secretService: 'missing',
        portal: { frontend: 'missing', backends: [] },
        groups: [{ name: 'video', exists: true, member: true, devices: 1, accessible: 1 }]
      }
    }
  })

  it('adds the keyring, groups and portal rows on Linux only, and the verdict counts them', () => {
    const linux = healthChecks(input('linux'))
    expect(linux.slice(-3).map(({ id, value, tone }) => ({ id, value, tone }))).toEqual([
      { id: 'keyring', value: 'Not found', tone: 'error' },
      { id: 'device-groups', value: 'In video', tone: 'good' },
      { id: 'screen-portal', value: 'Not installed', tone: 'error' }
    ])
    const verdict = healthVerdict({ checks: linux })
    expect(verdict.variant).toBe('destructive')
    expect(verdict.title).toContain('Keyring')
    expect(verdict.title).toContain('Screen portal')

    for (const platform of ['darwin', 'win32']) {
      const ids = healthChecks(input(platform)).map((row) => row.id)
      expect(ids).not.toContain('keyring')
      expect(ids).not.toContain('screen-portal')
    }
  })
})

// Plan 257 S3: the Linux Preview's speed is measured on the proof surface's
// own presented rate instead of being called a fallback.
// A still Preview repeats every picture, and one tick skipped at Record stays in
// the total of dropped ones: both used to say "App busy" until the Preview
// closed. Only pictures the app is late with count, per second.
describe('previewSpeedCheck on a still Mac Preview', () => {
  const speed = (stats: Partial<PreviewSpeedInput['diagnosticStats']>) =>
    previewSpeedCheck({
      diagnosticStats: {
        previewTransport: 'native-surface',
        previewSurfaceBacking: 'cametal-layer',
        previewTargetFps: 30,
        previewPresentFps: 30,
        previewRenderFrameTimeP95Ms: 34,
        previewRepeatedFrames: 52_200,
        previewDroppedFrames: 1,
        ...stats
      },
      expectsCamera: false,
      expectsScreen: true,
      nativePreviewSurfaceEnabled: true,
      platform: 'darwin',
      previewCameraStatus: { state: 'idle' },
      previewLiveStatus: { state: 'live' },
      previewScreenStatus: { state: 'live', sourceFps: 30 },
      previewSurfaceStatus: { source: 'screen', targetFps: 30 }
    } as unknown as PreviewSpeedInput)

  it('is smooth however many pictures it repeated or once dropped', () => {
    const smooth = { value: 'Smooth', tone: 'good' }
    expect(speed({})).toEqual(smooth)
    expect(speed({ previewLateFps: 0 })).toEqual(smooth)
    expect(speed({ previewLateFps: 2.5 })).toEqual(smooth)
  })

  it('still names a busy app', () => {
    const busy = { value: 'App busy', tone: 'warn' }
    expect(speed({ previewLateFps: 3.5 })).toEqual(busy)
    expect(speed({ previewCompositorFrameLag: 3 })).toEqual(busy)
    expect(speed({ previewInputToPresentLatencyP95Ms: 51 })).toEqual(busy)
  })
})

describe('previewSpeedCheck on the Linux proof surface', () => {
  function input(overrides: {
    proofSourceFps?: number
    cameraFps?: number
    firstFrameContract?: string
    liveState?: string
    platform?: string
  }): PreviewSpeedInput {
    return {
      diagnosticStats: {
        previewTransport: 'electron-proof-surface',
        previewSurfaceBacking: 'electron-browser-window',
        previewTargetFps: 30
      },
      expectsCamera: true,
      expectsScreen: false,
      nativePreviewSurfaceEnabled: true,
      platform: overrides.platform ?? 'linux',
      previewCameraStatus: { state: 'live', sourceFps: overrides.cameraFps ?? 30 },
      previewLiveStatus: { state: overrides.liveState ?? 'live' },
      previewScreenStatus: { state: 'idle' },
      previewSurfaceStatus: {
        source: 'camera',
        targetFps: 30,
        proofSourceFps: overrides.proofSourceFps,
        firstFrameContract: overrides.firstFrameContract ?? 'met',
        nativePreviewHostKind: 'proof-surface'
      }
    } as unknown as PreviewSpeedInput
  }

  it('is smooth when every layer keeps up with its source', () => {
    expect(previewSpeedCheck(input({ proofSourceFps: 29.5 }))).toEqual({
      value: 'Smooth',
      tone: 'good'
    })
  })

  it('names a layer that shows fewer frames than its source sends', () => {
    expect(previewSpeedCheck(input({ proofSourceFps: 22 }))).toEqual({
      value: 'Slow display',
      tone: 'warn'
    })
  })

  it('names a slow camera before the display', () => {
    expect(previewSpeedCheck(input({ proofSourceFps: 14.5, cameraFps: 15 }))).toEqual({
      value: 'Camera slow',
      tone: 'warn'
    })
  })

  it('measures the display against what the source sends, not the target', () => {
    expect(previewSpeedCheck(input({ proofSourceFps: 25.5, cameraFps: 28 }))).toEqual({
      value: 'Smooth',
      tone: 'good'
    })
  })

  it('does not judge a hidden Preview, which fetches no frames', () => {
    const hidden = input({ proofSourceFps: 0 })
    hidden.previewSurfaceStatus = { ...hidden.previewSurfaceStatus, framePollingSuppressed: true }
    expect(previewSpeedCheck(hidden)).toEqual({ value: 'Smooth', tone: 'good' })
  })

  it('calls a watchdog fallback a stalled picture', () => {
    expect(previewSpeedCheck(input({ proofSourceFps: 0, firstFrameContract: 'fallback' }))).toEqual(
      { value: 'Stalled', tone: 'warn' }
    )
  })

  it('keeps the Windows proof surface a named fallback', () => {
    expect(previewSpeedCheck(input({ proofSourceFps: 30, platform: 'win32' }))).toEqual({
      value: 'Fallback',
      tone: 'warn'
    })
  })
})
