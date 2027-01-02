import assert from 'node:assert/strict'
import test from 'node:test'

import {
  assertBmpHeaders,
  assertNonblankBmp,
  assertWindowsGraphicsCaptureTexture,
  evaluateWindowsNativeScreenD3d11Diagnostics,
  formatWindowsD3d11MediaStageTimings,
  nativeWindowsCompositorUsesScreen,
  nativeWindowsScreenCandidates,
  nativeWindowsScreenRecordingActive,
  parseWindowsNativeScreenArgs,
  SCENE_BACKGROUND_STAGE_INSET,
  WINDOWS_NATIVE_SCREEN_STREAM_PRESETS,
  windowsNativeScreenOutputPlan,
  SCENE_EDIT_SCREEN_TRANSFORM,
  sceneEditFrameRegions,
  startFirstLiveWindowsScreen,
  requiredBmpPreviewAdvances,
  selectNativeWindowsScreen,
  windowsNativeScreenPerformanceBudgetContext,
  windowsNativeScreenRecordingArtifactGates,
  windowsNativeScreenRequiresFinalDiagnostics
} from './windows-native-screen-gates.mjs'

test('Windows Graphics Capture gate requires a live retained D3D11 texture', () => {
  const live = {
    state: 'live',
    framesCaptured: 2,
    actualWidth: 1920,
    actualHeight: 1080,
    d3d11TextureAvailable: true
  }

  assert.doesNotThrow(() => assertWindowsGraphicsCaptureTexture(live))
  assert.throws(
    () => assertWindowsGraphicsCaptureTexture({ ...live, d3d11TextureAvailable: false }),
    /did not retain/
  )
  assert.throws(
    () => assertWindowsGraphicsCaptureTexture({ ...live, framesCaptured: 0 }),
    /evidence is incomplete/
  )
})

test('native Windows screen arguments select D3D11 or natural fallback strictly', () => {
  assert.deepEqual(
    parseWindowsNativeScreenArgs(['--', '--d3d11', '--require-d3d11']),
    parseWindowsNativeScreenArgs(['--d3d11', '--require-d3d11'])
  )
  assert.deepEqual(parseWindowsNativeScreenArgs(['--d3d11', '--require-d3d11']), {
    d3d11: true,
    requireD3d11: true,
    expectFallback: null,
    background: false,
    sceneEdit: false,
    stream: null,
    streamPreset: null
  })
  assert.deepEqual(parseWindowsNativeScreenArgs(['--expect-fallback', 'natural']), {
    d3d11: false,
    requireD3d11: false,
    expectFallback: 'natural',
    background: false,
    sceneEdit: false,
    stream: null,
    streamPreset: null
  })
  assert.deepEqual(parseWindowsNativeScreenArgs(['--d3d11', '--require-d3d11', '--background']), {
    d3d11: true,
    requireD3d11: true,
    expectFallback: null,
    background: true,
    sceneEdit: false,
    stream: null,
    streamPreset: null
  })
  assert.deepEqual(
    parseWindowsNativeScreenArgs(['--d3d11', '--require-d3d11', '--scene-edit', '--background']),
    {
      d3d11: true,
      requireD3d11: true,
      expectFallback: null,
      background: true,
      sceneEdit: true,
      stream: null,
      streamPreset: null
    }
  )
  assert.throws(() => parseWindowsNativeScreenArgs(['--require-d3d11']), /requires --d3d11/)
  assert.throws(
    () =>
      parseWindowsNativeScreenArgs(['--d3d11', '--require-d3d11', '--expect-fallback', 'natural']),
    /cannot be combined/
  )
})

