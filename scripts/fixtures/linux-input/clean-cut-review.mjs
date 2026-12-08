// Linux proof of P1244: in a Clean cut review, words dragged across are a
// selection, "Cut selection" (and Backspace) cuts them: a manual cut joins
// the list, Undo comes on and the selection is gone. Fake data only: a fake
// signed-in Premium account with cloud AI and consent, one fake recording, a
// ready job with no removals and a ten-word transcript, all answered through
// backend-mitm (run with --mitm). The cut is a draft: nothing is saved or
// rendered. Acts only inside the lab (`labOnlyProblem`).
//
//   videorc-lab --size 1920x2800 -- pnpm proof:linux-input -- --mitm \
//     --scenarios scripts/fixtures/linux-input/clean-cut-review.mjs --out <dir>

import { labOnlyProblem } from '../../lib/linux-headless-lab-guard.mjs'

const said = (node) =>
  node ? `${node.role} "${node.label}"${node.enabled === false ? ' (disabled)' : ''}` : 'no node'
const AT = '2026-12-05T10:00:00Z'
const SESSION = 'lab-clean-1'
const JOB = 'lab-job-1'
const WORDS = 'so today we are going to build a tiny synth'.split(' ')

/** Every node of the raw tree (with bounds and enabled). */
function rawNodes(tree) {
  const out = []
  const walk = (node) => {
    if (!node) return
    out.push(node)
    for (const child of node.children ?? []) walk(child)
  }
  walk(tree?.tree ?? tree)
  return out
}
const node = (tree, test) => rawNodes(tree).find(test)

const recording = {
  id: SESSION,
  title: 'Lab synth take',
  startedAt: AT,
  endedAt: '2026-12-05T10:00:10Z',
  status: 'completed',
  mode: 'record',
  outputPath: `/nonexistent/${SESSION}.mp4`,
  mp4Path: `/nonexistent/${SESSION}.mp4`,
  container: 'mp4',
  durationMs: 10000,
  healthEventCount: 0,
  sessionLogCount: 0,
  aiArtifactCount: 0,
  commentCount: 0
}
const job = {
  id: JOB,
  sourceSessionId: SESSION,
  mode: 'clean',
  state: 'ready',
  progress: 1,
  edlRevision: 1,
  edlSummary: { durationMs: 10000, keptMs: 10000, removalCount: 0, byKind: [] },
  createdAt: AT,
  updatedAt: AT
}
const edl = {
  version: 1,
  sourceIdentity: { path: `/nonexistent/${SESSION}.mp4`, sizeBytes: 1000 },
  frameRate: { num: 30, den: 1 },
  durationMs: 10000,
  removals: [],
  stats: { keptMs: 10000, byKind: [] }
}
const transcript = {
  jobId: JOB,
  words: WORDS.map((text, i) => ({ text, startMs: i * 900, endMs: i * 900 + 700 })),
  segments: [{ id: 'seg-1', startMs: 0, endMs: WORDS.length * 900 }]
}
const ok = (payload) => ({ ok: true, payload })

export const launch = {
  initOverrides: {
    'account.get': ok({ status: 'signed-in' }),
    'entitlements.get': {
      patch: {
        tier: 'premium',
        capabilities: [
          { featureId: 'live-cohost', state: 'enabled' },
          { featureId: 'cloud-ai', state: 'enabled' }
        ]
      }
    },
    'ui.settings.get': { patch: { entries: { 'videorc.aiConsent': '1' } } },
    'sessions.list': ok({ items: [recording] }),
    'cleanCut.list': ok([job]),
    'cleanCut.get': ok({ sessionId: SESSION, jobs: [{ job, edl }] }),
    'cleanCut.transcript': ok(transcript)
  }
}

export const scenarios = [
  {
    id: 'p1244-cut-selection',
    rows: [{ row: 'P1244', title: '"Cut selection" (Backspace/Delete)', verb: 'drag' }],
    setup: [{ rpc: launch.initOverrides }],
    act: async (_h, { ui, sleep, command, mitm }) => {
      const problem = labOnlyProblem(process.env)
      if (problem) throw new Error(`refused: ${problem}`)
      await ui.openTab('library')
      await sleep(400)
      await ui.openTab('ai')
      await sleep(1500)
      await command('ui-click', { label: 'Clean cut', role: 'tab' }).catch(() => {})
      await sleep(800)
      // Sidekick reads the account as it starts; the fake account's change
      // has it read the account and the open tab again.
      await mitm.push('account.changed', {})
      await sleep(2000)
      await command('ui-click', { label: 'Review', role: 'button' }).catch(() => {})
      await sleep(2500)
      const cutButton = (tree) =>
        node(tree, (n) => n.role === 'button' && n.label === 'Cut selection')
      const undoButton = (tree) => node(tree, (n) => n.role === 'button' && n.label === 'Undo')
      const opened = await ui.tree()
      const before = cutButton(opened)
      const undoBefore = undoButton(opened)
      if (!before?.bounds) {
        return {
          checks: [
            { row: 'P1244', pass: false, detail: `the review did not open: ${said(before)}` }
          ]
        }
      }
      // The transcript's words run one line below the toolbar ("so today we
      // are going …"; the words are text, not nodes): a drag from "today" to
      // "going", as a person selects them.
      const y = before.bounds.y + 71
      await ui.drag(before.bounds.x + 42, y, before.bounds.x + 160, y, { steps: 12 })
      await sleep(800)
      const selected = cutButton(await ui.tree())
      // Backspace cuts the selection (the button's key).
      await command('ui-key', { key: 'Backspace' })
      await sleep(1200)
      const after = await ui.tree()
      const cutAfter = cutButton(after)
      const undoAfter = undoButton(after)
      const pass =
        before.enabled === false &&
        undoBefore?.enabled === false &&
        selected?.enabled !== false &&
        cutAfter?.enabled === false &&
        undoAfter?.enabled !== false
      return {
        checks: [
          {
            row: 'P1244',
            pass,
            detail: `review open: ${said(before)}, ${said(undoBefore)}; dragged "today" to "going": ${said(selected)}; Backspace: ${said(cutAfter)}, ${said(undoAfter)} (the cut words struck through and "1 cut": the shots)`
          }
        ]
      }
    }
  }
]
