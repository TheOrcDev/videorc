import type { StatusTone } from '@/components/status-badge'
import type { DiagnosticStats, HealthEvent } from '@/lib/backend'
import {
  SESSION_START_FAILED_TOAST_ID,
  SESSION_START_FAILED_TOAST_TITLE
} from '@/lib/session-start-failure'
import type { NativePreviewHostKind } from '../../../shared/backend'
import { isNativePreviewCapability } from '../../../shared/native-preview-capability'

/** Backend health-event codes for the recording startup barrier (recording.rs). */
export const RECORDING_STARTUP_BARRIER_TIMEOUT_CODE = 'recording-startup-barrier-timeout'
export const RECORDING_STARTUP_CADENCE_UNSTEADY_CODE = 'recording-startup-cadence-unsteady'
/** Windows picked a smaller canvas than selected because this PC cannot record the requested one. */
export const RECORDING_OUTPUT_STEPPED_DOWN_CODE = 'recording-output-stepped-down'
/** The recording leg is producing far fewer frames than the selected fps (fires once per session). */
export const RECORDING_DEGRADED_CODE = 'recording-degraded'
/** A slow computer cost the take sound; sent again when it gets worse. */
export const SOUND_MISSING_CODE = 'sound-missing'
/**
 * Windows (plan 065): the capture worker could not open the microphone, so the
 * session opened it another way and it can't be swapped until the session ends.
 */
export const MICROPHONE_CAPTURE_WORKER_FALLBACK_CODE = 'microphone-capture-worker-fallback'
/** The selected microphone could not be opened at all; the session records silence. */
export const MICROPHONE_CAPTURE_WORKER_UNAVAILABLE_CODE = 'microphone-capture-worker-unavailable'
/** Sonner key for the unsteady-start warning: one per start, never a stack. */
export const RECORDING_STARTUP_UNSTEADY_TOAST_ID = 'recording-startup-cadence-unsteady'

export interface HealthEventToast {
  variant: 'warning' | 'error'
  /** Sonner id — keyed so a repeat updates in place instead of stacking. */
  id: string
  title: string
  description: string
  duration: number
}

/**
 * Toast copy for the two recording-startup health events (B0). Both used to be
 * stored in the session record and shown nowhere persistent.
 *
 * - `recording-startup-cadence-unsteady` (warn): the session STARTED, but the
 *   compositor never settled during the startup barrier and its retry — the
 *   first seconds of the file deserve a look. Warning variant, 15s.
 * - `recording-startup-barrier-timeout` (error): the session was refused. It
 *   shares the start-failure toast key, so the start RPC rejection that
 *   follows updates this toast in place (adding Retry) instead of stacking a
 *   second red toast for the same failure. Persistent.
 *
 * - `recording-output-stepped-down` / `recording-degraded` (warn): the PC
 *   cannot sustain the selected output. Keyed, so neither can stack.
 *
 * Returns null for every other event; the caller keeps its own policies.
 */
export function recordingStartupHealthToast(
  event: Pick<HealthEvent, 'code' | 'level' | 'message'>
): HealthEventToast | null {
  if (event.code === RECORDING_STARTUP_CADENCE_UNSTEADY_CODE) {
    return {
      variant: 'warning',
      id: RECORDING_STARTUP_UNSTEADY_TOAST_ID,
      title: 'The first seconds may stutter',
      description: 'Videorc took a moment to settle when the recording started. Check its start.',
      duration: 15000
    }
  }
  // Both of these were stored in the session record and shown nowhere: a
  // low-end Windows tester recorded three unusable 1440p sessions without a
  // single hint that the output size was the problem.
  if (event.code === RECORDING_OUTPUT_STEPPED_DOWN_CODE) {
    return {
      variant: 'warning',
      id: RECORDING_OUTPUT_STEPPED_DOWN_CODE,
      title: 'Recording at a lower resolution',
      description: event.message,
      duration: 20000
    }
  }
  if (event.code === RECORDING_DEGRADED_CODE) {
    return {
      variant: 'warning',
      id: RECORDING_DEGRADED_CODE,
      title: 'Recording is falling behind',
      description: event.message,
      duration: 20000
    }
  }
  if (event.code === SOUND_MISSING_CODE) {
    return {
      variant: 'warning',
      id: SOUND_MISSING_CODE,
      title: 'Sound is missing',
      description: event.message,
      duration: 20000
    }
  }
  // A tester streamed twice with silence and no hint: the drop reached only
  // the log. Both are news the Studio does not show anywhere else.
  if (event.code === MICROPHONE_CAPTURE_WORKER_FALLBACK_CODE) {
    return {
      variant: 'warning',
      id: MICROPHONE_CAPTURE_WORKER_FALLBACK_CODE,
      title: "Microphone can't be changed until you stop",
      description: event.message,
      duration: 15000
    }
  }
  if (event.code === MICROPHONE_CAPTURE_WORKER_UNAVAILABLE_CODE) {
    return {
      variant: 'warning',
      id: MICROPHONE_CAPTURE_WORKER_UNAVAILABLE_CODE,
      title: 'Going on without a microphone',
      description: event.message,
      duration: 20000
    }
  }
  if (event.code === RECORDING_STARTUP_BARRIER_TIMEOUT_CODE && event.level === 'error') {
    return {
      variant: 'error',
      id: SESSION_START_FAILED_TOAST_ID,
      title: SESSION_START_FAILED_TOAST_TITLE,
      description: event.message,
      duration: Infinity
    }
  }
  return null
}

