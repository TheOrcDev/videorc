import type { CohostQuestion, CohostState } from './backend'
import { plural } from './format'
import {
  cohostErrorDetail,
  cohostErrorDetailText,
  cohostListeningView,
  cohostReasonLabel,
  cohostRetryReasonLabel
} from './cohost-view'

// Co-host presence (W2). One pure derivation of `cohost.state` that every
// surface renders: the Comments window header, the pane's segment header and
// the Studio session panel. Presence is UNCONDITIONAL — a null or off-shaped
// state is a state ("Buddy off"), never an absence.
//
// Color discipline (videorc-design): the live accent is earned ONLY by an
// engine that is actually listening; destructive red ONLY by a real error.
// Everything else is monochrome chrome.

export type CohostPresenceKind =
  | 'off'
  | 'starting'
  | 'listening'
  | 'reading'
  | 'thinking'
  | 'paused'
  /** A tick failed and the next attempt is scheduled (`retryAt`): Buddy is
   * still there, so it reads calm, never as stopped. */
  | 'retrying'
  | 'error'

export interface CohostPresenceView {
  kind: CohostPresenceKind
  /** The one-line label next to the dot. */
  label: string
  dotTone: 'muted' | 'live' | 'destructive'
  /** Heartbeat: the engine is doing something the user cannot see yet. */
  pulse: boolean
  /** Three-dot "typing" shimmer — the chat-app affordance for "working on it". */
  dots: boolean
  /** Tooltip body, one fact per line; empty when there is nothing honest to say. */
  tooltipLines: string[]
  /** Open questions the streamer has not answered or dismissed. */
  openCount: number
  /** New questions since the pane was collapsed; absent when there are none. */
  unreadBadge?: number
}

export interface CohostPresenceOptions {
  /**
   * The renderer asked the engine to start (entitled + consented + enabled with
   * a live chat session) but no listening state has arrived yet. Only the
   * caller knows this — the wire state still reads `off`.
   */
  starting?: boolean
  /** Unread question count from the pane's collapse reducer. */
  unread?: number
}

/** The unread badge's accessible name: "1 new question", "3 new questions". */
export function unreadBadgeLabel(count: number): string {
  return count === 1 ? '1 new question' : `${count} new questions`
}

/** "12s ago", "4m ago", "2h ago" — compact enough for a dense tooltip line. */
export function cohostAgoLabel(iso: string | null | undefined, nowMs: number): string | null {
  if (!iso) return null
  const at = Date.parse(iso)
  if (!Number.isFinite(at)) return null
  const seconds = Math.max(0, Math.round((nowMs - at) / 1000))
  if (seconds < 1) return 'just now'
  if (seconds < 60) return `${seconds}s ago`
  const minutes = Math.round(seconds / 60)
  if (minutes < 60) return `${minutes}m ago`
  return `${Math.round(minutes / 60)}h ago`
}

/** "~7s" / "~2m" — the scheduler's earliest next pass, never a false promise. */
export function cohostNextPassLabel(iso: string | null | undefined, nowMs: number): string | null {
  if (!iso) return null
  const at = Date.parse(iso)
  if (!Number.isFinite(at)) return null
  const seconds = Math.round((at - nowMs) / 1000)
  if (seconds <= 0) return 'any moment'
  if (seconds < 60) return `~${seconds}s`
  return `~${Math.round(seconds / 60)}m`
}

function nonNegative(value: number | undefined): number {
  return typeof value === 'number' && Number.isFinite(value) && value > 0 ? Math.floor(value) : 0
}

function presenceKind(
  state: CohostState | null,
  options: CohostPresenceOptions
): CohostPresenceKind {
  if (!state || state.status === 'off') return options.starting ? 'starting' : 'off'
  // A failed tick with its next attempt scheduled is a retry, not a stop:
  // the engine only publishes `retryAt` while its backoff still climbs.
  if (state.status === 'error') return state.retryAt ? 'retrying' : 'error'
  if (state.status === 'paused') return 'paused'
  // Listening. Thinking outranks reading: a tick is already carrying whatever
  // was pending, so "thinking…" is the truthful newer fact.
  if (state.tickInFlight === true) return 'thinking'
  if (nonNegative(state.pendingMessages) > 0) return 'reading'
  return 'listening'
}

/**
 * The one status vocabulary (plan 174 F-20): the Stream Manager's Buddy pane,
 * the Studio's Buddy row and the Buddy page say the same words. Never
 * "Buddy" in front: every surface already names Buddy beside its status.
 */
function presenceLabel(
  kind: CohostPresenceKind,
  state: CohostState | null,
  openCount: number
): string {
  switch (kind) {
    case 'off':
      return 'Off'
    case 'starting':
      return 'Starting…'
    case 'reading':
      return `Reading ${nonNegative(state?.pendingMessages)} new…`
    case 'thinking':
      return 'Thinking…'
    case 'listening':
      return openCount > 0 ? plural(openCount, 'question') : 'Reading chat'
    case 'paused': {
      const reason = cohostReasonLabel(state?.reason ?? null)
      return reason ? `Paused: ${reason}` : 'Paused'
    }
    case 'retrying': {
      const reason = cohostRetryReasonLabel(state?.reason ?? null)
      return reason ? `Retrying: ${reason}` : 'Retrying'
    }
    case 'error': {
      const reason = cohostReasonLabel(state?.reason ?? null)
      return reason ? `Stopped: ${reason}` : 'Stopped'
    }
  }
}

