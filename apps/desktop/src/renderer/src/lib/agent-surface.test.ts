import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { SoundboardStore } from '@/lib/soundboard-store'
import type { StreamTargetSettings } from '../../../shared/backend'
import { defaultCaptureConfig, defaultSettings } from './capture'
import { agentTool, validateAgentToolValue } from '../../../shared/agent-tools'
import { AgentSurfacePublisher, buildAgentSurface, type AgentSurfaceInput } from './agent-surface'

// Plan 209 S6: the Studio's projection for agents is an allowlist (D9): no
// token, key, server URL, account id or path ever crosses.

function target(overrides: Partial<StreamTargetSettings>): StreamTargetSettings {
  return {
    id: 'twitch-1',
    platform: 'twitch',
    label: 'Twitch',
    enabled: true,
    serverUrl: 'rtmp://live.twitch.tv/app',
    streamKey: 'live_123_secret_key',
    streamKeySecretRef: 'stream-key:twitch-1',
    streamKeyPresent: true,
    streamKeyHint: '••••1234',
    authMode: 'manual',
    accountId: 'account-secret-id',
    ...overrides
  } as StreamTargetSettings
}

function input(overrides: Partial<AgentSurfaceInput> = {}): AgentSurfaceInput {
  return {
    recordBlockedReason: null,
    liveStreamBlockedReason: 'Turn on a destination in Destinations.',
    layoutPreset: 'screen-camera',
    layoutPresets: ['screen-camera', 'screen-only'],
    activeSavedSceneId: 'scene-1',
    savedSceneModified: false,
    savedScenes: [{ id: 'scene-1', name: 'Coding' }],
    microphoneMuted: false,
    sources: { screenId: 'screen-1', microphoneId: 'mic-1', microphoneName: 'Old name' },
    devices: [
      { id: 'screen-1', name: 'Built-in Display', kind: 'screen', status: 'available' },
      { id: 'mic-1', name: 'MacBook Pro Microphone', kind: 'microphone', status: 'available' },
      {
        id: 'cam-1',
        name: 'FaceTime HD',
        kind: 'camera',
        status: 'permission-required',
        detail: 'Allow camera access in System Settings'
      },
      { id: 'system-audio', name: 'System audio', kind: 'system-audio', status: 'available' }
    ],
    systemAudioStatus: 'available',
    systemAudioShown: true,
    activeTakeoverId: 'brb',
    takeovers: [{ id: 'brb', name: 'BRB', imagePath: '/Users/me/Library/brb.png' } as never],
    background: {
      assetId: 'live-silk-satin',
      managedAssetPath: '/Users/me/Library/Application Support/Videorc/backgrounds/x.webp',
      fit: 'fill',
      scale: 1,
      offsetX: 0,
      offsetY: 0,
      blurPx: 0,
      dimPercent: 0,
      saturationPercent: 100,
      vignettePercent: 0,
      visibilityPercent: 20,
      live: { id: 'silk', look: 'satin', motion: 'normal' }
    } as never,
    captionsEnabled: true,
    captionsStatus: { state: 'listening' },
    cohostSettings: { enabled: true } as never,
    cohostState: { status: 'listening' } as never,
    streaming: {
      enabled: true,
      mode: 'multi',
      targets: [
        target({}),
        target({
          id: 'youtube-1',
          platform: 'youtube',
          label: 'YouTube',
          enabled: false,
          serverUrl: '',
          streamKey: '',
          streamKeySecretRef: undefined,
          streamKeyPresent: false
        })
      ],
      defaultOutputPreset: 'tutorial-1080p30',
      defaultBitrateKbps: 6000,
      enabledTargetIds: ['twitch-1']
    } as never,
    streamMetadataDraft: {
      title: 'Building an MCP live',
      description: '',
      defaultPrivacy: 'public',
      targetOverrides: [
        {
          platform: 'twitch',
          customize: false,
          title: '',
          description: '',
          privacy: 'public',
          twitchCategoryName: 'Software and Game Development'
        }
      ],
      updatedAt: '2026-10-27T10:00:00Z'
    } as never,
    windows: { notes: false, streamManager: true, preview: false },
    cloudAiConsent: false,
    ...overrides
  }
}

