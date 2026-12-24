import { windowsBridgeEnvelopeRefusal } from './bridge-envelope'
import {
  cameraAlternateIdMatches,
  cameraBaseName,
  isLinuxByPathCameraId,
  normalizeCameraBackground,
  type StoredCameraBackground
} from './camera-background'

export { cameraAlternateIdMatches, cameraBaseName, isLinuxByPathCameraId }
import { normalizeCameraLook } from './camera-look'
import type { GlobalShortcutsConfig } from '../../../shared/backend'
import { formatBitrate, formatResolution, formatVideoQuality, resolutionName } from './format-video'
import { normalizeLayoutFramingMemory, type LayoutFramingMemory } from './layout-framing-memory'
import { destinationLabel, platformLabel } from './platform-copy'
import type {
  AudioSettings,
  CaptionStyleId,
  AutomaticSourceFallbackEvent,
  AutomaticSourceFallbackSourceKind,
  CameraKeyEdges,
  CameraLook,
  CameraTransform,
  CameraTransformMode,
  Device,
  LayoutPreset,
  LayoutSettings,
  RtmpPreset,
  SceneConfigParams,
  SeparateSourceRecordingsSettings,
  SideBySideSplit,
  SimulcastParams,
  StreamOutputOrientation,
  SourceCrop,
  SourceSelection,
  SourceTransformOverride,
  StreamingSettings,
  StreamPlatform,
  StoreManualStreamKeyResult,
  StreamTargetSettings,
  VerticalScreenFraming,
  VideoPreset,
  VideoSettings
} from '../../../shared/backend'
import {
  CAMERA_KEY_EDGE_MAX_PCT,
  HORIZONTAL_LAYOUT_PRESETS,
  LAYOUT_PRESET_VALUES,
  SYSTEM_AUDIO_GAIN_DB_DEFAULT,
  SYSTEM_AUDIO_GAIN_DB_MAX,
  SYSTEM_AUDIO_GAIN_DB_MIN,
  VERTICAL_LAYOUT_PRESETS
} from '../../../shared/backend'
import { STREAM_PLATFORMS } from '../../../shared/stream-platforms'
import { uiSettingsStorage } from './ui-settings-storage'

export type SettingsState = {
  cameraLooks?: Record<string, CameraLook>
  /**
   * Plan 258 D3: each camera's background (blur, a picture, Cut out, or a
   * green or blue screen), kept in every scene. Absent for a camera that
   * never had one: Off.
   */
  cameraBackgrounds?: Record<string, StoredCameraBackground>
  /** The D4 migration (scenes' keys to the camera) this profile has run. */
  cameraBackgroundMigration?: number
  /** Human-readable picker label only; never a filesystem path. */
  outputDirectory: string
  outputDirectoryHandle?: string
  /**
   * Keep the capture MKV (lossless PCM audio) next to the exported MP4
   * instead of removing it after finalization.
   */
  keepOriginalRecording: boolean
  /**
   * Keep the selected CoreAudio microphone open while Studio is visible so
   * Record starts instantly (instant-record P5). macOS shows its microphone
   * indicator while Studio is on screen; hiding the window releases it.
   */
  keepMicrophoneWarm?: boolean
  /**
   * Open the Stream Manager when a livestream goes live (plan 055, decision 6).
   * Default off: the window otherwise remembers whether it was open.
   */
  openStreamManagerOnLive?: boolean
  /**
   * Chat in Studio (plan 204, owner 2026-10-27): while on air, the Studio
   * inspector shows the livestream's chat under Session, and a click puts a
   * message on stream. Default off (owner answer): an absent key is off.
   */
  studioChat?: boolean
  /**
   * OS-global shortcuts (work with the app unfocused — a Stream Deck's
   * native Hotkey action drives these). Electron accelerator syntax.
   */
  globalShortcuts?: GlobalShortcutsConfig
  /**
   * Scene motion: layout changes glide (320ms ease) in the live output —
   * preview, stream, AND recording — instead of cutting. Default OFF while
   * the glide's interplay with idle camera restarts settles in the field.
   */
  animateSceneChanges?: boolean
  /**
   * Audio mixer (live feedback batch 3, B2). `monitorWhenIdle` keeps the
   * visual-only analyser open while NO session runs; default OFF so an idle
   * Studio never holds the microphone (no OS mic indicator) and the bars sit
   * at floor. A running session always arms the meter regardless.
   */
  audioMixer?: {
    monitorWhenIdle?: boolean
  }
}

export type CaptionBurnTarget = 'off' | 'stream' | 'recording' | 'both'

/**
 * Where Live captions go while they are on (owner, 2026-11-20): the live
 * stream always, and the recording too when the streamer picks it. The
 * Captions tab is the one home of both the switch and this choice; a scene
 * only places the bar. It rides the wire as `burnTarget`, so the backend's
 * caption legs keep their shape, but `off` and `recording` are never saved.
 */
export type CaptionsOutputs = Extract<CaptionBurnTarget, 'stream' | 'both'>

export type CaptionsCaptureSettings = {
  /**
   * Explicit, persisted consent, and the one switch that puts captions on the
   * stream. Audio is uploaded only during capture sessions.
   */
  enabled: boolean
  /** The live stream only, or the live stream and the recording. */
  burnTarget: CaptionsOutputs
  styleId: CaptionStyleId
  language: string
  styleRevision: number
  position: 'top' | 'bottom'
  textSize: 's' | 'm' | 'l'
}

export type CaptureConfig = {
  sources: SourceSelection
  layout: LayoutSettings
  audio: AudioSettings
  video: VideoSettings
  /**
   * Landscape canvas remembered while a vertical scene holds the output in
   * portrait — restored when the user switches back to a landscape scene
   * (verticalOrientationVideoPatch). Null outside vertical mode.
   */
  verticalRestoreVideo: VideoSettings | null
  layoutFramingMemory: LayoutFramingMemory
  /**
   * The layout last used in each orientation. Plan 231: these two and the two
   * vertical stream settings below steer nothing now. Every scene has its own
   * 16:9 and 9:16 layout, and the vertical stream shows the scene on stream's
   * 9:16 layout with its own Fill or Fit. They stay stored (the two layouts
   * kept fresh at the commit point via layoutPresetMemoryPatch) because the
   * scene migration reads them and an older build still steers by them.
   */
  lastHorizontalPreset: LayoutPreset
  lastVerticalPreset: LayoutPreset
  /**
   * Before plan 231, the vertical stream's own Fill or Fit: 'fit' by default
   * (the shared screen is the content of a live program), while a 9:16 studio
   * kept the 'fill' law (owner decision O1, 2026-09-21). Migration input only.
   */
  simulcastScreenFraming: VerticalScreenFraming
  /**
   * Before plan 231, whether the vertical stream took Camera only and Screen
   * only from the horizontal program. Migration input only.
   */
  simulcastFollowsProgram: boolean
  recordEnabled: boolean
  /**
   * Separate source recordings (Plan 157): also save a clean Screen (+ system
   * audio) take and a Camera (+ microphone) take. Needs recordEnabled plus a
   * camera and a screen/window; the backend refuses otherwise.
   */
  separateSourceRecordings: SeparateSourceRecordingsSettings
  streamEnabled: boolean
  rtmpPreset: RtmpPreset
  rtmpServerUrl: string
  streamKey: string
  streaming: StreamingSettings
  captions: CaptionsCaptureSettings
  /** The replay buffer's settings (plan 181 S5.6). Arming is runtime state. */
  replayBuffer: ReplayBufferSettings
}

/**
 * Clips (plan 181, the owner's redesign R2): the ring keeps the last minute
 * whenever Videorc is open (plan 199: [`REPLAY_RING_SECONDS`], no setting).
 * `enabled` is the one switch on the Output page, on by default; `explicit`
 * says the user set it, so a default that the backend refuses (a software
 * encoder path) stays off and says why, while a choice runs anywhere.
 */
export type ReplayBufferSettings = {
  enabled: boolean
  explicit: boolean
  /** Smokes only (`__videorcSmokeSetReplayBuffer`): a shorter ring for an
   * investigative run. Nothing in the UI sets it, and the normalizer drops
   * it, so it never survives a reload. */
  smokeRingSeconds?: number
}

/** Plan 199 D2: the ring always keeps the 1-minute clip
 * (`LONG_CLIP_SECONDS`), so both clip lengths work at any moment. */
export const REPLAY_RING_SECONDS = 60

/** Plan 199: a stored `seconds` (the removed Length setting) is dropped. */
export function normalizeReplayBufferSettings(value: unknown): ReplayBufferSettings {
  const loaded = (value ?? {}) as Partial<ReplayBufferSettings>
  return {
    enabled: typeof loaded.enabled === 'boolean' ? loaded.enabled : true,
    explicit: typeof loaded.explicit === 'boolean' ? loaded.explicit : false
  }
}

export function defaultSeparateSourceRecordings(): SeparateSourceRecordingsSettings {
  return { enabled: false, keepCombined: true }
}

/**
 * `keepCombined` is a reserved setting: this release has no control for it and
 * the backend refuses `false`, so a stored `false` (a future build, a hand
 * edit) is normalized back to `true` instead of turning Record into a refusal
 * the Recording tab cannot explain.
 */
export function normalizeSeparateSourceRecordings(
  loaded: Partial<SeparateSourceRecordingsSettings> | undefined
): SeparateSourceRecordingsSettings {
  const defaults = defaultSeparateSourceRecordings()
  return {
    enabled: loaded?.enabled === true,
    keepCombined: defaults.keepCombined
  }
}

/** Stable reasons mirrored from `crates/videorc-backend/src/source_iso.rs`. */
export type SeparateSourceRecordingsIneligibility =
  | 'unsupported-platform'
  | 'record-disabled'
  | 'missing-camera'
  | 'missing-screen'

/**
 * Release test 146, plan 0001: the ISO writers need an encoded, timestamped
 * bridge (VideoToolbox on macOS, Media Foundation on Windows, #1631), so Linux
 * cannot save the Screen and Camera files. An unknown platform (runtime info
 * not loaded yet) is not refused here; the backend refuses an unsupported
 * start before any Library row exists.
 */
export function separateSourceRecordingsSupported(platform: string | undefined): boolean {
  return (
    platform === undefined || platform === 'darwin' || platform === 'win32' || platform === 'linux'
  )
}

/**
 * Why Separate source recordings cannot arm for this config, or null when it
 * can. Pure mirror of the backend start-session validation so the Recording
 * tab can explain the refusal before Record is pressed.
 */
export function separateSourceRecordingsIneligibility(
  config: Pick<CaptureConfig, 'recordEnabled' | 'sources'>,
  platform?: string
): SeparateSourceRecordingsIneligibility | null {
  if (!separateSourceRecordingsSupported(platform)) return 'unsupported-platform'
  if (!config.recordEnabled) return 'record-disabled'
  if (!config.sources.cameraId?.trim()) return 'missing-camera'
  if (!config.sources.screenId?.trim() && !config.sources.windowId?.trim()) {
    return 'missing-screen'
  }
  return null
}

/** Recording-tab copy for an ineligible selection; the next session records Combined only. */
export function separateSourceRecordingsIneligibilityCopy(
  reason: SeparateSourceRecordingsIneligibility
): string {
  switch (reason) {
    case 'unsupported-platform':
      return 'Works on Mac and Windows only for now. On this computer every recording is the Combined file.'
    case 'record-disabled':
      return 'Turn on local recording to save separate source files.'
    case 'missing-camera':
      return 'Needs a camera source. Without one the next session records the Combined file only.'
    case 'missing-screen':
      return 'Needs a screen or window source. Without one the next session records the Combined file only.'
  }
}

/**
 * The settings the start request carries: present only when the switch is on
 * AND the selection can produce both files, so a stale switch never blocks
 * Record (the Recording tab shows the exact reason instead).
 */
export function separateSourceRecordingsForSession(
  config: Pick<CaptureConfig, 'recordEnabled' | 'sources' | 'separateSourceRecordings'>,
  platform?: string
): SeparateSourceRecordingsSettings | undefined {
  if (!config.separateSourceRecordings.enabled) return undefined
  if (separateSourceRecordingsIneligibility(config, platform)) return undefined
  return config.separateSourceRecordings
}

/**
 * Plan 200 D4: the Output row's notice before Record. At 4K or 60 fps the
 * Screen and Camera files triple the encoder work, and a Mac that falls
 * behind stops them to keep the Combined recording smooth (plan 200 D1).
 * Null unless the next take would really write the separate files.
 */
export function separateSourceRecordingsEncoderNotice(
  config: Pick<CaptureConfig, 'recordEnabled' | 'sources' | 'separateSourceRecordings' | 'video'>,
  platform?: string
): string | null {
  if (!separateSourceRecordingsForSession(config, platform)) return null
  const { video } = config
  if (Math.min(video.width, video.height) < 2160 && video.fps < 60) return null
  return `Separate files at ${formatVideoQuality(video)} use about 3× the encoder. If your computer falls behind, Videorc stops the separate files and keeps the main recording.`
}

/** The part of a scene the vertical stream needs: its 9:16 layout. */
export type SimulcastScene = { layouts: { vertical: LayoutSettings } }

export type LegacyStreamKeyMigrationCandidate = {
  targetId: string
  streamKey: string
}

// The canonical per-mode scene lists live in shared/backend.ts next to the
// LayoutPreset type — the wire contracts validate against the same values, so
// renderer galleries and main-process event validation cannot drift apart.
export { HORIZONTAL_LAYOUT_PRESETS, VERTICAL_LAYOUT_PRESETS }

export type LayoutOrientation = 'horizontal' | 'vertical'

/**
 * Orientation class of a scene preset. Every preset belongs to exactly one
 * Studio mode — the mode is DERIVED from the active preset, never stored, so
 * mode and scene cannot drift apart. Mirrors the backend
 * `LayoutPreset::is_vertical`.
 */
export function layoutPresetOrientation(preset: LayoutPreset): LayoutOrientation {
  return (VERTICAL_LAYOUT_PRESETS as readonly string[]).includes(preset) ? 'vertical' : 'horizontal'
}

export function layoutPresetNeedsCamera(preset: LayoutPreset): boolean {
  return (
    preset === 'screen-camera' ||
    preset === 'camera-only' ||
    preset === 'side-by-side' ||
    preset === 'vertical-camera-top' ||
    preset === 'vertical-camera-bottom' ||
    preset === 'vertical-split' ||
    preset === 'vertical-screen-camera' ||
    preset === 'vertical-camera-only'
  )
}

export function layoutPresetNeedsScreen(preset: LayoutPreset): boolean {
  return (
    preset === 'screen-camera' ||
    preset === 'screen-only' ||
    preset === 'side-by-side' ||
    preset === 'vertical-camera-top' ||
    preset === 'vertical-camera-bottom' ||
    preset === 'vertical-split' ||
    preset === 'vertical-screen-camera' ||
    preset === 'vertical-screen-only'
  )
}

export function hasSelectedCameraSource(sources: SourceSelection): boolean {
  return Boolean(sources.cameraId)
}

export type VerticalOrientationVideoPatch = {
  video: VideoSettings
  verticalRestoreVideo: VideoSettings | null
}

/**
 * The Studio mode owns the canvas orientation: vertical mode records a
 * portrait canvas, horizontal a landscape one. Any video change that would
 * contradict the active scene's orientation transposes width/height — the
 * quality choice survives, the preset honestly becomes Custom. Every canvas
 * write flows through this (patchVideo, applyVideoPreset, config load), and
 * the backend refuses a mismatched session start as defense in depth.
 */
export function coerceVideoToOrientation(
  video: VideoSettings,
  orientation: LayoutOrientation
): VideoSettings {
  const transpose =
    orientation === 'vertical' ? video.width > video.height : video.height > video.width
  if (!transpose) {
    return video
  }
  return { ...video, preset: 'custom', width: video.height, height: video.width }
}

/**
 * Whether this config arms the dual-orientation simulcast leg: streaming is
 * on, at least one enabled destination is vertical-bound, and the Studio is
 * in 16:9 (the vertical leg shows the scene on stream's 9:16 layout). In a
 * 9:16 studio the single canvas IS portrait — no second leg exists to arm.
 */
export function simulcastArmed(
  config: Pick<CaptureConfig, 'streamEnabled' | 'streaming' | 'layout'>
): boolean {
  return (
    config.streamEnabled &&
    config.streaming.enabled &&
    layoutPresetOrientation(config.layout.layoutPreset) === 'horizontal' &&
    config.streaming.targets.some(
      (target) =>
        target.enabled &&
        target.outputOrientation === 'vertical' &&
        config.streaming.enabledTargetIds.includes(target.id)
    )
  )
}

/**
 * The vertical stream's canvas, or undefined when no vertical stream is
 * armed: the common vertical target profile, in portrait.
 */
