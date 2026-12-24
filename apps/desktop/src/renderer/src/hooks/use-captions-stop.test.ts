// @vitest-environment happy-dom
import { act, createElement } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { CAPTIONS_STOP_RETRY_MS, useCaptionsStop } from './use-captions-stop'
import { useHeldFor } from './use-held-for'
;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

let late = false
type Props = { wanted: boolean; canAsk: boolean; stop: () => Promise<void> }
function Probe({ wanted, canAsk, stop }: Props): null {
  useCaptionsStop(wanted, canAsk, stop)
  late = useHeldFor(wanted, CAPTIONS_STOP_RETRY_MS)
  return null
}

let root: Root | null = null
const render = async (props: Props): Promise<void> => {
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
    expect(late).toBe(false)

    await wait(CAPTIONS_STOP_RETRY_MS)
    expect(stop).toHaveBeenCalledTimes(2)
    expect(late).toBe(true)
    await wait(CAPTIONS_STOP_RETRY_MS * 3)
    expect(stop).toHaveBeenCalledTimes(5)

    // The backend says captions are off: nothing more is asked.
    await render({ wanted: false, canAsk: true, stop })
    expect(late).toBe(false)
    await wait(CAPTIONS_STOP_RETRY_MS * 5)
    expect(stop).toHaveBeenCalledTimes(5)
  })

  // Every request goes out and comes back (`canAsk`), as in the Studio.
  it('waits for the request on its way, then a second, and the stop reads late', async () => {
    const stop = vi.fn(async () => {})
    await render({ wanted: true, canAsk: true, stop })
    await render({ wanted: true, canAsk: false, stop })
    await wait(CAPTIONS_STOP_RETRY_MS * 5)
    expect(stop).toHaveBeenCalledTimes(1)
    expect(late).toBe(true)
    await render({ wanted: true, canAsk: true, stop })
    expect(stop).toHaveBeenCalledTimes(1)
    await wait(CAPTIONS_STOP_RETRY_MS)
    expect(stop).toHaveBeenCalledTimes(2)
  })

  it('asks at once when a start is out of the way', async () => {
    const stop = vi.fn(async () => {})
    await render({ wanted: true, canAsk: false, stop })
    expect(stop).not.toHaveBeenCalled()
    await render({ wanted: true, canAsk: true, stop })
    expect(stop).toHaveBeenCalledTimes(1)
  })

  // Off, on and off again, or a new connection: ask at once, and count anew.
  it('starts over when a stop is wanted again', async () => {
    const stop = vi.fn(async () => {})
    await render({ wanted: true, canAsk: true, stop })
    await wait(CAPTIONS_STOP_RETRY_MS)
    await render({ wanted: false, canAsk: true, stop })
    await render({ wanted: true, canAsk: true, stop })
    expect(stop).toHaveBeenCalledTimes(3)
    expect(late).toBe(false)
    await wait(CAPTIONS_STOP_RETRY_MS)
    expect(stop).toHaveBeenCalledTimes(4)
  })
})
