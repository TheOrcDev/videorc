// The Studio's projection for agents (plan 209 S6): what `get_status` and the
// `list_*` tools read about the renderer-owned truth (the scene, the
// microphone, System audio, takeovers, sounds, sources, destinations),
// published through `agent.surface.publish` and merged by the backend with
// its own truth (agent_look.rs).
//
// Built by ALLOWLIST, field by field, like the remote surface: never a token,
// a key, a server URL, an account id or a file path (D9). Device and scene
// names are the streamer's own words on this computer; the Library tools are
// the only ones that return paths, and they read the backend.
//
// Published only while Agents is on, or (plan 209 S19) while Buddy may use
// the tools (Premium): Buddy's planner reads the scene and destination names
// from it. Nothing crosses for a streamer who has neither. Deliberately not a React effect: the Studio's render
// body hands the publisher its latest inputs (`sync`), and the publisher
// builds, dedupes, debounces, republishes on reconnect and retries on its own
// timeline, like `RemoteSurfacePublisher`.

import type { DeviceList, LayoutPreset } from '@/lib/backend'
import { isStreamTargetStartReady } from '@/lib/capture'
import { layoutShowsScreen, showsFromSources } from '@/lib/scenes'
import { showsWords } from '@/lib/scene-section'
import { sceneShortcutBindings } from '@/lib/scene-shortcuts'
import { acceleratorLabel } from '@/lib/accelerator'
import type { GlobalShortcutsConfig } from '@/lib/backend'
import type { SceneVisual } from '@/lib/scene-presets'
import { destinationLabel } from '@/lib/platform-copy'
import { soundboard, type SoundboardStore } from '@/lib/soundboard-store'
import { agentRoomProgram, subscribeAgentRoomProgram } from '@/lib/agent-room-program'
import type { AgentRoomProgram } from '@/lib/talk-show-managed'
import type {
  CaptionsStatus,
  CohostSettings,
  CohostState,
  DeviceStatus,
  EffectiveSceneBackground,
  SourceSelection,
  StreamMetadataDraft,
  StreamingSettings
} from '../../../shared/backend'

export interface AgentSurfaceScene {
  id: string
  name: string
  kind: 'saved' | 'layout'
}

export interface AgentSurfaceDestination {
  id: string
  platform: string
  label: string
  on: boolean
  ready: boolean
  reason?: string
  title?: string
  category?: string
}

export interface AgentSurface {
  version: 1
  roomMedia?: {
    showId: string
    confirmed: boolean
    microphoneMuted: boolean | null
    cameraOff: boolean | null
    microphoneAvailable: boolean
  }
  /** Plan 249 S6: the cloud room's program as the program page reports it,
   * redrawn with the shared geometry. Roles, never identities or names. Not
   * encoded output (`encodedOutput: false`). */
  roomProgram?: AgentRoomProgram
  recordBlockedReason?: string
  liveBlockedReason?: string
  scene: AgentSurfaceScene & { modified: boolean }
  scenes: {
    id: string
    name: string
    position: number
    key: string
    shows: string
    onStream: boolean
  }[]
  microphone: {
    muted: boolean
    name?: string
    confirmed?: boolean
    /** Microphone sync in ms (positive delays the microphone), as the slider
     * shows it; it applies from the next recording or stream. */
    syncOffsetMs: number
    /** The streamer or an agent chose that offset (false: the default). */
    syncOffsetUserSet: boolean
  }
  systemAudio: { on: boolean; available: boolean }
  takeoverId?: string
  takeovers: { id: string; name: string }[]
  sounds: { id: string; name: string; playing: boolean }[]
  /** A live background by its catalog id and look; a picture says only that.
   * Never named `background`: the backend resolves every `background` object
   * in a renderer's params as a managed picture (`assetId`), so a surface
   * with one was refused and the agents' view froze (plan 209 S16). */
  sceneBackground?: { liveId: string; look: string } | { picture: true }
  captions: { on: boolean; state: string }
  buddy: { on: boolean; status?: string }
  sources: {
    devices: { id: string; name: string; kind: string; available: boolean }[]
    chosen: { screenId?: string; windowId?: string; cameraId?: string; microphoneId?: string }
  }
  destinations: AgentSurfaceDestination[]
  windows: { notes: boolean; streamManager: boolean; preview: boolean }
  /** The streamer allowed Cloud AI (plan 209 S15: `start_clean_cut` needs it). */
  cloudAiConsent: boolean
}

