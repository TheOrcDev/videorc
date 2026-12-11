import { createContext } from 'react'

import type { SrtInputControls } from './use-srt-input'

// Plan 255: the only SRT input piece in the eager bundle, the context the
// Studio provides. null until the controller's chunk lands; `useSrtInput`
// (lazy surfaces only) reads null as unknown.
export const SrtInputContext = createContext<SrtInputControls | null>(null)
