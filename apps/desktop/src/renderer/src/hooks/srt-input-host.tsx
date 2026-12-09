import { useCallback, useEffect, useMemo, useRef, useState } from 'react'

import type { BackendClient } from '@/backendClient'
import type { SrtInputSetParams, SrtInputState } from '@/lib/backend'
import type { GoLiveStartGate } from '@/lib/go-live-start-gate'
import { OFFLINE_LOCK_REASON } from '@/lib/lock-reason'
import { SRT_NO_SIGNAL_CONFIRM, srtCameraHasNoSignal } from '@/lib/srt-input-view'
import { userErrorMessage } from '@/lib/user-error'
import type { SrtInputControls, SrtInputResult } from './use-srt-input'

// Plan 255: the SRT input's controller and the Go Live start check. The
// Studio loads this chunk once the backend is up, never in the eager shell;
// until it lands the state is unknown, as on a backend without the input.

export { targetsLeftOut } from '@/lib/go-live-left-out'

const FIRST_READ_RETRY_MS = 1_000
const MAX_READ_RETRY_MS = 10_000

type SrtStateRef = { current: SrtInputState | null }

export function useSrtInputController(
  client: BackendClient | null,
  connectionState: string,
  // The Studio's own ref, so its Go Live reads the state without a render.
  sharedStateRef?: SrtStateRef
): SrtInputControls {
  const [state, setLatestState] = useState<SrtInputState | null>(null)
  const ownStateRef = useRef<SrtInputState | null>(null)
  const stateRef = sharedStateRef ?? ownStateRef
  const setState = useCallback(
    (next: SrtInputState) => {
      stateRef.current = next
      setLatestState(next)
    },
    [stateRef]
  )
  const revision = useRef(0)
  const connected = Boolean(client) && connectionState === 'connected'

  useEffect(() => {
    if (!client || connectionState !== 'connected') return
    let active = true
    let retry: ReturnType<typeof setTimeout> | undefined
    // Every backend answers; a failed read is a passing fault. Until the
    // state is known, Go Live can't ask about the SRT Camera's signal, so
    // the read goes on until it lands.
    let known = false
    const expected = ++revision.current
    const read = (delayMs: number): void => {
      void client
        .requestTyped('srtInput.get')
        .then((value) => {
          known = true
          if (active && expected === revision.current) setState(value)
        })
        .catch((error) => {
          console.warn('[srt-input] status failed', error)
          if (!active || known) return
          retry = setTimeout(() => {
            if (!known) read(Math.min(delayMs * 2, MAX_READ_RETRY_MS))
          }, delayMs)
        })
    }
    read(FIRST_READ_RETRY_MS)
    const off = client.on('srtInput.changed', (value) => {
      known = true
      ++revision.current
      if (active) setState(value)
    })
    return () => {
      active = false
      clearTimeout(retry)
      off()
    }
  }, [client, connectionState, setState])

  const run = useCallback(
    async (
      request: (client: BackendClient) => Promise<SrtInputState>,
      action: string
    ): Promise<SrtInputResult> => {
      if (!client || connectionState !== 'connected') {
        return { ok: false, message: OFFLINE_LOCK_REASON }
      }
      const expected = ++revision.current
      try {
        const next = await request(client)
        if (expected === revision.current) setState(next)
        return { ok: true }
      } catch (error) {
        const copy = userErrorMessage(error, { action, object: 'the SRT input' })
        console.warn(`[srt-input] ${copy.title}:`, copy.raw || error)
        return { ok: false, message: copy.text }
      }
    },
    [client, connectionState, setState]
  )

  const set = useCallback(
    (params: SrtInputSetParams) =>
      run((backend) => backend.requestTyped('srtInput.set', params), 'change'),
    [run]
  )
  const renewPassphrase = useCallback(
    () => run((backend) => backend.requestTyped('srtInput.renewPassphrase'), 'renew'),
    [run]
  )

  return useMemo(
    () => ({ state, stateRef, connected, set, renewPassphrase }),
    [state, stateRef, connected, set, renewPassphrase]
  )
}

export interface SrtInputHostProps {
  client: BackendClient | null
  connectionState: string
  stateRef: SrtStateRef
  onControls: (controls: SrtInputControls) => void
}

/** Runs the controller inside the Studio and hands it the controls. */
export function SrtInputHost({
  client,
  connectionState,
  stateRef,
  onControls
}: SrtInputHostProps): null {
  const controls = useSrtInputController(client, connectionState, stateRef)
  useEffect(() => onControls(controls), [controls, onControls])
  return null
}

/**
 * Plan 255 D15: the streamer's own start (the dialog's, or a Retry) checks
 * the SRT Camera right before `session.start`, on the state as it is then:
 * the hold can run out after the dialog asked, and a Retry can come long
 * after. Built synchronously, so Go Live claims its lock in the click.
 */
export function srtStartGate(stateRef: SrtStateRef, goLiveAnyway: boolean): GoLiveStartGate {
  return {
    refusal: null,
    check: (params) =>
      !goLiveAnyway && srtCameraHasNoSignal(stateRef.current, params)
        ? SRT_NO_SIGNAL_CONFIRM.description
        : null
  }
}
