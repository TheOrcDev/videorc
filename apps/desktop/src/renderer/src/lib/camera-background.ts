import {
  CAMERA_BACKGROUND_EDGES,
  CAMERA_BACKGROUND_MODES,
  CAMERA_BACKGROUND_STRONG_BLUR_PCT,
  CAMERA_KEY_EDGE_MAX_PCT,
  type CameraBackground,
  type CameraBackgroundEdges,
  type CameraBackgroundKey,
  type CameraBackgroundMode,
  type CameraKeyEdges,
  type CameraLook,
  type Device,
  type LayoutSettings,
  type SourceSelection
} from '../../../shared/backend'
import { cameraLookLayout, normalizeCameraLook } from './camera-look'

// Plan 258 S1: one background per camera, kept in every scene (D3), stored
// in the settings beside `cameraLooks` and put on the layout at the output
// boundary the way the look is. Green and blue screen are two of its picks
// (D4); a scene's own key fields stay readable for one release, so a rollback
// loses nothing. S3's stage draws the blur and the picture; since S5 the
// camera's choice is also what keys (once the D4 migration has settled), so
// the Studio and the Scene page edit only this setting.

/**
 * A persisted `cameraBackgrounds` entry. Keeps the plain `CameraBackground`
 * fields plus the twin-camera metadata (`cameraName`, and `coversIds` on `off`
 * entries). Never send this type to the backend: `normalizeCameraBackground` /
 * `readCameraBackground` strips both metadata fields before any layout or RPC
 * leaves the app.
 */
export type StoredCameraBackground = CameraBackground & {
  cameraName?: string
  coversIds?: string[]
}

/**
 * Plan 279 M1: the result of reading a camera's background under the
 * fail-closed twin-camera rule. Both `effect` and `covered-off` carry a plain
 * `CameraBackground` with no stored metadata (`cameraName`, `coversIds`).
 */
export type ResolvedCameraBackground =
  | { kind: 'effect'; background: CameraBackground }
  | { kind: 'covered-off'; background: CameraBackground }
  | { kind: 'nothing-saved' }

/** What a camera has before anything is picked: Off, with Strong blur ready. */
export const DEFAULT_CAMERA_BACKGROUND: CameraBackground = {
  mode: 'off',
  blurPct: CAMERA_BACKGROUND_STRONG_BLUR_PCT,
  edges: 'balanced'
}

/** The D4 migration's version, stored once it settles. */
export const CAMERA_BACKGROUND_MIGRATION_VERSION = 1

/**
 * Whether the D4 migration settles (stores its version and stops). S5 made
 * the camera's choice what renders (`cameraBackgroundLayout` keys from it
 * once the version is stored), so the next run moves the scenes' keys as
 * they are then and never runs again. Before S5 it followed the scenes on
 * every run and stored nothing.
 */
export const CAMERA_BACKGROUND_MIGRATION_SETTLES = true

/** True once the D4 migration has moved the scenes' keys to the camera. */
export function cameraBackgroundMigrated(version: number | undefined): boolean {
  return (version ?? 0) >= CAMERA_BACKGROUND_MIGRATION_VERSION
}

const ASSET_ID_MAX = 256

function clampInt(value: unknown, fallback: number, min: number, max: number): number {
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.min(max, Math.max(min, Math.round(value)))
    : fallback
}

export function normalizeHideEdges(value: unknown): CameraKeyEdges | undefined {
  if (!value || typeof value !== 'object') return undefined
  const raw = value as Partial<Record<keyof CameraKeyEdges, unknown>>
  const edges: CameraKeyEdges = {
    leftPct: clampInt(raw.leftPct, 0, 0, CAMERA_KEY_EDGE_MAX_PCT),
    topPct: clampInt(raw.topPct, 0, 0, CAMERA_KEY_EDGE_MAX_PCT),
    rightPct: clampInt(raw.rightPct, 0, 0, CAMERA_KEY_EDGE_MAX_PCT),
    bottomPct: clampInt(raw.bottomPct, 0, 0, CAMERA_KEY_EDGE_MAX_PCT)
  }
  return Object.values(edges).some((pct) => pct > 0) ? edges : undefined
}

