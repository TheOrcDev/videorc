import type {
  AudioSettings,
  Device,
  EffectiveSceneBackground,
  LayoutSettings,
  Scene,
  SourceSelection
} from './backend'
import {
  cameraAlternateIdMatches,
  defaultCaptureConfig,
  findRememberedSource,
  isOldWindowsScreenSourceId,
  isWindowsScreenSourceId,
  PICK_SCREEN_AGAIN,
  sourceStandIn,
  layoutPresetNeedsCamera,
  layoutPresetNeedsScreen,
  normalizeLayoutSettings,
  normalizeSourceVisibility,
  storedLayoutPreset,
  WINDOWS_SCREEN_GONE,
  wantedSourceSelection
} from './capture'
import { BUILTIN_LAYOUTS } from './layout-framing-memory'
import { canonicalJson } from './scene-visibility-identity'
import { sceneSourceOffBlockedReason } from './start-blocked-copy'
import { BUNDLED_BACKGROUND_MANIFEST } from '../../../shared/background-import'
import { currentPosterAssetId, parseLivePosterAssetId } from '../../../shared/live-background-ids'

export const SCENE_LIBRARY_KEY = 'videorc.scene-presets.v1'
export const WORKING_SCENE_KEY = 'videorc.working-scene.v1'
export type SceneApp = { bundleId: string; name: string; follows: boolean }
export type VisualSources = Pick<
  SourceSelection,
  | 'cameraId'
  | 'cameraName'
  | 'cameraOff'
  | 'captureOff'
  | 'screenId'
  | 'screenName'
  | 'screenUuid'
  | 'windowId'
  | 'windowName'
  | 'testPattern'
> & { app?: SceneApp }
export type SavedSceneBackground = Omit<EffectiveSceneBackground, 'managedAssetPath'> & {
  fileName?: string
}
export type SceneVisual = {
  layout: LayoutSettings
  sources: VisualSources
  background: SavedSceneBackground | null
}
/**
 * What a saved scene hears (owner, 2026-10-27): its microphone, None
 * included, and System audio On or Off. Levels and mute stay with the mixer,
 * like recording and streaming settings.
 */
export type SceneAudio = Pick<SourceSelection, 'microphoneId' | 'microphoneName'> & {
  microphoneOff: boolean
  systemAudioEnabled: boolean
}
export type SceneMicrophone = Pick<
  SourceSelection,
  'microphoneId' | 'microphoneName' | 'microphoneOff'
>
export type SavedScene = {
  id: string
  name: string
  createdAt: string
  updatedAt: string
  visual: SceneVisual
  /** Absent on a scene saved before scenes kept audio: applying it leaves audio as it is. */
  audio?: SceneAudio
  /**
   * Plan 249 S12: the room's guest roles for this scene, a versioned
   * extension beside the native fields (which it never changes). Absent: the
   * stable default guest layout. Kept as saved here; the room adapter
   * (lazy, `cloud-scene.ts` `parseCloudSceneExtension`) reads the versions it
   * knows and uses the default for anything else, so no version is lost.
   */
  cloud?: SavedSceneCloud
}
/** A bounded, versioned extension, kept as saved. */
export type SavedSceneCloud = { version: number } & Record<string, unknown>
const SAVED_SCENE_CLOUD_MAX_CHARS = 4096
/** Keep a bounded versioned object; drop only what is not one. */
export function normalizeSavedSceneCloud(raw: unknown): SavedSceneCloud | undefined {
  if (raw === undefined || !raw || typeof raw !== 'object' || Array.isArray(raw)) return undefined
  const version = (raw as { version?: unknown }).version
  if (!Number.isSafeInteger(version) || (version as number) < 1) return undefined
  try {
    const text = JSON.stringify(raw)
    return text.length <= SAVED_SCENE_CLOUD_MAX_CHARS
      ? (JSON.parse(text) as SavedSceneCloud)
      : undefined
  } catch {
    return undefined
  }
}
export type ScenePresetLibrary = { version: 1; scenes: SavedScene[] }
export type WorkingScene = {
  version: 1
  origin?: 'builtin' | 'saved'
  sceneId: string | null
  visual: SceneVisual
}