describe('buildAgentSurface', () => {
  it('projects the Studio for get_status and the list tools', () => {
    const surface = buildAgentSurface(input(), [{ id: 'airhorn', name: 'Airhorn', playing: true }])
    expect(surface.scene).toEqual({
      id: 'scene-1',
      name: 'Coding',
      kind: 'saved',
      modified: false
    })
    expect(surface.scenes).toEqual([
      {
        id: 'scene-1',
        name: 'Coding',
        position: 1,
        key: 'Ctrl+Alt+Shift+1',
        shows: 'No screen',
        onStream: true
      }
    ])
    expect(surface.microphone).toEqual({
      muted: false,
      name: 'MacBook Pro Microphone',
      syncOffsetMs: 0,
      syncOffsetUserSet: false
    })
    // Microphone sync, as the Sync slider shows it (owner request 12-16).
    expect(
      buildAgentSurface(
        input({ microphoneSyncOffsetMs: -120, microphoneSyncOffsetUserSet: true }),
        []
      ).microphone
    ).toMatchObject({ syncOffsetMs: -120, syncOffsetUserSet: true })
    expect(surface.systemAudio).toEqual({ on: true, available: true })
    expect(surface.takeoverId).toBe('brb')
    expect(surface.takeovers).toEqual([{ id: 'brb', name: 'BRB' }])
    expect(surface.sceneBackground).toEqual({ liveId: 'silk', look: 'satin' })
    expect(surface.captions).toEqual({ on: true, state: 'listening' })
    expect(surface.buddy).toEqual({ on: true, status: 'listening' })
    expect(surface.sources.devices.map((device) => device.kind)).toEqual([
      'screen',
      'microphone',
      'camera'
    ])
    expect(surface.sources.devices[2]).toEqual({
      id: 'cam-1',
      name: 'FaceTime HD',
      kind: 'camera',
      available: false
    })
    expect(surface.sources.chosen).toEqual({ screenId: 'screen-1', microphoneId: 'mic-1' })
    expect(surface.destinations).toEqual([
      {
        id: 'twitch-1',
        platform: 'twitch',
        label: 'Twitch',
        on: true,
        ready: true,
        title: 'Building an MCP live',
        category: 'Software and Game Development'
      },
      {
        id: 'youtube-1',
        platform: 'youtube',
        label: 'YouTube',
        on: false,
        ready: false,
        reason: 'Finish setting up YouTube in Destinations.',
        title: 'Building an MCP live'
      }
    ])
    expect(surface.liveBlockedReason).toBe('Turn on a destination in Destinations.')
    expect(surface).not.toHaveProperty('recordBlockedReason')
    // Plan 209 S15: Clean cut needs the streamer's own Cloud AI consent.
    expect(surface.cloudAiConsent).toBe(false)
    expect(buildAgentSurface(input({ cloudAiConsent: true }), []).cloudAiConsent).toBe(true)
  })

  it('lists only scenes in order with their keys, screen words and on-stream mark (D14)', () => {
    const surface = buildAgentSurface(
      input({
        activeSavedSceneId: 'pause',
        globalShortcuts: defaultSettings.globalShortcuts,
        platform: 'darwin',
        savedScenes: [
          {
            id: 'figma',
            name: 'Figma',
            visual: {
              layout: defaultCaptureConfig.layout,
              sources: { app: { bundleId: 'com.figma', name: 'Figma', follows: true } },
              background: null
            }
          },
          {
            id: 'pause',
            name: 'Break',
            visual: {
              layout: { ...defaultCaptureConfig.layout, layoutPreset: 'camera-only' },
              sources: { captureOff: true },
              background: null
            }
          }
        ]
      }),
      []
    )
    expect(surface.scenes).toEqual([
      {
        id: 'figma',
        name: 'Figma',
        position: 1,
        key: '⌃⌥1',
        shows: 'Figma · front window',
        onStream: false
      },
      { id: 'pause', name: 'Break', position: 2, key: '⌃⌥2', shows: 'No screen', onStream: true }
    ])
    expect(
      validateAgentToolValue(
        agentTool('list_scenes')!.outputSchema!,
        { scenes: surface.scenes },
        'result'
      )
    ).toBeNull()
  })

  it('names the saved scene when one is active, and says a picture background is a picture', () => {
    const surface = buildAgentSurface(
      input({
        activeSavedSceneId: 'scene-1',
        savedSceneModified: true,
        background: { assetId: 'beach', managedAssetPath: '/x/beach.png' } as never
      }),
      []
    )
    expect(surface.scene).toEqual({ id: 'scene-1', name: 'Coding', kind: 'saved', modified: true })
    expect(surface.sceneBackground).toEqual({ picture: true })
  })

  it('never names a key `background`, which the backend reads as a managed picture', () => {
    // The backend resolves every `background` object in a renderer's params
    // as a picture with an `assetId`, and refuses the call without one: a
    // live or picture background froze the agents' view (plan 209 S16).
    const named = (value: unknown): boolean =>
      Array.isArray(value)
        ? value.some(named)
        : value !== null && typeof value === 'object'
          ? Object.entries(value).some(([key, child]) => key === 'background' || named(child))
          : false
    const live = buildAgentSurface(input(), [])
    const picture = buildAgentSurface(
      input({ background: { assetId: 'beach', managedAssetPath: '/x/beach.png' } as never }),
      []
    )
    expect(live.sceneBackground).toEqual({ liveId: 'silk', look: 'satin' })
    expect(picture.sceneBackground).toEqual({ picture: true })
    expect(named(live)).toBe(false)
    expect(named(picture)).toBe(false)
  })

  it('never carries a key, a server URL, an account id, a path or a device detail (D9)', () => {
    const wire = JSON.stringify(buildAgentSurface(input(), []))
    for (const secret of [
      'live_123_secret_key',
      'stream-key:twitch-1',
      'rtmp://',
      '••••1234',
      'account-secret-id',
      '/Users/me',
      'managedAssetPath',
      'assetId',
      'System Settings',
      'Old name'
    ]) {
      expect(wire, secret).not.toContain(secret)
    }
  })
})

