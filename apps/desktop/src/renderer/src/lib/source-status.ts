import type { StatusTone } from '@/components/status-badge'
import type { Device, DeviceStatus, PreviewCameraState, PreviewScreenState } from '@/lib/backend'
import { cameraLowFrameRateLine, type CameraLowFrameRate } from '@/lib/camera-frame-rate'
import type { SourceStandIn } from '@/lib/capture'
import { MIC_SILENT_LABEL, SOURCE_RECEIVING_LABEL, systemAudioIssueLabel } from '@/lib/state-labels'
import type { SystemAudioSwitchView } from '@/lib/system-audio'

// Plan 173: one status vocabulary for the four Sources rows. Each row's header
// carries at most one chip, and the same condition reads the same way on
// every row. A row with nothing to add shows no chip: the picker already says
// None or Off, the System audio switch says Off, and a moving meter says the
// microphone works.

export interface SourceStatus {
  label: string
  tone: StatusTone
  /**
   * What to do about it, in words: a visible status line in the row's body
   * (plan 174 C-10), never only a tooltip.
   */
  hint?: string
}

/** A camera whose newest frame is older than this is reported stale. */
export const CAMERA_STALE_WARN_MS = 3000

/**
 * Plan 216 D2: the camera is on (macOS acked it Live) but has sent no
 * frame past the backend's first-frame grace. Only the backend's `noVideo`
 * says so, by the rule capture recovery uses.
 */
export function cameraSendsNoVideo(
  status: { state?: PreviewCameraState | PreviewScreenState; noVideo?: boolean } | undefined
): boolean {
  return status?.state === 'live' && status.noVideo === true
}

/** "MacBook Pro Camera isn't sending video.", by name where Videorc knows it. */
export function cameraNoVideoLine(name: string | undefined): string {
  return `${name?.trim() || 'Your camera'} isn't sending video.`
}

/**
 * How the selected device appears in the device list: its status, or
 * `missing` when the saved id is not listed at all (unplugged, window closed).
 * Undefined when nothing is selected.
 */
export type SelectedDeviceStatus = DeviceStatus | 'missing'

export function selectedDeviceStatus(
  devices: readonly Pick<Device, 'id' | 'status'>[],
  selectedId: string | undefined
): SelectedDeviceStatus | undefined {
  if (!selectedId) return undefined
  return devices.find((device) => device.id === selectedId)?.status ?? 'missing'
}

const SWITCHING: SourceStatus = { label: 'Switching', tone: 'warn' }

/**
 * The Starting message the backend publishes while a Linux portal share
 * dialog waits on a person (`SHARE_DIALOG_PENDING_MESSAGE` in
 * preview_screen.rs, plan 0010).
 */
export const SCREEN_SHARE_DIALOG_PENDING_MESSAGE =
  'Waiting for you to choose a screen in the share dialog.'

/**
 * Plan 213 E1: the pick is not connected and another source stands in for
 * it this session. Said calmly, idle too: it is news, not a fault.
 */
export const SOURCE_STAND_IN_LABEL = 'Stand-in'

export const PICK_SCREEN_AGAIN = "Choose your screen again. Videorc can't tell which one it was."

export function standInLine(standIn: SourceStandIn): string {
  if (standIn.pickAgain) return PICK_SCREEN_AGAIN
  const noun = standIn.kind === 'camera' ? 'camera' : standIn.kind
  const wanted = standIn.wantedName?.trim() || `Your ${noun}`
  const missing = standIn.available
    ? 'is back'
    : standIn.kind === 'window'
      ? "isn't open"
      : "isn't connected"
  const using = standIn.usingName?.trim()
  return using ? `${wanted} ${missing} · using ${using}` : `${wanted} ${missing}`
}

function notFound(kind: 'screen' | 'camera' | 'microphone'): SourceStatus {
  return {
    label: 'Not found',
    tone: 'warn',
    hint:
      kind === 'screen'
        ? 'That screen or window is gone. Choose another.'
        : "It isn't connected. Reconnect it, or choose another."
  }
}

/**
 * Screen and Camera: what the preview pipeline says about the selected source
 * right now. A live camera whose newest frame is old is reported stale;
 * screens deliver only on change, so an old frame is normal there.
 */
export function videoSourceStatus(input: {
  kind: 'screen' | 'camera'
  /** A device is selected (screen/window id, camera id, or the test pattern). */
  selected: boolean
  /** A live switch for this source is in flight. */
  switching: boolean
  device?: SelectedDeviceStatus
  preview?: {
    state?: PreviewScreenState | PreviewCameraState
    frameAgeMs?: number
    message?: string
    noVideo?: boolean
  }
  /** The source's name as the picker shows it, for a line that names it. */
  name?: string
  /** Plan 213 E1: another source stands in for the pick this session. */
  standIn?: SourceStandIn
  /** Issue #1066: the camera's rate has stayed low (`camera-frame-rate.ts`). */
  lowFrameRate?: CameraLowFrameRate | null
  /** Issue #1066: the camera's low-light compensation is on. */
  lowLightCompensation?: boolean
}): SourceStatus | null {
  const status = pipelineSourceStatus(input)
  if (!input.standIn || input.switching || !input.selected) return status
  // The stand-in line rides under the pipeline's chip; a line with a fix to
  // do (permission, not found, failed) keeps its place.
  if (!status)
    return { label: SOURCE_STAND_IN_LABEL, tone: 'neutral', hint: standInLine(input.standIn) }
  return status.hint && !input.standIn.pickAgain
    ? status
    : { ...status, hint: standInLine(input.standIn) }
}