/** Invalid optional fields never discard a scene or opt it into following. */
export function normalizeSceneApp(raw: unknown): SceneApp | undefined {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return undefined
  const data = raw as Record<string, unknown>
  if (
    typeof data.bundleId !== 'string' ||
    !/^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+$/.test(data.bundleId)
  )
    return undefined
  return {
    bundleId: data.bundleId,
    name: typeof data.name === 'string' && data.name.trim() ? data.name.trim() : data.bundleId,
    follows: data.follows === true
  }
}

export function visualSources(sources: VisualSources & SourceSelection): VisualSources {
  return usingVisualSources({ ...wantedSourceSelection(sources), app: sources.app })
}

/** Availability checks judge the sources in use, while saved scenes keep the choice. */
export function usingVisualSources(sources: VisualSources): VisualSources {
  const app = normalizeSceneApp(sources.app)
  return {
    cameraId: sources.cameraId,
    cameraName: sources.cameraName,
    // Match capture reconciliation: a selected ID wins over a stale Off flag.
    // Legacy absent flags remain automatic selection, never inferred Off.
    // Always project a boolean so apply/checkpoint restore clears prior Off.
    cameraOff: sources.cameraOff === true && !sources.cameraId,
    // Plan 0002 (release test 146): the same projection for a screen set to None.
    captureOff: sources.captureOff === true && !sources.screenId && !sources.windowId,
    screenId: sources.screenId,
    screenName: sources.screenName,
    // Plan 213 F1: a malformed UUID is dropped, never the scene; one left
    // over without its display is no pick.
    screenUuid:
      typeof sources.screenUuid === 'string' &&
      sources.screenUuid &&
      (sources.screenId || sources.screenName)
        ? sources.screenUuid
        : undefined,
    windowId: sources.windowId,
    windowName: sources.windowName,
    ...(app ? { app } : {}),
    testPattern: sources.testPattern === true
  }
}
export function sceneAudio(
  sources: SceneMicrophone,
  audio: Pick<AudioSettings, 'systemAudioEnabled'>
): SceneAudio {
  return {
    microphoneId: sources.microphoneId,
    microphoneName: sources.microphoneName,
    // Like cameraOff: a chosen microphone wins over a stale None.
    microphoneOff: sources.microphoneOff === true && !sources.microphoneId,
    systemAudioEnabled: audio.systemAudioEnabled === true
  }
}
export function normalizeSceneAudio(raw: unknown): SceneAudio | undefined {
  if (raw === undefined) return undefined
  if (!raw || typeof raw !== 'object') throw new Error('Invalid scene audio')
  const data = raw as SceneAudio
  if (
    data.microphoneId !== undefined &&
    (typeof data.microphoneId !== 'string' || data.microphoneId.length === 0)
  )
    throw new Error('Invalid microphone identity')
  if (data.microphoneName !== undefined && typeof data.microphoneName !== 'string')
    throw new Error('Invalid microphone label')
  if (typeof data.microphoneOff !== 'boolean' || typeof data.systemAudioEnabled !== 'boolean')
    throw new Error('Invalid scene audio')
  return sceneAudio(data, data)
}
/**
 * Whether the working audio is what the saved scene keeps. A scene saved
 * before scenes kept audio, or with no microphone ever chosen, holds no
 * opinion on that part.
 */
export function sameSceneAudio(saved: SceneAudio | undefined, working: SceneAudio): boolean {
  if (!saved) return true
  const microphoneChosen = Boolean(saved.microphoneId) || saved.microphoneOff
  return (
    saved.systemAudioEnabled === working.systemAudioEnabled &&
    (!microphoneChosen ||
      (saved.microphoneId === working.microphoneId &&
        saved.microphoneOff === working.microphoneOff))
  )
}
/**
 * The microphone a saved scene switches to: None, or its microphone while
 * it is listed as available. Null keeps the current one: nothing was chosen,
 * or the chosen one is gone (it can come back).
 */
