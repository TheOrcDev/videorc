import { useState } from 'react'

import type { SrtInputResult } from './use-srt-input'

// Plan 255: the change lock the Settings opt-in and the Sources camera row
// share. Only those lazy surfaces import it, so it stays out of the eager
// bundle.

/** One change at a time from a surface: its pending lock and its refusal. */
export interface SrtInputChange {
  pending: boolean
  problem: string | null
  /** Resolves once the change settles: true when it went through. */
  run: (task: () => Promise<SrtInputResult>, cameraListChanges: boolean) => Promise<boolean>
  /** Forgets the last refusal (a dialog that showed it closed). */
  reset: () => void
}

/**
 * Runs a change from the opt-in or the camera row. A change that adds,
 * removes or renames the camera entry has the camera list read again.
 */
export function useSrtInputChange(onCameraListChanged: () => unknown): SrtInputChange {
  const [pending, setPending] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  const run = async (
    task: () => Promise<SrtInputResult>,
    cameraListChanges: boolean
  ): Promise<boolean> => {
    setPending(true)
    setProblem(null)
    try {
      const result = await task()
      if (!result.ok) setProblem(result.message)
      else if (cameraListChanges) void onCameraListChanged()
      return result.ok
    } finally {
      setPending(false)
    }
  }
  return { pending, problem, run, reset: () => setProblem(null) }
}