/** The scene key's defaults (`defaultCaptureConfig.layout`), for a key stored without one. */
const DEFAULT_KEY: CameraBackgroundKey = { similarityPct: 40, smoothnessPct: 8, spillPct: 10 }

export function normalizeKey(value: unknown): CameraBackgroundKey | undefined {
  if (!value || typeof value !== 'object') return undefined
  const raw = value as Partial<Record<keyof CameraBackgroundKey, unknown>>
  const hideEdges = normalizeHideEdges(raw.hideEdges)
  return {
    similarityPct: clampInt(raw.similarityPct, DEFAULT_KEY.similarityPct, 0, 100),
    smoothnessPct: clampInt(raw.smoothnessPct, DEFAULT_KEY.smoothnessPct, 0, 100),
    spillPct: clampInt(raw.spillPct, DEFAULT_KEY.spillPct, 0, 100),
    ...(hideEdges ? { hideEdges } : {})
  }
}

/**
 * A plain background, bounded; `undefined` when it isn't one.
 * An unknown mode reads as Off, never as an effect it might not be.
 * Always strips `cameraName` and `coversIds` so nothing extra can enter a layout.
 */
export function normalizeCameraBackground(value: unknown): CameraBackground | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined
  const raw = value as Partial<Record<keyof CameraBackground, unknown>>
  const mode: CameraBackgroundMode = (CAMERA_BACKGROUND_MODES as readonly unknown[]).includes(
    raw.mode
  )
    ? (raw.mode as CameraBackgroundMode)
    : 'off'
  const edges: CameraBackgroundEdges = (CAMERA_BACKGROUND_EDGES as readonly unknown[]).includes(
    raw.edges
  )
    ? (raw.edges as CameraBackgroundEdges)
    : DEFAULT_CAMERA_BACKGROUND.edges
  const assetId =
    typeof raw.assetId === 'string' && raw.assetId.length > 0 && raw.assetId.length <= ASSET_ID_MAX
      ? raw.assetId
      : undefined
  const key = normalizeKey(raw.key)
  return {
    mode,
    blurPct: clampInt(raw.blurPct, DEFAULT_CAMERA_BACKGROUND.blurPct, 0, 100),
    edges,
    ...(assetId ? { assetId } : {}),
    ...(key ? { key } : {})
  }
}

/**
 * A persisted `cameraBackgrounds` entry: keeps the plain fields from
 * `normalizeCameraBackground` plus `cameraName` and (on `off` entries)
 * `coversIds` (including an empty array `[]`).
 */
export function normalizeStoredCameraBackground(
  value: unknown
): StoredCameraBackground | undefined {
  const plain = normalizeCameraBackground(value)
  if (!plain || !value || typeof value !== 'object' || Array.isArray(value)) return undefined
  const raw = value as Partial<Record<keyof StoredCameraBackground, unknown>>
  const cameraName =
    typeof raw.cameraName === 'string' &&
    raw.cameraName.trim().length > 0 &&
    raw.cameraName.trim().length <= ASSET_ID_MAX
      ? raw.cameraName.trim()
      : undefined
  let coversIds: string[] | undefined
  if (plain.mode === 'off' && Array.isArray(raw.coversIds)) {
    const unique = new Set<string>()
    for (const item of raw.coversIds) {
      if (typeof item === 'string' && item.length > 0) unique.add(item)
    }
    coversIds = [...unique].sort()
  }
  return {
    ...plain,
    ...(cameraName ? { cameraName } : {}),
    ...(coversIds !== undefined ? { coversIds } : {})
  }
}

