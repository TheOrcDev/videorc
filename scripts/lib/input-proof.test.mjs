import assert from 'node:assert/strict'
import test from 'node:test'

import { renderInputSummary, verdictsFor } from './input-proof.mjs'

const shots = { dark: 'a.png', light: 'b.png', contrast: 'c.png' }

test('a line passes only with its check passed and all three shots', () => {
  const verdicts = verdictsFor([
    {
      id: 'tooltip-health',
      rows: [
        { row: 'P037', title: 'Tooltip "Open Health"', verb: 'hover' },
        { row: 'P038', title: 'Unjudged', verb: 'hover' }
      ],
      shots,
      result: { checks: [{ row: 'P037', pass: true, detail: 'tooltip "Open Health"' }] }
    },
    {
      id: 'tab-sidebar',
      rows: [{ row: 'P017', title: 'Row shortcut chips', verb: 'tab' }],
      shots: { dark: 'a.png', light: null, contrast: 'c.png' },
      result: { checks: [{ row: 'P017', pass: false, detail: 'chip not in the tree' }] }
    },
    {
      id: 'broken',
      rows: [{ row: 'P111', title: 'Space key', verb: 'keyboard' }],
      shots: {},
      result: null,
      error: 'The main window closed.'
    }
  ])
  assert.deepEqual(
    verdicts.map((v) => [v.row, v.pass, v.why]),
    [
      ['P037', true, 'ok'],
      ['P038', false, 'no check for this line'],
      ['P017', false, 'chip not in the tree; missing shot: light'],
      [
        'P111',
        false,
        'state not reached: The main window closed.; no check for this line; missing shot: dark, light, contrast'
      ]
    ]
  )
})

test('the summary counts the passes and escapes table cells', () => {
  const text = renderInputSummary({
    title: 'Batch',
    binary: '/x/Videorc',
    verdicts: [
      {
        row: 'P037',
        title: 'Tooltip | Health',
        verb: 'hover',
        state: 's',
        detail: 'ok',
        pass: true,
        why: 'ok'
      }
    ]
  })
  assert.match(text, /PASS 1 \/ FAIL 0 of 1\./)
  assert.match(text, /\| P037 \| Tooltip \\\| Health \| hover \| s \| ok \| PASS \| ok \|/)
  assert.match(text, /`\/x\/Videorc`/)
})
