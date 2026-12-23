import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { load } from 'js-yaml'

test('Windows startup incident job timeout leaves headroom for a cold main build', () => {
  const windows = load(
    readFileSync(new URL('../../.github/workflows/windows.yml', import.meta.url), 'utf8')
  )
  assert.equal(windows.jobs.incident['timeout-minutes'], 80)
})