export function sceneMicrophone(
  audio: SceneAudio,
  devices: readonly Device[]
): SceneMicrophone | null {
  if (audio.microphoneOff)
    return { microphoneId: undefined, microphoneName: undefined, microphoneOff: true }
  if (
    !audio.microphoneId ||
    !devices.some(
      (device) =>
        device.id === audio.microphoneId &&
        device.kind === 'microphone' &&
        device.status === 'available'
    )
  )
    return null
  return {
    microphoneId: audio.microphoneId,
    microphoneName: audio.microphoneName,
    microphoneOff: false
  }
}
export function snapshotBackground(
  background: EffectiveSceneBackground | null | undefined
): SavedSceneBackground | null {
  if (!background) return null
  const { managedAssetPath, ...style } = background
  const bundled =
    BUNDLED_BACKGROUND_MANIFEST.some((entry) => entry.id === style.assetId) ||
    parseLivePosterAssetId(style.assetId) !== null
  return {
    ...style,
    ...(!bundled
      ? { fileName: decodeURIComponent(managedAssetPath.split(/[\\/]/).pop() ?? '') }
      : {})
  }
}
/**
 * Whether two backgrounds are one picture in one style. Key order is not
 * content: the backend's scene replies write a background's keys
 * alphabetically and the registry writes them in declaration order, so a
 * plain JSON.stringify comparison never matched a committed picture to its
 * slot (ogre 2026-11-06: the applied tile stayed "Apply", and a second
 * click applied it again instead of taking it off).
 */
export function sameSceneBackground(
  a: EffectiveSceneBackground | null | undefined,
  b: EffectiveSceneBackground | null | undefined
): boolean {
  return canonicalJson(snapshotBackground(a)) === canonicalJson(snapshotBackground(b))
}
export function normalizeSavedBackground(raw: unknown): SavedSceneBackground | null {
  if (raw === null) return null
  if (!raw || typeof raw !== 'object') throw new Error('Invalid saved background')
  const data = raw as SavedSceneBackground
  if (typeof data.assetId !== 'string' || !/^[A-Za-z0-9_-]{1,128}$/.test(data.assetId))
    throw new Error('Invalid background identity')
  const assetId = currentPosterAssetId(data.assetId)
  // Plan 190: a live background's poster is bundled; its shader rides along.
  const livePoster = parseLivePosterAssetId(assetId)
  const builtin =
    BUNDLED_BACKGROUND_MANIFEST.some((entry) => entry.id === assetId) || livePoster !== null
  if (
    !builtin &&
    (typeof data.fileName !== 'string' ||
      !['png', 'jpg', 'jpeg', 'webp'].some((ext) => data.fileName === `${assetId}.${ext}`))
  )
    throw new Error('Invalid managed background descriptor')
  const clamp = (value: unknown, fallback: number, min: number, max: number): number =>
    typeof value === 'number' && Number.isFinite(value)
      ? Math.max(min, Math.min(max, value))
      : fallback
  return {
    assetId,
    ...(!builtin ? { fileName: data.fileName } : {}),
    fit: data.fit === 'fit' || data.fit === 'stretch' ? data.fit : 'fill',
    scale: clamp(data.scale, 100, 50, 200),
    offsetX: clamp(data.offsetX, 0, -100, 100),
    offsetY: clamp(data.offsetY, 0, -100, 100),
    blurPx: clamp(data.blurPx, 0, 0, 40),
    dimPercent: clamp(data.dimPercent, 0, 0, 80),
    saturationPercent: clamp(data.saturationPercent, 100, 0, 150),
    vignettePercent: clamp(data.vignettePercent, 0, 0, 100),
    visibilityPercent: clamp(data.visibilityPercent, 20, 0, 40),
    // The poster names the background and look; a stored spec adds the motion.
    ...(livePoster && {
      live: { ...livePoster, motion: data.live?.motion === 'normal' ? 'normal' : 'calm' }
    })
  }
}
export function resolveSavedBackground(
  background: SavedSceneBackground | null
): EffectiveSceneBackground | null {
  if (!background) return null
  const { fileName, ...style } = normalizeSavedBackground(background)!
  const livePoster = parseLivePosterAssetId(style.assetId)
  const name =
    BUNDLED_BACKGROUND_MANIFEST.find((entry) => entry.id === style.assetId)?.fileName ??
    (livePoster ? `${style.assetId}.webp` : fileName!)
  // The existing managed-asset protocol and backend capability registry resolve
  // this filename inside app-owned roots. Persisted arbitrary paths never survive.
  return { ...style, managedAssetPath: `videorc-asset://background/${encodeURIComponent(name)}` }
}
/**
 * A scene's layout keys that the default layout leaves out while they are at
 * their default, so the known-keys filter below would drop them: the vertical
 * camera-only scene's Framing, kept while Fit (portrait camera plan, Slice 2).
 * Electron sets none of them; it keeps them so a GPUI-saved scene survives.
 */
