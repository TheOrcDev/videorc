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
import { cameraAlternateIdMatches, cameraBaseName, isLinuxByPathCameraId } from './capture'

// Plan 258 S1: one background per camera, kept in every scene (D3), stored
// in the settings beside `cameraLooks` and put on the layout at the output
// boundary the way the look is. Green and blue screen are two of its picks
// (D4); a scene's own key fields stay readable for one release, so a rollback
// loses nothing. S3's stage draws the blur and the picture; since S5 the
// camera's choice is also what keys (once the D4 migration has settled), so
// the Studio and the Scene page edit only this setting.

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
 * A stored or received background, bounded; `undefined` when it isn't one.
 * An unknown mode reads as Off, never as an effect it might not be.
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

/** Every camera's stored background, bounded; cameras with nothing usable are dropped. */
export function normalizeCameraBackgrounds(
  value: unknown
): Record<string, CameraBackground> | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined
  const backgrounds: Record<string, CameraBackground> = {}
  for (const [cameraId, stored] of Object.entries(value)) {
    const background = cameraId ? normalizeCameraBackground(stored) : undefined
    if (background) backgrounds[cameraId] = background
  }
  return Object.keys(backgrounds).length > 0 ? backgrounds : undefined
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
  backgrounds: Record<string, CameraBackground> | undefined,
  keyFromCamera = false
): LayoutSettings {
  const { cameraBackground: _previous, ...rest } = layout
  const cameraBackground = normalizeCameraBackground(cameraId ? backgrounds?.[cameraId] : undefined)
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
    cameraBackgrounds?: Record<string, CameraBackground>
    cameraBackgroundMigration?: number
  }
): LayoutSettings {
  return cameraBackgroundLayout(
    cameraLookLayout(layout, cameraId, settings.cameraLooks),
    cameraId,
    settings.cameraBackgrounds,
    cameraBackgroundMigrated(settings.cameraBackgroundMigration)
  )
}

function decodeWindowsDshowCameraName(id: string): string | undefined {
  const prefix = 'camera:windows-dshow:'
  if (!id.startsWith(prefix)) return undefined
  const rest = id.slice(prefix.length)
  const tilde = rest.indexOf('~')
  const hex = tilde === -1 ? rest : rest.slice(0, tilde)
  if (!hex || hex.length % 2 !== 0) return undefined
  const bytes = new Uint8Array(hex.length / 2)
  for (let i = 0; i < hex.length; i += 2) {
    const byte = Number.parseInt(hex.slice(i, i + 2), 16)
    if (Number.isNaN(byte)) return undefined
    bytes[i / 2] = byte
  }
  const decoded = new TextDecoder().decode(bytes).trim()
  return decoded.length > 0 ? decoded : undefined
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
 * Plan 279 M1: carries per-camera `cameraBackgrounds` and `cameraLooks` across
 * a reconciled `cameraId` change (linked `alternateId` move, or startup with
 * both twins plugged in whose base name matches the missing pick). Returns a
 * new settings object when anything changed, or `null` otherwise.
 */
export function moveCameraSettingsOnReconcile<
  T extends {
    cameraLooks?: Record<string, CameraLook>
    cameraBackgrounds?: Record<string, CameraBackground>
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
    let changed = false
    let nextBackgrounds: Record<string, CameraBackground> | undefined
    if (settings.cameraBackgrounds) {
      const moved = normalizeCameraBackground(settings.cameraBackgrounds[beforeId])
      if (moved) {
        nextBackgrounds = { ...settings.cameraBackgrounds }
        delete nextBackgrounds[beforeId]
        nextBackgrounds[nextId] = moved
        changed = true
      }
    }
    let nextLooks: Record<string, CameraLook> | undefined
    if (settings.cameraLooks) {
      const moved = normalizeCameraLook(settings.cameraLooks[beforeId])
      if (moved) {
        nextLooks = { ...settings.cameraLooks }
        delete nextLooks[beforeId]
        nextLooks[nextId] = moved
        changed = true
      }
    }
    if (!changed) return null
    return {
      ...settings,
      ...(nextBackgrounds ? { cameraBackgrounds: nextBackgrounds } : {}),
      ...(nextLooks ? { cameraLooks: nextLooks } : {})
    }
  }

  if (!cameraBaseNameMatchesMissingPick(beforeId, beforeName, nextDevice)) return null

  let changed = false
  let nextBackgrounds: Record<string, CameraBackground> | undefined
  if (settings.cameraBackgrounds) {
    const beforeBg = normalizeCameraBackground(settings.cameraBackgrounds[beforeId])
    if (beforeBg && beforeBg.mode !== 'off') {
      const nextBg = normalizeCameraBackground(settings.cameraBackgrounds[nextId])
      if (!nextBg || nextBg.mode === 'off') {
        nextBackgrounds = { ...settings.cameraBackgrounds, [nextId]: beforeBg }
        changed = true
      }
    }
  }
  let nextLooks: Record<string, CameraLook> | undefined
  if (settings.cameraLooks) {
    const beforeLook = normalizeCameraLook(settings.cameraLooks[beforeId])
    if (beforeLook && !normalizeCameraLook(settings.cameraLooks[nextId])) {
      nextLooks = { ...settings.cameraLooks, [nextId]: beforeLook }
      changed = true
    }
  }
  if (!changed) return null
  return {
    ...settings,
    ...(nextBackgrounds ? { cameraBackgrounds: nextBackgrounds } : {}),
    ...(nextLooks ? { cameraLooks: nextLooks } : {})
  }
}

/**
 * Plan 279 M1: read-only settings projection where every camera carrying
 * `alternateId` resolves `cameraBackgrounds` and `cameraLooks` under both its
 * listed `id` and its `alternateId`. Never persists back to storage.
 */
export function withCameraAliasesResolved<
  T extends {
    cameraLooks?: Record<string, CameraLook>
    cameraBackgrounds?: Record<string, CameraBackground>
  }
>(settings: T, devices: readonly Device[]): T {
  const pairs: Array<[string, string]> = []
  for (const device of devices) {
    if (device.kind !== 'camera') continue
    if (!device.alternateId || device.alternateId === device.id) continue
    pairs.push([device.id, device.alternateId])
  }
  if (!pairs.length) return settings

  let nextBackgrounds: Record<string, CameraBackground> | undefined
  if (settings.cameraBackgrounds) {
    const existing = settings.cameraBackgrounds
    for (const [idA, idB] of pairs) {
      const bgA = normalizeCameraBackground(existing[idA])
      const bgB = normalizeCameraBackground(existing[idB])
      let winner: CameraBackground | undefined
      if (bgA && !bgB) {
        winner = bgA
      } else if (!bgA && bgB) {
        winner = bgB
      } else if (bgA && bgB) {
        if (isLinuxByPathCameraId(idB)) {
          winner = bgA
        } else {
          const aActive = bgA.mode !== 'off'
          const bActive = bgB.mode !== 'off'
          if (aActive && !bActive) winner = bgA
          else if (bActive && !aActive) winner = bgB
        }
      }
      if (winner) {
        nextBackgrounds ??= { ...existing }
        nextBackgrounds[idA] = winner
        nextBackgrounds[idB] = winner
      }
    }
  }

  let nextLooks: Record<string, CameraLook> | undefined
  if (settings.cameraLooks) {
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
  }

  if (!nextBackgrounds && !nextLooks) return settings
  return {
    ...settings,
    ...(nextBackgrounds ? { cameraBackgrounds: nextBackgrounds } : {}),
    ...(nextLooks ? { cameraLooks: nextLooks } : {})
  }
}