/** Every camera's stored background, bounded; cameras with nothing usable are dropped. */
export function normalizeCameraBackgrounds(
  value: unknown
): Record<string, StoredCameraBackground> | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined
  const backgrounds: Record<string, StoredCameraBackground> = {}
  for (const [cameraId, stored] of Object.entries(value)) {
    const background = cameraId ? normalizeStoredCameraBackground(stored) : undefined
    if (background) backgrounds[cameraId] = background
  }
  return Object.keys(backgrounds).length > 0 ? backgrounds : undefined
}

function windowsDshowLoneId(id: string): string | undefined {
  const prefix = 'camera:windows-dshow:'
  if (!id.startsWith(prefix)) return undefined
  const rest = id.slice(prefix.length)
  const tilde = rest.indexOf('~')
  return tilde > 0 && tilde + 1 < rest.length ? id.slice(0, prefix.length + tilde) : undefined
}

function decodeHex(hex: string): string | undefined {
  if (!hex || hex.length % 2 !== 0) return undefined
  const bytes = new Uint8Array(hex.length / 2)
  for (let i = 0; i < hex.length; i += 2) {
    const byte = Number.parseInt(hex.slice(i, i + 2), 16)
    if (Number.isNaN(byte)) return undefined
    bytes[i / 2] = byte
  }
  return new TextDecoder().decode(bytes)
}

function decodeWindowsDshowCameraName(id: string): string | undefined {
  const prefix = 'camera:windows-dshow:'
  if (!id.startsWith(prefix)) return undefined
  const rest = id.slice(prefix.length)
  const tilde = rest.indexOf('~')
  const decoded = decodeHex(tilde === -1 ? rest : rest.slice(0, tilde))?.trim()
  return decoded && decoded.length > 0 ? decoded : undefined
}

export function isLinuxByPathCameraId(id: string): boolean {
  const prefix = 'camera:linux-v4l2:'
  if (!id.startsWith(prefix)) return false
  return decodeHex(id.slice(prefix.length))?.includes('/by-path/') ?? false
}

export function cameraBaseName(name: string): string {
  const trimmed = name.trim()
  const portIndex = trimmed.indexOf(' · USB ')
  const withoutPort = portIndex === -1 ? trimmed : trimmed.slice(0, portIndex).trimEnd()
  if (withoutPort.endsWith(')')) {
    const open = withoutPort.lastIndexOf(' (')
    if (open !== -1) {
      const num = withoutPort.slice(open + 2, -1)
      if (num.length > 0 && /^\d+$/.test(num)) {
        return withoutPort.slice(0, open).trimEnd()
      }
    }
  }
  return withoutPort
}

export function cameraAlternateIdMatches(
  device: Device,
  wantedId: string,
  savedName?: string
): boolean {
  if (device.alternateId !== wantedId) return false
  if (device.kind === 'camera' && isLinuxByPathCameraId(wantedId) && savedName?.trim()) {
    return cameraBaseName(device.name) === cameraBaseName(savedName)
  }
  return true
}

function matchedCamera(cameraId: string, devices: readonly Device[]): Device | undefined {
  const exact = devices.find((device) => device.kind === 'camera' && device.id === cameraId)
  if (exact) return exact
  const byAlt = devices.filter(
    (device) => device.kind === 'camera' && device.alternateId === cameraId
  )
  return byAlt.length === 1 ? byAlt[0] : undefined
}

function isPrivacyEffectMode(mode: CameraBackgroundMode): boolean {
  return mode === 'blur' || mode === 'image' || mode === 'video' || mode === 'cutout'
}