const SCENE_LAYOUT_OPTIONAL_KEYS = [
  'verticalCameraFraming'
] as const satisfies readonly (keyof LayoutSettings)[]
export function normalizeSceneVisual(raw: unknown): SceneVisual {
  if (!raw || typeof raw !== 'object') throw new Error('Invalid visual snapshot')
  const data = raw as SceneVisual
  if (
    !data.layout ||
    !BUILTIN_LAYOUTS.some(({ id }) => id === storedLayoutPreset(data.layout.layoutPreset)) ||
    !data.sources ||
    typeof data.sources !== 'object'
  )
    throw new Error('Invalid scene layout or sources')
  const visibility = data.layout.sourceVisibility
  if (
    visibility !== undefined &&
    (!visibility ||
      typeof visibility !== 'object' ||
      Array.isArray(visibility) ||
      Object.entries(visibility).some(
        ([role, value]) => !['camera', 'capture'].includes(role) || typeof value !== 'boolean'
      ))
  )
    throw new Error('Invalid source visibility')
  if (data.sources.cameraOff !== undefined && typeof data.sources.cameraOff !== 'boolean')
    throw new Error('Invalid camera Off intent')
  if (data.sources.captureOff !== undefined && typeof data.sources.captureOff !== 'boolean')
    throw new Error('Invalid screen None intent')
  for (const key of ['cameraId', 'screenId', 'windowId'] as const) {
    if (
      data.sources[key] !== undefined &&
      (typeof data.sources[key] !== 'string' || data.sources[key]!.length === 0)
    )
      throw new Error('Invalid source identity')
  }
  for (const key of ['cameraName', 'screenName', 'windowName'] as const) {
    if (data.sources[key] !== undefined && typeof data.sources[key] !== 'string')
      throw new Error('Invalid source label')
  }
  const allowedLayout = Object.fromEntries(
    [...Object.keys(defaultCaptureConfig.layout), ...SCENE_LAYOUT_OPTIONAL_KEYS].map((key) => [
      key,
      data.layout[key as keyof LayoutSettings]
    ])
  )
  const layout = structuredClone(normalizeLayoutSettings(allowedLayout))
  layout.sourceTransformOverrides = Object.fromEntries(
    Object.entries(layout.sourceTransformOverrides).sort(([a], [b]) => a.localeCompare(b))
  )
  return {
    layout,
    sources: visualSources(data.sources),
    background: normalizeSavedBackground(data.background)
  }
}
export function sceneNameError(
  name: string,
  scenes: readonly Pick<SavedScene, 'id' | 'name'>[],
  exceptId?: string
): string | null {
  const trimmed = name.trim()
  if (!trimmed || trimmed.length > 80) return 'Use a name between 1 and 80 characters.'
  return scenes.some(
    (scene) =>
      scene.id !== exceptId && scene.name.toLocaleLowerCase() === trimmed.toLocaleLowerCase()
  )
    ? 'A scene with this name already exists.'
    : null
}
export function hydrateSceneLibrary(raw: unknown): {
  library: ScenePresetLibrary
  readOnly: boolean
  error: string | null
} {
  const empty: ScenePresetLibrary = { version: 1, scenes: [] }
  if (raw == null) return { library: empty, readOnly: false, error: null }
  const data = raw as Partial<ScenePresetLibrary>
  if (data.version !== 1)
    return {
      library: empty,
      readOnly: true,
      error: 'Update Videorc to open these scenes. Your saved data is preserved.'
    }
  const scenes: SavedScene[] = []
  for (const entry of Array.isArray(data.scenes) ? data.scenes : []) {
    try {
      if (
        !entry ||
        typeof entry.id !== 'string' ||
        !entry.id ||
        scenes.some((scene) => scene.id === entry.id) ||
        typeof entry.name !== 'string' ||
        sceneNameError(entry.name, scenes) ||
        typeof entry.createdAt !== 'string' ||
        typeof entry.updatedAt !== 'string'
      )
        continue
      const audio = normalizeSceneAudio(entry.audio)
      const cloud = normalizeSavedSceneCloud(entry.cloud)
      scenes.push({
        id: entry.id,
        name: entry.name.trim(),
        createdAt: entry.createdAt,
        updatedAt: entry.updatedAt,
        visual: normalizeSceneVisual(entry.visual),
        ...(audio ? { audio } : {}),
        ...(cloud ? { cloud } : {})
      })
    } catch {
      /* Reject only the malformed entry. */
    }
  }
  return {
    library: { version: 1, scenes },
    readOnly: false,
    error:
      scenes.length !== (Array.isArray(data.scenes) ? data.scenes.length : 0)
        ? "Some invalid scenes couldn't be loaded."
        : null
  }
}
export function hydrateWorkingScene(raw: unknown): WorkingScene | null {
  try {
    const data = raw as WorkingScene
    if (data?.version !== 1 || (data.sceneId !== null && typeof data.sceneId !== 'string'))
      return null
    return {
      version: 1,
      origin: data.origin === 'saved' || data.sceneId ? 'saved' : 'builtin',
      sceneId: data.sceneId,
      visual: normalizeSceneVisual(data.visual)
    }
  } catch {
    return null
  }
}
export function sameSceneVisual(a: SceneVisual, b: SceneVisual): boolean {
  const left = normalizeSceneVisual(a)
  const right = normalizeSceneVisual(b)
  // Plan 213 F1: a display's name (its size included) and UUID describe the
  // display a scene names; the same UUID is the same display under any id,
  // and another UUID is another display under the same one.
  const [leftUuid, rightUuid] = [left.sources.screenUuid, right.sources.screenUuid]
  if (leftUuid && rightUuid && leftUuid !== rightUuid) return false
  const sameDisplay = Boolean(leftUuid) && leftUuid === rightUuid
  const comparable = ({ sources, ...visual }: SceneVisual) => {
    if (!sources.screenId) return { ...visual, sources }
    const { screenName: _name, screenUuid: _uuid, screenId, ...rest } = sources
    return { ...visual, sources: { ...rest, screenId: sameDisplay ? undefined : screenId } }
  }
  return JSON.stringify(comparable(left)) === JSON.stringify(comparable(right))
}

