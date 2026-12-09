import { useContext } from 'react'

import type { SrtInputSetParams, SrtInputState } from '@/lib/backend'
import { SrtInputContext } from './srt-input-context'

// The SRT input (plan 255): the backend's setting and its camera's status as
// the Studio holds it, in a small context of its own, so the status reaches
// only the surfaces that show it (the Settings opt-in, the Sources camera
// row, Go Live). Without a provider the state is unknown and every surface
// hides it. Only the context is eager (`srt-input-context.ts`): this hook and
// the change lock (`use-srt-input-change.ts`) live with the lazy surfaces that
// use them, and the controller that reads the backend loads once it is up
// (`srt-input-host.tsx`).

export type SrtInputResult = { ok: true } | { ok: false; message: string }

export interface SrtInputControls {
  /** null until the backend answers, or on a backend without it. */
  state: SrtInputState | null
  /** The state as it is now, for code that reads it after an await (an
   * agent's Go Live decides after its preflight). */
  stateRef: { readonly current: SrtInputState | null }
  connected: boolean
  set: (params: SrtInputSetParams) => Promise<SrtInputResult>
  renewPassphrase: () => Promise<SrtInputResult>
}

const NOT_IN_THIS_STUDIO = "The SRT input isn't available in this Studio."

const SRT_INPUT_UNKNOWN: SrtInputControls = Object.freeze({
  state: null,
  stateRef: Object.freeze({ current: null }),
  connected: false,
  set: async () => ({ ok: false as const, message: NOT_IN_THIS_STUDIO }),
  renewPassphrase: async () => ({ ok: false as const, message: NOT_IN_THIS_STUDIO })
})

export { SrtInputContext }

export function useSrtInput(): SrtInputControls {
  return useContext(SrtInputContext) ?? SRT_INPUT_UNKNOWN
}
