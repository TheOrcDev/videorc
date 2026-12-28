// Live backgrounds (plans 190 and 194): the ids and defaults the eager bundle
// needs. Names, looks and thumbnails live in the lazy Assets chunk
// (renderer/src/lib/live-backgrounds.ts); the backend owns the shaders and the
// catalogue (crates/videorc-backend/src/live_background/), and the generated
// `live-backgrounds.catalog.generated.json` pins both to it.

/** Each live background with its first look, which a click on its tile applies. */
export const LIVE_BACKGROUND_DEFAULT_LOOKS = {
  silk: 'satin',
  'side-rays': 'sunbeam',
  'plasma-wave': 'plasma',
  'liquid-chrome': 'polished',
  'line-waves': 'silk',
  beams: 'studio',
  'color-bends': 'default',
  dither: 'classic',
  ferrofluid: 'studio',
  'ghost-fibers': 'violet',
  veils: 'cold-veil',
  smoke: 'wisps',
  topography: 'night-lines',
  'dot-field': 'night-relief',
  'pixel-valley': 'dusk',
  'rainy-window': 'evening',
  canyon: 'sandstone',
  cloudbank: 'storm-light',
  frost: 'blue-ice',
  'sea-villa': 'daylight',
  'robot-room': 'neon'
} as const

export type LiveBackgroundId = keyof typeof LIVE_BACKGROUND_DEFAULT_LOOKS

export const LIVE_BACKGROUND_IDS = Object.keys(LIVE_BACKGROUND_DEFAULT_LOOKS) as LiveBackgroundId[]

/** The rooms: a sharp still with small films in it, drawn by the engine only. */
export const LIVE_BACKGROUND_ROOMS: readonly LiveBackgroundId[] = ['sea-villa', 'robot-room']

/** Calm runs at half the React Bits speed (plan 190 D5). */
export type LiveBackgroundMotion = 'calm' | 'normal'

const POSTER_ID = new RegExp(`^live-(${LIVE_BACKGROUND_IDS.join('|')})-([a-z][a-z0-9-]{0,31})$`)

export function isLiveBackgroundId(value: unknown): value is LiveBackgroundId {
  return LIVE_BACKGROUND_IDS.includes(value as LiveBackgroundId)
}

/** A well-formed look id (the backend draws the first look for an unknown one). */
export function isLiveBackgroundLook(value: unknown): value is string {
  return typeof value === 'string' && /^[a-z][a-z0-9-]{0,31}$/.test(value)
}

/** The bundled poster's managed asset id (`live-<id>-<look>`). */
export function livePosterAssetId(id: LiveBackgroundId, look: string): string {
  return `live-${id}-${look}`
}

/** The poster's file in the bundled backgrounds folder. */
export function livePosterFileName(id: LiveBackgroundId, look: string): string {
  return `${livePosterAssetId(id, look)}.webp`
}

/**
 * The looks of Horizon, which shipped in 0.40.3 only, and what stands in for
 * each: a scene that has one keeps its other settings and never notices.
 */
const RETIRED_POSTERS: Readonly<Record<string, string>> = {
  'live-horizon-silver-line': 'live-smoke-wisps',
  'live-horizon-orbit': 'live-veils-cold-veil',
  'live-horizon-coal-edge': 'live-veils-ember'
}

/** A stored asset id, or its stand-in when it names a live background that is gone. */
export function currentPosterAssetId(assetId: string): string {
  return Object.hasOwn(RETIRED_POSTERS, assetId) ? RETIRED_POSTERS[assetId] : assetId
}

/** Splits a poster asset id back into its background and look, or null. */
export function parseLivePosterAssetId(
  assetId: string
): { id: LiveBackgroundId; look: string } | null {
  const match = POSTER_ID.exec(assetId)
  return match ? { id: match[1] as LiveBackgroundId, look: match[2] } : null
}