describe('AgentSurfacePublisher', () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  function store(): SoundboardStore {
    return {
      getSnapshot: () => ({ board: null, voices: [], hidden: new Set() }),
      subscribe: () => () => undefined
    } as unknown as SoundboardStore
  }

  it('publishes only while Agents is on, deduped, and again after a reconnect', async () => {
    const request = vi.fn(async () => ({ ok: true }) as never)
    const publisher = new AgentSurfacePublisher(store())
    publisher.attach({ request })
    publisher.markConnected()
    publisher.sync(input())
    await vi.advanceTimersByTimeAsync(500)
    expect(request).not.toHaveBeenCalled()

    publisher.setEnabled(true)
    await vi.advanceTimersByTimeAsync(10)
    expect(request).toHaveBeenCalledTimes(1)
    expect(request).toHaveBeenCalledWith('agent.surface.publish', {
      surface: expect.objectContaining({ version: 1 })
    })

    publisher.sync(input())
    await vi.advanceTimersByTimeAsync(500)
    expect(request).toHaveBeenCalledTimes(1)

    publisher.sync(input({ microphoneMuted: true }))
    await vi.advanceTimersByTimeAsync(500)
    expect(request).toHaveBeenCalledTimes(2)

    publisher.markConnected()
    await vi.advanceTimersByTimeAsync(10)
    expect(request).toHaveBeenCalledTimes(3)

    publisher.setEnabled(false)
    publisher.sync(input({ microphoneMuted: false }))
    await vi.advanceTimersByTimeAsync(500)
    expect(request).toHaveBeenCalledTimes(3)
    publisher.detach()
  })

  it('never records an older in-flight publish as what the backend holds (issue #1068)', async () => {
    const resolvers: Array<() => void> = []
    const request = vi.fn(
      () => new Promise<never>((resolve) => resolvers.push(() => resolve({ ok: true } as never)))
    )
    const publisher = new AgentSurfacePublisher(store())
    publisher.attach({ request })
    publisher.setEnabled(true)
    publisher.markConnected()
    publisher.sync(input())
    await vi.advanceTimersByTimeAsync(200)
    expect(request).toHaveBeenCalledTimes(1)
    // A change while the first publish is in flight sends a second one.
    publisher.sync(input({ microphoneMuted: true }))
    await vi.advanceTimersByTimeAsync(200)
    expect(request).toHaveBeenCalledTimes(2)
    // The older publish resolves after the newer was sent: the backend
    // keeps the newer, so flipping back to the older state must publish.
    resolvers[0]?.()
    await vi.advanceTimersByTimeAsync(0)
    publisher.sync(input())
    resolvers[1]?.()
    await vi.advanceTimersByTimeAsync(200)
    expect(request).toHaveBeenCalledTimes(3)
    // The newest resolve records its body: the same state is deduped.
    resolvers[2]?.()
    await vi.advanceTimersByTimeAsync(0)
    publisher.sync(input())
    await vi.advanceTimersByTimeAsync(200)
    expect(request).toHaveBeenCalledTimes(3)
    publisher.detach()
  })

  it('also publishes while Sidekick may use the tools, Agents off (plan 209 S19)', async () => {
    const request = vi.fn(async () => ({ ok: true }) as never)
    const publisher = new AgentSurfacePublisher(store())
    publisher.attach({ request })
    publisher.markConnected()
    publisher.sync(input({ buddyCanAct: false }))
    await vi.advanceTimersByTimeAsync(500)
    expect(request).not.toHaveBeenCalled()

    // Premium arrives: the planner's names are published at once.
    publisher.sync(input({ buddyCanAct: true }))
    await vi.advanceTimersByTimeAsync(10)
    expect(request).toHaveBeenCalledTimes(1)

    // The projection itself never carries the flag.
    const published = (request.mock.calls[0] as unknown[])[1] as { surface: object }
    expect(published.surface).not.toHaveProperty('buddyCanAct')

    publisher.sync(input({ buddyCanAct: false, microphoneMuted: true }))
    await vi.advanceTimersByTimeAsync(500)
    expect(request).toHaveBeenCalledTimes(1)
    publisher.detach()
  })
})

