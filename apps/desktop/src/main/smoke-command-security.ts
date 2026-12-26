import { randomBytes, timingSafeEqual } from 'node:crypto'
import { lstatSync, realpathSync, statSync } from 'node:fs'
import type { IncomingMessage, ServerResponse } from 'node:http'
import { isAbsolute } from 'node:path'

import type {
  CommentsSendOperation,
  CommentsSnapshotDelta,
  CommentsViewSnapshot,
  LiveChatSnapshot
} from '../shared/backend'
import { MAX_COMMENTS_SNAPSHOT_MESSAGES } from '../shared/comments-snapshot-delta'
import { validateElectronInvokeArgs } from '../shared/electron-ipc-contract'
import { isStreamPlatform } from '../shared/stream-platforms'
import { parseCommentsViewMode } from './comments-command-broker'
import { isPathInsideAnyRoot } from './managed-asset-paths'

const MAX_PARAM_DEPTH = 8
const MAX_PARAM_KEYS = 2_000
// Full Comments fixtures use the existing IPC node ceiling. The HTTP byte
// ceiling, smoke depth/prototype policy and every other command budget remain
// unchanged; ordinary delta requests still use MAX_PARAM_KEYS.
const MAX_COMMENTS_FIXTURE_KEYS = 100_000
const MAX_REQUEST_BODY_BYTES = 1024 * 1024
const MAX_SMOKE_RESOURCE_PATH_LENGTH = 4_096
const SMOKE_PREVIEW_FRAME_ORIGIN = 'videorc-asset://smoke-preview/frame.svg'

export const SMOKE_COMMAND_NAMES = new Set([
  'app-quit',
  'apply-native-preview-host-commands',
  'authorize-smoke-resource',
  // Plan 232: the frame counters of the HTML overlay host, for the measured cost.
  'html-overlay-stats',
  'import-takeover-image',
  'backend-debug-rpc',
  'blank-main-window',
  'capture-page',
  'set-page-zoom',
  'capture-page-alpha',
  'close-backdrop-window',
  'comments-window-authority-probe',
  'comments-window-capture-page',
  'comments-window-click-message',
  'comments-window-context-click-link',
  'comments-window-close',
  'comments-window-command-trace',
  // Plan 225 C4: the person card fixture and its geometry.
  'comments-window-community-fixture',
  'comments-window-person-card',
  'comments-window-layout-metrics',
  'comments-window-open',
  'comments-window-push-delta',
  'comments-window-push-snapshot',
  'comments-window-reader-state',
  'comments-window-route-send-result',
  'comments-window-seed-cohost',
  'comments-window-seed-dashboard',
  'comments-window-seed-viewers',
  'comments-window-set-bounds',
  'comments-window-set-command-fixture',
  'comments-window-set-theme',
  'comments-window-set-highlight-anchor',
  'comments-window-set-auto-show-activity',
  // Hide from stream and the marker of the invisibility smoke (plan 215 C5).
  'comments-window-set-hidden-from-stream',
  'comments-window-set-smoke-marker',
  'comments-window-set-view-mode',
  'comments-window-state',
  'comments-window-submit-message',
  'comments-window-toggle',
  'captions-window-close',
  'captions-window-open',
  'captions-window-set-bounds',
  'captions-window-state',
  'destroy-native-preview-surface',
  'drain-native-preview-host-commands',
  'dispatch-preview-shortcut',
  'enable-synthetic-source',
  'eval-js',
  'exercise-main-present-pump-reconnect',
  'exercise-main-present-scene-mismatch',
  'exercise-native-preview-proof-fallback',
  'exercise-native-preview-scene',
  'exercise-native-preview-scene-after-surface-loss',
  'exercise-native-preview-scene-background',
  'exercise-preview-click-focus',
  'focused-window',
  'heal-main-window',
  'inspect-native-preview-bootstrap',
  'inspect-native-preview-live-background',
  'inspect-backend-state-isolation',
  'inspect-packaged-bundled-background',
  'inspect-native-preview-runtime',
  'inspect-preview-stage-badges',
  'import-smoke-background',
  'import-smoke-scheduled-thumbnail',
  'ipc-send-counts',
  'main-present-pump-diagnostics',
  'main-window-blur',
  'main-window-focus',
  'main-window-id',
  'main-window-set-bounds',
  'main-window-simple-fullscreen',
  'main-window-state',
  'measure-native-preview-surface',
  'measure-preview-motion',
  'memory-infra-dump',
  'minimize-window',
  'move-window',
  'native-preview-surface-status',
  'notes-window-close',
  'notes-window-open',
  'notes-window-save-document',
  'notes-window-set-bounds',
  'notes-window-state',
  'open-backdrop-window',
  'open-layout-tab',
  'open-tab',
  'preview-lifecycle-allow-app-quit',
  'preview-lifecycle-attempt-app-quit',
  'preview-surface-sample',
  'preview-surface-scene-state',
  'preview-window-close',
  'preview-window-open',
  'preview-window-os-close',
  'preview-window-report-dock-slot',
  'preview-window-report-permission-required',
  'preview-window-set-bounds',
  'preview-window-set-dock-overlay',
  'preview-window-set-mode',
  'preview-window-state',
  'preview-window-toggle',
  'proof-window-state',
  'raise-window',
  'resize-window',
  'restore-native-preview-driver',
  'restore-window',
  'resume-native-preview-surface',
  'scroll-studio',
  'select-camera-device',
  'select-camera-shape',
  'select-layout-preset',
  'send-input-to-proof-surface',
  'select-screen-device',
  'set-vibrancy',
  'suspend-native-preview-surface',
  'window-bounds-storm',
  'window-glass-state',
  'windows-preview-os-input-probe',
  'windows-d3d11-preview-harness',
  'windows-live-audio-harness'
])