export function simulcastLegVideo(config: CaptureConfig): VideoSettings | undefined {
  return simulcastArmed(config)
    ? coerceVideoToOrientation(simulcastStreamVideo(config.video, config.streaming), 'vertical')
    : undefined
}

/**
 * The vertical leg's session params: the 9:16 layout of the scene on stream
 * (plan 231 D4) on the transposed (portrait) canvas. None without a scene.
 */
export function buildSimulcastParams(
  config: CaptureConfig,
  scene: SimulcastScene | undefined
): SimulcastParams | undefined {
  const video = scene && simulcastLegVideo(config)
  return video ? { layout: simulcastLegLayout(scene, config.layout), video } : undefined
}

/** The single portrait encoder uses the common supported vertical target profile. */
export function simulcastStreamVideo(
  recording: VideoSettings,
  streaming: StreamingSettings
): VideoSettings {
  const targets = streaming.targets.filter(
    (target) => target.enabled && target.outputOrientation === 'vertical'
  )
  const youtubeOnly = targets.every((target) => target.platform === 'youtube')
  const profiles = targets.map((target) => {
    const video = streamOutputVideoForTarget(recording, streaming, target)
    return youtubeOnly ? video : providerSafeSharedProfile(video)
  })
  return profiles.length
    ? strictestSharedStreamProfile(profiles)
    : streamOutputVideoSettings(recording, streaming)
}

/**
 * The live twin of buildSimulcastParams: the scene transaction that moves the
 * vertical leg of a RUNNING dual-orientation session, or null when no leg is
 * armed. Built exactly like the session-start leg (same sources, derived
 * layout, portrait canvas, no background) so a live edit can never make the
 * leg look different from how it went live. `simulcastLeg` makes the backend
 * commit it to the leg only, and refuse it when no leg is running.
 */
export function simulcastLegLiveRequest(
  config: CaptureConfig,
  scene: SimulcastScene | undefined
): (SceneConfigParams & { simulcastLeg: true }) | null {
  const leg = buildSimulcastParams(config, scene)
  if (!leg) {
    return null
  }
  return { simulcastLeg: true, sources: config.sources, layout: leg.layout, video: leg.video }
}

/** What the vertical stream takes from the program, not from its scene. */
const PROGRAM_SOURCE_KEYS = [
  'cameraLook',
  'cameraBackground',
  'cameraMirror',
  'cameraChromaKeyEnabled',
  'cameraChromaKeyColor',
  'cameraChromaKeySimilarityPct',
  'cameraChromaKeySmoothnessPct',
  'cameraChromaKeySpillPct',
  'cameraChromaKeyEdges',
  'sourceVisibility'
] as const satisfies readonly (keyof LayoutSettings)[]

/**
 * The simulcast leg's layout: ONE builder for session start and for live
 * edits of the leg, so what goes live and what a mid-stream change commits
 * can never disagree.
 *
 * It is the 9:16 layout of the scene on stream (plan 231 D4): its layout,
 * its Fill or Fit, and where and in what shape the camera and the screen
 * sit, as a 9:16 studio shows that scene. What the sources themselves look
 * like is the program's, as before plan 231: the camera's mirror, its
 * green-screen key and its look, and which sources are shown, so one camera
 * reads the same on both streams and a source hidden on stream is hidden on
 * both.
 */
export function simulcastLegLayout(scene: SimulcastScene, program: LayoutSettings): LayoutSettings {
  const leg: Partial<Record<keyof LayoutSettings, unknown>> = { ...scene.layouts.vertical }
  for (const key of PROGRAM_SOURCE_KEYS) {
    leg[key] = program[key]
    if (leg[key] === undefined) delete leg[key]
  }
  return leg as LayoutSettings
}

export type ResolutionOption = {
  label: string
  detail: string
  width: number
  height: number
}

// One-click canvas sizes offered by Quick Settings and the Output tab. Each
// Studio mode gets its own list — the vertical options are the transposed
// twins of the landscape ones, so orientation can never contradict the mode
// (the mode toggle is the one home for orientation).
// Named and spelled by the one video formatter (plan 174 S1.4): "1440p",
// never "2K"; "2560 × 1440".
function resolutionOption(width: number, height: number): ResolutionOption {
  return {
    label: resolutionName({ width, height }),
    detail: formatResolution({ width, height }),
    width,
    height
  }
}

const HORIZONTAL_RESOLUTION_OPTIONS: ResolutionOption[] = [
  resolutionOption(3840, 2160),
  resolutionOption(2560, 1440),
  resolutionOption(1920, 1080),
  resolutionOption(1280, 720)
]

const VERTICAL_RESOLUTION_OPTIONS: ResolutionOption[] = [
  resolutionOption(2160, 3840),
  resolutionOption(1440, 2560),
  resolutionOption(1080, 1920),
  resolutionOption(720, 1280)
]

export function resolutionOptionsForOrientation(
  orientation: LayoutOrientation
): ResolutionOption[] {
  return orientation === 'vertical' ? VERTICAL_RESOLUTION_OPTIONS : HORIZONTAL_RESOLUTION_OPTIONS
}

/**
 * The portrait twin of a landscape canvas: the size and frame rate the user
 * (or the performance check) chose, turned on its side. 1080p30 maps to the
 * named vertical profile; every other size keeps its own pixels and fps
 * (720p → 720×1280, 1440p → 1440×2560, 4K → 2160×3840, the 360p floor →
 * 360×640) as Custom, never silently upscaled to 1080×1920.
 */
export function verticalTwinVideo(video: VideoSettings): VideoSettings {
  const named = videoPresets['vertical-1080x1920']
  if (video.width === named.height && video.height === named.width && video.fps === named.fps) {
    return named
  }
  return coerceVideoToOrientation(video, 'vertical')
}

/**
 * Off-air orientation coupling for the Studio modes: entering a vertical
 * scene flips the canvas to its portrait twin (verticalTwinVideo) and
 * remembers the landscape settings; leaving restores exactly what was there.
 * Returns null when no video change is needed — same orientation class (scene switches WITHIN a
 * mode never touch the canvas), a canvas the user already made portrait
 * (entering), or a canvas the user already made landscape while in vertical
 * mode (leaving — their explicit choice wins). Callers MUST NOT apply this
 * mid-session: the encoder canvas is fixed at session start (the backend
 * refuses cross-orientation switches as defense in depth).
 */
export function verticalOrientationVideoPatch(
  fromPreset: LayoutPreset,
  toPreset: LayoutPreset,
  video: VideoSettings,
  verticalRestoreVideo: VideoSettings | null
): VerticalOrientationVideoPatch | null {
  const fromVertical = layoutPresetOrientation(fromPreset) === 'vertical'
  const toVertical = layoutPresetOrientation(toPreset) === 'vertical'
  if (fromVertical === toVertical) {
    return null
  }
  if (toVertical) {
    if (video.height > video.width) {
      return null
    }
    return { video: verticalTwinVideo(video), verticalRestoreVideo: video }
  }
  if (video.height <= video.width) {
    return { video, verticalRestoreVideo: null }
  }
  return {
    video: verticalRestoreVideo ?? defaultCaptureConfig.video,
    verticalRestoreVideo: null
  }
}

/**
 * Config patch remembering `preset` as its mode's last-used layout. Plan 231:
 * kept written for an older build and the scene migration; it steers nothing.
 */
export function layoutPresetMemoryPatch(
  preset: LayoutPreset
): Partial<Pick<CaptureConfig, 'lastHorizontalPreset' | 'lastVerticalPreset'>> {
  return layoutPresetOrientation(preset) === 'vertical'
    ? { lastVerticalPreset: preset }
    : { lastHorizontalPreset: preset }
}

/**
 * The layout an orientation starts on when nothing else names one. The
 * 16:9 / 9:16 toggle names the orientation with it, and the scene on stream
 * goes on in its own layout for that orientation (plan 231 D4).
 */
export const ORIENTATION_DEFAULT_PRESET: Readonly<Record<LayoutOrientation, LayoutPreset>> = {
  horizontal: 'screen-camera',
  vertical: 'vertical-camera-top'
}

export function hasSelectedScreenSource(sources: SourceSelection): boolean {
  return Boolean(
    isCompositorFeedableScreenSourceId(sources.screenId) ||
    isCompositorFeedableWindowSourceId(sources.windowId) ||
    sources.testPattern
  )
}

export type AudioSyncRecommendationReport = {
  pass?: boolean
  medianOffsetMs?: number | null
  currentMicrophoneSyncOffsetMs?: number | null
  recommendedMicrophoneSyncOffsetMs?: number | null
  targetMs?: number | null
  pairCount?: number | null
  failures?: string[]
  warnings?: string[]
}

export type AudioSyncCalibrationStatus = 'unavailable' | 'current' | 'optional' | 'recommended'

export type AudioSyncCalibrationState = {
  status: AudioSyncCalibrationStatus
  canApply: boolean
  measuredLagLabel: string
  detail: string
  recommendedOffsetMs: number | null
}

export type AudioSyncRecommendationParseResult =
  | { ok: true; recommendation: AudioSyncRecommendationReport }
  | { ok: false; error: string }

export type WsStatus = 'waiting' | 'connecting' | 'connected' | 'failed' | 'closed'
export const STORAGE_KEYS = {
  settings: 'videorc.settings',
  captureConfig: 'videorc.captureConfig',
  onboarding: 'videorc.onboardingComplete',
  firstRun: 'videorc.firstRun',
  theme: 'videorc.theme',
  backgroundAssets: 'videorc.backgroundAssets',
  // Set once the user picks an output themselves; from then on a performance
  // check only suggests, never applies.
  outputChosenByUser: 'videorc.outputChosenByUser',
  // The Settings tab used last (plan 064), so Settings reopens where it was left.
  settingsTab: 'videorc.settingsTab',
  // The Buddy tab's own tab used last (plan 150), so Buddy reopens where it was left.
  // The stored key keeps its old name (plan 170 D22): renaming it would
  // forget every saved Buddy sub-tab.
  buddyTab: 'videorc.orcleTab',
  // The Avatar page's tab used last (plan 239), so Avatar reopens where it was left.
  avatarTab: 'videorc.avatarTab',
  // The Destinations page's view used last (plan 174 S1.6b, A-14): Setup or Upcoming.
  livestreamView: 'videorc.livestreamView'
} as const

// Legacy onboarding: ANY stored value marks an existing install. Older apps
// and seeded smoke profiles keep working; first-run setup also writes this
// flag when completed or skipped so a downgrade stays dismissed.
export const ONBOARDING_DISMISSED_VALUE = 'permissions-v1'
export const MICROPHONE_SYNC_OFFSET_MIN_MS = -1000
export const MICROPHONE_SYNC_OFFSET_MAX_MS = 1000

export const defaultSettings: SettingsState = {
  outputDirectory: '',
  outputDirectoryHandle: undefined,
  keepOriginalRecording: false,
  keepMicrophoneWarm: true,
  animateSceneChanges: false,
  audioMixer: { monitorWhenIdle: false }
}

export const rtmpDefaults: Record<RtmpPreset, string> = {
  youtube: 'rtmp://a.rtmp.youtube.com/live2',
  twitch: 'rtmp://live.twitch.tv/app',
  kick: 'rtmps://fa723fc1b171.global-contribute.live-video.net:443/app',
  x: '',
  custom: ''
}

// Fixed platform order for the Streaming tab: YouTube, Twitch, Kick, X,
// Facebook, TikTok, Instagram, Custom RTMP.
export const STREAM_PLATFORM_ORDER: readonly StreamPlatform[] = STREAM_PLATFORMS

/**
 * The RTMPS server Facebook Live Producer shows for "Streaming software"
 * (plan 206). The card is stream-key only until Meta approves Page sign-in.
 */
export const FACEBOOK_STREAM_SERVER_URL = 'rtmps://live-api-s.facebook.com:443/rtmp/'
/** Where the key comes from, and where the streamer presses Go live. */
export const FACEBOOK_LIVE_PRODUCER_URL = 'https://www.facebook.com/live/producer'

/**
 * The built-in destination cards, ID-keyed (two YouTube cards share one
 * platform): the horizontal group (YouTube, Twitch, Kick, X, Facebook), the
 * vertical trio (YouTube Vertical is a SECOND broadcast on the same channel;
 * TikTok and Instagram are manual-key only), then Custom RTMP.
 */
export const STREAM_TARGET_DEFS: ReadonlyArray<{
  id: string
  platform: StreamPlatform
  label: string
  serverUrl: string
  outputOrientation?: StreamOutputOrientation
}> = [
  { id: 'youtube', platform: 'youtube', label: 'YouTube', serverUrl: rtmpDefaults.youtube },
  { id: 'twitch', platform: 'twitch', label: 'Twitch', serverUrl: rtmpDefaults.twitch },
  { id: 'kick', platform: 'kick', label: 'Kick', serverUrl: rtmpDefaults.kick },
  { id: 'x', platform: 'x', label: 'X', serverUrl: '' },
  {
    id: 'facebook',
    platform: 'facebook',
    label: 'Facebook',
    serverUrl: FACEBOOK_STREAM_SERVER_URL
  },
  {
    id: 'youtube-vertical',
    platform: 'youtube',
    label: 'YouTube Vertical',
    serverUrl: rtmpDefaults.youtube,
    outputOrientation: 'vertical'
  },
  {
    id: 'tiktok',
    platform: 'tiktok',
    label: 'TikTok',
    serverUrl: '',
    outputOrientation: 'vertical'
  },
  {
    id: 'instagram',
    platform: 'instagram',
    label: 'Instagram',
    serverUrl: 'rtmps://live-upload.instagram.com:443/rtmp/',
    outputOrientation: 'vertical'
  },
  { id: 'custom', platform: 'custom', label: 'Custom RTMP', serverUrl: '' }
]

/** The card's sign-in note; the backend refuses with the same words. */
export const FACEBOOK_SIGN_IN_UNAVAILABLE =
  "Signing in with Facebook isn't available yet. Use a stream key."

export function oauthUnavailableReason(platform: StreamPlatform): string | null {
  if (platform === 'facebook') {
    return FACEBOOK_SIGN_IN_UNAVAILABLE
  }
  if (platform === 'custom') {
    return "Custom RTMP uses a stream key. There's no account to sign in to."
  }
  if (platform === 'tiktok' || platform === 'instagram') {
    return `${platformLabel(platform)} livestreams use a stream key. There's no account to sign in to.`
  }
  return null
}

export function isPlatformOAuthAvailable(platform: StreamPlatform): boolean {
  return !oauthUnavailableReason(platform)
}

function isStreamPlatform(value: unknown): value is StreamPlatform {
  return typeof value === 'string' && (STREAM_PLATFORM_ORDER as readonly string[]).includes(value)
}

function makeStreamTarget(
  def: (typeof STREAM_TARGET_DEFS)[number],
  now: string
): StreamTargetSettings {
  return {
    id: def.id,
    platform: def.platform,
    label: def.label,
    enabled: false,
    serverUrl: def.serverUrl,
    urlMode: 'server-and-key',
    streamKey: '',
    streamKeyPresent: false,
    authMode: 'manual-rtmp',
    ...(def.outputOrientation ? { outputOrientation: def.outputOrientation } : {}),
    status: { state: 'not-configured' },
    createdAt: now,
    updatedAt: now
  }
}

function defaultStreamTargets(now: string = new Date().toISOString()): StreamTargetSettings[] {
  return STREAM_TARGET_DEFS.map((def) => makeStreamTarget(def, now))
}

export function defaultStreamingSettings(): StreamingSettings {
  return {
    enabled: false,
    mode: 'single',
    targets: defaultStreamTargets(),
    defaultOutputPreset: 'tutorial-1080p30',
    defaultBitrateKbps: 6000,
    enabledTargetIds: []
  }
}