/** What the Studio hands over each render: references, built lazily. */
export interface AgentSurfaceInput {
  recordBlockedReason: string | null
  liveStreamBlockedReason: string | null
  layoutPreset: LayoutPreset
  layoutPresets: readonly LayoutPreset[]
  activeSavedSceneId: string | null
  savedSceneModified: boolean
  savedScenes: readonly { id: string; name: string; visual?: SceneVisual }[]
  globalShortcuts?: GlobalShortcutsConfig
  platform?: string
  roomMedia?: AgentSurface['roomMedia']
  microphoneConfirmed?: boolean
  microphoneMuted: boolean
  /** Microphone sync (`captureConfig.audio`); the default when left out. */
  microphoneSyncOffsetMs?: number
  microphoneSyncOffsetUserSet?: boolean
  sources: SourceSelection
  devices: DeviceList['devices']
  systemAudioStatus: DeviceStatus | undefined
  systemAudioShown: boolean
  activeTakeoverId: string | null
  takeovers: readonly { id: string; name: string }[]
  background: EffectiveSceneBackground | undefined
  captionsEnabled: boolean
  captionsStatus: CaptionsStatus
  cohostSettings: CohostSettings | null
  cohostState: CohostState | null
  streaming: StreamingSettings
  streamMetadataDraft: StreamMetadataDraft | null
  windows: { notes: boolean; streamManager: boolean; preview: boolean }
  /** The renderer-local Cloud AI consent. */
  cloudAiConsent: boolean
  /** Plan 209 S19: Buddy may use the tools (Premium), so its planner reads
   * the projection too, Agents on or not. */
  buddyCanAct?: boolean
}

const CAPTIONS_RUNNING = new Set(['starting', 'listening', 'reconnecting', 'degraded'])

function present(text: string | null | undefined): string | undefined {
  const trimmed = text?.trim()
  return trimmed ? trimmed : undefined
}

function destinationProjection(
  streaming: StreamingSettings,
  draft: StreamMetadataDraft | null
): AgentSurfaceDestination[] {
  return streaming.targets.map((target) => {
    const label = destinationLabel(target.label)
    const ready = isStreamTargetStartReady(target)
    const override = draft?.targetOverrides.find((entry) => entry.platform === target.platform)
    const title = present(override?.customize ? override.title : draft?.title)
    const category = present(
      override?.twitchCategoryName ?? override?.kickCategoryName ?? override?.xCategoryName
    )
    return {
      id: target.id,
      platform: target.platform,
      label,
      on: target.enabled,
      ready,
      ...(ready ? {} : { reason: `Finish setting up ${label} in Destinations.` }),
      ...(title ? { title } : {}),
      ...(category ? { category } : {})
    }
  })
}