/**
 * Debug RPCs that an authenticated dev smoke harness may ask Electron main to
 * dispatch with its private backend credential. Keeping this list separate
 * from the ordinary backend method surface prevents the smoke command server
 * from becoming a generic admin proxy.
 */
export const SMOKE_BACKEND_RPC_METHOD_NAMES = new Set([
  'audio.test.disconnect',
  'audio.test.inject-pcm',
  'captions.test.inject-audio',
  'captions.test.snapshot',
  // Read-only: the backend room's last published presentation (the
  // cloud-parity smokes on the GPUI app).
  'cloud.room.presentation.get',
  // Plan 168 S-C5: `smoke:buddy-pet` registers its synthetic pack the way
  // main does after copying a folder (admin only in the backend).
  'cohost.pet.import',
  'compositor.scene.update',
  // Read-only. The preview lifecycle and window probes check which transport
  // and backing the backend reports (Windows D3D11/fallback, Linux proof
  // surface); without it `probe:preview-lifecycle:linux` failed every run
  // (Linux plan 0020).
  'diagnostics.stats',
  'encoder_bridge.synthetic_record',
  'recording.start_test',
  // Plan 274 S9: where `smoke:point` says the pointer is (debug backend).
  'test.focusZoom.pointer',
  // P396: the join chime, rung as a join request rings it (debug backend).
  'test.joinChime.ring'
])

export type ValidatedSmokeBackendRpcRequest = {
  method: string
  params: Record<string, unknown>
  timeoutMs: number
}

export type SmokeResourceAuthorization = {
  // `input-directory`: a folder to import (plan 232, an HTML overlay).
  kind: 'input-file' | 'input-directory' | 'output-directory'
  path: string
}

function validSmokeResourcePath(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    value.length > 0 &&
    value.length <= MAX_SMOKE_RESOURCE_PATH_LENGTH &&
    value.trim() === value &&
    !value.includes('\0') &&
    isAbsolute(value)
  )
}

/**
 * Grants smoke fixtures access only to objects rooted in the per-run smoke
 * state directory. The canonical path is returned so later filesystem use is
 * not redirected through a symlink that was accepted here.
 */