/**
 * The display a scene shows, listed now (plan 213 F1): by its UUID first, as
 * macOS can give a reconnected display a new id, then by id, then by name.
 */
export function sceneDisplay(
  sources: VisualSources,
  devices: readonly Device[]
): Device | undefined {
  if (sources.windowId || sources.app) return undefined
  return findRememberedSource(
    sources.screenId,
    sources.screenName,
    devices.filter((device) => device.kind === 'screen' && device.status === 'available'),
    sources.screenUuid
  )
}

/** The scene's sources with its display as listed now, when that is another id. */
export function withSceneDisplay(visual: SceneVisual, devices: readonly Device[]): SceneVisual {
  const display = sceneDisplay(visual.sources, devices)
  if (!display || display.id === visual.sources.screenId) return visual
  return {
    ...visual,
    sources: {
      ...visual.sources,
      screenId: display.id,
      screenName: display.name,
      screenUuid: display.displayUuid
    }
  }
}

/**
 * What a saved scene keeps of its display once it is found (plan 213 F1): the
 * id, name and UUID it is listed under now, when it is the same display (its
 * UUID, or its id when the scene kept no UUID). `null` when nothing changed
 * or the display was found only by id or name against the scene's UUID.
 */
export function sceneDisplayRefresh(
  sources: VisualSources,
  devices: readonly Device[]
): Pick<VisualSources, 'screenId' | 'screenName' | 'screenUuid'> | null {
  const display = sceneDisplay(sources, devices)
  if (!display) return null
  const same = sources.screenUuid
    ? display.displayUuid === sources.screenUuid
    : // An old Windows id is only ever found as the monitor it must mean.
      display.id === sources.screenId || isOldWindowsScreenSourceId(sources.screenId)
  if (
    !same ||
    (display.id === sources.screenId &&
      display.name === sources.screenName &&
      display.displayUuid === sources.screenUuid)
  )
    return null
  return { screenId: display.id, screenName: display.name, screenUuid: display.displayUuid }
}
/** A source a scene needs that isn't usable now: turned off, or chosen but gone. */
export type SceneSourceGap = {
  source: 'camera' | 'screen'
  state: 'off' | 'unavailable'
}

