import assert from 'node:assert/strict'
import { test } from 'node:test'

import { readGpuiStatusBar } from './gpui-status-bar.mjs'

// A fake GPUI driver over a list of visible nodes.
const driver = (nodes) => ({
  async waitFor(selector) {
    const hit = nodes.find(
      (node) =>
        (selector.id === undefined || node.id?.split('::').at(-1) === selector.id) &&
        (selector.name === undefined || node.label === selector.name) &&
        (selector.role === undefined || node.role === selector.role)
    )
    if (!hit) throw new Error(`Timed out waiting for ${JSON.stringify(selector)}`)
    return hit
  }
})

test('a debug build reads the engine button by its id', async () => {
  const ui = driver([{ id: 'Shell::open-health', role: 'button', label: 'Ready' }])
  const answer = await readGpuiStatusBar(ui, async () => {
    throw new Error('studio-state is not needed in a debug build')
  })
  assert.deepEqual(answer, { words: 'Ready', via: 'id' })
})

test('a release build (no element ids) reads the session words and finds them on the bar', async () => {
  // The release tree: the same button, with no id.
  const ui = driver([{ role: 'button', label: 'Ready' }])
  const answer = await readGpuiStatusBar(
    ui,
    async (name) => {
      assert.equal(name, 'studio-state')
      return { sessionStatus: 'Ready' }
    },
    { idWaitMs: 0 }
  )
  assert.deepEqual(answer, { words: 'Ready', via: 'session-status' })
})

test('words the bar never shows fail by name, not by a missing id', async () => {
  const ui = driver([{ role: 'button', label: 'Ready' }])
  await assert.rejects(
    readGpuiStatusBar(ui, async () => ({ sessionStatus: 'Recording' }), {
      idWaitMs: 0,
      timeoutMs: 300
    }),
    /never showed the session's words \(last studio-state sessionStatus "Recording"\)/
  )
})