export function validateSmokeResourceAuthorization(
  params: Record<string, unknown>,
  stateDirectory: string | undefined
): SmokeResourceAuthorization {
  if (
    !validSmokeResourcePath(stateDirectory) ||
    Object.keys(params).length !== 2 ||
    !validSmokeResourcePath(params.path) ||
    (params.kind !== 'input-file' &&
      params.kind !== 'input-directory' &&
      params.kind !== 'output-directory')
  ) {
    throw new Error('Invalid smoke resource authorization request.')
  }

  let canonicalRoot: string
  let canonicalPath: string
  let rootStats: ReturnType<typeof statSync>
  let pathStats: ReturnType<typeof statSync>
  try {
    if (lstatSync(stateDirectory).isSymbolicLink()) {
      throw new Error('Smoke state directory cannot be a symbolic link.')
    }
    if (lstatSync(params.path).isSymbolicLink()) {
      throw new Error('Smoke resource cannot be a symbolic link.')
    }
    canonicalRoot = realpathSync(stateDirectory)
    canonicalPath = realpathSync(params.path)
    rootStats = statSync(canonicalRoot)
    pathStats = statSync(canonicalPath)
  } catch (error) {
    if (error instanceof Error && /symbolic link/.test(error.message)) {
      throw error
    }
    throw new Error('Smoke resource path does not exist or cannot be inspected.', {
      cause: error
    })
  }

  if (!rootStats.isDirectory()) {
    throw new Error('Smoke state path must be a directory.')
  }
  const insideStateDirectory =
    canonicalPath === canonicalRoot || isPathInsideAnyRoot(canonicalPath, [canonicalRoot])
  if (!insideStateDirectory) {
    throw new Error('Smoke resource must be inside the smoke state directory.')
  }
  if (params.kind === 'input-file' && !pathStats.isFile()) {
    throw new Error('Smoke input resource must be a regular file.')
  }
  if (params.kind === 'output-directory' && !pathStats.isDirectory()) {
    throw new Error('Smoke output resource must be a directory.')
  }
  if (params.kind === 'input-directory' && !pathStats.isDirectory()) {
    throw new Error('Smoke input directory resource must be a directory.')
  }

  return { kind: params.kind, path: canonicalPath }
}

export function validateSmokeBackendRpcRequest(
  value: Record<string, unknown>
): ValidatedSmokeBackendRpcRequest | null {
  if (
    typeof value.method !== 'string' ||
    !SMOKE_BACKEND_RPC_METHOD_NAMES.has(value.method) ||
    !value.params ||
    typeof value.params !== 'object' ||
    Array.isArray(value.params) ||
    Object.getPrototypeOf(value.params) !== Object.prototype
  ) {
    return null
  }
  const requestedTimeout = value.timeoutMs
  if (
    requestedTimeout !== undefined &&
    (typeof requestedTimeout !== 'number' ||
      !Number.isFinite(requestedTimeout) ||
      requestedTimeout < 1 ||
      requestedTimeout > 5 * 60_000)
  ) {
    return null
  }
  return {
    method: value.method,
    params: value.params as Record<string, unknown>,
    timeoutMs: requestedTimeout ?? 15_000
  }
}

/** Minimal command surface used by packaged preview/recording acceptance gates. */
export const PACKAGED_SMOKE_COMMAND_NAMES = new Set([
  'app-quit',
  'captions-window-open',
  'captions-window-set-bounds',
  'comments-window-open',
  'comments-window-set-bounds',
  // Hide from stream for the Windows stream smoke, and the marker of the
  // packaged invisibility smoke (plan 215 C3, C5).
  'comments-window-set-hidden-from-stream',
  'comments-window-set-smoke-marker',
  'destroy-native-preview-surface',
  'drain-native-preview-host-commands',
  'exercise-main-present-pump-reconnect',
  'exercise-native-preview-scene',
  'exercise-native-preview-scene-after-surface-loss',
  'exercise-native-preview-scene-background',
  'inspect-native-preview-bootstrap',
  'inspect-native-preview-runtime',
  'inspect-preview-stage-badges',
  'inspect-packaged-bundled-background',
  'measure-native-preview-surface',
  'main-window-focus',
  'main-window-set-bounds',
  'minimize-window',
  'move-window',
  'native-preview-surface-status',
  'notes-window-open',
  'notes-window-save-document',
  'notes-window-set-bounds',
  'open-tab',
  'preview-window-state',
  'preview-window-open',
  'resize-window',
  'restore-window',
  'resume-native-preview-surface',
  'suspend-native-preview-surface',
  // Renderer source selection for the packaged D3D11 preview gate. It only
  // selects a screen the harness can already start over its own backend
  // connection, and refuses outside VIDEORC_WINDOWS_D3D11_PREVIEW_SMOKE=1.
  'windows-d3d11-preview-harness',
  'windows-live-audio-harness'
])

