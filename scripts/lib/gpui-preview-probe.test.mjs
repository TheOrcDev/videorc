// Unit tests for the GPUI preview probes' shared helpers.
// Run: node --test scripts/lib/gpui-preview-probe.test.mjs

import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import { gpuiPrebuiltSpawnSpec, presentedAdvance } from './gpui-preview-probe.mjs'

/** A smoke `command` that answers `native-preview-surface-status` with `ids` in turn. */
function statusReads(ids) {
  const queue = [...ids]
  const asked = []
  const command = async (name) => {
    asked.push(name)
    if (!queue.length) throw new Error('read more statuses than the test gave')
    const id = queue.shift()
    return { phase: 'presenting', presentedFrameId: id }
  }
  return { command, asked, left: () => queue.length }
}

const noWait = async () => {}

describe('presentedAdvance', () => {
  it('counts the frames the layer showed over the window', async () => {
    const reads = statusReads([100, 130])
    const result = await presentedAdvance(reads.command, 1000, { wait: noWait })
    assert.equal(result.advance, 30)
    assert.equal(result.restarted, false)
    assert.equal(reads.left(), 0)
  })

  it('reads a stuck Preview as no frames', async () => {
    const reads = statusReads([31, 31])
    const result = await presentedAdvance(reads.command, 1000, { wait: noWait })
    assert.equal(result.advance, 0)
    assert.equal(result.restarted, false)
  })

  // The 12-17 red on main: Retry (or a recreated surface with no Clips ring
  // holding the compositor) starts a new compositor run, whose frame ids
  // start again at 0. Old run 138, new run 30 read as -108: "no frames".
  it('measures a whole window on a compositor run that started again', async () => {
    const reads = statusReads([138, 30, 61])
    const result = await presentedAdvance(reads.command, 1000, { wait: noWait })
    assert.equal(result.restarted, true)
    assert.equal(result.advance, 31)
    assert.equal(result.first.presentedFrameId, 30)
    assert.equal(result.last.presentedFrameId, 61)
    assert.equal(reads.left(), 0)
  })

  it('still fails a restarted run that then shows nothing', async () => {
    const reads = statusReads([138, 30, 30])
    const result = await presentedAdvance(reads.command, 1000, { wait: noWait })
    assert.equal(result.restarted, true)
    assert.equal(result.advance, 0)
  })

  // Review of #3169: a missing id is no surface, not a run that started
  // again. (138, null, 50) passed as a restart; it fails, as before.
  it('never calls a missing id a restart', async () => {
    const reads = statusReads([138, null, 50])
    const result = await presentedAdvance(reads.command, 1000, { wait: noWait })
    assert.equal(result.restarted, false)
    assert.equal(result.restartFrames, 0)
    assert.ok(!(result.advance > 0), `advance ${result.advance} must fail`)
    assert.equal(reads.left(), 1, 'no second window')
  })

  it('names what a restarted run showed in the first window', async () => {
    const reads = statusReads([138, 4, 4])
    const result = await presentedAdvance(reads.command, 300, { wait: noWait })
    assert.equal(result.restarted, true)
    assert.equal(result.restartFrames, 4)
    assert.equal(result.advance, 0)
  })

  it('counts null ids (no native surface) as zero', async () => {
    const reads = statusReads([null, null])
    const result = await presentedAdvance(reads.command, 300, { wait: noWait })
    assert.equal(result.advance, 0)
    assert.equal(result.restarted, false)
  })

  it('waits the window it is given', async () => {
    const waited = []
    const reads = statusReads([5, 9])
    await presentedAdvance(reads.command, 300, { wait: async (ms) => waited.push(ms) })
    assert.deepEqual(waited, [300])
    assert.deepEqual(reads.asked, [
      'native-preview-surface-status',
      'native-preview-surface-status'
    ])
  })
})

describe('gpuiPrebuiltSpawnSpec', () => {
  it('runs the prebuilt app from its own folder, or builds when none is named', () => {
    assert.deepEqual(gpuiPrebuiltSpawnSpec({ VIDEORC_GPUI_APP_BINARY: '/x/debug/Videorc' }), {
      command: '/x/debug/Videorc',
      args: [],
      cwd: '/x/debug'
    })
    assert.equal(gpuiPrebuiltSpawnSpec({}), undefined)
  })
})
