import { useEffect, useRef, useState } from 'react'

import { captionsStopStep, type CaptionsStopRequests } from '@/lib/captions-ui'

/**
 * Asks for `captions.stop` until captions are off: at once, then once a
 * second for as long as `wanted` holds. Answers whether the stop is overdue,
 * so the Captions page can say the microphone is still heard.
 */
export function useCaptionsStop({
  wanted,
  canAsk,
  stop
}: {
  wanted: boolean
  canAsk: boolean
  stop: () => Promise<void>
}): boolean {
  const requestsRef = useRef<CaptionsStopRequests>({})
  const stopRef = useRef(stop)
  stopRef.current = stop
  const [overdue, setOverdue] = useState(false)
  const [turn, setTurn] = useState(0)

  useEffect(() => {
    const step = captionsStopStep(requestsRef.current, {
      wanted,
      canAsk,
      nowMs: performance.now()
    })
    requestsRef.current = step.requests
    setOverdue(step.overdue)
    // A refusal is answered by asking again.
    if (step.ask) void stopRef.current().catch(() => {})
    if (step.againInMs === null) return
    const timer = setTimeout(() => setTurn((current) => current + 1), step.againInMs)
    return () => clearTimeout(timer)
  }, [canAsk, turn, wanted])

  return overdue
}