export type ValidatedSmokeCommand = {
  command: string
  params: Record<string, unknown>
}

export type SmokeCommandRequestOptions = {
  capability: string
  allowedCommands?: ReadonlySet<string>
  runCommand: (command: string, params: Record<string, unknown>) => Promise<unknown>
}

export function smokeCommandServerAllowed(
  enabled: boolean,
  packaged: boolean,
  packagedHarnessCapability?: string
): boolean {
  return enabled && (!packaged || smokeCommandCapabilityValid(packagedHarnessCapability))
}

export function createSmokeCommandCapability(): string {
  return randomBytes(32).toString('base64url')
}

export function smokeCommandCapabilityValid(value: unknown): value is string {
  return typeof value === 'string' && /^[A-Za-z0-9_-]{43}$/.test(value)
}

export function smokePreviewFrameUrl(maxWidth?: number): string {
  const url = new URL(SMOKE_PREVIEW_FRAME_ORIGIN)
  if (typeof maxWidth === 'number' && Number.isFinite(maxWidth) && maxWidth > 0) {
    url.searchParams.set('maxWidth', String(Math.max(1, Math.round(maxWidth))))
  }
  return url.toString()
}

export function smokeRequestAuthorized(
  authorizationHeader: string | string[] | undefined,
  capability: string
): boolean {
  if (
    !capability ||
    typeof authorizationHeader !== 'string' ||
    !authorizationHeader.startsWith('Bearer ')
  ) {
    return false
  }
  const supplied = Buffer.from(authorizationHeader.slice('Bearer '.length), 'utf8')
  const expected = Buffer.from(capability, 'utf8')
  return supplied.length === expected.length && timingSafeEqual(supplied, expected)
}

function validateJsonValue(
  value: unknown,
  depth: number,
  keyBudget: { remaining: number }
): boolean {
  if (depth > MAX_PARAM_DEPTH) {
    return false
  }
  if (value === null || ['string', 'boolean'].includes(typeof value)) {
    return true
  }
  if (typeof value === 'number') {
    return Number.isFinite(value)
  }
  if (Array.isArray(value)) {
    keyBudget.remaining -= value.length
    return (
      keyBudget.remaining >= 0 &&
      value.every((entry) => validateJsonValue(entry, depth + 1, keyBudget))
    )
  }
  if (!value || typeof value !== 'object' || Object.getPrototypeOf(value) !== Object.prototype) {
    return false
  }
  const entries = Object.entries(value)
  keyBudget.remaining -= entries.length
  return (
    keyBudget.remaining >= 0 &&
    entries.every(
      ([key, entry]) =>
        key !== '__proto__' &&
        key !== 'constructor' &&
        key !== 'prototype' &&
        validateJsonValue(entry, depth + 1, keyBudget)
    )
  )
}

function plainRecord(value: unknown): value is Record<string, unknown> {
  return (
    Boolean(value) && typeof value === 'object' && Object.getPrototypeOf(value) === Object.prototype
  )
}

function onlyFields(value: Record<string, unknown>, fields: readonly string[]): boolean {
  return Object.keys(value).every((key) => fields.includes(key))
}

function nonEmptyString(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0
}

function validCommentsSendReceipt(
  value: unknown,
  sessionId: string | undefined
): value is CommentsSendOperation {
  if (
    !plainRecord(value) ||
    !onlyFields(value, [
      'id',
      'sessionId',
      'text',
      'phase',
      'destinations',
      'createdAt',
      'updatedAt'
    ])
  )
    return false
  return (
    nonEmptyString(value.id) &&
    nonEmptyString(value.sessionId) &&
    value.sessionId === sessionId &&
    typeof value.text === 'string' &&
    typeof value.phase === 'string' &&
    ['sending', 'sent', 'partial', 'failed', 'delivery-unknown'].includes(value.phase) &&
    nonEmptyString(value.createdAt) &&
    nonEmptyString(value.updatedAt) &&
    Array.isArray(value.destinations) &&
    value.destinations.every(
      (destination) =>
        plainRecord(destination) &&
        onlyFields(destination, [
          'destinationId',
          'platform',
          'phase',
          'providerMessageId',
          'reason'
        ]) &&
        nonEmptyString(destination.destinationId) &&
        isStreamPlatform(destination.platform) &&
        typeof destination.phase === 'string' &&
        ['pending', 'sent', 'failed', 'read-only', 'unavailable', 'timed-out-unknown'].includes(
          destination.phase
        ) &&
        (destination.providerMessageId === undefined ||
          typeof destination.providerMessageId === 'string') &&
        (destination.reason === undefined || typeof destination.reason === 'string')
    )
  )
}

