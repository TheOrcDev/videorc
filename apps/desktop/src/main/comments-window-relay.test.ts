import { describe, expect, it } from 'vitest'

import {
  CommentsHistoryRelay,
  CommentsViewSelection,
  selectCommentsViewWithRelay,
  type HistoryCommentsView
} from './comments-window-relay'
import { reconcileCommentsSendOperation } from '../shared/comments-send-operation'
import type { CommentsSendOperation, SessionChatTotals } from '../shared/backend'

function historyView(sessionId: string, text = 'Saved message'): HistoryCommentsView {
  return {
    mode: {
      kind: 'history',
      sessionId,
      title: `Session ${sessionId}`,
      startedAt: '2026-11-30T10:00:00.000Z'
    },
    snapshot: {
      sessionId,
      providers: [],
      messages: [
        {
          id: `${sessionId}:m1`,
          providerMessageId: 'm1',
          platform: 'twitch',
          sessionId,
          authorName: 'Viewer',
          authorBadges: [],
          authorRoles: [],
          publishedAt: '2026-11-30T10:00:01.000Z',
          receivedAt: '2026-11-30T10:00:01.000Z',
          messageText: text,
          fragments: [{ type: 'text', text }],
          eventType: 'message',
          isDeleted: false
        }
      ],
      unreadCount: 1,
      updatedAt: '2026-11-30T10:00:01.000Z'
    }
  }
}

function totals(sessionId: string, revision: number, messageCount: number): SessionChatTotals {
  return {
    status: 'available',
    sessionId,
    revision,
    messageCount,
    chatters: 1,
    platforms: ['twitch'],
    follows: 0,
    supporters: 0,
    bits: 0,
    tips: [],
    raids: 0
  }
}

function sendOperation(sessionId: string, id: string, text: string): CommentsSendOperation {
  return {
    id,
    sessionId,
    text,
    phase: 'sent',
    createdAt: '2026-11-30T10:00:02.000Z',
    updatedAt: '2026-11-30T10:00:03.000Z',
    destinations: []
  }
}

describe('CommentsHistoryRelay', () => {
  it('holds only the active history session and clears on delete', () => {
    const relay = new CommentsHistoryRelay()
    relay.set(historyView('session-a'))
    expect(relay.get('session-a')?.mode.sessionId).toBe('session-a')

    relay.set(historyView('session-b'))
    expect(relay.get('session-a')).toBeUndefined()
    expect(relay.get('session-b')?.mode.sessionId).toBe('session-b')

    expect(relay.delete('session-a')).toBe(false)
    expect(relay.delete('session-b')).toBe(true)
    expect(relay.get('session-b')).toBeUndefined()
  })

  it('preserves monotone available chatTotals revisions', () => {
    const relay = new CommentsHistoryRelay()
    relay.set({
      ...historyView('session-a'),
      history: { viewers: [], audience: null, chatTotals: totals('session-a', 5, 10) }
    })

    relay.updateTotals(totals('session-a', 3, 2))
    expect(relay.get('session-a')?.history?.chatTotals).toMatchObject({
      status: 'available',
      revision: 5,
      messageCount: 10
    })

    relay.updateTotals(totals('session-a', 6, 14))
    expect(relay.get('session-a')?.history?.chatTotals).toMatchObject({
      status: 'available',
      revision: 6,
      messageCount: 14
    })
  })

  it('reconciles late send results for the active history session only', () => {
    const relay = new CommentsHistoryRelay()
    relay.set(historyView('session-a'))
    const updated = relay.reconcileSendOperation(
      sendOperation('session-a', 'op-1', 'Late reply'),
      reconcileCommentsSendOperation
    )
    expect(updated?.text).toBe('Late reply')
    expect(relay.get('session-a')?.latestSendOperation?.text).toBe('Late reply')
    expect(
      relay.reconcileSendOperation(
        sendOperation('session-other', 'op-2', 'Ignored'),
        reconcileCommentsSendOperation
      )
    ).toBeUndefined()
  })
})

describe('selectCommentsViewWithRelay', () => {
  it('rejects stale async loads when a newer selection wins', async () => {
    const selection = new CommentsViewSelection({ kind: 'live' })
    const relay = new CommentsHistoryRelay()
    let resolveSlow: ((view: HistoryCommentsView) => void) | undefined
    const slowLoad = new Promise<HistoryCommentsView>((resolve) => {
      resolveSlow = resolve
    })

    const selectingA = selectCommentsViewWithRelay(
      selection,
      relay,
      historyView('session-a').mode,
      () => slowLoad
    )
    const selectingB = selectCommentsViewWithRelay(
      selection,
      relay,
      historyView('session-b').mode,
      async () => historyView('session-b')
    )

    expect(await selectingB).toBe(true)
    expect(selection.current()).toEqual(historyView('session-b').mode)
    expect(relay.get('session-b')?.mode.sessionId).toBe('session-b')

    resolveSlow?.(historyView('session-a'))
    expect(await selectingA).toBe(false)
    expect(selection.current()).toEqual(historyView('session-b').mode)
    expect(relay.get('session-b')?.mode.sessionId).toBe('session-b')
  })

  it('reuses the active fixture view only when reuseActiveHistory is set', async () => {
    const selection = new CommentsViewSelection({ kind: 'live' })
    const relay = new CommentsHistoryRelay()
    relay.set(historyView('fixture-1', 'Fixture message'))

    let loads = 0
    await selectCommentsViewWithRelay(
      selection,
      relay,
      historyView('fixture-1').mode,
      async () => {
        loads += 1
        return historyView('fixture-1', 'Backend message')
      },
      { reuseActiveHistory: true }
    )
    expect(loads).toBe(0)
    expect(relay.get('fixture-1')?.snapshot.messages[0]?.messageText).toBe('Fixture message')

    await selectCommentsViewWithRelay(selection, relay, historyView('fixture-1').mode, async () => {
      loads += 1
      return historyView('fixture-1', 'Backend message')
    })
    expect(loads).toBe(1)
    expect(relay.get('fixture-1')?.snapshot.messages[0]?.messageText).toBe('Backend message')
  })
})