export const videoPresets: Record<VideoPreset, VideoSettings> = {
  // Floor of the performance-check ladder (plan 090 D1): what a machine that
  // cannot hold 720p30 records and streams at. Mirrors Tutorial540p30.
  'tutorial-540p30': {
    preset: 'tutorial-540p30',
    width: 960,
    height: 540,
    fps: 30,
    bitrateKbps: 2500
  },
  // What a machine that cannot hold 1080p30 records at. Mirrors the
  // backend's Tutorial720p30.
  'tutorial-720p30': {
    preset: 'tutorial-720p30',
    width: 1280,
    height: 720,
    fps: 30,
    bitrateKbps: 4000
  },
  'tutorial-1080p30': {
    preset: 'tutorial-1080p30',
    width: 1920,
    height: 1080,
    fps: 30,
    bitrateKbps: 6000
  },
  'tutorial-1440p30': {
    preset: 'tutorial-1440p30',
    width: 2560,
    height: 1440,
    fps: 30,
    bitrateKbps: 8000
  },
  'record-4k30': {
    preset: 'record-4k30',
    width: 3840,
    height: 2160,
    fps: 30,
    bitrateKbps: 30000
  },
  'record-4k60-experimental': {
    preset: 'record-4k60-experimental',
    width: 3840,
    height: 2160,
    fps: 60,
    bitrateKbps: 50000
  },
  'stream-safe-1080p30': {
    preset: 'stream-safe-1080p30',
    width: 1920,
    height: 1080,
    fps: 30,
    bitrateKbps: 6000
  },
  'stream-safe-1080p60': {
    preset: 'stream-safe-1080p60',
    width: 1920,
    height: 1080,
    fps: 60,
    bitrateKbps: 6000
  },
  'stream-youtube-1080p30': {
    preset: 'stream-youtube-1080p30',
    width: 1920,
    height: 1080,
    fps: 30,
    bitrateKbps: 10000
  },
  'stream-youtube-1080p60': {
    preset: 'stream-youtube-1080p60',
    width: 1920,
    height: 1080,
    fps: 60,
    bitrateKbps: 12000
  },
  'stream-youtube-4k30': {
    preset: 'stream-youtube-4k30',
    width: 3840,
    height: 2160,
    fps: 30,
    bitrateKbps: 30000
  },
  'stream-1080p60': {
    preset: 'stream-1080p60',
    width: 1920,
    height: 1080,
    fps: 60,
    bitrateKbps: 9000
  },
  // True portrait canvas for short-form output (Shorts/Reels/TikTok): the
  // Vertical scene applies this preset off-air (vertical scene plan S2/S4).
  'vertical-1080x1920': {
    preset: 'vertical-1080x1920',
    width: 1080,
    height: 1920,
    fps: 30,
    bitrateKbps: 9000
  },
  custom: {
    preset: 'custom',
    width: 1920,
    height: 1080,
    fps: 30,
    bitrateKbps: 6000
  }
}

export interface VideoPresetOption {
  value: VideoPreset
  label: string
  tone?: 'default' | 'warning'
}

/**
 * A preset's name is what it records, in the one video spelling (plan 174
 * S1.4): "1080p · 30 fps · 6 Mbps". The group it sits in says what it is for;
 * a qualifier is added only where two presets would otherwise read alike.
 */
function presetQuality(preset: VideoPreset): string {
  return formatVideoQuality(videoPresets[preset], { bitrate: true })
}

export const recordingVideoPresetOptions: VideoPresetOption[] = [
  { value: 'record-4k30', label: presetQuality('record-4k30') },
  {
    value: 'record-4k60-experimental',
    label: `${presetQuality('record-4k60-experimental')} · experimental`,
    tone: 'warning'
  },
  { value: 'tutorial-1440p30', label: presetQuality('tutorial-1440p30') },
  { value: 'tutorial-1080p30', label: presetQuality('tutorial-1080p30') },
  { value: 'tutorial-720p30', label: presetQuality('tutorial-720p30') },
  { value: 'tutorial-540p30', label: presetQuality('tutorial-540p30') },
  { value: 'vertical-1080x1920', label: presetQuality('vertical-1080x1920') }
]

export const streamingVideoPresetOptions: VideoPresetOption[] = [
  { value: 'stream-safe-1080p30', label: presetQuality('stream-safe-1080p30') },
  { value: 'stream-safe-1080p60', label: presetQuality('stream-safe-1080p60') },
  {
    value: 'stream-youtube-1080p30',
    label: `YouTube · ${presetQuality('stream-youtube-1080p30')}`
  },
  {
    value: 'stream-youtube-1080p60',
    label: `YouTube · ${presetQuality('stream-youtube-1080p60')}`
  },
  { value: 'stream-youtube-4k30', label: `YouTube · ${presetQuality('stream-youtube-4k30')}` }
]

export const legacyVideoPresetOptions: VideoPresetOption[] = [
  { value: 'stream-1080p60', label: presetQuality('stream-1080p60'), tone: 'warning' }
]

export const customVideoPresetOption: VideoPresetOption = { value: 'custom', label: 'Custom' }

export interface VideoProfileCompatibility {
  blockingReason: string | null
  warning: string | null
}

export type StreamPlatformOutputCapability = {
  maxWidth: number
  maxHeight: number
  maxFps: number
  maxBitrateKbps: number
  true4k: boolean
}

export const streamPlatformOutputCapabilities: Record<
  StreamPlatform,
  StreamPlatformOutputCapability
> = {
  youtube: {
    maxWidth: 3840,
    maxHeight: 2160,
    maxFps: 60,
    maxBitrateKbps: 30000,
    true4k: true
  },
  twitch: {
    maxWidth: 1920,
    maxHeight: 1080,
    maxFps: 60,
    maxBitrateKbps: 6000,
    true4k: false
  },
  // Kick ingests H.264 up to 1080p60; 6,000 kbps matches the shared
  // non-YouTube cap in recording.rs (Kick allows up to 8,000).
  kick: {
    maxWidth: 1920,
    maxHeight: 1080,
    maxFps: 60,
    maxBitrateKbps: 6000,
    true4k: false
  },
  x: {
    maxWidth: 1920,
    maxHeight: 1080,
    maxFps: 30,
    maxBitrateKbps: 6000,
    true4k: false
  },
  // Facebook takes 1080p60 (up to 9,000 kbps); 6,000 kbps is the shared
  // non-YouTube cap in recording.rs.
  facebook: {
    maxWidth: 1920,
    maxHeight: 1080,
    maxFps: 60,
    maxBitrateKbps: 6000,
    true4k: false
  },
  tiktok: {
    maxWidth: 1920,
    maxHeight: 1080,
    maxFps: 30,
    maxBitrateKbps: 6000,
    true4k: false
  },
  instagram: {
    maxWidth: 1920,
    maxHeight: 1080,
    maxFps: 30,
    maxBitrateKbps: 6000,
    true4k: false
  },
  custom: {
    maxWidth: 1920,
    maxHeight: 1080,
    maxFps: 30,
    maxBitrateKbps: 6000,
    true4k: false
  }
}

export function videoProfileCompatibility(
  config: Pick<CaptureConfig, 'recordEnabled' | 'streamEnabled' | 'video'> & {
    streaming?: StreamingSettings
  },
  platform?: string
): VideoProfileCompatibility {
  // Issue #1062: on Windows an output outside the encoder bridge's envelope
  // is refused by the backend (software OpenH264 cannot hold it), so the
  // Output page and Go Live say so first, in the same words.
  const envelopeRefusal = windowsBridgeEnvelopeRefusal({
    platform,
    recordEnabled: config.recordEnabled,
    streamEnabled: config.streamEnabled,
    video: config.video
  })
  if (envelopeRefusal) {
    return { blockingReason: envelopeRefusal, warning: null }
  }
  // Video-profile / streaming guardrails removed per owner (2026-06-24): 4K
  // livestreaming (YouTube 4K30), higher-bitrate and non-YouTube stream outputs
  // ship now, so the app no longer pre-blocks these profiles. Platforms and the
  // backend reject genuinely-unsupported combinations at runtime.
  //
  // One WARNING (not a block) restored 2026-07-02 for the reproduced
  // split-output freeze incident (docs/live-video-freeze-incident-plan.md):
  // 4K local recording while livestreaming drops the recording to ~8fps while
  // audio continues. Warn until LVF2–LVF4 land; the session still starts.
  if (
    config.recordEnabled &&
    config.streamEnabled &&
    Math.min(config.video.width, config.video.height) >= 2160
  ) {
    return {
      blockingReason: null,
      warning:
        '4K local recording while livestreaming is known to drop recorded video to ~8fps ' +
        '(audio keeps running). Until the split-output fix ships, record at 1080p/2K while ' +
        'streaming, stream without local 4K recording, or record 4K without streaming.'
    }
  }
  return { blockingReason: null, warning: null }
}

export interface StreamTargetOutput {
  target: StreamTargetSettings | undefined
  video: VideoSettings
}

export const STREAM_OUTPUT_GOP_SECONDS = 2

export interface ProviderStreamOutputPlan {
  targets: StreamTargetOutput[]
  streamVideo: VideoSettings
  separateEncodedOutputRole: boolean
}

export interface ProviderStreamOutputPlanOptions {
  recordEnabled?: boolean
  separateEncodedOutputRoleAvailable?: boolean
  /**
   * Dual-orientation simulcast is armed (see `simulcastArmed`): vertical-bound
   * destinations ride the vertical leg's own portrait encode, so they leave
   * the horizontal plan — and the one auxiliary encoded role is theirs, so the
   * horizontal plan can never claim a separate role. Mirrors the backend.
   */
  simulcastArmed?: boolean
}

/** The provider-plan options a full capture config implies. */
export function providerStreamOutputPlanOptions(
  config: Pick<CaptureConfig, 'recordEnabled' | 'streamEnabled' | 'streaming' | 'layout'>,
  separateEncodedOutputRoleAvailable = false
): ProviderStreamOutputPlanOptions {
  return {
    recordEnabled: config.recordEnabled,
    separateEncodedOutputRoleAvailable,
    simulcastArmed: simulcastArmed(config)
  }
}

export function streamOutputVideoSettings(
  fallback: VideoSettings,
  streaming: StreamingSettings | undefined
): VideoSettings {
  if (!streaming?.enabled) {
    return fallback
  }

  const preset = videoPresets[streaming.defaultOutputPreset] ?? fallback
  return exactProviderVideo({
    ...preset,
    bitrateKbps: streaming.defaultBitrateKbps
  })
}

export function streamOutputVideoForTarget(
  fallback: VideoSettings,
  streaming: StreamingSettings | undefined,
  target: StreamTargetSettings | undefined
): VideoSettings {
  if (!streaming?.enabled || !target) {
    return streamOutputVideoSettings(fallback, streaming)
  }

  const outputPreset =
    target.outputPreset ??
    (target.platform === 'youtube'
      ? streaming.defaultOutputPreset
      : providerSafePreset(streaming.defaultOutputPreset))
  const preset = videoPresets[outputPreset] ?? streamOutputVideoSettings(fallback, streaming)
  const bitrateKbps =
    target.outputBitrateKbps ??
    (outputPreset === streaming.defaultOutputPreset
      ? streaming.defaultBitrateKbps
      : preset.bitrateKbps)

  return exactProviderVideo({
    ...preset,
    bitrateKbps
  })
}

export function streamOutputVideosForTargets(
  fallback: VideoSettings,
  streaming: StreamingSettings | undefined,
  options: ProviderStreamOutputPlanOptions = {}
): StreamTargetOutput[] {
  return resolveProviderStreamOutputPlan(fallback, streaming, options).targets
}

function sameVideoOutputProfile(left: VideoSettings, right: VideoSettings): boolean {
  return (
    left.width === right.width &&
    left.height === right.height &&
    left.fps === right.fps &&
    left.bitrateKbps === right.bitrateKbps
  )
}

/**
 * Mirrors the backend's provider output plan without inferring encoder
 * capabilities. YouTube-only sessions may keep their validated provider
 * bitrate. Mixed destinations stay on one strict <=6000 kbps profile unless
 * the caller explicitly supplies proof that a separate encoded role exists.
 */
export function resolveProviderStreamOutputPlan(
  recording: VideoSettings,
  streaming: StreamingSettings | undefined,
  {
    recordEnabled = false,
    separateEncodedOutputRoleAvailable: separateRoleRequested = false,
    simulcastArmed: simulcast = false
  }: ProviderStreamOutputPlanOptions = {}
): ProviderStreamOutputPlan {
  const separateEncodedOutputRoleAvailable = separateRoleRequested && !simulcast
  const requestedTargets =
    streaming?.enabled === true
      ? streaming.targets
          .filter(
            (target) => target.enabled && !(simulcast && target.outputOrientation === 'vertical')
          )
          .map((target) => ({
            target,
            video: streamOutputVideoForTarget(recording, streaming, target)
          }))
      : []

  if (!requestedTargets.length) {
    return {
      targets: [],
      streamVideo: streamOutputVideoSettings(recording, streaming),
      separateEncodedOutputRole: false
    }
  }

  const firstTargetVideo = requestedTargets[0].video
  const targetsShareOneProfile = requestedTargets.every(({ video }) =>
    sameVideoOutputProfile(video, firstTargetVideo)
  )
  const recordingSharesTargetProfile =
    !recordEnabled || sameVideoOutputProfile(recording, firstTargetVideo)
  if (targetsShareOneProfile && recordingSharesTargetProfile) {
    return {
      targets: requestedTargets,
      streamVideo: firstTargetVideo,
      separateEncodedOutputRole: false
    }
  }

  if (
    recordEnabled &&
    separateEncodedOutputRoleAvailable &&
    separateProviderRolesFitBridgeEnvelope(recording, requestedTargets) &&
    streamTargetsFitRecordingPlusOneCompanion(recording, requestedTargets)
  ) {
    return {
      targets: requestedTargets,
      streamVideo: [...requestedTargets].sort((left, right) =>
        compareStreamProfileStrictness(right.video, left.video)
      )[0].video,
      separateEncodedOutputRole: true
    }
  }

  const youtubeOnly = requestedTargets.every(({ target }) => target?.platform === 'youtube')
  const sharedCandidates = requestedTargets.map(({ video }) =>
    youtubeOnly ? video : providerSafeSharedProfile(video)
  )
  if (recordEnabled) {
    sharedCandidates.push(providerSafeSharedProfile(recording))
  }
  const sharedVideo = strictestSharedStreamProfile(sharedCandidates)

  return {
    targets: requestedTargets.map(({ target }) => ({ target, video: sharedVideo })),
    streamVideo: sharedVideo,
    separateEncodedOutputRole: false
  }
}

export function streamVideoProfileValidationReason(
  video: VideoSettings,
  platform?: StreamPlatform
): string | null {
  const named = videoPresets[video.preset]
  if (
    video.preset !== 'custom' &&
    (!named ||
      named.width !== video.width ||
      named.height !== video.height ||
      named.fps !== video.fps ||
      named.bitrateKbps !== video.bitrateKbps)
  ) {
    return `${video.preset} must use its exact ${formatVideoQuality(named ?? video, { size: 'full', bitrate: true })} profile.`
  }

  if (platform && platform !== 'youtube' && isYouTubeProviderPreset(video.preset)) {
    return `${video.preset} is available only for YouTube destinations.`
  }

  const true4k = video.width >= 3840 || video.height >= 2160
  if (true4k) {
    return video.preset === 'stream-youtube-4k30' &&
      video.width === 3840 &&
      video.height === 2160 &&
      video.fps === 30 &&
      video.bitrateKbps === 30000
      ? null
      : 'True 4K streaming requires the exact YouTube 4K30 profile.'
  }
  if (video.width > 1920 || video.height > 1080) {
    return 'Livestream output above 1080p requires the exact YouTube 4K30 profile.'
  }
  if (
    video.bitrateKbps > 6000 &&
    video.preset !== 'stream-youtube-1080p30' &&
    video.preset !== 'stream-youtube-1080p60'
  ) {
    return `Livestream output above ${formatBitrate(6000)} requires an exact YouTube 1080p30 or 1080p60 profile.`
  }
  return null
}

function exactProviderVideo(video: VideoSettings): VideoSettings {
  return isYouTubeProviderPreset(video.preset) ? { ...videoPresets[video.preset] } : video
}

function isYouTubeProviderPreset(
  preset: VideoPreset
): preset is 'stream-youtube-1080p30' | 'stream-youtube-1080p60' | 'stream-youtube-4k30' {
  return (
    preset === 'stream-youtube-1080p30' ||
    preset === 'stream-youtube-1080p60' ||
    preset === 'stream-youtube-4k30'
  )
}

function providerSafePreset(preset: VideoPreset): VideoPreset {
  switch (preset) {
    case 'stream-youtube-1080p30':
    case 'stream-youtube-4k30':
      return 'stream-safe-1080p30'
    case 'stream-youtube-1080p60':
      return 'stream-safe-1080p60'
    default:
      return preset
  }
}

function providerSafeSharedProfile(video: VideoSettings): VideoSettings {
  switch (video.preset) {
    case 'stream-youtube-1080p30':
    case 'stream-youtube-4k30':
      return { ...videoPresets['stream-safe-1080p30'] }
    case 'stream-youtube-1080p60':
    case 'stream-1080p60':
      return { ...videoPresets['stream-safe-1080p60'] }
    default:
      return video.bitrateKbps > 6000
        ? { ...video, preset: 'custom', bitrateKbps: 6000 }
        : { ...video }
  }
}

function separateProviderRolesFitBridgeEnvelope(
  recording: VideoSettings,
  targets: StreamTargetOutput[]
): boolean {
  const profiles = [recording, ...targets.map(({ video }) => video)]
  if (Math.max(...profiles.map((profile) => profile.fps)) <= 30) {
    return true
  }
  return profiles.every(
    (profile) =>
      profile.fps <= 60 &&
      Math.max(profile.width, profile.height) <= 1920 &&
      Math.min(profile.width, profile.height) <= 1080
  )
}

