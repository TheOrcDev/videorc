// Phone remote read-only Notes view helpers (crates/videorc-backend/remote_web/notes.js).

import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  NOTES_COPY,
  applyNotesPayload,
  emptyNotesState,
  findLineForChar,
  nextNotesTheme,
  normalizeNotesSize,
  normalizeNotesTheme,
  prompterStatusLabel,
  splitNotesLines
} from '../../crates/videorc-backend/remote_web/notes.js'

test('off, cleared, revoked or malformed payloads wipe text at once', () => {
  for (const payload of [
    null,
    undefined,
    {},
    { allowed: false, text: 'MUST NOT SHOW' },
    { allowed: true, cleared: true, text: 'MUST NOT SHOW' },
    { allowed: 'yes', text: 'MUST NOT SHOW' }
  ]) {
    const next = applyNotesPayload(payload)
    assert.deepEqual(next, emptyNotesState())
    assert.equal(next.text, '')
    assert.equal(next.allowed, false)
    assert.equal(next.prompter, null)
  }
})

test('allowed payload preserves text, size and prompter state', () => {
  const next = applyNotesPayload({
    allowed: true,
    cleared: false,
    text: 'Intro hook\n\nSecond line',
    truncated: true,
    fontScale: 'xl',
    prompter: {
      state: 'playing',
      placeChars: 12,
      progress: 500,
      wordsPerMinute: 165
    }
  })
  assert.equal(next.allowed, true)
  assert.equal(next.text, 'Intro hook\n\nSecond line')
  assert.equal(next.truncated, true)
  assert.equal(next.fontScale, 'xl')
  assert.deepEqual(next.prompter, {
    state: 'playing',
    placeChars: 12,
    progress: 500,
    wordsPerMinute: 165,
    count: null
  })

  // Position-only teleprompter update omits text/fontScale and preserves the rendered script.
  const moved = applyNotesPayload(
    {
      allowed: true,
      cleared: false,
      prompter: {
        state: 'playing',
        placeChars: 20,
        progress: 800,
        wordsPerMinute: 165
      }
    },
    next
  )
  assert.equal(moved.allowed, true)
  assert.equal(moved.text, 'Intro hook\n\nSecond line')
  assert.equal(moved.truncated, true)
  assert.equal(moved.fontScale, 'xl')
  assert.equal(moved.prompter.placeChars, 20)
  assert.equal(moved.prompter.progress, 800)

  // Clearing still wipes everything even when previous state held notes.
  assert.deepEqual(applyNotesPayload({ allowed: false, cleared: true }, moved), emptyNotesState())
})

test('splitNotesLines tracks exact character ranges and maps teleprompter offsets', () => {
  const lines = splitNotesLines('First line\n\nThird line')
  assert.deepEqual(lines, [
    { text: 'First line', start: 0, end: 10, blank: false },
    { text: '', start: 11, end: 11, blank: true },
    { text: 'Third line', start: 12, end: 22, blank: false }
  ])
  assert.equal(findLineForChar(lines, 0), 0)
  assert.equal(findLineForChar(lines, 10), 0)
  assert.equal(findLineForChar(lines, 11), 1)
  assert.equal(findLineForChar(lines, 12), 2)
  assert.equal(findLineForChar(lines, 999), 2)
  assert.equal(findLineForChar([], 5), -1)
})

test('size, theme cycling and prompter status labels stay bounded', () => {
  assert.equal(normalizeNotesSize('sm'), 'sm')
  assert.equal(normalizeNotesSize('huge', 'lg'), 'lg')
  assert.equal(normalizeNotesTheme('dark'), 'dark')
  assert.equal(normalizeNotesTheme('neon'), 'auto')
  assert.equal(nextNotesTheme('auto'), 'dark')
  assert.equal(nextNotesTheme('dark'), 'light')
  assert.equal(nextNotesTheme('light'), 'auto')

  assert.equal(prompterStatusLabel(null), null)
  assert.equal(prompterStatusLabel({ state: 'counting', count: 3 }), `${NOTES_COPY.counting} · 3`)
  assert.equal(
    prompterStatusLabel({ state: 'playing', wordsPerMinute: 150 }),
    `${NOTES_COPY.playing} · 150 wpm`
  )
  assert.equal(prompterStatusLabel({ state: 'paused' }), NOTES_COPY.paused)
  assert.equal(prompterStatusLabel({ state: 'ended' }), NOTES_COPY.ended)
})
