import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

import {
  LINUX_LIBRARY,
  ONNXRUNTIME_VERSION,
  assessOnnxruntimePin,
  sourceText
} from './onnxruntime-pin.mjs'

const committed = JSON.parse(
  readFileSync(new URL('../../vendor/onnxruntime/pin.json', import.meta.url), 'utf8')
)

test('the committed pin is usable', () => {
  assert.deepEqual(assessOnnxruntimePin(committed), { ok: true, problems: [] })
})

test('the pin, the library name and the backend move together', () => {
  const backend = readFileSync(
    new URL('../../crates/videorc-backend/src/ml_runtime.rs', import.meta.url),
    'utf8'
  )
  assert.match(backend, new RegExp(`PINNED_VERSION: &str = "${ONNXRUNTIME_VERSION}"`))
  assert.ok(backend.includes(`"${LINUX_LIBRARY}"`), 'ml_runtime.rs names the Linux library')
})

test('another release, a host other than Microsoft, or a bad checksum is refused', () => {
  const bumped = { ...committed, version: '1.32.0' }
  assert.equal(assessOnnxruntimePin(bumped).ok, false)
  const mirrored = {
    ...committed,
    'linux-x64': { ...committed['linux-x64'], url: 'https://example.com/onnxruntime.tgz' }
  }
  assert.match(assessOnnxruntimePin(mirrored).problems.join('\n'), /not Microsoft's/)
  const unsummed = {
    ...committed,
    'linux-x64': { ...committed['linux-x64'], sha256: 'abc' }
  }
  assert.match(assessOnnxruntimePin(unsummed).problems.join('\n'), /not a SHA-256/)
  assert.equal(assessOnnxruntimePin({ version: ONNXRUNTIME_VERSION }).ok, false)
})

test('SOURCE.txt names the archive and its checksum', () => {
  const text = sourceText(committed)
  assert.ok(text.includes(committed['linux-x64'].url))
  assert.ok(text.includes(committed['linux-x64'].sha256))
  assert.ok(text.includes('MIT'))
})