function streamTargetsFitRecordingPlusOneCompanion(
  recording: VideoSettings,
  targets: StreamTargetOutput[]
): boolean {
  let companion: VideoSettings | null = null
  for (const { video } of targets) {
    if (sameVideoOutputProfile(video, recording)) {
      continue
    }
    if (companion && !sameVideoOutputProfile(companion, video)) {
      return false
    }
    companion = video
  }
  return companion !== null
}

function strictestSharedStreamProfile(candidates: VideoSettings[]): VideoSettings {
  const first = candidates[0]
  if (candidates.every((candidate) => sameVideoOutputProfile(candidate, first))) {
    return { ...first }
  }
  const smallestCanvas = [...candidates].sort(
    (left, right) => left.width * left.height - right.width * right.height
  )[0]
  const shared: VideoSettings = {
    preset: 'custom',
    width: smallestCanvas.width,
    height: smallestCanvas.height,
    fps: Math.min(...candidates.map((candidate) => candidate.fps)),
    bitrateKbps: Math.min(...candidates.map((candidate) => candidate.bitrateKbps))
  }
  return {
    ...shared,
    preset: canonicalStreamPresetForProfile(shared)
  }
}

function canonicalStreamPresetForProfile(video: VideoSettings): VideoPreset {
  if (sameVideoOutputProfile(video, videoPresets['stream-safe-1080p30'])) {
    return 'stream-safe-1080p30'
  }
  if (sameVideoOutputProfile(video, videoPresets['stream-safe-1080p60'])) {
    return 'stream-safe-1080p60'
  }
  if (sameVideoOutputProfile(video, videoPresets['stream-youtube-1080p30'])) {
    return 'stream-youtube-1080p30'
  }
  if (sameVideoOutputProfile(video, videoPresets['stream-youtube-1080p60'])) {
    return 'stream-youtube-1080p60'
  }
  if (sameVideoOutputProfile(video, videoPresets['stream-youtube-4k30'])) {
    return 'stream-youtube-4k30'
  }
  return 'custom'
}

function compareStreamProfileStrictness(left: VideoSettings, right: VideoSettings): number {
  return (
    left.width * left.height - right.width * right.height ||
    left.fps - right.fps ||
    left.bitrateKbps - right.bitrateKbps
  )
}

/**
 * Mirrors the backend's record+stream auxiliary compositor profile choice.
 * The auxiliary uses the distinct enabled-target output; when every enabled
 * target shares the recording profile, caption routing forces a same-profile
 * auxiliary and therefore falls back to the recording canvas.
 */
export function auxiliaryStreamOutputVideoSettings(
  recording: VideoSettings,
  streaming: StreamingSettings | undefined,
  options: ProviderStreamOutputPlanOptions = {}
): VideoSettings {
  const companion = streamOutputVideosForTargets(recording, streaming, options).find(
    ({ video }) => !sameVideoOutputProfile(video, recording)
  )
  return companion?.video ?? recording
}

export const defaultCaptureConfig: CaptureConfig = {
  sources: {},
  verticalRestoreVideo: null,
  layoutFramingMemory: normalizeLayoutFramingMemory(null),
  lastHorizontalPreset: 'screen-camera',
  lastVerticalPreset: 'vertical-camera-top',
  simulcastScreenFraming: 'fit',
  simulcastFollowsProgram: true,
  layout: {
    layoutPreset: 'screen-camera',
    cameraTransformMode: 'preset',
    cameraTransform: null,
    cameraCorner: 'bottom-right',
    cameraSize: 'medium',
    cameraShape: 'rectangle',
    cameraCornerRadiusPct: 12,
    cameraAspect: 'source',
    cameraChromaKeyEnabled: false,
    cameraChromaKeyColor: '#00FF00',
    cameraChromaKeySimilarityPct: 40,
    cameraChromaKeySmoothnessPct: 8,
    cameraChromaKeySpillPct: 10,
    cameraMargin: 32,
    cameraFit: 'fill',
    cameraMirror: false,
    cameraZoom: 100,
    cameraOffsetX: 0,
    cameraOffsetY: 0,
    sideBySideSplit: '70-30',
    sideBySideCameraSide: 'right',
    verticalScreenFraming: 'fill',
    horizontalScreenFraming: 'fit',
    arrangementMode: 'preset',
    sourceTransformOverrides: {},
    sourceVisibility: { camera: true, capture: true }
  },
  audio: {
    microphoneNoiseSuppression: 'off',
    microphoneGainDb: 0,
    microphoneMuted: false,
    // Pure manual trim: structural A/V alignment happens in the backend (the audio
    // writer trims to the encoder bridge's first-frame epoch), so the old calibrated
    // -750ms constant is gone — it could never fit every resolution at once.
    microphoneSyncOffsetMs: 0,
    microphoneSyncOffsetUserSet: false,
    systemAudioEnabled: false,
    systemAudioGainDb: SYSTEM_AUDIO_GAIN_DB_DEFAULT,
    systemAudioEchoGuard: true
  },
  // 1080p30 until the performance check has measured this computer: the old
  // 1440p default sent an Intel UHD 600 into a 0.28x software encode.
  video: videoPresets['tutorial-1080p30'],
  recordEnabled: true,
  separateSourceRecordings: { enabled: false, keepCombined: true },
  streamEnabled: false,
  rtmpPreset: 'youtube',
  rtmpServerUrl: rtmpDefaults.youtube,
  streamKey: '',
  streaming: defaultStreamingSettings(),
  captions: defaultCaptionsCaptureSettings(),
  replayBuffer: { enabled: true, explicit: false }
}

export function defaultCaptionsCaptureSettings(): CaptionsCaptureSettings {
  return {
    enabled: false,
    burnTarget: 'stream',
    styleId: 'classic',
    language: 'auto',
    styleRevision: 0,
    position: 'bottom',
    textSize: 'm'
  }
}

const CAPTION_STYLE_IDS: CaptionStyleId[] = ['classic', 'glass', 'lower-third', 'high-contrast']

/**
 * The saved caption target after the one-switch change (owner, 2026-11-20).
 * Until then a scene's captions switches decided the target, so `off` (both
 * switches off) or `recording` (stream switch off) could sit beside Live
 * captions on and keep captions off the stream. Now turning Live captions on
 * puts them on the stream, so the old scene flag is read once and dropped:
 * a saved recording copy (`recording`, `both`) keeps the recording, and
 * everything else (`off`, `stream`, a pre-R1 `burnInEnabled`, garbage) is
 * the live stream only. Pure and idempotent: it runs on every load.
 */
export function captionsOutputsFromSaved(saved: unknown): CaptionsOutputs {
  return saved === 'both' || saved === 'recording' ? 'both' : 'stream'
}

export function normalizeCaptionsCaptureSettings(
  loaded:
    | (Partial<Omit<CaptionsCaptureSettings, 'burnTarget'>> & {
        burnTarget?: unknown
        burnInEnabled?: boolean
      })
    | undefined
): CaptionsCaptureSettings {
  const defaults = defaultCaptionsCaptureSettings()
  return {
    // Missing consent is always false. Never infer permission from legacy burn-in.
    enabled: loaded?.enabled === true,
    burnTarget: captionsOutputsFromSaved(loaded?.burnTarget),
    // A real legacy captions object had the single Glass renderer. Preserve it;
    // brand-new profiles come from defaultCaptionsCaptureSettings (Classic).
    styleId: CAPTION_STYLE_IDS.includes(loaded?.styleId as CaptionStyleId)
      ? (loaded?.styleId as CaptionStyleId)
      : loaded
        ? 'glass'
        : defaults.styleId,
    language:
      typeof loaded?.language === 'string' && loaded.language.trim()
        ? loaded.language.trim()
        : defaults.language,
    styleRevision:
      typeof loaded?.styleRevision === 'number' &&
      Number.isSafeInteger(loaded.styleRevision) &&
      loaded.styleRevision >= 0
        ? loaded.styleRevision
        : defaults.styleRevision,
    position: loaded?.position === 'top' ? 'top' : defaults.position,
    textSize:
      loaded?.textSize === 's' || loaded?.textSize === 'l' ? loaded.textSize : defaults.textSize
  }
}

/**
 * Keys an older Videorc kept in `videorc.settings` that nothing reads any
 * more. A settings file that still has one loads as before; the key is
 * dropped on read, so the next save leaves it out.
 *
 * - `quietWhileLive`: "Quiet while recording or live" (plan 250 D4), retired
 *   once only an urgent problem or a press's answer pops up, live or not.
 */
export const RETIRED_SETTINGS_KEYS: readonly string[] = ['quietWhileLive', 'retroLcdStudio']

/** `settings` without the retired keys (see `RETIRED_SETTINGS_KEYS`). */
export function withoutRetiredSettings<T extends object>(settings: T): T {
  const retired = new Set(RETIRED_SETTINGS_KEYS)
  return Object.fromEntries(Object.entries(settings).filter(([key]) => !retired.has(key))) as T
}

/** A stored JSON object from the UI settings store (plan 220 S1.4b), over `fallback`'s fields. */
export function loadJson<T>(key: string, fallback: T): T {
  const raw = uiSettingsStorage().getItem(key)
  if (!raw) {
    return fallback
  }

  try {
    return { ...fallback, ...(JSON.parse(raw) as Partial<T>) }
  } catch {
    return fallback
  }
}

export function loadCaptureConfig(): CaptureConfig {
  const loaded = loadJson(
    STORAGE_KEYS.captureConfig,
    defaultCaptureConfig
  ) as Partial<CaptureConfig>
  const {
    testPattern: _loadedTestPattern,
    // The GPUI app's second cameras and close-ups (plan 279). This app has one
    // camera and shows it whole.
    cameras: _loadedCameras,
    cameraCloseUp: _loadedCloseUp,
    ...loadedSources
  } = (loaded.sources ?? {}) as Partial<CaptureConfig['sources']> & {
    cameras?: unknown
    cameraCloseUp?: unknown
  }
  const layout = normalizeLayoutSettings(loaded.layout)

  return {
    ...defaultCaptureConfig,
    ...loaded,
    sources: { ...defaultCaptureConfig.sources, ...loadedSources, testPattern: false },
    layout,
    audio: normalizeAudioSettings(loaded.audio),
    // A persisted canvas that contradicts the persisted scene's orientation
    // (e.g. a landscape 2K under a vertical scene, saved by a pre-lock build)
    // normalizes to the mode's orientation on load.
    video: coerceVideoToOrientation(
      normalizeVideoSettings(loaded.video),
      layoutPresetOrientation(layout.layoutPreset)
    ),
    verticalRestoreVideo:
      loaded.verticalRestoreVideo != null
        ? coerceVideoToOrientation(
            normalizeVideoSettings(loaded.verticalRestoreVideo),
            'horizontal'
          )
        : null,
    layoutFramingMemory: normalizeLayoutFramingMemory(loaded.layoutFramingMemory, layout),
    lastHorizontalPreset: normalizeRememberedPreset(loaded.lastHorizontalPreset, 'horizontal'),
    lastVerticalPreset: normalizeRememberedPreset(loaded.lastVerticalPreset, 'vertical'),
    simulcastScreenFraming: isVerticalScreenFraming(loaded.simulcastScreenFraming)
      ? loaded.simulcastScreenFraming
      : defaultCaptureConfig.simulcastScreenFraming,
    simulcastFollowsProgram:
      typeof loaded.simulcastFollowsProgram === 'boolean'
        ? loaded.simulcastFollowsProgram
        : defaultCaptureConfig.simulcastFollowsProgram,
    recordEnabled:
      typeof loaded.recordEnabled === 'boolean'
        ? loaded.recordEnabled
        : defaultCaptureConfig.recordEnabled,
    separateSourceRecordings: normalizeSeparateSourceRecordings(loaded.separateSourceRecordings),
    streamEnabled:
      typeof loaded.streamEnabled === 'boolean'
        ? loaded.streamEnabled
        : defaultCaptureConfig.streamEnabled,
    rtmpPreset: loaded.rtmpPreset ?? defaultCaptureConfig.rtmpPreset,
    rtmpServerUrl: loaded.rtmpServerUrl ?? defaultCaptureConfig.rtmpServerUrl,
    streamKey: loaded.streamKey ?? defaultCaptureConfig.streamKey,
    streaming: migrateStreamingSettings(loaded),
    captions: normalizeCaptionsCaptureSettings(loaded.captions),
    replayBuffer: normalizeReplayBufferSettings(loaded.replayBuffer)
  }
}

export function smokePreviewCompositorCaptureConfig(
  config: Pick<CaptureConfig, 'sources' | 'layout' | 'video'>
): Pick<CaptureConfig, 'sources' | 'layout' | 'video'> {
  const includeCamera = layoutPresetNeedsCamera(config.layout.layoutPreset)
  return {
    ...config,
    sources: {
      cameraId: includeCamera ? 'camera:synthetic-preview-smoke' : undefined,
      cameraName: includeCamera ? 'Synthetic preview camera' : undefined,
      microphoneId: config.sources.microphoneId,
      microphoneName: config.sources.microphoneName,
      testPattern: true
    }
  }
}

export function previewDeviceRefreshSignature(devices: Device[]): string {
  return devices
    .map((device) =>
      [device.kind, device.id, device.name, device.status, device.detail ?? ''].join(':')
    )
    .sort()
    .join('|')
}

export function normalizeAudioSettings(audio: unknown): AudioSettings {
  const candidate = audio && typeof audio === 'object' ? (audio as Partial<AudioSettings>) : {}
  const offsetUserSet = candidate.microphoneSyncOffsetUserSet === true
  // Until the user explicitly sets a sync offset, follow the default (0: alignment is
  // structural in the backend; this control is a manual trim only).
  const microphoneSyncOffsetMs = offsetUserSet
    ? normalizeMicrophoneSyncOffsetMs(
        candidate.microphoneSyncOffsetMs,
        defaultCaptureConfig.audio.microphoneSyncOffsetMs
      )
    : defaultCaptureConfig.audio.microphoneSyncOffsetMs

  // System audio (plan 069): anything but an explicit `true` is Off, so a
  // stored config from before plan 069 never starts capturing the computer's
  // sound. Off is the default too: not captured at all (notifications and
  // calls are private), and -6 dB keeps a voice on top of games and music.
  // (Comments stay out of these object literals: the bundler keeps those in
  // the eager Studio chunk.)
  return {
    microphoneNoiseSuppression:
      candidate.microphoneNoiseSuppression === 'rnnoise' ? 'rnnoise' : 'off',
    microphoneGainDb: clampNumber(
      candidate.microphoneGainDb,
      defaultCaptureConfig.audio.microphoneGainDb,
      -24,
      24
    ),
    microphoneMuted:
      typeof candidate.microphoneMuted === 'boolean'
        ? candidate.microphoneMuted
        : defaultCaptureConfig.audio.microphoneMuted,
    microphoneSyncOffsetMs,
    microphoneSyncOffsetUserSet: offsetUserSet,
    systemAudioEnabled: candidate.systemAudioEnabled === true,
    systemAudioGainDb: normalizeSystemAudioGainDb(candidate.systemAudioGainDb),
    systemAudioEchoGuard: candidate.systemAudioEchoGuard !== false
  }
}

export function normalizeSystemAudioGainDb(value: unknown): number {
  return typeof value === 'number'
    ? clampNumber(
        value,
        SYSTEM_AUDIO_GAIN_DB_DEFAULT,
        SYSTEM_AUDIO_GAIN_DB_MIN,
        SYSTEM_AUDIO_GAIN_DB_MAX
      )
    : SYSTEM_AUDIO_GAIN_DB_DEFAULT
}

export function normalizeMicrophoneSyncOffsetMs(value: unknown, fallback = 0): number {
  return clampNumber(value, fallback, MICROPHONE_SYNC_OFFSET_MIN_MS, MICROPHONE_SYNC_OFFSET_MAX_MS)
}

export function parseMicrophoneSyncOffsetInput(value: string, fallback: number): number | null {
  const trimmed = value.trim()
  if (trimmed === '' || trimmed === '-' || trimmed === '+') {
    return null
  }

  const parsed = Number(trimmed)
  if (!Number.isFinite(parsed)) {
    return null
  }

  return normalizeMicrophoneSyncOffsetMs(parsed, fallback)
}

