// Live backgrounds in Assets (plans 190 S8 and 194 S6): names, looks,
// thumbnails and the words for a still frame. Lazy: only the Assets page
// imports this module, so the catalogue and the thumbnails stay out of
// the eager bundle. The eager registry (`background-assets.ts`) knows ids and
// default looks only.

import beamsChrome from '../assets/backgrounds/live-thumbs/live-beams-chrome.webp'
import beamsEmber from '../assets/backgrounds/live-thumbs/live-beams-ember.webp'
import beamsStudio from '../assets/backgrounds/live-thumbs/live-beams-studio.webp'
import colorBendsDefault from '../assets/backgrounds/live-thumbs/live-color-bends-default.webp'
import colorBendsEmber from '../assets/backgrounds/live-thumbs/live-color-bends-ember.webp'
import colorBendsOcean from '../assets/backgrounds/live-thumbs/live-color-bends-ocean.webp'
import ditherAmber from '../assets/backgrounds/live-thumbs/live-dither-amber.webp'
import ditherBlueprint from '../assets/backgrounds/live-thumbs/live-dither-blueprint.webp'
import ditherClassic from '../assets/backgrounds/live-thumbs/live-dither-classic.webp'
import canyonSandstone from '../assets/backgrounds/live-thumbs/live-canyon-sandstone.webp'
import cloudbankStormLight from '../assets/backgrounds/live-thumbs/live-cloudbank-storm-light.webp'
import frostBlueIce from '../assets/backgrounds/live-thumbs/live-frost-blue-ice.webp'
import dotFieldDrumSkin from '../assets/backgrounds/live-thumbs/live-dot-field-drum-skin.webp'
import dotFieldNightRelief from '../assets/backgrounds/live-thumbs/live-dot-field-night-relief.webp'
import dotFieldReeds from '../assets/backgrounds/live-thumbs/live-dot-field-reeds.webp'
import ferrofluidEmber from '../assets/backgrounds/live-thumbs/live-ferrofluid-ember.webp'
import ferrofluidFrost from '../assets/backgrounds/live-thumbs/live-ferrofluid-frost.webp'
import ferrofluidStudio from '../assets/backgrounds/live-thumbs/live-ferrofluid-studio.webp'
import ghostFibersEmber from '../assets/backgrounds/live-thumbs/live-ghost-fibers-ember.webp'
import ghostFibersFiber from '../assets/backgrounds/live-thumbs/live-ghost-fibers-fiber.webp'
import ghostFibersViolet from '../assets/backgrounds/live-thumbs/live-ghost-fibers-violet.webp'
import lineWavesAurora from '../assets/backgrounds/live-thumbs/live-line-waves-aurora.webp'
import lineWavesGold from '../assets/backgrounds/live-thumbs/live-line-waves-gold.webp'
import lineWavesSilk from '../assets/backgrounds/live-thumbs/live-line-waves-silk.webp'
import liquidChromeGold from '../assets/backgrounds/live-thumbs/live-liquid-chrome-gold.webp'
import liquidChromeMercury from '../assets/backgrounds/live-thumbs/live-liquid-chrome-mercury.webp'
import liquidChromePolished from '../assets/backgrounds/live-thumbs/live-liquid-chrome-polished.webp'
import pixelValleyDusk from '../assets/backgrounds/live-thumbs/live-pixel-valley-dusk.webp'
import plasmaWaveEmber from '../assets/backgrounds/live-thumbs/live-plasma-wave-ember.webp'
import plasmaWaveGlacier from '../assets/backgrounds/live-thumbs/live-plasma-wave-glacier.webp'
import plasmaWavePlasma from '../assets/backgrounds/live-thumbs/live-plasma-wave-plasma.webp'
import rainyWindowEvening from '../assets/backgrounds/live-thumbs/live-rainy-window-evening.webp'
import robotRoomNeon from '../assets/backgrounds/live-thumbs/live-robot-room-neon.webp'
import seaVillaDaylight from '../assets/backgrounds/live-thumbs/live-sea-villa-daylight.webp'
import sideRaysMoonlight from '../assets/backgrounds/live-thumbs/live-side-rays-moonlight.webp'
import sideRaysSpotlight from '../assets/backgrounds/live-thumbs/live-side-rays-spotlight.webp'
import sideRaysSunbeam from '../assets/backgrounds/live-thumbs/live-side-rays-sunbeam.webp'
import silkChampagne from '../assets/backgrounds/live-thumbs/live-silk-champagne.webp'
import silkMidnight from '../assets/backgrounds/live-thumbs/live-silk-midnight.webp'
import silkSatin from '../assets/backgrounds/live-thumbs/live-silk-satin.webp'
import smokeIncense from '../assets/backgrounds/live-thumbs/live-smoke-incense.webp'
import smokeLowFog from '../assets/backgrounds/live-thumbs/live-smoke-low-fog.webp'
import smokeWisps from '../assets/backgrounds/live-thumbs/live-smoke-wisps.webp'
import topographyGraphite from '../assets/backgrounds/live-thumbs/live-topography-graphite.webp'
import topographyGuideGlow from '../assets/backgrounds/live-thumbs/live-topography-guide-glow.webp'
import topographyNightLines from '../assets/backgrounds/live-thumbs/live-topography-night-lines.webp'
import veilsColdVeil from '../assets/backgrounds/live-thumbs/live-veils-cold-veil.webp'
import veilsEmber from '../assets/backgrounds/live-thumbs/live-veils-ember.webp'
import veilsPaper from '../assets/backgrounds/live-thumbs/live-veils-paper.webp'