test('#173: --stream adds a split or stream-only loopback leg with a backend stream preset', () => {
  assert.deepEqual(parseWindowsNativeScreenArgs(['--stream', 'split']), {
    d3d11: false,
    requireD3d11: false,
    expectFallback: null,
    background: false,
    sceneEdit: false,
    stream: 'split',
    streamPreset: 'stream-safe-1080p30'
  })
  assert.equal(
    parseWindowsNativeScreenArgs([
      '--stream',
      'stream-only',
      '--stream-preset',
      'stream-youtube-4k30'
    ]).streamPreset,
    'stream-youtube-4k30'
  )
  assert.throws(() => parseWindowsNativeScreenArgs(['--stream', 'both']), /--stream must be/)
  assert.throws(
    () => parseWindowsNativeScreenArgs(['--stream-preset', 'stream-safe-1080p60']),
    /requires --stream/
  )
  assert.throws(
    () => parseWindowsNativeScreenArgs(['--stream', 'split', '--stream-preset', 'record-4k30']),
    /--stream-preset must be one of/
  )
})

test('#173: the output plan records, splits or streams only, with the preset as the stream profile', () => {
  const video = { preset: 'custom', width: 2560, height: 1440, fps: 60, bitrateKbps: 12000 }
  assert.deepEqual(windowsNativeScreenOutputPlan({ video }), {
    outputMode: 'record',
    recordEnabled: true,
    sessionVideo: video,
    streamVideo: null
  })
  const split = windowsNativeScreenOutputPlan({
    stream: 'split',
    streamPreset: 'stream-safe-1080p30',
    video
  })
  assert.equal(split.outputMode, 'record+stream')
  assert.equal(split.recordEnabled, true)
  assert.equal(split.sessionVideo, video)
  assert.deepEqual(split.streamVideo, WINDOWS_NATIVE_SCREEN_STREAM_PRESETS['stream-safe-1080p30'])
  const streamOnly = windowsNativeScreenOutputPlan({
    stream: 'stream-only',
    streamPreset: 'stream-youtube-4k30',
    video
  })
  assert.equal(streamOnly.outputMode, 'stream')
  assert.equal(streamOnly.recordEnabled, false)
  assert.deepEqual(streamOnly.sessionVideo, {
    preset: 'stream-youtube-4k30',
    width: 3840,
    height: 2160,
    fps: 30,
    bitrateKbps: 30000
  })
  assert.deepEqual(streamOnly.streamVideo, streamOnly.sessionVideo)
})

test('a scene-edit recording is judged outside and inside the moved screen, never across it', () => {
  const width = 640
  const height = 360
  const { uncovered, covered } = sceneEditFrameRegions(width, height)
  const box = {
    x0: SCENE_EDIT_SCREEN_TRANSFORM.x * width,
    y0: SCENE_EDIT_SCREEN_TRANSFORM.y * height,
    x1: (SCENE_EDIT_SCREEN_TRANSFORM.x + SCENE_EDIT_SCREEN_TRANSFORM.width) * width,
    y1: (SCENE_EDIT_SCREEN_TRANSFORM.y + SCENE_EDIT_SCREEN_TRANSFORM.height) * height
  }
  // The uncovered rectangle sits left of the screen's box, inside the frame.
  assert.ok(uncovered.x0 >= 0 && uncovered.y0 >= 0)
  assert.ok(uncovered.x1 < box.x0 && uncovered.y1 < height)
  assert.ok(uncovered.x1 - uncovered.x0 > width / 3)
  // The covered rectangle is the box, inset: inside the screen, inside the frame.
  assert.ok(covered.x0 > box.x0 && covered.x1 < box.x1 && covered.x1 < width)
  assert.ok(covered.y0 > box.y0 && covered.y1 < box.y1)
  assert.ok(covered.x1 > covered.x0 && covered.y1 > covered.y0)
  // Over a background the screen sits in the 10%-inset stage, as the backend
  // places it (scene_source_render_transform): x' = 0.1 + 0.8 * x.
  const staged = sceneEditFrameRegions(width, height, {
    stageInset: SCENE_BACKGROUND_STAGE_INSET
  })
  const stagedBox = { x0: 0.5 * width, y0: 0.3 * height, x1: 0.9 * width, y1: 0.7 * height }
  assert.ok(staged.covered.x0 > stagedBox.x0 && staged.covered.x1 < stagedBox.x1)
  assert.ok(staged.covered.y0 > stagedBox.y0 && staged.covered.y1 < stagedBox.y1)
  assert.ok(staged.uncovered.x1 < stagedBox.x0)
  // The transform is a real move: not the preset's full canvas.
  assert.notDeepEqual(
    { x: SCENE_EDIT_SCREEN_TRANSFORM.x, width: SCENE_EDIT_SCREEN_TRANSFORM.width },
    { x: 0, width: 1 }
  )
})