export function parseAudioSyncRecommendationJson(text: string): AudioSyncRecommendationParseResult {
  let parsed: unknown
  try {
    parsed = JSON.parse(text)
  } catch {
    return { ok: false, error: "Couldn't read the measurement JSON." }
  }

  if (!parsed || typeof parsed !== 'object') {
    return { ok: false, error: "The measurement JSON isn't an object." }
  }

  const candidate = parsed as Record<string, unknown>
  if (candidate.schemaVersion !== 1) {
    return { ok: false, error: 'The measurement JSON needs schemaVersion 1.' }
  }

  return {
    ok: true,
    recommendation: {
      pass: candidate.pass === true,
      medianOffsetMs: optionalNumber(candidate.medianOffsetMs),
      currentMicrophoneSyncOffsetMs: optionalNumber(candidate.currentMicrophoneSyncOffsetMs),
      recommendedMicrophoneSyncOffsetMs: optionalNumber(
        candidate.recommendedMicrophoneSyncOffsetMs
      ),
      targetMs: optionalNumber(candidate.targetMs),
      pairCount: optionalNumber(candidate.pairCount),
      failures: stringList(candidate.failures),
      warnings: stringList(candidate.warnings)
    }
  }
}

export function formatMeasuredAudioLag(offsetMs: number | null | undefined): string {
  const offset = typeof offsetMs === 'number' && Number.isFinite(offsetMs) ? offsetMs : null
  if (offset == null) {
    return 'Not measured yet'
  }

  const rounded = Math.round(offset)
  if (rounded === 0) {
    return 'Audio is aligned at 0 ms'
  }

  return rounded > 0
    ? `Audio lags video by ${rounded} ms`
    : `Audio leads video by ${Math.abs(rounded)} ms`
}

export function audioSyncCalibrationState(
  recommendation: AudioSyncRecommendationReport | null | undefined,
  currentAudio: AudioSettings = defaultCaptureConfig.audio
): AudioSyncCalibrationState {
  const measuredLagLabel = formatMeasuredAudioLag(recommendation?.medianOffsetMs)
  const pairCount = Number(recommendation?.pairCount ?? 0)
  const recommended = recommendation?.recommendedMicrophoneSyncOffsetMs
  const currentOffset = normalizeMicrophoneSyncOffsetMs(
    currentAudio.microphoneSyncOffsetMs,
    defaultCaptureConfig.audio.microphoneSyncOffsetMs
  )

  if (!Number.isFinite(recommended) || pairCount <= 0) {
    return {
      status: 'unavailable',
      canApply: false,
      measuredLagLabel,
      detail: 'Record a flash-and-click test first, then import its JSON.',
      recommendedOffsetMs: null
    }
  }

  const recommendedOffsetMs = normalizeMicrophoneSyncOffsetMs(recommended, currentOffset)
  if (recommendedOffsetMs === currentOffset) {
    return {
      status: 'current',
      canApply: false,
      measuredLagLabel,
      detail: 'Microphone sync already matches this measurement.',
      recommendedOffsetMs
    }
  }

  const withinTarget =
    recommendation?.pass === true ||
    (Number.isFinite(recommendation?.targetMs) &&
      Number.isFinite(recommendation?.medianOffsetMs) &&
      Math.abs(Number(recommendation?.medianOffsetMs)) <= Number(recommendation?.targetMs))

  return {
    status: withinTarget ? 'optional' : 'recommended',
    canApply: true,
    measuredLagLabel,
    detail: withinTarget
      ? 'Within target. Applying it is optional.'
      : 'Apply it, then record another flash-and-click test to check.',
    recommendedOffsetMs
  }
}

export function applyAudioSyncRecommendation(
  audio: AudioSettings,
  recommendation: AudioSyncRecommendationReport
): AudioSettings {
  const state = audioSyncCalibrationState(recommendation, audio)
  if (!state.canApply || state.recommendedOffsetMs == null) {
    return audio
  }

  return {
    ...audio,
    microphoneSyncOffsetMs: state.recommendedOffsetMs,
    microphoneSyncOffsetUserSet: true
  }
}

export function resetAudioSyncCalibration(audio: AudioSettings): AudioSettings {
  return {
    ...audio,
    microphoneSyncOffsetMs: defaultCaptureConfig.audio.microphoneSyncOffsetMs,
    microphoneSyncOffsetUserSet: false
  }
}

function optionalNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null
}

function stringList(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === 'string')
    : []
}

function isLayoutPreset(value: unknown): value is LayoutPreset {
  return typeof value === 'string' && (LAYOUT_PRESET_VALUES as readonly string[]).includes(value)
}

/**
 * Pre-split wire names for presets that were renamed. 'vertical' never
 * shipped in a release, but dev-era persisted configs carry it — mirror the
 * backend's serde alias instead of silently resetting those to the default.
 * The GPUI app's two-camera layouts (plan 279) show their first camera here.
 */
const LAYOUT_PRESET_ALIASES = new Map<unknown, LayoutPreset>([
  ['vertical', 'vertical-camera-top'],
  ['dual-split', 'camera-only'],
  ['camera-pip', 'camera-only'],
  ['vertical-dual-split', 'vertical-camera-only'],
  ['vertical-camera-pip', 'vertical-camera-only']
])

/** A stored layout preset as this app draws it, or null for an unknown one. */
export function storedLayoutPreset(value: unknown): LayoutPreset | null {
  return isLayoutPreset(value) ? value : (LAYOUT_PRESET_ALIASES.get(value) ?? null)
}

/** A persisted per-mode scene memory must belong to its mode's class. */
function normalizeRememberedPreset(value: unknown, orientation: LayoutOrientation): LayoutPreset {
  if (isLayoutPreset(value) && layoutPresetOrientation(value) === orientation) {
    return value
  }
  return orientation === 'vertical'
    ? defaultCaptureConfig.lastVerticalPreset
    : defaultCaptureConfig.lastHorizontalPreset
}

const SIDE_BY_SIDE_SPLITS: readonly SideBySideSplit[] = ['50-50', '60-40', '70-30']

function isVerticalScreenFraming(value: unknown): value is VerticalScreenFraming {
  return value === 'fill' || value === 'fit'
}

function isSideBySideSplit(value: unknown): value is SideBySideSplit {
  return typeof value === 'string' && (SIDE_BY_SIDE_SPLITS as readonly string[]).includes(value)
}

function clampUnit(value: number): number {
  return Math.min(1, Math.max(0, value))
}

function normalizeCameraTransform(value: unknown): CameraTransform | null {
  if (!value || typeof value !== 'object') {
    return null
  }

  const candidate = value as Partial<CameraTransform>
  const x = Number(candidate.x)
  const y = Number(candidate.y)
  const width = Number(candidate.width)
  const height = Number(candidate.height)
  if (
    ![x, y, width, height].every((entry) => Number.isFinite(entry)) ||
    width <= 0 ||
    height <= 0
  ) {
    return null
  }

  return { x: clampUnit(x), y: clampUnit(y), width: clampUnit(width), height: clampUnit(height) }
}

export function normalizeSourceVisibility(raw: unknown): { camera: boolean; capture: boolean } {
  const value = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {}
  return { camera: value.camera !== false, capture: value.capture !== false }
}

/** No Hide edges: the key keeps the whole camera. */
export const NO_CAMERA_KEY_EDGES: CameraKeyEdges = {
  leftPct: 0,
  topPct: 0,
  rightPct: 0,
  bottomPct: 0
}

/**
 * Hide edges (plan 227 B), each side a whole percent in 0–25. Undefined when
 * every side is 0, so a layout without edges matches one saved before them
 * (the backend omits them the same way).
 */
export function normalizeCameraKeyEdges(raw: unknown): CameraKeyEdges | undefined {
  const value = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {}
  const side = (key: keyof CameraKeyEdges): number =>
    clampNumber(value[key], 0, 0, CAMERA_KEY_EDGE_MAX_PCT)
  const edges: CameraKeyEdges = {
    leftPct: side('leftPct'),
    topPct: side('topPct'),
    rightPct: side('rightPct'),
    bottomPct: side('bottomPct')
  }
  return Object.values(edges).some((pct) => pct > 0) ? edges : undefined
}

export function normalizeLayoutSettings(layout: unknown): LayoutSettings {
  const {
    cameraLook: storedLook,
    cameraBackground: storedBackground,
    cameraChromaKeyEdges: storedKeyEdges,
    verticalCameraFraming: storedCameraFraming,
    // The other cameras' own settings (plan 279, the GPUI app only).
    cameraOptions: _storedCameraOptions,
    cameraCloseUp: _storedCloseUp,
    ...candidate
  } = (layout && typeof layout === 'object' ? layout : {}) as Partial<LayoutSettings> & {
    cameraOptions?: unknown
    cameraCloseUp?: unknown
  }
  const cameraLook = normalizeCameraLook(storedLook)
  const cameraBackground = normalizeCameraBackground(storedBackground)
  const cameraChromaKeyEdges = normalizeCameraKeyEdges(storedKeyEdges)
  const cameraTransform = normalizeCameraTransform(candidate.cameraTransform)
  const cameraTransformMode: CameraTransformMode =
    candidate.cameraTransformMode === 'custom' && cameraTransform ? 'custom' : 'preset'

  return {
    ...defaultCaptureConfig.layout,
    ...candidate,
    ...(cameraLook ? { cameraLook } : {}),
    ...(cameraBackground && cameraBackground.mode !== 'off' ? { cameraBackground } : {}),
    ...(cameraChromaKeyEdges ? { cameraChromaKeyEdges } : {}),
    // Portrait camera plan, Slice 2: kept only while Fit, like the backend
    // and the GPUI app, so a GPUI-saved scene keeps its framing here.
    ...(storedCameraFraming === 'fit' ? { verticalCameraFraming: 'fit' as const } : {}),
    layoutPreset:
      storedLayoutPreset(candidate.layoutPreset) ?? defaultCaptureConfig.layout.layoutPreset,
    cameraTransformMode,
    cameraTransform: cameraTransformMode === 'custom' ? cameraTransform : null,
    cameraMargin: clampNumber(
      candidate.cameraMargin,
      defaultCaptureConfig.layout.cameraMargin,
      0,
      96
    ),
    cameraZoom: clampNumber(candidate.cameraZoom, defaultCaptureConfig.layout.cameraZoom, 100, 200),
    cameraOffsetX: clampNumber(
      candidate.cameraOffsetX,
      defaultCaptureConfig.layout.cameraOffsetX,
      -100,
      100
    ),
    cameraOffsetY: clampNumber(
      candidate.cameraOffsetY,
      defaultCaptureConfig.layout.cameraOffsetY,
      -100,
      100
    ),
    cameraMirror:
      typeof candidate.cameraMirror === 'boolean'
        ? candidate.cameraMirror
        : defaultCaptureConfig.layout.cameraMirror,
    cameraFit:
      candidate.cameraFit === 'fit' || candidate.cameraFit === 'fill'
        ? candidate.cameraFit
        : defaultCaptureConfig.layout.cameraFit,
    cameraShape:
      candidate.cameraShape === 'rectangle' ||
      candidate.cameraShape === 'rounded' ||
      candidate.cameraShape === 'circle'
        ? candidate.cameraShape
        : defaultCaptureConfig.layout.cameraShape,
    cameraCornerRadiusPct: clampNumber(
      candidate.cameraCornerRadiusPct,
      defaultCaptureConfig.layout.cameraCornerRadiusPct,
      0,
      50
    ),
    cameraAspect:
      candidate.cameraAspect === 'source' ||
      candidate.cameraAspect === 'square' ||
      candidate.cameraAspect === 'portrait'
        ? candidate.cameraAspect
        : defaultCaptureConfig.layout.cameraAspect,
    cameraChromaKeyEnabled:
      typeof candidate.cameraChromaKeyEnabled === 'boolean'
        ? candidate.cameraChromaKeyEnabled
        : defaultCaptureConfig.layout.cameraChromaKeyEnabled,
    cameraChromaKeyColor:
      typeof candidate.cameraChromaKeyColor === 'string' &&
      /^#[0-9a-fA-F]{6}$/.test(candidate.cameraChromaKeyColor)
        ? candidate.cameraChromaKeyColor
        : defaultCaptureConfig.layout.cameraChromaKeyColor,
    cameraChromaKeySimilarityPct: clampNumber(
      candidate.cameraChromaKeySimilarityPct,
      defaultCaptureConfig.layout.cameraChromaKeySimilarityPct,
      0,
      100
    ),
    cameraChromaKeySmoothnessPct: clampNumber(
      candidate.cameraChromaKeySmoothnessPct,
      defaultCaptureConfig.layout.cameraChromaKeySmoothnessPct,
      0,
      100
    ),
    cameraChromaKeySpillPct: clampNumber(
      candidate.cameraChromaKeySpillPct,
      defaultCaptureConfig.layout.cameraChromaKeySpillPct,
      0,
      100
    ),
    sideBySideSplit: isSideBySideSplit(candidate.sideBySideSplit)
      ? candidate.sideBySideSplit
      : defaultCaptureConfig.layout.sideBySideSplit,
    sideBySideCameraSide:
      candidate.sideBySideCameraSide === 'left' || candidate.sideBySideCameraSide === 'right'
        ? candidate.sideBySideCameraSide
        : defaultCaptureConfig.layout.sideBySideCameraSide,
    verticalScreenFraming: isVerticalScreenFraming(candidate.verticalScreenFraming)
      ? candidate.verticalScreenFraming
      : defaultCaptureConfig.layout.verticalScreenFraming,
    horizontalScreenFraming:
      candidate.horizontalScreenFraming === 'fill'
        ? 'fill'
        : defaultCaptureConfig.layout.horizontalScreenFraming,
    arrangementMode: candidate.arrangementMode === 'freeform' ? 'freeform' : 'preset',
    sourceTransformOverrides: normalizeSourceTransformOverrides(candidate.sourceTransformOverrides),
    sourceVisibility: normalizeSourceVisibility(candidate.sourceVisibility)
  }
}

/** Keep only well-formed override entries; anything else falls back to the
 * base arrangement for that source instead of poisoning the scene commit. */
function normalizeSourceTransformOverrides(
  overrides: unknown
): Record<string, SourceTransformOverride> {
  if (!overrides || typeof overrides !== 'object' || Array.isArray(overrides)) {
    return {}
  }
  const normalized: Record<string, SourceTransformOverride> = {}
  for (const [sourceId, value] of Object.entries(overrides as Record<string, unknown>)) {
    const transform = normalizeCameraTransform(value)
    if (sourceId && transform) {
      normalized[sourceId] = { ...transform, ...normalizeSourceCrop(value) }
    }
  }
  return normalized
}

const SOURCE_CROP_SIDES = ['cropLeft', 'cropTop', 'cropRight', 'cropBottom'] as const

/**
 * A screen's saved crop (plan 213 G2): each side clamped to the backend's 95%
 * ceiling, and a side that crops nothing left out, as the backend writes it,
 * so a box saved before crops existed keeps its exact shape.
 */
export function normalizeSourceCrop(value: unknown): Partial<SourceCrop> {
  const candidate = (value && typeof value === 'object' ? value : {}) as Partial<
    Record<keyof SourceCrop, unknown>
  >
  const crop: Partial<SourceCrop> = {}
  for (const side of SOURCE_CROP_SIDES) {
    const amount = Number(candidate[side])
    if (Number.isFinite(amount) && amount > 0) crop[side] = Math.min(amount, 0.95)
  }
  return crop
}

export function normalizeVideoSettings(video: unknown): VideoSettings {
  const candidate = video && typeof video === 'object' ? (video as Partial<VideoSettings>) : {}
  const preset =
    typeof candidate.preset === 'string' && candidate.preset in videoPresets
      ? (candidate.preset as VideoPreset)
      : defaultCaptureConfig.video.preset
  const fallback = videoPresets[preset]

  if (isYouTubeProviderPreset(preset)) {
    return { ...fallback }
  }

  // Clamp the long and short sides, not fixed landscape axes. Otherwise a
  // saved 2160×3840 recording becomes square when the app is reopened.
  const portrait = (candidate.height ?? fallback.height) > (candidate.width ?? fallback.width)
  return {
    preset,
    width: clampNumber(
      candidate.width,
      fallback.width,
      portrait ? 360 : 640,
      portrait ? 2160 : 3840
    ),
    height: clampNumber(
      candidate.height,
      fallback.height,
      portrait ? 640 : 360,
      portrait ? 3840 : 2160
    ),
    fps: clampNumber(candidate.fps, fallback.fps, 24, 60),
    bitrateKbps: clampNumber(candidate.bitrateKbps, fallback.bitrateKbps, 1000, 50000)
  }
}