/** The allowlisted projection. Pure, so the leak rules are tested in node. */
export function buildAgentSurface(
  input: AgentSurfaceInput,
  playingSounds: readonly { id: string; name: string; playing: boolean }[],
  roomProgram?: AgentRoomProgram
): AgentSurface {
  const scenes = input.savedScenes.map(({ id, name, visual }, index) => ({
    id,
    name,
    position: index + 1,
    key: sceneShortcutBindings(id, index + 1, input.globalShortcuts ?? {}, input.platform)
      .map(({ accelerator }) => acceleratorLabel(accelerator, input.platform))
      .join(' / '),
    shows:
      visual && layoutShowsScreen(visual.layout)
        ? showsWords(showsFromSources(visual.sources))
        : 'No screen',
    onStream: id === input.activeSavedSceneId
  }))
  const active = scenes.find((scene) => scene.onStream)
  const scene = {
    id: active?.id ?? input.activeSavedSceneId ?? '',
    name: active?.name ?? '',
    kind: 'saved' as const,
    modified: input.savedSceneModified
  }
  const microphoneName = present(
    input.devices.find((device) => device.id === input.sources.microphoneId)?.name ??
      input.sources.microphoneName
  )
  const systemAudioAvailable = input.systemAudioStatus === 'available'
  const live = input.background?.live
  const devices = input.devices
    .filter((device) => device.kind !== 'system-audio')
    .map((device) => ({
      id: device.id,
      name: device.name,
      kind: device.kind,
      available: device.status === 'available'
    }))
  const chosen = {
    ...(input.sources.screenId ? { screenId: input.sources.screenId } : {}),
    ...(input.sources.windowId ? { windowId: input.sources.windowId } : {}),
    ...(input.sources.cameraId ? { cameraId: input.sources.cameraId } : {}),
    ...(input.sources.microphoneId ? { microphoneId: input.sources.microphoneId } : {})
  }
  const recordBlockedReason = present(input.recordBlockedReason)
  const liveBlockedReason = present(input.liveStreamBlockedReason)
  return {
    version: 1,
    ...(input.roomMedia
      ? {
          roomMedia: {
            showId: input.roomMedia.showId,
            confirmed: input.roomMedia.confirmed,
            microphoneMuted: input.roomMedia.microphoneMuted,
            cameraOff: input.roomMedia.cameraOff,
            microphoneAvailable: input.roomMedia.microphoneAvailable
          }
        }
      : {}),
    // Field by field: what an agent may know about the room's picture.
    ...(input.roomMedia && roomProgram
      ? {
          roomProgram: {
            source: roomProgram.source,
            encodedOutput: false as const,
            stage: roomProgram.stage,
            ageSeconds: roomProgram.ageSeconds,
            layout: roomProgram.layout,
            screenShared: roomProgram.screenShared,
            tiles: roomProgram.tiles.map(({ kind, role, rect }) => ({
              kind,
              role,
              rect: { x: rect.x, y: rect.y, w: rect.w, h: rect.h }
            }))
          }
        }
      : {}),
    ...(recordBlockedReason ? { recordBlockedReason } : {}),
    ...(liveBlockedReason ? { liveBlockedReason } : {}),
    scene,
    scenes,
    microphone: {
      muted: input.microphoneMuted,
      ...(input.microphoneConfirmed !== undefined ? { confirmed: input.microphoneConfirmed } : {}),
      ...(microphoneName ? { name: microphoneName } : {}),
      syncOffsetMs: input.microphoneSyncOffsetMs ?? 0,
      syncOffsetUserSet: input.microphoneSyncOffsetUserSet ?? false
    },
    systemAudio: {
      on: systemAudioAvailable && input.systemAudioShown,
      available: systemAudioAvailable
    },
    ...(input.activeTakeoverId ? { takeoverId: input.activeTakeoverId } : {}),
    takeovers: input.takeovers.map(({ id, name }) => ({ id, name })),
    sounds: playingSounds.map(({ id, name, playing }) => ({ id, name, playing })),
    ...(live
      ? { sceneBackground: { liveId: live.id, look: live.look } }
      : input.background
        ? { sceneBackground: { picture: true as const } }
        : {}),
    captions: {
      on: input.captionsEnabled && CAPTIONS_RUNNING.has(input.captionsStatus.state),
      state: input.captionsStatus.state
    },
    buddy: {
      on: input.cohostSettings?.enabled === true,
      ...(input.cohostState?.status ? { status: input.cohostState.status } : {})
    },
    sources: { devices, chosen },
    destinations: destinationProjection(input.streaming, input.streamMetadataDraft),
    windows: { ...input.windows },
    cloudAiConsent: input.cloudAiConsent
  }
}

/** The board as agents see it: board order, without a sound waiting for its Undo. */
function soundsFrom(store: SoundboardStore): { id: string; name: string; playing: boolean }[] {
  const snapshot = store.getSnapshot()
  const playing = new Set(snapshot.voices.map((voice) => voice.soundId))
  return (snapshot.board?.sounds ?? [])
    .filter((sound) => !snapshot.hidden.has(sound.id))
    .map(({ id, name }) => ({ id, name, playing: playing.has(id) }))
}

interface AgentSurfaceClient {
  request<T>(method: string, params?: unknown): Promise<T>
}