function cameraIdentity(
  cameraId: string,
  cameraName: string | undefined,
  devices: readonly Device[]
): { ownIds: string[]; allIds: string[]; baseName: string | undefined } {
  const ownSet = new Set<string>([cameraId])
  const device = matchedCamera(cameraId, devices)
  if (device) {
    ownSet.add(device.id)
    if (device.alternateId) ownSet.add(device.alternateId)
  }
  const allSet = new Set<string>(ownSet)
  for (const id of [...allSet]) {
    const lone = windowsDshowLoneId(id)
    if (lone) allSet.add(lone)
  }
  // Use the saved selection's `cameraName` only when the camera is not listed
  // in `devices` (for example unplugged during a show), never overriding a
  // listed device's own name.
  const rawName =
    device?.name ?? (cameraName?.trim() || undefined) ?? decodeWindowsDshowCameraName(cameraId)
  const baseName = rawName ? cameraBaseName(rawName) || undefined : undefined
  return { ownIds: [...ownSet].sort(), allIds: [...allSet].sort(), baseName }
}

function storedCoveredIds(key: string, stored: StoredCameraBackground): Set<string> {
  if (Array.isArray(stored.coversIds)) {
    return new Set(stored.coversIds.filter((id) => id.length > 0))
  }
  return new Set([key])
}

/**
 * Plan 279 M1: reads a camera's background under the fail-closed rule.
 *
 * - Privacy effects (`blur`, `image`, `video`, `cutout`) go out plain only if
 *   one saved Off under one of the camera's current ids covers every id it has
 *   now, or if no privacy effect is saved under any of its ids or for any
 *   camera of the same base name.
 * - Green and blue screens never spread to other cameras: they match only the
 *   camera's own ids (`cameraId` and the matched device's `id`/`alternateId`),
 *   never a Windows twin's lone prefix or another camera by name.
 * - `cameraName` (from `sources.cameraName`) is used only when the camera is
 *   not listed in `devices` (for example unplugged mid-show), so a layout
 *   change while unplugged never drops a blur matched by name.
 * - An Off that does not cover every id the camera has now returns
 *   `nothing-saved` when no active effect is found, never `covered-off`.
 */
export function readCameraBackground(
  cameraId: string | undefined,
  devices: readonly Device[],
  backgrounds: Record<string, StoredCameraBackground> | undefined,
  cameraName?: string
): ResolvedCameraBackground {
  if (!cameraId || !backgrounds) return { kind: 'nothing-saved' }
  const { ownIds, allIds, baseName: deviceBaseName } = cameraIdentity(cameraId, cameraName, devices)
  const ownSet = new Set(ownIds)
  const storedName =
    typeof backgrounds[cameraId]?.cameraName === 'string'
      ? cameraBaseName(backgrounds[cameraId].cameraName) || undefined
      : undefined
  const baseName = deviceBaseName ?? storedName
  const orderedAll = [cameraId, ...allIds.filter((id) => id !== cameraId)]
  const orderedOwn = [cameraId, ...ownIds.filter((id) => id !== cameraId)]

  for (const id of orderedAll) {
    const stored = normalizeStoredCameraBackground(backgrounds[id])
    if (!stored || stored.mode !== 'off') continue
    const covered = storedCoveredIds(id, stored)
    if (allIds.every((need) => covered.has(need))) {
      const plain = normalizeCameraBackground(stored)
      if (plain) return { kind: 'covered-off', background: plain }
    }
  }

  // Own ids (`cameraId` first, then matched device's `id`/`alternateId`):
  // any active mode (privacy effect OR green/blue screen) counts.
  for (const id of orderedOwn) {
    const plain = normalizeCameraBackground(backgrounds[id])
    if (plain && plain.mode !== 'off') return { kind: 'effect', background: plain }
  }

  // Remaining ids (Windows lone prefix before `~` when not in `ownIds`):
  // privacy effects only; green/blue screens never spread across twins.
  for (const id of orderedAll) {
    if (ownSet.has(id)) continue
    const plain = normalizeCameraBackground(backgrounds[id])
    if (plain && isPrivacyEffectMode(plain.mode)) return { kind: 'effect', background: plain }
  }

  // Same base name: privacy effects only; green/blue screens never spread.
  if (baseName) {
    for (const key of Object.keys(backgrounds).sort()) {
      const stored = normalizeStoredCameraBackground(backgrounds[key])
      if (!stored || !isPrivacyEffectMode(stored.mode)) continue
      const entryBase = stored.cameraName ? cameraBaseName(stored.cameraName) : undefined
      if (entryBase === baseName) {
        const plain = normalizeCameraBackground(stored)
        if (plain) return { kind: 'effect', background: plain }
      }
    }
  }

  return { kind: 'nothing-saved' }
}