/**
 * Buddy's status word alone, for a surface without a clock or a dot (the
 * Buddy page's status row): the same words as `cohostPresenceView`.
 */
export function cohostStatusLabel(
  state: CohostState | null,
  options: CohostPresenceOptions = {}
): string {
  return presenceLabel(presenceKind(state, options), state, state?.questions.length ?? 0)
}

function presenceTooltip(
  kind: CohostPresenceKind,
  state: CohostState | null,
  openCount: number,
  nowMs: number
): string[] {
  const lines: string[] = []
  if (kind === 'off') {
    lines.push('Sidekick is off. It reads live chat, groups questions and drafts replies.')
  }
  if (kind === 'starting') {
    lines.push('Sidekick is starting. Waiting for the first pass.')
  }

  const lastPass = cohostAgoLabel(state?.lastTickAt ?? null, nowMs)
  if (lastPass) lines.push(`last pass ${lastPass}`)

  const seen = nonNegative(state?.messagesSeen)
  if (seen > 0) lines.push(`${plural(seen, 'message')} read`)

  const total = nonNegative(state?.questionsTotal)
  if (total > 0) {
    lines.push(`${plural(total, 'question')} found (${openCount} open)`)
  } else if (openCount > 0) {
    lines.push(`${plural(openCount, 'question')} open`)
  }

  const nextPass = cohostNextPassLabel(state?.nextTickAt ?? null, nowMs)
  if (nextPass) lines.push(`next pass in ${nextPass}`)

  // A retry is a promise the engine made (`retryAt`), so it is said in time.
  const nextTry = kind === 'retrying' ? cohostNextPassLabel(state?.retryAt ?? null, nowMs) : null
  if (nextTry) lines.push(`next try in ${nextTry}`)

  if (state?.partial === true) lines.push('Chat outran one AI pass; the newest messages were used.')

  // Whether Buddy hears the streamer (plan 068): a sentence, never a second dot.
  const listening = cohostListeningView(state?.listening)
  if (listening) lines.push(listening.detail)

  // The failed tick in the server's own words — the one thing a streamer can
  // paste into a bug report. Only ever shown on a state that actually failed.
  if (kind === 'error' || kind === 'retrying' || kind === 'paused') {
    const detail = cohostErrorDetailText(cohostErrorDetail(state))
    if (detail) lines.push(detail)
  }

  return lines
}

/**
 * The single presence derivation. `now` drives the relative tooltip copy, so a
 * caller that ticks a clock every second gets honest "last pass"/"next pass"
 * lines without the view layer owning any time logic.
 */
export function cohostPresenceView(
  state: CohostState | null,
  now: number,
  options: CohostPresenceOptions = {}
): CohostPresenceView {
  const kind = presenceKind(state, options)
  const openCount = state?.questions.length ?? 0
  const unread = nonNegative(options.unread)
  return {
    kind,
    label: presenceLabel(kind, state, openCount),
    dotTone:
      kind === 'error'
        ? 'destructive'
        : kind === 'listening' || kind === 'reading' || kind === 'thinking'
          ? 'live'
          : 'muted',
    // A retry pulses like a start: the engine is doing something the
    // streamer cannot see yet. The dot stays chrome; red is for a real stop.
    pulse: kind === 'starting' || kind === 'thinking' || kind === 'retrying',
    dots: kind === 'reading' || kind === 'thinking',
    tooltipLines: presenceTooltip(kind, state, openCount, now),
    openCount,
    ...(unread > 0 ? { unreadBadge: unread } : {})
  }
}

/** The pane's empty-state copy: static "Reading chat." upgrades to real work.
 * Never "listening": that word is the microphone's (plan 068 S4). */
export function cohostEmptyStateCopy(view: CohostPresenceView, state: CohostState | null): string {
  if (view.kind === 'reading') {
    const pending = nonNegative(state?.pendingMessages)
    return `Reading ${plural(pending, 'new message')}…`
  }
  if (view.kind === 'thinking') return 'Thinking about the last batch…'
  if (view.kind === 'listening') return 'Reading chat. Questions will appear here.'
  if (view.kind === 'starting') return 'Starting. Questions from chat will appear here.'
  if (view.kind === 'retrying') {
    return "Videorc AI didn't answer. Sidekick is trying again; questions will appear here."
  }
  return 'Questions from chat will appear here once Sidekick is reading chat again.'
}

/**
 * The one-shot delta flash after a tick landed: "grouped 2 questions". Shown
 * for ~2s in place of the count so the streamer SEES the pass do something,
 * even when the open count nets out unchanged.
 *
 * Requires a real newer tick — an action result (same `tickSeq`) or a state for
 * a different session never flashes.
 */
export function cohostGroupedDeltaFlash(
  previous: CohostState | null,
  next: CohostState
): string | null {
  if (!previous) return null
  if (previous.sessionId !== next.sessionId) return null
  if (next.tickSeq <= previous.tickSeq) return null
  const known = new Set(previous.questions.map((question) => question.id))
  const added = next.questions.filter((question) => !known.has(question.id)).length
  if (added <= 0) return null
  return `grouped ${plural(added, 'question')}`
}

/** Question ids in a stable shape for the unread reducer and the toast. */
export function cohostQuestionIds(state: CohostState | null): string[] {
  return (state?.questions ?? []).map((question: CohostQuestion) => question.id)
}