function normalizeStreamTarget(
  base: StreamTargetSettings,
  saved: Partial<StreamTargetSettings>
): StreamTargetSettings {
  const streamKey = typeof saved.streamKey === 'string' ? saved.streamKey : ''
  const streamKeySecretRef =
    typeof saved.streamKeySecretRef === 'string' ? saved.streamKeySecretRef : undefined
  const serverUrl =
    typeof saved.serverUrl === 'string' && saved.serverUrl.trim() ? saved.serverUrl : base.serverUrl
  const savedAuthMode = saved.authMode === 'oauth' ? 'oauth' : 'manual-rtmp'
  const authMode =
    savedAuthMode === 'oauth' && isPlatformOAuthAvailable(base.platform) ? 'oauth' : 'manual-rtmp'
  const oauthUnavailable = savedAuthMode === 'oauth' && authMode !== 'oauth'
  const outputPreset =
    typeof saved.outputPreset === 'string' && saved.outputPreset in videoPresets
      ? saved.outputPreset
      : undefined
  const outputBitrateKbps =
    outputPreset && isYouTubeProviderPreset(outputPreset)
      ? videoPresets[outputPreset].bitrateKbps
      : typeof saved.outputBitrateKbps === 'number'
        ? clampNumber(saved.outputBitrateKbps, 6000, 1000, 50000)
        : undefined
  const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i
  // Saved events exist for the two scheduling providers only.
  const scheduledEventId =
    authMode === 'oauth' &&
    (base.platform === 'youtube' || base.platform === 'x') &&
    typeof saved.accountId === 'string' &&
    saved.accountId.length > 0 &&
    typeof saved.scheduledEventId === 'string' &&
    uuid.test(saved.scheduledEventId)
      ? saved.scheduledEventId
      : undefined
  return {
    // id, platform, status keep the built-in identity from base.
    ...base,
    label: typeof saved.label === 'string' && saved.label ? saved.label : base.label,
    enabled: typeof saved.enabled === 'boolean' ? saved.enabled : false,
    serverUrl,
    urlMode: saved.urlMode === 'full-url' ? 'full-url' : 'server-and-key',
    streamKey: oauthUnavailable ? '' : streamKey,
    streamKeySecretRef: oauthUnavailable ? undefined : streamKeySecretRef,
    streamKeyPresent: !oauthUnavailable && (streamKey.length > 0 || Boolean(streamKeySecretRef)),
    authMode,
    accountId:
      authMode === 'oauth' && typeof saved.accountId === 'string' ? saved.accountId : undefined,
    accountLabel:
      authMode === 'oauth' && typeof saved.accountLabel === 'string'
        ? saved.accountLabel
        : undefined,
    scheduledEventId,
    scheduledEventTitle:
      scheduledEventId && typeof saved.scheduledEventTitle === 'string'
        ? saved.scheduledEventTitle
        : undefined,
    scheduledStartUtc:
      scheduledEventId &&
      typeof saved.scheduledStartUtc === 'string' &&
      Number.isFinite(Date.parse(saved.scheduledStartUtc))
        ? saved.scheduledStartUtc
        : undefined,
    scheduledPrivacy:
      scheduledEventId && ['private', 'unlisted', 'public'].includes(saved.scheduledPrivacy ?? '')
        ? saved.scheduledPrivacy
        : undefined,
    // A process restart must recover backend ownership before a new start.
    scheduledAttemptId:
      scheduledEventId &&
      typeof saved.scheduledAttemptId === 'string' &&
      uuid.test(saved.scheduledAttemptId)
        ? saved.scheduledAttemptId
        : undefined,
    platformBroadcastId:
      authMode === 'oauth' && typeof saved.platformBroadcastId === 'string'
        ? saved.platformBroadcastId
        : undefined,
    platformStreamId:
      authMode === 'oauth' && typeof saved.platformStreamId === 'string'
        ? saved.platformStreamId
        : undefined,
    outputPreset,
    outputBitrateKbps,
    // Leg binding survives reloads; anything unexpected (and every legacy
    // config) falls back to the platform default's orientation.
    outputOrientation:
      saved.outputOrientation === 'horizontal' || saved.outputOrientation === 'vertical'
        ? saved.outputOrientation
        : base.outputOrientation,
    createdAt: typeof saved.createdAt === 'string' ? saved.createdAt : base.createdAt,
    updatedAt: typeof saved.updatedAt === 'string' ? saved.updatedAt : base.updatedAt
  }
}

export function normalizeStreamingSettings(value: unknown): StreamingSettings {
  const candidate = (value && typeof value === 'object' ? value : {}) as Partial<StreamingSettings>
  const now = new Date().toISOString()
  const persisted = Array.isArray(candidate.targets) ? candidate.targets : []
  const targets = STREAM_TARGET_DEFS.map((def) => {
    const base = makeStreamTarget(def, now)
    const saved = persisted.find(
      (target) =>
        target &&
        typeof target === 'object' &&
        (target.id === def.id ||
          // Legacy configs stored one target per platform with id == platform;
          // only the original horizontal cards may match by platform so a saved
          // "youtube" can never hydrate the vertical card's credentials.
          (def.id === def.platform && target.id == null && target.platform === def.platform))
    )
    return saved ? normalizeStreamTarget(base, saved) : base
  })
  const enabledTargetIds = targets.filter((target) => target.enabled).map((target) => target.id)
  const defaultOutputPreset: VideoPreset =
    typeof candidate.defaultOutputPreset === 'string' &&
    candidate.defaultOutputPreset in videoPresets
      ? (candidate.defaultOutputPreset as VideoPreset)
      : 'tutorial-1080p30'
  const defaultBitrateKbps = isYouTubeProviderPreset(defaultOutputPreset)
    ? videoPresets[defaultOutputPreset].bitrateKbps
    : clampNumber(candidate.defaultBitrateKbps, 6000, 1000, 50000)

  return {
    enabled:
      typeof candidate.enabled === 'boolean' ? candidate.enabled : enabledTargetIds.length > 0,
    mode: enabledTargetIds.length > 1 ? 'multi' : 'single',
    targets,
    selectedTargetId:
      typeof candidate.selectedTargetId === 'string' ? candidate.selectedTargetId : undefined,
    defaultOutputPreset,
    defaultBitrateKbps,
    enabledTargetIds
  }
}

export function migrateStreamingSettings(loaded: Partial<CaptureConfig>): StreamingSettings {
  // Already on the per-target model: normalize and return.
  if (loaded.streaming && typeof loaded.streaming === 'object') {
    return normalizeStreamingSettings(loaded.streaming)
  }

  // Legacy single-RTMP config: move the server/key into the matching platform
  // target only, so the other platforms keep their own (empty) credentials and
  // a YouTube key can never overwrite a Twitch/X key.
  const now = new Date().toISOString()
  const targets = defaultStreamTargets(now)
  const legacyPlatform: StreamPlatform = isStreamPlatform(loaded.rtmpPreset)
    ? loaded.rtmpPreset
    : 'youtube'
  const legacyKey = typeof loaded.streamKey === 'string' ? loaded.streamKey : ''
  const legacyServer = typeof loaded.rtmpServerUrl === 'string' ? loaded.rtmpServerUrl.trim() : ''
  const enabled = typeof loaded.streamEnabled === 'boolean' ? loaded.streamEnabled : false
  const match = targets.find((target) => target.platform === legacyPlatform)
  if (match) {
    if (legacyServer) {
      match.serverUrl = legacyServer
    }
    match.streamKey = legacyKey
    match.streamKeyPresent = legacyKey.length > 0
    match.enabled = enabled
    match.updatedAt = now
  }

  return {
    enabled,
    mode: 'single',
    targets,
    defaultOutputPreset: 'tutorial-1080p30',
    defaultBitrateKbps: 6000,
    enabledTargetIds: match && match.enabled ? [match.id] : []
  }
}

/**
 * Why a stream URL can't work, in the field's words, or null when it can (or
 * is still empty). Videorc publishes only over rtmp:// and rtmps://, the
 * backend's own rule, so a wrong URL is caught as it is typed instead of at
 * Go Live (plan 174 S3.5a, D-19). `full` names a full URL (server and key).
 */
export function streamServerUrlIssue(url: string, full = false): string | null {
  const value = url.trim()
  if (!value) return null
  if (!/^rtmps?:\/\//i.test(value)) {
    return `${full ? 'Full URLs' : 'Server URLs'} start with rtmp:// or rtmps://.`
  }
  let host: string
  try {
    host = new URL(value).hostname
  } catch {
    host = ''
  }
  return host ? null : 'Add the server name after rtmp://, as your platform shows it.'
}

export function isStreamTargetReady(target: StreamTargetSettings): boolean {
  if (target.urlMode === 'full-url') {
    return (
      target.serverUrl.trim().length > 0 ||
      Boolean(target.streamKeySecretRef) ||
      target.streamKeyPresent
    )
  }
  if (!target.serverUrl.trim() || streamServerUrlIssue(target.serverUrl)) {
    return false
  }
  return (
    target.streamKey.trim().length > 0 ||
    Boolean(target.streamKeySecretRef) ||
    target.streamKeyPresent
  )
}

export function isStreamTargetStartReady(target: StreamTargetSettings): boolean {
  if (target.authMode === 'oauth') {
    return isPlatformOAuthAvailable(target.platform)
  }
  return isStreamTargetReady(target)
}

export function readyStreamTargetLabels(streaming: StreamingSettings): string[] {
  return streaming.targets
    .filter((target) => target.enabled && isStreamTargetStartReady(target))
    .map((target) => destinationLabel(target.label))
}

export function areEnabledStreamTargetsStartReady(streaming: StreamingSettings): boolean {
  const enabled = streaming.targets.filter((target) => target.enabled)
  return enabled.length > 0 && enabled.every(isStreamTargetStartReady)
}

// Until the backend consumes the per-target model (M3), keep the legacy single
// RTMP fields in sync with the primary enabled target so the existing go-live
// path still streams to one platform.
export function bridgeStreamingToLegacy(config: CaptureConfig): CaptureConfig {
  const { streaming } = config
  const primary = streaming.enabled
    ? (streaming.targets.find((target) => target.enabled && isStreamTargetStartReady(target)) ??
      streaming.targets.find((target) => target.enabled && !isUnavailableOAuthTarget(target)))
    : undefined

  if (primary) {
    const legacyPreset: RtmpPreset =
      primary.platform === 'facebook' ||
      primary.platform === 'tiktok' ||
      primary.platform === 'instagram'
        ? 'custom'
        : primary.platform
    return {
      ...config,
      streamEnabled: true,
      rtmpPreset: legacyPreset,
      rtmpServerUrl: primary.serverUrl,
      streamKey: primary.streamKey
    }
  }

  return { ...config, streamEnabled: false }
}

export function legacyStreamKeyMigrationCandidates(
  config: CaptureConfig
): LegacyStreamKeyMigrationCandidate[] {
  const candidates = new Map<string, LegacyStreamKeyMigrationCandidate>()
  for (const target of config.streaming.targets) {
    if (target.authMode !== 'manual-rtmp' || target.streamKeySecretRef) {
      continue
    }
    const streamKey = target.streamKey.trim()
    if (streamKey) {
      candidates.set(target.id, { targetId: target.id, streamKey })
    }
  }

  const legacyKey = config.streamKey.trim()
  if (!legacyKey) {
    return [...candidates.values()]
  }
  const primary =
    config.streaming.targets.find((target) => target.platform === config.rtmpPreset) ??
    config.streaming.targets.find((target) => target.enabled)
  if (
    primary &&
    primary.authMode === 'manual-rtmp' &&
    !primary.streamKeySecretRef &&
    !candidates.has(primary.id)
  ) {
    candidates.set(primary.id, { targetId: primary.id, streamKey: legacyKey })
  }

  return [...candidates.values()]
}

export function applyStoredManualStreamKeyResult(
  config: CaptureConfig,
  targetId: string,
  result: StoreManualStreamKeyResult
): CaptureConfig {
  const target = config.streaming.targets.find((item) => item.id === targetId)
  const streaming = patchPreparedStreamTarget(config.streaming, targetId, {
    serverUrl: target?.urlMode === 'full-url' ? '' : target?.serverUrl,
    streamKey: '',
    streamKeySecretRef: result.streamKeySecretRef,
    streamKeyPresent: result.streamKeyPresent,
    streamKeyHint: result.streamKeyHint,
    previousStreamKeyPresent: result.previousStreamKeyPresent,
    previousStreamKeyHint: result.previousStreamKeyHint
  })
  return bridgeStreamingToLegacy({ ...config, streaming })
}

export function persistableCaptureConfig(config: CaptureConfig): CaptureConfig {
  const { cameraLook: _cameraLook, cameraBackground: _cameraBackground, ...layout } = config.layout
  // Plan 213 E1: a stand-in is for this session; the pick is what persists.
  const { testPattern: _testPattern, ...sources } = wantedSourceSelection(config.sources)
  const targets = config.streaming.targets.map((item) => {
    const target = removeUnavailableOAuthState(item)
    if (!target.streamKeySecretRef && target.authMode !== 'oauth') {
      return target
    }
    return {
      ...target,
      serverUrl: target.urlMode === 'full-url' ? '' : target.serverUrl,
      streamKey: '',
      streamKeyPresent: Boolean(target.streamKeySecretRef)
    }
  })
  const streaming = { ...config.streaming, targets }
  const primary = streaming.targets.find((target) => target.platform === config.rtmpPreset)
  return {
    ...config,
    layout,
    sources,
    streaming,
    rtmpServerUrl:
      primary?.urlMode === 'full-url' && primary.streamKeySecretRef ? '' : config.rtmpServerUrl,
    streamKey:
      primary?.authMode === 'oauth' || primary?.streamKeySecretRef
        ? ''
        : (primary?.streamKey ?? config.streamKey)
  }
}

function removeUnavailableOAuthState(target: StreamTargetSettings): StreamTargetSettings {
  if (!isUnavailableOAuthTarget(target)) {
    return target
  }
  return {
    ...target,
    authMode: 'manual-rtmp',
    streamKey: '',
    streamKeySecretRef: undefined,
    streamKeyPresent: false,
    accountId: undefined,
    accountLabel: undefined,
    scheduledEventId: undefined,
    scheduledAttemptId: undefined,
    scheduledEventTitle: undefined,
    scheduledStartUtc: undefined,
    scheduledPrivacy: undefined,
    platformBroadcastId: undefined,
    platformStreamId: undefined,
    status: { state: 'not-configured' }
  }
}

function isUnavailableOAuthTarget(target: StreamTargetSettings): boolean {
  return target.authMode === 'oauth' && !isPlatformOAuthAvailable(target.platform)
}

export function patchStreamTargetForEdit(
  target: StreamTargetSettings,
  patch: Partial<StreamTargetSettings>,
  now: string = new Date().toISOString()
): StreamTargetSettings {
  const { authMode: requestedAuthMode, ...restPatch } = patch
  const next: StreamTargetSettings = {
    ...target,
    ...restPatch,
    ...(requestedAuthMode &&
    (requestedAuthMode !== 'oauth' || isPlatformOAuthAvailable(target.platform))
      ? { authMode: requestedAuthMode }
      : {}),
    updatedAt: now
  }
  if (typeof patch.streamKey === 'string') {
    next.streamKeyPresent = patch.streamKey.trim().length > 0
  }
  if (requestedAuthMode && next.authMode !== target.authMode) {
    next.streamKey = ''
    next.streamKeySecretRef = undefined
    next.streamKeyPresent = false
    next.platformBroadcastId = undefined
    next.platformStreamId = undefined
    next.status = { state: 'not-configured' }
    if (next.authMode === 'oauth') {
      next.accountId = target.accountId
      next.accountLabel = target.accountLabel
    } else {
      next.accountId = undefined
      next.accountLabel = undefined
    }
  }
  if (
    next.authMode !== 'oauth' ||
    (next.platform !== 'youtube' && next.platform !== 'x') ||
    next.accountId !== target.accountId
  ) {
    next.scheduledEventId = undefined
    next.scheduledAttemptId = undefined
    next.scheduledEventTitle = undefined
    next.scheduledStartUtc = undefined
    next.scheduledPrivacy = undefined
  }
  if (
    Object.prototype.hasOwnProperty.call(patch, 'scheduledEventId') &&
    patch.scheduledEventId !== target.scheduledEventId
  ) {
    next.platformBroadcastId = undefined
    next.platformStreamId = undefined
    next.streamKeySecretRef = undefined
    next.streamKeyPresent = false
    next.scheduledAttemptId = undefined
  }
  if (patch.urlMode && patch.urlMode !== target.urlMode) {
    next.serverUrl =
      patch.urlMode === 'full-url'
        ? ''
        : target.platform === 'custom'
          ? rtmpDefaults.custom
          : target.serverUrl
    next.streamKey = ''
    next.streamKeySecretRef = undefined
    next.streamKeyPresent = false
    next.status = { state: 'not-configured' }
  }
  return removeUnavailableOAuthState(next)
}

export function patchPreparedStreamTarget(
  streaming: StreamingSettings,
  targetId: string,
  patch: Partial<StreamTargetSettings>,
  now: string = new Date().toISOString()
): StreamingSettings {
  return {
    ...streaming,
    targets: streaming.targets.map((target) =>
      target.id === targetId ? { ...target, ...patch, updatedAt: now } : target
    )
  }
}