/**
 * Plan 279 M1: saves a camera's background choice under the fail-closed rule.
 *
 * - Choosing a privacy effect (`blur`, `image`, `video`, `cutout`) writes it
 *   under every id the camera has now (including a Windows twin's lone prefix,
 *   with `cameraName`) and removes those ids from `coversIds` on every saved
 *   `off` entry.
 * - Choosing a screen key (`green`, `blue`) writes it under the camera's own
 *   ids only (`cameraId` and its matched device's `id`/`alternateId`, never
 *   under the prefix before `~`) and removes only those own ids from every
 *   saved `off` entry, so it never spreads to or invalidates another twin.
 * - Choosing `off` writes it under `cameraId` only (with `cameraName` and
 *   `coversIds` covering all of the camera's current ids) and leaves every
 *   other entry alone.
 */
export function saveCameraBackground(
  backgrounds: Record<string, StoredCameraBackground> | undefined,
  devices: readonly Device[],
  cameraId: string,
  choice: CameraBackground,
  cameraName?: string
): Record<string, StoredCameraBackground> | undefined {
  if (!cameraId) return undefined
  const plain = normalizeCameraBackground(choice)
  if (!plain) return undefined
  const next: Record<string, StoredCameraBackground> = {
    ...(normalizeCameraBackgrounds(backgrounds) ?? {})
  }
  const { ownIds, allIds, baseName } = cameraIdentity(cameraId, cameraName, devices)

  if (plain.mode === 'off') {
    next[cameraId] = {
      ...plain,
      ...(baseName ? { cameraName: baseName } : {}),
      coversIds: allIds
    }
  } else {
    const targetIds = isPrivacyEffectMode(plain.mode) ? allIds : ownIds
    const targetSet = new Set(targetIds)
    for (const [key, entry] of Object.entries(next)) {
      if (targetSet.has(key) || entry.mode !== 'off') continue
      const covered = storedCoveredIds(key, entry)
      if (targetIds.some((id) => covered.has(id))) {
        for (const id of targetIds) covered.delete(id)
        next[key] = { ...entry, coversIds: [...covered].sort() }
      }
    }
    const stored: StoredCameraBackground = {
      ...plain,
      ...(baseName ? { cameraName: baseName } : {})
    }
    for (const id of targetIds) {
      next[id] = { ...stored }
    }
  }

  return next
}

/**
 * Plan 258 S5 / 279 M1: the plain background passed to an open talk-show room
 * when switching cameras (`setCameraSelection`), or `null` when nothing is
 * saved. Never leaks stored metadata and never drops a twin's inherited blur.
 */
export function cameraBackgroundForRoom(
  cameraId: string | undefined,
  devices: readonly Device[],
  backgrounds: Record<string, StoredCameraBackground> | undefined,
  cameraName?: string
): CameraBackground | null {
  const resolved = readCameraBackground(cameraId, devices, backgrounds, cameraName)
  return resolved.kind === 'nothing-saved' ? null : resolved.background
}

/** The name saved with a selected or wanted camera, for one that is not listed now. */
export function savedCameraName(
  cameraId: string,
  sources: Pick<
    SourceSelection,
    'cameraId' | 'cameraName' | 'wantedCameraId' | 'wantedCameraName'
  >
): string | undefined {
  if (sources.cameraId === cameraId && sources.cameraName) return sources.cameraName
  return sources.wantedCameraId === cameraId ? sources.wantedCameraName : undefined
}

