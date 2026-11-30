import type {
  CommentsSendOperation,
  CommentsViewMode,
  CommentsViewSnapshot,
  SessionChatTotals
} from '../shared/backend'
import { sessionChatTotalsSchema } from '../shared/session-chat-totals'

type HistoryMode = Extract<CommentsViewMode, { kind: 'history' }>
export type HistoryCommentsView = CommentsViewSnapshot & { mode: HistoryMode }

/** Owns the current Comments window mode and rejects stale async selection completions. */
export class CommentsViewSelection {
  private generation = 0

  constructor(private mode: CommentsViewMode) {}

  current(): CommentsViewMode {
    return this.mode
  }

  set(mode: CommentsViewMode): void {
    this.generation += 1
    this.mode = mode
  }

  async select(
    mode: CommentsViewMode,
    prepare: () => Promise<unknown>,
    commit: () => void = () => undefined
  ): Promise<boolean> {
    const generation = ++this.generation
    await prepare()
    if (generation !== this.generation) {
      return false
    }
    commit()
    this.mode = mode
    return true
  }
}

/**
 * Single-slot detached-window relay for the currently displayed History view.
 * Transcript caching and eviction live in `videorc-backend` (`sessions.comments.history`).
 */
export class CommentsHistoryRelay {
  private active: HistoryCommentsView | null = null

  get(sessionId: string): HistoryCommentsView | undefined {
    return this.active?.mode.sessionId === sessionId ? this.active : undefined
  }

  set(view: HistoryCommentsView): HistoryCommentsView {
    if (view.snapshot.sessionId !== view.mode.sessionId) {
      throw new Error('Chat history snapshot must match its view-mode session.')
    }
    const incoming = view.history?.chatTotals
    if (incoming) {
      sessionChatTotalsSchema.parse(incoming)
      if (incoming.sessionId !== view.mode.sessionId) {
        throw new Error('History totals must match their session.')
      }
    }
    const previous = this.get(view.mode.sessionId)?.history?.chatTotals
    if (
      previous?.status === 'available' &&
      (!incoming || incoming.status !== 'available' || incoming.revision <= previous.revision)
    ) {
      view = {
        ...view,
        history: {
          viewers: view.history?.viewers ?? [],
          audience: view.history?.audience ?? null,
          ...view.history,
          chatTotals: previous
        }
      }
    }
    this.active = view
    return view
  }

  delete(sessionId: string): boolean {
    if (this.active?.mode.sessionId !== sessionId) {
      return false
    }
    this.active = null
    return true
  }

  reconcileSendOperation(
    operation: CommentsSendOperation,
    reconcile: (
      existing: CommentsSendOperation | undefined,
      incoming: CommentsSendOperation
    ) => CommentsSendOperation
  ): CommentsSendOperation | undefined {
    const current = this.get(operation.sessionId)
    if (!current) {
      return undefined
    }
    const latestSendOperation = reconcile(current.latestSendOperation, operation)
    this.active = {
      ...current,
      latestSendOperation
    }
    return latestSendOperation
  }

  updateTotals(totals: SessionChatTotals): boolean {
    const current = this.get(totals.sessionId)
    if (!current) {
      return false
    }
    this.set({
      ...current,
      history: {
        viewers: current.history?.viewers ?? [],
        audience: current.history?.audience ?? null,
        ...current.history,
        chatTotals: totals
      }
    })
    return true
  }
}

/**
 * Switch the detached Comments window mode with generation gating so a stale
 * backend history load cannot replace a newer selection.
 */
export async function selectCommentsViewWithRelay(
  selection: CommentsViewSelection,
  relay: CommentsHistoryRelay,
  mode: CommentsViewMode,
  loadHistory: (mode: HistoryMode) => Promise<HistoryCommentsView>,
  options: { reuseActiveHistory?: boolean } = {}
): Promise<boolean> {
  let preparedHistory: HistoryCommentsView | undefined
  return selection.select(
    mode,
    async () => {
      if (mode.kind !== 'history') {
        return
      }
      if (options.reuseActiveHistory) {
        const existing = relay.get(mode.sessionId)
        if (existing) {
          preparedHistory = existing
          return
        }
      }
      const loaded = await loadHistory(mode)
      if (loaded.mode.sessionId !== mode.sessionId) {
        throw new Error('Loaded comments history did not match the requested session.')
      }
      preparedHistory = loaded
    },
    () => {
      if (mode.kind === 'history' && preparedHistory) {
        relay.set({ ...preparedHistory, mode })
      }
    }
  )
}