export function preparedYouTubeActivationTargets(
  streaming: StreamingSettings
): StreamTargetSettings[] {
  return streaming.targets.filter(
    (target) =>
      target.enabled &&
      target.authMode === 'oauth' &&
      target.platform === 'youtube' &&
      isPlatformOAuthAvailable(target.platform) &&
      Boolean(target.platformBroadcastId) &&
      Boolean(target.platformStreamId)
  )
}

export function preparedYouTubeCompletionTargets(
  streaming: StreamingSettings
): StreamTargetSettings[] {
  return streaming.targets.filter(
    (target) =>
      target.authMode === 'oauth' &&
      target.platform === 'youtube' &&
      isPlatformOAuthAvailable(target.platform) &&
      target.status?.state !== 'stopped' &&
      Boolean(target.platformBroadcastId)
  )
}

export function preparedXActivationTargets(streaming: StreamingSettings): StreamTargetSettings[] {
  return streaming.targets.filter(
    (target) =>
      target.enabled &&
      target.authMode === 'oauth' &&
      target.platform === 'x' &&
      Boolean(target.platformStreamId) &&
      Boolean(target.platformBroadcastId) &&
      target.status?.state === 'ready'
  )
}

export function preparedXCompletionTargets(streaming: StreamingSettings): StreamTargetSettings[] {
  return streaming.targets.filter(
    (target) =>
      target.authMode === 'oauth' &&
      target.platform === 'x' &&
      (target.status?.state === 'live' ||
        (target.status?.state === 'warning' && Boolean(target.status.redactedUrl))) &&
      Boolean(target.platformBroadcastId)
  )
}

function isWindowsTwinCameraId(id: string): boolean {
  const prefix = 'camera:windows-dshow:'
  return id.startsWith(prefix) && id.slice(prefix.length).includes('~')
}

export function removableCameraAliasFor(
  cameraId: string | undefined,
  devices: readonly Device[]
): string | undefined {
  if (!cameraId) return undefined
  const direct = devices.find((device) => device.kind === 'camera' && device.id === cameraId)
  if (direct) {
    return direct.alternateId &&
      direct.alternateId !== cameraId &&
      !isLinuxByPathCameraId(direct.alternateId)
      ? direct.alternateId
      : undefined
  }
  const byAlt = devices.filter(
    (device) =>
      device.kind === 'camera' &&
      device.alternateId === cameraId &&
      device.id.length > 0 &&
      device.id !== cameraId
  )
  return byAlt.length === 1 ? byAlt[0].id : undefined
}

export function findRememberedSource(
  sourceId: string | undefined,
  sourceName: string | undefined,
  devices: readonly Device[],
  displayUuid?: string
): Device | undefined {
  // A Windows screen is found by its id alone, which is its monitor's: names
  // repeat, and "Display 1" is only a place in the list.
  if (sourceId && isWindowsScreenSourceId(sourceId)) {
    const old = isOldWindowsScreenSourceId(sourceId)
    return devices.find(
      (device) =>
        device.id === sourceId ||
        (old && isWindowsScreenSourceId(device.id) && device.onlyKnownDisplay === true)
    )
  }
  // Plan 213 F1: a display's UUID outlives the id macOS gives it, so it
  // decides first; a match under another id is the same display. A display
  // with another UUID is another display, whatever its id or name.
  const display = displayUuid
    ? devices.find((device) => device.displayUuid === displayUuid)
    : undefined
  if (display) {
    return display
  }
  const candidates = displayUuid ? devices.filter((device) => !device.displayUuid) : devices
  if (sourceId) {
    const exact = candidates.find((device) => device.id === sourceId)
    if (exact) {
      return exact
    }
    // Plan 279 M1: when a single camera's twin is plugged in or unplugged,
    // its listed id switches between its legacy/by-id id and its twin/by-path
    // id while carrying the other as `alternateId`.
    const alternateMatches = candidates.filter((device) =>
      cameraAlternateIdMatches(device, sourceId, sourceName)
    )
    if (alternateMatches.length === 1) {
      return alternateMatches[0]
    }
    if (isWindowsTwinCameraId(sourceId) || isLinuxByPathCameraId(sourceId)) {
      return undefined
    }
  }

  const normalizedName = sourceName?.trim()
  if (!normalizedName) {
    return undefined
  }

  const exactByName = candidates.filter(
    (device) => !isWindowsScreenSourceId(device.id) && device.name.trim() === normalizedName
  )
  if (exactByName.length === 1) {
    return exactByName[0]
  }
  if (exactByName.length > 1) {
    // Only refuse duplicate-name fallback for cameras (plan 279 M1); windows,
    // screens, and microphones keep first-match behavior.
    if (exactByName.some((device) => device.kind === 'camera')) {
      return undefined
    }
    return exactByName[0]
  }

  // 0.18.0 saved this tag even when the name already said iPhone. Keep
  // those picks working after an id change, behind id and exact-name matches.
  const iphoneMatches = candidates.filter(
    (device) =>
      device.kind === 'camera' && `${device.name.trim()} · iPhone camera` === normalizedName
  )
  return iphoneMatches.length === 1 ? iphoneMatches[0] : undefined
}

function sourceIdentityFor(device: Device | undefined): { id?: string; name?: string } {
  return { id: device?.id, name: device?.name }
}

/**
 * A screen the Windows backend captures by its monitor. Such a pick is that one
 * monitor: never another one with its name or its place in the list, and
 * nothing stands in for it.
 */
export function isWindowsScreenSourceId(sourceId: string | undefined): boolean {
  return sourceId?.startsWith('screen:dxgi:') === true
}

/** Saved before 0.39.14, by the place in the list instead of the monitor. */
export function isOldWindowsScreenSourceId(sourceId: string | undefined): boolean {
  return isWindowsScreenSourceId(sourceId) && sourceId?.startsWith('screen:dxgi:monitor:') === false
}

export function isNativeScreenSourceId(sourceId: string | undefined): boolean {
  return (
    sourceId?.startsWith('screen:screencapturekit:') === true ||
    isWindowsScreenSourceId(sourceId) ||
    sourceId === 'screen:gdigrab:desktop'
  )
}

export function isNativeWindowSourceId(sourceId: string | undefined): boolean {
  return sourceId?.startsWith('window:screencapturekit:') === true
}

/** Linux desktop-portal monitor id. Not a native-surface source. */
export const PORTAL_MONITOR_SOURCE_ID = 'screen:portal:monitor'
/** Linux desktop-portal window id. Not a native-surface source. */
export const PORTAL_WINDOW_SOURCE_ID = 'window:portal:window'

export function isPortalScreenSourceId(sourceId: string | undefined): boolean {
  return sourceId === PORTAL_MONITOR_SOURCE_ID
}

export function isPortalWindowSourceId(sourceId: string | undefined): boolean {
  return sourceId === PORTAL_WINDOW_SOURCE_ID
}

export function isPortalCaptureDevice(device: Device): boolean {
  return (
    (device.kind === 'screen' && isPortalScreenSourceId(device.id)) ||
    (device.kind === 'window' && isPortalWindowSourceId(device.id))
  )
}

/** Screen ids that can start preview (native GPU path or Linux portal proof path). */
export function isPreviewFeedableScreenSourceId(sourceId: string | undefined): boolean {
  return isNativeScreenSourceId(sourceId) || isPortalScreenSourceId(sourceId)
}

/** Window ids that can start preview (native GPU path or Linux portal proof path). */
export function isPreviewFeedableWindowSourceId(sourceId: string | undefined): boolean {
  return isNativeWindowSourceId(sourceId) || isPortalWindowSourceId(sourceId)
}

/** Screen ids accepted by live layout presets, including recording-only avfoundation. */
export function isCompositorFeedableScreenSourceId(sourceId: string | undefined): boolean {
  return isPreviewFeedableScreenSourceId(sourceId) || isAvFoundationScreenSourceId(sourceId)
}

/** Window ids accepted by live layout presets. */
export function isCompositorFeedableWindowSourceId(sourceId: string | undefined): boolean {
  return isPreviewFeedableWindowSourceId(sourceId)
}

function isAvFoundationScreenSourceId(sourceId: string | undefined): boolean {
  return sourceId?.startsWith('screen:avfoundation:') === true
}

export function isAvFoundationMicrophoneId(sourceId: string | undefined): boolean {
  return sourceId?.startsWith('microphone:avfoundation:') === true
}

// Older builds published every avfoundation microphone as a selectable
// "Fallback - X" duplicate of its CoreAudio device; the prefix survives in
// persisted selections and must map back to the native device name.
const FALLBACK_MICROPHONE_NAME_PREFIX = 'Fallback - '

function nativeMicrophoneNameFor(name: string | undefined): string | undefined {
  return name?.startsWith(FALLBACK_MICROPHONE_NAME_PREFIX)
    ? name.slice(FALLBACK_MICROPHONE_NAME_PREFIX.length)
    : name
}

// Mirrors the backend picker rule (and guards against older backends that
// still list them): avfoundation microphones are the internal silent-mic
// retry path and are only selectable when no native input row exists at all.
export function microphonePickerDevices(devices: Device[]): Device[] {
  const microphones = devices.filter((device) => device.kind === 'microphone')
  const nativeMicrophones = microphones.filter((device) => !isAvFoundationMicrophoneId(device.id))
  return nativeMicrophones.length > 0 ? nativeMicrophones : microphones
}

const SCREEN_CAPTUREKIT_STATUS_IDS = new Set([
  'screen:screencapturekit-permission',
  'screen:screencapturekit-unavailable',
  'screen:screencapturekit-timeout',
  'screen:screencapturekit-missing'
])

const WINDOW_CAPTUREKIT_STATUS_IDS = new Set([
  'window:screencapturekit-permission',
  'window:screencapturekit-unavailable',
  'window:screencapturekit-timeout',
  'window:screencapturekit-missing'
])

export function isNativeCaptureDevice(device: Device): boolean {
  return (
    (device.kind === 'screen' && isNativeScreenSourceId(device.id)) ||
    (device.kind === 'window' && isNativeWindowSourceId(device.id))
  )
}

export function isSelectableCaptureDevice(device: Device): boolean {
  return (
    device.status === 'available' &&
    (isNativeCaptureDevice(device) ||
      isAvFoundationScreenCaptureDevice(device) ||
      isPortalCaptureDevice(device))
  )
}

export function isScreenCaptureKitCaptureDevice(device: Device): boolean {
  return (
    (device.kind === 'screen' &&
      (isNativeScreenSourceId(device.id) || SCREEN_CAPTUREKIT_STATUS_IDS.has(device.id))) ||
    (device.kind === 'window' &&
      (isNativeWindowSourceId(device.id) || WINDOW_CAPTUREKIT_STATUS_IDS.has(device.id)))
  )
}

export function isCapturePickerDevice(device: Device): boolean {
  return (
    isScreenCaptureKitCaptureDevice(device) ||
    isAvFoundationScreenCaptureDevice(device) ||
    isPortalCaptureDevice(device)
  )
}

// The macOS login window belongs to a different GUI session: building a
// ScreenCaptureKit filter for it aborts the backend outright (SkyLight assert,
// F-013). It is the only "window" enumerable while Screen Recording permission
// is missing, so it must never be offered, defaulted, or resolved from a
// remembered selection.
export function isSystemSessionWindowDevice(device: Device): boolean {
  return device.kind === 'window' && device.name === 'loginwindow'
}

export function capturePickerDevices(devices: Device[]): Device[] {
  const screenCaptureKitDevices = devices
    .filter(isScreenCaptureKitCaptureDevice)
    .filter((device) => !isSystemSessionWindowDevice(device))
  const nativeCaptureDevices = screenCaptureKitDevices.filter(
    (device) => device.status === 'available' && isNativeCaptureDevice(device)
  )
  if (nativeCaptureDevices.length > 0) {
    return screenCaptureKitDevices
  }

  const portalCaptureDevices = devices.filter(isPortalCaptureDevice)
  if (portalCaptureDevices.some((device) => device.status === 'available')) {
    return portalCaptureDevices
  }

  const legacyScreenCaptureDevices = devices.filter(isAvFoundationScreenCaptureDevice)
  if (screenCaptureKitDevices.length > 0) {
    return [...screenCaptureKitDevices, ...legacyScreenCaptureDevices]
  }

  return legacyScreenCaptureDevices
}

/**
 * Pure builders for the next SourceSelection when the user picks a screen/window,
 * camera, or microphone. Shared by the Sources tab and the Studio Quick Settings
 * so both surfaces write the identical captureConfig.sources shape (one state).
 */
export function buildCaptureSources(
  current: SourceSelection,
  captureDevices: Device[],
  captureId: string | undefined
): SourceSelection {
  const selected = captureDevices.find((device) => device.id === captureId)
  const next = { ...current }
  delete (next as SourceSelection & { app?: unknown }).app
  return {
    ...next,
    screenId: selected?.kind === 'screen' ? captureId : undefined,
    screenName: selected?.kind === 'screen' ? selected.name : undefined,
    screenUuid: selected?.kind === 'screen' ? selected.displayUuid : undefined,
    windowId: selected?.kind === 'window' ? captureId : undefined,
    windowName: selected?.kind === 'window' ? selected.name : undefined,
    // Plan 0002 (release test 146): None is a choice that must outlive
    // reconcile, the way camera Off is (plan 080 S4).
    captureOff: captureId ? undefined : true,
    // Plan 213 E1: a new pick replaces the one a stand-in was holding for.
    wantedScreenId: undefined,
    wantedScreenName: undefined,
    wantedScreenUuid: undefined,
    wantedWindowId: undefined,
    wantedWindowName: undefined,
    testPattern: false
  }
}

export function buildCameraSources(
  current: SourceSelection,
  cameras: Device[],
  cameraId: string | undefined
): SourceSelection {
  const selected = cameras.find((device) => device.id === cameraId)
  // Plan 080 S4: picking no camera is a choice that must outlive reconcile.
  // Plan 213 E1: either way it replaces the pick a stand-in was holding for.
  const wanted = { wantedCameraId: undefined, wantedCameraName: undefined }
  return cameraId
    ? { ...current, ...wanted, cameraId, cameraName: selected?.name, cameraOff: undefined }
    : { ...current, ...wanted, cameraId: undefined, cameraName: undefined, cameraOff: true }
}

export function buildMicrophoneSources(
  current: SourceSelection,
  microphones: Device[],
  microphoneId: string | undefined
): SourceSelection {
  const selected = microphones.find((device) => device.id === microphoneId)
  // Plan 0027: None is a choice too, the same way camera Off is (plan 080 S4).
  return microphoneId
    ? { ...current, microphoneId, microphoneName: selected?.name, microphoneOff: undefined }
    : { ...current, microphoneId: undefined, microphoneName: undefined, microphoneOff: true }
}

/** The fields one picker owns, with the pick a stand-in is holding for. */
export const SOURCE_KIND_FIELDS = {
  capture: [
    'screenId',
    'screenName',
    'screenUuid',
    'windowId',
    'windowName',
    'captureOff',
    'testPattern',
    'wantedScreenId',
    'wantedScreenName',
    'wantedScreenUuid',
    'wantedWindowId',
    'wantedWindowName'
  ],
  camera: ['cameraId', 'cameraName', 'cameraOff', 'wantedCameraId', 'wantedCameraName'],
  microphone: ['microphoneId', 'microphoneName', 'microphoneOff']
} as const satisfies Record<string, readonly (keyof SourceSelection)[]>

/**
 * Apply only the fields one picker owns onto the latest selection, so a pick
 * built from a render-time snapshot cannot revert a concurrent update to the
 * other sources (backend confirmation, device reconcile, another picker).
 */
export function mergeSourceKind(
  current: SourceSelection,
  picked: SourceSelection,
  kind: keyof typeof SOURCE_KIND_FIELDS
): SourceSelection {
  const next: Record<string, unknown> = { ...current }
  if (kind === 'capture') delete next.app
  for (const field of SOURCE_KIND_FIELDS[kind]) next[field] = picked[field]
  return next as SourceSelection
}

function isAvFoundationScreenCaptureDevice(device: Device): boolean {
  return device.kind === 'screen' && isAvFoundationScreenSourceId(device.id)
}

export interface ReconcileSourceSelectionOptions {
  /**
   * Plan 213 D6: during a recording or stream a stand-in stays until a click,
   * even when the pick behind it is connected again.
   */
  holdStandIns?: boolean
  /** A running disconnected camera keeps its last frame until it reconnects. */
  disconnectedCameraId?: string
  /**
   * No first camera or microphone for a slot nobody chose; a remembered pick
   * is still found (GPUI's `withhold_defaults`). Smoke runs, so a fresh
   * profile never opens a real device on its own (incident 2026-12-09).
   */
  withholdDeviceDefaults?: boolean
}