/** The two screen colours as the key's hex (lib/green-screen's, kept here free of UI imports). */
const KEY_HEX = { green: '#00FF00', blue: '#0000FF' } as const

/**
 * The layout's key fields from the camera's choice (D4): on, with the
 * colour and tuning, for Green or Blue screen; off for anything else, so a
 * key never runs with a blur or a picture. Only the switch changes for Off,
 * so the fields a rollback reads keep their last tuning.
 */
function cameraKeyLayout(base: LayoutSettings, background: CameraBackground | undefined) {
  if (background?.mode !== 'green' && background?.mode !== 'blue')
    return base.cameraChromaKeyEnabled ? { ...base, cameraChromaKeyEnabled: false } : base
  const key = background.key ?? DEFAULT_KEY
  const { cameraChromaKeyEdges: _edges, ...rest } = base
  return {
    ...rest,
    cameraChromaKeyEnabled: true,
    cameraChromaKeyColor: KEY_HEX[background.mode],
    cameraChromaKeySimilarityPct: key.similarityPct,
    cameraChromaKeySmoothnessPct: key.smoothnessPct,
    cameraChromaKeySpillPct: key.spillPct,
    ...(key.hideEdges ? { cameraChromaKeyEdges: key.hideEdges } : {})
  }
}

/**
 * The layout an output gets: the selected camera's background on it, or none
 * while that camera's is Off (so layouts from before plan 258 go out as they
 * were). A previous camera's background never carries over.
 *
 * `keyFromCamera` (true once the D4 migration has settled): the key fields
 * come from the camera's choice too, so one pick is the whole truth and a
 * scene's own key can't come back on, beside a blur or after Off. Before the
 * migration has run the scene's key goes out as it was.
 */
export function cameraBackgroundLayout(
  layout: LayoutSettings,
  cameraId: string | undefined,
  backgrounds: Record<string, StoredCameraBackground> | undefined,
  devices: readonly Device[],
  keyFromCamera = false,
  cameraName?: string
): LayoutSettings {
  const { cameraBackground: _previous, ...rest } = layout
  const resolved = readCameraBackground(cameraId, devices, backgrounds, cameraName)
  const cameraBackground = resolved.kind === 'nothing-saved' ? undefined : resolved.background
  const base = keyFromCamera ? cameraKeyLayout(rest, cameraBackground) : rest
  return cameraBackground && cameraBackground.mode !== 'off' ? { ...base, cameraBackground } : base
}

/**
 * The output boundary: the selected camera's look and background on the
 * layout, from the settings that keep them per camera. Every session start,
 * live layout change and Preview update goes through here.
 */
export function cameraOutputLayout(
  layout: LayoutSettings,
  cameraId: string | undefined,
  settings: {
    cameraLooks?: Parameters<typeof cameraLookLayout>[2]
    cameraBackgrounds?: Record<string, StoredCameraBackground>
    cameraBackgroundMigration?: number
  },
  devices: readonly Device[],
  cameraName?: string
): LayoutSettings {
  return cameraBackgroundLayout(
    cameraLookLayout(layout, cameraId, settings.cameraLooks),
    cameraId,
    settings.cameraBackgrounds,
    devices,
    cameraBackgroundMigrated(settings.cameraBackgroundMigration),
    cameraName
  )
}

function cameraBaseNameMatchesMissingPick(
  beforeId: string,
  beforeName: string | undefined,
  nextDevice: Device
): boolean {
  const nextBase = cameraBaseName(nextDevice.name)
  if (!nextBase) return false
  if (beforeName?.trim()) {
    return cameraBaseName(beforeName) === nextBase
  }
  const decoded = decodeWindowsDshowCameraName(beforeId)
  return decoded ? cameraBaseName(decoded) === nextBase : false
}

