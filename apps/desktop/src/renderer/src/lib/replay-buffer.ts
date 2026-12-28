import type {
  ReplayBufferState,
  ReplaySaveFailedEvent,
  ReplaySavedEvent
} from '../../../shared/backend'
import { formatTimecode } from '../../../shared/timecode'
import type { BackendClient } from '@/backendClient'
import type { Device, RecordingStatus, Scene } from '@/lib/backend'
import type { CaptureConfig, SettingsState } from '@/lib/capture'
import { withWorkNotifications } from '@/lib/notify'
import { buildStartSessionParams } from '@/lib/session-params'
import { toast } from '@/lib/toast'
import { openWorkspaceTab } from '@/lib/workspace-navigation'
import { replaySourcesNotReadyStep } from '@/lib/replay-buffer-camera-wait'

// Plan 181 (the owner's redesign, R4): the clip buffer's words, numbers and
// toasts. Loaded lazily by the Studio provider and the UI that shows the
// ring; the eager provider keeps only the switch, the events and the pure
// reconcile decision.
//
// Words (CONTEXT.md): a **clip** is the saved video (the last N seconds),
// **Clip** / **Save clip** the one action, **Clips** the Output section and
// its switch ("Keep the last seconds"). Never "replay" in copy.

export const CLIPS_LABEL = 'Clips'
export const SAVE_CLIP_LABEL = 'Save clip'
export const CLIP_BUTTON_LABEL = 'Clip'
export const KEEP_LAST_SECONDS_LABEL = 'Keep the last seconds'

/** The ring's segment length, so a clip runs N to N + 2 s (D3). */
export const REPLAY_SEGMENT_SECONDS = 2
/** The ring's AAC audio, beside the video bitrate, in the disk estimate. */
const REPLAY_AUDIO_KBPS = 192

const TOAST_ID = 'clips'

/** The ring's length as the Studio's timecode: "0:30", "5:00". */
export function replayClock(seconds: number): string {
  return formatTimecode(Math.max(0, seconds) * 1000)
}

/**
 * What the ring takes on disk at most, mirroring the backend's bound: the
 * kept segments (ceil(N/2) + 2) plus the one being written, each a full
 * segment of video and AAC audio.
 */
export function estimatedReplayDiskBytes(seconds: number, videoBitrateKbps: number): number {
  const keptSegments = Math.ceil(seconds / REPLAY_SEGMENT_SECONDS) + 2 + 1
  const bytesPerSecond = ((videoBitrateKbps + REPLAY_AUDIO_KBPS) * 1000) / 8
  return keptSegments * REPLAY_SEGMENT_SECONDS * bytesPerSecond
}

/** "120 MB", "1.2 GB". */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 MB'
  const gb = bytes / 1_000_000_000
  if (gb >= 1) return `${gb.toFixed(gb >= 10 ? 0 : 1)} GB`
  return `${Math.max(1, Math.round(bytes / 1_000_000))} MB`
}

/** A clip saved by the Clip key: an entry, and a short toast wherever the streamer is. */
export function showClipSaved(event: ReplaySavedEvent): void {
  const held = replayClock(Math.round(event.coveredSeconds))
  withWorkNotifications((work) => work.publishClipSaved(event, held))
}

export function showClipSaveFailed(event: ReplaySaveFailedEvent): void {
  withWorkNotifications((work) => work.publishClipSaveFailed(event))
}

/**
 * A Clip press with nothing to save: the ring holds no frames and nothing
 * records. Says which, and points at the one switch.
 */
export function showNothingToClip(input: {
  state: ReplayBufferState
  enabled: boolean
  blockedReason: string | null
}): void {
  const openOutput = { label: 'Open Output', onClick: () => openWorkspaceTab('recording') }
  if (input.blockedReason) {
    toast.warning('Clips are off on this computer', {
      id: TOAST_ID,
      description: input.blockedReason,
      action: openOutput
    })
    return
  }
  if (!input.enabled) {
    toast.warning('Clips are off', {
      id: TOAST_ID,
      description: `Turn on ${KEEP_LAST_SECONDS_LABEL} on the Output page, or start a recording.`,
      action: openOutput
    })
    return
  }
  if (input.state === 'starting') {
    toast.info('Clips are still starting', {
      id: TOAST_ID,
      description: 'Try again in a moment.'
    })
    return
  }
  toast.warning('Nothing to clip yet', {
    id: TOAST_ID,
    description: 'The last seconds are not being kept right now. Start a recording, or go live.'
  })
}

/** The ring ended with its session, not by the switch: one `clips` entry. */
export function showClipsStopped(reason: string | undefined): void {
  const detail = reason ?? `Turn on ${KEEP_LAST_SECONDS_LABEL} again on the Output page.`
  withWorkNotifications((work) => work.publishClipsStopped(detail))
}

export function showClipsCouldNotStart(reason: string): void {
  withWorkNotifications((work) => work.publishClipsCouldNotStart(reason))
}

type CameraWaitInput = Parameters<typeof replaySourcesNotReadyStep>[0]

/** A `replay-sources-not-ready` refusal (lib/replay-buffer-camera-wait); its
 * one notice is the Clips entry behind the bell. Positional, so the eager
 * Studio call stays small. False: the start counts as failed. */
export function takeSourcesNotReady(
  client: BackendClient,
  wait: CameraWaitInput['wait'],
  waitingForLive: CameraWaitInput['waitingForLive'],
  notified: CameraWaitInput['notified'],
  camera: { current: CameraWaitInput['camera'] },
  config: { current: CaptureConfig },
  schedule: CameraWaitInput['schedule']
): boolean {
  return replaySourcesNotReadyStep({
    wait,
    waitingForLive,
    notified,
    camera: camera.current,
    chosenCameraId: config.current.sources.cameraId,
    schedule,
    notify: showClipsCouldNotStart,
    watch: (listener) => client.on('preview.camera.status', listener)
  })
}

/**
 * The buffer-only session's request (plan 181): the Record session's params
 * with no file and no stream, the ring attached, built here so the eager
 * provider keeps only the switch, the refs and the events.
 */
export async function startBufferOnlySession(input: {
  client: BackendClient
  /**
   * The capture config and the scene the Studio holds, read as the request
   * goes out. The backend commits a start's scene over the layout, so a
   * scene from an older render (or from before the awaits here) puts the
   * scene a layout change left behind back: a camera dragged into Freeform
   * from Screen only vanished that way.
   */
  current: () => { captureConfig: CaptureConfig; scene: Scene | null; devices: readonly Device[] }
  sceneEditMode: boolean
  settings: SettingsState
}): Promise<RecordingStatus> {
  const outputDirectory = input.settings.outputDirectoryHandle
    ? await window.videorc?.authorizeOutputDirectory?.(input.settings.outputDirectoryHandle)
    : null
  const { captureConfig, scene, devices } = input.current()
  const params = buildStartSessionParams({
    captureConfig,
    scene,
    sceneEditMode: input.sceneEditMode,
    settings: input.settings,
    devices,
    suppressCaptionsForSession: true,
    replayArmed: true
  })
  return input.client.requestTyped('session.start', {
    ...params,
    output: {
      ...params.output,
      recordEnabled: false,
      streamEnabled: false,
      ...(outputDirectory ? { outputDirectoryCapability: outputDirectory.capabilityId } : {})
    },
    streaming: undefined,
    captions: undefined,
    simulcast: undefined
  })
}