test('native Windows D3D11 diagnostics prove zero-copy output and named fallback', () => {
  const live = {
    windowsD3d11Media: {
      state: 'live',
      captureBackend: 'desktop-duplication',
      captureReadbackFrames: 0,
      compositorCpuFallbackFrames: 0,
      encoderSystemMemorySamples: 0,
      rawVideoCopiedFrames: 0,
      previewBmpRequests: 0,
      previewBmpBytes: 0,
      adapterMismatches: 0,
      textureImportFrames: 120,
      encoderGpuSamples: 118,
      fallbackReason: null
    }
  }
  assert.deepEqual(evaluateWindowsNativeScreenD3d11Diagnostics(live, { requireOutput: true }), [])

  const copied = structuredClone(live)
  copied.windowsD3d11Media.captureReadbackFrames = 1
  copied.windowsD3d11Media.previewBmpRequests = 2
  assert.deepEqual(evaluateWindowsNativeScreenD3d11Diagnostics(copied, { requireOutput: true }), [
    'captureReadbackFrames=1',
    'BMP=2 requests/0 bytes'
  ])

  assert.deepEqual(
    evaluateWindowsNativeScreenD3d11Diagnostics(
      {
        windowsD3d11Media: {
          state: 'fallback',
          captureBackend: 'legacy-ffmpeg',
          fallbackReason: 'required-fence-interface-unavailable'
        }
      },
      { expectFallback: 'natural' }
    ),
    []
  )
})

test('required D3D11 lanes fail closed on texture pool pressure', () => {
  const pressured = {
    windowsD3d11Media: {
      state: 'live',
      captureBackend: 'windows-graphics-capture',
      captureReadbackFrames: 0,
      compositorCpuFallbackFrames: 0,
      encoderSystemMemorySamples: 0,
      rawVideoCopiedFrames: 0,
      previewBmpRequests: 0,
      previewBmpBytes: 0,
      adapterMismatches: 0,
      texturePoolPressureEvents: 2,
      fallbackReason: null
    }
  }
  assert.deepEqual(evaluateWindowsNativeScreenD3d11Diagnostics(pressured), [])
  assert.deepEqual(
    evaluateWindowsNativeScreenD3d11Diagnostics(pressured, { requireZeroPoolPressure: true }),
    ['texturePoolPressureEvents=2']
  )
})

test('a pool pressure failure names the bucket, its holders and each role hold (#1042)', () => {
  const pressured = {
    windowsD3d11Media: {
      state: 'live',
      captureBackend: 'desktop-duplication',
      texturePoolPressureEvents: 2,
      texturePoolPressure: {
        bgraExhaustions: 0,
        nv12Exhaustions: 1,
        renderPressureSkips: 1,
        holders: {
          writing: 0,
          compositor: 0,
          preview: 0,
          record: 4,
          stream: 0,
          awaitingFence: 1
        },
        holds: {
          compositor: { releases: 120, meanMs: 16.4, maxMs: 40 },
          preview: { releases: 0 },
          record: { releases: 118, meanMs: 52.25, maxMs: 91.5 },
          stream: { releases: 0 }
        }
      }
    }
  }
  assert.deepEqual(
    evaluateWindowsNativeScreenD3d11Diagnostics(pressured, { requireZeroPoolPressure: true }),
    [
      'texturePoolPressureEvents=2 (bgra=0; nv12=1; renderSkips=1; holders record=4,awaitingFence=1; hold mean/max compositor 16.4/40.0ms, record 52.3/91.5ms)'
    ]
  )
})