/**
 * The sources a scene needs that can't be used now (plan 174 S3.3, B-20): the
 * camera when its layout shows one, the screen or window when its layout
 * shows one (a test pattern stands in for no screen). Freeform needs what it
 * has. `off` is nothing chosen; `unavailable` is chosen but not listed as
 * available.
 */
export function sceneSourceGaps(visual: SceneVisual, devices: readonly Device[]): SceneSourceGap[] {
  const gaps: SceneSourceGap[] = []
  const check = (
    id: string | undefined,
    kind: Device['kind'],
    source: SceneSourceGap['source']
  ) => {
    if (!id) gaps.push({ source, state: 'off' })
    else if (
      !devices.some(
        (device) => device.id === id && device.kind === kind && device.status === 'available'
      )
    )
      gaps.push({ source, state: 'unavailable' })
  }
  if (
    visual.layout.arrangementMode === 'freeform'
      ? Boolean(visual.sources.cameraId)
      : layoutPresetNeedsCamera(visual.layout.layoutPreset)
  ) {
    const cameraId = visual.sources.cameraId
    if (!cameraId) {
      gaps.push({ source: 'camera', state: 'off' })
    } else {
      const exact = devices.some(
        (device) =>
          device.id === cameraId && device.kind === 'camera' && device.status === 'available'
      )
      const uniqueAlternate =
        !exact &&
        devices.filter(
          (device) =>
            device.kind === 'camera' &&
            device.status === 'available' &&
            cameraAlternateIdMatches(device, cameraId, visual.sources.cameraName)
        ).length === 1
      if (!exact && !uniqueAlternate) {
        gaps.push({ source: 'camera', state: 'unavailable' })
      }
    }
  }
  const baseId = visual.sources.windowId ?? visual.sources.screenId
  if (
    (visual.layout.arrangementMode === 'freeform' ||
      layoutPresetNeedsScreen(visual.layout.layoutPreset)) &&
    (!visual.sources.testPattern || baseId)
  ) {
    // App identities require resolution, not a stale-window-id refusal.
    if (visual.sources.app) return gaps
    if (visual.sources.windowId) check(baseId, 'window', 'screen')
    // Plan 213 F1: found by its UUID first; its old id on another display is not it.
    else if (!sceneDisplay(visual.sources, devices))
      gaps.push({ source: 'screen', state: baseId ? 'unavailable' : 'off' })
  }
  return gaps
}

/**
 * Which sources the scene shows that the streamer turned off on purpose
 * (Screen None, Camera Off). A start would wait for frames that never come
 * (retest 150): the backend refused it with "preview source(s) produced no
 * frames". A chosen-but-missing source is not this: it can come back.
 */
export function sceneSourcesTurnedOff(
  visual: SceneVisual,
  devices: readonly Device[]
): { screen: boolean; camera: boolean } {
  const gaps = sceneSourceGaps(visual, devices)
  const off = (source: SceneSourceGap['source']) =>
    gaps.some((gap) => gap.source === source && gap.state === 'off')
  return {
    screen: visual.sources.captureOff === true && off('screen'),
    camera: visual.sources.cameraOff === true && off('camera')
  }
}