/**
 * Plan 279 M1: carries `cameraLooks` across a reconciled `cameraId` change
 * (linked `alternateId` move, or startup with both twins plugged in whose base
 * name matches the missing pick). `cameraBackgrounds` resolves directly
 * through `readCameraBackground` / `saveCameraBackground` without moving
 * entries on reconcile.
 */
export function moveCameraSettingsOnReconcile<
  T extends {
    cameraLooks?: Record<string, CameraLook>
    cameraBackgrounds?: Record<string, StoredCameraBackground>
  }
>(
  settings: T,
  beforeSources: Pick<
    SourceSelection,
    'cameraId' | 'cameraName' | 'wantedCameraId' | 'wantedCameraName'
  >,
  nextSources: Pick<SourceSelection, 'cameraId' | 'cameraName'>,
  devices: readonly Device[]
): T | null {
  const activeBeforeId = beforeSources.cameraId?.trim()
  const nextId = nextSources.cameraId?.trim()
  if (!activeBeforeId || !nextId || activeBeforeId === nextId) return null
  const nextDevice = devices.find((device) => device.kind === 'camera' && device.id === nextId)
  if (!nextDevice) return null
  const inUseName = beforeSources.cameraName?.trim() || undefined
  const wantedId = beforeSources.wantedCameraId?.trim() || undefined
  const useWanted =
    Boolean(wantedId) && !cameraAlternateIdMatches(nextDevice, activeBeforeId, inUseName)
  const beforeId = useWanted ? wantedId! : activeBeforeId
  const beforeName = useWanted ? beforeSources.wantedCameraName?.trim() || undefined : inUseName
  if (beforeId === nextId) return null

  const isLinkedMove = cameraAlternateIdMatches(nextDevice, beforeId, beforeName)

  if (isLinkedMove) {
    if (!settings.cameraLooks) return null
    const moved = normalizeCameraLook(settings.cameraLooks[beforeId])
    if (!moved) return null
    const nextLooks = { ...settings.cameraLooks }
    delete nextLooks[beforeId]
    nextLooks[nextId] = moved
    return { ...settings, cameraLooks: nextLooks }
  }

  if (!cameraBaseNameMatchesMissingPick(beforeId, beforeName, nextDevice)) return null

  if (!settings.cameraLooks) return null
  const beforeLook = normalizeCameraLook(settings.cameraLooks[beforeId])
  if (!beforeLook || normalizeCameraLook(settings.cameraLooks[nextId])) return null
  return {
    ...settings,
    cameraLooks: { ...settings.cameraLooks, [nextId]: beforeLook }
  }
}

/**
 * Plan 279 M1: read-only settings projection where every camera carrying
 * `alternateId` resolves `cameraLooks` under both its listed `id` and its
 * `alternateId`. (`cameraBackgrounds` resolves directly through
 * `readCameraBackground` with the device list.) Never persists back to storage.
 */
export function withCameraAliasesResolved<
  T extends {
    cameraLooks?: Record<string, CameraLook>
    cameraBackgrounds?: Record<string, StoredCameraBackground>
  }
>(settings: T, devices: readonly Device[]): T {
  const pairs: Array<[string, string]> = []
  for (const device of devices) {
    if (device.kind !== 'camera') continue
    if (!device.alternateId || device.alternateId === device.id) continue
    pairs.push([device.id, device.alternateId])
  }
  if (!pairs.length || !settings.cameraLooks) return settings

  let nextLooks: Record<string, CameraLook> | undefined
  const existing = settings.cameraLooks
  for (const [idA, idB] of pairs) {
    const lookA = normalizeCameraLook(existing[idA])
    const lookB = normalizeCameraLook(existing[idB])
    if (lookA && !lookB) {
      nextLooks ??= { ...existing }
      nextLooks[idB] = lookA
    } else if (!lookA && lookB && !isLinuxByPathCameraId(idB)) {
      nextLooks ??= { ...existing }
      nextLooks[idA] = lookB
    }
  }

  return nextLooks ? { ...settings, cameraLooks: nextLooks } : settings
}