import type { LiveBackgroundStillReason } from '@/lib/backend'
import {
  LIVE_BACKGROUND_CATALOG,
  liveBackgroundEntry,
  type LiveBackgroundEntry,
  type LiveBackgroundLook
} from '../../../shared/live-background-catalog'
import {
  LIVE_BACKGROUND_ROOMS,
  livePosterAssetId,
  type LiveBackgroundId,
  type LiveBackgroundMotion
} from '../../../shared/live-background-ids'

export { LIVE_BACKGROUND_CATALOG, liveBackgroundEntry }
export type { LiveBackgroundEntry, LiveBackgroundLook }

/**
 * Each look's 384 × 216 thumbnail, by its poster's asset id. A thumbnail is
 * its poster scaled down, so a tile shows exactly what a click applies.
 */
export const LIVE_BACKGROUND_THUMBNAILS: Readonly<Record<string, string>> = {
  'live-silk-satin': silkSatin,
  'live-silk-champagne': silkChampagne,
  'live-silk-midnight': silkMidnight,
  'live-side-rays-sunbeam': sideRaysSunbeam,
  'live-side-rays-moonlight': sideRaysMoonlight,
  'live-side-rays-spotlight': sideRaysSpotlight,
  'live-plasma-wave-plasma': plasmaWavePlasma,
  'live-plasma-wave-ember': plasmaWaveEmber,
  'live-plasma-wave-glacier': plasmaWaveGlacier,
  'live-liquid-chrome-polished': liquidChromePolished,
  'live-liquid-chrome-gold': liquidChromeGold,
  'live-liquid-chrome-mercury': liquidChromeMercury,
  'live-line-waves-silk': lineWavesSilk,
  'live-line-waves-gold': lineWavesGold,
  'live-line-waves-aurora': lineWavesAurora,
  'live-beams-studio': beamsStudio,
  'live-beams-chrome': beamsChrome,
  'live-beams-ember': beamsEmber,
  'live-color-bends-default': colorBendsDefault,
  'live-color-bends-ember': colorBendsEmber,
  'live-color-bends-ocean': colorBendsOcean,
  'live-dither-classic': ditherClassic,
  'live-dither-amber': ditherAmber,
  'live-dither-blueprint': ditherBlueprint,
  'live-ferrofluid-studio': ferrofluidStudio,
  'live-ferrofluid-ember': ferrofluidEmber,
  'live-ferrofluid-frost': ferrofluidFrost,
  'live-ghost-fibers-violet': ghostFibersViolet,
  'live-ghost-fibers-fiber': ghostFibersFiber,
  'live-ghost-fibers-ember': ghostFibersEmber,
  'live-veils-cold-veil': veilsColdVeil,
  'live-veils-ember': veilsEmber,
  'live-veils-paper': veilsPaper,
  'live-smoke-wisps': smokeWisps,
  'live-smoke-low-fog': smokeLowFog,
  'live-smoke-incense': smokeIncense,
  'live-topography-night-lines': topographyNightLines,
  'live-topography-guide-glow': topographyGuideGlow,
  'live-topography-graphite': topographyGraphite,
  'live-dot-field-night-relief': dotFieldNightRelief,
  'live-dot-field-reeds': dotFieldReeds,
  'live-dot-field-drum-skin': dotFieldDrumSkin,
  'live-pixel-valley-dusk': pixelValleyDusk,
  'live-rainy-window-evening': rainyWindowEvening,
  'live-canyon-sandstone': canyonSandstone,
  'live-cloudbank-storm-light': cloudbankStormLight,
  'live-frost-blue-ice': frostBlueIce,
  'live-sea-villa-daylight': seaVillaDaylight,
  'live-robot-room-neon': robotRoomNeon
}