/** The slice of diagnostics the compact Studio health badge reads. Full stats live on
 * Health; this is the at-a-glance "is the live program healthy" signal. */
export type StudioHealthInput = Pick<
  DiagnosticStats,
  | 'compositorBackend'
  | 'compositorCpuFallbackFrames'
  | 'compositorFallbackReason'
  | 'previewInputToPresentLatencyP95Ms'
  | 'previewInputToPresentLatencyP99Ms'
  | 'previewSurfaceBacking'
  | 'previewTransport'
>

export interface StudioHealth {
  tone: StatusTone
  /** Compact chip text shown in the Studio action bar. */
  value: string
  /** Full explanation for the degraded strip / tooltip. */
  detail?: string
}

// Live preview present-latency budget (ms) from the preview/recording parity plan.
const PREVIEW_PRESENT_BUDGET_P95_MS = 75
const PREVIEW_PRESENT_BUDGET_P99_MS = 150

/**
 * Derive a compact preview/recording health signal for the Studio badge.
 *
 * Degraded ("The preview may not match your recording") whenever the compositor drops to CPU
 * fallback — the Metal program path failed, so preview quality and parity with the recording
 * are no longer guaranteed. Warn when preview presentation drifts past the live latency
 * budget or is on a non-native fallback transport.
 *
 * Capture recovery (stall detection, silent restarts, the adaptive format
 * step-down) deliberately has NO Studio presence at all (owner, 2026-08-31):
 * no repairing chip, no stalled alert, no retry button. The backend heals
 * silently and logs; the Diagnostics tab keeps the technical summary.
 *
 * There is deliberately NO red "requires native CAMetalLayer" state anymore
 * (owner, 2026-07-07): it fired for transient startup states ("unavailable /
 * none") and read as jargon. The preview window's presenting watch (plan 021
 * F1) owns truthful preview-path health with self-healing; the Studio badge
 * only reports states a user can act on.
 */
export function studioHealth(
  stats: StudioHealthInput,
  active: boolean,
  platform?: string,
  nativePreviewHostKind?: NativePreviewHostKind
): StudioHealth {
  const effectivePlatform = platform ?? 'darwin'
  const nativePreviewExpected = effectivePlatform === 'darwin' || effectivePlatform === 'win32'
  const nativePreviewLive = isNativePreviewCapability(
    {
      transport: stats.previewTransport,
      backing: stats.previewSurfaceBacking,
      nativePreviewHostKind
    },
    effectivePlatform
  )

  if (
    stats.compositorBackend === 'cpu-fallback' ||
    (active && nativePreviewExpected && stats.compositorCpuFallbackFrames > 0)
  ) {
    // Plain words (plan 174 S3.18): the fallback reason is engineering text,
    // so it stays in Health's Technical details, one click away.
    return {
      tone: 'error',
      value: 'Degraded',
      detail:
        'The preview may not match your recording. Videorc is drawing it without the graphics card, so it can stutter.'
    }
  }

  // A fallback transport is the dominant, stable state, so surface it before borderline latency.
  // Otherwise the badge flaps between "Fallback" and "Lagging" while the preview sits on the
  // polling path and its present latency oscillates around the budget. On platforms without a
  // native surface, polling is not a fallback — it is the preview path — so it stays quiet.
  if (
    nativePreviewExpected &&
    !nativePreviewLive &&
    (stats.previewTransport === 'latest-jpeg-polling' ||
      stats.previewTransport === 'mjpeg-stream' ||
      stats.previewTransport === 'electron-proof-surface' ||
      stats.previewTransport === 'native-surface' ||
      stats.previewTransport === 'd3d11-shared-texture')
  ) {
    return {
      tone: 'warn',
      value: 'Fallback',
      detail: 'The preview is on a fallback path, so it may stutter.'
    }
  }

  const p95 = stats.previewInputToPresentLatencyP95Ms
  const p99 = stats.previewInputToPresentLatencyP99Ms
  if (
    (typeof p95 === 'number' && p95 > PREVIEW_PRESENT_BUDGET_P95_MS) ||
    (typeof p99 === 'number' && p99 > PREVIEW_PRESENT_BUDGET_P99_MS)
  ) {
    return {
      tone: 'warn',
      value: 'Lagging',
      detail: 'The preview is running behind what you do.'
    }
  }

  if (!stats.compositorBackend) {
    return { tone: 'neutral', value: 'Idle' }
  }

  // "Running", never "Live" (plan 174 D4): only a livestream is on air.
  return { tone: 'good', value: active ? 'Running' : 'Ready' }
}
