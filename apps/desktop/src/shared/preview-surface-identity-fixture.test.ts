import { readFileSync } from 'node:fs'

import { describe, expect, it } from 'vitest'

import type { PreviewSurfaceCreateParams, PreviewSurfaceStatus } from './backend'
import { validateBackendEventPayload, validateBackendRpcResult } from './backend-rpc-contract'
import { validateElectronInvokeResult } from './electron-ipc-contract'

// #3114: the backend names who draws the Preview. The Electron app keeps its
// proof surface; the GPUI app draws the CPU ring itself and says so. Every
// status in the shared fixture must pass every layer that carries one, so a
// new transport or backing added to N-1 of N validators fails here.
const fixture = JSON.parse(
  readFileSync(
    new URL('../../../../protocol-fixtures/preview-surface-identity.json', import.meta.url),
    'utf8'
  )
) as {
  createParams: Record<'electron' | 'gpuiCpu', PreviewSurfaceCreateParams>
  statuses: Record<string, PreviewSurfaceStatus>
}

describe('preview surface identity fixture (#3114)', () => {
  it('keeps the Electron create without a client surface', () => {
    expect(fixture.createParams.electron.clientSurface).toBeUndefined()
    expect(fixture.createParams.gpuiCpu.clientSurface).toEqual({
      transport: 'cpu-shared-memory',
      backing: 'gpui-image'
    })
  })

  it('covers the Electron proof surface and every CPU backing', () => {
    expect(
      Object.values(fixture.statuses).map((status) => [status.transport, status.backing])
    ).toEqual([
      ['electron-proof-surface', 'electron-browser-window'],
      ['cpu-shared-memory', 'gpui-image'],
      ['cpu-shared-memory', 'wl-shm-subsurface'],
      ['cpu-shared-memory', 'x11-shm-child-window']
    ])
  })

  for (const [name, status] of Object.entries(fixture.statuses)) {
    it(`accepts ${name} as a status reply, a status event and an IPC result`, () => {
      expect(validateBackendRpcResult('preview.surface.status', status)).toEqual(status)
      expect(validateBackendEventPayload('preview.surface.status', status)).toEqual(status)
      expect(validateElectronInvokeResult('preview-surface:create', status)).toEqual(status)
    })
  }
})
