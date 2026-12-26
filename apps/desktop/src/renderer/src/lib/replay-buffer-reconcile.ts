import type { ReplayBufferState } from '../../../shared/backend'

// Plan 181 S4: the one decision behind the replay buffer's switch. The
// backend owns the ring; the renderer owns the intent ("armed") and keeps
// the two in step after every recording.status and replay.state event.
// Pure, so the ordering is tested without a client: start the buffer-only
// session when the switch is on and nothing runs, stop it when the switch
// goes off, and give up after repeated failed starts. Kept out of
// lib/replay-buffer (lazy) because the Studio provider needs it eagerly.

/** Failed buffer starts in a row before the switch turns itself off. */
export const REPLAY_START_RETRY_LIMIT = 3

/** The backoff before the next start attempt, by failures so far. */
export function replayStartRetryDelayMs(failedStarts: number): number {
  return Math.min(500 * 2 ** Math.max(0, failedStarts - 1), 4000)
}

/** A camera that says live and sends no frame: its refusals so far, and
 * whether the ring stopped asking and waits for its first frame
 * (lib/replay-buffer-camera-wait, lazy). */
export type ReplayCameraWait = { readonly refusals: number; readonly frames: boolean }
export const REPLAY_CAMERA_WAIT_NONE: ReplayCameraWait = { refusals: 0, frames: false }

export type ReplayReconcileInput = {
  /** The switch in the Studio: what the user wants. */
  armed: boolean
  replayState: ReplayBufferState
  /** The backend's ring belongs to a buffer-only session. */
  replayOnlyBuffer: boolean
  recordingState: string
  recordingReplayOnly: boolean
  /** A Record or Go Live is in flight: the backend hands over itself. */
  startPending: boolean
  stopPending: boolean
  /** The renderer's own buffer-only start has not answered yet. */
  replayStartInFlight: boolean
  failedStarts: number
  /**
   * The backend refused the last start as `replay-sources-not-ready`: the
   * scene's camera has no frame yet. The ring waits for the camera to go
   * live instead of retrying (each try would only be refused again).
   */
  waitingForCamera?: boolean
  /**
   * Plan 224 D6: a talk show's room holds the camera, from Open the room
   * until the room has closed. The buffer-only ring steps aside meanwhile:
   * the backend refuses Open the room beside it and any start while the
   * room is open, and it comes back once the room is closed.
   */
  roomHoldsCamera?: boolean
}

export type ReplayReconcileAction = 'start' | 'stop' | 'give-up' | null

const ACTIVE = new Set(['starting', 'recording', 'streaming', 'stopping'])

/** True from Open the room until the room has closed (any phase but closed). */
export function roomHoldsTheCamera(room: { phase: string } | null | undefined): boolean {
  return room != null && room.phase !== 'closed'
}

function bufferOnlyRingStoppable(input: ReplayReconcileInput): boolean {
  return (
    (input.replayState === 'on' || input.replayState === 'starting') &&
    input.replayOnlyBuffer &&
    input.recordingReplayOnly &&
    ACTIVE.has(input.recordingState) &&
    !input.startPending &&
    !input.stopPending &&
    !input.replayStartInFlight
  )
}

export function replayBufferReconcileAction(input: ReplayReconcileInput): ReplayReconcileAction {
  if (input.roomHoldsCamera) {
    return bufferOnlyRingStoppable(input) ? 'stop' : null
  }
  if (input.armed) {
    if (
      // A ring that died with its session ('error') disarms the switch; once
      // something arms it again (below), it starts like a ring that is off.
      (input.replayState === 'off' || input.replayState === 'error') &&
      // A failed session is over too (a ring that died ends 'failed').
      (input.recordingState === 'idle' || input.recordingState === 'failed') &&
      !input.startPending &&
      !input.stopPending &&
      !input.replayStartInFlight &&
      !input.waitingForCamera
    ) {
      return input.failedStarts >= REPLAY_START_RETRY_LIMIT ? 'give-up' : 'start'
    }
    // On, starting, riding a recording, or waiting on a session: nothing to do.
    return null
  }
  if (bufferOnlyRingStoppable(input)) {
    return 'stop'
  }
  // A ring riding a recording ends with that recording; the switch only
  // decides whether it comes back afterwards.
  return null
}

/** After the ring died with its session, the event handler disarms it so a
 * failing session is not retried in a loop. The switch stays on, and the
 * user's next move arms it again: a recording or livestream that ends, a
 * source change, or the switch itself. Never past a refusal (the software
 * encoder guard), which keeps its own reason on the Output page. `died`
 * stays true whatever the ring's state reads since: a recording that carried
 * a ring of its own leaves 'off', not 'error'. */
export function replayShouldRearmAfterError(input: {
  armed: boolean
  died: boolean
  switchOn: boolean
  blocked: boolean
}): boolean {
  return !input.armed && input.died && input.switchOn && !input.blocked
}

/** A source change while only the buffer-only session runs is an idle
 * change: stop the ring so reconcile re-arms it with the new sources. */
export function replayBufferShouldRestartForSources(input: {
  recordingReplayOnly: boolean
  recordingState: string
}): boolean {
  return input.recordingReplayOnly && ACTIVE.has(input.recordingState)
}
