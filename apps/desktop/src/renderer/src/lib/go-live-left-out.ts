import type { StreamingSettings } from './backend'

// Plan 255 D15: only an SRT Camera's refused Retry reads this, so it lives
// apart from `go-live-exclusions.ts` and loads with the SRT input's chunk.

/** The destinations on in `saved` that `sent` leaves out: what a start left out. */
export function targetsLeftOut(saved: StreamingSettings, sent: StreamingSettings): string[] {
  // Off in either form: a failed setup turns the flag off and keeps the id.
  const on = (id: string): boolean =>
    sent.enabledTargetIds.includes(id) &&
    sent.targets.find((target) => target.id === id)?.enabled !== false
  return saved.enabledTargetIds.filter((id) => !on(id))
}