/**
 * Why a start waits when the chosen Windows screen is not there, or null.
 * Nothing stands in for it, so the take would have no screen at all. Only where
 * Screen set to None would wait too: a scene that shows a screen, with nothing
 * else in its place.
 */
export function missingWindowsScreenReason(
  layout: LayoutSettings,
  sources: SourceSelection,
  devices: readonly Device[]
): string | null {
  if (!isWindowsScreenSourceId(sources.wantedScreenId) || sources.captureOff === true) return null
  if (sources.screenId || sources.windowId) return null
  const gaps = sceneSourceGaps(
    { layout, sources: usingVisualSources(sources), background: null },
    devices
  )
  if (!gaps.some((gap) => gap.source === 'screen')) return null
  return sourceStandIn(sources, 'capture', [...devices])?.pickAgain
    ? PICK_SCREEN_AGAIN
    : WINDOWS_SCREEN_GONE
}

/** The scene's own source problem that makes a start wait: the missing Windows
 * screen first, as the native app says it, then what is turned off. */
export function sceneSourceBlockedReason(
  turnedOff: { screen: boolean; camera: boolean },
  layout: LayoutSettings,
  sources: SourceSelection,
  devices: readonly Device[]
): string | null {
  return (
    missingWindowsScreenReason(layout, sources, devices) ?? sceneSourceOffBlockedReason(turnedOff)
  )
}

export function sceneSourceProblems(visual: SceneVisual, devices: readonly Device[]): string[] {
  // A source turned off on purpose (Screen None, Camera Off) is not
  // "unavailable", and there is nothing to replace (retest 150).
  return sceneSourceGaps(visual, devices).map(({ source, state }) =>
    source === 'camera'
      ? state === 'off'
        ? 'Camera is off. Turn it on in Sources to use this scene.'
        : 'Camera unavailable. Choose a replacement in Sources.'
      : state === 'off'
        ? 'No screen is chosen. Choose one in Sources to use this scene.'
        : 'Screen or window unavailable. Choose a replacement in Sources.'
  )
}

const SCENE_LIST = new Intl.ListFormat('en-US', { style: 'long', type: 'conjunction' })

/**
 * The one line under a scene gallery that says why some scenes can't be
 * chosen (plan 174 S3.3, B-20), instead of a per-card title that said
 * "unavailable. Choose a replacement." even when the camera was simply Off.
 * One sentence per missing source, naming the scenes it blocks. Null when
 * every scene can be chosen.
 */
export function sceneGalleryReason(
  blocked: readonly { label: string; gaps: readonly SceneSourceGap[] }[]
): string | null {
  const sentences: string[] = []
  for (const source of ['camera', 'screen'] as const) {
    const scenes = blocked.filter((scene) => scene.gaps.some((gap) => gap.source === source))
    if (scenes.length === 0) continue
    const labels = SCENE_LIST.format([...new Set(scenes.map((scene) => scene.label))])
    const off = scenes.some((scene) =>
      scene.gaps.some((gap) => gap.source === source && gap.state === 'off')
    )
    sentences.push(
      source === 'camera'
        ? off
          ? `Camera is off. Choose one in Sources to use ${labels}.`
          : `Your camera isn't available. Choose another in Sources to use ${labels}.`
        : off
          ? `No screen is chosen. Choose one in Sources to use ${labels}.`
          : `Your screen isn't available. Choose another in Sources to use ${labels}.`
    )
  }
  return sentences.length > 0 ? sentences.join(' ') : null
}

/** Acknowledged roles only; never infer visibility from absence or device IDs. */
export function sourceVisibilityFromScene(
  scene: Scene,
  current: LayoutSettings['sourceVisibility']
) {
  const visibility = normalizeSourceVisibility(current)
  for (const source of scene.sources) {
    if (source.kind === 'camera') visibility.camera = source.visible
    if (source.kind === 'screen' || source.kind === 'window' || source.kind === 'test-pattern')
      visibility.capture = source.visible
  }
  return visibility
}

export type SceneOrientation = 'horizontal' | 'vertical'
