/**
 * Verdicts for the input harness's proof runner (`scripts/proof-linux-input.mjs`).
 * A line passes when its state ran, `act`'s check for it passed and the
 * state has its dark, light and Increase Contrast shots. A line `act` gave
 * no check for fails by name: a run never ticks a line it did not judge.
 */
import { PROOF_LOOKS } from './parity-proof.mjs'

/** One verdict per row of every state: `{ row, title, verb, state, pass, why }`. */
export function verdictsFor(states) {
  const verdicts = []
  for (const state of states) {
    const checks = new Map((state.result?.checks ?? []).map((check) => [check.row, check]))
    const missingShots = PROOF_LOOKS.filter((look) => !state.shots?.[look])
    for (const spec of state.rows ?? []) {
      const reasons = []
      if (state.error) reasons.push(`state not reached: ${String(state.error).slice(0, 120)}`)
      const check = checks.get(spec.row)
      if (!check) reasons.push('no check for this line')
      else if (!check.pass) reasons.push(check.detail || 'check failed')
      if (missingShots.length > 0) reasons.push(`missing shot: ${missingShots.join(', ')}`)
      verdicts.push({
        row: spec.row,
        title: spec.title,
        verb: spec.verb,
        state: state.id,
        detail: check?.detail ?? '',
        pass: reasons.length === 0,
        why: reasons.join('; ') || 'ok'
      })
    }
  }
  return verdicts
}

const cell = (text) =>
  String(text ?? '')
    .replaceAll('|', '\\|')
    .replaceAll('\n', ' ')

/** The summary a docs batch cites: what a pass means, then one row per line. */
export function renderInputSummary({ title, verdicts, binary = null }) {
  const passed = verdicts.filter((verdict) => verdict.pass).length
  return [
    `# ${title}`,
    '',
    `${binary ? `Binary \`${binary}\`. ` : ''}Each line's state was driven through the GPUI app's own UI driver`,
    '(`ui-key`, `ui-click`, `ui-drag`, `ui-hover`, smoke commands and backend overrides), never synthetic OS input,',
    "and read back from the window's accessibility tree (`ui-tree`, the AccessKit tree the AT-SPI adapter publishes).",
    'A line passes when its check passed and the state has dark, light and Increase Contrast shots.',
    '',
    `PASS ${passed} / FAIL ${verdicts.length - passed} of ${verdicts.length}.`,
    '',
    '| Row | Control | Input | State | What the tree showed | Verdict | Why |',
    '| --- | --- | --- | --- | --- | --- | --- |',
    ...verdicts.map(
      (v) =>
        `| ${v.row} | ${cell(v.title)} | ${v.verb ?? ''} | ${v.state} | ${cell(v.detail)} | ${v.pass ? 'PASS' : 'FAIL'} | ${cell(v.why)} |`
    ),
    ''
  ].join('\n')
}