test('native Windows screen requests final diagnostics only for diagnostics-gated lanes', () => {
  assert.equal(windowsNativeScreenRequiresFinalDiagnostics(), false)
  assert.equal(
    windowsNativeScreenRequiresFinalDiagnostics({
      requireEncodedBridge: false,
      d3d11: false,
      expectFallback: null
    }),
    false
  )
  assert.equal(windowsNativeScreenRequiresFinalDiagnostics({ requireEncodedBridge: true }), true)
  assert.equal(windowsNativeScreenRequiresFinalDiagnostics({ d3d11: true }), true)
  assert.equal(windowsNativeScreenRequiresFinalDiagnostics({ expectFallback: 'natural' }), true)
})

test('native Windows screen selection prefers DXGI and falls back to gdigrab', () => {
  const gdigrab = {
    id: 'screen:gdigrab:desktop',
    kind: 'screen',
    status: 'available'
  }
  const dxgi = {
    id: 'screen:dxgi:monitor:00112233445566778899aabbccddeeff',
    kind: 'screen',
    status: 'available'
  }
  assert.equal(selectNativeWindowsScreen([gdigrab, dxgi]), dxgi)
  assert.equal(selectNativeWindowsScreen([gdigrab]), gdigrab)
  assert.equal(selectNativeWindowsScreen([{ ...dxgi, status: 'unavailable' }]), null)
  assert.deepEqual(
    nativeWindowsScreenCandidates([dxgi]).map((device) => device.id),
    [dxgi.id, 'screen:gdigrab:desktop']
  )
  assert.deepEqual(nativeWindowsScreenCandidates([gdigrab]), [gdigrab])
})

const MONITOR = { id: 'screen:dxgi:monitor:one' }
const GDIGRAB = { id: 'screen:gdigrab:desktop' }

/** A backend whose starts and status reads answer from a script. */
function scriptedScreens({ starts, statuses = [] }) {
  const calls = []
  let clock = 0
  return {
    calls,
    options: {
      timeoutMs: 1_000,
      now: () => clock,
      sleep: async (ms) => {
        clock += ms
      },
      start: async ({ id }) => {
        calls.push(`start ${id}`)
        return starts[id]
      },
      readStatus: async () => (statuses.length > 1 ? statuses.shift() : statuses[0]),
      stop: async () => {
        calls.push('stop')
      }
    }
  }
}

test('a screen start the Studio replaced with its own is waited for, not given up', async () => {
  const starting = { state: 'starting', sourceId: MONITOR.id }
  const { calls, options } = scriptedScreens({
    starts: { [MONITOR.id]: starting },
    statuses: [starting, { state: 'live', sourceId: MONITOR.id }]
  })
  assert.deepEqual(await startFirstLiveWindowsScreen([MONITOR, GDIGRAB], options), {
    screen: MONITOR,
    failures: []
  })
  assert.deepEqual(calls, [`start ${MONITOR.id}`])
})

test('a screen that cannot start, or never leaves starting, gives way to the next', async () => {
  const live = { state: 'live', sourceId: GDIGRAB.id }
  for (const [answer, statuses] of [
    [{ state: 'failed', message: 'no duplication' }, []],
    [{ state: 'starting' }, [{ state: 'starting' }]],
    [{ state: 'starting' }, [{ state: 'failed' }]],
    [{ state: 'live', sourceId: 'screen:dxgi:monitor:two' }, []]
  ]) {
    const { calls, options } = scriptedScreens({
      starts: { [MONITOR.id]: answer, [GDIGRAB.id]: live },
      statuses
    })
    const { screen, failures } = await startFirstLiveWindowsScreen([MONITOR, GDIGRAB], options)
    assert.equal(screen, GDIGRAB)
    assert.equal(failures.length, 1)
    assert.match(failures[0], /^screen:dxgi:monitor:one: /)
    assert.deepEqual(calls, [`start ${MONITOR.id}`, 'stop', `start ${GDIGRAB.id}`])
  }
})

test('no screen that starts leaves every reason', async () => {
  const { options } = scriptedScreens({
    starts: { [MONITOR.id]: { state: 'failed', message: 'no duplication' } }
  })
  assert.deepEqual(await startFirstLiveWindowsScreen([MONITOR], options), {
    screen: null,
    failures: ['screen:dxgi:monitor:one: failed no duplication']
  })
})

