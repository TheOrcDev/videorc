// @vitest-environment happy-dom
import { act, createElement } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { CAPTIONS_STOP_RETRY_MS } from '@/lib/captions-ui'

import { useCaptionsStop } from './use-captions-stop'
;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

let overdue = false
function Probe(props: Parameters<typeof useCaptionsStop>[0]): null {
  overdue = useCaptionsStop(props)
  return null
}

let root: Root | null = null
const render = async (props: Parameters<typeof useCaptionsStop>[0]): Promise<void> => {
  root ??= createRoot(document.createElement('div'))
  await act(async () => root?.render(createElement(Probe, props)))
}
const wait = (ms: number): Promise<void> =>
  act(async () => void (await vi.advanceTimersByTimeAsync(ms)))

beforeEach(() => {
  vi.useFakeTimers()
})
afterEach(async () => {
  await act(async () => root?.unmount())
  root = null
  vi.useRealTimers()
})

describe('useCaptionsStop', () => {
  // One refused stop used to be the last one: the page read Off while the
  // microphone kept going to the service.
  it('repeats a refused stop until captions are off', async () => {
    const stop = vi.fn(async () => {
      throw new Error('captions.stop failed')
    })
    await render({ wanted: true, canAsk: true, stop })
    expect(stop).toHaveBeenCalledTimes(1)
    expect(overdue).toBe(false)

    await wait(CAPTIONS_STOP_RETRY_MS)
    expect(stop).toHaveBeenCalledTimes(2)
    expect(overdue).toBe(true)
    for (let second = 0; second < 3; second += 1) await wait(CAPTIONS_STOP_RETRY_MS)
    expect(stop).toHaveBeenCalledTimes(5)

    // The backend says captions are off: nothing more is asked.
    await render({ wanted: false, canAsk: true, stop })
    expect(overdue).toBe(false)
    await wait(CAPTIONS_STOP_RETRY_MS * 5)
    expect(stop).toHaveBeenCalledTimes(5)
  })

  it('waits for the request on its way, and says the stop is overdue', async () => {
    const stop = vi.fn(async () => {})
    await render({ wanted: true, canAsk: true, stop })
    await render({ wanted: true, canAsk: false, stop })
    await wait(CAPTIONS_STOP_RETRY_MS * 5)
    expect(stop).toHaveBeenCalledTimes(1)
    expect(overdue).toBe(true)
    await render({ wanted: true, canAsk: true, stop })
    expect(stop).toHaveBeenCalledTimes(2)
  })
})
