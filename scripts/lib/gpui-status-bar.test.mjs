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

// The fake driver, counting the id reads it is asked for.
const counting = (nodesFor) => {
  const ui = { idReads: 0 }
  ui.waitFor = async (selector) => {
    if (selector.id !== undefined) ui.idReads += 1
    return driver(nodesFor(ui)).waitFor(selector)
  }
  return ui
}

test('a release build spends the id wait once per driver, not on every read', async () => {
  const ui = counting(() => [{ role: 'button', label: 'On air' }])
  const read = () =>
    readGpuiStatusBar(ui, async () => ({ sessionStatus: 'On air' }), { idWaitMs: 0 })
  for (let poll = 0; poll < 3; poll += 1) {
    assert.deepEqual(await read(), { words: 'On air', via: 'session-status' })
  }
  assert.equal(ui.idReads, 1)
})

test('a debug build keeps reading by id after a miss while the bar was not drawn', async () => {
  // First read: no bar yet, then it draws (with its id) during the fallback.
  let drawn = false
  const ui = counting(() =>
    drawn ? [{ id: 'Shell::open-health', role: 'button', label: 'Ready' }] : []
  )
  const first = await readGpuiStatusBar(
    ui,
    async () => {
      drawn = true
      return { sessionStatus: 'Ready' }
    },
    { idWaitMs: 0 }
  )
  assert.deepEqual(first, { words: 'Ready', via: 'session-status' })
  const second = await readGpuiStatusBar(ui, async () => {
    throw new Error('studio-state is not needed when the id reads')
  })
  assert.deepEqual(second, { words: 'Ready', via: 'id' })
  assert.equal(ui.idReads, 2)
})