test('BMP preview liveness threshold is relaxed only for the hosted software renderer', () => {
  assert.equal(requiredBmpPreviewAdvances({ detail: 'Microsoft Basic Render Driver' }), 3)
  assert.equal(requiredBmpPreviewAdvances({ detail: 'NVIDIA GeForce GTX 1650 SUPER' }), 5)
  assert.equal(requiredBmpPreviewAdvances({}), 5)
})

test('native screen artifact cadence tolerance is relaxed only for the hosted software renderer', () => {
  assert.deepEqual(
    windowsNativeScreenRecordingArtifactGates({ detail: 'Microsoft Basic Render Driver' }),
    {
      requireMotion: false,
      frameCountTolerance: 0.05,
      cadenceMismatchTolerancePct: 5
    }
  )
  assert.deepEqual(
    windowsNativeScreenRecordingArtifactGates({ detail: 'NVIDIA GeForce GTX 1650 SUPER' }),
    { requireMotion: false }
  )
})

test('native Windows budget context binds the actual packaged payload digest', () => {
  const timing = { warmupMs: 60_000, measurementMs: 600_000, intervalMs: 1_000 }
  assert.deepEqual(
    windowsNativeScreenPerformanceBudgetContext({
      metadata: {
        hardwareClass: 'win11-lab-a',
        profileClass: 'endurance',
        buildMode: 'packaged',
        operatingSystem: {
          platform: 'win32',
          arch: 'x64',
          release: '10.0.26100'
        },
        packagePayload: { sha256: 'a'.repeat(64) }
      },
      scenario: 'windows-proof-recording-1080p60',
      timing
    }),
    {
      scenario: 'windows-proof-recording-1080p60',
      hardwareClass: 'win11-lab-a',
      profileClass: 'endurance',
      buildMode: 'packaged',
      operatingSystem: {
        platform: 'win32',
        arch: 'x64',
        release: '10.0.26100'
      },
      timing,
      candidatePayloadSha256: 'a'.repeat(64)
    }
  )
})