/** Dev fixture envelope only. Shared IPC checks bounded data and delivery
 * metadata; these header guards do not claim a full provider/message schema. */
export function validateSmokeCommentsSnapshotParams(value: unknown): CommentsViewSnapshot | null {
  if (
    !plainRecord(value) ||
    !onlyFields(value, ['snapshot', 'mode', 'latestSendOperation']) ||
    !validateJsonValue(value, 0, { remaining: MAX_COMMENTS_FIXTURE_KEYS })
  )
    return null
  const snapshot = value.snapshot
  if (
    !plainRecord(snapshot) ||
    !onlyFields(snapshot, [
      'sessionId',
      'providers',
      'messages',
      'unreadCount',
      'updatedAt',
      'delivery'
    ]) ||
    (snapshot.sessionId !== undefined && typeof snapshot.sessionId !== 'string') ||
    !Array.isArray(snapshot.providers) ||
    !snapshot.providers.every(plainRecord) ||
    !Array.isArray(snapshot.messages) ||
    snapshot.messages.length > MAX_COMMENTS_SNAPSHOT_MESSAGES ||
    !snapshot.messages.every(plainRecord) ||
    !Number.isSafeInteger(snapshot.unreadCount) ||
    Number(snapshot.unreadCount) < 0 ||
    !nonEmptyString(snapshot.updatedAt)
  )
    return null
  const mode =
    value.mode === undefined ? { kind: 'live' as const } : parseCommentsViewMode(value.mode)
  if (
    !mode ||
    (value.mode !== undefined &&
      (!plainRecord(value.mode) ||
        !onlyFields(
          value.mode,
          mode.kind === 'live' ? ['kind'] : ['kind', 'sessionId', 'title', 'startedAt']
        )))
  )
    return null
  if (
    mode.kind === 'history' &&
    snapshot.sessionId !== undefined &&
    snapshot.sessionId !== mode.sessionId
  )
    return null
  const sessionId =
    mode.kind === 'history' ? mode.sessionId : (snapshot.sessionId as string | undefined)
  if (
    value.latestSendOperation !== undefined &&
    !validCommentsSendReceipt(value.latestSendOperation, sessionId)
  )
    return null
  const view: CommentsViewSnapshot = {
    mode,
    snapshot: snapshot as unknown as LiveChatSnapshot,
    ...(value.latestSendOperation === undefined
      ? {}
      : { latestSendOperation: value.latestSendOperation as CommentsSendOperation })
  }
  try {
    const [validated] = validateElectronInvokeArgs('comments-window:push-snapshot', [view])
    return validated
  } catch {
    return null
  }
}

export function validateSmokeCommentsDeltaParams(value: unknown): CommentsSnapshotDelta | null {
  if (
    !plainRecord(value) ||
    !onlyFields(value, ['delta']) ||
    !validateJsonValue(value, 0, { remaining: MAX_PARAM_KEYS })
  )
    return null
  const delta = value.delta
  if (!plainRecord(delta) || (delta.sessionId !== undefined && typeof delta.sessionId !== 'string'))
    return null
  switch (delta.kind) {
    case 'adopt':
      if (
        !onlyFields(delta, ['kind', 'deliveryBoundary', 'sessionId', 'updatedAt']) ||
        !nonEmptyString(delta.updatedAt)
      )
        return null
      break
    case 'clear':
      if (
        !onlyFields(delta, ['kind', 'deliveryBoundary', 'sessionId', 'updatedAt']) ||
        !nonEmptyString(delta.updatedAt)
      )
        return null
      break
    case 'message':
      if (!onlyFields(delta, ['kind', 'message', 'sessionId']) || !plainRecord(delta.message))
        return null
      break
    case 'provider':
      if (
        !onlyFields(delta, ['kind', 'provider', 'sessionId', 'updatedAt']) ||
        !plainRecord(delta.provider) ||
        !nonEmptyString(delta.updatedAt)
      )
        return null
      break
    default:
      return null
  }
  try {
    const [validated] = validateElectronInvokeArgs('comments-window:push-delta', [
      delta as CommentsSnapshotDelta
    ])
    return validated
  } catch {
    return null
  }
}