/** Coalesce render bursts; an agent polls far slower than this. */
const PUBLISH_DEBOUNCE_MS = 150
const PUBLISH_RETRY_DELAYS_MS = [1000, 2000, 4000]

export class AgentSurfacePublisher {
  private client: AgentSurfaceClient | null = null
  private connected = false
  private agentsEnabled = false
  private latest: AgentSurfaceInput | null = null
  private lastPublishedBody: string | null = null
  private timer: ReturnType<typeof setTimeout> | null = null
  private retryAttempt = 0
  /** Counts publishes as they are sent; only the newest records its body. */
  private publishSeq = 0
  private offSounds: (() => void) | null = null
  private offRoomProgram: (() => void) | null = null

  constructor(private readonly sounds: SoundboardStore = soundboard) {}

  attach(client: AgentSurfaceClient): void {
    this.client = client
    this.connected = false
    this.offSounds?.()
    // A sound starting or stopping changes the projection, not the Studio's inputs.
    this.offSounds = this.sounds.subscribe(() => this.schedule(PUBLISH_DEBOUNCE_MS))
    // The room's program changes with the page's reports, not the Studio's inputs.
    this.offRoomProgram?.()
    this.offRoomProgram = subscribeAgentRoomProgram(() => this.schedule(PUBLISH_DEBOUNCE_MS))
  }

  /** The socket is live: the backend's slate is blank, so republish. */
  markConnected(): void {
    this.connected = true
    this.lastPublishedBody = null
    this.retryAttempt = 0
    this.schedule(0)
  }

  /** Published while Agents is on or Buddy may act (`buddyCanAct`). */
  private get enabled(): boolean {
    return this.agentsEnabled || this.latest?.buddyCanAct === true
  }

  /** Agents on or off (`agents.status`). Off publishes nothing (unless Buddy
   * may act); turning it on publishes now. */
  setEnabled(enabled: boolean): void {
    if (enabled === this.agentsEnabled) return
    const was = this.enabled
    this.agentsEnabled = enabled
    if (!was && this.enabled) {
      this.lastPublishedBody = null
      this.schedule(0)
    }
  }

  detach(): void {
    this.offSounds?.()
    this.offSounds = null
    this.offRoomProgram?.()
    this.offRoomProgram = null
    this.client = null
    this.connected = false
    this.lastPublishedBody = null
    this.retryAttempt = 0
    if (this.timer) {
      clearTimeout(this.timer)
      this.timer = null
    }
  }

  /** Record the Studio's latest inputs; safe from a render body (no work, one timer). */
  sync(input: AgentSurfaceInput): void {
    const was = this.enabled
    this.latest = input
    if (!this.enabled || !this.connected) return
    if (was) {
      this.schedule(PUBLISH_DEBOUNCE_MS)
    } else {
      // Buddy just became able to act: publish now, like turning Agents on.
      this.lastPublishedBody = null
      this.schedule(0)
    }
  }

  private schedule(delayMs: number): void {
    if (this.timer) return
    this.timer = setTimeout(() => {
      this.timer = null
      void this.flush()
    }, delayMs)
  }

  private async flush(): Promise<void> {
    const { client, latest } = this
    if (!client || !this.connected || !this.enabled || !latest) return
    const surface = buildAgentSurface(latest, soundsFrom(this.sounds), agentRoomProgram())
    const body = JSON.stringify(surface)
    if (body === this.lastPublishedBody) return
    const publish = ++this.publishSeq
    try {
      await client.request('agent.surface.publish', { surface })
      // Same rule as the remote surface (issue #1068): only the newest
      // publish in flight records its body as what the backend holds.
      if (publish === this.publishSeq) this.lastPublishedBody = body
      this.retryAttempt = 0
    } catch (error) {
      if (this.retryAttempt < PUBLISH_RETRY_DELAYS_MS.length) {
        this.schedule(PUBLISH_RETRY_DELAYS_MS[this.retryAttempt])
        this.retryAttempt += 1
        return
      }
      this.retryAttempt = 0
      console.error('[agents] surface publish failed after retries', error)
    }
  }
}