test('native ScreenOnly recording proof joins recording, compositor, and source authority', () => {
  const sourceId = 'screen:gdigrab:desktop'
  const evidence = {
    diagnostics: {
      activeOutputMode: 'record',
      sourceRegistry: {
        entries: [{ key: { kind: 'screen', id: sourceId }, status: 'live', consumers: ['preview'] }]
      }
    },
    compositor: {
      state: 'live',
      sceneRevision: 42,
      frameSceneRevision: 42,
      sceneLayout: { layoutPreset: 'screen-only' },
      sceneSources: [
        {
          kind: 'screen',
          deviceId: sourceId,
          visible: true,
          state: 'referenced'
        }
      ],
      sources: [{ kind: 'screen', sourceId, state: 'live', sequence: 17 }]
    },
    recording: { state: 'recording' }
  }

  assert.equal(nativeWindowsScreenRecordingActive(evidence, sourceId), true)
  // #2974: given the started session, only that session's samples count.
  const ownSession = {
    ...evidence,
    diagnostics: { ...evidence.diagnostics, sessionId: 'session-b' },
    recording: { ...evidence.recording, sessionId: 'session-b' }
  }
  assert.equal(
    nativeWindowsScreenRecordingActive(ownSession, sourceId, { sessionId: 'session-b' }),
    true
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      { ...ownSession, diagnostics: { ...ownSession.diagnostics, sessionId: 'session-a' } },
      sourceId,
      { sessionId: 'session-b' }
    ),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      { ...ownSession, recording: { ...ownSession.recording, sessionId: 'session-a' } },
      sourceId,
      { sessionId: 'session-b' }
    ),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(evidence, sourceId, { sessionId: 'session-b' }),
    false
  )
  // #173: a session that streams is judged on its own output mode, in either
  // live state; a record-only run never accepts a streaming session.
  const streaming = {
    ...evidence,
    diagnostics: { ...evidence.diagnostics, activeOutputMode: 'stream' },
    recording: { state: 'streaming' }
  }
  assert.equal(
    nativeWindowsScreenRecordingActive(streaming, sourceId, { outputMode: 'stream' }),
    true
  )
  assert.equal(nativeWindowsScreenRecordingActive(streaming, sourceId), false)
  assert.equal(
    nativeWindowsScreenRecordingActive(evidence, sourceId, { outputMode: 'record+stream' }),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      { ...evidence, diagnostics: { ...evidence.diagnostics, activeOutputMode: 'record+stream' } },
      sourceId,
      { outputMode: 'record+stream' }
    ),
    true
  )
  assert.equal(nativeWindowsCompositorUsesScreen(evidence.compositor, sourceId), true)
  assert.equal(
    nativeWindowsScreenRecordingActive(
      {
        ...evidence,
        diagnostics: {
          ...evidence.diagnostics,
          windowsD3d11Media: {
            state: 'live',
            encoderGpuSamples: 1,
            encoderSystemMemorySamples: 0,
            rawVideoCopiedFrames: 0
          }
        },
        compositor: { state: 'idle' }
      },
      sourceId
    ),
    true
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      {
        ...evidence,
        compositor: {
          ...evidence.compositor,
          sceneSources: [
            {
              kind: 'screen',
              deviceId: 'screen:other',
              visible: true,
              state: 'referenced'
            }
          ]
        }
      },
      sourceId
    ),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      {
        ...evidence,
        diagnostics: {
          ...evidence.diagnostics,
          sourceRegistry: { entries: [] }
        }
      },
      sourceId
    ),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      {
        ...evidence,
        compositor: {
          ...evidence.compositor,
          sceneSources: evidence.compositor.sceneSources.map((source) => ({
            ...source,
            visible: false
          }))
        }
      },
      sourceId
    ),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive({ ...evidence, recording: { state: 'idle' } }, sourceId),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      {
        ...evidence,
        compositor: { ...evidence.compositor, sources: [] }
      },
      sourceId
    ),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      {
        ...evidence,
        compositor: { ...evidence.compositor, frameSceneRevision: 41 }
      },
      sourceId
    ),
    false
  )
  assert.equal(
    nativeWindowsScreenRecordingActive(
      {
        ...evidence,
        compositor: {
          ...evidence.compositor,
          activeScreenId: 'takeover-1',
          sceneSources: [
            ...evidence.compositor.sceneSources,
            { kind: 'screen-image', visible: true, state: 'live' }
          ]
        }
      },
      sourceId
    ),
    false
  )
})

test('BMP gate accepts generation-aware BGRA headers and visible decoded pixels', () => {
  const headers = bmpHeaders(2, 2)
  const bytes = bmp(2, 2, [
    [0, 0, 0, 255],
    [255, 0, 0, 255],
    [0, 255, 0, 255],
    [0, 0, 255, 255]
  ])

  assert.doesNotThrow(() => assertBmpHeaders(headers, 200))
  assert.doesNotThrow(() => assertNonblankBmp(bytes, headers))
  assert.doesNotThrow(() =>
    assertNonblankBmp(
      bmp(2, 2, [
        [0, 0, 0, 0],
        [255, 0, 0, 0],
        [0, 255, 0, 0],
        [0, 0, 255, 0]
      ]),
      headers
    )
  )
  assert.doesNotThrow(() =>
    assertBmpHeaders(
      {
        'x-videorc-frame-transport': 'latest-bgra-bmp',
        'x-videorc-frame-generation': 'run-a',
        'x-videorc-frame-sequence': '9'
      },
      204
    )
  )
})

test('BMP gate rejects missing metadata, transparent frames, and constant frames', () => {
  const headers = bmpHeaders(2, 2)
  assert.throws(
    () => assertBmpHeaders({ ...headers, 'x-videorc-frame-generation': '' }, 200),
    /cursor\/transport/
  )
  assert.throws(
    () => assertNonblankBmp(bmp(2, 2, Array(4).fill([0, 0, 0, 0])), headers),
    /blank\/constant/
  )
  assert.throws(
    () => assertNonblankBmp(bmp(2, 2, Array(4).fill([20, 20, 20, 255])), headers),
    /blank\/constant/
  )
})