function pipelineSourceStatus(
  input: Omit<Parameters<typeof videoSourceStatus>[0], 'standIn'>
): SourceStatus | null {
  if (input.switching) return SWITCHING
  if (!input.selected) return null
  const { state, frameAgeMs } = input.preview ?? {}
  if (state === 'disconnected') {
    return { label: 'Disconnected', tone: 'warn', hint: input.preview?.message }
  }
  if (state === 'live') {
    if (input.kind === 'camera' && cameraSendsNoVideo(input.preview)) {
      return {
        label: 'No video',
        tone: 'warn',
        hint: `${cameraNoVideoLine(input.name)} Close other apps that use it, or choose another camera.`
      }
    }
    if (
      input.kind === 'camera' &&
      typeof frameAgeMs === 'number' &&
      frameAgeMs > CAMERA_STALE_WARN_MS
    ) {
      return {
        label: `Stale ${Math.round(frameAgeMs / 1000)}s`,
        tone: 'warn',
        hint: 'No fresh frames. Choose it again to restart it.'
      }
    }
    if (input.kind === 'camera' && input.lowFrameRate) {
      return {
        label: 'Low frame rate',
        tone: 'warn',
        hint: cameraLowFrameRateLine(input.name, input.lowFrameRate, {
          lowLightCompensation: input.lowLightCompensation
        })
      }
    }
    // Producing frames reads "Receiving" (plan 174 D4): "On air" is the livestream's alone.
    return { label: SOURCE_RECEIVING_LABEL, tone: 'good' }
  }
  // The page's permission alert carries the fix (plan 174 C-8), so the chip
  // adds no second line.
  if (state === 'permission-needed' || input.device === 'permission-required') {
    return { label: 'Needs permission', tone: 'warn' }
  }
  // Only the device list says a source is gone. The preview's own
  // `source-missing` / `device-missing` is also its IDLE state (the backend's
  // `idle_status` in preview_screen.rs, and the camera's twin): a selected,
  // connected display whose preview is not running reports it, so it must
  // never read "Not found" (the old chip ignored it for the same reason).
  if (input.device === 'missing' || input.device === 'unavailable') {
    return notFound(input.kind)
  }
  if (state === 'starting') {
    // Linux portal (plan 0010): the start is waiting on a person, not a device.
    return input.preview?.message === SCREEN_SHARE_DIALOG_PENDING_MESSAGE
      ? {
          label: 'Waiting for you',
          tone: 'warn',
          hint: 'Choose a screen in the share dialog. It may be behind this window.'
        }
      : { label: 'Starting', tone: 'warn' }
  }
  // The preview's own message is raw text: it goes to Health, not the line.
  if (state === 'failed') {
    return { label: 'Failed', tone: 'error', hint: "Couldn't start it. Choose it again to retry." }
  }
  return null
}

/**
 * The microphone: muted and missing are news; a working microphone says
 * nothing until a session runs, because its meter already moves. A dead meter
 * explains itself on the line under the meter, not in a second chip. Issue
 * 1064: a session microphone the bus reads as digital silence is "Silent",
 * never "Receiving".
 */
export function microphoneStatus(input: {
  selected: boolean
  switching: boolean
  device?: SelectedDeviceStatus
  muted: boolean
  /**
   * A takeover holds the voice (live show 2026-11-20): its chip, from
   * `takeoverMicrophoneStatus`, which keeps the copy out of the entry chunk.
   */
  takeover?: SourceStatus | null
  sessionActive: boolean
  /** The backend's silence watchdog reports the captured microphone silent. */
  silent?: boolean
}): SourceStatus | null {
  if (input.switching) return SWITCHING
  if (!input.selected) return null
  if (input.device === 'permission-required') {
    return { label: 'Needs permission', tone: 'warn' }
  }
  if (input.device === 'missing' || input.device === 'unavailable') {
    return notFound('microphone')
  }
  if (input.takeover) return input.takeover
  if (input.muted) return { label: 'Muted', tone: 'neutral' }
  if (input.silent) return { label: MIC_SILENT_LABEL, tone: 'warn' }
  if (input.sessionActive) return { label: SOURCE_RECEIVING_LABEL, tone: 'good' }
  return null
}

/** System audio, from the switch's own view so every surface agrees (plan 069). */
export function systemAudioStatus(
  view: Pick<
    SystemAudioSwitchView,
    'permissionRequired' | 'checked' | 'pending' | 'issue' | 'meter'
  >,
  sessionActive: boolean
): SourceStatus | null {
  // System audio rides on the Screen Recording grant, whose alert leads the
  // page with the fix. An issue has its own alert in the row, so no hint.
  if (view.permissionRequired) {
    return {
      label: 'Needs permission',
      tone: 'warn',
      hint: 'Uses the Screen Recording permission. Turn it on above.'
    }
  }
  if (view.issue) return { label: systemAudioIssueLabel(view.issue), tone: 'warn' }
  if (view.pending === 'on') return { label: 'Turning on…', tone: 'neutral' }
  if (view.pending === 'off') return { label: 'Turning off…', tone: 'neutral' }
  if (!view.checked) return null
  return sessionActive && view.meter
    ? { label: SOURCE_RECEIVING_LABEL, tone: 'good' }
    : { label: 'On', tone: 'neutral' }
}

/** A backend warning about a permission: the page's curated alerts own those. */
const PERMISSION_WARNING = /(camera|microphone|screen recording) permission/i

/**
 * The device list's warnings that are not about a permission (plan 174 C-8).
 * The curated permission alerts on Sources say those with their fix, and
 * only for a source someone chose ("Locked means disabled, with one reason").
 * What is left is raw backend text, so it lives in Health; Sources only says
 * that something is there.
 */
export function unknownDeviceWarnings(warnings: readonly string[] | undefined): string[] {
  return (warnings ?? []).filter((warning) => !PERMISSION_WARNING.test(warning))
}
