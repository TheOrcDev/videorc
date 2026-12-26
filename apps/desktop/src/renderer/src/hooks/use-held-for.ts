import { useEffect, useState } from 'react'

/** Whether `holds` has been true for `ms` without a break. */
export function useHeldFor(holds: boolean, ms: number): boolean {
  const [held, setHeld] = useState(false)
  useEffect(() => {
    if (!holds) return
    const timer = setTimeout(() => setHeld(true), ms)
    return () => {
      clearTimeout(timer)
      setHeld(false)
    }
  }, [holds, ms])
  return holds && held
}