export function validateSmokeCommandPayload(value: unknown): ValidatedSmokeCommand | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    return null
  }
  const body = value as Record<string, unknown>
  if (typeof body.command !== 'string' || !SMOKE_COMMAND_NAMES.has(body.command)) {
    return null
  }
  const params = body.params ?? {}
  if (!params || typeof params !== 'object' || Array.isArray(params)) {
    return null
  }
  if (body.command === 'comments-window-push-snapshot') {
    if (!validateSmokeCommentsSnapshotParams(params)) return null
  } else if (body.command === 'comments-window-push-delta') {
    if (!validateSmokeCommentsDeltaParams(params)) return null
  } else if (!validateJsonValue(params, 0, { remaining: MAX_PARAM_KEYS })) {
    return null
  }
  if (
    body.command === 'eval-js' &&
    (typeof (params as Record<string, unknown>).code !== 'string' ||
      ((params as Record<string, unknown>).code as string).length > 256 * 1024)
  ) {
    return null
  }
  return { command: body.command, params: params as Record<string, unknown> }
}

/**
 * The complete loopback command-server policy lives here so every endpoint is
 * authenticated before routing and the HTTP status contract can be exercised
 * without booting Electron.
 */
export async function handleSmokeCommandRequest(
  request: IncomingMessage,
  response: ServerResponse,
  options: SmokeCommandRequestOptions
): Promise<void> {
  if (!smokeRequestAuthorized(request.headers.authorization, options.capability)) {
    writeJson(response, 401, { ok: false, error: 'Invalid smoke command capability.' })
    return
  }

  if (request.method === 'GET' && request.url === '/health') {
    writeJson(response, 200, { ok: true })
    return
  }

  if (request.method !== 'POST' || request.url !== '/command') {
    writeJson(response, 404, { ok: false, error: 'Unknown smoke endpoint.' })
    return
  }

  let body: unknown
  try {
    body = await readJsonBody(request)
  } catch (error) {
    const statusCode = error instanceof SmokeRequestBodyError ? error.statusCode : 400
    writeJson(response, statusCode, {
      ok: false,
      error: error instanceof Error ? error.message : String(error)
    })
    return
  }

  const validated = validateSmokeCommandPayload(body)
  if (!validated) {
    writeJson(response, 400, { ok: false, error: 'Invalid smoke command or parameters.' })
    return
  }
  if (options.allowedCommands && !options.allowedCommands.has(validated.command)) {
    writeJson(response, 403, { ok: false, error: 'Smoke command is unavailable in this mode.' })
    return
  }

  try {
    const result = await options.runCommand(validated.command, validated.params)
    writeJson(response, 200, { ok: true, result })
  } catch (error) {
    writeJson(response, 500, {
      ok: false,
      error: error instanceof Error ? error.message : String(error)
    })
  }
}

class SmokeRequestBodyError extends Error {
  constructor(
    message: string,
    readonly statusCode: number
  ) {
    super(message)
  }
}

function readJsonBody(request: IncomingMessage): Promise<unknown> {
  return new Promise((resolveRead, rejectRead) => {
    const chunks: Buffer[] = []
    let byteLength = 0
    let settled = false

    request.on('data', (chunk: Buffer | string) => {
      if (settled) return
      const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)
      byteLength += buffer.length
      if (byteLength > MAX_REQUEST_BODY_BYTES) {
        settled = true
        rejectRead(new SmokeRequestBodyError('Smoke request body is too large.', 413))
        return
      }
      chunks.push(buffer)
    })
    request.on('end', () => {
      if (settled) return
      settled = true
      try {
        const body = Buffer.concat(chunks).toString('utf8')
        resolveRead(body ? JSON.parse(body) : {})
      } catch (error) {
        rejectRead(
          new SmokeRequestBodyError(
            error instanceof Error ? error.message : 'Invalid JSON request body.',
            400
          )
        )
      }
    })
    request.on('error', (error) => {
      if (settled) return
      settled = true
      rejectRead(error)
    })
  })
}

