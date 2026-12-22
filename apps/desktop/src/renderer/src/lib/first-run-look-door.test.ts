import { describe, expect, it, vi } from 'vitest'

import { warmFirstRunLook, withFirstRunLook } from './first-run-look-door'

describe('withFirstRunLook', () => {
  it('waits for the helpers once, then runs inside the call', async () => {
    const order: string[] = []
    const bothRan = new Promise<void>((resolve) => {
      withFirstRunLook(() => order.push('first'))
      withFirstRunLook(() => {
        order.push('second')
        resolve()
      })
    })
    // The setup chunk is still loading: nothing has run yet.
    expect(order).toEqual([])
    // Wait for the load itself: a busy machine can need over a second for it.
    await bothRan
    expect(order).toEqual(['first', 'second'])

    // Loaded: a look choice is applied inside its own press, so React draws
    // it before the next press and that press builds on it.
    const run = vi.fn()
    withFirstRunLook(run)
    expect(run).toHaveBeenCalledTimes(1)
    expect(run.mock.calls[0][0].firstRunLookPatch).toBeTypeOf('function')
  })

  it('warming is safe to repeat', async () => {
    warmFirstRunLook()
    warmFirstRunLook()
    // On its own this test starts with nothing loaded: wait for the helpers.
    await new Promise<void>((resolve) => withFirstRunLook(() => resolve()))
    const run = vi.fn()
    withFirstRunLook(run)
    expect(run).toHaveBeenCalledTimes(1)
  })
})