/**
 * The live backgrounds Assets offers: those with a bundled thumbnail for
 * every look, in catalogue order. All have them; a background added to the
 * catalogue without its pictures stays out of the Live group, so a tile
 * without a picture is never shown.
 */
export const LIVE_BACKGROUND_OFFERED: readonly LiveBackgroundEntry[] =
  LIVE_BACKGROUND_CATALOG.filter((entry) =>
    entry.looks.every((look) => livePosterAssetId(entry.id, look.id) in LIVE_BACKGROUND_THUMBNAILS)
  )

/** What first-run setup offers: the first ten, so its picker keeps three rows. */
export const LIVE_BACKGROUND_SETUP = LIVE_BACKGROUND_OFFERED.slice(0, 10)

/**
 * The look this build shows for a stored look id: the look itself, or the
 * background's first look when a stored id names one this build doesn't have
 * (the backend renders the first look then too).
 */
export function liveBackgroundLook(id: LiveBackgroundId, look: string): LiveBackgroundLook {
  const looks = liveBackgroundEntry(id).looks
  return looks.find((entry) => entry.id === look) ?? looks[0]
}

/** The thumbnail of a background's look. */
export function liveBackgroundThumbnail(id: LiveBackgroundId, look: string): string {
  return LIVE_BACKGROUND_THUMBNAILS[livePosterAssetId(id, liveBackgroundLook(id, look).id)]
}

/**
 * "Silk · Satin": a live background with its look, as the scene row names it,
 * or only the name of a background with a single look.
 */
export function liveBackgroundLabel(id: LiveBackgroundId, look: string): string {
  const { name, looks } = liveBackgroundEntry(id)
  return looks.length === 1 ? name : `${name} · ${liveBackgroundLook(id, look).name}`
}

/** Whether Motion is a choice: a room plays films, which have one speed. */
export function liveBackgroundHasMotion(id: LiveBackgroundId): boolean {
  return !LIVE_BACKGROUND_ROOMS.includes(id)
}

/** Motion (plan 190 D5): Calm, the default, is half the React Bits speed. */
export const LIVE_BACKGROUND_MOTION_OPTIONS: readonly {
  value: LiveBackgroundMotion
  label: string
}[] = [
  { value: 'calm', label: 'Calm' },
  { value: 'normal', label: 'Normal' }
]

const STILL_FRAME_REASONS: Readonly<Record<LiveBackgroundStillReason, string>> = {
  forced: 'Showing a still frame: animation is turned off for testing.',
  'legacy-graph': "Showing a still frame: it can't move at this resolution and frame rate.",
  'cpu-fallback': 'Showing a still frame: Videorc is drawing this scene without the graphics card.',
  'no-gpu': "Showing a still frame: Videorc couldn't find a graphics card it can use.",
  'software-gpu':
    'Showing a still frame: the graphics driver runs in software, and animating would slow everything down.',
  'quarantined-node':
    'Showing a still frame: this graphics card stopped responding once, so Videorc leaves it alone.',
  'shader-compile-failed':
    "Showing a still frame: the graphics card couldn't prepare the animation.",
  'gpu-budget': 'Showing a still frame: your graphics card is too busy to animate it.'
}

/**
 * Why a live background shows a still frame, as one line for its Adjust
 * style (plan 190 S8). A reason this build doesn't know still says what
 * shows.
 */
export function liveBackgroundStillLine(reason: LiveBackgroundStillReason | undefined): string {
  return (reason && STILL_FRAME_REASONS[reason]) || 'Showing a still frame.'
}