function writeJson(response: ServerResponse, statusCode: number, payload: unknown): void {
  response.writeHead(statusCode, {
    'Content-Type': 'application/json',
    'Cache-Control': 'no-store'
  })
  response.end(JSON.stringify(payload))
}

export type SmokeProofSurfaceInputModifier = 'leftbuttondown' | 'shift' | 'alt' | 'control' | 'meta'

export interface SmokeProofSurfaceInputEvent {
  type: 'mouseDown' | 'mouseUp' | 'mouseMove'
  x: number
  y: number
  button?: 'left' | 'middle' | 'right'
  clickCount?: number
  modifiers?: SmokeProofSurfaceInputModifier[]
}

const SMOKE_PROOF_SURFACE_INPUT_TYPES = new Set(['mouseDown', 'mouseUp', 'mouseMove'])
const SMOKE_PROOF_SURFACE_INPUT_BUTTONS = new Set(['left', 'middle', 'right'])
const SMOKE_PROOF_SURFACE_INPUT_MODIFIERS = new Set<SmokeProofSurfaceInputModifier>([
  'leftbuttondown',
  'shift',
  'alt',
  'control',
  'meta'
])
const SMOKE_PROOF_SURFACE_INPUT_LIMIT = 64

/**
 * Plan 216 C: the mouse events a probe delivers to the proof surface's own
 * web contents (`send-input-to-proof-surface`), surface-local, so the
 * in-window surface's forwarding to the host window is exercised the way real
 * input reaches a view on a host that refuses HID posting. A short, closed
 * vocabulary; null when anything is off.
 */
export function validateSmokeProofSurfaceInputEvents(
  value: unknown
): SmokeProofSurfaceInputEvent[] | null {
  if (
    !Array.isArray(value) ||
    value.length === 0 ||
    value.length > SMOKE_PROOF_SURFACE_INPUT_LIMIT
  ) {
    return null
  }
  const events: SmokeProofSurfaceInputEvent[] = []
  for (const item of value) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) {
      return null
    }
    const candidate = item as Record<string, unknown>
    if (
      typeof candidate.type !== 'string' ||
      !SMOKE_PROOF_SURFACE_INPUT_TYPES.has(candidate.type) ||
      typeof candidate.x !== 'number' ||
      typeof candidate.y !== 'number' ||
      !Number.isFinite(candidate.x) ||
      !Number.isFinite(candidate.y)
    ) {
      return null
    }
    const event: SmokeProofSurfaceInputEvent = {
      type: candidate.type as SmokeProofSurfaceInputEvent['type'],
      x: Math.round(candidate.x),
      y: Math.round(candidate.y)
    }
    if (candidate.button !== undefined) {
      if (
        typeof candidate.button !== 'string' ||
        !SMOKE_PROOF_SURFACE_INPUT_BUTTONS.has(candidate.button)
      ) {
        return null
      }
      event.button = candidate.button as SmokeProofSurfaceInputEvent['button']
    }
    if (candidate.clickCount !== undefined) {
      if (
        typeof candidate.clickCount !== 'number' ||
        !Number.isInteger(candidate.clickCount) ||
        candidate.clickCount < 0 ||
        candidate.clickCount > 3
      ) {
        return null
      }
      event.clickCount = candidate.clickCount
    }
    if (candidate.modifiers !== undefined) {
      if (
        !Array.isArray(candidate.modifiers) ||
        !candidate.modifiers.every(
          (modifier) =>
            typeof modifier === 'string' &&
            SMOKE_PROOF_SURFACE_INPUT_MODIFIERS.has(modifier as SmokeProofSurfaceInputModifier)
        )
      ) {
        return null
      }
      event.modifiers = candidate.modifiers as SmokeProofSurfaceInputModifier[]
    }
    events.push(event)
  }
  return events
}