/**
 * Whether the Studio withholds its first camera and microphone: what main
 * says once its runtime info is in (`smokeDeviceDefaultsWithheld`). Until
 * then a dev build withholds (a smoke's first device list can beat the
 * answer) and a packaged one does not, so the product never changes.
 */
export function deviceDefaultsWithheld(
  runtime: { smokeDeviceDefaultsWithheld?: boolean } | null,
  devBuild: boolean
): boolean {
  return runtime ? runtime.smokeDeviceDefaultsWithheld === true : devBuild
}

export function reconcileSourceSelection(
  sources: SourceSelection,
  devices: Device[],
  options: ReconcileSourceSelectionOptions = {}
): SourceSelection {
  if (devices.length === 0) {
    // No device snapshot yet: the renderer mounts with an empty deviceList
    // placeholder and reconciles before the backend's first devices.list
    // answer. A real snapshot is never empty (the system-audio device is
    // always listed, on every platform), so reconciling here would clear remembered selections
    // and toast "unavailable" for devices that are present.
    return { ...sources }
  }

  const nextSources = { ...sources }
  // Foreign-session windows (loginwindow) crash the backend when captured —
  // exclude them before ANY resolution, including remembered selections that
  // older builds may have persisted (F-013).
  const screenCaptureKitDevices = devices
    .filter(isScreenCaptureKitCaptureDevice)
    .filter((device) => !isSystemSessionWindowDevice(device))
  const captureDevices = devices.filter(
    (device) => ['screen', 'window'].includes(device.kind) && device.status === 'available'
  )
  const nativeCaptureDevices = screenCaptureKitDevices.filter(
    (device) => device.status === 'available' && isNativeCaptureDevice(device)
  )
  const portalCaptureDevices = devices.filter(
    (device) => device.status === 'available' && isPortalCaptureDevice(device)
  )
  const legacyScreenCaptureDevices =
    nativeCaptureDevices.length === 0 && portalCaptureDevices.length === 0
      ? captureDevices.filter(isAvFoundationScreenCaptureDevice)
      : []
  const selectableCaptureDevices =
    nativeCaptureDevices.length > 0
      ? nativeCaptureDevices
      : portalCaptureDevices.length > 0
        ? portalCaptureDevices
        : legacyScreenCaptureDevices
  const cameras = devices.filter(
    (device) => device.kind === 'camera' && device.status === 'available'
  )
  const microphones = microphonePickerDevices(devices).filter(
    (device) => device.status === 'available'
  )

  // Auto-defaulting must never grab a window: with Screen Recording denied the
  // only enumerable "window" is the macOS login window, and building a capture
  // filter for it aborts the backend (SkyLight assert inside
  // SCContentFilter initWithDesktopIndependentWindow: — F-013). Windows are
  // only ever explicit, remembered user choices; the fallback is a display or
  // nothing, and the permission banners guide the user from there.
  const defaultCaptureDevice = selectableCaptureDevices.find((device) => device.kind === 'screen')
  // The dev diagnostic pattern deliberately replaces screen/window capture.
  // Device discovery keeps refreshing while the app is open; letting a later
  // snapshot auto-select a display makes the synthetic gate (and the visible
  // source picker) silently change underneath the operator.
  if (nextSources.testPattern) {
    nextSources.screenId = undefined
    nextSources.screenName = undefined
    nextSources.screenUuid = undefined
    nextSources.windowId = undefined
    nextSources.windowName = undefined
  } else if (nextSources.captureOff === true && !nextSources.screenId && !nextSources.windowId) {
    // Plan 0002 (release test 146): an explicit None stays None. Falling back
    // to the first screen here re-selected it on every scene click and device
    // refresh, and on Linux that opened the compositor's share dialog.
    nextSources.screenName = undefined
    nextSources.screenUuid = undefined
    nextSources.windowName = undefined
  } else {
    // Plan 213 E1: the pick is what the user chose, which a stand-in may be
    // holding for; the stand-in is what this session uses. Only the pick is
    // ever saved (`wantedSourceSelection`).
    const pick = wantedCapture(nextSources)
    const usingId = nextSources.windowId ?? nextSources.screenId
    const windowsScreen = pick.kind === 'screen' && isWindowsScreenSourceId(pick.id)
    const heldStandIn =
      options.holdStandIns && pick.standIn
        ? selectableCaptureDevices.find((device) => device.id === usingId)
        : undefined
    const rememberedCapture =
      heldStandIn ??
      findRememberedSource(
        pick.id,
        pick.name,
        selectableCaptureDevices.filter((device) => device.kind === pick.kind),
        pick.displayUuid
      )
    // A missing Windows screen has no stand-in to hold: it comes back where it
    // was, in a session too.
    const holdingCapture =
      options.holdStandIns && pick.standIn && !(windowsScreen && usingId === undefined)
    const selectedCapture = holdingCapture
      ? selectableCaptureDevices.find((device) => device.id === usingId)
      : (rememberedCapture ?? (windowsScreen ? undefined : defaultCaptureDevice))
    const standIn = holdingCapture || (!rememberedCapture && Boolean(pick.id || pick.name))
    // Plan 213 F1: a display found by its UUID under a new id takes that id,
    // silently; it is the same display.
    nextSources.screenId = selectedCapture?.kind === 'screen' ? selectedCapture.id : undefined
    nextSources.screenName = selectedCapture?.kind === 'screen' ? selectedCapture.name : undefined
    nextSources.screenUuid =
      selectedCapture?.kind === 'screen' ? selectedCapture.displayUuid : undefined
    nextSources.windowId = selectedCapture?.kind === 'window' ? selectedCapture.id : undefined
    nextSources.windowName = selectedCapture?.kind === 'window' ? selectedCapture.name : undefined
    nextSources.captureOff = undefined
    nextSources.wantedScreenId = standIn && pick.kind === 'screen' ? pick.id : undefined
    nextSources.wantedScreenName = standIn && pick.kind === 'screen' ? pick.name : undefined
    nextSources.wantedScreenUuid = standIn && pick.kind === 'screen' ? pick.displayUuid : undefined
    nextSources.wantedWindowId = standIn && pick.kind === 'window' ? pick.id : undefined
    nextSources.wantedWindowName = standIn && pick.kind === 'window' ? pick.name : undefined
  }

  // Plan 080 S4: an explicit Off stays off. Only a camera that was never
  // chosen (or vanished) falls back to the first available one; a vanished
  // pick stays the pick behind that stand-in (plan 213 E1).
  const cameraOff = nextSources.cameraOff === true && !nextSources.cameraId
  const cameraPick = wantedCamera(nextSources)
  const heldCamera =
    options.holdStandIns && cameraPick.standIn && !cameraOff
      ? cameras.find((device) => device.id === nextSources.cameraId)
      : undefined
  const rememberedCamera = cameraOff
    ? undefined
    : (heldCamera ?? findRememberedSource(cameraPick.id, cameraPick.name, cameras))
  const holdingCamera = options.holdStandIns && cameraPick.standIn && !cameraOff
  const disconnectedCamera =
    options.disconnectedCameraId === nextSources.cameraId &&
    nextSources.cameraId &&
    (holdingCamera || !cameraPick.standIn || !rememberedCamera)
      ? {
          id: nextSources.cameraId,
          name: nextSources.cameraName ?? 'Camera',
          kind: 'camera' as const,
          status: 'unavailable' as const
        }
      : undefined
  const selectedCamera = cameraOff
    ? undefined
    : (disconnectedCamera ??
      (holdingCamera
        ? cameras.find((device) => device.id === nextSources.cameraId)
        : (rememberedCamera ?? (options.withholdDeviceDefaults ? undefined : cameras[0]))))
  const cameraStandIn =
    !cameraOff &&
    (holdingCamera ||
      (disconnectedCamera
        ? cameraPick.standIn
        : !rememberedCamera && Boolean(cameraPick.id || cameraPick.name)))
  nextSources.cameraOff = cameraOff ? true : undefined
  nextSources.wantedCameraId = cameraStandIn ? cameraPick.id : undefined
  nextSources.wantedCameraName = cameraStandIn ? cameraPick.name : undefined
  // Migrate selections persisted onto the retired "Fallback - X" avfoundation
  // rows: drop the synthetic id when native rows exist and match the native
  // device by its unprefixed name instead of re-pinning the broken fallback.
  const nativeMicrophoneAvailable = microphones.some(
    (device) => !isAvFoundationMicrophoneId(device.id)
  )
  const rememberedMicrophoneId =
    nativeMicrophoneAvailable && isAvFoundationMicrophoneId(nextSources.microphoneId)
      ? undefined
      : nextSources.microphoneId
  // Plan 0027: an explicit None stays None, like camera Off above.
  const microphoneOff = nextSources.microphoneOff === true && !nextSources.microphoneId
  const selectedMicrophone = microphoneOff
    ? undefined
    : (findRememberedSource(
        rememberedMicrophoneId,
        nativeMicrophoneNameFor(nextSources.microphoneName),
        microphones
      ) ?? (options.withholdDeviceDefaults ? undefined : microphones[0]))
  nextSources.microphoneOff = microphoneOff ? true : undefined

  const cameraIdentity = sourceIdentityFor(selectedCamera)
  nextSources.cameraId = cameraIdentity.id
  nextSources.cameraName = cameraIdentity.name
  const microphoneIdentity = sourceIdentityFor(selectedMicrophone)
  nextSources.microphoneId = microphoneIdentity.id
  nextSources.microphoneName = microphoneIdentity.name

  return nextSources
}

/**
 * Layout commands revalidate at dispatch time because the device snapshot and
 * React config update on separate ticks. Without this final pass, a persisted
 * pre-DXGI Windows id can reach the backend after discovery already supplied a
 * valid replacement, triggering the native-compositor source blocker.
 */
export function reconcileSourceSelectionForLayoutTransaction(
  sources: SourceSelection,
  devices: Device[],
  options: ReconcileSourceSelectionOptions = {}
): SourceSelection {
  return reconcileSourceSelection(sources, devices, options)
}

type WantedSource = {
  kind: 'screen' | 'window' | 'camera'
  id?: string
  name?: string
  /** A display pick's UUID (plan 213 F1). */
  displayUuid?: string
  /** A stand-in is in use (or nothing is) for this pick. */
  standIn: boolean
}

/** The capture pick: the one a stand-in holds for, else the one in use. */
function wantedCapture(sources: SourceSelection): WantedSource {
  if (sources.wantedWindowId || sources.wantedWindowName) {
    return {
      kind: 'window',
      id: sources.wantedWindowId,
      name: sources.wantedWindowName,
      standIn: true
    }
  }
  if (sources.wantedScreenId || sources.wantedScreenName) {
    return {
      kind: 'screen',
      id: sources.wantedScreenId,
      name: sources.wantedScreenName,
      displayUuid: sources.wantedScreenUuid,
      standIn: true
    }
  }
  if (sources.windowId) {
    return { kind: 'window', id: sources.windowId, name: sources.windowName, standIn: false }
  }
  return {
    kind: 'screen',
    id: sources.screenId,
    name: sources.screenName,
    // A UUID left over without its display's id or name is no pick.
    displayUuid: sources.screenId || sources.screenName ? sources.screenUuid : undefined,
    standIn: false
  }
}

function wantedCamera(sources: SourceSelection): WantedSource {
  return sources.wantedCameraId || sources.wantedCameraName
    ? { kind: 'camera', id: sources.wantedCameraId, name: sources.wantedCameraName, standIn: true }
    : { kind: 'camera', id: sources.cameraId, name: sources.cameraName, standIn: false }
}

/**
 * The selection as the user chose it: every stand-in folded back to its pick,
 * with no `wanted*` field left (plan 213 E1). What persists, and what a saved
 * scene holds.
 */
export function wantedSourceSelection(sources: SourceSelection): SourceSelection {
  const {
    wantedScreenId: _screenId,
    wantedScreenName: _screenName,
    wantedScreenUuid: _screenUuid,
    wantedWindowId: _windowId,
    wantedWindowName: _windowName,
    wantedCameraId: _cameraId,
    wantedCameraName: _cameraName,
    ...next
  } = sources
  const capture = wantedCapture(sources)
  if (capture.standIn) {
    next.screenId = capture.kind === 'screen' ? capture.id : undefined
    next.screenName = capture.kind === 'screen' ? capture.name : undefined
    next.screenUuid = capture.kind === 'screen' ? capture.displayUuid : undefined
    next.windowId = capture.kind === 'window' ? capture.id : undefined
    next.windowName = capture.kind === 'window' ? capture.name : undefined
  }
  const camera = wantedCamera(sources)
  if (camera.standIn) {
    next.cameraId = camera.id
    next.cameraName = camera.name
  }
  return next
}

/** What the Sources page and the inspector say about a stand-in (plan 213 E1). */
export interface SourceStandIn {
  kind: 'screen' | 'window' | 'camera'
  /** The pick's name, if it was ever known. */
  wantedName?: string
  /** The stand-in's name; absent when nothing stands in (the slot is empty). */
  usingName?: string
  available?: boolean
  /**
   * The pick is an old Windows screen ID that more than one monitor could mean:
   * only the streamer can say which.
   */
  pickAgain?: boolean
}

export function sourceStandIn(
  sources: SourceSelection,
  sourceKind: 'capture' | 'camera',
  devices: Device[] = []
): SourceStandIn | undefined {
  const pick = sourceKind === 'camera' ? wantedCamera(sources) : wantedCapture(sources)
  if (!pick.standIn) return undefined
  const usingName =
    sourceKind === 'camera' ? sources.cameraName : (sources.screenName ?? sources.windowName)
  const available = Boolean(
    findRememberedSource(
      pick.id,
      pick.name,
      devices.filter((device) => device.kind === pick.kind && device.status === 'available'),
      pick.displayUuid
    )
  )
  return {
    kind: pick.kind,
    wantedName: pick.name,
    usingName,
    available,
    ...(!available && isOldWindowsScreenSourceId(pick.id) ? { pickAgain: true } : {})
  }
}

export const WINDOWS_SCREEN_GONE = "Your screen isn't connected. Reconnect it or choose another."

export const PICK_SCREEN_AGAIN =
  "Choose your screen again. Videorc can't tell which one you used before."

export function sourceSelectionChangeEvents(
  previous: SourceSelection,
  next: SourceSelection
): AutomaticSourceFallbackEvent[] {
  // Plan 213 F1: the same display under a new id is no change to report.
  const sameDisplay =
    !previous.windowId &&
    !next.windowId &&
    Boolean(previous.screenUuid) &&
    previous.screenUuid === next.screenUuid
  const events = [
    sameDisplay
      ? undefined
      : sourceChangeEvent(
          'capture',
          previous.windowId ?? previous.screenId,
          previous.windowName ?? previous.screenName,
          next.windowId ?? next.screenId,
          next.windowName ?? next.screenName,
          previous.wantedWindowId ?? previous.wantedScreenId
        ),
    sourceChangeEvent(
      'camera',
      previous.cameraId,
      previous.cameraName,
      next.cameraId,
      next.cameraName,
      previous.wantedCameraId
    ),
    sourceChangeEvent(
      'microphone',
      previous.microphoneId,
      previous.microphoneName,
      next.microphoneId,
      next.microphoneName,
      undefined
    )
  ]
  return events.filter((event): event is AutomaticSourceFallbackEvent => Boolean(event))
}

function sourceChangeEvent(
  sourceKind: AutomaticSourceFallbackSourceKind,
  previousId: string | undefined,
  previousName: string | undefined,
  nextId: string | undefined,
  nextName: string | undefined,
  wantedId: string | undefined
): AutomaticSourceFallbackEvent | undefined {
  if (!previousId && !previousName) {
    return undefined
  }
  // The same device under a new name (a window's title, a display's size,
  // plan 213 F1) is no fallback.
  if (previousId === nextId && (previousId || previousName === nextName)) {
    return undefined
  }

  const event = {
    kind: 'automatic-source-fallback' as const,
    sourceKind,
    previousId,
    previousName,
    nextId,
    nextName
  }
  if (!nextId && !nextName) {
    return { ...event, reason: 'unavailable-cleared' }
  }
  // Plan 213 E1: the pick behind the stand-in is back and in use again.
  if (wantedId && nextId === wantedId) {
    return { ...event, reason: 'wanted-restored' }
  }

  if (previousName && previousName === nextName && previousId !== nextId) {
    return { ...event, reason: 'restored-by-name' }
  }
  return { ...event, reason: 'unavailable-selected' }
}

export function clampNumber(value: unknown, fallback: number, min: number, max: number): number {
  const parsed = Number(value)
  if (!Number.isFinite(parsed)) {
    return fallback
  }

  return Math.min(max, Math.max(min, Math.round(parsed)))
}