function bmpHeaders(width, height) {
  return {
    'content-type': 'image/bmp',
    'x-videorc-frame-transport': 'latest-bgra-bmp',
    'x-videorc-frame-generation': 'run-a',
    'x-videorc-frame-sequence': '9',
    'x-videorc-frame-width': String(width),
    'x-videorc-frame-height': String(height),
    'x-videorc-frame-stride': String(width * 4),
    'x-videorc-pixel-format': 'bgra8'
  }
}

function bmp(width, height, pixels) {
  const pixelBytes = width * height * 4
  const bytes = Buffer.alloc(54 + pixelBytes)
  bytes.write('BM', 0, 'ascii')
  bytes.writeUInt32LE(bytes.length, 2)
  bytes.writeUInt32LE(54, 10)
  bytes.writeUInt32LE(40, 14)
  bytes.writeInt32LE(width, 18)
  bytes.writeInt32LE(-height, 22)
  bytes.writeUInt16LE(1, 26)
  bytes.writeUInt16LE(32, 28)
  for (let index = 0; index < pixels.length; index += 1) {
    const [b, g, r, a] = pixels[index]
    const offset = 54 + index * 4
    bytes[offset] = b
    bytes[offset + 1] = g
    bytes[offset + 2] = r
    bytes[offset + 3] = a
  }
  return bytes
}

test('the #1042 stage line names the slowest loop, compose and transform calls', () => {
  assert.equal(formatWindowsD3d11MediaStageTimings({}), null)
  assert.equal(formatWindowsD3d11MediaStageTimings(undefined), null)
  const stage = (maxMs) => ({ samples: 10, p95Ms: 1, maxMs })
  const line = formatWindowsD3d11MediaStageTimings({
    mediaStageTimings: {
      deviceLockWait: stage(96.5),
      encoderProcessInput: stage(118.2),
      encoderProcessOutput: stage(68.5),
      encoderQueueWait: { samples: 10, p95Ms: 9.5, maxMs: 66 },
      encoderInputHold: { samples: 10, p95Ms: 18, maxMs: 52 },
      encoderCreditRefusals: 3,
      encoderCapacityRefusals: 12,
      encoderMaxInFlight: 2,
      encoderDroppedInputs: 1,
      slowestLoop: {
        totalMs: 119.5,
        capturePollMs: 0.1,
        composeMs: 0,
        encoderSubmitMs: 118.9,
        previewPresentMs: 0,
        otherCommandMs: 0,
        commands: 2
      },
      slowestCompose: {
        totalMs: 101,
        deviceLockWaitMs: 96.5,
        cameraUploadMs: 2.5,
        encodedPassMs: 0.6,
        nv12PassMs: 0.4,
        fenceSignalMs: 0.1
      },
      gpu: { total: { p95Ms: 3.1, maxMs: 9 }, completionLatency: { p95Ms: 20, maxMs: 140 } }
    }
  })
  assert.match(line, /slowest loop 119\.5ms \(capture 0\.1, compose 0\.0, encoder hand-off 118\.9/)
  assert.match(line, /slowest compose 101\.0ms \(device lock wait 96\.5, camera upload 2\.5/)
  assert.match(
    line,
    /encoder worker: ProcessInput p95 1\.0\/max 118\.2ms, ProcessOutput max 68\.5ms/
  )
  assert.match(line, /queue wait p95 9\.5\/max 66\.0ms, input hold p95 18\.0\/max 52\.0ms/)
  assert.match(
    line,
    /3 without input credit, 12 at the in-flight cap \(max in flight 2\), 1 dropped on the worker/
  )
  assert.match(line, /GPU completion latency p95 20\.0\/max 140\.0ms/)
  const withoutGpu = formatWindowsD3d11MediaStageTimings({
    mediaStageTimings: { slowestLoop: {}, slowestCompose: {} }
  })
  assert.match(withoutGpu, /slowest loop n\/a/)
  assert.doesNotMatch(withoutGpu, /GPU/)
})