it('projects only confirmed room media fields and no publisher credentials', () => {
  const roomMedia = {
    showId: 'show-1',
    confirmed: true,
    microphoneMuted: true,
    cameraOff: true,
    microphoneAvailable: true,
    token: 'private-token'
  }
  const projected = buildAgentSurface(input({ roomMedia }), [])
  expect(projected.roomMedia).toEqual({
    showId: 'show-1',
    confirmed: true,
    microphoneMuted: true,
    cameraOff: true,
    microphoneAvailable: true
  })
  expect(JSON.stringify(projected)).not.toContain('private-token')
})

// Plan 249 S6: the room's program reaches agents by allowlist, only with a
// room, and always labelled as not encoded output.
describe('the room program projection (plan 249 S6)', () => {
  const program = {
    source: 'program-page-report',
    encodedOutput: false as const,
    stage: 'applied' as const,
    ageSeconds: 2,
    layout: 'side-by-side' as const,
    screenShared: false,
    tiles: [
      { kind: 'person' as const, role: 'host' as const, rect: { x: 0, y: 0, w: 0.5, h: 0.5 } }
    ]
  }
  const roomMedia = {
    showId: 'sh_talk',
    confirmed: true,
    microphoneMuted: false,
    cameraOff: false,
    microphoneAvailable: true
  }

  it('is published only while a room is open', () => {
    expect(buildAgentSurface(input(), [], program).roomProgram).toBeUndefined()
    expect(buildAgentSurface(input({ roomMedia }), [], program).roomProgram).toEqual(program)
  })

  it('copies field by field: nothing extra rides along', () => {
    const leaky = { ...program, identity: 'host:sh_secret', encodedOutput: true } as never
    const surface = buildAgentSurface(input({ roomMedia }), [], leaky)
    expect(JSON.stringify(surface.roomProgram)).not.toContain('sh_secret')
    expect(surface.roomProgram?.encodedOutput).toBe(false)
  })
})
