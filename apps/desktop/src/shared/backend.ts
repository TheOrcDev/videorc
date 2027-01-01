import type { RoomCameraFixtureAction, RoomCameraResources } from './room-camera'
import type {
  RoomProgramCameraFrame,
  RoomProgramCameraResources,
  RoomProgramCameraSendOutcome
} from './room-program-camera'
import type { RoomFrameCommand, RoomFrameReply, RoomFrameResources } from './room-frame'
import type { ManagedOutputProfile } from './cloud-output-profile'
import type { RoomSystemAudioCommand, RoomSystemAudioFrame } from './room-system-audio'
import type { RoomMicrophoneApi } from './room-microphone'
import type { RoomPcmCommand, RoomPcmFrame, RoomPcmResources } from './room-pcm'
import type { ChatDelivery, ChatDeliveryBoundary } from './chat-delivery'
import type { LiveDashboardState } from './live-dashboard'
import type { GlobalShortcutAction } from './global-shortcuts'
import type { BackgroundImportResult } from './background-import'
import type { LiveBackgroundId, LiveBackgroundMotion } from './live-background-ids'
import type { TwitchGifMode } from './chat-gif'
import type { WindowGround } from './window-ground'
import type {
  BuddyAvatar,
  BuddyMotionSettings,
  BuddyPetImportResult,
  BuddyReactionTable
} from './buddy-pet'
import type { BuddyLibraryId } from './buddy-library'
import type { StreamPlatform } from './stream-platforms'
export type { BackgroundImportResult } from './background-import'
export type { TwitchGifMode } from './chat-gif'

export interface BackendConnection {
  host: string
  port: number
  token: string
  pid?: number
  parentPid?: number
}

/** Non-secret identity for a backend whose capture state predates a permission grant. */
export interface BackendRestartBoundary {
  port: number
  pid?: number
}

export interface MediaAccessResult {
  granted: boolean
  restarted: boolean
  /** Backend whose capture state predates this grant. */
  staleBackend?: BackendRestartBoundary
}

export interface BackendHealth {
  status: string
  version: string
  platform: string
  ffmpeg: ToolStatus
  databasePath: string
  secretStoreBackend: string
}

export interface ToolStatus {
  path: string
  available: boolean
  version?: string
  message?: string
}

export interface SupportBundleRedactionSummary {
  secretValues: number
  databasePaths: number
  mediaPaths: number
  homePaths: number
  urlCredentials: number
  aiArtifactBodies: number
}

export interface SupportBundleExportResult {
  path: string
  includedSections: string[]
  redactionSummary: SupportBundleRedactionSummary
}

export interface SupportBundleExportParams {
  ffmpegPath?: string
  appVersion?: string
  rendererDiagnostics?: RendererDiagnosticsSnapshot
}

export type FeatureId =
  | 'local-recording'
  | 'livestreaming'
  | 'multistreaming'
  | 'cloud-ai'
  | 'noise-cleanup'
  | 'live-cohost'
export type EntitlementState = 'enabled' | 'disabled' | 'developer-override'
export type EntitlementTier = 'basic' | 'premium' | 'developer'
/**
 * The paid plan behind the Premium tier (plan 185 D2). Max keeps
 * `tier: 'premium'` everywhere and says `plan: 'max'` beside it, so an older
 * app or a rollback keeps every Max user at least Premium. Never a tier value.
 */
export type EntitlementPlan = 'premium' | 'max'
export type EntitlementSource =
  | 'local-default'
  | 'env-override'
  | 'creem'
  | 'manual'
  | 'signed-cache'
  | 'future-license'

export interface EntitlementCapability {
  featureId: FeatureId
  state: EntitlementState
  reason?: string
}

export interface RecordingEntitlementLimits {
  maxWidth: number
  maxHeight: number
  maxFps: number
  maxBitrateKbps?: number
}

export interface StreamingEntitlementLimits {
  maxWidth: number
  maxHeight: number
  maxFps: number
  maxBitrateKbps: number
  /** Total enabled destinations across both orientation legs (one shared cap). */
  maxDestinations: number
}

export interface EntitlementLimits {
  recording: RecordingEntitlementLimits
  streaming: StreamingEntitlementLimits
}

export interface EntitlementsSnapshot {
  schemaVersion: number
  tier: EntitlementTier
  /** Plan 185 D2: `premium` or `max` while the account is Premium; absent otherwise. */
  plan?: EntitlementPlan
  source: EntitlementSource
  capabilities: EntitlementCapability[]
  limits: EntitlementLimits
  checkedAt?: string
  expiresAt?: string
}

export type NoiseCleanupJobStatus =
  | 'queued'
  | 'processing'
  | 'validating'
  | 'completed'
  | 'failed'
  | 'cancelled'
export type NoiseCleanupPreset = 'speech-v1'

/** Durable backend-owned cleanup state. The renderer never infers completion
 * from a local process or row lifetime. */
export interface NoiseCleanupJob {
  id: string
  sourceSessionId: string
  status: NoiseCleanupJobStatus
  progressPercent: number
  preset: NoiseCleanupPreset
  outputSessionId?: string
  outputPath?: string
  errorCode?: string
  errorMessage?: string
  createdAt: string
  updatedAt: string
}

// --- Clean cut (plan 119 S12a/S12b) -----------------------------------------
// Mirrors the Rust `CleanCut*` types in `protocol.rs`. The closed schemas in
// `backend-rpc-contract.ts` validate every one of these shapes.

export type CleanCutMode = 'clean' | 'condensed'

/** `queued → transcribing → analyzing → ready` here; `ready → rendering →
 * validating → completed` once rendering (S13) lands. `failed` and `cancelled`
 * are final; starting again on the same recording resumes the transcript. */
export type CleanCutJobState =
  | 'queued'
  | 'transcribing'
  | 'analyzing'
  | 'ready'
  | 'rendering'
  | 'validating'
  | 'completed'
  | 'failed'
  | 'cancelled'

export type CleanCutRemovalKind =
  | 'head'
  | 'tail'
  | 'silence'
  | 'gap'
  | 'filler'
  | 'retake'
  | 'false_start'
  | 'condensed'
  | 'manual'

export interface CleanCutKindStat {
  kind: CleanCutRemovalKind
  count: number
  ms: number
}

/** The part of the cut list that rides on every job snapshot. */
export interface CleanCutEdlSummary {
  durationMs: number
  keptMs: number
  removalCount: number
  byKind: CleanCutKindStat[]
}

/** Durable backend-owned Clean cut state; also the `cleanCut.status` event. */
export interface CleanCutJob {
  id: string
  sourceSessionId: string
  mode: CleanCutMode
  state: CleanCutJobState
  /** Free-form: `extract-audio`, `probe`, `upload`, `stitch`, `analyze`, `cut-list`. */
  step?: string
  /** 0..1 across the whole job. */
  progress: number
  edlRevision: number
  edlSummary?: CleanCutEdlSummary
  /** `<Artifacts>/<sessionId>/clean-cut/transcript.words.json` once stitched. */
  transcriptPath?: string
  outputSessionId?: string
  errorCode?: string
  errorMessage?: string
  createdAt: string
  updatedAt: string
}

/** The source frame grid as `num/den` frames per second. */
export interface CleanCutFrameRate {
  num: number
  den: number
}

export interface CleanCutSourceIdentity {
  path: string
  sizeBytes: number
  modifiedUnixMs?: number
}

export interface CleanCutRemoval {
  id: string
  startMs: number
  endMs: number
  /** Exact frame indices on the source grid; `endFrame` is exclusive. */
  startFrame: number
  endFrame: number
  kind: CleanCutRemovalKind
  reason: string
  confidence?: number
  enabled: boolean
}

export interface CleanCutEdlStats {
  byKind: CleanCutKindStat[]
  keptMs: number
}

/** The cut list, version 1. */
export interface CleanCutEdl {
  version: 1
  sourceIdentity: CleanCutSourceIdentity
  frameRate: CleanCutFrameRate
  durationMs: number
  removals: CleanCutRemoval[]
  stats: CleanCutEdlStats
}

/** One kept range of a Condensed selection, in recording time (S13/S19). */
export interface CleanCutCondensedKeep {
  startMs: number
  endMs: number
  title: string
}

export interface CleanCutJobDetail {
  job: CleanCutJob
  edl?: CleanCutEdl
  /** Condensed jobs only, once the analysis answered; omitted when empty. */
  condensedKeeps?: CleanCutCondensedKeep[]
}

/** `cleanCut.get`: the newest job per mode for one source session. */
export interface CleanCutGetResult {
  sessionId: string
  jobs: CleanCutJobDetail[]
}

export interface CleanCutStartParams {
  sessionId: string
  mode: CleanCutMode
  /** The Cloud AI consent the renderer holds; `false` is refused. */
  consentToUploadAudio: boolean
  /** Condensed only: 120..3600 seconds, default 900. */
  targetDurationSeconds?: number
}

export interface CleanCutRemovalToggle {
  id: string
  enabled: boolean
}

export interface CleanCutManualRange {
  startMs: number
  endMs: number
}

/** `cleanCut.updateEdl`: optimistic on `revision`; toggles flip `enabled`,
 * `addManual` adds frame-snapped manual removals, `removeManual` deletes
 * manual removals by id. */
export interface CleanCutUpdateEdlParams {
  jobId: string
  revision: number
  removals?: CleanCutRemovalToggle[]
  addManual?: CleanCutManualRange[]
  removeManual?: string[]
}

/** `cleanCut.render` and `cleanCut.transcript` params (S13). */
export interface CleanCutJobParams {
  jobId: string
}

/** One word of `cleanCut.transcript`; `filler` is present only when true. */
export interface CleanCutTranscriptWord {
  text: string
  startMs: number
  endMs: number
  filler?: true
}

/** One sentence of `cleanCut.transcript`: the analysis job's segment ids. */
export interface CleanCutTranscriptSegment {
  id: string
  startMs: number
  endMs: number
}

/** `cleanCut.transcript`: the stitched words and sentence segments of a job. */
export interface CleanCutTranscript {
  jobId: string
  language: string | null
  words: CleanCutTranscriptWord[]
  segments: CleanCutTranscriptSegment[]
}

export type VideorcAccountStatus = 'signed-out' | 'signed-in'

// The desktop's Videorc PRODUCT account (mirrors the Rust VideorcAccountSnapshot).
// Not a YouTube/Twitch/X platform account; signed-out until real web auth + token
// storage populate it.
export interface VideorcAccountSnapshot {
  status: VideorcAccountStatus
  username?: string
  displayName?: string
  email?: string
  /** Account avatar (web-uploaded or Google) — load via the avatar cache. */
  avatarUrl?: string
}

/** Main defers product-account maintenance while capture is active. Deferral is
 * an expected answer, not a failure: the caller keeps its current snapshot. */
export type VideorcAccountRefreshResult =
  | { outcome: 'refreshed'; snapshot: VideorcAccountSnapshot }
  | { outcome: 'deferred' }

/** Why the desktop's Videorc account changed (plan 215 A5). */
export type AccountChangeReason = 'signed-in' | 'signed-out' | 'session-expired'

/** The `account.changed` event (plan 215 A5): the account as the backend now
 * holds it, and why it changed. `session-expired` means the server refused
 * the stored session and the desktop signed itself out. */
export interface AccountChangedEvent {
  account: VideorcAccountSnapshot
  reason: AccountChangeReason
}

export type DeviceKind = 'screen' | 'window' | 'camera' | 'microphone' | 'system-audio'
export type DeviceStatus = 'available' | 'unavailable' | 'permission-required'

export interface DeviceApp {
  bundleId: string
  name: string
  pid: number
}

export interface ResolveAppWindowParams {
  bundleId: string
  preferWindowId?: string
  minWidth?: number
  minHeight?: number
}

export type ResolveAppWindowResult =
  | { ok: true; windowId: string; title: string; width: number; height: number }
  | { ok: false; reason: 'not-running' | 'no-window' | 'minimized' }

/** Plan 210 S4: Add scene…'s picker asks for these only while it is open. */
export interface AppPreviewsParams {
  /** The widest picture to return, in pixels. */
  maxWidth?: number
}

/** One running app with a normal window, and a small picture of its front window. */
export interface AppPreview {
  bundleId: string
  name: string
  pid: number
  windowCount: number
  frontWindowId?: string
  frontWindowTitle?: string
  /** `data:image/jpeg;base64,…`; absent below macOS 14. */
  picture?: string
  width?: number
  height?: number
}

export interface AppPreviewsResult {
  apps: AppPreview[]
}

/** Plan 231 S5: a still of a scene's own screen, independent of the program. */
export type ScenePictureTarget =
  | { kind: 'app'; bundleId: string }
  | { kind: 'window'; windowId: string }
  | { kind: 'display'; screenId: string }

export interface ScenePicturesParams {
  targets: ScenePictureTarget[]
  /** Defaults to 240 pixels. */
  maxWidth?: number
}

export type ScenePicture = { target: ScenePictureTarget } & (
  | { jpegBase64: string }
  | { unavailable: 'hidden' | 'unsupported' | 'source-unavailable' | 'screenshot-unavailable' }
)

export interface ScenePicturesResult {
  pictures: ScenePicture[]
  elapsedMs: number
  hidden?: true
  unsupported?: true
}

export interface Device {
  app?: DeviceApp
  windowTitle?: string
  /**
   * A display's UUID (plan 213 F1), the identity that survives a reconnect;
   * macOS can hand the same display a new id.
   */
  displayUuid?: string
  /**
   * Plan 279 M1: a camera's other stable id (`~<hash>` / `by-path` when alone,
   * or the legacy id it previously held in this run when a twin plugged in).
   */
  alternateId?: string
  id: string
  name: string
  kind: DeviceKind
  status: DeviceStatus
  detail?: string
  width?: number
  height?: number
  /** Plan 263 R3: cameras only, the computer's built-in camera. */
  builtin?: boolean
  /**
   * Windows displays only: the one monitor this computer ever had, so a screen
   * ID saved before 0.39.14 (by position) can only mean this one.
   */
  onlyKnownDisplay?: boolean
}

export interface DeviceList {
  devices: Device[]
  warnings: string[]
}

export type RecordingState = 'idle' | 'starting' | 'recording' | 'streaming' | 'stopping' | 'failed'

export interface RecordingStatus {
  state: RecordingState
  sessionId?: string
  outputPath?: string
  streamUrl?: string
  startedAt?: string
  audioTracks?: AudioTrack[]
  pipeline?: RecordingPipelineStatus
  durationMs?: number
  message?: string
  /**
   * The session exists only for the replay buffer (plan 181): no file, no
   * stream, no Library row. No surface calls it "Recording" or "On air", and
   * Record or Go Live hand over to a real session. Absent otherwise.
   */
  replayOnly?: boolean
  /**
   * Plan 215 D1: whether a scene edit (a source's position, size or crop)
   * committed now reaches this session's picture. True on every compositor
   * path; false on the legacy FFmpeg graph, where the backend refuses the
   * edit (`scene-edit-refused`) and the Scene page keeps its lock. Absent
   * while nothing runs.
   */
  acceptsLiveSceneEdits?: boolean
}

export type AutomaticSourceFallbackSourceKind = 'capture' | 'camera' | 'microphone'
export type AutomaticSourceFallbackReason =
  | 'unavailable-selected'
  | 'unavailable-cleared'
  | 'restored-by-name'
  /** The pick behind a stand-in is connected again and in use (plan 213 E1). */
  | 'wanted-restored'

export interface AutomaticSourceFallbackEvent {
  kind: 'automatic-source-fallback'
  sourceKind: AutomaticSourceFallbackSourceKind
  reason: AutomaticSourceFallbackReason
  previousId?: string
  previousName?: string
  nextId?: string
  nextName?: string
  sessionState?: RecordingState
  occurredAt?: string
}

export interface CameraSelectionDiagnostics {
  wantedCameraId?: string
  wantedCameraName?: string
  usedCameraId?: string
  deviceUniqueId?: string
  state: PreviewCameraState
}

/**
 * Plan 216 A5: one user-facing error the renderer showed, so the support
 * bundle explains the last toast. The backend redacts `raw` with the rest of
 * the bundle (paths, URLs, secrets).
 */
export interface RendererUserErrorRecord {
  /** When it was shown, ISO 8601. */
  at: string
  /** The verb the streamer asked for ("switch") and its object ("the scene"). */
  action?: string
  object?: string
  /** The backend's error code, when the error carried one. */
  code?: string
  /** How the copy read it: a known cause, Videorc offline, or unknown. */
  kind: 'offline' | 'known' | 'canceled' | 'unknown'
  /** The toast title the streamer read. */
  title: string
  /** The raw text behind it. */
  raw: string
}

export interface RendererDiagnosticsSnapshot {
  cameraSelection?: CameraSelectionDiagnostics
  automaticSourceFallbacks: AutomaticSourceFallbackEvent[]
  nativePreviewSurfaceStatus?: PreviewSurfaceStatus
  runtimeInfo?: RuntimeInfo
  /** Plan 214 E3: Videorc Camera's line. */
  virtualCamera?: VirtualCameraBundleLine
  /** Plan 216 A5: the newest user-facing errors, oldest first. */
  recentUserErrors?: RendererUserErrorRecord[]
}

export type AudioTrackSource = 'microphone' | 'test-tone' | 'system-audio'

export type RecordingContainer = 'none' | 'mkv' | 'flv' | 'tee'
export type RecordingFinalizationState = 'none' | 'finalizing' | 'finalized' | 'failed'
export type RecordingPipelineStage =
  | 'capture'
  | 'render'
  | 'video-encoder'
  | 'audio-encoder'
  | 'muxer'
export type RecordingPipelineStageState =
  | 'pending'
  | 'starting'
  | 'running'
  | 'finalizing'
  | 'finished'
  | 'failed'
  | 'skipped'

export interface RecordingPipelineStatus {
  container: RecordingContainer
  finalization: RecordingFinalizationState
  stages: RecordingPipelineStageStatus[]
}

export interface RecordingPipelineStageStatus {
  stage: RecordingPipelineStage
  state: RecordingPipelineStageState
  detail?: string
}

export interface AudioTrack {
  id: string
  label: string
  source: AudioTrackSource
  /** Sources currently summed into this one mixed track (plan 069). Absent
   * for a track that carries only its `source`. */
  mixSources?: AudioTrackSource[]
}

export interface BackendLogEvent {
  level: 'info' | 'warn' | 'error' | string
  message: string
  timestamp: string
}

// F-014 supervisor lifecycle: emitted by main when the backend process dies
// and the supervisor restarts it (or gives up).
// Settings output-directory validation (ST2).
export interface DirectoryFacts {
  exists: boolean
  writable: boolean
  freeBytes: number | null
}

export type ResourceCapabilityKind =
  | 'input-file'
  /** Plan 232: a folder picked to import (an HTML overlay). */
  | 'input-directory'
  | 'output-directory'
  | 'open-path'
  | 'reveal-path'
  | 'trash-path'
  | 'background-asset'

export interface ResourceSelection {
  capabilityId: string
  kind: ResourceCapabilityKind
  displayName: string
  directoryHandleId?: string
}

export interface BackendLifecycleEvent {
  state: 'running' | 'restarting' | 'failed' | 'lost'
  code?: number | null
  signal?: string | null
  attempt?: number
  delayMs?: number
}

export interface ClientCommand<TParams = unknown> {
  id: string
  method: string
  params?: TParams
}

export interface ServerResponse<TPayload = unknown> {
  id: string
  ok: boolean
  payload?: TPayload
  error?: {
    code: string
    message: string
  }
}

export interface ServerEvent<TPayload = unknown> {
  event: string
  payload: TPayload
}

/** One socket fell behind the bounded event channel and must refresh authoritative state. */
export interface EventsLaggedPayload {
  skipped: number
  occurredAt: string
}

export interface StartRecordingParams {
  outputDirectory?: string
  ffmpegPath?: string
}

export interface SourceSelection {
  screenId?: string
  screenName?: string
  /**
   * The chosen display's UUID (plan 213 F1). The choice resolves by it
   * first, then by id, then by name, so a display macOS gave a new id is
   * still the same choice. Renderer intent only: the backend ignores it.
   */
  screenUuid?: string
  windowId?: string
  windowName?: string
  /**
   * The user chose no screen or window (release test 146, plan 0002), the
   * capture twin of `cameraOff`: without it None reads as "never chosen" and
   * any scene click or device refresh selects the first screen again, which on
   * Linux asks the compositor for a share. Renderer intent only: the backend
   * ignores it. Meaningless once a `screenId` or `windowId` is set, and
   * reconcile drops it then.
   */
  captureOff?: boolean
  cameraId?: string
  cameraName?: string
  /**
   * The user chose no camera (plan 080 S4). Without it an empty camera slot
   * reads as "never chosen", and device reconcile fills in the first camera.
   * Renderer intent only: the backend ignores it. Meaningless once a
   * `cameraId` is set, and reconcile drops it then.
   */
  cameraOff?: boolean
  /**
   * The pick behind a stand-in (plan 213 E1). When the chosen screen, window
   * or camera is not connected, reconcile uses another one for this session
   * and keeps the pick here, so the stand-in is never saved as the choice:
   * `persistableCaptureConfig` and a scene's sources fold the pick back into
   * the main fields. Absent while the pick itself is in use. Renderer intent
   * only: the backend ignores these.
   */
  wantedScreenId?: string
  wantedScreenName?: string
  wantedScreenUuid?: string
  wantedWindowId?: string
  wantedWindowName?: string
  wantedCameraId?: string
  wantedCameraName?: string
  microphoneId?: string
  microphoneName?: string
  /**
   * The user chose no microphone (plan 0027), the microphone twin of
   * `cameraOff`: without it None reads as "never chosen" and any scene click or
   * device refresh turns the first microphone back on. Renderer intent only.
   */
  microphoneOff?: boolean
  testPattern?: boolean
}

export type CameraCorner = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right'
export type CameraSize = 'small' | 'medium' | 'large'
export type CameraShape = 'rectangle' | 'rounded' | 'circle'
export type CameraAspect = 'source' | 'square' | 'portrait'
export type CameraFit = 'fit' | 'fill'
export type LayoutPreset =
  | 'screen-camera'
  | 'screen-only'
  | 'camera-only'
  | 'side-by-side'
  | 'vertical-camera-top'
  | 'vertical-camera-bottom'
  | 'vertical-split'
  | 'vertical-screen-camera'
  | 'vertical-screen-only'
  | 'vertical-camera-only'

/**
 * The Studio scene vocabularies by orientation mode, in gallery order. The
 * wire contracts (backend-rpc / electron-ipc) accept exactly their union —
 * a preset missing here is silently dropped by the main process's event
 * validation (the present pump retires), so these lists are load-bearing.
 */
export const HORIZONTAL_LAYOUT_PRESETS = [
  'screen-camera',
  'screen-only',
  'camera-only',
  'side-by-side'
] as const satisfies readonly LayoutPreset[]

export const VERTICAL_LAYOUT_PRESETS = [
  'vertical-camera-top',
  'vertical-camera-bottom',
  'vertical-split',
  'vertical-screen-camera',
  'vertical-screen-only',
  'vertical-camera-only'
] as const satisfies readonly LayoutPreset[]

export const LAYOUT_PRESET_VALUES = [
  ...HORIZONTAL_LAYOUT_PRESETS,
  ...VERTICAL_LAYOUT_PRESETS
] as const satisfies readonly LayoutPreset[]
export type CameraTransformMode = 'preset' | 'custom'
export type SideBySideSplit = '50-50' | '60-40' | '70-30'
export type VerticalScreenFraming = 'fill' | 'fit'
/** The vertical camera-only scene's camera framing (portrait camera plan); Fill by default. */
export type VerticalCameraFraming = 'fill' | 'fit'
/** The landscape screen scenes' framing (plan 213 G3); Fit by default. */
export type HorizontalScreenFraming = 'fit' | 'fill'
export type ArrangementMode = 'preset' | 'freeform'
export type SideBySideCameraSide = 'left' | 'right'

export interface CameraTransform {
  x: number
  y: number
  width: number
  height: number
}

/** A screen's crop, as fractions of its own picture (plan 213 G2). */
export interface SourceCrop {
  cropLeft: number
  cropTop: number
  cropRight: number
  cropBottom: number
}

/**
 * One source's freeform box. The screen also keeps its crop; a box with no
 * crop (and every camera, whose crop comes from zoom and pan) omits it.
 */
export interface SourceTransformOverride extends CameraTransform, Partial<SourceCrop> {}

export interface SourceVisibility {
  camera: boolean
  capture: boolean
}

export interface CameraLook {
  brightness: number
  contrast: number
  saturation: number
}

/**
 * Hide edges (plan 227 B): how much of each side of the camera, as you see
 * it, the green-screen key makes see-through. Percent of the camera frame,
 * 0–25 per side (`CAMERA_KEY_EDGE_MAX_PCT`); only while the key is on.
 */
export interface CameraKeyEdges {
  leftPct: number
  topPct: number
  rightPct: number
  bottomPct: number
}

/** The largest share of the camera one side of Hide edges may take (%). */
export const CAMERA_KEY_EDGE_MAX_PCT = 25

/**
 * Plan 258 D4/D5: what is behind the person on one camera, as one pick.
 * Never two at once: a blur, a picture or Cut out never runs with a key.
 */
export const CAMERA_BACKGROUND_MODES = [
  'off',
  'blur',
  'image',
  'video',
  'cutout',
  'green',
  'blue'
] as const
export type CameraBackgroundMode = (typeof CAMERA_BACKGROUND_MODES)[number]

/** How hard the outline between the person and what's behind them is (Edges). */
export const CAMERA_BACKGROUND_EDGES = ['soft', 'balanced', 'sharp'] as const
export type CameraBackgroundEdges = (typeof CAMERA_BACKGROUND_EDGES)[number]

/** Slight blur and Strong blur, as Blur strength (%) marks (D5). */
export const CAMERA_BACKGROUND_SLIGHT_BLUR_PCT = 30
export const CAMERA_BACKGROUND_STRONG_BLUR_PCT = 70

/**
 * The green or blue screen's tuning, kept with the camera (D4). The colour
 * is the mode (`green` or `blue`); the fields are the scene key's.
 */
export interface CameraBackgroundKey {
  similarityPct: number
  smoothnessPct: number
  spillPct: number
  /** Hide edges; omitted while every side is 0. */
  hideEdges?: CameraKeyEdges
}

/**
 * Plan 258 D3: one camera's background, kept in every scene (stored per
 * camera beside `cameraLooks`). Off keeps the tuning, so picking Blur or a
 * screen again finds it as it was.
 */
export interface CameraBackground {
  mode: CameraBackgroundMode
  /** Blur strength (%), 0–100; Slight is 30, Strong 70. */
  blurPct: number
  edges: CameraBackgroundEdges
  /** The picture or video behind you (`image`, `video`): a background asset id. */
  assetId?: string
  /** The green or blue screen's tuning (`green`, `blue`). */
  key?: CameraBackgroundKey
}

export interface LayoutSettings {
  /** Per-camera setting injected at the output boundary; omitted when neutral. */
  cameraLook?: CameraLook
  /**
   * Plan 258: the camera's background, injected at the output boundary like
   * the look; omitted while Off. Never saved into a scene.
   */
  cameraBackground?: CameraBackground
  layoutPreset: LayoutPreset
  cameraTransformMode: CameraTransformMode
  cameraTransform: CameraTransform | null
  cameraCorner: CameraCorner
  cameraSize: CameraSize
  cameraShape: CameraShape
  /** Corner radius for the 'rounded' shape, % of the box's shorter side. */
  cameraCornerRadiusPct: number
  /** Camera box aspect: source (per-shape default), square, or portrait 3:4. */
  cameraAspect: CameraAspect
  /** Green-screen chroma key for the camera layer (off by default). */
  cameraChromaKeyEnabled: boolean
  /** Key color as #RRGGBB; the UI offers green/blue presets. */
  cameraChromaKeyColor: string
  /** CbCr distance (as % of the calibrated range) that keys fully out. */
  cameraChromaKeySimilarityPct: number
  /** Ramp band above similarity over which alpha rises (%; 0 = hard edge). */
  cameraChromaKeySmoothnessPct: number
  /** Spill suppression strength (%): kills the green/blue fringe. */
  cameraChromaKeySpillPct: number
  /** Hide edges for the key (plan 227 B); omitted while every side is 0. */
  cameraChromaKeyEdges?: CameraKeyEdges
  cameraMargin: number
  cameraFit: CameraFit
  cameraMirror: boolean
  cameraZoom: number
  cameraOffsetX: number
  cameraOffsetY: number
  sideBySideSplit: SideBySideSplit
  sideBySideCameraSide: SideBySideCameraSide
  /**
   * How the SCREEN is framed in vertical-mode scenes. 'fill' is the
   * short-form law (bands filled, centre-cropped); 'fit' shows the WHOLE
   * screen: stacked scenes size the screen band to the screen and the camera
   * covers the rest. Horizontal scenes ignore it.
   */
  verticalScreenFraming: VerticalScreenFraming
  /**
   * How the CAMERA is framed in the vertical camera-only scene (portrait
   * camera plan, Slice 2): 'fit' shows the whole camera picture over the
   * scene background. Left out while 'fill' (the backend omits it too).
   * Only the GPUI app sets it; Electron keeps it so a GPUI-saved scene
   * stays valid and keeps its framing.
   */
  verticalCameraFraming?: VerticalCameraFraming
  /**
   * How the SCREEN is framed in the landscape screen scenes (Screen + camera,
   * Screen only, and Freeform over them), plan 213 G3. 'fit' (default) shows
   * the whole screen; 'fill' fills the frame and centre-crops the rest.
   * Side by side always fills; vertical scenes ignore it.
   */
  horizontalScreenFraming: HorizontalScreenFraming
  /**
   * 'preset' (default) composes the fixed layoutPreset arrangement.
   * 'freeform' composes the screen + camera base and applies
   * sourceTransformOverrides: the "arrange it yourself" mode. layoutPreset
   * stays meaningful in freeform (orientation, the scene to return to).
   */
  arrangementMode: ArrangementMode
  /**
   * Per-source transforms for freeform, keyed by the stable scene source id
   * ('source:base', 'source:camera'). Empty means the base arrangement.
   */
  sourceTransformOverrides: Record<string, SourceTransformOverride>
  /** Independent visual roles; legacy layouts show both. */
  sourceVisibility?: SourceVisibility
}

export type SceneSourceKind = 'screen' | 'window' | 'camera' | 'test-pattern'
export type SceneOutputKind = 'preview' | 'recording' | 'stream'

// Response of `scene.layout.apply_live` (live layout switching, plan slice D1/D2).
export interface LiveLayoutApplyStatus {
  applied: boolean
  mode: 'idle' | 'hot' | 'warm'
  sceneRevision: number
  scene: Scene
  message?: string
}

// Response of preview-visible scene mutation commands. The backend is the
// authority for committed scene revisions; the renderer may update UI optimistically
// but preview/compositor/native-surface sync must use this revision/status.
export interface SceneCommitStatus {
  applied: boolean
  mode: 'idle' | 'hot' | 'warm'
  sceneRevision: number
  scene: Scene
  compositorStatus: CompositorStatus
  message?: string
}

// The resolved background a scene renders: asset defaults merged with the scene's
// per-field overrides, plus the managed file the compositor reads (Assets Tab
// plan, slice A5). The renderer computes this; A6 renders it. Absent = no digital
// background, which is always valid.
export interface EffectiveSceneBackground {
  assetId: string
  managedAssetPath: string
  fit: 'fill' | 'fit' | 'stretch'
  scale: number
  offsetX: number
  offsetY: number
  blurPx: number
  dimPercent: number
  saturationPercent: number
  vignettePercent: number
  // How much of the screen the background ring occupies (0–40): stage margin
  // per side = visibilityPercent / 200. 0 keeps the recording full-canvas;
  // 20 is the classic 80% stage. Backend serde-defaults absent values to 20.
  visibilityPercent: number
  /**
   * Plan 190: the shader a live background runs. `assetId` is then the look's
   * bundled poster (`live-<id>-<look>`), which every path that can't animate
   * draws. Absent for a picture.
   */
  live?: LiveBackgroundSpec
}

export interface LiveBackgroundSpec {
  id: LiveBackgroundId
  look: string
  motion: LiveBackgroundMotion
}

/** How a live background is drawn: the shader, at half size, or its poster. */
export type LiveBackgroundRendering = 'shader' | 'half' | 'still'

/** Why a live background shows its poster (`LiveBackgroundStillReason`). */
export type LiveBackgroundStillReason =
  | 'forced'
  | 'legacy-graph'
  | 'cpu-fallback'
  | 'no-gpu'
  | 'software-gpu'
  | 'quarantined-node'
  | 'shader-compile-failed'
  | 'gpu-budget'

export interface LiveBackgroundStatus {
  id: LiveBackgroundId
  look: string
  rendering: LiveBackgroundRendering
  reason?: LiveBackgroundStillReason
  /** The live background's own render time p95 over the guard's last window. */
  p95Ms?: number
  /** A look this build doesn't know; the first look renders instead. */
  requestedLook?: string
}

export interface Scene {
  id: string
  name: string
  sources: SceneSource[]
  outputs: SceneOutput[]
  background?: EffectiveSceneBackground
}

export interface SceneSource {
  id: string
  name: string
  kind: SceneSourceKind
  deviceId?: string
  transform: SceneTransform
  defaultTransform: SceneTransform
  visible: boolean
  locked: boolean
}

export interface SceneTransform {
  x: number
  y: number
  width: number
  height: number
  cropLeft: number
  cropTop: number
  cropRight: number
  cropBottom: number
}

export interface SceneTransformPatch {
  x?: number
  y?: number
  width?: number
  height?: number
  cropLeft?: number
  cropTop?: number
  cropRight?: number
  cropBottom?: number
}

export interface SceneOutput {
  id: string
  kind: SceneOutputKind
  width: number
  height: number
  fps: number
}

export interface SceneConfigParams {
  sources: SourceSelection
  layout: LayoutSettings
  video?: VideoSettings
  background?: EffectiveSceneBackground
  protectedOverlayWindowIds?: number[]
  /** Scene-motion duration (ms) for this commit; absent/0 = instant switch. */
  transitionMs?: number
}

export interface SceneTransformUpdateParams {
  sourceId: string
  transform: SceneTransformPatch
  /** Omitted retains legacy snapping; precision editors commit their displayed geometry. */
  snap?: 'none' | 'legacy'
}

/** Resize handle ids of the Scene editor's selection frame (mirrors `StageHandleId`). */
export type EditorHandleId = 'n' | 's' | 'e' | 'w' | 'ne' | 'nw' | 'se' | 'sw'

/** A snap guide across the whole canvas; `position` is a canvas fraction (0..1). */
export interface EditorGuide {
  axis: 'x' | 'y'
  position: number
}

/**
 * Selection chrome the compositor draws over the preview during a Scene
 * editor drag (plan 058): frame, handles and snap guides in normalized canvas
 * coordinates. `slotCssWidth` = the on-screen width of the canvas slot in CSS
 * pixels; the compositor sizes the chrome from it and the frame it actually
 * draws into, so line thickness stays constant on screen at every run size.
 * `scale` (output pixels per CSS pixel as the renderer estimated it) is the
 * fallback when `slotCssWidth` is absent.
 */
export interface EditorChrome {
  selected: CameraTransform
  handles: boolean
  activeHandle?: EditorHandleId
  guides: EditorGuide[]
  scale: number
  slotCssWidth?: number
}

/**
 * One frame of a live drag: the ghost rect plus the chrome to draw. Never
 * committed. Without `transform` the draft is chrome-only: the idle
 * selection's frame and handles over the committed picture.
 */
export interface SceneEditorDraftParams {
  sourceId: string
  transform?: CameraTransform
  /** An ⌥-drag crop's live crop (plan 213 G2); absent keeps the committed crop. */
  crop?: SourceCrop
  chrome: EditorChrome
}

/** The draft the compositor is currently applying (`CompositorStatus.editorDraft`). */
export interface SceneEditorDraftStatus {
  sourceId: string
  /** Absent for a chrome-only draft (the idle selection). */
  transform?: CameraTransform
  /** Scene revision whose install ends the draft; absent until the commit stamps it. */
  releaseAtRevision?: number
}

/** Result of `scene.editor.draft.set` / `scene.editor.draft.clear`. */
export interface SceneEditorDraftAck {
  /** Whether a draft is live after the call. */
  active: boolean
  editorDraft?: SceneEditorDraftStatus
}

export interface SceneSourceParams {
  sourceId: string
}

export interface SceneSourceVisibilityParams {
  sourceId: string
  visible: boolean
}

export interface SceneSourceOrderParams {
  sourceIds: string[]
}

export interface SceneSourceNudgeParams {
  sourceId: string
  directionX: number
  directionY: number
  large?: boolean
}

// --- LS1: active-session scene revision model ---
// Mirrors crates/videorc-backend/src/live_scene.rs. The model owns the revision +
// event contract only; a committed revision does not reach the live FFmpeg output
// until the live render consumer (LS2+) is wired.

export type ApplyMode = 'hot' | 'warm' | 'cold'

export type MutationKind =
  | 'layout.set_preset'
  | 'layout.patch'
  | 'source.transform.patch'
  | 'source.visibility.set'
  | 'source.order.set'
  | 'source.device.switch'
  | 'audio.mic.patch'
  | 'output.resolution.patch'
  | 'output.fps.patch'
  | 'output.bitrate.patch'

export type LiveEditStatus = 'started' | 'applied' | 'failed' | 'reverted'

export type SourceRuntimePhase =
  | 'idle'
  | 'starting'
  | 'live'
  | 'reconnecting'
  | 'failed'
  | 'permission-needed'

export type SessionMode = 'idle' | 'recording' | 'streaming' | 'recording-streaming'

export interface SceneMutation {
  id: string
  expectedRevision: number
  kind: MutationKind
  /** The renderer's optimistic guess. Advisory — the backend reclassifies. */
  applyMode?: ApplyMode
  payload?: unknown
  createdAt: string
}

export interface LiveEditEvent {
  id: string
  sessionId: string
  mutationId: string
  revisionBefore: number
  revisionAfter?: number
  applyMode: ApplyMode
  status: LiveEditStatus
  message?: string
  timestamp: string
}

export interface SourceRuntimeState {
  sourceId: string
  deviceId?: string
  state: SourceRuntimePhase
  message?: string
  lastFrameAt?: string
}

export interface ActiveSceneState {
  sessionId: string
  sceneId: string
  revision: number
  layout: LayoutSettings
  sources: SceneSource[]
  outputs: SceneOutputKind[]
  mode: SessionMode
  updatedAt: string
}

export type RtmpPreset = 'youtube' | 'twitch' | 'kick' | 'x' | 'custom'
export type VideoPreset =
  | 'tutorial-540p30'
  | 'tutorial-720p30'
  | 'tutorial-1080p30'
  | 'tutorial-1440p30'
  | 'record-4k30'
  | 'record-4k60-experimental'
  | 'stream-safe-1080p30'
  | 'stream-safe-1080p60'
  | 'stream-youtube-1080p30'
  | 'stream-youtube-1080p60'
  | 'stream-youtube-4k30'
  | 'stream-1080p60'
  | 'vertical-1080x1920'
  | 'custom'

export interface VideoSettings {
  preset: VideoPreset
  width: number
  height: number
  fps: number
  bitrateKbps: number
}

export interface RtmpSettings {
  preset: RtmpPreset
  serverUrl: string
  streamKey: string
}

// Multi-platform streaming (per-target) model. Session start consumes it
// (recording.rs reads params.streaming for the per-target fan-out); the legacy
// single-RTMP fields remain only as the no-settings fallback.
export type { StreamPlatform }
/**
 * Which composed leg a destination consumes in a dual-orientation session.
 * Explicit per-target property — never inferred from resolution equality.
 * Absent means horizontal (legacy migration).
 */
export type StreamOutputOrientation = 'horizontal' | 'vertical'
export type StreamUrlMode = 'server-and-key' | 'full-url'
export type StreamAuthMode = 'manual-rtmp' | 'oauth'
export type StreamPrivacy = 'public' | 'unlisted' | 'private'
export type PlatformAccountStatus = 'connected' | 'needs-reconnect' | 'disconnected'
export type PlatformAccountValidationState = 'valid' | 'refreshed' | 'needs-reconnect' | 'missing'
export type StreamTargetState =
  | 'not-configured'
  | 'ready'
  | 'connecting'
  | 'live'
  | 'warning'
  // Plan 161: a live leg lost its connection and is being retried.
  | 'reconnecting'
  | 'failed'
  | 'stopped'

export interface StreamTargetStatus {
  state: StreamTargetState
  message?: string
  redactedUrl?: string
  lastError?: string
  droppedFrames?: number
  bitrateKbps?: number
}

export interface StreamTargetSettings {
  id: string
  platform: StreamPlatform
  label: string
  enabled: boolean
  serverUrl: string
  urlMode?: StreamUrlMode
  // Raw only while a manual key is being edited or loaded from legacy config.
  // Saved OAuth/manual keys use streamKeySecretRef plus streamKeyPresent.
  streamKey: string
  streamKeySecretRef?: string
  streamKeyPresent: boolean
  // Masked tail ("••••1234") of the saved key so the UI can say WHICH key is
  // stored; hydrated from the backend, never the secret itself.
  streamKeyHint?: string
  // A replaced or cleared key is archived per target; restorable in one click.
  previousStreamKeyPresent?: boolean
  previousStreamKeyHint?: string
  authMode: StreamAuthMode
  accountId?: string
  accountLabel?: string
  scheduledEventId?: string
  scheduledAttemptId?: string
  scheduledEventTitle?: string
  scheduledStartUtc?: string
  scheduledPrivacy?: StreamPrivacy
  platformBroadcastId?: string
  platformStreamId?: string
  outputPreset?: VideoPreset
  outputBitrateKbps?: number
  /** Dual-orientation leg binding; absent = horizontal (legacy migration). */
  outputOrientation?: StreamOutputOrientation
  status?: StreamTargetStatus
  createdAt: string
  updatedAt: string
}

export interface StreamingSettings {
  enabled: boolean
  mode: 'single' | 'multi'
  targets: StreamTargetSettings[]
  selectedTargetId?: string
  defaultOutputPreset: VideoPreset
  defaultBitrateKbps: number
  enabledTargetIds: string[]
}

export interface PlatformAccount {
  id: string
  platform: StreamPlatform
  accountId: string
  accountLabel: string
  accountHandle?: string
  avatarUrl?: string
  scopes: string[]
  accessTokenPresent: boolean
  refreshTokenPresent: boolean
  streamKeyPresent: boolean
  expiresAt?: string
  connectedAt: string
  updatedAt: string
  status: PlatformAccountStatus
}

export interface PlatformAccountPlatformParams {
  platform: StreamPlatform
}

export interface PlatformAccountValidation {
  platform: StreamPlatform
  state: PlatformAccountValidationState
  accountId?: string
  accountLabel?: string
  scopes: string[]
  expiresAt?: string
  message: string
}

export interface StreamMetadataDraft {
  title: string
  description: string
  defaultPrivacy: StreamPrivacy
  targetOverrides: StreamTargetMetadataDraft[]
  /**
   * Managed thumbnail asset id (plan 083), from `importScheduledThumbnail`.
   * Uploaded to each YouTube broadcast an instant Go Live prepares.
   */
  thumbnailAssetId?: string
  updatedAt: string
}

export interface StreamTargetMetadataDraft {
  platform: StreamPlatform
  customize: boolean
  title: string
  description: string
  privacy: StreamPrivacy
  youtubeMadeForKids?: boolean
  twitchCategoryId?: string
  twitchCategoryName?: string
  twitchLanguage?: string
  /** Kick category (plan 063). A platform setting: applies without a custom title. */
  kickCategoryId?: number
  kickCategoryName?: string
  /**
   * X has no unlisted/private concept — the only reach lever is suppressing
   * the announcement post. Undefined means announce (the platform default).
   */
  xAnnounce?: boolean
  /**
   * X live category (`GET /2/broadcasts/categories`): the permanent id Go
   * Live sends as `live_category_id`, and the name the picker shows. Sticky:
   * the last pick stays for the next stream.
   */
  xCategoryId?: string
  xCategoryName?: string
  updatedAt: string
}

export interface StreamMetadataValidation {
  valid: boolean
  issues: StreamMetadataValidationIssue[]
}

export interface StreamMetadataValidationIssue {
  field: string
  message: string
  platform?: StreamPlatform
}

export interface StoreManualStreamKeyParams {
  targetId: string
  streamKey: string
}

export interface StoreManualStreamKeyResult {
  streamKeySecretRef?: string
  streamKeyPresent: boolean
  streamKeyHint?: string
  previousStreamKeyPresent: boolean
  previousStreamKeyHint?: string
}

export interface YouTubePrepareParams {
  accountId?: string
  /**
   * The destination being prepared. Scopes the stored stream key per
   * destination so the horizontal and vertical YouTube broadcasts of one
   * channel never share (and overwrite) a single key slot.
   */
  targetId?: string
  video: VideoSettings
}

export interface PreparedYouTubeBroadcast {
  platform: 'youtube'
  accountId: string
  accountLabel: string
  broadcastId: string
  streamId: string
  serverUrl: string
  streamKeySecretRef: string
  streamKeyPresent: boolean
  redactedUrl: string
  title: string
  description: string
  privacy: StreamPrivacy
  madeForKids: boolean
  scheduledStartTime: string
}

/**
 * Plan 083: the outcome of setting the Broadcast info thumbnail on an instant
 * YouTube broadcast, emitted as `streamTargets.youtube.thumbnail` and returned
 * by `streamTargets.youtube.thumbnail.retry`.
 */
export interface YouTubeThumbnailResult {
  platform: 'youtube'
  accountId: string
  broadcastId: string
  targetId?: string
  state: 'uploaded' | 'error'
  code?: string
  message?: string
  retryable: boolean
}

export interface YouTubeThumbnailRetryParams {
  accountId?: string
  broadcastId: string
  targetId?: string
}

export type YouTubeBroadcastTransitionStatus = 'complete' | 'live' | 'testing'

export interface YouTubeBroadcastTransitionParams {
  accountId?: string
  broadcastId: string
  status: YouTubeBroadcastTransitionStatus
}

export interface YouTubeBroadcastTransitionResult {
  platform: 'youtube'
  accountId: string
  broadcastId: string
  requestedStatus: YouTubeBroadcastTransitionStatus
  lifecycleStatus?: string
  /** YouTube's own privacy for the broadcast (plan 187: only public is announced). */
  privacyStatus?: StreamPrivacy
  message: string
}

export interface YouTubeStreamStatusParams {
  accountId?: string
  streamId: string
}

export interface YouTubeStreamStatusResult {
  platform: 'youtube'
  accountId: string
  streamId: string
  streamStatus?: string
  healthStatus?: string
  active: boolean
  message: string
}

export interface YouTubeChannelListParams {
  accountId?: string
}

export interface YouTubeChannelListResult {
  platform: 'youtube'
  accountId: string
  channels: YouTubeChannel[]
}

export interface YouTubeChannelSelectParams {
  accountId?: string
  channelId: string
}

export interface YouTubeChannel {
  channelId: string
  title: string
  handle?: string
  avatarUrl?: string
}

export interface TwitchPrepareParams {
  accountId?: string
}

export interface TwitchCategorySearchParams {
  accountId?: string
  query: string
  first?: number
}

export interface TwitchCategorySearchResult {
  categories: TwitchCategory[]
}

export interface TwitchCategory {
  id: string
  name: string
  boxArtUrl?: string
}

/** Result of `streamTargets.twitch.applyMetadata` — channel metadata pushed without touching the stream key. */
export interface TwitchAppliedMetadata {
  platform: 'twitch'
  accountId: string
  accountLabel: string
  title: string
  categoryId?: string
  categoryName?: string
  language?: string
}

export interface PreparedTwitchBroadcast {
  platform: 'twitch'
  accountId: string
  accountLabel: string
  serverUrl: string
  streamKeySecretRef: string
  streamKeyPresent: boolean
  redactedUrl: string
  title: string
  categoryId?: string
  categoryName?: string
  language?: string
}

export interface KickPrepareParams {
  accountId?: string
}

export interface KickCategorySearchParams {
  accountId?: string
  query: string
  limit?: number
}

export interface KickCategory {
  id: number
  name: string
  thumbnail?: string
}

export interface KickCategorySearchResult {
  categories: KickCategory[]
}

/** Result of `streamTargets.kick.applyMetadata` — title/category pushed without touching the stream key. */
export interface KickAppliedMetadata {
  platform: 'kick'
  accountId: string
  accountLabel: string
  title: string
  categoryId?: number
  categoryName?: string
}

export interface PreparedKickBroadcast {
  platform: 'kick'
  accountId: string
  accountLabel: string
  serverUrl: string
  streamKeySecretRef: string
  streamKeyPresent: boolean
  redactedUrl: string
  broadcasterUserId: string
  slug?: string
  title: string
  categoryId?: number
  categoryName?: string
}

export type XNativeLiveCapabilityState =
  | 'missing-credentials'
  | 'needs-authorization'
  | 'ready'
  | 'account-mismatch'
  | 'api-error'

/** Result of `streamTargets.x.startLiveAuthorization` — the 3-legged OAuth 1.0a browser flow. */
export interface XLiveAuthorizationStart {
  authUrl: string
  redirectUri: string
  expiresAt: string
}

export interface XNativeLiveCapabilityParams {
  accountId?: string
}

export interface XPrepareParams {
  accountId?: string
}

export interface XPublishParams {
  accountId?: string
  /** The 19-digit source id from prepare (never the stream key). */
  sourceId: string
  /** Active capture session — X lifecycle events land in its session log. */
  sessionId?: string
}

export interface XEndParams {
  accountId?: string
  broadcastId: string
  sessionId?: string
}

export interface XLiveChatStartParams {
  sessionId: string
  broadcastId: string
  /** Unused since X chat moved to the X Activity API relay; still accepted. */
  mediaKey?: string
  targetId?: string
}

export interface XNativeLiveCapability {
  platform: 'x'
  state: XNativeLiveCapabilityState
  nativeAvailable: boolean
  manualRtmpAvailable: boolean
  oauthConnected: boolean
  accountId?: string
  accountLabel?: string
  credentialSource?: string
  message: string
  evidence: string[]
  docsUrl: string
  apiOverviewUrl: string
}

export interface PreparedXStreamSource {
  platform: 'x'
  accountId: string
  accountLabel: string
  sourceId: string
  region: string
  serverUrl: string
  streamKeySecretRef: string
  streamKeyPresent: boolean
  redactedUrl: string
  isStreamActive: boolean
  /** How prepare picked the source (env-override | reused-name-match | created). */
  selection: string
  /** Idle Videorc-named leftovers deleted during this prepare. */
  deletedRetiredSourceIds: string[]
}

export interface XPublishResult {
  platform: 'x'
  accountId: string
  sourceId: string
  broadcastId: string
  mediaKey: string
  mediaId?: string
  shareUrl: string
  state: string
  /**
   * The announcing Post, when X had already created it at Go Live time. X
   * posts asynchronously and never reports a failed Post; the backend's
   * state watch logs whether it appeared.
   */
  tweetId?: string
  /** X answered 200: the source already had a live broadcast, returned unchanged. */
  alreadyLive?: boolean
  /** The live category X answered with; absent when the broadcast has none. */
  liveCategoryId?: string
  message: string
}

/** One X live category, in X's order: store the `id`, show the `name`. */
export interface XLiveCategory {
  id: string
  name: string
}

/** `streamTargets.x.liveCategories`: read once a session; `refresh` reads X again. */
export interface XLiveCategoriesParams {
  accountId?: string
  refresh?: boolean
}

export interface XLiveCategoriesResult {
  categories: XLiveCategory[]
}

/**
 * `streamTargets.x.updateBroadcast`: the live broadcast's title or category,
 * changed while it runs (`PUT /2/broadcasts/:id`). `liveCategoryId: ''`
 * clears the category. Send only what changes.
 */
export interface XUpdateBroadcastParams {
  accountId?: string
  broadcastId: string
  title?: string
  liveCategoryId?: string
  sessionId?: string
}

/** X's answer to the update: the result (a read right after can lag). */
export interface XBroadcastUpdated {
  broadcastId: string
  state: string
  shareUrl: string
  title?: string
  liveCategoryId?: string
  /** The category's name from the session's list, when it has it. */
  liveCategoryName?: string
  chatOption?: number
}

/**
 * `streamTargets.x.playback` event — the post-Go-Live broadcast state watch.
 * X's `/2/broadcasts` routes expose no playback URL, so `unavailable` now
 * means X ended the broadcast (TIMED_OUT, ENDED) while the session was still
 * streaming; `verified` / `pending` are kept for wire compatibility.
 */
export interface XPlaybackEvent {
  sessionId?: string | null
  broadcastId: string
  shareUrl: string
  status: 'verified' | 'pending' | 'unavailable'
  msAfterPublish?: number
}

export interface XEndResult {
  platform: 'x'
  accountId: string
  broadcastId: string
  message: string
}

export interface GoLivePreflightParams {
  streaming: StreamingSettings
}

export interface GoLivePreflight {
  valid: boolean
  destinations: GoLiveDestinationPreflight[]
  issues: GoLivePreflightIssue[]
}

export interface GoLiveDestinationPreflight {
  scheduled?: {
    eventId: string
    fingerprint: string
    title: string
    privacy: string
    startUtc: string
  }
  targetId: string
  platform: StreamPlatform
  label: string
  authMode: StreamAuthMode
  ready: boolean
  title: string
  description: string
  accountId?: string
  accountLabel?: string
  message: string
  chatRead: CommentsReadState
  chatWrite: CommentsWriteState
  chatMessage: string
}

export type GoLivePreflightIssueSeverity = 'warning' | 'error'

export interface GoLivePreflightIssue {
  targetId?: string
  platform?: StreamPlatform
  severity: GoLivePreflightIssueSeverity
  message: string
}

export interface OAuthStartParams {
  platform: StreamPlatform
  authorizationUrl: string
  clientId: string
  scopes?: string[]
  redirectUri?: string
  extraParams?: Record<string, string>
}

export interface OAuthStartProviderParams {
  platform: StreamPlatform
  redirectUri?: string
  /** Scopes on top of the base set; the backend accepts only offered ones (plan 055, S6). */
  optionalScopes?: string[]
}

/** Options for connecting (or reconnecting) a platform account. */
export interface PlatformConnectOptions {
  optionalScopes?: readonly string[]
}

export interface OAuthStartResult {
  platform: StreamPlatform
  state: string
  authUrl: string
  redirectUri: string
  expiresAt: string
}

export interface OAuthProviderCredentialStatus {
  platform: StreamPlatform
  ready: boolean
  clientIdPresent: boolean
  clientSecretPresent: boolean
  clientIdSource: 'bundled' | 'environment' | 'missing'
  pkce: boolean
  message: string
}

export interface OAuthCompleteParams {
  state: string
  code?: string
  error?: string
  errorDescription?: string
}

export type OAuthCallbackStatus = 'success' | 'failed' | 'expired' | 'unknown-state'

export interface OAuthCallbackResult {
  platform?: StreamPlatform
  state: string
  status: OAuthCallbackStatus
  codePresent: boolean
  error?: string
  message?: string
  tokenStored: boolean
  accountConnected: boolean
  retryable: boolean
  receivedAt: string
  /** Plan 094: a bounded reason the renderer words itself (`youtube-quota`). */
  reason?: string
  /** When the blocked action can be tried again (RFC 3339), with `reason`. */
  retryAt?: string
}

export interface StreamSessionTargetHistory {
  targetId: string
  platform: StreamPlatform
  label: string
  attempted: boolean
  skipped: boolean
  statusTimeline: StreamTargetStatus[]
  redactedUrl?: string
}

/**
 * Per-target runtime status during an active session, emitted (as a list) on the
 * `stream.targets` snapshot event (M5). Distinct from the persisted
 * StreamTargetSettings.status; the renderer keys these by targetId and clears them
 * when the session returns to idle.
 */
export interface StreamTargetRuntime {
  targetId: string
  platform: StreamPlatform
  label: string
  state: StreamTargetState
  message?: string
  redactedUrl?: string
  /** Plan 218: times this session the leg's FFmpeg fifo overflowed because
   * the connection could not carry the stream to this destination (each one
   * skipped seconds of video for its viewers). Additive to `state`: the leg
   * stays `live`; `warning` keeps meaning "the platform is not receiving".
   * Absent until the first overflow. */
  uplinkOverflows?: number
  /** RFC 3339 time of the latest overflow; absent until the first. */
  uplinkOverflowAt?: string
}

export interface StreamTargetsSnapshot {
  sessionId: string
  targets: StreamTargetRuntime[]
}

export interface OutputSettings {
  recordEnabled: boolean
  streamEnabled: boolean
  outputDirectory?: string
  outputDirectoryCapability?: string
  ffmpegPath?: string
  /** Keep the capture MKV (lossless audio) next to the exported MP4. */
  keepOriginalMkv?: boolean
  /**
   * Separate source recordings (Plan 157): write clean Screen (+ system audio)
   * and Camera (+ microphone) takes beside the composed Combined recording.
   * Absent/`enabled: false` keeps today's single-file recording.
   */
  separateSourceRecordings?: SeparateSourceRecordingsSettings
  video: VideoSettings
  rtmp: RtmpSettings
}

/** Opt-in ISO takes from one Record session. */
export interface SeparateSourceRecordingsSettings {
  enabled: boolean
  /** Keep the composed Combined master too (default true). */
  keepCombined: boolean
}

/** Which file of a take a Library row is. Absent = legacy single recording. */
export type RecordingRole = 'combined' | 'screen' | 'camera'

export interface StartSessionParams {
  sources: SourceSelection
  layout: LayoutSettings
  scene?: Scene
  output: OutputSettings
  audio?: AudioSettings
  streaming?: StreamingSettings
  captions?: CaptionsSessionParams
  /**
   * Dual-orientation simulcast: a second composed leg with its own vertical
   * scene from the same captured sources. Present only when a vertical-bound
   * destination is armed; vertical targets consume this leg.
   */
  simulcast?: SimulcastParams
  /** Renderer click timestamp (epoch ms) for start-latency attribution. Telemetry only. */
  requestedAtMs?: number
  /**
   * The replay buffer (plan 181): keep the last `seconds` of this session's
   * program as a rolling ring beside its outputs. With neither a file nor a
   * stream the session is buffer-only: it composes like a recording, writes
   * nothing permanent and reports `replayOnly` on its status.
   */
  replay?: ReplayParams
}

/** The replay buffer's request (plan 181): how many seconds the ring keeps. */
export interface ReplayParams {
  seconds: number
  /**
   * A buffer-only start nobody asked for (the ring runs by default whenever
   * Videorc is open; owner redesign R2). The backend refuses it on a
   * software encoder path with `replay-software-encoder`, and while the
   * scene's camera has no frame yet with `replay-sources-not-ready` (the
   * renderer starts it again once the camera goes live); a start the user
   * chose omits it and runs anywhere.
   */
  auto?: boolean
}

/** Where the replay buffer is (plan 181). `paused` never comes from the
 * backend: the renderer derives it across a Record/Go Live handover. */
export type ReplayBufferState = 'off' | 'starting' | 'on' | 'error'

/** `replay.state` and the `replay.status` reply: emitted on every change and
 * once a second while the buffer is on. */
export interface ReplayStateEvent {
  state: ReplayBufferState
  sessionId?: string
  /** The ring's target length. */
  seconds: number
  /** What the ring holds right now, capped at `seconds`. */
  bufferedSeconds: number
  /** The session exists only for the buffer (no file, no stream). */
  replayOnly?: boolean
  /** Why the ring is `error`, or `off` when it did not start: a session that
   * failed, or the software encoder guard's refusal. */
  reason?: string
  /** Segment files in the ring after the last prune pass: never above ceil(N/2) + 3. */
  segmentFiles?: number
}

/** `replay.save` answers at once; `replay.saved` or `replay.saveFailed`
 * follow (plan 181 S3). */
export interface ReplaySaveAccepted {
  saveId: string
  sessionId: string
  /** A save was already running; this press waits behind it. */
  queued?: boolean
  /** The length this save will take (plan 199): the press's 30 or 60 s,
   * clamped to the ring, or the longer of the two when the press joined a
   * queued save. */
  seconds: number
}

/** `replay.save` params (plan 199): no `seconds` is today's 30-second clip. */
export interface ReplaySaveParams {
  seconds?: ClipLength
}

/** `replay.saved`: the MP4 is on disk, probed and in Library. */
export interface ReplaySavedEvent {
  saveId: string
  sessionId: string
  /** The Library row. */
  replaySessionId: string
  path: string
  /** The requested length: the press's 30 or 60 s (plan 199), clamped to the ring. */
  seconds: number
  /** What the file holds: shorter than `seconds` while the buffer was filling. */
  coveredSeconds: number
  complete: boolean
  /** What `clip.mark` routed here (plan 181 S8), else absent. */
  source?: ClipMarkSource
}

/** `replay.saveFailed`: a stable `reason` code and the sentence a toast says. */
export interface ReplaySaveFailedEvent {
  saveId: string
  sessionId?: string
  reason: string
  message: string
}

/** The vertical leg of a dual-orientation session: a vertical scene preset on
 *  a portrait canvas, validated per leg at session start. */
export interface SimulcastParams {
  layout: LayoutSettings
  scene?: Scene
  video: VideoSettings
}

/** Optional `session.stop` params; older renderers send none. */
export interface SessionStopParams {
  /** Renderer Stop click timestamp (epoch ms) for stop-latency attribution. */
  requestedAtMs?: number
  /**
   * The only session this stop may end (plan 265; the GPUI app's menu bar item sends it). While
   * another one runs nothing is stopped, and the answer is that one's status.
   */
  expectedSessionId?: string
}

/** One phase boundary of a start/stop latency timeline (ms since backend admission). */
export interface RecordingTimelineMark {
  phase: string
  atMs: number
}

/** Typed start/stop latency timeline published in `diagnostics.stats`. */
export interface RecordingTimelineSnapshot {
  /** `start` | `stop`. */
  kind: string
  sessionId?: string
  /** True for the first start in this backend process (start timelines only). */
  cold?: boolean
  requestedAtEpochMs?: number
  /** Renderer click → backend admission when the renderer supplied a plausible timestamp. */
  clickToOriginMs?: number
  totalMs: number
  outcome: string
  marks: RecordingTimelineMark[]
}

/** Burn-in intent for the session (shapes output legs; see burn-in plan A0/R1)
 *  plus the styling the post-recording captioned copy uses. */
export interface CaptionsSessionParams {
  enabled: boolean
  /** Explicit per-session skip or an output shape that cannot be pre-armed. */
  suppressedForSession: boolean
  burnTarget: 'off' | 'stream' | 'recording' | 'both'
  styleId: CaptionStyleId
  language: string
  styleRevision: number
  position?: 'top' | 'bottom'
  textSize?: 's' | 'm' | 'l'
}

export type MicrophoneNoiseSuppression = 'off' | 'rnnoise'

export interface AudioSettings {
  /** Older saved settings default to Off. */
  microphoneNoiseSuppression?: MicrophoneNoiseSuppression
  microphoneGainDb: number
  microphoneMuted: boolean
  microphoneSyncOffsetMs: number
  microphoneSyncOffsetUserSet?: boolean
  /** System audio On/Off (plan 069). Off, the default, means not captured. */
  systemAudioEnabled: boolean
  /** System audio level in dB, within SYSTEM_AUDIO_GAIN_DB_MIN..MAX. */
  systemAudioGainDb: number
  /** Pause System audio when it carries your own stream back as an echo
   * (plan 076). On unless turned off; the backend defaults a missing key On. */
  systemAudioEchoGuard?: boolean
}

/** System audio level range and default (plan 069 decision 7); mirrors
 * `SYSTEM_AUDIO_GAIN_DB_*` in the Rust protocol. */
export const SYSTEM_AUDIO_GAIN_DB_MIN = -24
export const SYSTEM_AUDIO_GAIN_DB_MAX = 12
export const SYSTEM_AUDIO_GAIN_DB_DEFAULT = -6

export interface AudioProcessingUpdateParams {
  /** Omitted means unchanged, including requests from older clients. */
  microphoneNoiseSuppression?: MicrophoneNoiseSuppression
  sessionId: string
  microphoneGainDb: number
  microphoneMuted: boolean
  /** Live System audio On/Off. Omitted means unchanged. */
  systemAudioEnabled?: boolean
  /** Live System audio level in dB. Omitted means unchanged. */
  systemAudioGainDb?: number
  /** Live echo guard On/Off (plan 076). Omitted means unchanged. */
  systemAudioEchoGuard?: boolean
}

export interface AudioProcessingUpdateResult extends AudioProcessingUpdateParams {
  applied: boolean
  reasonCode?:
    | 'no-active-session'
    | 'stale-session'
    | 'native-audio-unavailable'
    | 'microphone-noise-suppression-unavailable'
    | 'live-audio-control-unavailable'
    | 'live-audio-control-state-unknown'
    | 'session-ended'
  /** Present when the backend can conclusively report settings remaining after rejection. */
  confirmedMicrophoneGainDb?: number
  /** Present when the backend can conclusively report settings remaining after rejection. */
  confirmedMicrophoneMuted?: boolean
  confirmedMicrophoneNoiseSuppression?: MicrophoneNoiseSuppression
}

export interface RemuxSessionParams {
  sessionId: string
  ffmpegPath?: string
}

export interface PreviewSnapshotParams {
  sources: SourceSelection
  layout: LayoutSettings
  ffmpegPath?: string
}

export interface PreviewSnapshot {
  id: string
  url: string
  createdAt: string
}

export type PreviewLiveState = 'connecting' | 'live' | 'reconnecting' | 'unavailable'
export type PreviewLiveSource = 'idle-preview' | 'recording-session' | 'unavailable'
export type PreviewTransport =
  | 'native-surface'
  | 'd3d11-shared-texture'
  | 'electron-proof-surface'
  | 'latest-jpeg-polling'
  | 'mjpeg-stream'
  /** #3114: the GPUI app draws the CPU-composed program from a shared-memory ring itself; never a native surface. */
  | 'cpu-shared-memory'
  | 'unavailable'

/** Which encoder a recording session requested. Hardware encoders may still fall back
 * internally, so this is the requested backend; the final-file codec/encoder tag is the
 * corroborating output-side signal. */
export type EncodeBackend =
  | 'software-x264'
  | 'hardware-videotoolbox'
  | 'hardware-vaapi'
  | 'hardware-media-foundation'
  | 'software-media-foundation'
  // libopenh264 software fallback on Windows and Linux. On Linux it is the
  // required LGPL fallback when no DRM render node passes the VAAPI probe.
  | 'software-open-h264'
  // Intel Quick Sync through FFmpeg's h264_qsv on the Windows raw path,
  // chosen only after the Media Foundation bridge was rejected (plan 090 C).
  | 'hardware-qsv'

/**
 * Which FFmpeg H.264 encoder the Windows raw path may use once the Media
 * Foundation bridge is unavailable. `auto` keeps the OpenH264 fallback;
 * Quick Sync is opt-in until it has run real sessions (plan 090 C).
 */
export type WindowsH264EncoderPreference = 'auto' | 'quick-sync' | 'software'

export interface EncoderPreferenceState {
  preference: WindowsH264EncoderPreference
  /** Windows with an Intel graphics adapter: the only place the setting shows. */
  quickSyncAvailable: boolean
  /** A tester environment override decided `preference`; the setting is ignored. */
  envOverride: boolean
}

export interface EncoderPreferenceSetParams {
  preference: WindowsH264EncoderPreference
}

/**
 * The metrics journal (plan 166 S1): an NDJSON time series under
 * `<userData>/logs/metrics/` for unattended runs. Off by default.
 */
export interface MetricsJournalState {
  /** The journal is writing right now. */
  enabled: boolean
  /** The saved `diagnostics.metricsJournal` setting. */
  setting: boolean
  /** `VIDEORC_METRICS_JOURNAL=1` forced it on; the setting is ignored. */
  envOverride: boolean
}

export interface MetricsJournalSetParams {
  enabled: boolean
}

// --- Discord go-live announcement (plan 187) ---

/** Who the Discord post pings. Edits and the test message never ping. */
export type DiscordPing = 'none' | 'here' | 'everyone'

/** "Post as": whose name and avatar the go-live post carries. */
export type DiscordPostAs =
  | { kind: 'automatic' }
  | { kind: 'platform'; accountId: string }
  | { kind: 'videorc' }
  | { kind: 'webhook' }

export interface DiscordPostAsIdentity {
  postAs: DiscordPostAs
  name: string
  platform?: StreamPlatform
  avatarUrl?: string
}

export type DiscordAnnounceErrorCode = 'webhook-deleted' | 'unreachable' | 'rejected'

export interface DiscordAnnounceError {
  code: DiscordAnnounceErrorCode
  at: string
}

export interface DiscordLastPost {
  at: string
  /** Opens the message in Discord; absent when the server is unknown. */
  messageUrl?: string
  state: 'live' | 'ended'
}

/** How many webhooks (servers) a streamer can connect. */
export const DISCORD_MAX_WEBHOOKS = 10

/**
 * One connected webhook. `id` is Discord's id for it, how the RPCs name it;
 * the token never travels, only its masked tail.
 */
export interface DiscordWebhookSnapshot {
  id: string
  name?: string
  /** `…/a1B2`, the last characters of the token. */
  hint: string
  lastPost?: DiscordLastPost
  lastError?: DiscordAnnounceError
}

/**
 * `discord.announce.get` and the `discord.announce.changed` event. Never
 * carries a webhook URL. The choices below apply to every webhook.
 */
export interface DiscordAnnounceSnapshot {
  /** In the order they were connected; only webhooks whose secret is saved. */
  webhooks: DiscordWebhookSnapshot[]
  enabled: boolean
  ping: DiscordPing
  branding: boolean
  postAs: DiscordPostAs
  excludedTargetIds: string[]
  /** Typed links by destination id. */
  linkOverrides: Record<string, string>
  identities: DiscordPostAsIdentity[]
}

/** `discord.announce.update`. `linkOverride` without `link` removes it. */
export interface DiscordAnnounceUpdateParams {
  enabled?: boolean
  ping?: DiscordPing
  branding?: boolean
  postAs?: DiscordPostAs
  excludedTargetIds?: string[]
  linkOverride?: { targetId: string; link?: string }
}

export interface DiscordWebhookSaveParams {
  url: string
}

/** `discord.webhook.remove`: which saved webhook goes. */
export interface DiscordWebhookRemoveParams {
  webhookId: string
}

/** A configured destination, as `discord.links.preview` and the test read it. */
export interface DiscordLinkTarget {
  id: string
  platform: StreamPlatform
  label: string
  authMode: StreamAuthMode
  accountId?: string
  outputOrientation?: StreamOutputOrientation
  platformBroadcastId?: string
}

export interface DiscordTargetsParams {
  targets: DiscordLinkTarget[]
}

/** `discord.webhook.sendTest`: the destinations, and which webhook to test. */
export interface DiscordTestParams extends DiscordTargetsParams {
  webhookId: string
}

/** Built from the account, typed by the streamer, made at Go Live, or none. */
export type DiscordLinkKind = 'auto' | 'typed' | 'at-go-live' | 'none'

export interface DiscordLinkPreview {
  targetId: string
  label: string
  linkKind: DiscordLinkKind
  link?: string
  included: boolean
}

export interface DiscordSender {
  name: string
  avatarUrl?: string
}

export interface DiscordLinksPreview {
  links: DiscordLinkPreview[]
  /** Who the post would be sent as; absent = the webhook's own name. */
  sender?: DiscordSender
}

export interface DiscordTestResult {
  messageUrl?: string
}

// --- end Discord go-live announcement (plan 187) ---

/**
 * `usageStats.get` / `.set`: Settings → General → Privacy → "Share anonymous
 * usage stats" (on by default). One event per recording or livestream start
 * and stop to videorc.com; no stream keys, titles, chat or content.
 */
export interface UsageStatsState {
  /** Events are being shared right now. */
  enabled: boolean
  /** `VIDEORC_USAGE_STATS=0` turned sharing off for this run. */
  envDisabled: boolean
}

export interface UsageStatsSetParams {
  enabled: boolean
}

/**
 * `streamReport.email.get` / `.set` (plan 237): Livestream → After the stream,
 * "Email me a report after each stream". The choice lives on the videorc.com
 * account; the email's unsubscribe link writes the same one.
 */
export interface StreamReportEmailState {
  signedIn: boolean
  /** Where the report goes: the account's own address. */
  email?: string
  /** The account's choice; `null` when it could not be read (signed out,
   * offline, or a videorc.com without the route). */
  enabled: boolean | null
  /** Absent when the web has no history preference yet or is unreachable. */
  history?: boolean
  /** `VIDEORC_STREAM_REPORT_EMAIL=0` turned it off for this run. */
  envDisabled: boolean
}

export interface StreamReportEmailSetParams {
  enabled: boolean
}

export type StreamReportSendStatus =
  | 'sent'
  | 'already-sent'
  | 'disabled'
  | 'no-stream'
  | 'signed-out'
  | 'rate-limited'
  | 'unavailable'
  | 'failed'

/** `streamReport.email.sendLast`: the latest live stream's report, now. */
export interface StreamReportSendResult {
  status: StreamReportSendStatus
  email?: string
}

/** One `/dev/dri/renderD*` node as the Linux VAAPI policy saw it (Plan 052). */
export type LinuxRenderNodeState = 'probed-ok' | 'rejected' | 'quarantined' | 'skipped'

export type LinuxVaapiArgProfile = 'standard' | 'compat'

export interface LinuxRenderNodeDiagnostic {
  node: string
  driver?: string
  state: LinuxRenderNodeState
  detail?: string
}

export type StreamOutputTopologyRole = 'shared' | 'recording' | 'stream'

export type StreamOutputBridge =
  | 'raw-yuv420p'
  | 'videotoolbox-h264-annex-b'
  | 'videotoolbox-h264-mpegts'
  | 'windows-media-foundation-h264-mpegts'

export type StreamOutputTopologyProbeState = 'not-required' | 'passed' | 'rejected' | 'unsupported'

/**
 * Secret-free off-air probe input. Never add RTMP URLs, stream keys, OAuth
 * credentials, or a full StartSessionParams to this contract.
 */
export interface StreamOutputTopologyProbeParams {
  ffmpegPath?: string
  streamProfile: VideoSettings
  recordingProfile?: VideoSettings
  outputRoles: StreamOutputTopologyRole[]
}

/** Exact output topology selected by the same production probe used at start. */
export interface StreamOutputTopologyProbeResult {
  capabilityKey: string
  streamProfile: VideoSettings
  recordingProfile?: VideoSettings
  outputRoles: StreamOutputTopologyRole[]
  requestedBridgeOutput: StreamOutputBridge
  effectiveBridgeOutput: StreamOutputBridge
  effectiveEncodeBackend: EncodeBackend
  probeState: StreamOutputTopologyProbeState
  /** Topology fallback only: a rejected/unsupported probe or a changed bridge. */
  fallbackReason?: string
  /**
   * Why the raw path uses this encoder (Linux OpenH264, VAAPI rejected, a
   * failed Quick Sync check). Informational in every probe state (plan 0015).
   */
  encoderSelectionReason?: string
}

export type CompositorBackend = 'metal' | 'd3d11' | 'gles' | 'cpu' | 'cpu-fallback'

/**
 * Performance check: the backend records short synthetic sessions through the
 * real pipeline and walks down from this ceiling until one holds.
 */
export interface PerformanceCheckRunParams {
  ceilingWidth: number
  ceilingHeight: number
  ceilingFps: number
  /** Plan 200 D4: the next take also writes the Screen and Camera files. */
  separateSourceRecordings?: boolean
}

export type PerformanceCheckRungVerdict = 'passed' | 'failed' | 'skipped'

export interface PerformanceCheckRung {
  video: VideoSettings
  verdict: PerformanceCheckRungVerdict
  encodeBackend?: EncodeBackend
  compositorBackend?: CompositorBackend
  encoderSpeed?: number
  deliveredFps?: number
  drainAfterStopMs?: number
  reasons: string[]
  /**
   * Windows (#3117): the same rung on the D3D11 path, the one a take with a
   * monitor composes on. The rung itself stays the CPU compositor's verdict;
   * the result's recommendation follows this one where it was measured.
   */
  d3d11?: PerformanceCheckRung
}

export interface PerformanceCheckResult {
  capabilityKey: string
  checkedAt: string
  appVersion: string
  durationMs: number
  recommended: VideoSettings
  /** Nothing passed: the recommendation is the floor, unverified. */
  belowFloor: boolean
  rungs: PerformanceCheckRung[]
}

export interface PerformanceCheckState {
  lastRunNotRecorded?: 'host-busy'
  running: boolean
  result?: PerformanceCheckResult
  /** Measured on a different GPU, driver or app version. */
  stale: boolean
  /** No check ever ran to its end here; `later` while something runs. */
  owed?: 'now' | 'later'
}

export interface PerformanceCheckProgress {
  rungIndex: number
  rungCount: number
  video: VideoSettings
}

export type WindowsD3d11MediaState =
  | 'unavailable'
  | 'probing'
  | 'live'
  | 'draining'
  | 'fallback'
  | 'failed'

export type WindowsD3d11CaptureBackend =
  | 'preview-bgra-upload'
  | 'desktop-duplication'
  | 'windows-graphics-capture-monitor'
  | 'legacy-ffmpeg'

export type WindowsD3d11CursorMode =
  | 'embedded'
  | 'separate'
  | 'excluded-wgc'
  | 'embedded-wgc'
  | 'disabled-fallback'

/** Scalar-only diagnostics. No COM pointer, texture/shared handle, or HWND is wire-safe. */
export interface WindowsD3d11MediaDiagnostics {
  state: WindowsD3d11MediaState
  requested: boolean
  required: boolean
  adapterLuid?: string
  captureAdapterLuid?: string
  compositorAdapterLuid?: string
  primaryEncoderAdapterLuid?: string
  auxiliaryEncoderAdapterLuid?: string
  generation?: number
  captureBackend?: WindowsD3d11CaptureBackend
  cursorMode?: WindowsD3d11CursorMode
  /**
   * Why captureBackend is not the Desktop Duplication the session asked for
   * while the D3D11 path stays live, e.g. a hybrid-graphics laptop capturing
   * through Windows Graphics Capture. Absent when the requested backend opened.
   */
  captureRouteReason?: string
  cursorRequested: boolean
  cursorPixelsSource?: string
  cursorExclusionGuaranteed: boolean
  captureReadbackFrames: number
  /** Frames where Windows masked protected pixels while capture continued. */
  protectedContentMaskedFrames: number
  textureImportFrames: number
  cameraUploadFrames: number
  /** Render ticks that held the captured screen frame on air (Win11 grind B7). */
  repeatedCaptureFrames?: number
  cursorShapeUploads: number
  cursorCompositedFrames: number
  compositorCpuFallbackFrames: number
  /** #3113: encoded outputs the D3D11 video processor converted to NV12. */
  nv12VideoProcessorFrames?: number
  /** Encoded outputs the compositor's shader pass converted to NV12. */
  nv12ShaderFrames?: number
  /** Why the shader pass converts: `default` (the video processor is opt-in), or e.g. `blt-failed`. */
  nv12ShaderReason?: string
  previewPresents: number
  previewDrops: number
  previewBmpRequests: number
  previewBmpBytes: number
  messagePumpLagP95Ms?: number
  messagePumpLagMaxMs?: number
  mediaCommandLagP95Ms?: number
  mediaCommandLagMaxMs?: number
  maximumConsecutiveMessageBatch: number
  maximumConsecutiveMediaBatch: number
  encoderGpuSamples: number
  encoderSystemMemorySamples: number
  rawVideoCopiedFrames: number
  texturePoolCapacity: number
  texturePoolInUse: number
  texturePoolPressureEvents: number
  adapterMismatches: number
  deviceResets: number
  synchronizationTimeouts: number
  staleGenerationCallbacks: number
  renderTickOverruns: number
  renderTickLagMaxMs?: number
  renderComposeStageMaxMs?: number
  /** Per-stage evidence behind `texturePoolPressureEvents` (#1042). */
  texturePoolPressure?: WindowsD3d11TexturePoolPressureDiagnostics
  /** Where the single D3D11 media thread spends its time, per stage (#1042). */
  mediaStageTimings?: WindowsD3d11MediaStageTimingDiagnostics
  fallbackReason?: string
}

/** One media-thread stage over the generation: runs, p95 of the last 256, worst ever. */
export interface WindowsD3d11StageTimingDiagnostics {
  samples: number
  p95Ms: number
  maxMs: number
}

/** The D3D11 media thread's time by stage (#1042). Capture polling, compose, the
 * camera upload, the encoder and the preview share that one thread, so a stall in
 * any of them delays all of them; these name which. */
export interface WindowsD3d11MediaStageTimingDiagnostics {
  loopBusy: WindowsD3d11StageTimingDiagnostics
  capturePoll: WindowsD3d11StageTimingDiagnostics
  compose: WindowsD3d11StageTimingDiagnostics
  /** Waiting for the device's multithread lock before composing. */
  deviceLockWait: WindowsD3d11StageTimingDiagnostics
  cameraUpload: WindowsD3d11StageTimingDiagnostics
  imageUpload: WindowsD3d11StageTimingDiagnostics
  previewPass: WindowsD3d11StageTimingDiagnostics
  encodedPass: WindowsD3d11StageTimingDiagnostics
  nv12Pass: WindowsD3d11StageTimingDiagnostics
  fenceSignal: WindowsD3d11StageTimingDiagnostics
  /** Each encoder runs on a worker thread of its own; the encoder stages below are
   * timed there. An accepted input waiting to be submitted (inputs ahead, credit wait). */
  encoderQueueWait: WindowsD3d11StageTimingDiagnostics
  encoderSubmit: WindowsD3d11StageTimingDiagnostics
  encoderProcessInput: WindowsD3d11StageTimingDiagnostics
  encoderPoll: WindowsD3d11StageTimingDiagnostics
  encoderProcessOutput: WindowsD3d11StageTimingDiagnostics
  /** A successful ProcessInput to the transform releasing that input. */
  encoderInputHold: WindowsD3d11StageTimingDiagnostics
  /** Refusals because the transform had issued no input credit. */
  encoderCreditRefusals: number
  /** Refusals because Videorc's own in-flight cap (queued plus held inputs) was full. */
  encoderCapacityRefusals: number
  encoderMaxInFlight: number
  /** Accepted inputs an encoder worker released unsubmitted. */
  encoderDroppedInputs: number
  previewPresent: WindowsD3d11StageTimingDiagnostics
  /**
   * The CPU preview ring's read-back step for one offered Preview frame, within previewPresent
   * (#3113). The six read-back fields are absent from a backend built before them.
   */
  previewReadback?: WindowsD3d11StageTimingDiagnostics
  /** The read-back's GPU half pass and copy to staging, within compose (no flush of its own). */
  previewReadbackSubmit?: WindowsD3d11StageTimingDiagnostics
  /** The read-back's non-blocking maps and the row copy out of a finished copy. */
  previewReadbackMap?: WindowsD3d11StageTimingDiagnostics
  /**
   * Read-back maps that finished, counted before the frame is offered to the CPU preview ring
   * (the ring counts the frames it writes).
   */
  previewReadbackFrames?: number
  /** Read-back maps that found the copy still being drawn. */
  previewReadbackStillDrawing?: number
  /** Frames due a read-back copy that got none: every staging texture held an unread copy. */
  previewReadbackStagingFull?: number
  /** Iterations that opened or closed a capture, encoder or preview, kept out of the loop stats. */
  setupLoops: number
  /** The whole breakdown of the single slowest loop iteration. */
  slowestLoop: {
    totalMs: number
    capturePollMs: number
    composeMs: number
    /** Handing encoder inputs to their workers. */
    encoderSubmitMs: number
    previewPresentMs: number
    otherCommandMs: number
    commands: number
  }
  /** The whole breakdown of the single slowest compose. */
  slowestCompose: {
    totalMs: number
    deviceLockWaitMs: number
    fenceRefreshMs: number
    cameraUploadMs: number
    imageUploadMs: number
    previewPassMs: number
    encodedPassMs: number
    nv12PassMs: number
    fenceSignalMs: number
  }
  /** GPU durations of the compose passes; absent when the device refused the queries. */
  gpu?: {
    upload: WindowsD3d11StageTimingDiagnostics
    previewPass: WindowsD3d11StageTimingDiagnostics
    encodedPass: WindowsD3d11StageTimingDiagnostics
    nv12Pass: WindowsD3d11StageTimingDiagnostics
    total: WindowsD3d11StageTimingDiagnostics
    /** Issue to resolve: long values mean the GPU queue ran far behind the CPU. */
    completionLatency: WindowsD3d11StageTimingDiagnostics
    disjoint: number
    skipped: number
  }
}

/** Why the D3D11 texture pool ran short (#1042). `texturePoolPressureEvents` is the
 * pool's exhaustions plus the render loop's pressure skips, so one exhausted compose
 * counts in both; these fields split it and name what held the textures. */
export interface WindowsD3d11TexturePoolPressureDiagnostics {
  bgraExhaustions: number
  nv12Exhaustions: number
  renderPressureSkips: number
  /** Summed over every exhaustion: the exhausted bucket's slots by holder. */
  holders: {
    writing: number
    compositor: number
    preview: number
    record: number
    stream: number
    awaitingFence: number
  }
  /** Publication-to-release time per consumer role. */
  holds: Record<
    'compositor' | 'preview' | 'record' | 'stream',
    { releases: number; meanMs?: number; maxMs?: number }
  >
}

/** Cumulative request counts for the HTTP image-polling preview transports. A native
 * preview never fetches these, so a session in which they climb is not actually native. */
export interface PreviewImagePollCounts {
  cameraPng: number
  screenPng: number
  productionPng: number
  cameraBmp: number
  screenBmp: number
  liveJpeg: number
  liveMjpeg: number
}

export interface PreviewLiveStatus {
  state: PreviewLiveState
  source: PreviewLiveSource
  transport: PreviewTransport
  backing: PreviewSurfaceBacking
  targetFps?: number
  width?: number
  height?: number
  url?: string
  message?: string
}

export interface PreviewSurfaceBounds {
  screenX: number
  screenY: number
  width: number
  height: number
  scaleFactor: number
  screenHeight?: number
  // Optional clip rect in the same absolute screen coordinate space as
  // screenX/screenY. Absent means "treat the full rect as visible".
  clipX?: number
  clipY?: number
  clipWidth?: number
  clipHeight?: number
  // False when the preview window is not visible; the native host must hide the
  // surface entirely.
  visible?: boolean
  // Detached preview window stacking: the global window number of the Electron
  // preview window the native surface sits directly above (normal level), and
  // whether the pair floats above other apps (always-on-top).
  orderAboveWindowId?: number
  elevated?: boolean
  /** Corner radius in points; docked previews pass the panel radius so the
   * native surface clips to the rounded slot. Absent/0 = square. */
  cornerRadius?: number
  /** Where the in-process CAMetalLayer sits INSIDE its host window (plan 213
   * D2): the surface's top-left origin in the host's content coordinates and
   * the host content's height, in points. The layer is placed from these,
   * never from screenX/screenY, so a window drag never touches it. The host
   * height travels too because an AppKit layer measures its origin from the
   * bottom edge: a taller host must re-place the layer even when the slot
   * stayed put. The host is the Preview window (below its drag strip) or,
   * stuck, the main window at the Studio slot. Absent = the layer fills its
   * host from the origin. */
  hostX?: number
  hostY?: number
  hostHeight?: number
}

/** Canonical lowercase, fixed-width pointer value. It is never renderer-facing. */
export type OpaqueNativeWindowHandle = `0x${string}`

/**
 * Main-owned request shape for backend/native-host commands. Renderer bounds
 * never include the Windows HWND; main injects it immediately before dispatch.
 */
export interface MainOwnedPreviewSurfaceBounds extends PreviewSurfaceBounds {
  orderAboveWindowHandle?: OpaqueNativeWindowHandle
  /**
   * Windows: the same geometry in physical screen pixels
   * (`screen.dipToScreenRect`), for the DPI-aware D3D11 presenter (#1272).
   */
  physicalPlacement?: PreviewPresenterPhysicalPlacement
}

/** A preview rect and its optional visible clip in physical screen pixels. */
export interface PreviewPresenterPhysicalPlacement {
  screenX: number
  screenY: number
  width: number
  height: number
  clipX?: number
  clipY?: number
  clipWidth?: number
  clipHeight?: number
}

export interface MainOwnedPreviewSurfaceBoundsParams {
  bounds: MainOwnedPreviewSurfaceBounds
  generation: number
}

export type NativePreviewHostCommandKind = 'create' | 'update-bounds' | 'destroy'

export interface NativePreviewHostCommand {
  kind: NativePreviewHostCommandKind
  bounds?: PreviewSurfaceBounds
}

export type PreviewSurfaceState = 'unavailable' | 'starting' | 'live' | 'stopped' | 'failed'
export type PreviewSurfaceSource = 'synthetic' | 'camera' | 'screen' | 'window'
export type PreviewSurfaceBacking =
  | 'cametal-layer'
  | 'directcomposition-swapchain'
  | 'electron-browser-window'
  /** #3114: the GPUI app paints the CPU frame as an image in its own UI. */
  | 'gpui-image'
  /** #3114: the CPU frames on a Wayland `wl_shm` subsurface of the GPUI window (Linux). */
  | 'wl-shm-subsurface'
  /** #3114: the CPU frames in an X11 MIT-SHM child window of the GPUI window (Linux). */
  | 'x11-shm-child-window'
  | 'none'
export type NativePreviewHostKind =
  | 'in-process'
  | 'helper-process'
  | 'external-module'
  | 'proof-surface'
  | 'backend-d3d11-presenter'
/** Which app window hosts the in-process CAMetalLayer (plan 213 D3): the main
 * window while the Preview is stuck to the app, the Preview window otherwise.
 * Only the in-process host sets it; status names the host, never silently. */
export type NativePreviewHostWindow = 'main' | 'preview'
export type CompositorState = 'stopped' | 'starting' | 'live' | 'failed'
export type CompositorSourceKind = 'camera' | 'screen' | 'window'
export type CompositorSceneSourceKind = SceneSourceKind | 'screen-image' | 'background-image'
export type CompositorSceneSourceFit = 'contain' | 'cover'

export interface CompositorSourceStatus {
  kind: CompositorSourceKind
  state: string
  sourceId?: string
  sequence?: number
  width?: number
  height?: number
  sourceFps?: number
  frameAgeMs?: number
  message?: string
}

export interface CompositorSceneSourceStatus {
  id: string
  name: string
  kind: CompositorSceneSourceKind
  state: string
  deviceId?: string
  visible: boolean
  transform: SceneTransform
  fit: CompositorSceneSourceFit
  mirror: boolean
  shape?: CameraShape
  imagePath?: string
  fileRevision?: string
  width?: number
  height?: number
  message?: string
}

export interface CompositorSceneUpdateParams {
  revision: number
  scene: Scene | null
  layout: LayoutSettings
  activeScreen?: StreamScreen | null
}

export interface CompositorImageCacheStatus {
  budgetBytes: number
  entryBudget: number
  entries: number
  decodedBytes: number
  preconvertedBgraBytes: number
  residentBytes: number
  pinnedEntries: number
  pinnedBytes: number
  hits: number
  misses: number
  evictions: number
}

export interface CompositorFramePipelineStatus {
  consumer?: string
  gpuReadbacks: number
  bgraBytesCopied: number
  yuvFramesConverted: number
  immutableTextureUploads: number
  immutableTextureReuses: number
  /** Plan 190: live background programs built and scratch bytes held (0 while off). */
  liveBackgroundPrograms?: number
  liveBackgroundScratchBytes?: number
  /**
   * Plan 205 S6: the Preview presents its own picture (the program leg)
   * because the program differs from the primary leg: Clips at idle or a
   * split record + stream with a stream-only item. Left off the wire while
   * the primary leg is the program.
   */
  previewProgramLeg?: boolean
  /**
   * Plan 212 S2: frames composed from a scene with a test-pattern source
   * that the packaged backstop refused to the Preview. Absent while 0.
   */
  previewSyntheticRefused?: number
  /**
   * Plan 214 A4: what Videorc Camera's output did this process: frames
   * pushed to the platform camera, pushes that repeated the previous frame
   * (the run was slower than 30 fps), and the slowest CPU fit in
   * milliseconds (0 on the zero-copy Metal path). Absent while 0.
   */
  virtualCameraPushed?: number
  virtualCameraRepeated?: number
  virtualCameraConvertMsMax?: number
}

export interface CompositorStatus {
  state: CompositorState
  targetFps: number
  width: number
  height: number
  runId?: string
  sceneRevision?: number
  frameSceneRevision?: number
  sceneId?: string
  sceneLayout?: LayoutSettings
  /** Persisted takeover-image id; native capture identity is carried by sceneSources and sources. */
  activeScreenId?: string
  sceneSources: CompositorSceneSourceStatus[]
  sources: CompositorSourceStatus[]
  renderFps?: number
  framesRendered: number
  repeatedFrames: number
  droppedFrames: number
  frameAgeMs?: number
  frameTimeP95Ms?: number
  /** IOSurface id for the latest retained Metal compositor target; handoff only, not a native-preview claim. */
  metalTargetIosurfaceId?: number
  metalTargetWidth?: number
  metalTargetHeight?: number
  imageCache?: CompositorImageCacheStatus
  framePipeline?: CompositorFramePipelineStatus
  /**
   * The Scene editor draft this run is applying (plan 058). Absent or null
   * while no drag is live; never present during a session.
   */
  editorDraft?: SceneEditorDraftStatus | null
  /** Plan 190: the applied live background and how it is drawn. */
  liveBackground?: LiveBackgroundStatus
  /** Plan 210 S3: how the last screen or window switch changed the capture. */
  screenSwitch?: ScreenSwitchStatus
  /**
   * Plan 212 S2: the Preview holds its last program frame while a
   * performance check runs. Not a broken Preview: main's first-frame and
   * presenting watchdogs wait and never heal. Absent when there is no hold.
   */
  previewHold?: PreviewHoldReason
  updatedAt: string
  message?: string
}

/**
 * Plan 212 S2: why the Preview holds its picture. `performance-check` is the
 * check's hold (with its words in the Preview); `synthetic-refused` is the
 * packaged backstop keeping the last program frame instead of a frame
 * composed from a test-pattern scene (no words of its own).
 */
export type PreviewHoldReason = 'performance-check' | 'synthetic-refused'

/**
 * Plan 210 S3: how the last screen or window switch changed the capture:
 * the running stream changed its target in place, or it was stopped and
 * another started, with the reason the in-place change was not used.
 */
export interface ScreenSwitchStatus {
  mode: 'in-place' | 'restart'
  reason?: string
  sourceId: string
  generation: number
  /** Switch request to the new source's first frame, when it arrived. */
  firstFrameMs?: number
  updatedAt: string
}

/** Capacity-one/latest-wins notification used by native preview presentation. */
export interface CompositorFrameReady {
  targetFps: number
  width: number
  height: number
  runId?: string
  sceneRevision?: number
  frameSceneRevision?: number
  framesRendered: number
  frameAgeMs?: number
  metalTargetIosurfaceId?: number
  metalTargetWidth?: number
  metalTargetHeight?: number
  /**
   * How long the compositor had held pictures on purpose, in all, because
   * nothing had changed. Only a leased frame says so.
   */
  heldTotalMs?: number
  updatedAt: string
}

export type PreviewSurfaceSceneLayerKind =
  | SceneSourceKind
  | 'screen-image'
  | 'background'
  | 'banner'
  /** Plan 205 S9: the Buddy's frame-polled layer (`main/preview-surface-buddy.ts`). */
  | 'buddy'
export type PreviewSurfaceSceneLayerFit = 'contain' | 'cover' | 'fill'

export interface PreviewSurfaceSceneLayer {
  id: string
  name: string
  kind: PreviewSurfaceSceneLayerKind
  transform: SceneTransform
  visible: boolean
  frameUrl?: string
  imageUrl?: string
  fit: PreviewSurfaceSceneLayerFit
  mirror: boolean
  shape?: CameraShape
  /** 0..1; absent is fully opaque. Banners only (plan 186). */
  opacity?: number
  /**
   * Plan 190: the shader behind this background's poster. The `imageUrl` is
   * the poster, which stays as the fallback and the first frame. Absent for
   * a picture, so the proof surface creates no canvas.
   */
  live?: PreviewSurfaceLiveBackground
}

/** What the Electron proof surface needs to animate a live background. */
export interface PreviewSurfaceLiveBackground {
  id: LiveBackgroundId
  /** The look that renders: an unknown look resolves to the first one. */
  look: string
  motion: LiveBackgroundMotion
  /** Dim as the shader takes it: dimPercent / 100, clamped to 0..0.8. */
  dim: number
  /** The look's phase per second at Normal motion (Calm halves it). */
  rate: number
  /** The phase the poster was rendered at; the animation starts there. */
  posterPhase: number
}

/**
 * How the proof surface draws the scene's live background (plan 190 S6):
 * `starting` until its first frame, `shader` while it moves, `still` with a
 * reason when the poster shows instead.
 */
export interface PreviewSurfaceLiveBackgroundStatus {
  id: LiveBackgroundId
  look: string
  rendering: 'starting' | 'shader' | 'still'
  reason?: LiveBackgroundStillReason
  /** What the surface saw, verbatim and bounded, for diagnostics. */
  detail?: string
  /** The WebGL renderer, when a context exists. */
  renderer?: string
}

export interface PreviewSurfaceSceneState {
  revision: number
  sceneId?: string
  layout: LayoutSettings
  sources: PreviewSurfaceSceneLayer[]
  /** Persisted takeover-image id, not the selected native capture device id. */
  activeScreenId?: string
  /** Normalized per-side inset derived from background visibilityPercent. */
  backgroundStageMargin?: number
  /**
   * The canvas in pixels the `banner` layers were placed against (plan 186).
   * Banners are snapshot-level, not part of the scene revision, so the scene
   * fingerprint ignores both this and the banner layers.
   */
  bannerCanvas?: { width: number; height: number }
  updatedAt: string
}

export interface PreviewSurfaceSceneUpdateParams {
  revision: number
  scene: Scene | null
  layout: LayoutSettings
  activeScreen?: StreamScreen | null
}

export interface PreviewSurfaceCompositorUpdateParams extends CompositorStatus {
  suppressFramePolling?: boolean
  nativePreviewRendererPollIntervalP95Ms?: number
  nativePreviewRendererPollRoundTripP95Ms?: number
  nativePreviewRendererPresentRoundTripP95Ms?: number
  nativePreviewRendererPollInFlightSkips?: number
  nativePreviewMainStatusFetchP95Ms?: number
  nativePreviewMainStatusFetchFailures?: number
  nativePreviewMainStatusFetchSuccesses?: number
  nativePreviewMainPresentedStatusAgeMs?: number
  nativePreviewMainPresentedStatusAgeP95Ms?: number
  nativePreviewMainPresentedFrameAgeP95Ms?: number
  nativePreviewMainSceneMismatchCount?: number
  nativePreviewMainSceneMismatchAgeMs?: number
  nativePreviewMainLastSkippedSceneRevision?: number
  nativePreviewMainLastSkippedFrameSceneRevision?: number
}

/** Electron-only evidence from one successful native present; never a later status refresh. */
export interface NativePreviewPresentationEvidence {
  frameId: number
  runId?: string
  sceneRevision?: number
  frameAgeMs?: number
  compositorUpdatedAt?: string
  presentedAtMs: number
  presentStartedMonotonicMs: number
  presentCompletedMonotonicMs: number
  inputToPresentLatencyMs?: number
}

export interface PreviewSurfaceStatus {
  /** IPC-only ownership acknowledgement for renderer compositor presents. */
  compositorUpdateAccepted?: boolean
  state: PreviewSurfaceState
  source: PreviewSurfaceSource
  transport: PreviewTransport
  backing: PreviewSurfaceBacking
  targetFps: number
  width: number
  height: number
  framesRendered: number
  presentedFrameId?: number
  compositorFrameLag?: number
  /** Windows proof-surface transport metrics (issue #157): observed frame
   * request rate, payload bandwidth, decode cadence, and decoded per-layer
   * source dimensions. Absent on native CAMetalLayer transports. */
  proofTransportRequestsPerSecond?: number
  proofTransportBytesPerSecond?: number
  proofTransportDecodedFramesPerSecond?: number
  proofSourceDimensions?: Record<string, { width: number; height: number }>
  /** Plan 257 S3: the slowest polled source layer's presented frames per
   * second over the last two seconds (proof surface only). */
  proofSourceFps?: number
  /** Plan 257 S3: capture-to-page latency of presented source frames, 95th
   * percentile of the newest 300 (proof surface only). */
  proofFrameLatencyP95Ms?: number
  droppedFrames: number
  inputToPresentLatencyMs?: number
  inputToPresentLatencyP50Ms?: number
  inputToPresentLatencyP95Ms?: number
  inputToPresentLatencyP99Ms?: number
  presentFps?: number
  intervalP95Ms?: number
  intervalP99Ms?: number
  nativePreviewRendererPollIntervalP95Ms?: number
  nativePreviewRendererPollRoundTripP95Ms?: number
  nativePreviewRendererPresentRoundTripP95Ms?: number
  nativePreviewRendererPollInFlightSkips?: number
  nativePreviewMainQueueWaitP95Ms?: number
  nativePreviewMainPresentP95Ms?: number
  nativePreviewMainQueuedBehindCount?: number
  nativePreviewMainCoalescedFrameCount?: number
  nativePreviewMutationQueueCapacity?: number
  nativePreviewMutationQueueDepth?: number
  nativePreviewMutationQueueActiveCount?: number
  nativePreviewMutationQueuePendingCount?: number
  nativePreviewMutationQueueMaxDepth?: number
  nativePreviewMutationQueueRejectedCount?: number
  nativePreviewHelperRoundTripP95Ms?: number
  nativePreviewMainStatusFetchP95Ms?: number
  nativePreviewMainStatusFetchFailures?: number
  nativePreviewMainStatusFetchSuccesses?: number
  nativePreviewMainPresentedStatusAgeMs?: number
  nativePreviewMainPresentedStatusAgeP95Ms?: number
  nativePreviewMainPresentedFrameAgeP95Ms?: number
  nativePreviewMainSceneMismatchCount?: number
  nativePreviewMainSceneMismatchAgeMs?: number
  nativePreviewMainLastSkippedSceneRevision?: number
  nativePreviewMainLastSkippedFrameSceneRevision?: number
  nativePreviewHostKind?: NativePreviewHostKind
  nativePreviewHostAttached?: boolean
  nativePreviewHostWindow?: NativePreviewHostWindow
  nativePreviewPlacementEventsReceived?: number
  nativePreviewPlacementsCoalesced?: number
  nativePreviewPlacementsApplied?: number
  /** Placement pushes the surface host refused, each failed try counted (#1272). */
  nativePreviewPlacementsFailed?: number
  /** Retries run after a refused placement push (#1272). */
  nativePreviewPlacementsRetried?: number
  /** Placement pushes held until the backend surface was live (#1629). */
  nativePreviewPlacementsHeld?: number
  nativePreviewPlacementRoundTripP95Ms?: number
  nativePreviewPresentRoundTripP95Ms?: number
  nativePreviewIosurfaceCacheHits?: number
  nativePreviewIosurfaceImports?: number
  nativePreviewIosurfaceInvalidations?: number
  nativePreviewIosurfaceImportFailures?: number
  /** Cached IOSurface imports currently retained by the native presenter. */
  nativePreviewIosurfaceImportLiveCount?: number
  /** Highest cached-IOSurface retention observed for this presenter lifetime. */
  nativePreviewIosurfaceImportPeakCount?: number
  /** Hard cache-entry ceiling enforced by the active presenter implementation. */
  nativePreviewIosurfaceImportCeiling?: number
  nativePreviewDrawableWidth?: number
  nativePreviewDrawableHeight?: number
  nativePreviewContentsScale?: number
  nativePreviewPresentedSceneRevision?: number
  nativePreviewCompositorRunId?: string
  nativePreviewPresentationEvidence?: NativePreviewPresentationEvidence
  framePollingSuppressed: boolean
  sourcePixelsPresent: boolean
  pendingHostCommandCount: number
  bounds?: PreviewSurfaceBounds
  /** Sanitized readback from the backend-owned Windows DirectComposition
   * presenter. This intentionally contains no HWND or process ID. */
  windowsD3d11Presenter?: WindowsD3d11PresenterDiagnostics
  /** Plan 190: the live background on the Electron proof surface, while the
   * scene has one. Absent on native transports and for a picture. */
  liveBackground?: PreviewSurfaceLiveBackgroundStatus
  startedAt?: string
  updatedAt: string
  message?: string
  // First-frame contract (native-preview-first-frame.ts): from preview open the
  // app either presents a native frame of the committed scene within budget,
  // self-heals, or declares fallback with the blocked link — never an
  // unexplained indefinite wait.
  firstFrameContract?: 'pending' | 'healing' | 'met' | 'fallback'
  firstFrameReason?: string
}

export interface WindowsD3d11PresenterBounds {
  x: number
  y: number
  width: number
  height: number
}

export interface WindowsD3d11PresenterDiagnostics {
  layered: boolean
  transparent: boolean
  noActivate: boolean
  excludedFromCapture: boolean
  windowActive: boolean
  windowFocused: boolean
  previewGeneration?: number
  mediaGeneration: number
  generationMatches: boolean
  ownerProcessMatches: boolean
  sameAdapter: boolean
  sourceLive: boolean
  firstPresentSucceeded: boolean
  successfulPresents: number
  lastPresentedSequence?: number
  /** The committed scene revision of the last presented frame. */
  presentedSceneRevision?: number
  latestWinsDrops: number
  hiddenDrops: number
  busyDrops: number
  staleFrameDrops: number
  actualBounds?: WindowsD3d11PresenterBounds
  fallbackReason?: string
}

export interface PreviewSurfacePresentParams {
  transport?: PreviewTransport
  backing?: PreviewSurfaceBacking
  presentedFrameId?: number
  compositorFrameLag?: number
  droppedFrames: number
  inputToPresentLatencyMs?: number
  inputToPresentLatencyP50Ms?: number
  inputToPresentLatencyP95Ms?: number
  inputToPresentLatencyP99Ms?: number
  presentFps?: number
  intervalP95Ms?: number
  intervalP99Ms?: number
  nativePreviewRendererPollIntervalP95Ms?: number
  nativePreviewRendererPollRoundTripP95Ms?: number
  nativePreviewRendererPresentRoundTripP95Ms?: number
  nativePreviewRendererPollInFlightSkips?: number
  nativePreviewMainQueueWaitP95Ms?: number
  nativePreviewMainPresentP95Ms?: number
  nativePreviewMainQueuedBehindCount?: number
  nativePreviewMainCoalescedFrameCount?: number
  nativePreviewHelperRoundTripP95Ms?: number
  nativePreviewMainStatusFetchP95Ms?: number
  nativePreviewMainStatusFetchFailures?: number
  nativePreviewMainStatusFetchSuccesses?: number
  nativePreviewMainPresentedStatusAgeMs?: number
  nativePreviewMainPresentedStatusAgeP95Ms?: number
  nativePreviewMainPresentedFrameAgeP95Ms?: number
  nativePreviewMainSceneMismatchCount?: number
  nativePreviewMainSceneMismatchAgeMs?: number
  nativePreviewMainLastSkippedSceneRevision?: number
  nativePreviewMainLastSkippedFrameSceneRevision?: number
  nativePreviewIosurfaceImportLiveCount?: number
  nativePreviewIosurfaceImportPeakCount?: number
  nativePreviewIosurfaceImportCeiling?: number
  message?: string
  framePollingSuppressed?: boolean
  sourcePixelsPresent?: boolean
}

export interface PreviewSurfaceCreateParams {
  bounds: PreviewSurfaceBounds
  targetFps?: number
  source?: PreviewSurfaceSource
  /** #3114: what the client draws the Preview on itself; the Electron app sends none. */
  clientSurface?: PreviewClientSurface
}

/** #3114: a client-drawn Preview's identity (the GPUI app's CPU route). */
export interface PreviewClientSurface {
  transport: PreviewTransport
  backing: PreviewSurfaceBacking
}

export interface PreviewSurfaceBoundsParams {
  bounds: PreviewSurfaceBounds
}

export type PreviewCameraState =
  | 'disconnected'
  | 'starting'
  | 'live'
  | 'permission-needed'
  | 'device-missing'
  | 'failed'

export interface PreviewCameraStartParams {
  sources: SourceSelection
  layout: LayoutSettings
  video: VideoSettings
  ffmpegPath?: string
}

export interface PreviewCameraStatus {
  state: PreviewCameraState
  cameraId?: string
  deviceUniqueId?: string
  targetFps: number
  width?: number
  height?: number
  requestedWidth?: number
  requestedHeight?: number
  actualWidth?: number
  actualHeight?: number
  selectedFormatWidth?: number
  selectedFormatHeight?: number
  selectedFormatMinFps?: number
  selectedFormatMaxFps?: number
  sourceFps?: number
  frameAgeMs?: number
  framesCaptured: number
  droppedFrames: number
  sequence?: number
  updatedAt: string
  message?: string
  /**
   * Plan 216 D2: true while the camera is Live but has sent no frame past
   * the backend's first-frame grace. Absent otherwise.
   */
  noVideo?: boolean
  /**
   * Plan 258 S4 (D12): the operating system's own effects on this camera
   * (macOS Video Effects, Windows Studio Effects), read from the device.
   * Absent until the camera is live and the system has answered.
   */
  systemEffect?: CameraSystemEffect
  /**
   * Plan 258 S3: the camera effect stage, while this camera's background is
   * an effect (a blur or a picture). Absent while Off or a screen key.
   */
  cameraBackground?: CameraBackgroundStatus
}

/** How the camera effect stage is doing (plan 258 S3, D6). */
export type CameraBackgroundStageState = 'running' | 'cover' | 'unavailable'

/** The camera effect stage's line for the Studio, Health and support (plan 258 S3). */
export interface CameraBackgroundStatus {
  mode: CameraBackgroundMode
  state: CameraBackgroundStageState
  /** The newest matte's age at the last capture. */
  maskAgeMs?: number
  segmentMsP95?: number
  /** The effect pass, wall time on the worker. */
  composeMsP95?: number
  /** The effect pass's GPU time. */
  composeGpuMsP95?: number
  processedFrames: number
  coverFrames: number
  /** How long the cover has stood in (the Studio says so after 2 s). */
  coverForMs?: number
  /** The newest matte's age when the cover last took over (D6: the first capture past 100 ms). */
  coverAfterMaskAgeMs?: number
  message?: string
}

/** Which operating system feature is changing the camera's picture (plan 258 S4). */
export type CameraSystemEffectProvider = 'macos-video-effects' | 'windows-studio-effects'

/** What the system is doing to the camera Videorc has open (plan 258 S4). */
export interface CameraSystemEffect {
  provider: CameraSystemEffectProvider
  /** macOS Portrait, or Windows Studio Effects background blur. */
  backgroundBlur: boolean
  /** macOS 15's background replacement; never on Windows. */
  backgroundReplacement: boolean
  /** macOS Studio Light: the light on the face, not the background. */
  studioLight: boolean
  /** Windows: Videorc turned Studio Effects blur off while its own background runs. */
  turnedOffByVideorc: boolean
}

export interface CameraCapabilityFormat {
  width: number
  height: number
  minFps: number
  maxFps: number
}

export type PreviewScreenState =
  | 'starting'
  | 'live'
  | 'permission-needed'
  | 'source-missing'
  | 'failed'
export type PreviewScreenSourceKind = 'screen' | 'window'

export interface PreviewScreenStartParams {
  sources: SourceSelection
  video: VideoSettings
  protectedOverlayWindowIds?: number[]
  ffmpegPath?: string
}

export interface PreviewScreenStatus {
  state: PreviewScreenState
  sourceId?: string
  sourceKind?: PreviewScreenSourceKind
  targetFps: number
  width?: number
  height?: number
  nativeWidth?: number
  nativeHeight?: number
  requestedWidth?: number
  requestedHeight?: number
  actualWidth?: number
  actualHeight?: number
  iosurfaceAvailable?: boolean
  d3d11TextureAvailable?: boolean
  sourceFps?: number
  frameAgeMs?: number
  framesCaptured: number
  droppedFrames: number
  sequence?: number
  includeCursor: boolean
  excludeCurrentProcessWindows: boolean
  updatedAt: string
  message?: string
  /**
   * Plan 263 R3: the protected window ids the display capture's filter
   * really holds; absent for a capture with no such filter.
   */
  matchedProtectedWindowIds?: number[]
}

export interface PreviewLiveParams {
  sources: SourceSelection
  layout: LayoutSettings
  ffmpegPath?: string
  video?: VideoSettings
}

export interface AudioMeterParams {
  microphoneId?: string
  ffmpegPath?: string
  microphoneGainDb?: number
  microphoneMuted?: boolean
}

/** `audio.mic.arm` params (instant record: keep the mic open while Studio is visible). */
export type WarmMicrophoneArmParams = {
  microphoneId?: string
  microphoneGainDb?: number
  microphoneMuted?: boolean
  /**
   * Plan 260 S1.3a (D2): for the idle meter only (Keep microphone ready off).
   * Record never takes it: the backend drops it and opens the device fresh.
   */
  meterOnly?: boolean
}

export type WarmMicrophoneStatus = {
  armed: boolean
  deviceId?: number
  deviceName?: string
  /**
   * `not-coreaudio` | `session-active` | `disabled-for-smoke` | `open-failed` |
   * `cleanup-pending` | `opening` | `superseded` | `disarmed`.
   */
  reason?: string
  capturedFrames: number
  armedForMs?: number
}

export type AudioMeterStatus =
  | 'ready'
  | 'silent'
  | 'no-frames'
  | 'unavailable'
  | 'permission-required'

export interface AudioMeterResult {
  status: AudioMeterStatus
  level?: number
  peakDb?: number
  meanDb?: number
  message?: string
}

/** Plan 092 Phase C: digital silence on the `audio.levels` wire (JSON has no -Infinity). */
export const AUDIO_LEVEL_FLOOR_DB = -120

/** Plan 092 Phase C: one level reading over the last window, dBFS, within -120..+48. */
export interface AudioLevelReading {
  peakDb: number
  rmsDb: number
}

/**
 * Plan 092 Phase C: `audio.levels`, about 20 a second while a session's audio
 * bus runs, or while the warm microphone stands by between sessions
 * (microphone only, no `sessionId`). Readings carry the configured gain: what
 * the recording and the stream get. A source with no samples in the window is
 * omitted.
 */
export interface AudioLevelsEvent {
  /** The session whose bus measured the levels; absent for the standby microphone. */
  sessionId?: string
  microphone?: AudioLevelReading
  systemAudio?: AudioLevelReading
  /** Plan 189: the soundboard's sounds as mixed (after every gain). */
  sounds?: AudioLevelReading
  /** The mix written to the recording and the stream. */
  master?: AudioLevelReading
  /** Samples the mix clipped since the previous event. */
  masterClippedSamples: number
  /**
   * Issue 1064: the session's silence watchdog reports the captured
   * microphone as digital silence (sent only while true).
   */
  microphoneSilent?: boolean
}

export interface AudioMeterSampleSnapshot {
  microphoneId?: string
  result: AudioMeterResult
  sampledAt: string
}

export interface AudioMeterProbeParams {
  ffmpegPath?: string
  microphoneGainDb?: number
  microphoneMuted?: boolean
}

export interface AudioMeterDeviceProbe {
  device: Device
  result: AudioMeterResult
}

export interface AudioMeterDeviceProbeResult {
  sampledAt: string
  probes: AudioMeterDeviceProbe[]
}

/** Plan 218 S2: the live stream's delivery over a rolling 30 s window,
 * carried on `DiagnosticStats.streamDelivery` while a stream runs. `degraded`
 * holds while more than 10 % of the stream's frames were skipped before
 * encode over the window, and clears once it is back under 5 %. */
export interface StreamDeliveryState {
  targetFps: number
  /** Frames the stream encoder produced per second over the window. */
  deliveredFps: number
  /** Share of the window's frames skipped before encode, 0 to 100. */
  dropPercent: number
  /** How much history the figures cover; 30 once the window is full. */
  windowSeconds: number
  degraded: boolean
  /** RFC 3339 time the current degraded span started. */
  degradedSince?: string
  /** Plan 218 S3a: the stream encoder's bitrate right now and as chosen,
   * when a dedicated stream encoder adapts it (macOS VideoToolbox). */
  bitrateKbps?: number
  chosenBitrateKbps?: number
  /** True while the bitrate sits at its floor (half the chosen bitrate): the
   * stream will not go lower; fewer destinations is the next step. */
  atFloor: boolean
  /** Fifo overflows FFmpeg reported on the session's legs so far; each one
   * skipped seconds of video for that destination's viewers. */
  uplinkOverflows: number
}

/** Plan 218 S2: one destination's fifo overflow count (no URL or key). */
export interface StreamLegOverflowCount {
  targetId: string
  platform: StreamPlatform
  label: string
  overflows: number
}

export interface StreamHealth {
  sessionId: string
  fps?: number
  droppedFrames?: number
  speed?: number
  bitrateKbps?: number
  totalBytes?: number
  duplicatedFrames?: number
  createdAt: string
}

export type DiagnosticBottleneck =
  | 'none'
  | 'capture'
  | 'render'
  | 'encoder'
  | 'preview'
  | 'audio'
  | 'device'
  | 'unknown'

export type SourceRegistrySourceKind = 'camera' | 'screen' | 'window' | 'image' | 'synthetic'
export type SourceRegistryLifecycleStatus =
  | 'stopped'
  | 'starting'
  | 'live'
  | 'permission-needed'
  | 'source-missing'
  | 'failed'
export type SourceRegistryConsumerReason = 'preview' | 'recording' | 'streaming' | 'diagnostics'
export type SourceRegistryIdentityConfidence = 'exact' | 'name-rematch' | 'fallback' | 'unknown'

export interface SourceRegistryKey {
  kind: SourceRegistrySourceKind
  id: string
}

export interface SourceRegistryEntrySnapshot {
  key: SourceRegistryKey
  status: SourceRegistryLifecycleStatus
  consumers: SourceRegistryConsumerReason[]
  identityConfidence: SourceRegistryIdentityConfidence
}

export interface SourceRegistrySnapshot {
  entries: SourceRegistryEntrySnapshot[]
}

export interface WebSocketQueueDiagnosticStats {
  currentDepth: number
  maxDepth: number
  oldestAgeMs?: number
  coalescedCount: number
  evictedOrDroppedCount: number
}

export interface WebSocketCommandLaneDiagnosticStats {
  queue: WebSocketQueueDiagnosticStats
  expiredBeforeDispatchCount: number
  rejectedBeforeDispatchCount: number
}

export interface WebSocketTransportDiagnosticStats {
  reliableResponseQueue: WebSocketQueueDiagnosticStats
  incomingCommandQueue: WebSocketQueueDiagnosticStats
  coalescedTelemetryQueue: WebSocketQueueDiagnosticStats
  commandLanes: Record<string, WebSocketCommandLaneDiagnosticStats>
  slowPressureDisconnectCount: number
}

export interface PreviewCameraDropReasonStats {
  frameWasLate: number
  outOfBuffers: number
  discontinuity: number
  unknown: number
}

export interface PreviewScreenFrameStatusStats {
  complete: number
  idle: number
  blank: number
  suspended: number
  started: number
  stopped: number
  unknown: number
}

export interface PreviewSourceSurfaceBackingStats {
  liveCount: number
  peakCount: number
  estimatedBytes: number
  peakEstimatedBytes: number
  oldestAgeMs?: number
}

export type CaptureRecoveryPhase =
  | 'idle'
  | 'degraded'
  | 'restarting'
  | 'verifying'
  | 'recovered'
  | 'failed'

export type CaptureRecoveryStage = 'camera-delivery' | 'screen-delivery' | 'compositor-render'
export type CaptureRecoverySource = 'camera' | 'screen'
export type CaptureRecoveryTrigger = 'automatic' | 'manual'

/** Authoritative backend-owned state for one capture-recovery incident. */
export interface CaptureRecoveryStatus {
  /** Process-local monotonic ordering key. Resets when the backend process reconnects. */
  revision: number
  phase: CaptureRecoveryPhase
  retryable: boolean
  attempts: number
  stage?: CaptureRecoveryStage
  source?: CaptureRecoverySource
  trigger?: CaptureRecoveryTrigger
  sourceGeneration?: number
  detectedAt?: string
  updatedAt?: string
  message?: string
  lastError?: string
  lastDurationMs?: number
}

export interface DiagnosticStats {
  sessionId?: string
  activeOutputMode?: string
  activeSceneRevision?: number
  targetFps?: number
  captureFps?: number
  renderFps?: number
  skippedFrames: number
  droppedFrames: number
  encoderSpeed?: number
  encoderBridgeQueueDepth: number
  /** Peak combined pending encoder + FIFO depth retained after recovery. */
  encoderBridgeOutputQueueHighWaterFrames?: number
  /** Oldest frame waiting for VideoToolbox completion or FIFO output. */
  encoderBridgeOutputQueueOldestFrameAgeMs?: number | null
  /** Peak oldest-frame age retained after recovery. */
  encoderBridgeOutputQueueOldestFrameAgeHighWaterMs?: number | null
  /** Milliseconds since the latest encoder completion or complete FIFO AU write. */
  encoderBridgeOutputLastProgressAgeMs?: number | null
  /** Enqueue attempts that encountered a full bounded output queue. */
  encoderBridgeOutputQueueCapacityPressureEvents: number
  /** Pressured intervals that returned to the healthy output budget. */
  encoderBridgeOutputPressureRecoveryEvents?: number
  /** Frames intentionally discarded by output backpressure policy. */
  encoderBridgeOutputQueueDroppedFrames: number
  /** Recording compositor ticks skipped before encode while queued AUs drain. */
  encoderBridgeOutputPreEncodeSkippedFrames?: number
  /** Current per-stage VideoToolbox output depths. */
  encoderBridgeVideoToolboxPendingEncodeFrames?: number
  encoderBridgeVideoToolboxPendingFifoFrames?: number
  /** Encoded H.264 AUs rejected after encode; healthy/recovered sessions require zero. */
  encoderBridgeEncodedAccessUnitDroppedFrames?: number
  encoderBridgeInputFps?: number
  encoderBridgeDroppedFrames: number
  /** FFmpeg progress-reported drops attributable to the recording bridge. */
  encoderBridgeRecordingDroppedFrames: number
  /** FFmpeg progress-reported drops attributable to the stream bridge. */
  encoderBridgeStreamDroppedFrames: number
  /** FFmpeg progress-reported encoder speed for the recording bridge. */
  encoderBridgeRecordingEncoderSpeed?: number
  /** FFmpeg progress-reported encoder speed for the stream bridge. */
  encoderBridgeStreamEncoderSpeed?: number
  /** Compositor frames re-fed to the encoder on under-run (duplicate frames in the final file). */
  encoderBridgeRepeatedFrames: number
  /** Distinct bridge under-run bursts; helps separate phase misses from clustered stalls. */
  encoderBridgeRepeatedFrameBursts: number
  /** Longest consecutive duplicate re-feed run observed by the bridge. */
  encoderBridgeMaxRepeatedFrameRun: number
  /** Ticks where synthetic filler was fed because no real compositor frame was ready. */
  encoderBridgeSyntheticFrames: number
  /** Max age (ms) of a compositor frame when it was fed to the encoder. */
  encoderBridgeSourceAgeMs?: number
  /** P95 age (ms) of compositor frames when they were fed to the encoder. */
  encoderBridgeSourceAgeP95Ms?: number
  /** P95 age (ms) of compositor frames re-fed as duplicate bridge frames. */
  encoderBridgeRepeatedFrameAgeP95Ms?: number
  /** Max age (ms) of compositor frames re-fed as duplicate bridge frames. */
  encoderBridgeRepeatedFrameAgeMaxMs?: number
  /** FIFO ticks whose copied compositor frame also exposed an IOSurface-backed Metal target. */
  encoderBridgeMetalTargetFrames: number
  /** FIFO frames still written through raw-video FFmpeg stdin. */
  encoderBridgeRawVideoCopiedFrames: number
  /** Raw-video FFmpeg writes attributable to the recording bridge. */
  encoderBridgeRecordingRawVideoCopiedFrames: number
  /** Raw-video FFmpeg writes attributable to the stream bridge. */
  encoderBridgeStreamRawVideoCopiedFrames: number
  /** Raw-video writes where the source frame had an IOSurface-backed Metal target. */
  encoderBridgeMetalTargetCopiedFrames: number
  /** Raw-video writes where the bridge received the retained CoreVideo handle. */
  encoderBridgeMetalTargetHandleFrames: number
  /** Frames submitted to the encoder without a CPU raw-video copy. */
  encoderBridgeZeroCopyFrames: number
  /** Opt-in production-thread VideoToolbox probe frames; not final zero-copy output. */
  encoderBridgeVideoToolboxProbeFrames: number
  encoderBridgeVideoToolboxProbeBytes: number
  encoderBridgeVideoToolboxProbeErrors: number
  /** Retained Metal target frames written through the production VideoToolbox H.264 output. */
  encoderBridgeVideoToolboxOutputFrames: number
  encoderBridgeVideoToolboxOutputBytes: number
  /** Max inline VideoToolbox encode latency observed by the bridge writer. */
  encoderBridgeVideoToolboxOutputEncodeMs?: number
  /** Generic encoded-output diagnostics populated by VideoToolbox and Media Foundation. */
  encoderBridgeEncodedOutputBackend?: string
  encoderBridgeRequestedVideoOutput?: string
  encoderBridgeEffectiveVideoOutput?: string
  encoderBridgeEncodedOutputEncoderIdentity?: string
  encoderBridgeEncodedOutputInputSubtype?: string
  encoderBridgeEncodedOutputFallbackReason?: string
  encoderBridgeEncodedOutputFrames?: number
  encoderBridgeEncodedOutputBytes?: number
  encoderBridgeEncodedOutputErrors?: number
  encoderBridgeEncodedSubmitP95Ms?: number
  encoderBridgeEncodedFifoWriteP95Ms?: number
  encoderBridgeActiveEncodedOutputEncoders?: number
  encoderBridgeRecordingEncodedOutputFrames?: number
  encoderBridgeRecordingEncodedOutputBytes?: number
  encoderBridgeStreamEncodedOutputFrames?: number
  encoderBridgeStreamEncodedOutputBytes?: number
  /** Local recording output profile used by split-output sessions. */
  recordingOutputWidth?: number
  recordingOutputHeight?: number
  recordingOutputFps?: number
  recordingOutputBitrateKbps?: number
  /** Livestream output profile used by split-output sessions. */
  streamOutputWidth?: number
  streamOutputHeight?: number
  streamOutputFps?: number
  streamOutputBitrateKbps?: number
  /** The stream's measured video bitrate over the last encoder window (plan
   * 218 S2): what the stream encoder produced, audio excluded, comparable to
   * the chosen stream bitrate. FFmpeg's own progress figure describes its
   * first output (the recording file; see `recordingMeasuredBitrateKbps`). */
  streamMeasuredBitrateKbps?: number
  /** Lowest non-zero measured stream video bitrate observed this session. */
  streamMeasuredBitrateMinKbps?: number
  /** Highest non-zero measured stream video bitrate observed this session. */
  streamMeasuredBitrateMaxKbps?: number
  /** Cumulative encoded video bytes the stream encoder handed to FFmpeg. */
  streamOutputTotalBytes?: number
  /** FFmpeg's progress bitrate for the recording file, when one is written. */
  recordingMeasuredBitrateKbps?: number
  /** FFmpeg's progress `total_size` for the recording file. */
  recordingOutputTotalBytes?: number
  /** Cumulative frames FFmpeg reports duplicating for this stream process generation. */
  streamDuplicatedFrames?: number
  /** Plan 218 S2: how the live stream is delivering over a rolling 30 s
   * window; absent without a stream. Show "Your stream is running at
   * {deliveredFps} of {targetFps} fps" while `degraded` holds. */
  streamDelivery?: StreamDeliveryState
  /** Plan 218 S2: per-destination fifo overflow counts; absent until a leg
   * overflows. No URLs or keys. */
  streamLegOverflows?: StreamLegOverflowCount[]
  /** Plan 218 S2: the session's destinations, for the support bundle. */
  streamDestinationCount?: number
  streamDestinationPlatforms?: StreamPlatform[]
  /** Plan 218 S2: the microphone sync offset the session started with. */
  microphoneSyncOffsetMs?: number
  /** Plan 218 S2: the stream writer's own FIFO-write p95 (ms). */
  encoderBridgeStreamVideoToolboxFifoWriteP95Ms?: number
  /** Plan 218 S2: p95 age of the stream queue's oldest frame (ms). */
  encoderBridgeStreamQueueAgeP95Ms?: number
  /** Plan 218 S2: stream ticks coalesced on the depth / age limit, and which
   * limit tripped last. */
  encoderBridgeStreamQueueDepthTrips?: number
  encoderBridgeStreamQueueAgeTrips?: number
  encoderBridgeStreamQueueLastTrip?: 'depth' | 'age'
  /** Number of distinct production VideoToolbox output encoders active for the session. */
  encoderBridgeActiveVideoToolboxOutputEncoders: number
  /** Frames/bytes produced by the local-recording VideoToolbox output encoder. */
  encoderBridgeRecordingVideoToolboxOutputFrames: number
  encoderBridgeRecordingVideoToolboxOutputBytes: number
  /** Frames/bytes produced by the livestream VideoToolbox output encoder. */
  encoderBridgeStreamVideoToolboxOutputFrames: number
  encoderBridgeStreamVideoToolboxOutputBytes: number
  /** True only when diagnostics prove separate record and stream output encoders. */
  encoderBridgeSeparateOutputEncodersActive: boolean
  /** P95 wait for the bridge writer to receive a compositor frame. */
  encoderBridgeCompositorWaitP95Ms?: number
  /** P95 time spent submitting retained targets into VideoToolbox. */
  encoderBridgeVideoToolboxSubmitP95Ms?: number
  /** P95 time the raw-video FIFO worker spent writing one frame into FFmpeg. */
  encoderBridgeRawVideoFifoWriteP95Ms?: number
  /** P95 time spent writing completed VideoToolbox H.264 access units into FFmpeg. */
  encoderBridgeVideoToolboxFifoWriteP95Ms?: number
  /** P95 time spent waiting to enqueue encoded VideoToolbox frames for the FIFO writer. */
  encoderBridgeVideoToolboxFifoEnqueueP95Ms?: number
  /** Max time spent waiting to enqueue encoded VideoToolbox frames for the FIFO writer. */
  encoderBridgeVideoToolboxFifoEnqueueMaxMs?: number
  /** P95 end-to-end bridge writer loop time, including intentional CFR sleep. */
  encoderBridgeWriterLoopP95Ms?: number
  /** P95 time spent sleeping until the bridge writer's scheduled CFR deadline. */
  encoderBridgeWriterSleepP95Ms?: number
  /** P95 active bridge writer work after scheduled-deadline sleep. */
  encoderBridgeWriterActiveP95Ms?: number
  /** P95 schedule lag for bridge writer ticks that missed their CFR deadline during the session. */
  encoderBridgeDeadlineLagP95Ms?: number
  /** Max bridge writer schedule lag observed during the active session. */
  encoderBridgeDeadlineLagMaxMs?: number
  /** Cumulative bridge writer ticks that started late against their CFR deadline. */
  encoderBridgeLateDeadlineTicks: number
  /** Milliseconds of video the schedule left out after falling 2 s or more behind. */
  encoderBridgeScheduleSkippedMs: number
  /** Recording-leg bridge input FPS for split-output sessions. */
  encoderBridgeRecordingInputFps?: number
  /** Stream-leg bridge input FPS for split-output sessions. */
  encoderBridgeStreamInputFps?: number
  /** Recording-leg output queue state for split-output sessions. */
  encoderBridgeRecordingQueueDepth: number
  encoderBridgeRecordingQueueOldestFrameAgeMs?: number
  encoderBridgeRecordingQueueCapacityPressureEvents: number
  encoderBridgeRecordingQueueDroppedFrames: number
  /** Streaming-leg output queue state for split-output sessions. */
  encoderBridgeStreamQueueDepth: number
  encoderBridgeStreamQueueOldestFrameAgeMs?: number
  encoderBridgeStreamQueueCapacityPressureEvents: number
  encoderBridgeStreamQueueDroppedFrames: number
  /** Recording-leg bridge writer p95 for split-output sessions. */
  encoderBridgeRecordingWriterLoopP95Ms?: number
  /** Stream-leg bridge writer p95 for split-output sessions. */
  encoderBridgeStreamWriterLoopP95Ms?: number
  /** Recording-leg active writer work p95 for split-output sessions. */
  encoderBridgeRecordingWriterActiveP95Ms?: number
  /** Stream-leg active writer work p95 for split-output sessions. */
  encoderBridgeStreamWriterActiveP95Ms?: number
  /** Recording-leg FIFO enqueue wait p95 for split-output sessions. */
  encoderBridgeRecordingVideoToolboxFifoEnqueueP95Ms?: number
  /** Stream-leg FIFO enqueue wait p95 for split-output sessions. */
  encoderBridgeStreamVideoToolboxFifoEnqueueP95Ms?: number
  /** Recording-leg FIFO enqueue max wait for split-output sessions. */
  encoderBridgeRecordingVideoToolboxFifoEnqueueMaxMs?: number
  /** Stream-leg FIFO enqueue max wait for split-output sessions. */
  encoderBridgeStreamVideoToolboxFifoEnqueueMaxMs?: number
  encoderBridgeError?: string
  /** Which encoder the active session requested — proves hardware vs software encode. */
  encodeBackend?: EncodeBackend
  /** Linux only: every render node the VAAPI policy saw and what it did with it. */
  linuxRenderNodes?: LinuxRenderNodeDiagnostic[]
  /** Linux VAAPI only: which argument profile the session encodes with. */
  linuxVaapiArgProfile?: LinuxVaapiArgProfile
  /** Which compositor backend produced the most recent diagnostic window. */
  compositorBackend?: CompositorBackend
  /** Why the compositor had to render on CPU fallback. */
  compositorFallbackReason?: string
  /**
   * Cumulative frames rendered by the CPU compositor as the platform's expected path (no GPU
   * compositor exists off macOS). Never a fault.
   */
  compositorCpuFrames: number
  /**
   * Cumulative frames rendered by CPU FALLBACK during the active compositor run: a GPU compositor
   * was expected and not reached. Nonzero is a fault.
   */
  compositorCpuFallbackFrames: number
  /** Cumulative render ticks of the active record/stream compositor run (frame accounting). */
  compositorTicks: number
  /** Cumulative frame intervals the record/stream compositor loop missed entirely. */
  compositorTickSkipped: number
  /** Recording-leg bridge writer ticks that fed a fresh compositor frame. */
  encoderBridgeFreshFrames: number
  /** Frames the recording-leg bridge submitted to the Media Foundation encoder (Windows only). */
  encoderBridgeMfSubmittedFrames: number
  /** Writer-thread Media Foundation input-credit waits that hit the two-frame cap and skipped a frame. */
  encoderBridgeMfInputCreditTimeouts: number
  /** P95 wall time the writer thread spent waiting for a Media Foundation input credit (Windows only). */
  encoderBridgeMfInputCreditWaitP95Ms?: number | null
  /** Scalar-only state for the Windows D3D11 media authority. */
  windowsD3d11Media?: WindowsD3d11MediaDiagnostics
  websocketTransport: WebSocketTransportDiagnosticStats
  /** Cumulative HTTP image-poll request counts; the transport-honesty gate fails when these climb during a "native" preview session. */
  previewImagePollCounts: PreviewImagePollCounts
  /** True when an active recording is being compromised by a measured problem. Drives the "Recording at risk" badge. */
  recordingAtRisk: boolean
  /** Human-readable reasons backing recordingAtRisk. */
  recordingRiskReasons: string[]
  /** True when recording consumes the shared compositor output via the protected encoder-bridge path. */
  recordingProtected: boolean
  /** Startup barrier state before protected recording begins encoding. */
  recordingStartupBarrierState?: string
  recordingStartupBarrierWaitMs?: number
  recordingStartupBarrierTimeoutReason?: string
  firstSourceFrameMs?: number
  firstFullResolutionCompositorFrameMs?: number
  firstEncodedFrameMs?: number
  /** Phase timeline of the most recent session start (instant-record plan). */
  recordingStartTimeline?: RecordingTimelineSnapshot
  /** Phase timeline of the most recent stop, including finalization. */
  recordingStopTimeline?: RecordingTimelineSnapshot
  previewTargetFps?: number
  previewFrameAgeMs?: number
  previewTransport: PreviewTransport
  previewSourceFps: Record<string, number>
  previewSurfaceBacking: PreviewSurfaceBacking
  previewFramePollingSuppressed: boolean
  previewSourcePixelsPresent: boolean
  previewPresentFps?: number
  previewInputToPresentLatencyMs?: number
  previewInputToPresentLatencyP50Ms?: number
  previewInputToPresentLatencyP95Ms?: number
  previewInputToPresentLatencyP99Ms?: number
  previewCompositorFrameLag?: number
  previewRenderFrameTimeP50Ms?: number
  previewRenderFrameTimeP95Ms?: number
  previewRenderFrameTimeP99Ms?: number
  /** P95 time spent fetching latest live source frame handles for a compositor tick. */
  compositorSourceFetchP95Ms?: number
  /** P95 time spent snapshotting compositor scene/frame-store handles. */
  compositorSceneSnapshotP95Ms?: number
  /** P95 time spent fetching the latest camera frame handle. */
  compositorCameraFrameFetchP95Ms?: number
  /** P95 time spent fetching the latest screen/window frame handle. */
  compositorScreenFrameFetchP95Ms?: number
  /** P95 time spent preparing visible scene sources before Metal draw work. */
  compositorGpuPrepareP95Ms?: number
  /** P95 time spent allocating/updating live source Metal textures. */
  compositorGpuSourceTextureP95Ms?: number
  /** Cumulative live-source frames imported from IOSurface storage into Metal. */
  compositorSourceIosurfaceImportFrames: number
  /** Cumulative live-source frames imported from CVPixelBuffer storage into Metal. */
  compositorSourceCvpixelbufferImportFrames: number
  /** Cumulative live-source frames uploaded to Metal from CPU BGRA bytes. */
  compositorSourceByteUploadFrames: number
  /** Cumulative held capture frames that reused an already imported Metal texture. */
  compositorSourceCaptureTextureReuses: number
  /** Camera subset of held capture texture reuses. */
  compositorCameraSourceCaptureTextureReuses: number
  /** Screen/window subset of held capture texture reuses. */
  compositorScreenSourceCaptureTextureReuses: number
  /** Completed-command boundaries that flushed the CoreVideo Metal texture cache. */
  compositorSourceTextureCacheFlushes: number
  /** Cached capture-source CVMetalTexture/IOSurface imports retained process-wide. */
  compositorMetalCachedCaptureSourceImportsLiveCount?: number | null
  /** Peak cached capture-source imports retained process-wide. */
  compositorMetalCachedCaptureSourceImportsPeakCount?: number | null
  /** Peak bounded capture-source cache capacity observed process-wide. */
  compositorMetalCachedCaptureSourceImportsCeiling?: number | null
  /** IOSurface-backed Metal target-ring slots currently retained process-wide. */
  compositorMetalTargetRingSlotsLiveCount?: number | null
  /** Peak IOSurface-backed Metal target-ring slots retained process-wide. */
  compositorMetalTargetRingSlotsPeakCount?: number | null
  /** Peak target-ring capacity; each compositor contributes the actual hard maximum of five. */
  compositorMetalTargetRingSlotsCeiling?: number | null
  /** Encoder guards currently retaining compositor target frames. */
  encoderBridgeMetalTargetRefsInFlightLiveCount?: number | null
  /** Peak encoder guards retaining compositor target frames. */
  encoderBridgeMetalTargetRefsInFlightPeakCount?: number | null
  /** Peak bounded in-flight capacity derived from the target-ring authorities. */
  encoderBridgeMetalTargetRefsInFlightCeiling?: number | null
  /** Native-presenter cached IOSurface imports currently retained. */
  nativePreviewIosurfaceImportLiveCount?: number | null
  /** Peak native-presenter cached IOSurface imports retained. */
  nativePreviewIosurfaceImportPeakCount?: number | null
  /** Hard cached-IOSurface import bound reported by the active presenter. */
  nativePreviewIosurfaceImportCeiling?: number | null
  /** Cumulative live-source zero-copy import attempts that fell back to byte upload. */
  compositorSourceImportFailures: number
  /** Cumulative camera frames imported from IOSurface storage into Metal. */
  compositorCameraSourceIosurfaceImportFrames: number
  /** Cumulative camera frames imported from CVPixelBuffer storage into Metal. */
  compositorCameraSourceCvpixelbufferImportFrames: number
  /** Cumulative camera frames uploaded to Metal from CPU BGRA bytes. */
  compositorCameraSourceByteUploadFrames: number
  /** Cumulative camera zero-copy import attempts that fell back to byte upload. */
  compositorCameraSourceImportFailures: number
  /** Cumulative screen/window frames imported from IOSurface storage into Metal. */
  compositorScreenSourceIosurfaceImportFrames: number
  /** Cumulative screen/window frames imported from CVPixelBuffer storage into Metal. */
  compositorScreenSourceCvpixelbufferImportFrames: number
  /** Cumulative screen/window frames uploaded to Metal from CPU BGRA bytes. */
  compositorScreenSourceByteUploadFrames: number
  /** Cumulative screen/window zero-copy import attempts that fell back to byte upload. */
  compositorScreenSourceImportFailures: number
  /** P95 time spent importing/uploading source textures in the latest diagnostics window. */
  compositorSourceImportP95Ms?: number
  /** P95 time spent waiting for the Metal command buffer to complete. */
  compositorGpuCommandWaitP95Ms?: number
  /** P95 total time spent in the Metal compose call. */
  compositorGpuTotalP95Ms?: number
  /** P95 time spent publishing the completed compositor frame to the shared store. */
  compositorFrameStorePublishP95Ms?: number
  /** P95 wall-clock interval between compositor ticks. */
  compositorTickGapP95Ms?: number
  /** Max wall-clock interval between compositor ticks in the latest diagnostics window. */
  compositorTickGapMaxMs?: number
  /** P95 time spent refreshing cached live source handles outside the render block. */
  compositorLiveSourceRefreshP95Ms?: number
  /** P95 time spent updating preview-surface progress outside the render block. */
  compositorPreviewSurfaceProgressP95Ms?: number
  /** P95 time spent updating compositor progress outside the render block. */
  compositorStatusProgressP95Ms?: number
  /** Compositor ticks that skipped preview-surface progress because the lock was busy. */
  compositorPreviewSurfaceLockContentions: number
  /** Compositor ticks that skipped compositor progress because the lock was busy. */
  compositorStatusLockContentions: number
  /** Compositor ticks where camera source try-lock was busy and the cached camera frame was reused. */
  compositorCameraSourceTryLockMisses: number
  /** Compositor ticks where screen/window source try-lock was busy and the cached screen/window frame was reused. */
  compositorScreenSourceTryLockMisses: number
  /** Bounded blocking camera refreshes after source-store contention or visibly stale cached camera frames. */
  compositorCameraSourceBlockingRefreshes: number
  /** Bounded blocking screen/window refreshes after source-store contention or visibly stale cached screen/window frames. */
  compositorScreenSourceBlockingRefreshes: number
  /** Compositor ticks that served a camera frame the capture pipeline replaced since the previous tick. */
  compositorCameraSourceFreshServes: number
  /** Compositor ticks that re-served the identical camera frame handle (producer delivered nothing new). */
  compositorCameraSourceHeldServes: number
  /** Oldest capture age (ms) of any camera frame the compositor served. */
  compositorCameraSourceServedAgeMaxMs: number
  /** Compositor ticks that served a fresh screen/window frame. */
  compositorScreenSourceFreshServes: number
  /** Compositor ticks that re-served the identical screen/window frame handle. */
  compositorScreenSourceHeldServes: number
  /** Oldest capture age (ms) of any screen/window frame the compositor served. */
  compositorScreenSourceServedAgeMaxMs: number
  /**
   * The pipeline stage the backend's capture-health monitor currently
   * declares degraded ('camera-delivery' / 'screen-delivery' /
   * 'compositor-render'); absent while
   * healthy. Nullable for defense in depth against the serde-null trap.
   */
  capturePipelineDegradedStage?: string | null
  /** Recovery fields are omitted while idle; null remains tolerated at the renderer boundary. */
  captureRecoveryPhase?: CaptureRecoveryPhase | null
  captureRecoverySource?: CaptureRecoverySource | null
  captureRecoveryAttempts?: number | null
  captureRecoveryLastError?: string | null
  captureRecoveryLastDurationMs?: number | null
  previewRepeatedFrames: number
  /** Pictures per second the compositor was late with (never a still picture). */
  previewLateFps?: number
  previewSurfaceResizeCount: number
  previewLatencyMs?: number
  previewDroppedFrames: number
  previewCameraFrameAgeMs?: number
  previewCameraSourceFps?: number
  previewCameraDroppedFrames: number
  /** AVFoundation didOutput callbacks observed before local validation/publication. */
  previewCameraCaptureCallbackCount: number
  /** AVFoundation didDrop callbacks, excluding locally rejected didOutput samples. */
  previewCameraDidDropCallbackCount: number
  /** Camera frames successfully published to the source FrameStore. */
  previewCameraFrameStorePublications: number
  /** Age of the latest AVFoundation didOutput callback, whether or not it published. */
  previewCameraCaptureCallbackAgeMs?: number
  /** Latest camera FrameStore sequence visible to consumers. */
  previewCameraLatestSequence?: number
  /** FourCC delivered by the latest valid AVFoundation sample. */
  previewCameraCapturePixelFormat?: string
  previewCameraDropReasons: PreviewCameraDropReasonStats
  previewCameraSurfaceBacking: PreviewSourceSurfaceBackingStats
  /** Latest native camera state reported by the AVFoundation preview source. */
  previewCameraState?: PreviewCameraState
  /** Native AVFoundation unique ID for the selected camera. */
  previewCameraDeviceUniqueId?: string
  /** Latest native camera status message, including permission/device-missing reasons. */
  previewCameraStatusMessage?: string
  /** Camera capture width requested by layout/output policy. */
  previewCameraRequestedWidth?: number
  /** Camera capture height requested by layout/output policy. */
  previewCameraRequestedHeight?: number
  /** Latest actual camera frame width received from AVFoundation. */
  previewCameraActualWidth?: number
  /** Latest actual camera frame height received from AVFoundation. */
  previewCameraActualHeight?: number
  /** Selected native AVFoundation format width. */
  previewCameraSelectedFormatWidth?: number
  /** Selected native AVFoundation format height. */
  previewCameraSelectedFormatHeight?: number
  /** Selected native AVFoundation format minimum FPS. */
  previewCameraSelectedFormatMinFps?: number
  /** Selected native AVFoundation format maximum FPS. */
  previewCameraSelectedFormatMaxFps?: number
  /** Native AVFoundation camera whose capability matrix was sampled. */
  previewCameraCapabilityDeviceId?: string
  /** Structured AVFoundation camera format matrix: one entry per resolution/fps range. */
  previewCameraCapabilityFormats: CameraCapabilityFormat[]
  /** Human-readable reason the camera capability matrix could not be sampled. */
  previewCameraCapabilityError?: string
  /** P95 interval between AVFoundation camera sample callbacks. */
  previewCameraCaptureGapP95Ms?: number
  /** P99 interval between AVFoundation camera sample callbacks. */
  previewCameraCaptureGapP99Ms?: number
  /** Max interval between AVFoundation camera sample callbacks. */
  previewCameraCaptureGapMaxMs?: number
  /** P95 interval between AVFoundation camera sample presentation timestamps. */
  previewCameraSamplePtsGapP95Ms?: number
  /** P99 interval between AVFoundation camera sample presentation timestamps. */
  previewCameraSamplePtsGapP99Ms?: number
  /** Max interval between AVFoundation camera sample presentation timestamps. */
  previewCameraSamplePtsGapMaxMs?: number
  /** P95 time spent locking the AVFoundation camera CVPixelBuffer base address. */
  previewCameraPixelBufferLockP95Ms?: number
  /** P95 time spent copying BGRA rows out of the AVFoundation camera sample. */
  previewCameraRowCopyP95Ms?: number
  /** P95 wall time spent publishing the copied camera frame to the source frame store. */
  previewCameraPublishP95Ms?: number
  /** Bytes copied for the latest native camera capture frame. */
  previewCameraFrameBytes: number
  previewScreenFrameAgeMs?: number
  previewScreenSourceFps?: number
  previewScreenDroppedFrames: number
  /** ScreenCaptureKit callbacks observed before status/image validation. */
  previewScreenCaptureCallbackCount: number
  /** Screen frames successfully published to the source FrameStore. */
  previewScreenFrameStorePublications: number
  /** Age of the latest ScreenCaptureKit callback, including non-complete statuses. */
  previewScreenCaptureCallbackAgeMs?: number
  /** Latest screen FrameStore sequence visible to consumers. */
  previewScreenLatestSequence?: number
  previewScreenFrameStatuses: PreviewScreenFrameStatusStats
  previewScreenSurfaceBacking: PreviewSourceSurfaceBackingStats
  /** Latest native ScreenCaptureKit status message, including permission/startup errors. */
  previewScreenMessage?: string
  /** Native ScreenCaptureKit source width selected for the live screen/window source. */
  previewScreenNativeWidth?: number
  /** Native ScreenCaptureKit source height selected for the live screen/window source. */
  previewScreenNativeHeight?: number
  /** Width requested from ScreenCaptureKit after production capture policy selection. */
  previewScreenRequestedWidth?: number
  /** Height requested from ScreenCaptureKit after production capture policy selection. */
  previewScreenRequestedHeight?: number
  /** Actual latest ScreenCaptureKit frame width received from CoreVideo. */
  previewScreenActualWidth?: number
  /** Actual latest ScreenCaptureKit frame height received from CoreVideo. */
  previewScreenActualHeight?: number
  /** Whether the latest ScreenCaptureKit frame retained a zero-copy source handle. */
  previewScreenIosurfaceAvailable?: boolean
  /** Whether the latest Windows Graphics Capture frame retained its D3D11 source texture. */
  previewScreenD3d11TextureAvailable?: boolean
  /** P95 interval between ScreenCaptureKit screen sample callbacks. */
  previewScreenCaptureGapP95Ms?: number
  /** Max interval between ScreenCaptureKit screen sample callbacks. */
  previewScreenCaptureGapMaxMs?: number
  /** P95 time spent locking the ScreenCaptureKit CVPixelBuffer base address. */
  previewScreenPixelBufferLockP95Ms?: number
  /** P95 time spent copying BGRA rows out of the ScreenCaptureKit sample. */
  previewScreenRowCopyP95Ms?: number
  /** P95 wall time spent publishing the copied screen frame to the source frame store. */
  previewScreenPublishP95Ms?: number
  /** Bytes copied for the latest native screen capture frame. */
  previewScreenFrameBytes: number
  /** ScreenCaptureKit queue depth requested for the live screen source. */
  previewScreenCaptureQueueDepth: number
  /** CPU buffers currently owned by the camera/screen stores and spare pools. */
  previewSourceFrameBufferCount: number
  /** CPU bytes currently owned by the camera/screen stores and spare pools. */
  previewSourceFrameBytes: number
  previewSourceFrameDroppedFrames: number
  micCapturedFrames?: number
  micDroppedFrames: number
  /** Fraction of expected audio sample-frames actually captured during the run (live); below ~0.95 signals a mic capture gap. */
  micCaptureCoverage?: number
  /** Live mic meter (0-1, dB-scaled) from the active session's own capture
   * frames; absent when no session is live. Drives the Studio mixer. */
  micLiveLevel?: number
  micLivePeakDb?: number
  /** System audio live meter (0-1, dB-scaled); absent while no system source
   * is attached (plan 069). */
  systemAudioLiveLevel?: number | null
  systemAudioLivePeakDb?: number | null
  systemAudioCapturedFrames?: number | null
  /** True while a system audio source is attached to the session audio bus. */
  systemAudioActive?: boolean | null
  /** Samples the mix limiter pulled under its ceiling this session. */
  audioMixClippedSamples?: number | null
  deviceDisconnected: boolean
  backendRssBytes?: number
  activeFfmpegProcesses: number
  activeFfprobeProcesses: number
  ffmpegCaptureActive: boolean
  ffmpegFinalizingActive: boolean
  ffmpegMaintenanceRunning: boolean
  ffmpegMaintenanceCancelRequested: boolean
  ffmpegMaintenanceDeferredReason?: string
  duplicateCaptureSources: string[]
  sourceRegistry: SourceRegistrySnapshot
  bottleneck: DiagnosticBottleneck
  updatedAt: string
}

export type HealthLevel = 'info' | 'warn' | 'error'
export type SystemPermissionPane = 'privacy' | 'screen-recording' | 'camera' | 'microphone'

// Mirrors Electron systemPreferences.getMediaAccessStatus return values, plus
// 'unknown' for errors where it cannot be read and 'not-applicable' for Linux,
// where Electron has no such API and no OS-level camera/mic grant exists (the
// permission chips hide themselves for it instead of showing an unknown state).
export type MediaAccessStatus =
  | 'not-determined'
  | 'granted'
  | 'denied'
  | 'restricted'
  | 'unknown'
  | 'not-applicable'

export interface MediaAccessSnapshot {
  camera: MediaAccessStatus
  microphone: MediaAccessStatus
  /** Screen & System Audio Recording (plan 203 S2): the exact TCC value on
   * macOS; 'not-applicable' on Windows (no per-app screen grant) and Linux
   * (portal consent per capture). */
  screen: MediaAccessStatus
}

/** The screen request's outcome (plan 203 S2). macOS never answers the first
 * Screen Recording prompt in place: the user flips the switch in System
 * Settings, so `status` is usually still 'not-determined' right after the
 * request and the grant watcher restarts capture when it lands. */
export interface ScreenAccessResult {
  status: MediaAccessStatus
  granted: boolean
  /** True only when a fresh grant already restarted the capture backend. */
  restarted: boolean
  staleBackend?: BackendRestartBoundary
}

/** `recheckPermissionGrants` (plan 203 S2): whether a late grant (noticed
 * past the watcher's window, on focus) restarted capture just now. */
export interface PermissionRecheckResult {
  restarted: boolean
}

export type RelaunchForPermissionRefusal = 'capture-active' | 'backend-busy'

/** `relaunchForPermission` (plan 203 S2): false with a reason when a recording,
 * livestream or capture start is in flight; true once the app is relaunching. */
export interface RelaunchForPermissionResult {
  relaunched: boolean
  reason?: RelaunchForPermissionRefusal
}

export interface HealthEvent {
  id: string
  sessionId?: string | null
  level: HealthLevel
  code: string
  message: string
  permissionPane?: SystemPermissionPane | null
  createdAt: string
}

export interface SessionLogEntry {
  id: string
  sessionId: string
  level: HealthLevel
  code: string
  message: string
  sourceId?: string | null
  permissionPane?: SystemPermissionPane | null
  createdAt: string
}

/** Where a moment came from (plan 068 D6). */
export type ClipMomentSource = 'voice' | 'manual' | 'chat'

/** A clip-worthy time range: a mark the streamer placed, or a chat spike,
 * snapped to captions. */
export interface ClipMoment {
  startMs: number
  endMs: number
  reason: string
  excerpt: string
  /** Omitted by an older backend, so a missing source reads as chat. */
  source?: ClipMomentSource
}

/** Who placed a clip mark: a spoken "clip that" or the Mark clip control. */
import type { MarkerContext, MarkerRelayCommand, MarkerRelayResult } from './session-markers'
import type {
  NotificationActRequest,
  NotificationPopUp,
  NotificationsSnapshot
} from './notifications-relay'
import type { BannerRelayCommand, BannerSummary } from './banner-commands'
export type * from './session-markers'

export type ClipMarkSource = 'voice' | 'manual'

/** The two clip lengths a press may ask for (plan 199): today's 30-second
 * clip and the 1-minute clip. The values live in `shared/clip-marks.ts`
 * (`CLIP_LENGTHS`), mirrored from `replay_buffer::CLIP_LENGTHS`. */
export type ClipLength = 30 | 60

/** `clip.mark` params (plan 199): no `seconds` is today's 30-second clip. */
export interface ClipMarkParams {
  seconds?: ClipLength
}

/** One persisted clip mark at a recording-file time (plan 068 D6). */
export interface ClipMark {
  id: string
  sessionId: string
  atSeconds: number
  source: ClipMarkSource
  /** The spoken phrase for a voice mark. Omitted, never null. */
  phrase?: string
  createdAt: string
  /** How far back the moment reaches (plan 199 D8): the press's clip
   * length. Absent on every mark made before plan 199, which reads as 30 s. */
  lookbackSeconds?: number
}

/** `clip.marked` event and the `clip.mark` reply. `saved: false` carries a
 * reason code (`recording-off`): the moment was heard but nothing was kept. */
export interface ClipMarkedEvent {
  sessionId?: string
  showId?: string
  markerId?: string
  atSeconds: number
  source: ClipMarkSource
  saved: boolean
  reason?: string
  /** L2: why a cloud clip was refused while its mark was kept, in words. */
  detail?: string
}

/** Stream Manager → main renderer: mark a clip now (plan 068 D6). */
export interface ClipMarkCommand {
  requestId: string
  /** Plan 199: the clip's length; absent is today's 30 s. */
  seconds?: ClipLength
}

/** Show who followed (plan 071, S2): reconnect a platform with its follow
 * permission. Only Twitch needs one today. */
export interface FollowNamesCommand {
  requestId: string
  platform: 'twitch'
}

/** The platforms the Stream Manager can reconnect for a missing permission
 * (plan 140, S5). The list lives in `shared/platform-scopes.ts`. */
export type ScopeReconnectPlatform = Extract<StreamPlatform, 'twitch' | 'kick'>

/** Stream Manager → main: reconnect Twitch or Kick asking for every optional
 * permission, so Buddy can remove messages (plan 140, S5). Main picks the
 * scopes; the window only names the platform. */
export interface ScopeReconnectCommand {
  requestId: string
  platform: ScopeReconnectPlatform
}

/** `cloud` from `/api/ai/capabilities` and `GET /api/cloud/allowance` (plan 185). */
export interface AiCapabilitiesCloud {
  enabled: boolean
  secondsPerMonth: number
  secondsUsed: number
  overageSeconds: number
  resetAt?: string
  talkShows: boolean
  guestsOnStage?: number
  roomSize?: number
  recordingRetentionDays?: number
}

export interface AiCapabilities {
  /** Optional during rolling web deployments. Missing must fail closed when captions are enabled. */
  captions?: {
    available: boolean
    preferredTransport: CaptionTransport | null
    reasonCode:
      | 'ai-disabled'
      | 'ai-user-disabled'
      | 'captions-disabled'
      | 'captions-invalid-config'
      | 'captions-monthly-quota-exhausted'
      | 'captions-not-configured'
      | 'cloud-ai-premium-required'
      | 'ready-chunked-realtime-disabled'
      | 'ready-chunked-realtime-unconfigured'
      | 'ready-realtime'
    monthlySecondsLimit?: number | null
    remainingSeconds?: number | null
    realtime: {
      available: boolean
      configured: boolean
      disabled: boolean
      model: string
    }
    chunked: {
      available: boolean
      configured: boolean
      model: string
    }
  }
  /** Clean cut (plan 119, docs/clean-cut-contract.md part B). Older servers
   * omit it, which means Clean cut is not available. `reasonCode` is open. */
  cleanCut?: {
    supported: boolean
    available: boolean
    reasonCode: string | null
    maxChunkSeconds?: number
    maxChunkBytes?: number
    monthlySecondsLimit: number | null
    remainingSeconds: number | null
    modes?: string[]
    workflowKind?: string
  }
  /** The Buddy routes (plan 164): the tick contract the web speaks and
   * whether avatar generation is on, with today's remaining count. Older
   * servers omit the block: Generate stays off. */
  cohost?: {
    tick?: number
    /** Plan 225 D10: 1 when this user may call the memory route; the
     * desktop keeps queued passes for later otherwise. */
    memory?: number
    avatar?: {
      enabled: boolean
      remainingToday: number
      dailyLimit: number
    }
    /** Pet creation (plan 168 Phase F): Basic is `{ enabled: false, 0, 0 }`;
     * older servers omit it and the creator stays off. */
    pet?: {
      enabled: boolean
      creationsRemainingThisMonth: number
      monthlyLimit: number
    }
    /** The account Buddy library (plan 170 D9): `enabled` when signed in and
     * the web's library store is configured (creating still follows
     * `avatar.enabled`). Older servers omit it: the library is off. */
    buddyLibrary?: {
      enabled: boolean
      count: number
      limit: number
      /** Plan 172 D8: alive packs and imports sync (the web's storage is
       * S3). Older servers omit it: nothing uploads. */
      alive?: boolean
    }
  }
  entitlement: {
    checkedAt: string
    cloudAi: boolean
    expiresAt: string
    isPremium: boolean
    subscriptionStatus: string
    tier: string
  }
  /** The paid plan (plan 185 D2): `{ id: 'max', name: 'Max' }`. Absent for
   * Basic and on older web deploys. `id` is open: an unknown plan is still
   * Premium. */
  plan?: {
    id: string
    name: string
  }
  /** Cloud hours and talk-show limits (plan 185 wire shape, plan 184).
   * Absent for Basic and on older web deploys, which means no cloud. The
   * same block is the whole answer of `GET /api/cloud/allowance`. */
  cloud?: AiCapabilitiesCloud
  features: {
    /** Clean cut kill switch off and its provider configured; older servers omit it. */
    cleanCutEnabled?: boolean
    cloudAiEnabled: boolean
    /** The Buddy command parser route is on (plan 140 S8); older servers omit it. */
    cohostCommandEnabled?: boolean
    gatewayConfigured: boolean
    modelTestingEnabled: boolean
    multipartAudioJobsEnabled: boolean
    objectBackedJobsEnabled: boolean
    transcriptJobsEnabled: boolean
    uploadTicketsEnabled: boolean
  }
  generatedAt: string
  limits: {
    dailyJobs: number
    maxAudioBytes: number | null
    maxAudioMegabytes: number | null
    maxOutputTokens: number | null
    maxTranscriptCharacters: number
    monthlyJobs: number
  }
  models: {
    allowedTextModelCount: number
    allowedTextModelsConfigured: boolean
    defaultTextModel: string | null
    fallbackTextModels: string[]
  }
  objectStorage: {
    deleteConfigured: boolean
    downloadConfigured: boolean
    provider: string | null
    providerError: string | null
    proofConfigured: boolean
    proofTtlMs: number | null
    uploadConfigured: boolean
  }
  readiness: {
    access: {
      cloudAiEntitled: boolean
      globallyDisabled: boolean
    }
    gateway: {
      configError: string | null
      configured: boolean
    }
    objectStorage: {
      deleteConfigError: string | null
      downloadConfigError: string | null
      proofConfigError: string | null
      providerError: string | null
      uploadConfigError: string | null
    }
    transcription: {
      configError: string | null
      configured: boolean
    }
    worker: {
      configError: string | null
      configured: boolean
      queuedJobDelayMs: number
      recentlyRanAt: string | null
      runningJobTimeoutMs: number
      status: 'unknown' | 'unconfigured' | string
    }
  }
  transcription: {
    configured: boolean
    configError: string | null
    maxAudioBytes: number | null
    maxAudioMegabytes: number | null
    requestTimeoutMs: number | null
  }
  workflow: {
    inputModes: Array<{
      enabled: boolean
      kind: 'multipart-audio' | 'stored-audio-object' | 'transcript' | string
    }>
    kind: string
    outputs: string[]
    // Per-kind generation contract (videorc-web PR #1); absent on older servers.
    supportsOutputsFilter?: boolean
    supportsTone?: boolean
    supportsTitleVariants?: boolean
    supportsChatContext?: boolean
    supportsSocialPosts?: boolean
    supportsHighlightTimestamps?: boolean
  }
}

export interface AiQuotaStatus {
  access: {
    allowed: boolean
    code: string | null
    message: string | null
    status: number | null
  }
  entitlement: {
    cancelAtPeriodEnd: boolean
    checkedAt: string
    cloudAi: boolean
    currentPeriodEnd: string | null
    expiresAt: string
    isPremium: boolean
    subscriptionStatus: string
    tier: string
  }
  generatedAt: string
  monthly: {
    limit: number
    remaining: number
    resetAt: string
    used: number
  }
  today: {
    limit: number
    remaining: number
    resetAt: string
    used: number
  }
}

export interface AiJobSnapshot {
  artifacts?: {
    creatorIntelligence: unknown
    publishPack: unknown
    transcript: { text: string } | null
    transcriptionMetadata: unknown
  }
  clientRequestId: string | null
  completedAt: string | null
  costEstimateCents: number | null
  createdAt: string
  errorCode: string | null
  errorMessage: string | null
  fallbackModels: string[]
  id: string
  inputTokens: number | null
  model: string | null
  outputJson: unknown
  outputTokens: number | null
  provider: string
  runAttempts: number
  sessionClientId: string
  startedAt: string | null
  status: string
  workflowKind: string
}

export type AiArtifactKind =
  | 'audio-extract'
  | 'transcript'
  | 'title-description'
  | 'summary'
  | 'chapters'
  | 'highlights'
  | 'social-posts'
  | 'smart-zoom'
  | 'noise-cleanup'
  | 'silence-removal'
  | 'health-assistant'
export type AiArtifactStatus = 'ready' | 'pending-consent' | 'failed'

export interface AiArtifact {
  id: string
  sessionId: string
  kind: AiArtifactKind
  status: AiArtifactStatus
  content: unknown
  filePath?: string | null
  createdAt: string
}

export interface SessionListItem {
  id: string
  title: string
  startedAt: string
  endedAt?: string
  status: string
  mode: string
  outputPath?: string
  mp4Path?: string
  streamPreset?: string
  container?: RecordingContainer
  durationMs?: number
  /** Size of the visible file — live while it exists, last-known when missing. */
  fileSizeBytes?: number
  /** "Screen + Camera" etc. (derived layout preset; stream preset when stream-only). */
  sceneLabel?: string
  qualityStatus?: GateStatus | null
  healthEventCount: number
  sessionLogCount: number
  aiArtifactCount: number
  readyAiArtifactKinds?: AiArtifactKind[]
  commentCount: number
  /** Present only for managed derivatives created from another Library session. */
  derivedFromSessionId?: string
  sourceTitle?: string
  processingKind?: 'noise-cleanup'
  /** Present only on a derived row Clean cut rendered (plan 119 S13): the
   * source session and the mode. `processingKind` stays absent for these rows. */
  cleanCutOfSessionId?: string
  cleanCutMode?: CleanCutMode
  /** Background MP4 finalization (instant-record P2); absent for legacy rows. */
  finalizationState?: RecordingFinalizationState
  /** Live export progress from the backend registry (only while finalizing). */
  finalizationProgressPercent?: number
  finalizationError?: string
  /** Plan 157: every file of one separate-source take shares the Combined
   * session's id here; absent on ordinary rows. */
  takeId?: string
  /** Which file of the take this row is (plan 157); absent on ordinary rows. */
  recordingRole?: RecordingRole
  /** The camera's name on a camera row, when the take has more than one
   * (plan 279 M7). */
  sourceLabel?: string
  /** A take that ended early (a crash, a killed backend, a power loss, or a
   * recording that failed mid-take): `recovered` once its MKV became an MP4,
   * `failed` when that did not work. Absent on every other row. */
  interruptionRecovery?: InterruptionRecovery
  /** W135: a take's Screen or Camera file that ended before Stop because the
   * computer couldn't keep up; `durationMs` is where it ended. */
  endedEarly?: SeparateFileEndedEarly
  /** W424: sound this take lost because the computer was too busy, in ms.
   * Absent when nothing worth a word is missing. */
  soundMissingMs?: number
  /** W50: recorded with the camera and the screen both off. Absent on every
   * other row. */
  voiceOnly?: boolean
}

export interface SeparateFileEndedEarly {
  /** The take's Combined recording ran to its Stop and is saved. */
  mainRecordingComplete: boolean
}

export type InterruptionRecovery = 'recovered' | 'failed'

/** Progress of a background recording finalization job (`recording.finalization`). */
export interface RecordingFinalizationEvent {
  sessionId: string
  state: RecordingFinalizationState
  progressPercent?: number
  mp4Path?: string
  outputPath?: string
  durationMs?: number
  fileSizeBytes?: number
  error?: string
  /** Set when this job finished an interrupted take's recovery. */
  interruptionRecovery?: InterruptionRecovery
  updatedAt: string
}

/** Backwards-compatible name for renderer consumers while the Library model
 * remains a summary. It intentionally has no history arrays. */
export type SessionSummary = SessionListItem

export interface SessionListParams {
  cursor?: string
  limit?: number
}

export interface SessionListPage {
  items: SessionListItem[]
  nextCursor?: string
}

export interface SessionDetailListParams {
  sessionId: string
  cursor?: string
  limit?: number
}

export interface SessionHealthEventsPage {
  events: HealthEvent[]
  nextCursor?: string
}

export interface SessionLogsPage {
  entries: SessionLogEntry[]
  nextCursor?: string
}

export interface SessionAiArtifactsPage {
  artifacts: AiArtifact[]
  nextCursor?: string
}

export interface SessionDetails {
  healthEvents: HealthEvent[]
  sessionLogs: SessionLogEntry[]
}

export interface SessionStorageTotals {
  count: number
  totalBytes: number
}

/** Renderer-safe handle for a durable Library delete. Electron main resolves
 * the operation id over its admin backend channel immediately before Trash. */
export interface SessionDeletionOperation {
  operationId: string
  sessionId: string
  pathCount: number
  blockedPathCount: number
}

/** Backend result after Electron reports which Trash moves, if any, failed. */
export interface SessionDeletionCompletion {
  sessionId: string
  deleted: boolean
  pendingPaths: string[]
}

export interface SessionCommentsListParams {
  sessionId: string
  cursor?: string
  limit?: number
}

export const DEFAULT_SESSION_COMMENTS_PAGE_LIMIT = 200

export function normalizeSessionCommentsListParams(
  params: SessionCommentsListParams
): SessionCommentsListParams & { limit: number } {
  return {
    ...params,
    limit: params.limit ?? DEFAULT_SESSION_COMMENTS_PAGE_LIMIT
  }
}

export interface SessionCommentsPage {
  messages: LiveChatMessage[]
  nextCursor?: string
}

/** One session's History view from the backend (`sessions.comments.history`,
 * plan 220 S1.6a): the newest saved messages (at most 2,000 and 8 MB), the
 * latest send operation, and the saved stats. `audience` and `chatTotals` are
 * null when the session has none. */
export interface SessionCommentsHistory {
  sessionId: string
  messages: LiveChatMessage[]
  latestSendOperation?: CommentsSendOperation
  viewers: ViewerSample[]
  audience: AudienceSnapshot | null
  chatTotals: SessionChatTotals | null
}

export type StreamScreenStatus = 'ready' | 'missing'

export interface StreamScreen {
  id: string
  name: string
  imagePath: string
  thumbnailPath?: string
  sortOrder: number
  status: StreamScreenStatus
  createdAt: string
  updatedAt: string
}

export interface ImportScreenImageParams {
  path: string
  ffmpegPath?: string
}

export interface ScreenIdParams {
  screenId: string
}

// --- Hide screen (plan 210 S7) ---
/** Who hid the screen: the streamer, or the password-manager list on their behalf. */
export type ScreenPrivacyReason = 'you' | 'password-manager'

/**
 * Hide screen state, in memory only and cleared at launch. `screen.privacy.get`
 * returns it; `screen.privacy.changed` carries it on every hide and show.
 * Absent fields are omitted by the backend, never `null`.
 */
export interface ScreenPrivacy {
  /** Native process transition generation; absent on older backends. */
  generation?: number
  hidden: boolean
  /** RFC 3339, the moment of the hide; present only while hidden. */
  since?: string
  reason?: ScreenPrivacyReason
  /** Why `screen.hide` would be refused right now (a legacy FFmpeg session). */
  unavailable?: string
}

export interface ScreenHideParams {
  reason: ScreenPrivacyReason
}
// --- end Hide screen (plan 210 S7) ---

// --- Videorc Camera (plan 214 A4) ---
/**
 * Where the camera is. `off` is only ever a healthy camera that is off; a
 * platform report (`needs-approval`, `needs-setup`, a failure) outranks the
 * switch.
 */
export type VirtualCameraState =
  | 'off'
  | 'installing'
  | 'needs-approval'
  | 'needs-setup'
  | 'ready'
  | 'streaming'
  | 'unavailable'

/**
 * What main reports about the platform's half of the camera: the macOS
 * extension's activation (B3) or the Windows setup step (C2). Never guessed
 * by the backend; absent until main reports.
 */
export type VirtualCameraPlatformStep =
  | 'installing'
  | 'needs-approval'
  | 'needs-reboot'
  | 'ready'
  | 'failed'
  | 'needs-setup'
  | 'setting-up'
  | 'unsupported'

/**
 * Videorc Camera's status. `virtualCamera.status` and `virtualCamera.set`
 * return it; `virtualCamera.changed` carries it on every change. Absent
 * fields are omitted by the backend, never `null`.
 */
export interface VirtualCameraStatus {
  /** The saved switch (D4). */
  on: boolean
  /** Whether the camera can run on this computer at all. */
  available: boolean
  state: VirtualCameraState
  /** Apps holding the camera, when the platform can count them (D13). */
  viewers?: number
  platformStep?: VirtualCameraPlatformStep
  /** Plain copy for the status line, present when there is something to say. */
  message?: string
  /**
   * Plan 249 S23: present only while a room's Program preview owns the camera
   * (a reconstruction, never the encoded stream); absent means the Studio program.
   */
  source?: VirtualCameraSource
}

/** Plan 249 S23: what Videorc Camera shows while a room's Program preview owns it. */
export type VirtualCameraSource = 'room-program-preview' | 'room-program-paused'

/** Plan 255 D11: how the sender reaches this computer; it sets the SRT receive latency. */
export type SrtInputConnection = 'cableOrThisComputer' | 'wifi' | 'internet'

/** What the SRT Camera shows (plan 255 D7, D8, D12). */
export type SrtCameraSignal = 'waiting' | 'receiving' | 'holding' | 'unsupportedCodec'

/** Why the last sender was turned away (plan 255 D14, D17). */
export type SrtSenderRefusal = 'wrongPassphrase' | 'secondSender'

/** The SRT Camera's live state. `detail` is the camera's detail line (D17). */
export interface SrtCameraStatus {
  /** The port is open: a scene in use holds the camera (D16). */
  listening: boolean
  signal: SrtCameraSignal
  width?: number
  height?: number
  fps?: number
  codec?: string
  refusal?: SrtSenderRefusal
  /** A sender is connected, sending or not (a pairing check sends nothing). */
  senderConnected: boolean
  /** Counts the senders accepted since the camera started; names the current or last one. */
  senderSession: number
  /** Frames decoded from that sender. Changes alone are not announced. */
  framesDecoded: number
  detail: string
}

/**
 * The SRT input setting and its camera (plan 255). `srtInput.get`, `.set` and
 * `.renewPassphrase` return it; `srtInput.changed` carries it on every change.
 * `supported` is false off macOS (D9): the setting is absent there.
 */
export interface SrtInputState {
  supported: boolean
  enabled: boolean
  port: number
  connection: SrtInputConnection
  latencyMs: number
  passphrase: string
  cameraId: string
  cameraName: string
  status: SrtCameraStatus
}

export interface SrtInputSetParams {
  enabled?: boolean
  port?: number
  connection?: SrtInputConnection
}

/** `camera.lowLight.get` (issue #1066). */
export interface CameraLowLightParams {
  cameraId: string
}

/** `camera.lowLight.set` (issue #1066): saved per camera, written to the device now. */
export interface CameraLowLightSetParams {
  cameraId: string
  compensation: boolean
}

/**
 * A camera's low-light compensation (issue #1066). On, the camera may drop to
 * half its frame rate to brighten a dim picture; off (the default), it keeps
 * its frame rate. `supported` is false off Windows and on cameras without the
 * control.
 */
export interface CameraLowLightState {
  cameraId: string
  supported: boolean
  compensation: boolean
}

export interface VirtualCameraSetParams {
  on: boolean
}

/** `virtualCamera.platform.report` (admin socket only): main's report. */
export interface VirtualCameraPlatformReportParams {
  platformStep: VirtualCameraPlatformStep
  message?: string
}

/**
 * Plan 214 E: what the Output page and Health ask main to do for the camera.
 * `open-approval-settings` and `remove` are macOS's (B3); `set-up` is
 * Windows' one elevated setup (C2) and `load-module` Linux's `pkexec`
 * load (D1).
 */
export type VirtualCameraAction = 'open-approval-settings' | 'remove' | 'set-up' | 'load-module'

/**
 * Videorc Camera in the support bundle (plan 214 E3): the switch, the state,
 * the platform's step and the count of apps. Never the message: a platform's
 * words can carry a path. The counters ride in the backend's own diagnostics.
 */
export type VirtualCameraBundleLine = Pick<
  VirtualCameraStatus,
  'on' | 'available' | 'state' | 'platformStep' | 'viewers'
>

/** Main's answer to one action; `message` is plain copy when it refused or failed. */
export interface VirtualCameraActionResult {
  ok: boolean
  message?: string
}
// --- end Videorc Camera (plan 214 A4) ---

export interface RenameScreenParams {
  screenId: string
  name: string
}

export interface ReorderScreensParams {
  screenIds: string[]
}

/**
 * Linux (plan 257 S18): Electron's password store for this run. Chromium
 * picks it once at launch, so a keyring installed later needs a restart.
 */
export interface LinuxKeyringStatus {
  /** `safeStorage.getSelectedStorageBackend()`: gnome_libsecret, kwallet6, basic_text, unknown. */
  backend: string
  /** True when Videorc can seal sign-in and folder grants with it. */
  available: boolean
  /** The `--password-store` the person passed at launch, when they did. */
  userPasswordStore: string | null
}

/** A well-known D-Bus name on the session bus (plan 257 S18). */
export type LinuxBusServiceState = 'running' | 'activatable' | 'missing' | 'unknown'

export interface LinuxPortalCheck {
  /** `org.freedesktop.portal.Desktop`, the portal frontend. */
  frontend: LinuxBusServiceState
  /** ScreenCast's version; absent when no portal backend offers it. */
  screenCastVersion?: number
  /** The `org.freedesktop.impl.portal.desktop.*` backends on the bus (`hyprland`, `gtk`). */
  backends: string[]
  /** Why ScreenCast could not be read, for support bundles. */
  detail?: string
}

export interface LinuxDeviceGroupCheck {
  /** `video` or `render`. */
  name: string
  exists: boolean
  /** This run carries the group; `usermod -aG` counts only after logging in again. */
  member: boolean
  /** Device nodes the group guards (`/dev/video*`, `/dev/dri/renderD*`). */
  devices: number
  /** How many of them open read-write (the seat ACL can grant this without the group). */
  accessible: number
}

/** `diagnostics.linuxDesktop` (plan 257 S18): what this Linux desktop is missing. */
export interface LinuxDesktopCheck {
  /** `org.freedesktop.secrets`: GNOME Keyring, KWallet, KeePassXC. */
  secretService: LinuxBusServiceState
  portal: LinuxPortalCheck
  groups: LinuxDeviceGroupCheck[]
  /** `XDG_CURRENT_DESKTOP`. */
  currentDesktop?: string
  /** Left alone since a probe of it never came back; absent when it is not. */
  graphicsCardLockedOut?: boolean
}

export interface RuntimeInfo {
  /** The running app version (`app.getVersion()`), shown in Settings → About. */
  version: string
  platform: string
  arch: string
  osRelease: string
  gpuDevices: RuntimeGpuDevice[]
  /** True when Videorc is running with hardware acceleration disabled — via
   * VIDEORC_DISABLE_GPU=1 or the persisted GPU-crash fallback. Surfaced so
   * support bundles name the active graphics mode. */
  hardwareAccelerationDisabled: boolean
  /** Launch-time graphics policy plus persisted recovery evidence. */
  gpuFallback: {
    source: 'env' | 'persisted' | 'retry' | 'none'
    reason: string | null
    crashCount: number
    updatedAt: string | null
    retryScheduled: boolean
    retryAttempts: number
  }
  /**
   * The main window's material and why (plan 082), so a support bundle shows
   * whether Mica was dropped. `paintCheck` is the Windows Mica check's
   * verdict on whether the page drew anything; `skipped` off Mica.
   */
  windowGlass?: {
    /** `solid` is the default: an opaque window on the theme's solid base. */
    kind: 'material' | 'mica' | 'solid'
    reason: string | null
    paintCheck: 'pending' | 'painted' | 'blank' | 'unknown' | 'skipped'
    /**
     * Plan 091: how the macOS material is drawn on the main window (`clear`
     * is the stripped, neutral blur), null without a material, and the style
     * `VIDEORC_GLASS_STYLE` asked for.
     */
    style: 'clear' | 'material' | null
    styleRequested: 'clear' | 'material'
  }
  /** Why global shortcuts can't work in this session (Linux on Wayland), in
   * words Settings shows; absent where they can. */
  globalShortcutsUnavailable?: string
  /** Linux only (plan 257 S18): the password store Electron's safeStorage
   * picked, which sign-in and the recordings folder need. */
  linuxKeyring?: LinuxKeyringStatus
  isPackaged: boolean
  /** Suppresses first-run setup without changing its persisted record (smokes). */
  firstRunSuppressed: boolean
  permissionTargetName: string
  permissionTargetPath: string
  capturePermissionTargetName: string
  capturePermissionTargetPath: string
  nativePreviewSurfaceProofEnabled: boolean
  notesWindowEnabled?: boolean
  notesWindowRecordingOverlayAllowed?: boolean
  commentsWindowEnabled?: boolean
  commentsWindowRecordingOverlayAllowed?: boolean
  previewSmokeMode?: boolean
  /** Enables the fixed, packaged Windows live-microphone acceptance bridge. */
  windowsLiveAudioSmokeMode?: boolean
  /** Enables the fixed, packaged Windows D3D11 preview source bridge. */
  windowsD3d11PreviewSmokeMode?: boolean
  disableAutoPreview?: boolean
  disableAutoSourcePreview?: boolean
  nativePreviewSurfaceStageSuspended?: boolean
  /**
   * A smoke run: the Studio takes no first camera or microphone on its own,
   * only what the smoke picks (incident 2026-12-09).
   */
  smokeDeviceDefaultsWithheld?: boolean
  /** Persisted backend crash evidence (most recent first, last 5). Survives
   * supervisor restarts and app relaunches so a support bundle exported after
   * "Backend crashed, restarting" still names the exit and its last stderr. */
  backendCrashes?: BackendCrashRecord[]
  /** Plan 216 D3: the Preview's first-frame watchdog's last decisions
   * (oldest first, last 20), so a bundle says why the Preview fell back. */
  firstFrameDecisions?: FirstFrameDecisionRecord[]
  /** The updater's current status and its last lines (oldest first). The
   * main process has no console in a packaged build, so without this a bundle
   * said nothing about an update that kept failing. */
  updater?: UpdaterDiagnostics
}

/** One updater log line kept in main for the support bundle. */
export interface UpdaterLogEntry {
  /** ISO timestamp. */
  at: string
  level: 'info' | 'warn' | 'error'
  message: string
}

export interface UpdaterDiagnostics {
  status: UpdateStatus
  recentEvents: UpdaterLogEntry[]
}

/** Flat evidence a watchdog decision saw: numbers, flags and short words. */
export type FirstFrameDecisionEvidence = Record<string, string | number | boolean | null>

/** One decision of the Preview's first-frame watchdog, kept in main (plan 216 D3). */
export interface FirstFrameDecisionRecord {
  /** ISO timestamp of the decision. */
  at: string
  /** Which watch decided: the first frame, the steady presenting watch, the
   * Windows proof surface, or the presenter itself being retired. */
  watch: 'first-frame' | 'presenting-watch' | 'proof-preview' | 'presenter'
  decision: 'met' | 'heal' | 'fallback' | 'stalled' | 'recovered' | 'presenter-retired'
  /** The healing action fired, for a heal. */
  action?: 'present-kick' | 'resync-scene' | 'reset-native-path'
  reason?: string
  evidence?: FirstFrameDecisionEvidence
}

/** One backend process exit worth keeping: every exit main did not ask for
 * (a backend recycle is kept as intentional) plus stops main asked for that
 * still reported a non-zero code. Written by the main-process supervisor to
 * `userData/backend-crashes.json`. */
export interface BackendCrashRecord {
  /** ISO timestamp of the exit observation. */
  at: string
  /** Supervisor generation (1-based per app launch) of the process that died. */
  generation: number
  code: number | null
  signal: string | null
  /** Restart attempt number the supervisor assigned, or null when no restart
   * was scheduled (app quitting, intentional stop with a non-zero code). */
  attempt: number | null
  uptimeMs: number
  /** Videorc ended it: main stopped it, or the backend recycled itself
   * (exit 0, no signal). False for crashes and for kills from outside. */
  intentional: boolean
  /** NTSTATUS name when Windows reported a crash code, e.g.
   * `STATUS_ACCESS_VIOLATION`. Absent otherwise and on older records. */
  windowsStatus?: string
  /** Last stderr lines of that process (each line truncated). */
  stderrTail: string[]
}

export interface RuntimeGpuDevice {
  vendorId?: string | number
  deviceId?: string | number
  active?: boolean
  vendor?: string
  description?: string
}

// Floating: the user drags/resizes the preview window freely (default).
// Docked ("stick"): the window is a child of the main window, glued over the
// Studio preview slot so it moves together with the app.
export type PreviewWindowMode = 'floating' | 'docked'

// Why a docked preview surface is currently hidden; the Studio slot turns each
// reason into stated copy — a docked preview never silently vanishes.
export type DockHiddenReason =
  | 'no-slot-report'
  | 'slot-unmounted'
  | 'scrolled-away'
  | 'overlay-open'
  | 'main-window-hidden'
  | 'main-window-fullscreen'

// Which DOM slot a docked preview glues to: the Studio preview card or the
// Scene tab's canvas (plan 058). Only one tab mounts at a time, so the two
// reporters never fight; the field lets main state which slot owns the surface
// and lets the Scene stage know when it is the live canvas.
export type DockSlot = 'studio' | 'scene'

export const DOCK_SLOTS = ['studio', 'scene'] as const satisfies readonly DockSlot[]

// Renderer → main slot measurement for docked mode. WINDOW-RELATIVE CSS pixels
// only: the renderer must never compute screen coordinates (main owns the
// window-position math synchronously; see preview-dock.ts).
export interface DockSlotReport {
  epoch: number
  slot: DockSlot
  x: number
  y: number
  width: number
  height: number
  visibleFraction: number
  mounted: boolean
}

export type CommentsSendOperationPhase =
  | 'sending'
  | 'sent'
  | 'partial'
  | 'failed'
  | 'delivery-unknown'

export type DestinationDeliveryPhase =
  | 'pending'
  | 'sent'
  | 'failed'
  | 'read-only'
  | 'unavailable'
  | 'timed-out-unknown'

export interface DestinationDelivery {
  destinationId: string
  platform: StreamPlatform
  phase: DestinationDeliveryPhase
  providerMessageId?: string
  reason?: string
}

/** One persisted, idempotent send-to-all operation. */
export interface CommentsSendOperation {
  id: string
  sessionId: string
  text: string
  phase: CommentsSendOperationPhase
  destinations: DestinationDelivery[]
  createdAt: string
  updatedAt: string
}

// --- Chat moderation (plan 140 S4) ---
// Wire mirror of crates/videorc-backend/src/live_chat_moderation.rs. Every
// removal is a durable, audited operation; the backend owns the timers. The
// event `liveChat.moderationOperation` carries a ModerationOperation on every
// change. Manual removal is free; `orcle-voice` needs Premium. `agent` is an AI
// agent on this computer (plan 209 S12): free, at once, except on YouTube,
// where it waits for the streamer's click on the removal card.

// The value stays 'orcle-voice' (plan 170 D22): saved reports and older apps carry it.
export type ModerationSource = 'manual' | 'orcle-voice' | 'agent'
export type RemoveConfirmMode = 'confirm' | 'countdown'
export type ModerationPhase =
  | 'pending-confirm'
  | 'cancelled'
  | 'expired'
  | 'executing'
  | 'removed'
  | 'hidden-locally'
  | 'failed'
  | 'delivery-unknown'
export type ModerationOutcomeCode =
  | 'removed'
  | 'missing-scope'
  | 'unsupported'
  | 'quota-paused'
  | 'too-old'
  | 'provider-error'
  | 'not-found'

/** One audited removal, as `liveChat.moderation.*` return it and the event carries it. */
export interface ModerationOperation {
  operationId: string
  sessionId: string
  messageId: string
  platform: StreamPlatform
  targetId?: string
  authorName: string
  /** At most 140 characters of the message, for the card and the audit row. */
  excerpt: string
  source: ModerationSource
  /** Audit only ("toxic", "spam"), at most 40 characters. */
  reason?: string
  phase: ModerationPhase
  confirmMode: RemoveConfirmMode
  /** True whenever the operation runs only on an explicit confirm (always on YouTube). */
  requiresExplicitConfirm: boolean
  /** Confirm mode: when the open card expires (20 s), RFC 3339. */
  confirmBy?: string
  /** Countdown mode: when the removal runs unless cancelled (5 s), RFC 3339. */
  executeAt?: string
  /** A plain sentence for the chip, the card and the operation list. */
  outcome?: string
  outcomeCode?: ModerationOutcomeCode
  createdAt: string
  updatedAt: string
}

/** `liveChat.moderation.request` params. `confirmMode` defaults to `confirm`. */
export interface ModerationRequestParams {
  /** UUID v4 minted by the caller: the idempotency key. */
  operationId: string
  /** The app message id (`LiveChatMessage.id`). */
  messageId: string
  /** `agent` is never asked for by a renderer: the Agents endpoint owns it. */
  source: Exclude<ModerationSource, 'agent'>
  reason?: string
  confirmMode?: RemoveConfirmMode
}

/** `liveChat.moderation.confirm` and `liveChat.moderation.cancel` params. */
export interface ModerationOperationParams {
  operationId: string
}

/**
 * Stream Manager → main → Studio renderer (plan 140, S6): "Remove from chat"
 * on one message, or an answer to an open removal card. The window never
 * picks the source: Studio sends every `remove` as `manual`, which runs at
 * once (the menu click is the express consent). Voice removals come from the
 * backend's own Buddy engine, never through this relay.
 */
export type CommentsModerationCommand =
  | {
      requestId: string
      sessionId: string
      action: 'remove'
      /** UUID v4 minted by the window: the idempotency key. */
      operationId: string
      messageId: string
    }
  | {
      requestId: string
      sessionId: string
      action: 'confirm' | 'cancel'
      operationId: string
    }

export interface CommentsSendCommand {
  requestId: string
  operationId: string
  sessionId: string
  text: string
  /** Co-host reply: the open question this send answers (cleared on sent/partial). */
  inReplyToQuestionId?: string
  /** Only these providers (the Stream Manager's "Send to" picker); absent sends to all. */
  destinationIds?: string[]
}

export interface CommentsClearCommand {
  requestId: string
  sessionId: string
}

export interface CommentHighlightCommand {
  requestId: string
  sessionId: string
  messageId: string
  /** Plan 225 B6: draw the milestone card for this row, never its text. */
  milestone?: CohostUtteranceMilestone
}

export type CommentHighlightPhase = 'idle' | 'live' | 'failed'

export interface CommentHighlightState {
  sessionId?: string
  messageId?: string
  generation: number
  phase: CommentHighlightPhase
  expiresAt?: string
  reason?: string
}

/** Corner of the stream canvas the highlighted message is composited into.
 * Mirrors Rust `CommentHighlightAnchor` (kebab-case). */
export const COMMENT_HIGHLIGHT_ANCHORS = [
  'top-left',
  'top-right',
  'bottom-left',
  'bottom-right'
] as const

export type CommentHighlightAnchor = (typeof COMMENT_HIGHLIGHT_ANCHORS)[number]

// Owner call 2026-09-20: bottom left keeps the card off faces and off the
// usual top-right camera bubble; captions on the same edge step above it.
export const DEFAULT_COMMENT_HIGHLIGHT_ANCHOR: CommentHighlightAnchor = 'bottom-left'

/** Unknown or missing values (old prefs file, forged IPC) land on the default. */
export function normalizeCommentHighlightAnchor(value: unknown): CommentHighlightAnchor {
  return (COMMENT_HIGHLIGHT_ANCHORS as readonly unknown[]).includes(value)
    ? (value as CommentHighlightAnchor)
    : DEFAULT_COMMENT_HIGHLIGHT_ANCHOR
}

export interface SetCommentHighlightParams {
  sessionId: string
  messageId: string
  /** The renderer's card, the path before plan 260 S1.2, accepted for one
   *  release. Without it the backend draws the card from the message it
   *  holds, for `canvasWidth` x `canvasHeight` and the vertical leg. */
  pngBase64?: string
  /** The stream canvas the card is drawn for (plan 260 S1.2). */
  canvasWidth?: number
  canvasHeight?: number
  /** Plan 225 B6: the milestone card for this arrival row instead. */
  milestone?: CommentHighlightMilestone
  anchor: CommentHighlightAnchor
  /** The placed highlight rect for the horizontal canvas (plan 164); omitted
   *  keeps the `anchor` corner. */
  rect?: OverlayRect
  /** The same card rasterized for the vertical simulcast leg; sent only when
   *  `comments.highlight.canvases` reports a vertical canvas. */
  verticalPngBase64?: string
  /** The placed highlight rect for the vertical leg (plan 164). */
  verticalRect?: OverlayRect
}

/** The milestone card the backend draws for an arrival row (plan 225 B6,
 * plan 260 S1.2). Mirrors Rust `CommentHighlightMilestone`. */
export interface CommentHighlightMilestone {
  name: string
  label: string
  avatarUrl?: string
  platform: StreamPlatform
  personaName?: string
}

/** `comments.highlight.canvases`: extra canvases the running session burns
 *  the card on. Mirrors Rust `CommentHighlightCanvases`. */
export interface CommentHighlightCanvases {
  vertical?: { width: number; height: number }
}

// --- Chat on stream (plan 215 G, D5) -----------------------------------------
// The last five chat messages as one card the renderer paints
// (`lib/chat-overlay.ts`) and the backend draws on every leg the overlay
// layout's `chat` switches carry, like the highlight card. Off by default.

/** `chat.overlay.set`: mirrors Rust `SetChatOverlayParams`. */
export interface SetChatOverlayParams {
  /** The renderer's box, the path before plan 260 S1.2, accepted for one
   *  release. Without it the backend draws the box from `messageIds`. */
  pngBase64?: string
  /** The messages the box shows, oldest first (plan 260 S1.2). */
  messageIds?: string[]
  /** The landscape canvas the box is drawn for. */
  canvasWidth?: number
  canvasHeight?: number
  /** The placed chat rect for the horizontal canvas; omitted keeps the
   *  default corner. */
  rect?: OverlayRect
  /** The box rasterized for the vertical simulcast leg; sent only when
   *  `chat.overlay.canvases` reports a vertical canvas. */
  verticalPngBase64?: string
  /** The placed chat rect for the vertical leg. */
  verticalRect?: OverlayRect
}

/** What `chat.overlay.set` and `chat.overlay.clear` answer: mirrors Rust
 *  `ChatOverlayInfo`. */
export interface ChatOverlayInfo {
  active: boolean
  width: number
  height: number
  revision: number
  /** A portrait raster is installed beside the landscape one. */
  vertical: boolean
}

/** `chat.overlay.canvases`: the canvases of the running session the box is
 *  rasterized for, whatever the chat switches say. Mirrors Rust
 *  `ChatOverlayCanvases`. Both absent without a session, or off the
 *  compositor bridge. */
export interface ChatOverlayCanvases {
  /** The landscape leg the box lands on: with a vertical leg the horizontal
   *  stream is the primary leg at the session's own size, not the stream
   *  profile's, and a box painted for the wrong width is cropped. */
  horizontal?: { width: number; height: number }
  /** The vertical simulcast leg's portrait canvas, for its own box. */
  vertical?: { width: number; height: number }
}
// --- end chat on stream (plan 215 G) -----------------------------------------

export interface CommentsCommandResolution<T> {
  requestId: string
  ok: boolean
  value?: T
  error?: string
}

export type CommentsViewMode =
  | { kind: 'live' }
  | { kind: 'history'; sessionId: string; title: string; startedAt: string }

export interface CommentsViewSnapshot {
  mode: CommentsViewMode
  snapshot: LiveChatSnapshot
  latestSendOperation?: CommentsSendOperation
  /**
   * Live mode only (plan 140, S6): the live session's chat removals, every
   * open one then the newest finished ones, at most 100. Studio publishes it;
   * the Stream Manager renders the row status and Buddy's removal cards.
   */
  moderationOperations?: ModerationOperation[]
  /** History mode only: the finished session's saved stats (plan 055, S9). */
  history?: CommentsHistoryStats
}

export interface CommentsHistoryStats {
  viewers: ViewerSample[]
  audience: AudienceSnapshot | null
  chatTotals?: SessionChatTotals | null
}

/** Whole-session accounting from SQLite, independent of retained chat rows.
 * Legacy rows lack complete gift/correction ownership and are never backfilled
 * by guessing. The unavailable variant deliberately has no numeric totals. */
export type SessionChatTotals =
  | {
      status: 'available'
      sessionId: string
      revision: number
      messageCount: number
      chatters: number
      platforms: StreamPlatform[]
      follows: number
      supporters: number
      bits: number
      tips: { currency: string; amountMicros: number }[]
      raids: number
    }
  | { status: 'legacy-unavailable'; sessionId: string }

// Detached preview window: main is the lifecycle and bounds authority; renderer
// surface requests must carry this generation so stale effects cannot mutate the
// active preview.
export interface PreviewWindowState {
  open: boolean
  visible: boolean
  // The VIDEO region of the preview window: content minus the top drag bar.
  contentBounds: { x: number; y: number; width: number; height: number } | null
  scaleFactor: number
  screenHeight: number
  alwaysOnTop: boolean
  mode: PreviewWindowMode
  // Dock epoch the renderer must echo in DockSlotReport; reports for an older
  // epoch were measured before the latest dock engage and are dropped by main.
  dockEpoch: number
  dockHiddenReason: DockHiddenReason | null
  // The slot of the last ACCEPTED report (current epoch), null when none has
  // landed yet or the preview is not docked; the Scene stage becomes the live
  // canvas only while this reads 'scene'.
  dockSlot: DockSlot | null
  supervisor: PreviewSupervisorState
}

export type PreviewLifecycleState =
  | 'closed'
  | 'opening-window'
  | 'open-no-surface'
  | 'starting-surface'
  | 'surface-live'
  | 'surface-fallback'
  | 'permission-required'
  | 'closing'
  | 'failed'

export type PreviewPermissionStatus =
  | 'ok'
  | 'screen-recording-required'
  | 'camera-required'
  | 'unknown'

export type PreviewLifecycleTransport = PreviewTransport | 'none' | 'unknown'
export type PreviewLifecycleBacking = PreviewSurfaceBacking | 'unknown'

export interface PreviewSupervisorState {
  lifecycleState: PreviewLifecycleState
  generation: number
  windowOpen: boolean
  windowVisible: boolean
  surfaceRequested: boolean
  surfaceActive: boolean
  transport: PreviewLifecycleTransport
  backing: PreviewLifecycleBacking
  nativePreviewHostKind?: NativePreviewHostKind
  permissionStatus: PreviewPermissionStatus
  fallbackReason?: string
  lastError?: string
  updatedAt: string
}

export type NotesFontScale = 'sm' | 'md' | 'lg'

export interface NotesWindowState {
  open: boolean
  visible: boolean
  bounds: { x: number; y: number; width: number; height: number } | null
  windowId?: number
  alwaysOnTop: boolean
  protected: boolean
  captureProtectionMarkerInstalled?: boolean
  enabled: boolean
  message?: string
}

export interface NotesDocument {
  text: string
  fontScale: NotesFontScale
  updatedAt: string
}

/**
 * How a platform leaves the Stream Manager out of the stream (plan 215 D6):
 * `capture-filter` is Videorc's own ScreenCaptureKit exclusion (macOS; the
 * streamer's screenshots, QuickTime and Zoom still see the window),
 * `content-protection` is the OS-level exclusion (Windows; every capture app
 * and screenshot loses the window), and `unsupported` means the switch is
 * disabled with `CAPTURE_PROTECTION_UNSUPPORTED_REASON` (Linux).
 */
export type StreamManagerHideMethod = 'capture-filter' | 'content-protection' | 'unsupported'

/** A screen the Stream Manager Screen key can pick (plan 230 D5): the OS's
 * display id and the monitor's name, never a serial number. */
export interface StreamManagerScreenOption {
  id: string
  name: string
}

/** The Stream Manager Screen key's two screens, by display id. */
export interface StreamManagerScreenRequest {
  presentingScreen: string
  monitorScreen: string
}

export type StreamManagerScreen = 'presenting' | 'monitor'

/** Whether the key's tap can move the window: Wayland gives no app a say in
 * where its window goes, so there only the hold works. */
export type StreamManagerScreenMoves = 'supported' | 'wayland'

export type StreamManagerScreenRefusal =
  | 'same-screen'
  | 'screen-missing'
  | 'not-moved'
  | 'wayland'
  | 'unavailable'

/** A hold of the same key: what main did with the Stream Manager. */
export type StreamManagerFrontOrCloseResult = 'front' | 'closed' | 'unavailable'

export type StreamManagerScreenResult =
  | { ok: true; screen: StreamManagerScreen }
  | { ok: false; reason: StreamManagerScreenRefusal }

export interface CommentsWindowState {
  open: boolean
  visible: boolean
  bounds: { x: number; y: number; width: number; height: number } | null
  windowId?: number
  alwaysOnTop: boolean
  /** Hide from stream (plan 215 D6): the streamer's switch, off by default
   * and remembered. Owned by main so the Studio renderer can read it with
   * the window closed (it builds the capture exclusion list). */
  hiddenFromStream: boolean
  /** How this platform hides the window when the switch is on. */
  hideFromStreamMethod: StreamManagerHideMethod
  /** The Stream Manager Screen key (plan 230): the screen the open window
   * sits on, and every screen it can move to. */
  screenId: string | null
  screens: StreamManagerScreenOption[]
  /** Absent from builds before the Wayland check: moves work. */
  screenMoves?: StreamManagerScreenMoves
  /** Where highlighted messages land on the stream. Owned by main so a
   * highlight fired with the window closed (shortcut, deck, co-host) still
   * honours the streamer's pick. */
  highlightAnchor: CommentHighlightAnchor
  /** Auto-show Activity celebrations on stream (plan 156). Owned by main for
   * the same reason as the anchor: the engine runs in the Studio renderer
   * and must keep working with the window closed. Default OFF. */
  autoShowActivity: boolean
  protected: boolean
  captureProtectionMarkerInstalled?: boolean
  enabled: boolean
  message?: string
}

/**
 * App self-update lifecycle (electron-updater), surfaced in Settings →
 * About & updates. `phase` drives the UI; the renderer subscribes via
 * `onUpdateStatus` and seeds from `getUpdateStatus`. `unsupported` is reported
 * when the app is not packaged (dev runs are not updatable).
 */
export type UpdateStatus =
  | { phase: 'idle' }
  | { phase: 'checking' }
  | { phase: 'available'; version: string }
  | { phase: 'downloading'; percent: number; version?: string }
  | { phase: 'downloaded'; version: string }
  | { phase: 'bridge-held'; reason: 'html-banner' | 'banners-unknown' }
  | { phase: 'not-available'; currentVersion: string }
  | { phase: 'error'; message: string }
  // Linux only: a newer Linux release is published on videorc.com. Linux never
  // downloads it; Settings links to the downloads page (linux-update-notice.ts).
  | { phase: 'download-available'; version: string }
  // `windows-feed-unpublished`: a Windows build found no update published for
  // it (no public Alpha feed, and no signed-in pilot access). Rechecked.
  // `linux-version-unknown`: the Linux version check could not tell (offline,
  // or videorc.com lists no Linux release for this line yet). Rechecked.
  // `feed-unavailable`: a macOS build that updates itself found its feed
  // turned off (a 404 on latest-mac.yml; a rollback turns the feed off, plan
  // 262 Q4). It still updates itself. Rechecked.
  | {
      phase: 'unsupported'
      reason?: 'windows-feed-unpublished' | 'linux-version-unknown' | 'feed-unavailable'
    }

export type AccountCallbackEnvelope = {
  id: string
  url: string
  state: string
  intentGeneration: number
  receivedAtMs: number
  expiresAtMs: number
}

// --- Videorc Cloud (plan 184) ----------------------------------------------

/** The desktop's view of its cloud show (crates/videorc-backend/src/cloud_show.rs). */
export type CloudPhase = 'off' | 'connecting' | 'live' | 'hold' | 'resuming' | 'ending' | 'failed'

/** Why a Go Live streamed directly (D11): the ONE reason the renderer toasts. */
export type CloudFallbackReason =
  | 'cloud-disabled'
  | 'cloud-full'
  | 'cloud-hours-used-up'
  | 'cloud-node-unreachable'
  | 'cloud-show-limit'
  | 'not-entitled'
  /** Plan 222 D5: the stream quality is above what the first nodes carry (4K30). */
  | 'cloud-quality'
  /** Plan 222 D6: a remembered show the web could not be asked about. */
  | 'cloud-unchecked'
  /** Plan 224 W-G4: the month's guest-hours are used up. */
  | 'cloud-guest-hours-used-up'
  /** Plan 224: talk shows are off, or LiveKit is unreachable. */
  | 'cloud-rooms-unavailable'

/**
 * The runner restarted mid-show and lost its destinations (plan 184 "When
 * things break"). `destinationsResent` is false when this computer holds no
 * keys to send again (a show resumed after a relaunch) or the cloud refused
 * them: the platforms stay dark until a new Go Live.
 */
export interface CloudRestart {
  at: string
  destinationsResent: boolean
}

export interface CloudFallback {
  reason: CloudFallbackReason
  at: string
  /** The session that went direct, so one toast per Go Live. */
  sessionId: string
  message?: string
}

export interface CloudShowSummary {
  outputProfile?: ManagedOutputProfile
  id: string
  nodeId: string
  createdAt?: string
  expiresAt?: string
  /** Live on the runner with no local feed: Resume or End (C5). Never while
   * this computer holds the show's room (plan 224). */
  resumable: boolean
  /** Plan 224: a resumable talk show rejoins the room, never a local session. */
  kind?: 'solo' | 'talk' | 'test'
}

/**
 * Plan 243: the one device viewers get, as this computer sees it. Device ids
 * never reach the renderer; `thisDevice` says whether it is this computer.
 */
export interface CloudOnAir {
  /** The device's own name ("MacBook Pro", "iPhone"); absent from an old desktop. */
  name?: string
  kind: 'computer' | 'phone' | 'browser'
  /** A computer's feed (solo), a browser's camera (solo), or the talk host seat. */
  source: 'feed' | 'camera' | 'host'
  /** Nobody is on air after a hand-off, and the hold runs. */
  waiting: boolean
  thisDevice: boolean
  since: string
}

/**
 * Plan 243 R2 A-M5: `cloud.show.handOff`'s answer. This computer stopped
 * either way; `confirmed: false` means videorc.com was not told (the show
 * holds until a device continues).
 */
export interface CloudHandOffAnswer {
  ok: true
  confirmed: boolean
}

/** Plan 243 D7: why this computer stopped feeding without ending the show. */
export type CloudStoppedBy = 'hand-off' | 'taken-over'

export interface CloudHoldStatus {
  active: boolean
  since?: string
  /** `feed-lost` or `manual`. */
  reason?: string
  remainingSeconds?: number
}

export interface CloudFeedStatus {
  orientation: string
  connected: boolean
  kbps?: number
}

/** The Destinations page's section: the switch resolved, the choices beside the value. */
export interface CloudSettingsView {
  enabled: boolean
  holdMaxSeconds: number
  holdMaxChoices: number[]
  holdImageScreenId?: string
}

/**
 * The whole cloud state: the `cloud.state` event and every `cloud.*` answer.
 * Secret-free by construction (no url, token or key reaches it).
 */
export interface CloudLiveInterval {
  id: string
  requestedAt: string
  liveSince?: string
  endRequestedAt?: string
  endedAt?: string
}
export interface CloudProviderSettlement {
  destinationId: string
  provider: 'youtube' | 'x'
  state: 'armed' | 'pending' | 'completed'
  attempts: number
  terminalReason?: string
  reason?: string
  order?: 'before-stop' | 'after-stop' | 'stop-unconfirmed'
  outputStopped?: boolean
}
export interface CloudStatus {
  liveInterval?: CloudLiveInterval
  providerLifecycle?: CloudProviderSettlement[]
  phase: CloudPhase
  /** The account's `cloud` block says on. */
  entitled: boolean
  plan?: EntitlementPlan
  settings: CloudSettingsView
  allowance?: AiCapabilitiesCloud
  show?: CloudShowSummary
  /** The local session feeding the show, when there is one. */
  sessionId?: string
  /** The control socket is up. */
  connected: boolean
  hold?: CloudHoldStatus
  feeds?: CloudFeedStatus[]
  /** The runner's platform legs in the desktop's leg model, keyed by target id (C2). */
  legs?: StreamTargetRuntime[]
  liveSeconds?: number
  /** The last Go Live that streamed directly, and why. */
  fallback?: CloudFallback
  endReason?: string
  message?: string
  /**
   * The web confirmed the show gone while this computer was feeding it (C2):
   * direct legs may reopen (stop, then go live directly). Never before.
   */
  directFallbackAvailable: boolean
  /** C6b: the Test cloud that runs, or the last one that ran. */
  test?: CloudTestStatus
  /** The runner restarted during this show (the last time it did). */
  restart?: CloudRestart
  /** Plan 222: while a show runs past the month's cloud hours, how far past (D18: it keeps going). */
  allowancePast?: { seconds: number }
  /** Plan 223 C3: the runner's program measurements while the show is live or holding. */
  program?: CloudProgram
  /** Plan 249 S26: each program output's health (managed shows), layer by layer. */
  outputHealth?: CloudOutputHealth[]
  /** Plan 222 U1: "Videorc Cloud is on" is due for this account; absent once seen. */
  announce?: boolean
  /** Plan 224: the room this computer holds, while it holds one. */
  room?: CloudRoomStatus
  /** Plan 224 D10: the cloud recording, on a talk show. */
  recording?: CloudRecordingStatus
  /** Plan 253 S7: how long the web took to answer this show's commands. */
  commandTimes?: CloudCommandTimes
  /** Plan 243: the device on air, on a managed show. */
  onAir?: CloudOnAir
  /**
   * Plan 243 D7: set on the status sent before this computer's session stops
   * for a hand-off or a take-over, so no broadcast is completed for it.
   */
  stoppedBy?: CloudStoppedBy
  /**
   * Plan 249 S24: this computer as the show's controller (absent unless it
   * holds the show's controller epoch). After a takeover, `needsEnable`
   * names what the previous controller had on, which starts off here.
   */
  controller?: CloudControllerFacts
}
/** End livestream's answer: the status, and the show whose livestream it ended. */
export interface CloudLegsEnd extends CloudStatus {
  /** Absent when nothing was ended; the status can name another show by then. */
  endedShowId?: string
}

/** Plan 249 S24: what a controller grant tells this computer. */
export type CloudControllerFacts = {
  controllerEpoch: number
  /** `this-device` (a relaunch) or `another-device`; absent on a first claim. */
  takenOverFrom?: 'this-device' | 'another-device'
  /** What the previous controller had switched on: switched on here explicitly. */
  needsEnable: Array<'sounds' | 'system' | 'html' | 'camera' | 'microphone' | 'screen'>
  /** Kept output views read back (never applied until the pages answer again). */
  restoredViews: number
  /** Live desktop sources the kept presentation cleared (the chat box). */
  cleared: string[]
  /** Another device took the show over: this computer controls nothing. */
  lost?: boolean
}

/** Plan 249 S24: one output view a program page applied, to be kept. */
export type CloudPresentationAccepted = {
  showId: string
  topic: 'avatar' | 'static'
  output: 'stream' | 'recording'
  orientation: 'h' | 'v'
  publisherSid: string
  revision: number
  layers: unknown[]
}

/** Plan 249 S24: a view the show kept, with its pixels, for re-sending. */
export type CloudPresentationRestore = {
  controllerEpoch?: number
  views: Array<{
    topic: 'avatar' | 'static'
    output: 'stream' | 'recording'
    orientation: 'h' | 'v'
    acceptedEpoch?: number
    acceptedAt?: string
    applied?: false
    layers: Array<{
      id?: string
      kind: string
      rect: { x: number; y: number; w: number; h: number }
      opacity?: number
      asset: { hash: string; width: number; height: number; png?: string }
      /** Plan 249 S5: the atlas meta an avatar layer was applied with. */
      atlas?: unknown
    }>
    cleared?: Array<{ id: string; kind: string; reason: string }>
  }>
  /** The controller's output flags per family (`avatar: {stream, recording}`). */
  outputs?: { avatar?: { stream?: boolean; recording?: boolean } } & Record<string, unknown>
  /**
   * The supported host-loss policy: the program cleared what it showed after
   * its transport lease; what was kept returns only through this controller.
   */
  continuity?: {
    mode: 'successor-restore'
    programDuringHostLoss: 'cleared-after-transport-lease'
    transportLeaseMs: { avatar: number }
  }
}

// --- Talk shows (plan 224) ---------------------------------------------------
// Everything below is secret-free but `CloudRoomTokenAnswer`, the answer to
// `cloud.room.token.refresh` (renderer role only): the renderer joins the
// LiveKit room with it and never shows, logs or stores it.

export type CloudRoomPhase = 'closed' | 'opening' | 'open' | 'closing'
export type CloudStageLayout = 'solo' | 'side-by-side' | 'screen-people' | 'spotlight'
/** The host's camera shape from Sources (D8), on the host's tile only. */
export type CloudHostShape = 'rounded' | 'circle'
export type CloudRoomQuality = 'excellent' | 'good' | 'poor' | 'lost'
export type CloudRoomRole = 'host' | 'guest'
export type CloudGuestDevice = 'phone' | 'computer'
/** The renderer's own room connection, as it reports it. */
export type CloudRoomClientState =
  | 'idle'
  | 'connecting'
  | 'connected'
  | 'reconnecting'
  | 'disconnected'

/** Someone who asked to join and waits for Let in or Decline (D4). */
export interface CloudRoomRequest {
  requestId: string
  name: string
  askedAt: string
  device: CloudGuestDevice
}

/** Plan 260 S1.8b: one topic's delivery to the room's program pages. */
export type RoomPresentationState = 'off' | 'preview' | 'waiting' | 'applied' | 'failed'

/** Plan 260 S1.8b: one program page that applied the view it was sent. */
export interface RoomPresentationObservation {
  revision: number
  output: 'stream' | 'recording'
  orientation: 'h' | 'v'
}

/** Plan 260 S1.8b: a presentation topic's status (the renderer's
 * `RoomGraphicsStatus` without its preview). */
export interface RoomPresentationStatus {
  enabled: boolean
  state: RoomPresentationState
  reason: string | null
  revision: number
  observed: Record<string, RoomPresentationObservation>
  /** The avatar's guest pages (plan 249 S6): avatar only. */
  guests?: { enabled: boolean; capable: number; applied: number }
  /** What the program pages drew for the scene's background (plan 249
   * S14): scene only, while the scene names one. */
  background?: {
    wanted: { h: string; v: string }
    drawn: Record<string, import('./cloud-scene').BackgroundDrawn>
    unsupported: number
  }
}

/**
 * `cloud.room.presentation` (plan 260 S1.8b): what the room's program pages
 * draw of the presentation topics the backend sends once it holds the host
 * seat. Each topic is present once it is the backend's (graphics first).
 * Mirrors Rust `CloudRoomPresentationEvent`.
 */
/** `cloud.room.presentation.set` (plan 260 S1.8b): the room's presentation
 * switches, for the topics the backend sends while it holds the host seat. */
export interface CloudRoomPresentationSetParams {
  graphics?: boolean
  avatar?: boolean
}

/** `cloud.room.avatar.set` (plan 260 S1.8b): the avatar content the Studio
 * built, for the backend to deliver while it holds the host seat; `null`
 * takes the avatar off. Mirrors Rust `CloudRoomAvatarSetParams`. */
export interface CloudRoomAvatarSetParams {
  content: {
    h: import('./cloud-avatar').AvatarLayer[]
    v: import('./cloud-avatar').AvatarLayer[]
    stream: boolean
    recording: boolean
    animated?: {
      h: import('./cloud-avatar').AvatarLayer[]
      v: import('./cloud-avatar').AvatarLayer[]
    }
  } | null
  /** The host's opt-in to show the stream's public layers to guest pages. */
  guests?: boolean
}

/** The host's microphone in the room microphone bridge's own settings shape
 * (Rust `room_microphone::Settings`): an exact device id, gain within
 * ±24 dB, offset within 1 s. */
export interface CloudRoomMicrophoneSettings {
  deviceId: string
  gainDb: number
  muted: boolean
  noise: MicrophoneNoiseSuppression
  offsetMs: number
}

/** The camera the Studio has on for the backend's room (the Sources camera,
 * which the native preview camera runs). Its key, look and background are
 * the backend's own scene layout, so only the device travels. */
export interface CloudRoomCameraSettings {
  deviceId: string
}

/** The host's media for the backend's room while it holds the host seat
 * (plan 260 S1.8c), one method per kind: `cloud.room.microphone.set` sends
 * `microphone`, `cloud.room.camera.set` sends `camera`, `cloud.room.screen.set`
 * sends `screen`; `null` takes it off.
 * Mirrors Rust `CloudRoomMediaSetParams`. */
export interface CloudRoomMediaSetParams {
  microphone?: CloudRoomMicrophoneSettings | null
  camera?: CloudRoomCameraSettings | null
  screen?: CloudRoomScreenSettings | null
}

/** The screen the backend's room shares: the scene's own, by its native
 * source id (`screen:screencapturekit:<id>`, `window:screencapturekit:<id>`). */
export interface CloudRoomScreenSettings {
  sourceId: string
}

/** `cloud.room.avatar.motion` (plan 260 S1.8b): one message of the
 * renderer's avatar motion model, for the backend to send to the pages that
 * animate. The model moves to app-core with the content builders. */
export interface CloudRoomAvatarMotionParams {
  message: import('./cloud-avatar-motion').MotionMessage
}

/** Who the motion went to (the model keyframes a page it has not served). */
export interface CloudRoomAvatarMotionResult {
  held: boolean
  targets: string[]
}

/** A scene background picture, named by its SHA-256 (plan 249 S14). */
export interface CloudSceneAsset {
  hash: string
  mime: string
  width: number
  height: number
  base64: string
}

/** `cloud.room.scene.commit` (plan 260 S1.8b): what the program draws per
 * orientation lane and the background pictures it names; `null` returns the
 * room to its own layouts. Mirrors Rust `CloudRoomSceneCommitParams`. */
export interface CloudRoomSceneCommitParams {
  content: {
    h: import('./cloud-scene').CloudScene | null
    v: import('./cloud-scene').CloudScene | null
    transition: { kind: 'cut' | 'motion'; durationMs: number }
  } | null
  assets: CloudSceneAsset[]
}

export interface CloudRoomPresentationEvent {
  showId: string
  graphics?: RoomPresentationStatus
  avatar?: RoomPresentationStatus
  /** The committed scene; the Studio's commit waits on it (5 s). */
  scene?: RoomPresentationStatus
  /** Plan 260 S1.8c: the host's own media in the backend's room. */
  media?: RoomMediaStatus
}

/** What the backend's room publishes of the host's own media. Mirrors Rust
 * `RoomMediaStatus`. */
export interface RoomMediaStatus {
  camera: boolean
  microphone: boolean
  screen?: RoomScreenStatus
  /** Plan 260 S1.8c c4d: the auxiliary track (room sounds, system audio). */
  aux?: RoomMediaAuxStatus
  /** Plan 260 S1.8d: the room's other people; their pictures at
   * `/room/remote/latest.bmp?identity=&source=camera|screen`. */
  people?: RoomRemotePerson[]
  /** Plan 260 S1.8d: the runner's return while the Program monitor takes it
   * (`source=monitor`). */
  monitor?: { video: boolean; audio: boolean }
}

/** One person in the backend's room as the host receives them. Mirrors Rust
 * `RoomRemotePerson`. */
export interface RoomRemotePerson {
  identity: string
  name: string
  camera: boolean
  screen: boolean
  audio: boolean
  micMuted: boolean
  cameraOff: boolean
  speaking: boolean
  quality: 'excellent' | 'good' | 'poor' | 'lost'
}

/** The backend room's auxiliary track, as the renderer room's
 * `RoomAuxStatus`, and its system capture's state. Mirrors Rust
 * `RoomAuxStatus`. */
export interface RoomMediaAuxStatus {
  enabled: boolean
  state: 'off' | 'blocked' | 'queued' | 'published'
  reason: string | null
  trackSid: string | null
  observed: Record<string, number>
  systemState: 'off' | 'opening' | 'capturing' | 'blocked'
  systemReason: string | null
  /** A lost connection turned system audio off; it needs a fresh enable. */
  systemDisarmed?: boolean
}

/** `cloud.room.aux.set` (plan 260 S1.8c c4d): room sounds on or off, and the
 * room's system audio. Mirrors Rust `CloudRoomAuxSetParams`. */
export interface CloudRoomAuxSetParams {
  sounds: boolean
  system: { enabled: boolean; gainDb: number; muted: boolean }
}

/** The shared screen and its Hide screen state on the wire (plan 249 S2), as
 * the renderer room's `screenPrivacy`: the publication, when the source was
 * blocked, which receivers acknowledged the frost. Mirrors Rust
 * `RoomScreenStatus`. */
export interface RoomScreenStatus {
  sourceId: string
  epoch: string
  generation: number
  hidden: boolean
  published: boolean
  sourceBlockedAt: number | null
  status: 'visible' | 'hiding' | 'observed' | 'unconfirmed' | 'paused'
  observations: Record<string, number>
  reason?: string
}

/**
 * `cloud.room.overlay` (plan 234 T3): an overlay for the host's renderer to
 * send to a managed talk show's room, where the program page draws it. Only
 * the renderer holds the host's room connection, and the page takes
 * overlays from nobody else. Never sent on a node show or a solo show.
 *
 * The event is small: `set` names the picture by `imageId`, and the bytes
 * come from the backend's HTTP server (`/cloud/overlays/{imageId}`).
 */
export type CloudOverlaySlot = 'card' | 'takeover' | 'hold'
export type CloudOverlayOrientation = 'h' | 'v'
export interface CloudOverlayRect {
  x: number
  y: number
  w: number
  h: number
}
export type CloudRoomOverlayEvent =
  | {
      op: 'set'
      showId: string
      slot: CloudOverlaySlot
      orientation: CloudOverlayOrientation
      /** Fractions of the canvas, 0 to 1. */
      rect: CloudOverlayRect
      /** Whole seconds; absent on an overlay that stays until cleared. */
      ttlSeconds?: number
      mimeType: string
      imageId: string
    }
  | {
      op: 'clear'
      showId: string
      slot: CloudOverlaySlot
      orientation: CloudOverlayOrientation
    }

/**
 * A cloud recording as `cloud.recordings.list` answers it (plan 234 T3): the
 * facts and no URL. `format: 'segments'` is a managed recording, which
 * `cloud.recordings.download` makes into an MP4 on this computer; `'mp4'`
 * (or no format) is a node recording, downloaded from videorc.com.
 */
export interface CloudRecordingItem {
  associationKnown?: boolean
  takeId?: string
  liveIntervalIds?: string[]
  availability?: string
  localSessionId?: string
  id: string
  showId: string
  orientation: string
  startedAt: string
  expiresAt: string
  seconds: number
  bytes: number
  format?: string
}
export interface CloudRecordingsList {
  recordings: CloudRecordingItem[]
}
export interface CloudRecordingDownloadParams {
  id: string
  /** Output's "Where recordings go" as the capability main issued (the
   * renderer's way); the default folder when absent. */
  outputDirectoryCapability?: string
  /** A raw folder: the admin role only (the smokes); refused from the renderer. */
  outputDirectory?: string
  ffmpegPath?: string
}
export interface CloudRecordingDownload {
  jobId: string
}
export interface CloudRecordingDownloadEvent {
  localSessionId?: string
  jobId: string
  recordingId: string
  state: 'running' | 'done' | 'failed' | 'cancelled'
  doneSegments?: number
  totalSegments?: number
  path?: string
  error?: string
}

/** A guest the host let in, as videorc.com lists them. */
export interface CloudRoomGuest {
  guestId: string
  name: string
  joinedAt: string
  muted: boolean
  screenShareAllowed: boolean
}

/** One person in the room as the runner sees them. */
export interface CloudRoomParticipant {
  identity: string
  name: string
  role: CloudRoomRole
  onStage: boolean
  video: boolean
  audio: boolean
  muted: boolean
  screen: boolean
  quality: CloudRoomQuality
  sinceMs: number
  /** No camera frame for 5 s while on stage (D12): "Back in a moment". */
  away: boolean
}

export interface CloudRoomLimits {
  guestsOnStage: number
  roomSize: number
  recordingRetentionDays: number
}

/** The whole stage in one frame (`cloud.stage.set`; the runner diffs). */
export interface CloudStage {
  layout: CloudStageLayout
  /** LiveKit identities: `host:<showId>` and `g_…` guest ids, never names. */
  onStage: string[]
  spotlight?: string
  screen?: string
  /**
   * Plan 251: the two screens of the two-screens layout, left then right.
   * Absent, or exactly two different on-stage identities with `screen` the
   * first, so an older reader still shows one screen. Managed shows only.
   */
  screens?: string[]
  hostShape?: CloudHostShape
}

/**
 * The stage as the program draws it (review M2, the runner's `state.room.shown`):
 * whoever D12's re-flow took out is missing, and `screen` is the screen it shows.
 */
export interface CloudRoomShown {
  onStage: string[]
  screen?: string
  /** Plan 251: both screens the page draws, in order. Absent: one or none (`screen`). */
  screens?: string[]
  /** Plan 249 S6: the layout the page drew. Absent: a runner or an older page.
   * A plain string on the wire; read it through `shownLayout`. */
  layout?: string
  /** Plan 249 S6: the key of the stage the page applied (cloud-presentation-views.ts). */
  stageKey?: string
  /** Plan 249 S6: when that report arrived, ISO 8601. Present with `stageKey`. */
  at?: string
  /**
   * Plan 253 S7 (contract section 6): how long the program page took to draw
   * the stage the web accepted, in ms. Only on a managed show, and only
   * while the page shows that stage. Kept in the record; no UI reads it yet.
   */
  applyMs?: number
}

/**
 * Plan 253 S7 (D8): how long the web took to answer this show's commands,
 * in ms on the backend's clock. Absent until a command of a managed talk
 * show was timed.
 */
export interface CloudCommandTimes {
  lastMs: number
  slowestMs: number
}

/**
 * Plan 253 S7, `cloud.room.latency.report`: what the host's room client
 * measured over its last sample, for the show's record. Durations only, in
 * whole ms (0 to 60000); a figure that could not be measured is absent.
 */
export interface CloudRoomLatencyReport {
  showId: string
  /** The host's own round trip to the room. */
  hostRttMs?: number
  people: Array<{
    identity: string
    name?: string
    /** The conversation delay: the worse of the two directions. */
    ms: number
    /** A part or a direction is missing: `ms` is a floor. */
    partial: boolean
    toGuestMs?: number
    fromGuestMs?: number
    videoToGuestMs?: number
    videoFromGuestMs?: number
  }>
  program?: { ms: number; audioMs?: number }
}

/** `CloudStatus.room`: what the Guests tab, the Show stage and the strip draw. */
export interface CloudRoomStatus {
  phase: CloudRoomPhase
  inviteUrl?: string
  inviteExpiresAt?: string
  doorOpen: boolean
  title?: string
  platforms?: string[]
  requests?: CloudRoomRequest[]
  guests?: CloudRoomGuest[]
  declinedCount: number
  participants?: CloudRoomParticipant[]
  stage: CloudStage
  hostAway: boolean
  /** The runner is in the LiveKit room. */
  connected: boolean
  limits?: CloudRoomLimits
  client: CloudRoomClientState
  returnEnabled: boolean
  stageSet: boolean
  /** What the program draws of the stage; absent until the runner reports it. */
  shown?: CloudRoomShown
  /** On air: the runner holds platform legs for this room (never its `phase`). */
  live: boolean
  /** When this desktop handed the destinations over (this Go Live's clock); absent after a resume. */
  liveSince?: string
  message?: string
}

/** `CloudStatus.recording` (D10): the cloud recording of the program. */
export interface CloudRecordingStatus {
  active: boolean
  since?: string
  seconds: number
  bytes: number
  orientations?: string[]
  problem?: string
  /** Which recording runs (plan 265). */
  run?: CloudRecordingRun
}

/** A cloud recording as one backend process numbered it: each counts from 1,
 *  so two numbers compare only when `backend` is the same. */
export interface CloudRecordingRun {
  backend: number
  number: number
}

/** `cloud.room.open`: the outputs a Go Live would create the show with. */
export interface CloudRoomOpenParams {
  outputs: CloudTestOutput[]
  title?: string
  platforms?: string[]
}

/** The one token-carrying answer (`cloud.room.token.refresh`). */
export interface CloudRoomTokenAnswer {
  hostToken: string
  url: string
  /** `host:<showId>`: what the guest page trusts the stage topic from. */
  identity: string
  showId: string
}

export type CloudGuestDecision = 'let-in' | 'decline'
export type CloudGuestAction =
  | 'mute'
  | 'unmute'
  | 'remove'
  | 'ban'
  | 'rename'
  | 'allow-screen-share'
  | 'disallow-screen-share'

export interface CloudGuestDecideParams {
  requestId: string
  decision: CloudGuestDecision
}

export interface CloudGuestActParams {
  guestId: string
  action: CloudGuestAction
  name?: string
}

export interface CloudRoomClientReportParams {
  state: CloudRoomClientState
  detail?: string
}

/** `cloud.show.goLive` (C-G6): the destinations the Go Live dialog settled. */
export interface CloudTalkGoLiveParams {
  streaming: StreamingSettings
}

/** Plan 224 C-G4: one `desktopCapturer` source, as the host picks it. */
export interface TalkShowDisplaySource {
  id: string
  name: string
  kind: 'screen' | 'window'
  /** A small PNG data URL, for the picker. */
  thumbnailDataUrl: string | null
}

/** Plan 224 C-G4: what main lets the renderer's web media do while a room is open. */
export interface TalkShowMediaGrant {
  video: boolean
  /** The `desktopCapturer` source the next `getDisplayMedia` gets, once. */
  screenSourceId: string | null
}

/** The runner's `program` block (plan 223 C1): what leaves our servers, as numbers. */
export interface CloudProgram {
  audioRmsDb?: number
  audioSilentSeconds?: number
  blackSeconds?: number
  frozenSeconds?: number
  avSkewMs?: number
}

/**
 * Plan 249 S26: one program output's health, as the web builds it
 * (`lib/cloud/media/output-health.ts`). Open strings: a value this app does
 * not know reads as Unknown. `audio` is what the page plays, never proof of
 * the encoded audio the egress sends.
 */
export interface CloudOutputHealth {
  /** `stream` or `recording`. */
  output: string
  /** `horizontal` or `vertical`. */
  orientation: string
  /** The egress's status, or `none`. */
  egress: string
  alsoRecords?: boolean
  /** `reporting`, `stale` or `missing`. */
  page: string
  pageAgeSeconds?: number
  joined: boolean
  /** `measured`, `unmeasured` or `unknown`. */
  audio: string
  program?: CloudProgram
  stageKey?: string
  faults?: { asset?: number; drop?: number }
}

// --- The stream watchdog (plan 223) ---

export type WatchdogCheck =
  | 'mic-muted'
  | 'mic-silent'
  | 'no-voice'
  | 'program-silent'
  | 'picture-black'
  | 'picture-stopped'
  | 'destination-down'
  | 'platform-health'
  | 'bitrate-floor'
  | 'av-drift'
  | 'chat-says'
  | 'brb-long'
  | 'still-there'
  | 'program-unreported'
  | 'contribution-missing'

export type WatchdogAlertSeverity = 'critical' | 'warning' | 'notice'
export type WatchdogAlertState = 'open' | 'acknowledged' | 'snoozed'
export type WatchdogAlertSource = 'desktop' | 'cloud' | 'platform'
export type WatchdogFixKind =
  | 'unmute'
  | 'end-takeover'
  | 'switch-scene'
  | 'open-audio'
  | 'open-health'
  | 'open-livestream'
  | 'reconnect-destination'
  | 'open-platform-dashboard'
  | 'show-brb'

export interface WatchdogAlertFix {
  kind: WatchdogFixKind
  label: string
  url?: string
}

/** One open alert (`watchdog.alerts`): the backend owns it, the renderer draws it (D2). */
export interface WatchdogAlert {
  id: string
  check: WatchdogCheck
  severity: WatchdogAlertSeverity
  state: WatchdogAlertState
  /** RFC 3339: when it opened. */
  since: string
  lastRepeatAt?: string
  title: string
  detail: string
  source: WatchdogAlertSource
  platform?: string
  targetId?: string
  fixes?: WatchdogAlertFix[]
  snoozedUntil?: string
  meantTo?: boolean
}

export interface WatchdogAlertsView {
  sessionId?: string
  alerts: WatchdogAlert[]
  /**
   * Ids that left the list in this update without a recovery (plan 223 M2):
   * a fold, a replace, the session's end. Their toasts are dropped, never
   * replaced by "is back". Only on the event; absent when empty.
   */
  withdrawn?: string[]
}

export type WatchdogSnoozeScope = 'ten-minutes' | 'stream'

export interface WatchdogSettings {
  checks: Record<string, { enabled: boolean }>
  micMutedAfterSeconds: number
  systemNotifications: boolean
  phonePush: boolean
  aiChatRead: boolean
}

export interface WatchdogSettingsPatch {
  checks?: Record<string, { enabled: boolean }>
  micMutedAfterSeconds?: number
  systemNotifications?: boolean
  phonePush?: boolean
  aiChatRead?: boolean
}

export interface WatchdogAlertDevice {
  id: string
  label?: string
  createdAt?: string
  lastOkAt?: string
}

export interface WatchdogAlertDevicesView {
  devices: WatchdogAlertDevice[]
}

/** Why the renderer asks for a system notification (plan 223 D2, D3). */
export type WatchdogNoticeReason = 'opened' | 'stayed-open' | 'repeat'

/** `watchdog:notify` (renderer → main): the system notification's words. */
export interface WatchdogNotice {
  alertId: string
  title: string
  body: string
  critical: boolean
  /** Seconds the alert has been open; main applies the 60 s rule to it. */
  openSeconds: number
  /**
   * `opened`: the alert just opened (critical shows at once when the Studio
   * is not in front). `stayed-open`: the second ask at since + 60 s for an
   * alert still open (a warning's first chance; a critical one shows even
   * over a focused Studio). `repeat`: the severity's repeat cadence.
   */
  reason: WatchdogNoticeReason
}

/** A fix pressed on a card in the Stream Manager (`watchdog:fix-request`). */
export interface WatchdogFixRequest {
  alertId: string
  kind: WatchdogFixKind
  url?: string
}

/** `cloud.settings.set`: a partial patch; `holdImageScreenId: null` clears the image. */
export interface CloudSettingsPatch {
  enabled?: boolean
  holdMaxSeconds?: number
  holdImageScreenId?: string | null
}

// --- Test cloud (plan 184 C6b) ---

export type CloudTestPhase = 'creating' | 'connecting' | 'pushing' | 'ending' | 'done'

/** Why a test failed; `cloud-view.ts` words each one. */
export type CloudTestReason =
  | 'cant-reach'
  | 'off'
  | 'full'
  | 'not-entitled'
  | 'no-hours'
  | 'limit'
  | 'show-live'
  | 'certificate'
  | 'no-feed'
  | 'too-slow'
  | 'failed'

export interface CloudTestUpload {
  orientation: string
  /** The stream quality's video bitrate, the number the streamer chose. */
  targetKbps: number
  /** What the cloud received, video and audio together; absent when nothing arrived. */
  measuredKbps?: number
}

export interface CloudTestResult {
  ok: boolean
  reason?: CloudTestReason
  /** The detail for the console, never copy. */
  message?: string
  /** From the Test click to the cloud reporting live. */
  timeToLiveMs?: number
  uploads?: CloudTestUpload[]
  /** When the hour's tests free up again (`limit`), or the hours reset (`no-hours`). */
  resetAt?: string
  /** Plan 222 O5: the node the test reached, its region, and the time to the first RTMPS byte accepted. */
  nodeId?: string
  region?: string
  handshakeMs?: number
}

export interface CloudTestStatus {
  phase: CloudTestPhase
  startedAt: string
  result?: CloudTestResult
}

/** One output of `cloud.selftest.run`: the stream quality per orientation. */
export interface CloudTestOutput {
  orientation: 'horizontal' | 'vertical'
  width: number
  height: number
  fps: number
  videoKbps: number
}

export interface CloudTestParams {
  outputs: CloudTestOutput[]
  /** The smokes' FFmpeg; a packaged renderer never sends one. */
  ffmpegPath?: string
}

export type OAuthCallbackEnvelope = {
  id: string
  url: string
  state: string
  receivedAtMs: number
}

export interface RemoteControlStatus {
  enabled: boolean
  token: string | null
  port: number
  connectedClients: number
  discoveryPath: string | null
}

/** Phone remote (LAN, protocol 2 — docs/remote-control.md). Carries no key
 * material: device keys never leave the backend. */
export interface RemoteLanDevice {
  id: string
  name: string
  createdAt: string
  lastSeenAt?: string
  connected: boolean
  notesAllowed?: boolean
}

export interface RemoteLanStatus {
  enabled: boolean
  /** Bound port; absent while off or when the bind failed. */
  port?: number
  /** Private IPv4 addresses a phone could reach this computer on. */
  addresses: string[]
  devices: RemoteLanDevice[]
  bindError?: string
  /** Windows' firewall blocks the engine, so no phone gets through. Absent
   * when nothing says so. */
  firewallBlocks?: boolean
  pairingExpiresAt?: string
  notesEnabled?: boolean
}

/** The one place the single-use pairing secret exists outside the backend:
 * rendered as a QR code, never logged or persisted. */
export interface RemoteLanPairing {
  url: string
  address: string
  addresses: string[]
  expiresAt: string
}

// --- Agents (plan 209): AI agents on this computer run the studio over MCP ---

/** Which app the streamer connected (D6): it picks the config line shown. */
export type AgentClientKind =
  | 'claude-desktop'
  | 'claude-code'
  | 'cursor'
  | 'codex'
  | 'vs-code'
  | 'other'

/** How an agent action ended; the Activity list's word. */
export type AgentActivityOutcome = 'ok' | 'refused' | 'failed' | 'timeout'

export interface AgentLastAction {
  tool: string
  at: string
  outcome: AgentActivityOutcome
}

/** One connected agent. Carries no token: the token exists once, in
 * `agents.create`'s answer. */
export interface AgentSummary {
  id: string
  name: string
  client: AgentClientKind
  createdAt: string
  lastUsedAt?: string
  lastAction?: AgentLastAction
  /** Heard from (a call or the bridge's heartbeat) inside the last 45 s. */
  connected: boolean
  /** Plan 266 D3: the tool sets it may use. */
  toolSets?: AgentToolSetName[]
  /** Plan 266 Q1: "Ask before public or hard-to-undo actions". */
  askFirst?: boolean
  /** Plan 266 R5: keeps exactly plan 209's tools until its sets are set. */
  plan209Only?: boolean
}

/** Plan 266 D3: the tool set names (`agent-tools.ts`' `AGENT_TOOL_SETS`). */
export type AgentToolSetName =
  | 'look'
  | 'run-the-show'
  | 'arrange'
  | 'chat-and-sidekick'
  | 'go-live'
  | 'library'
  | 'setup'
  | 'cloud-room'

/** Why the Agents listener could not bind: what Settings branches on. */
export type AgentBindErrorKind = 'ports-busy' | 'other'

export interface AgentsStatus {
  enabled: boolean
  /** Bound port; absent while off or when the bind failed. */
  port?: number
  /** The OS's own words, for the console; Settings shows copy by `bindErrorKind`. */
  bindError?: string
  bindErrorKind?: AgentBindErrorKind
  /** Where `agents.json` lives; absent for an in-memory database. */
  discoveryPath?: string
  agents: AgentSummary[]
  connectedCount: number
  /** A Studio window is attached, so Studio tools can run. */
  studioOpen: boolean
}

export interface AgentsCreateParams {
  name: string
  client: AgentClientKind
}

/** The one time the token exists in the clear. Show it once; never store it. */
export interface AgentCreated {
  agent: AgentSummary
  token: string
}

export interface AgentIdParams {
  id: string
}

/** One row of Settings → Remote → Agents → Activity. */
export interface AgentActivityEntry {
  id: string
  at: string
  agentId: string
  agentName: string
  tool: string
  /** A short rendering of the arguments. */
  summary: string
  outcome: AgentActivityOutcome
  message?: string
  /**
   * D11 (plan 209 S6): on the `agents.activity` event only, the filled
   * catalog notice of a successful onAir call ("Claude Desktop ended the
   * livestream."). The Studio shows it; `agents.activity.list` rows never
   * carry it.
   */
  notice?: string
}

export interface AgentsActivityListParams {
  /** Newest first; default 100, at most 1,000. */
  limit?: number
  agentId?: string
}

export interface AgentsActivityPage {
  entries: AgentActivityEntry[]
}

/** A Studio tool call relayed to the renderer (S3): run it through the
 * Studio action executor and answer with `agent.intent.ack`. */
export interface AgentIntentEvent {
  intentId: string
  agentId: string
  agentName: string
  tool: string
  args: Record<string, unknown>
  /** Epoch ms: the agent stops waiting then, so an intent the Studio hasn't
   * started by then is dropped (plan 209 review fix 1). */
  deadlineAt?: number
  /** The cancel generation it was sent in (`agent.intent.cancel`). */
  generation?: number
}

/** Stop agents, Off or Remove (plan 209 review fix 1): the Studio drops every
 * intent of an older generation it hasn't started, one agent's (`agentId`)
 * or every agent's but Buddy's, and `go_live` stops before it confirms. */
export interface AgentIntentCancelEvent {
  generation: number
  agentId?: string
}

export interface AgentIntentAckParams {
  intentId: string
  ok: boolean
  /** The app's own sentence; the agent reads it. */
  message?: string
  /** The tool's structured result, matching its output schema. */
  result?: Record<string, unknown>
}

/** The Studio's projection for `get_status` and the `list_*` tools (S3),
 * built like the remote surface: allowlisted fields, never a token, a path
 * or a URL. */
export interface AgentSurfacePublishParams {
  surface: Record<string, unknown>
}

export interface AgentAcknowledged {
  ok: true
}

/** Plan 209 S7 (D6, D20): the bridge an agent app runs, from Electron main.
 * `path` is absolute: the app's own copy on macOS and Windows, the stable
 * copy in `~/.local/share/videorc/bin` on Linux, the cargo build in dev. */
export interface AgentBridgeInfo {
  path: string
  /** This install has the bridge; false means Connect can't work. */
  exists: boolean
}

/** Plan 209 S22: the apps "Add to …" writes Videorc into (every one but Other). */
export type AgentAddApp = Exclude<AgentClientKind, 'other'>

/** What "Add to …" did, in the dialog's own sentence. `added` false means the
 * app's file was left alone and the line is the way. */
export interface AgentAddResult {
  added: boolean
  message: string
}
// --- end Agents (plan 209) ---

export interface GlobalShortcutsConfig {
  /** Next/Previous scene. Stored names retained for existing bindings. */
  layoutNext?: string
  layoutPrevious?: string
  /** Migration input only. Layout actions are no longer registered. */
  layouts?: Partial<Record<LayoutPreset, string>>
  /** Position keys (plan 231 D5). Missing uses the platform default; '' clears. */
  sceneSlots?: Partial<Record<1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9, string>>
  scenes?: Record<string, string>
  recordToggle?: string
  streamToggle?: string
  screenHideToggle?: string
  micToggle?: string
  /** Turn system audio on/off (plan 069 S6). Unbound by default. */
  systemAudioToggle?: string
  /** Save a clip: the last seconds, and a mark while recording (plan 068
   * D6; plan 181, redesign R4). Unbound by default. Plan 199: the
   * 30-second clip, as it always was. */
  clipMark?: string
  /** Plan 199 D5: save a 1-minute clip. Unbound by default, so it never
   * steals a game's key. */
  clipMarkLong?: string
}

export interface GlobalShortcutsResult {
  registered: Record<string, boolean>
  /** Main held the config because the shortcut recorder is armed; it
   * registers on disarm and this result says nothing about conflicts. */
  deferred?: true
  /** This session can't hold a global shortcut (Linux on Wayland): nothing
   * was registered, and this says why, as `RuntimeInfo` does. */
  unavailable?: string
}

/** A key event main captured for the Settings shortcut recorder (plan 062).
 * `code` is the physical key; the recorder maps it, never `key`. */
export interface ShortcutRecorderKeyEvent {
  type: 'keyDown' | 'keyUp'
  code: string
  meta: boolean
  control: boolean
  alt: boolean
  shift: boolean
}

export interface ShortcutRecorderArmResult {
  armed: boolean
}

/** Why main refused to mint a session media grant (plan 119, S11). */
export type SessionMediaGrantRefusal =
  /** No such session, no managed file, or the file is gone (or reached through a symlink). */
  | 'not-found'
  /** The session's managed file is not an `.mp4`. */
  | 'not-mp4'
  /** The MP4 exists but has no index yet: the recording is still being finalized. */
  | 'not-ready'

export type SessionMediaGrantResult =
  | { url: string; expiresAt: number }
  | { error: SessionMediaGrantRefusal }

/** How the app is leaving: the whole app, or only its main window (plan 174 S3.1). */
export type AppExitKind = 'quit' | 'close'

export interface VideorcApi {
  getRoomPcmTestResources: () => Promise<RoomPcmResources>
  getRoomNativeMicrophoneResources: () => Promise<RoomPcmResources>
  roomSystemAudioPcm: (command: RoomSystemAudioCommand) => Promise<RoomSystemAudioFrame | null>
  getRoomSystemAudioResources: () => Promise<import('./room-pcm').RoomPcmResources>
  roomMicrophonePcm: RoomMicrophoneApi
  roomPcmTest: (command: RoomPcmCommand) => Promise<RoomPcmFrame | null>
  getRoomFrameTestResources: () => Promise<RoomFrameResources>
  roomFrameTest: (command: RoomFrameCommand) => Promise<RoomFrameReply>
  getRoomProcessedCameraResources: () => Promise<RoomCameraResources>
  roomProcessedCamera: (command: RoomFrameCommand) => Promise<RoomFrameReply>
  roomProcessedCameraFixture: (action: RoomCameraFixtureAction) => Promise<unknown>
  /** Plan 249 S23: whether this run offers the room program as Videorc Camera (dev-gated). */
  roomProgramCameraAvailable: () => Promise<boolean>
  /** Plan 249 S23: open the upload for one room generation; Videorc Camera follows it. */
  openRoomProgramCamera: (generation: number) => Promise<null>
  /** Plan 249 S23: one 1280x720 RGBA frame; `busy`/`offline` frames are dropped. */
  sendRoomProgramCameraFrame: (
    frame: RoomProgramCameraFrame
  ) => Promise<RoomProgramCameraSendOutcome>
  /** Plan 249 S23: end the upload; Videorc Camera returns to its Studio source. */
  closeRoomProgramCamera: (generation: number) => Promise<null>
  getRoomProgramCameraResources: () => Promise<RoomProgramCameraResources>
  /**
   * What this window sits on (plan 208): the solid base (the default) or the
   * OS glass. Main decides it per window and the preload reads it from
   * the window's argv, so the theme bootstrap knows it before the first paint.
   */
  windowGround?: WindowGround
  setGlobalShortcuts?: (shortcuts: GlobalShortcutsConfig) => Promise<GlobalShortcutsResult>
  onGlobalShortcut?: (callback: (action: GlobalShortcutAction) => void) => () => void
  /** While armed, main suspends Videorc's global shortcuts and forwards every
   * main-window key to `onShortcutRecorderKey` instead of the page. */
  setShortcutRecorderArmed?: (armed: boolean) => Promise<ShortcutRecorderArmResult>
  onShortcutRecorderKey?: (callback: (input: ShortcutRecorderKeyEvent) => void) => () => void
  /** Main disarmed on its own (window blur, reload, idle timeout). */
  onShortcutRecorderDisarmed?: (callback: () => void) => () => void
  getBackendConnection: () => Promise<BackendConnection | null>
  getBackendLogs: () => Promise<BackendLogEvent[]>
  getRuntimeInfo: () => Promise<RuntimeInfo>
  retryHardwareAcceleration: () => Promise<RuntimeInfo>
  /**
   * The renderer's answer to `onExitRequest` once the livestream ended (plan
   * 174 S3.1, D2): main lets this one quit or window close through.
   */
  exitApp: (kind: AppExitKind) => Promise<void>
  /** Empty when the person cancels the picker. */
  pickScreenImages: () => Promise<ResourceSelection[]>
  /** Files dropped from Finder or Explorer: one non-image refuses the whole drop. */
  authorizeDroppedScreenImages: (files: File[]) => Promise<ResourceSelection[]>
  /** A takeover batch that stopped early hands back the capabilities it never used. */
  releaseScreenImages: (capabilityIds: string[]) => Promise<void>
  /** Assets → Banners → Import image… (plan 186): PNG, JPEG or WebP, as an
   * `input-file` capability for `banners.importImage`. */
  pickBannerImage: () => Promise<ResourceSelection | null>
  /** Community → Settings → Export… (plan 225 D12): the folder the export
   * goes into, as an `output-directory` capability; null on cancel. */
  pickCommunityExportDirectory: () => Promise<ResourceSelection | null>
  /** Community → Settings → Import… (plan 225 D12): one export file, as an
   * `input-file` capability; null on cancel. */
  pickCommunityImportFile: () => Promise<ResourceSelection | null>
  /** Assets → Banners → Import HTML… (plan 232): an `.html` file or a folder. */
  pickBannerHtml: () => Promise<ResourceSelection | null>
  pickFile: () => Promise<ResourceSelection | null>
  pickDirectory: () => Promise<ResourceSelection | null>
  checkDirectory: (directoryHandleId: string) => Promise<DirectoryFacts>
  authorizeOutputDirectory: (directoryHandleId: string) => Promise<ResourceSelection>
  // Picks a PNG/JPG/WebP and copies it into app-support storage, returning the
  // managed asset (Assets Tab plan, slice A4).
  importBackgroundImage: () => Promise<BackgroundImportResult | null>
  importScheduledThumbnail: () => Promise<ScheduledThumbnail | null>
  /** "Start over": deletes the persona's managed folder. */
  removeBuddyPersona: (personaId: string) => Promise<void>
  /** The bytes of one stored persona image (`<personaId>/<state>.<ext>`) for
   * the Buddy overlay raster to decode (plan 164 S-C2); null when there is
   * no such file. The renderer cannot fetch the managed scheme itself. */
  readBuddyImage: (relativePath: string) => Promise<Uint8Array | null>
  /** One file of a pet pack (plan 168): `manifest.json`, `buddy.json`, a
   * sheet, for the living preview (Phase D). `packId` is a uuid or
   * `bundled:<name>`; null when there is no such file. */
  readBuddyPetFile: (personaId: string, packId: string, file: string) => Promise<Uint8Array | null>
  /** Picks a page-pet pack folder, copies its pack files into the persona's
   * `pets/<uuid>/` and registers it with the backend (plan 168 S-A3); null
   * when the picker was cancelled. Throws the backend's reason on refusal. */
  importBuddyPetFolder: (personaId: string) => Promise<BuddyPetImportResult | null>
  /** One file of a pet creation (plan 168 S-F5): a stored source
   * (`sources/<sheet>-v<n>.png`) or the build's `pack/mascot.webp` and
   * `pack/manifest.json`, from `<personaId>/creations/<buildId>/` under the
   * write root; null when there is no such file. */
  readBuddyCreationFile: (
    personaId: string,
    buildId: string,
    file: string
  ) => Promise<Uint8Array | null>
  backgroundAssetExists: (assetId: string) => Promise<boolean>
  /** Fetch-and-cache a chat avatar from an allowlisted platform CDN; returns a
   * local videorc-asset:// URL or null (disallowed host / fetch failure). */
  cacheChatAvatar: (url: string) => Promise<string | null>
  /** A Twitch GIF Keyboard asset through main's cache (plan 155): the
   * managed local URL, or null when the gate, the size cap, the deadline or
   * the image sniff refused it. */
  cacheChatGif: (url: string) => Promise<string | null>
  /** The main renderer relays Settings → "GIFs in Twitch chat" (plan 155);
   * the Stream Manager window seeds from main's cache and follows pushes. */
  pushChatGifMode: (mode: TwitchGifMode) => Promise<void>
  getChatGifMode: () => Promise<TwitchGifMode>
  onChatGifMode: (callback: (mode: TwitchGifMode) => void) => () => void
  /** The bytes of one cached image (`videorc-asset://avatar/...`) for the
   * highlight card to decode with `createImageBitmap` (plan 095, S3): null
   * when the URL names no managed cache file or it is over the 2 MB cap. */
  readChatAvatar: (localUrl: string) => Promise<Uint8Array | null>
  /** Correlated Comments-window command relay; the main renderer owns the backend socket. */
  sendCommentHighlight: (command: CommentHighlightCommand) => Promise<CommentHighlightState>
  onCommentHighlightRequest: (callback: (command: CommentHighlightCommand) => void) => () => void
  pushCommentHighlightResult: (
    resolution: CommentsCommandResolution<CommentHighlightState>
  ) => Promise<boolean>
  pushCommentHighlightState: (state: CommentHighlightState) => Promise<void>
  getCommentHighlightState: () => Promise<CommentHighlightState>
  onCommentHighlightState: (callback: (state: CommentHighlightState) => void) => () => void
  sendChatFromCommentsWindow: (command: CommentsSendCommand) => Promise<CommentsSendOperation>
  onChatSendRequest: (callback: (command: CommentsSendCommand) => void) => () => void
  pushChatSendResult: (
    resolution: CommentsCommandResolution<CommentsSendOperation>
  ) => Promise<boolean>
  clearComments: (command: CommentsClearCommand) => Promise<LiveChatSnapshot>
  onCommentsClearRequest: (callback: (command: CommentsClearCommand) => void) => () => void
  pushCommentsClearResult: (
    resolution: CommentsCommandResolution<LiveChatSnapshot>
  ) => Promise<boolean>
  /** Mark clip from the Stream Manager (plan 068 D6): the MAIN renderer owns
   * the backend socket and makes the `clip.mark` RPC; the reply says where the
   * mark landed and whether it was saved. */
  getMarkerContext: () => Promise<MarkerContext | null>
  pushMarkerContext: (context: MarkerContext | null) => Promise<boolean>
  onMarkerContext: (callback: (context: MarkerContext | null) => void) => () => void
  markerFromCommentsWindow: (command: MarkerRelayCommand) => Promise<MarkerRelayResult>
  /** A watchdog fix from the Stream Manager's alert card (plan 223 A6): relayed, never run here. */
  watchdogFixFromCommentsWindow: (request: WatchdogFixRequest) => Promise<boolean>
  // Plan 250 S8: the Stream Manager's bell. The list lives in the main
  // window; main keeps the last copy for a Stream Manager that opens later.
  /** Stream Manager: the list as the main window last pushed it. */
  getNotifications: () => Promise<NotificationsSnapshot | null>
  /** Main window: a copy of the list for the Stream Manager. */
  pushNotifications: (snapshot: NotificationsSnapshot | null) => Promise<boolean>
  onNotifications: (callback: (snapshot: NotificationsSnapshot | null) => void) => () => void
  /**
   * Main window: offers a pop-up to the Stream Manager. True when that
   * window is in front and took it; false and the main window shows it.
   */
  pushNotificationPopUp: (popUp: NotificationPopUp) => Promise<boolean>
  onNotificationPopUp: (callback: (popUp: NotificationPopUp) => void) => () => void
  /** Stream Manager: something pressed on an entry, relayed to the main window's store. */
  notificationActFromCommentsWindow: (request: NotificationActRequest) => Promise<boolean>
  onNotificationActRequest: (callback: (request: NotificationActRequest) => void) => () => void
  onMarkerRequest: (callback: (command: MarkerRelayCommand) => void) => () => void
  pushMarkerResult: (resolution: CommentsCommandResolution<MarkerRelayResult>) => Promise<boolean>
  markClipFromCommentsWindow: (command: ClipMarkCommand) => Promise<ClipMarkedEvent>
  onClipMarkRequest: (callback: (command: ClipMarkCommand) => void) => () => void
  pushClipMarkResult: (resolution: CommentsCommandResolution<ClipMarkedEvent>) => Promise<boolean>
  /** Banners in the Stream Manager (plan 186 S7): the Studio renderer pushes
   * the read-only list (`{id, name, shown}`, null until it loads); the window
   * seeds from main's copy and follows. */
  getCommentsBanners: () => Promise<BannerSummary[] | null>
  pushCommentsBanners: (banners: BannerSummary[] | null) => Promise<boolean>
  onCommentsBanners: (callback: (banners: BannerSummary[] | null) => void) => () => void
  /** Show or hide from the Stream Manager: relayed to the MAIN renderer, which
   * owns the backend socket; a refusal comes back as the reply's error. */
  bannerFromCommentsWindow: (command: BannerRelayCommand) => Promise<boolean>
  onBannerRequest: (callback: (command: BannerRelayCommand) => void) => () => void
  pushBannerResult: (resolution: CommentsCommandResolution<boolean>) => Promise<boolean>
  /** Show who followed from the Stream Manager (plan 071, S2): Electron main
   * starts the Twitch reconnect with the follow permission over its admin
   * socket and opens the browser, so the main window's eager bundle carries
   * none of it. Resolves once the browser opened. */
  showFollowNamesFromCommentsWindow: (command: FollowNamesCommand) => Promise<boolean>
  /** "Reconnect Twitch to let Buddy remove messages" from the Stream Manager
   * (plan 140, S5): like Show who followed, main starts the reconnect with
   * every optional permission and opens the browser. Resolves once it opened. */
  reconnectScopesFromCommentsWindow: (command: ScopeReconnectCommand) => Promise<boolean>
  /** The Stream Manager's read-only behaviour chips (plan 174 S3.14a) link to
   * Buddy → Chat, their one home: main shows the main window and opens the
   * Buddy page on that tab through `buddy:deep-link`. Resolves once sent. */
  openBuddyTabFromCommentsWindow: (command: OpenBuddyTabCommand) => Promise<boolean>
  /** "Use Sign in" on a stream-key X destination's chat row (plan 213 J1):
   * main shows the main window and opens that destination in Destinations →
   * Setup through `livestream:open-destination`. Resolves once sent. */
  openDestinationFromCommentsWindow: (command: OpenDestinationCommand) => Promise<boolean>
  /** "Sign in to Videorc" on a chat row that waits on it (plan 215 A3): main
   * shows the main window and asks it to start the sign-in it owns, through
   * `account:sign-in-request`. Resolves once sent. */
  signInToVideorcFromCommentsWindow: (command: SignInToVideorcCommand) => Promise<boolean>
  /** Chat removal relay (plan 140, S6): the Stream Manager's "Remove from
   * chat" and its removal-card answers. The MAIN renderer owns the backend
   * socket and makes the `liveChat.moderation.*` call; the reply is the
   * operation as the backend left it. */
  moderateFromCommentsWindow: (command: CommentsModerationCommand) => Promise<ModerationOperation>
  onModerationRequest: (callback: (command: CommentsModerationCommand) => void) => () => void
  pushModerationResult: (
    resolution: CommentsCommandResolution<ModerationOperation>
  ) => Promise<boolean>
  /** Co-host relay: the main renderer pushes state, the window seeds + follows
   * it, and window actions come back through the same correlated broker. */
  pushCohostWindowState: (state: CohostWindowState) => Promise<void>
  /** Never null: main seeds the relay cache with `offCohostWindowState()`. */
  getCohostWindowState: () => Promise<CohostWindowState>
  onCohostWindowState: (callback: (state: CohostWindowState) => void) => () => void
  sendCohostAction: (command: CohostActionCommand) => Promise<CohostState>
  /** Answers to Buddy's voice command cards (plan 140, S6 part B), relayed
   * like the other Buddy actions: the MAIN renderer makes the call. */
  sendCohostCommand: (command: CohostCommandRelayCommand) => Promise<CohostState>
  onCohostCommandRequest: (callback: (command: CohostCommandRelayCommand) => void) => () => void
  pushCohostCommandResult: (resolution: CommentsCommandResolution<CohostState>) => Promise<boolean>
  onCohostActionRequest: (callback: (command: CohostActionCommand) => void) => () => void
  pushCohostActionResult: (resolution: CommentsCommandResolution<CohostState>) => Promise<boolean>
  /** Turning co-host on (and granting cloud-AI consent) from the Comments
   * window: the MAIN renderer owns both settings, so the window asks. The
   * result is the relayed window state, so the switch never lies. */
  sendCohostEnable: (command: CohostEnableCommand) => Promise<CohostWindowState>
  onCohostEnableRequest: (callback: (command: CohostEnableCommand) => void) => () => void
  pushCohostEnableResult: (
    resolution: CommentsCommandResolution<CohostWindowState>
  ) => Promise<boolean>
  getBundledBackgroundAssets: () => Promise<BackgroundImportResult[]>
  beginAccountSignIn: (authorizeUrl: string) => Promise<void>
  /** Best-effort product-account identity refresh owned by Electron Main's
   * independent admin socket. Never shares the renderer's live-control lane.
   * Resolves `deferred` while a recording or stream is active. */
  refreshAccount: () => Promise<VideorcAccountRefreshResult>
  signOutAccount: () => Promise<VideorcAccountSnapshot>
  getPendingAccountCallbacks: () => Promise<AccountCallbackEnvelope[]>
  acknowledgeAccountCallback: (callbackId: string) => Promise<boolean>
  onAccountCallback: (callback: (envelope: AccountCallbackEnvelope) => void) => () => void
  getPendingOAuthCallbacks: () => Promise<OAuthCallbackEnvelope[]>
  acknowledgeOAuthCallback: (callbackId: string) => Promise<boolean>
  openOAuthUrl: (authUrl: string) => Promise<void>
  /** Open a link from chat in the browser (plan 151): true when it opened,
   * false when main refused it (not http(s), credentials, too long). */
  openChatLink: (url: string) => Promise<boolean>
  getOAuthCallbackRedirectUri: (platform?: string) => Promise<string | null>
  getNativePreviewSurfaceMode: () => Promise<boolean>
  openPreviewWindow: () => Promise<PreviewWindowState>
  closePreviewWindow: () => Promise<PreviewWindowState>
  togglePreviewWindow: () => Promise<PreviewWindowState>
  getPreviewWindowState: () => Promise<PreviewWindowState>
  /** Plan 224 C-G4: the screens and windows the host may share, from main's
   * `desktopCapturer`; empty unless a talk-show room holds the grant. */
  getTalkShowDisplaySources: () => Promise<TalkShowDisplaySource[]>
  /** Plan 224 C-G4: while a room is open the main renderer may open a camera
   * (web `media` video) and, once a source is named, answer one
   * `getDisplayMedia` with it. `{ video: false }` ends both. */
  setTalkShowMediaGrant: (grant: TalkShowMediaGrant) => Promise<boolean>
  reportPreviewPermissionRequired: (
    permissionStatus: Exclude<PreviewPermissionStatus, 'ok'>,
    message?: string,
    generation?: number
  ) => Promise<PreviewWindowState>
  setPreviewWindowAlwaysOnTop: (alwaysOnTop: boolean) => Promise<PreviewWindowState>
  setPreviewWindowMode: (mode: PreviewWindowMode) => Promise<PreviewWindowState>
  reportPreviewDockSlot: (report: DockSlotReport) => Promise<PreviewWindowState>
  setPreviewDockOverlayOpen: (open: boolean) => Promise<PreviewWindowState>
  setPreviewWindowAspectRatio: (width: number, height: number) => Promise<PreviewWindowState>
  onPreviewWindowState: (callback: (state: PreviewWindowState) => void) => () => void
  openNotesWindow: () => Promise<NotesWindowState>
  closeNotesWindow: () => Promise<NotesWindowState>
  getNotesWindowState: () => Promise<NotesWindowState>
  setNotesWindowAlwaysOnTop: (alwaysOnTop: boolean) => Promise<NotesWindowState>
  /** The UI settings store (plan 220 S1.4a) for the windows without a backend
   * socket: main relays `ui.settings.get`/`ui.settings.set` over its admin
   * lane and every landed batch as `onUiSettingsChanged`. The main window
   * reads and writes the store over its own socket instead. */
  getUiSettings: (params?: UiSettingsGetParams) => Promise<UiSettingsSnapshot>
  setUiSettings: (params: UiSettingsSetParams) => Promise<UiSettingsChange>
  onUiSettingsChanged: (callback: (change: UiSettingsChange) => void) => () => void
  getNotesDocument: () => Promise<NotesDocument>
  saveNotesDocument: (patch: Partial<NotesDocument>) => Promise<NotesDocument>
  onNotesFlushRequest: (callback: () => void) => () => void
  onNotesWindowState: (callback: (state: NotesWindowState) => void) => () => void
  onNotesDocument: (callback: (document: NotesDocument) => void) => () => void
  openCommentsWindow: () => Promise<CommentsWindowState>
  closeCommentsWindow: () => Promise<CommentsWindowState>
  toggleCommentsWindow: () => Promise<CommentsWindowState>
  getCommentsWindowState: () => Promise<CommentsWindowState>
  setCommentsWindowAlwaysOnTop: (alwaysOnTop: boolean) => Promise<CommentsWindowState>
  setCommentsWindowHiddenFromStream: (hidden: boolean) => Promise<CommentsWindowState>
  /** The Stream Manager Screen key (plan 230): to the other of its two screens. */
  swapCommentsWindowScreen: (
    request: StreamManagerScreenRequest
  ) => Promise<StreamManagerScreenResult>
  /** The same key held (plan 230): to the front with the focus, or closed
   * when it already has the focus. */
  frontOrCloseCommentsWindow: () => Promise<StreamManagerFrontOrCloseResult>
  setCommentsWindowHighlightAnchor: (anchor: CommentHighlightAnchor) => Promise<CommentsWindowState>
  setCommentsWindowAutoShowActivity: (on: boolean) => Promise<CommentsWindowState>
  onCommentsWindowState: (callback: (state: CommentsWindowState) => void) => () => void
  pushCommentsSnapshot: (view: CommentsViewSnapshot) => Promise<void>
  pushCommentsDelta: (delta: CommentsSnapshotDelta) => Promise<void>
  getCommentsSnapshot: () => Promise<CommentsViewSnapshot | null>
  setCommentsViewMode: (mode: CommentsViewMode) => Promise<CommentsViewSnapshot | null>
  onCommentsSnapshot: (callback: (view: CommentsViewSnapshot) => void) => () => void
  onCommentsDelta: (callback: (delta: CommentsSnapshotDelta) => void) => () => void
  openCaptionsWindow: () => Promise<CaptionsWindowState>
  closeCaptionsWindow: () => Promise<CaptionsWindowState>
  toggleCaptionsWindow: () => Promise<CaptionsWindowState>
  getCaptionsWindowState: () => Promise<CaptionsWindowState>
  setCaptionsWindowAlwaysOnTop: (alwaysOnTop: boolean) => Promise<CaptionsWindowState>
  onCaptionsWindowState: (callback: (state: CaptionsWindowState) => void) => () => void
  pushCaptionSnapshot: (snapshot: CaptionWindowSnapshot) => Promise<void>
  getCaptionSnapshot: () => Promise<CaptionWindowSnapshot | null>
  onCaptionSnapshot: (callback: (snapshot: CaptionWindowSnapshot) => void) => () => void
  pushCaptionLines: (lines: CaptionsUpdate[]) => Promise<void>
  getCaptionLines: () => Promise<CaptionsUpdate[] | null>
  onCaptionLines: (callback: (lines: CaptionsUpdate[]) => void) => () => void
  createNativePreviewSurface: (
    bounds: PreviewSurfaceBounds,
    generation?: number
  ) => Promise<PreviewSurfaceStatus>
  updateNativePreviewSurfaceBounds: (
    bounds: PreviewSurfaceBounds,
    generation?: number
  ) => Promise<PreviewSurfaceStatus>
  applyNativePreviewHostCommands: (
    commands: NativePreviewHostCommand[],
    generation?: number
  ) => Promise<PreviewSurfaceStatus>
  drainNativePreviewHostCommands: (generation?: number) => Promise<PreviewSurfaceStatus>
  updateNativePreviewSurfaceScene: (
    scene: PreviewSurfaceSceneUpdateParams
  ) => Promise<PreviewSurfaceStatus>
  updateNativePreviewSurfaceCompositor: (
    status: PreviewSurfaceCompositorUpdateParams
  ) => Promise<PreviewSurfaceStatus>
  // Keeps the windows' opaque base (and the clear glass's vibrancy) in step
  // with the in-app theme.
  setNativeTheme: (theme: 'dark' | 'light') => Promise<void>
  // True while the MAIN process pumps presents from its own backend socket;
  // the renderer pump stays dormant then and resumes only as a fallback.
  getNativePreviewMainPumpActive: () => Promise<boolean>
  onNativePreviewMainPumpActive: (callback: (active: boolean) => void) => () => void
  setNativePreviewSurfaceFramePollingSuppressed: (
    suppressed: boolean,
    generation: number,
    recordingActive?: boolean
  ) => Promise<PreviewSurfaceStatus>
  destroyNativePreviewSurface: (generation?: number) => Promise<PreviewSurfaceStatus>
  getNativePreviewSurfaceStatus: () => Promise<PreviewSurfaceStatus>
  openSystemPermissions: (pane?: SystemPermissionPane) => Promise<void>
  /** Plan 214 E: one Videorc Camera action in main (System Settings, removal, setup). */
  virtualCameraAction: (action: VirtualCameraAction) => Promise<VirtualCameraActionResult>
  /** The OS's real camera/microphone access state (Electron
   * getMediaAccessStatus — supported on macOS AND Windows). Lets the UI show a
   * truthful chip on Windows, where the audio meter has no capture backend and
   * would otherwise leave the mic stuck on "checked on first use". */
  getMediaAccessStatus: () => Promise<MediaAccessSnapshot>
  /** Fire the native macOS grant prompt in place (no System Settings jump).
   * `restarted` is true only when a fresh grant restarted the capture backend
   * — callers probing a device right after must wait for reconnect first. */
  requestMediaAccess: (pane: 'camera' | 'microphone') => Promise<MediaAccessResult>
  /** Plan 203 S2: ask macOS for Screen & System Audio Recording in place (the
   * request main's launch prime used to make cold). Starts the grant watcher;
   * elsewhere answers 'not-applicable'. */
  requestScreenAccess: () => Promise<ScreenAccessResult>
  /** Plan 203 S2: re-read the watched grant now (window focus, setup open past
   * the watcher's window). A real not-granted → granted transition restarts
   * capture exactly once. */
  recheckPermissionGrants: () => Promise<PermissionRecheckResult>
  /** Plan 203 S2: Reopen Videorc after a grant macOS only honours per launch.
   * Refused while a recording, livestream or capture start is active. */
  relaunchForPermission: () => Promise<RelaunchForPermissionResult>
  /** Plan 203 S5: the main window shows the workspace (not first-run setup):
   * main restores the Preview window from its launch prefs, once per launch. */
  workspaceShown: () => Promise<void>
  revealPermissionTarget: () => Promise<void>
  revealSelectedResource: (capabilityId: string) => Promise<void>
  revealSession: (sessionId: string) => Promise<void>
  revealBackgroundAsset: (assetId: string) => Promise<void>
  /** Shows an exported support bundle in Finder or Explorer (plan 174 S3.18).
   * Main reveals only a bundle file inside the backend's export folder. */
  revealSupportBundle: (path: string) => Promise<void>
  /** Plan 234: Show in Finder for a cloud recording the Library downloaded,
   * by its download job. Main reveals only the MP4 that job saved. */
  revealCloudDownload: (jobId: string) => Promise<void>
  /** Plan 209 S7: where `videorc-mcp` lives, for Settings → Remote → Agents'
   * config lines. `install` (Connect) puts the Linux copy in place (D20). */
  getAgentBridge: (install: boolean) => Promise<AgentBridgeInfo>
  /** Plan 209 S22: "Add to …" writes the agent's entry into that app's own
   * config (or runs `claude mcp add`); main resolves the bridge's path. */
  addAgentToApp: (app: AgentAddApp, token: string) => Promise<AgentAddResult>
  obsDiscover?: () => Promise<ObsDiscovery>
  obsRead?: (collection: string, profile: string) => Promise<ObsSetup | null>
  obsReadStreamKey?: (profile: string) => Promise<string | null>
  pushViewerSample?: (sample: ViewerSample | null) => Promise<void>
  getViewerSample?: () => Promise<ViewerSample | null>
  onViewerSample?: (callback: (sample: ViewerSample | null) => void) => () => void
  /** Stream Manager dashboard relay (plan 055, S7): main renderer -> main -> window. */
  pushDashboard?: (state: LiveDashboardState | null) => Promise<void>
  getDashboard?: () => Promise<LiveDashboardState | null>
  onDashboard?: (callback: (state: LiveDashboardState | null) => void) => () => void
  openSession: (sessionId: string) => Promise<string>
  /**
   * In-app playback (plan 119, S11): mints a short-lived grant for one
   * finalized recording MP4, served Range-aware at
   * `videorc-asset://session-media/<grantId>`. Main-window only. Calling again
   * for the same session renews the grant and keeps its URL while the file is
   * unchanged; the grant also dies with the window.
   */
  grantSessionMedia: (sessionId: string) => Promise<SessionMediaGrantResult>
  trashSessionDeletion: (operationId: string) => Promise<{ deleted: boolean; failedCount: number }>
  onOAuthCallbackUrl: (callback: (envelope: OAuthCallbackEnvelope) => void) => () => void
  /**
   * Page-navigation shortcuts (⌘1–⌘9, ⌘,) routed from the main process. They
   * must come through main: Chromium reserves ⌘+digit (tab switching) and
   * swallows them before the renderer's keydown fires, so a document listener
   * never sees them. Main catches them via `before-input-event` and forwards
   * the raw key here ("1".."9" or ",").
   */
  onShortcutNavigate: (callback: (key: string) => void) => () => void
  /**
   * Plan 170 D18: a `videorc://buddy` link arrived. Main has focused the
   * window and synced the library; the shell opens the Buddy tab, and the
   * creator when `openCreator` (Make it Alive, after the avatar is worn).
   */
  onBuddyDeepLink: (
    callback: (navigation: { openCreator: boolean; tab?: string }) => void
  ) => () => void
  /**
   * Plan 213 J1: the Stream Manager asked to open a destination's connection.
   * Main has shown the window; the shell opens Destinations → Setup on it.
   */
  onOpenDestination: (callback: (navigation: { targetId: string }) => void) => () => void
  /**
   * Plan 215 A3: the Stream Manager asked for the Videorc sign-in. Main has
   * shown the window; the shell starts the sign-in it owns.
   */
  onAccountSignInRequest: (callback: () => void) => () => void
  /**
   * Main was asked to quit (⌘Q, the Dock) or to close the main window (⌘W)
   * while on air (plan 174 S3.1, D2). The shell asks "End livestream and
   * quit?" with "Keep streaming" focused, ends the livestream on a yes and
   * answers with `exitApp`; a no leaves everything as it was.
   */
  onExitRequest: (callback: (kind: AppExitKind) => void) => () => void
  /** Whether the command modifier is physically down; see main's before-input-event. */
  onShortcutModifier: (callback: (held: boolean) => void) => () => void
  /** Whether the main window is on screen (minimise/hide aware, unlike the Page Visibility API here). */
  onWindowVisible: (callback: (visible: boolean) => void) => () => void
  // The stream watchdog (plan 223 A7): main shows the system notification
  // when the Studio isn't the front window, or the alert is critical and
  // has stayed open; a click brings the Studio forward (`onWatchdogFocus`)
  // and never runs the fix.
  notifyWatchdog: (notice: WatchdogNotice) => Promise<boolean>
  onWatchdogFocus: (callback: (alertId: string) => void) => () => void
  /** `powerMonitor.getSystemIdleTime()`, for the still-there check. */
  getSystemIdleSeconds: () => Promise<number>
  /** A fix pressed in the Stream Manager's card, relayed to the Studio (D2). */
  onWatchdogFixRequest: (callback: (request: WatchdogFixRequest) => void) => () => void
  onBackendConnection: (callback: (connection: BackendConnection) => void) => () => void
  onBackendLifecycle: (callback: (event: BackendLifecycleEvent) => void) => () => void
  onBackendLog: (callback: (log: BackendLogEvent) => void) => () => void
  // App self-update (electron-updater) — Settings → About & updates. Packaged
  // builds also check automatically on every launch (silent background flow,
  // opt out via VIDEORC_DISABLE_AUTO_UPDATE=1); the manual button shares the
  // same status. `installUpdate` quits and relaunches, so its promise may
  // never resolve. The install must be blocked by the caller while a capture is
  // live — never interrupt a recording.
  checkForUpdates: () => Promise<UpdateStatus>
  downloadUpdate: () => Promise<UpdateStatus>
  installUpdate: () => Promise<void>
  getUpdateStatus: () => Promise<UpdateStatus>
  onUpdateStatus: (callback: (status: UpdateStatus) => void) => () => void
  // First-frame healing ladder (main → renderer): re-commit the current scene
  // through the backend-owned allocator to displace a stale/foreign compositor
  // scene (see native-preview-first-frame.ts).
  onPreviewSceneResyncRequest: (callback: () => void) => () => void
}

// --- Recording repair (lag cleanup & repair plan) ---

export type QualityVerdict = 'clean' | 'repairable' | 'needs-review'

/**
 * A detected quality issue. The UI renders `FileAssessment.reasons` for humans; this is
 * the structured tag for callers that need to branch on the specific problem.
 */
export interface QualityIssue {
  kind: string
}

/** Read-only quality assessment of one recording (no files are modified). */
export interface FileAssessment {
  path: string
  verdict: QualityVerdict
  issues: QualityIssue[]
  reasons: string[]
  repairable: boolean
  hasBackup: boolean
}

/** The verdict after running the repair gate on one recording. */
export type GateStatus =
  /** `sampled`: plan 200 C8 quick check of a long recording (sampled windows). */
  | { status: 'ready'; path: string; sampled?: boolean }
  | { status: 'repaired'; path: string; interpolated: boolean }
  | {
      status: 'not-hundred-percent'
      path: string
      reasons: string[]
      /** Plan 200 C8: a quick check, reported and never repaired automatically. */
      sampled?: boolean
    }
  | { status: 'failed'; path: string; reason: string }

/** Live per-file progress emitted on the `repair.status` event during a repair. */
export interface RepairStatusEvent {
  path: string
  status: 'checking' | 'repairing' | 'deferred' | 'ready' | 'repaired' | 'not-100' | 'failed'
  reason?: string
}

export interface RepairFileParams {
  path: string
  ffmpegPath?: string
  expectAudio?: boolean
  intendedFps?: number
}

export interface RepairRestoreParams {
  path: string
}

// --- In-app live chat (read-only unified comments feed) ---
// Wire mirror of crates/videorc-backend/src/live_chat.rs. Plan:
// "2026-06-06 - Videorc In-App Livestream Comments Plan". The backend owns
// destination capability, persisted messages/send operations, and live snapshots.

/** Whether a connected account can read live chat for a platform (setup-time audit). */
export type ChatCapabilityState = 'available' | 'needs-reconnect' | 'not-connected' | 'unsupported'

/** Per-platform live-chat readiness, surfaced before Go Live (the `liveChat.capability` result). */
export interface ChatCapability {
  platform: StreamPlatform
  state: ChatCapabilityState
  read: CommentsReadState
  write: CommentsWriteState
  /** "Remove messages" readiness (plan 140); absent without an account. */
  moderate?: CommentsModerateState
  /** True only when chat can actually be read right now. */
  chatReadAvailable: boolean
  requiredScope?: string
  accountId?: string
  accountLabel?: string
  message: string
}

/** Runtime connection state of one platform's chat connector. */
export type LiveChatProviderConnectionState =
  | 'disabled'
  | 'connecting'
  | 'connected'
  | 'reconnecting'
  | 'waiting'
  | 'failed'
  | 'unsupported'
  | 'ended'

export type CommentsReadState =
  | 'connecting'
  | 'ready'
  | 'waiting-for-broadcast-context'
  | 'ended'
  | 'failed'
  | 'unavailable'
  /** A stream-key destination whose platform shares chat only with apps you
   * sign in to (X): Sign in brings it. Not a failure (plan 213 J1). */
  | 'needs-sign-in'
  /** The Videorc sign-in is missing or no longer accepted, so the relay that
   * reads X and Kick chat has nothing to show (plan 215 A1). Not a failure:
   * the connector parks and attaches again when you sign in (A4). */
  | 'needs-videorc-sign-in'

export type CommentsWriteState = 'ready' | 'missing-scope' | 'read-only' | 'failed' | 'unavailable'

/**
 * Whether Videorc can remove a viewer's message on a destination (plan 140):
 * `missing-scope` means reconnect (or authorize X Live), `paused` means the
 * YouTube quota breaker is set.
 */
export type CommentsModerateState = 'ready' | 'missing-scope' | 'unsupported' | 'paused'

/** What kind of chat row a message is — drives styling for monetized/system events. */
export type LiveChatEventType =
  | 'message'
  | 'paid'
  | 'membership'
  | 'system'
  | 'deleted'
  | 'moderation'
  | 'follow'
  /** Activity-only Twitch rows (plan 162): never listed in chat. */
  | 'power-up'
  | 'redemption'

/** Event types listed in Activity and never in the chat list: follows, Twitch
 * Power-ups and channel point redemptions (plan 162). */
export function isActivityOnlyEvent(eventType: LiveChatEventType): boolean {
  return eventType === 'follow' || eventType === 'power-up' || eventType === 'redemption'
}

/** Which Twitch Power-up a viewer paid bits for (plan 162). */
export type LiveChatPowerUpKind = 'celebration' | 'gigantify-an-emote' | 'message-effect' | 'custom'

/** Which channel point reward a viewer redeemed (plan 162). */
export type LiveChatRedemptionKind =
  | 'custom'
  | 'highlighted-message'
  | 'sub-only-message'
  | 'random-emote-unlock'
  | 'chosen-emote-unlock'
  | 'modified-emote-unlock'
  /** An automatic reward Twitch added after this build. */
  | 'other'

export type LiveChatMembershipKind = 'new' | 'upgrade' | 'milestone' | 'gift' | 'gift-received'

/** Twitch subscription notice kinds, kebab-cased from EventSub's `notice_type`. */
export type LiveChatSubscriptionKind =
  | 'sub'
  | 'resub'
  | 'sub-gift'
  | 'community-sub-gift'
  | 'gift-paid-upgrade'
  | 'prime-paid-upgrade'
  | 'pay-it-forward'

/**
 * Structured event facts (wire mirror of live_chat.rs `LiveChatEventDetails`,
 * plan 055). Absent on plain chat. Amounts are micros of `currency`; a Twitch
 * `tier` is `1000`/`2000`/`3000`.
 */
export type LiveChatEventDetails =
  | {
      kind: 'super-chat'
      amountMicros: number
      currency: string
      amountDisplay: string
      tier?: number
    }
  | {
      kind: 'super-sticker'
      amountMicros: number
      currency: string
      amountDisplay: string
      altText?: string
    }
  | {
      kind: 'membership'
      membership: LiveChatMembershipKind
      levelName?: string
      months?: number
      giftCount?: number
    }
  | {
      kind: 'subscription'
      subscription: LiveChatSubscriptionKind
      tier?: string
      isPrime: boolean
      months?: number
      streakMonths?: number
      giftCount?: number
      recipientName?: string
      /** Ties Twitch's single gifts to their community gift. */
      communityGiftId?: string
    }
  | { kind: 'cheer'; bits: number }
  /** Kick KICKs (plan 066): `amount` in KICKs, `giftName` the gift ("Rage Quit"). */
  | { kind: 'kicks'; amount: number; giftName?: string }
  | { kind: 'raid'; viewerCount: number }
  | { kind: 'announcement'; color?: string }
  /** `handle`: the @-mentionable login when the platform sent one (plan 071). */
  | { kind: 'follow'; handle?: string }
  /** A Twitch watch streak (plan 151): `streakCount` streams in a row.
   * `channelPointsAwarded` is what the viewer earned; kept, never shown. */
  | { kind: 'watch-streak'; streakCount: number; channelPointsAwarded?: number }
  /** A Twitch Power-up paid with bits (plan 162); `emoteName` when
   * gigantified, `title` a Custom Power-up's own name (plan 163). */
  | {
      kind: 'power-up'
      bits: number
      powerUp: LiveChatPowerUpKind
      emoteName?: string
      title?: string
    }
  /** A Twitch channel point redemption (plan 162). `title` is a custom
   * reward's; automatic rewards have none. `pointsName` is the channel's own
   * name for its points ("Orc Gold", plan 163), absent for Twitch's default. */
  | {
      kind: 'redemption'
      reward: LiveChatRedemptionKind
      channelPoints: number
      title?: string
      emoteName?: string
      pointsName?: string
    }

/** The message a chat message replies to, when the platform threads replies. */
export interface LiveChatReply {
  parentMessageId: string
  parentAuthorName: string
  parentText: string
}

/** Live connector state for one platform within a session. */
export interface LiveChatProviderState {
  id: string
  platform: StreamPlatform
  targetId?: string
  accountId?: string
  accountLabel?: string
  read: CommentsReadState
  write: CommentsWriteState
  /** "Remove messages" readiness (plan 140), next to `write`; absent without an account. */
  moderate?: CommentsModerateState
  state: LiveChatProviderConnectionState
  message: string
  lastConnectedAt?: string
  lastMessageAt?: string
  lastError?: string
  /**
   * While `state` is `waiting` for a known reason with a known end (the
   * YouTube quota pause, plan 094): when the connector resumes, RFC 3339.
   * Shown in local time; absent otherwise.
   */
  retryAt?: string
}

/** A rich-text fragment of a message (plain text, emote, mention, …). */
export interface LiveChatMessageFragment {
  type: string
  text: string
  imageUrl?: string
  /** A 7TV zero-width emote (plan 089): drawn on top of the emote before it. */
  zeroWidth?: boolean
}

/** Where 7TV emotes stand (plan 089): the line under the Settings switch. */
export type SevenTvState = 'off' | 'idle' | 'loading' | 'linked' | 'notLinked' | 'error'

export interface SevenTvStatus {
  state: SevenTvState
  setName?: string
  emoteCount?: number
  globalCount?: number
  platforms?: StreamPlatform[]
  error?: string
}

/** `liveChat.emotes.get` / `.set`, and the `liveChat.emotes` event. */
export interface ChatEmotesSettings {
  sevenTv: boolean
  sevenTvStatus: SevenTvStatus
  /** Settings → General → "GIFs in Twitch chat" (plan 155, D6). */
  twitchGifs: TwitchGifMode
}

export interface ChatEmotesSettingsPatch {
  sevenTv?: boolean
  twitchGifs?: TwitchGifMode
}

/**
 * The organization badge a platform shows next to an affiliated author's name:
 * X's affiliation, a Verified Organization's logo (plan 086).
 */
export interface LiveChatAuthorAffiliation {
  /** Always `https://`; main's avatar cache serves it to the renderer. */
  badgeUrl: string
  /** The organization's name, e.g. "Neon". */
  description?: string
  url?: string
}

/**
 * The verified check a platform shows beside an author's name: X's Premium
 * (blue), Verified Organization (gold) or government (gray) check (plan 167).
 */
export type LiveChatAuthorVerified = 'blue' | 'business' | 'government'

/** One normalized, SQLite-persisted chat message. `id` is the app-level dedupe key. */
export interface LiveChatMessage {
  id: string
  providerMessageId: string
  platform: StreamPlatform
  targetId?: string
  sessionId: string
  authorId?: string
  authorName: string
  authorAvatarUrl?: string
  authorBadges: string[]
  authorAffiliation?: LiveChatAuthorAffiliation
  /** X's verified check beside the name (plan 167); absent when unverified. */
  authorVerified?: LiveChatAuthorVerified
  authorRoles: string[]
  publishedAt: string
  receivedAt: string
  messageText: string
  fragments: LiveChatMessageFragment[]
  eventType: LiveChatEventType
  amountText?: string
  isDeleted: boolean
  rawProviderType?: string
  details?: LiveChatEventDetails
  reply?: LiveChatReply
  /** The author's first message in the channel (Twitch intro, or unseen in earlier sessions). */
  firstMessage?: boolean
  /**
   * A returning person's arrival facts (plan 225 D11): only on the arrival
   * row, never on a first-timer's, a bot's or the streamer's. Absent, never
   * null. The chip is pure render from it.
   */
  arrival?: ViewerArrival
}

/** Authoritative live-chat snapshot: provider rows + persisted/buffered messages + unread count. */
export interface LiveChatSnapshot {
  /** Renderer/broker delivery evidence; absent on backend/history hydration. */
  delivery?: ChatDelivery
  sessionId?: string
  providers: LiveChatProviderState[]
  messages: LiveChatMessage[]
  unreadCount: number
  updatedAt: string
}

/** Incremental main-renderer -> Comments-window transport after the initial snapshot seed. */
export type CommentsSnapshotDelta =
  | { kind: 'adopt'; deliveryBoundary: ChatDeliveryBoundary; sessionId?: string; updatedAt: string }
  | { kind: 'message'; message: LiveChatMessage; sessionId?: string }
  | { kind: 'provider'; provider: LiveChatProviderState; sessionId?: string; updatedAt: string }
  | {
      kind: 'clear'
      sessionId?: string
      updatedAt: string
      deliveryBoundary?: ChatDeliveryBoundary
    }

/** An empty snapshot for the renderer store before any chat session starts. */
export function createEmptyLiveChatSnapshot(updatedAt: string): LiveChatSnapshot {
  return {
    providers: [],
    messages: [],
    unreadCount: 0,
    updatedAt
  }
}

/** `liveChat.send` params (wire mirror of live_chat.rs `CommentsSendParams`). */
export interface CommentsSendParams {
  operationId: string
  sessionId: string
  text: string
  /** Co-host reply: on a terminal `sent`/`partial` phase the engine marks this question answered. */
  inReplyToQuestionId?: string
  /** Only these providers; absent sends to every provider. */
  destinationIds?: string[]
}

// --- Live Chat Co-host (Premium cloud AI) ---
// Wire mirror of crates/videorc-backend/src/cohost.rs. Plan:
// "2026-08-22 - Videorc Live Chat Co-host Plan". The backend owns the tick
// scheduler, the open-question set, flags, mood, and readiness; the renderer
// only renders `cohost.state` and calls `cohost.*` RPCs. Reply sends reuse
// `liveChat.send` with `inReplyToQuestionId`.

export type CohostTone = 'friendly' | 'short' | 'professional'
export type CohostStatus = 'off' | 'listening' | 'paused' | 'error'
export type CohostReason =
  | 'premium-required'
  | 'consent-required'
  | 'session-expired'
  | 'signed-out'
  | 'quota-exhausted'
  | 'server-unconfigured'
  | 'network'
  | 'gateway-error'
  | 'own-key'
export type CohostPriority = 'high' | 'normal' | 'low'
export type CohostMood = 'hype' | 'calm' | 'tense' | 'mixed'
/**
 * Tick wire v2 vocabulary. It WILL grow: a kind this build does not know
 * arrives as `unknown` (the backend's serde catch-all) and renders generically.
 */
export type CohostFlagKind =
  | 'toxicity'
  | 'spam'
  | 'self-promo'
  | 'personal-info'
  | 'hate'
  | 'harassment'
  | 'threat'
  | 'sexual'
  | 'scam'
  | 'self-harm'
  | 'spoiler'
  | 'impersonation'
  | 'rule'
  | 'unknown'
export type CohostFlagSeverity = 'high' | 'medium' | 'low'
export type CohostFlagTarget = 'streamer' | 'viewer' | 'group'
/** A SUGGESTED moderation action. The desktop only labels it. */
export type CohostFlagAction = 'hide' | 'timeout' | 'ban'
export type CohostHighlightType = 'question' | 'joke' | 'praise' | 'insight' | 'milestone' | 'other'
export type CohostAlertKind = 'audio' | 'video' | 'stream-health' | 'game' | 'other'

/** Persisted per-profile co-host settings (`cohost.settings.get/set`). */
export interface CohostSettings {
  enabled: boolean
  tone: CohostTone
  /** Streamer notes the model answers from; at most 4000 characters. */
  notes: string
  /**
   * Buddy's picks go on stream by themselves: the server's suggested
   * comments and high-priority questions, under the engine's cadence rules
   * (default off).
   */
  autoHighlight: boolean
  /**
   * The comment the streamer is talking about goes on stream by itself
   * (default off; needs `listen` or live captions, wired in plan 060 S3).
   */
  voiceHighlight: boolean
  /** Plain-language chat rules the co-host flags against; ≤ 10 × 120 chars. */
  rules: string[]
  /**
   * Buddy hears the microphone for the whole live stream, as text, even with
   * live captions off (plan 068; default off).
   */
  listen: boolean
  /**
   * Plan 140: "Commands need 'Buddy' first". On, the structured phrases
   * ("remove it from our chat") stop working without the wake word
   * (default off).
   */
  wakeWordRequired: boolean
  /**
   * Plan 140: how a voice removal is confirmed. `confirm` (the default) waits
   * for a yes; `countdown` runs after 5 s unless cancelled, except on YouTube,
   * which always waits for a yes.
   */
  removeConfirm: RemoveConfirmMode
  /** The user's creature (plan 164 S-A2). The backend always sends it. */
  persona: CohostPersona
  /** Automatic chat (plan 164 S-A2). Everything off by default. */
  autoChat: CohostAutoChat
  /**
   * Know your viewers (plan 225): the community store's switches and the
   * regular threshold. Absent only from an older backend; the renderer then
   * reads Rust's defaults (store on, welcomes on, 3 streams).
   */
  community?: CommunitySettings
}

/** The avatar's state images (plan 164 D16). `idle` is required on stream;
 * the others fall back to it. */
export type CohostAvatarState = 'idle' | 'talk' | 'laugh' | 'think'
export const COHOST_AVATAR_STATES: readonly CohostAvatarState[] = ['idle', 'talk', 'laugh', 'think']
/** How the comic bubble is drawn (plan 164 D17). */
export type CohostBubbleStyle = 'speech' | 'thought' | 'shout'
/** Where the persona's images came from; `default` is the bundled pack. */
export type CohostPersonaSource = 'default' | 'uploaded' | 'generated'

/**
 * The user's creature (plan 164): name, personality and looks. `images` are
 * relative paths under the managed buddy-assets root (`<personaId>/<state>.<ext>`),
 * absent (never null) for a state with no image.
 */
export interface CohostPersona {
  /** Names the asset folder; regenerated by "Start over". `default` on a fresh install. */
  id: string
  /** 1 to 24 characters. */
  name: string
  /** At most 1200 characters. */
  personality: string
  bubbleStyle: CohostBubbleStyle
  images: Partial<Record<CohostAvatarState, string>>
  source: CohostPersonaSource
  /** Still or Alive (plan 168 D2). The backend always sends it. */
  avatar: BuddyAvatar
  /** How the Buddy moves on air (plan 168 D10, D13, D15). */
  motion: BuddyMotionSettings
  /** Per-trigger reaction overrides (plan 168 D14); `{}` uses D14's defaults. */
  reactions: BuddyReactionTable
  /**
   * The library avatar this Buddy is (plan 170 D12): a user avatar's uuid or
   * `official:<slug>`. Absent (never null) for a Buddy made only on this
   * computer (an imported pack, a look kept while signed out) and for the
   * untouched default; sync never overwrites a Buddy without it unless it is
   * the untouched default. 1 to 64 characters.
   */
  libraryAvatarId?: BuddyLibraryId
}

/**
 * How Buddy talks on its own (plan 211 D1): `off` says nothing, `bubble`
 * speaks on stream in its bubble and never in chat, `suggest` proposes a
 * card the streamer clicks to post. The one truth (`autoChat.talk`).
 */
export type CohostTalkMode = 'off' | 'bubble' | 'suggest'
/**
 * Legacy (plan 211 D3): the `autoChat.mode` apps from before plan 211 read.
 * The backend writes it as the projection of `talk` (Bubble → `off`, never
 * `auto`). The renderer never reads it; it only rides along in the block.
 */
export type CohostAutoChatMode = 'off' | 'suggest' | 'auto'
/** The activity kinds a greeting template answers (plan 164). */
export type CohostActivityTemplateKind =
  | 'follow'
  | 'sub'
  | 'resub'
  | 'sub-gift'
  | 'community-sub-gift'
  | 'membership'
  | 'cheer'
  | 'kicks'
  | 'super-chat'
  | 'super-sticker'
  | 'raid'
  | 'watch-streak'
  | 'power-up'
  | 'redemption'
export const COHOST_ACTIVITY_TEMPLATE_KINDS: readonly CohostActivityTemplateKind[] = [
  'follow',
  'sub',
  'resub',
  'sub-gift',
  'community-sub-gift',
  'membership',
  'cheer',
  'kicks',
  'super-chat',
  'super-sticker',
  'raid',
  'watch-streak',
  'power-up',
  'redemption'
]
export type CohostGreetingPlatform = 'twitch' | 'youtube' | 'kick' | 'x'
/** The avatar state an utterance shows (plan 164 D18); never `idle`. */
export type CohostUtteranceState = 'talk' | 'laugh' | 'think'

export interface CohostGreetingTemplate {
  id: string
  kind: CohostActivityTemplateKind
  /** Omitted means any platform. */
  platform?: CohostGreetingPlatform
  /** 1 to 200 characters, fields in braces (`{name}`). */
  text: string
  state: CohostUtteranceState
  enabled: boolean
  /** Plan 168 D14: the reaction this greeting plays (a reaction id of the
   * pack, or `none`); it wins over the trigger's. Absent, never null. */
  reaction?: string
}

export interface CohostCooldownBehaviour {
  enabled: boolean
  /** 1 to 3600. */
  cooldownSeconds: number
}

/**
 * The two welcome kinds (plan 192 D2): a chatter's first message ever in the
 * channel, and their first this stream after an earlier one. They live in
 * `greetings.welcomes`, never in `templates[]`, so an older app never meets
 * an unknown template kind (S1.1).
 */
export type CohostWelcomeKind = 'first-time' | 'returning' | 'regular' | 'comeback' | 'milestone'
export const COHOST_WELCOME_KINDS: readonly CohostWelcomeKind[] = [
  'first-time',
  'returning',
  'regular',
  'comeback',
  'milestone'
]

/**
 * One welcome's line (plan 192 S1.1). `text` absent (never null, never
 * empty) posts the built-in line; at most 200 UTF-16 units. `state` absent
 * reads as `talk`; `reaction` is a reaction id of the pack, or `none`.
 */
export interface CohostWelcomeLine {
  enabled: boolean
  text?: string
  state?: CohostUtteranceState
  reaction?: string
}

/**
 * First-time and returning chatters, each with its own line (plan 192 D2);
 * plan 225 D9 adds a regular's arrival, a comeback and a milestone. The
 * three are absent from an older backend (read as on, built-in lines).
 */
export interface CohostGreetingWelcomes {
  firstTime: CohostWelcomeLine
  returning: CohostWelcomeLine
  regular?: CohostWelcomeLine
  comeback?: CohostWelcomeLine
  milestone?: CohostWelcomeLine
}

/**
 * Greetings (plan 164 D5, plan 192). An empty `templates` list posts the
 * built-in lines (D1). `ai` and `welcomes` are absent only from an older
 * backend; the renderer then reads both as on, Rust's defaults.
 */
export interface CohostGreetings {
  enabled: boolean
  templates: CohostGreetingTemplate[]
  /** Plan 192 D3: Buddy writes each greeting itself (Premium, cloud AI). */
  ai?: boolean
  /** Plan 192 D2: welcome first-time and returning chatters. */
  welcomes?: CohostGreetingWelcomes
}

/** Automatic chat (plan 164 D5): one talk mode, three behaviours. */
export interface CohostAutoChat {
  /** Plan 211 D3: how Buddy talks. The backend always returns it after
   * normalization; the renderer reads and writes only this field. */
  talk: CohostTalkMode
  /** Legacy, for older apps (plan 211 D3): written by the backend as the
   * projection of `talk`; never read. */
  mode: CohostAutoChatMode
  greetings: CohostGreetings
  /** Default on (plan 192 D5), cooldown 20 s. */
  answers: CohostCooldownBehaviour
  /** Default cooldown 240 s. */
  banter: CohostCooldownBehaviour
}

// --- Buddy look (plan 169 D8, D9) ---

/** `cohost.avatar.create`: a description, an inspiration picture (base64
 * WebP, JPEG or PNG, at most 3 MB decoded) or both. Accepted at once; the set arrives as
 * `cohost.avatar.progress` and `cohost.avatar.draft` events. */
export interface CohostAvatarCreateParams {
  /** 1 to 600 characters. */
  description?: string
  inspirationBase64?: string
  /** Plan 170 D13: the library avatar's name (1 to 24; the persona's name
   * when absent), personality (0 to 1200) and "About you" (0 to 4000). */
  name?: string
  personality?: string
  context?: string
}

/** The states a draft can redo; idle has no Redo (Try again makes a new character). */
export type CohostAvatarRedoState = Exclude<CohostAvatarState, 'idle'>

/** `cohost.avatar.redo`: one state of the draft, made again from its idle. */
export interface CohostAvatarRedoParams {
  requestId: string
  state: CohostAvatarRedoState
}

/** `cohost.avatar.keep` and `cohost.avatar.discard`. */
export interface CohostAvatarRequestIdParams {
  requestId: string
}

/** What create and redo answer at once: the id their events carry. */
export interface CohostAvatarAccepted {
  requestId: string
}

/** Why one picture failed: the web's code and the tile's line. */
export interface CohostAvatarErrorDetail {
  code: string
  message: string
}

export type CohostAvatarPhase = 'working' | 'done' | 'failed'

/** `cohost.avatar.progress`: one state's step. `path` (the draft picture,
 * relative to the buddy root) on `done`, `error` on `failed`. */
export interface CohostAvatarProgressEvent {
  requestId: string
  state: CohostAvatarState
  phase: CohostAvatarPhase
  path?: string
  error?: CohostAvatarErrorDetail
}

/** A draft look (`cohost.avatar.draft`): the pictures it holds
 * (`<personaId>/drafts/<requestId>/<state>.png`) and why any other state is
 * missing. Idle is always there. */
export interface CohostAvatarDraft {
  requestId: string
  images: Partial<Record<CohostAvatarState, string>>
  failed: Partial<Record<CohostAvatarState, CohostAvatarErrorDetail>>
  /** Plan 170 D13: the account library avatar this draft already is (a
   * uuid; it is saved on both sides as soon as it is made). Absent for a
   * draft made by the plan 169 route (an older web). */
  libraryAvatarId?: string
}

export type CohostAvatarJobKind = 'create' | 'redo'

/** The look job running now (one at a time per process). */
export interface CohostAvatarRunning {
  requestId: string
  kind: CohostAvatarJobKind
  /** The state a redo remakes. */
  state?: CohostAvatarState
}

/** `cohost.avatar.draft.get` and `cohost.avatar.discard`: the active
 * Buddy's draft (one left on disk is offered again) and the running job. */
export interface CohostAvatarDraftStatus {
  draft?: CohostAvatarDraft
  running?: CohostAvatarRunning
}

/** `cohost.settings.set`: absent fields are unchanged. */
export interface CohostSettingsPatch {
  enabled?: boolean
  tone?: CohostTone
  notes?: string
  autoHighlight?: boolean
  voiceHighlight?: boolean
  /** Replaces the whole list; the backend trims, drops empties and caps it. */
  rules?: string[]
  listen?: boolean
  wakeWordRequired?: boolean
  removeConfirm?: RemoveConfirmMode
  /** Replaces the whole persona; the backend validates and trims it. */
  persona?: CohostPersona
  /** Replaces the whole block; the backend validates it. */
  autoChat?: CohostAutoChat
  /** Replaces the whole community block (plan 225); the backend clamps it. */
  community?: CommunitySettings
}

// --- Overlay layout (plan 164) ---------------------------------------------
// Where the highlight card, the caption bar and the Buddy sit on each output
// orientation and which outputs carry them. Backend-owned (`app_settings`
// key `overlayLayout`), served by `overlays.layout.get/set`. Placement lives
// on the Live Scene canvas and nowhere else; the Stream Manager corner menu
// is a snap that writes the same rect.

/** A normalized rect in canvas units: x/w over the width, y/h over the height. */
export interface OverlayRect {
  x: number
  y: number
  w: number
  h: number
}

export interface OverlayItemLayout {
  horizontal: OverlayRect
  vertical: OverlayRect
  showOnStream: boolean
  showInRecording: boolean
}

/** The placeable overlay items; `chat` (plan 215 G) is the chat box, off by
 * default because it shows viewers' names. */
export const OVERLAY_ITEMS = ['highlight', 'captions', 'buddy', 'chat'] as const
export type OverlayItem = (typeof OVERLAY_ITEMS)[number]

export type OverlayLayout = Record<OverlayItem, OverlayItemLayout>

export type OverlayOrientation = 'horizontal' | 'vertical'

/** Snap presets: the four corners plus the centred bottom bar captions use. */
export type OverlaySnap =
  | 'top-left'
  | 'top-right'
  | 'bottom-left'
  | 'bottom-right'
  | 'bottom-center'

/** Smallest side a placed rect may have (canvas units); mirrors Rust. */
export const OVERLAY_RECT_MIN_SIZE = 0.02

export interface MigrateHighlightAnchorParams {
  anchor: CommentHighlightAnchor
}
// --- end overlay layout (plan 164) ------------------------------------------

// --- UI settings store (plan 220 S1.4a) ------------------------------------
// The key-value product state every window used to keep in `localStorage`,
// now one backend row per key (`app_settings`, namespace `ui:`), read through
// `ui.settings.get`, written in batches through `ui.settings.set` and
// announced to every window as `ui.settings.changed`. Keys are the renderer's
// `localStorage` names (`videorc.settings`, ...). Mirrors Rust
// `videorc_protocol::ui_settings`; the limits mirror `ui_settings.rs`.

/** Any JSON. A top-level value is never `null`: that is a delete. */
export type UiSettingsJson =
  | string
  | number
  | boolean
  | null
  | UiSettingsJson[]
  | { [key: string]: UiSettingsJson }
export type UiSettingsValue = Exclude<UiSettingsJson, null>

/** A key is 1 to 256 characters, no control characters, no surrounding whitespace. */
export const UI_SETTINGS_KEY_MAX_CHARS = 256
/** Largest value, serialized (8 MiB: a previous release's whole scene library fits). */
export const UI_SETTINGS_VALUE_MAX_BYTES = 8 * 1024 * 1024
/** Most keys one batch (puts plus deletes) or one read may name. */
export const UI_SETTINGS_BATCH_MAX_KEYS = 256
/** Largest batch, every value serialized (12 MiB). */
export const UI_SETTINGS_BATCH_MAX_BYTES = 12 * 1024 * 1024
/** Longest writer id. */
export const UI_SETTINGS_WRITER_MAX_CHARS = 128

/** No `keys` (or an empty list) reads the whole store. */
export interface UiSettingsGetParams {
  keys?: string[]
}

export interface UiSettingsSnapshot {
  entries: Record<string, UiSettingsValue>
  /** Bumped by every batch that lands something. */
  revision: number
  /** Whether the one-time `localStorage` migration has run on this profile. */
  localStorageMigrated: boolean
}

/** One batch of puts and deletes, applied in one transaction. */
export interface UiSettingsSetParams {
  put?: Record<string, UiSettingsValue>
  delete?: string[]
  /** Puts land only on keys the store does not hold yet (the migration). */
  ifAbsent?: boolean
  /** Marks the one-time `localStorage` migration done. */
  localStorageMigrated?: boolean
  /**
   * A journal replay's write times (Unix ms) by key: a key the store changed
   * after that time is left out. Every key named here is put or deleted.
   */
  unlessUpdatedAfter?: Record<string, number>
  /** The writing window's id, echoed on the event so it can skip its own change. */
  writer?: string
}

/** `ui.settings.set`'s answer and the `ui.settings.changed` event: what landed. */
export interface UiSettingsChange {
  revision: number
  put: Record<string, UiSettingsValue>
  delete: string[]
  writer?: string
}
// --- end UI settings store (plan 220 S1.4a) --------------------------------

// --- Banners (plan 186) -----------------------------------------------------
// The streamer's own images placed anywhere on the picture. Backend-owned
// (SQLite `banners`, images in the managed `Banners` dir beside `Screens`).
// One set for every scene; `shown` survives a relaunch. Places reuse the
// overlay model: a normalized `OverlayRect` per orientation and the two
// "Appears in" switches. Pinned by `protocol-fixtures/high-risk-contracts.json`
// → `banner`.

/** At most this many banners in Assets (plan 186 D7). */
export const BANNER_MAX_COUNT = 24
/** At most this many banners showing at once (plan 186 D7). */
export const BANNER_MAX_SHOWN = 4
export const BANNER_OPACITY_MIN = 0.2
export const BANNER_OPACITY_MAX = 1

/**
 * What a banner's picture is (plan 232). Only `'html'` is ever on the wire:
 * an image banner carries no `kind` at all.
 */
export type BannerKind = 'html'

export interface Banner {
  /** Stable UUID, used by remotes, the Stream Deck and `/banner`. */
  id: string
  name: string
  /**
   * Plan 232: `'html'` for an HTML overlay, a web page with a transparent
   * background that main renders offscreen. Omitted for an image, never
   * `null`.
   */
  kind?: BannerKind
  /**
   * Basename in the managed Banners dir, `<id>.png`. Never a path. For an
   * HTML overlay it is the page's own picture, which exists a second after
   * the overlay first shows.
   */
  imageFile: string
  /** Basename of the ~480 px thumbnail, `<id>.thumb.png`. */
  thumbnailFile: string
  /** Pixel size of the stored image; for an HTML overlay, the page size in CSS pixels. */
  width: number
  height: number
  hasAlpha: boolean
  /** Assets order, also the drawing order: later is on top. */
  sortOrder: number
  /** Showing now. Persists across a relaunch. */
  shown: boolean
  horizontal: OverlayRect
  vertical: OverlayRect
  /** "Appears in: Stream". */
  showOnStream: boolean
  /** "Appears in: Recording". */
  showInRecording: boolean
  /** 0.2 to 1.0. */
  opacity: number
  /** Phase 2 timer: omitted when off, never `null`. */
  hideAfterSec?: number
  /** Phase 2 timer: omitted when off, never `null`. */
  repeatEveryMin?: number
  createdAt: string
  updatedAt: string
}

/** `banners.importImage`: a main-issued `input-file` capability. */
export interface BannerImportImageParams {
  sourceCapability: string
}

/**
 * `banners.importHtml` (plan 232): a main-issued `input-file` capability for
 * one `.html` file, or `input-directory` for a folder with `index.html`.
 */
export interface BannerImportHtmlParams {
  sourceCapability: string
}

/** The largest frame main sends for one HTML overlay: a 1080p frame (plan 232 D7). */
export const HTML_OVERLAY_MAX_FRAME_PIXELS = 1920 * 1080
/** The highest rate an HTML overlay renders at (plan 232 D7). */
export const HTML_OVERLAY_MAX_FPS = 30
/** The most HTML overlays main ever renders at once: the banners showing. */
export const HTML_OVERLAY_MAX_TARGETS = BANNER_MAX_SHOWN

/**
 * One HTML overlay main renders now (plan 232 "Targets"): the page size in
 * CSS pixels, the frame size in device pixels, and the rate.
 */
export interface HtmlOverlayTarget {
  id: string
  pageWidth: number
  pageHeight: number
  frameWidth: number
  frameHeight: number
  fps: number
}

/** `htmlOverlays.targets` (event) and `htmlOverlays.targets.get`. */
export interface HtmlOverlayTargets {
  targets: HtmlOverlayTarget[]
}

/** What main says about a page it hosts. */
export type HtmlOverlayHostState = 'loading' | 'live' | 'failed'

/** `htmlOverlays.host.report`, main only (the admin role). */
export interface HtmlOverlayHostReportParams {
  id: string
  state: HtmlOverlayHostState
  /** Why the page failed, in words the streamer can read. */
  detail?: string
  /** Requests the network rule cancelled (plan 232 D5). */
  blockedRequests?: number
}

/**
 * Where a showing HTML overlay stands. `unavailable`: it cannot be drawn
 * here (the running session); `detail` is the sentence to show.
 */
export type HtmlOverlayState = 'loading' | 'live' | 'failed' | 'unavailable'

export interface HtmlOverlayStatus {
  id: string
  state: HtmlOverlayState
  /** The one sentence to show when the overlay is not live. Omitted otherwise. */
  detail?: string
  /** The size of the last frame, while live. */
  frameWidth?: number
  frameHeight?: number
  /** Requests the network rule cancelled; omitted when none. */
  blockedRequests?: number
}

/** `htmlOverlays.status` (event) and `htmlOverlays.status.get`. */
export interface HtmlOverlayStatuses {
  overlays: HtmlOverlayStatus[]
}

/** `htmlOverlays.stats`: the backend's side of the frame transport, for the smoke and the measured cost. */
export interface HtmlOverlayStats {
  framesReceived: number
  framesDropped: number
  bytesReceived: number
  convertMicros: number
  uploadsOpened: number
}

/** `banners.update`: only the fields to change. A timer of `0` turns it off. */
export interface BannerUpdateParams {
  id: string
  name?: string
  horizontal?: OverlayRect
  vertical?: OverlayRect
  showOnStream?: boolean
  showInRecording?: boolean
  opacity?: number
  hideAfterSec?: number
  repeatEveryMin?: number
}

/** `banners.reorder`: every banner id in the new Assets order. */
export interface BannerReorderParams {
  ids: string[]
}

/** `banners.delete` and `banners.show`. */
export interface BannerIdParams {
  id: string
}

/** `banners.hide`: one banner, or every banner when `id` is absent. */
export interface BannerHideParams {
  id?: string
}
// --- end banners (plan 186) -------------------------------------------------

// --- Soundboard (plan 189) ---------------------------------------------------
// Short sounds the streamer plays into the recording and every stream.
// Backend-owned (SQLite `sounds` and `sound_settings`, files in the managed
// `Sounds` dir as 48 kHz stereo s16 WAV, trimmed). The backend mixes a
// playing sound into the session audio bus at the press instant; the main
// window's monitor plays the same file to the streamer. Pinned by
// `protocol-fixtures/high-risk-contracts.json` → `sound`.

/** At most this many sounds (plan 189 D8). */
export const SOUND_MAX_COUNT = 24
/** The longest sound, after the trim (D8). */
export const SOUND_MAX_DURATION_MS = 30_000
/** All sounds together (D8): bounds the backend's resident PCM. */
export const SOUND_TOTAL_MAX_DURATION_MS = 300_000
/** At most this many sounds playing at once; a ninth stops the oldest. */
export const SOUND_MAX_VOICES = 8
/** A sound's own volume trim, whole dB. */
export const SOUND_VOLUME_DB_MIN = -24
export const SOUND_VOLUME_DB_MAX = 6
/** The soundboard's level on Sources, whole dB. */
export const SOUNDBOARD_VOLUME_DB_MIN = -24
export const SOUNDBOARD_VOLUME_DB_MAX = 12
/** The auto-level gain the import computes (D5): never more than +12 dB. */
export const SOUND_LEVEL_DB_MIN = -60
export const SOUND_LEVEL_DB_MAX = 12
export const SOUND_NAME_MAX_CHARS = 64
/** The keys a sound can take in Studio. */
export const SOUND_HOTKEYS = ['1', '2', '3', '4', '5', '6', '7', '8', '9'] as const
export type SoundHotkey = (typeof SOUND_HOTKEYS)[number]

/**
 * How a press plays the sound (the audiocn pad modes): Play once restarts on a
 * second press (D7), Play/stop and Loop stop a playing sound, While held plays
 * until release.
 */
export const SOUND_MODES = ['oneShot', 'toggle', 'loop', 'hold'] as const
export type SoundMode = (typeof SOUND_MODES)[number]

export interface Sound {
  /** Stable UUID, used by remotes, the Stream Deck and `/sound`. */
  id: string
  name: string
  /** Basename in the managed Sounds dir, `<id>.wav`. Never a path. */
  file: string
  /** After the trim, 1..30,000. */
  durationMs: number
  /** Integrated loudness measured at import (BS.1770). */
  loudnessLufs: number
  /** The auto-level gain from the import (D5), read-only. */
  levelDb: number
  /** The streamer's trim, whole dB, -24..+6. */
  volumeDb: number
  mode: SoundMode
  /** Omitted when the sound has no key, never `null`. */
  hotkey?: SoundHotkey
  /** The starter slug; omitted for the streamer's own sounds. */
  starter?: string
  /** Board order. */
  sortOrder: number
  createdAt: string
  updatedAt: string
}

export interface SoundboardState {
  sounds: Sound[]
  /** The soundboard's level, whole dB, -24..+12. */
  volumeDb: number
  /** "Hear sounds yourself": the monitor plays while recording or live. */
  monitor: boolean
  /** The starter sounds were imported once for this profile. */
  startersSeeded: boolean
}

/** A starter sound being imported (`sounds.import`). */
export interface SoundStarterImport {
  slug: string
  name: string
  hotkey?: SoundHotkey
}

/** `sounds.import`: a main-issued `input-file` capability. */
export interface SoundImportParams {
  sourceCapability: string
  /** Set only while seeding or restoring the starters. */
  starter?: SoundStarterImport
}

/** `sounds.update`: only the fields to change. `hotkey: ''` clears the key. */
export interface SoundUpdateParams {
  id: string
  name?: string
  volumeDb?: number
  mode?: SoundMode
  hotkey?: SoundHotkey | ''
}

/** `sounds.reorder`: every sound id in the new board order. */
export interface SoundReorderParams {
  ids: string[]
}

/** `sounds.delete`, `sounds.play` and `sounds.press`. */
export interface SoundIdParams {
  id: string
}

/** `sounds.stop`: one sound, or every sound when `id` is absent. */
export interface SoundStopParams {
  id?: string
}

/** `sounds.settings`: only the fields to change. */
export interface SoundboardSettingsParams {
  volumeDb?: number
  monitor?: boolean
  startersSeeded?: boolean
}

export interface SoundPlayResult {
  voiceId: string
  /** The sound went into a running session's mix. */
  onAir: boolean
}

export interface SoundPressResult {
  /** Omitted when the press stopped the sound. */
  voiceId?: string
  onAir: boolean
}

/** One playing sound. */
export interface SoundVoice {
  voiceId: string
  soundId: string
  /** Wall clock, epoch ms, when the press arrived. */
  startedAtMs: number
  durationMs: number
  loop: boolean
  /** In a running session's mix; false means only the monitor plays it. */
  onAir: boolean
}

/** `sounds.playback` and `sounds.stop`: every playing sound, oldest first. */
export interface SoundsPlayback {
  voices: SoundVoice[]
  /** A recording or stream runs that sounds can't reach (release test 147,
   * plan 0001). Omitted when false. */
  sessionWithoutSounds?: true
}
// --- end soundboard (plan 189) -----------------------------------------------

// --- Buddy overlay (plan 164) ---------------------------------------------
// The Buddy on stream (Phase C): the backend owns which avatar state shows
// and the bubble that is up; the renderer rasterizes the avatar per output
// canvas and pushes the PNG through `buddy.overlay.set`.

/** One output canvas of the session: the recording (or the only stream) and
 * the split / vertical stream leg. */
export type OverlayTarget = 'primary' | 'auxiliary'

/** The bubble that is up: its text and when it ends (RFC 3339). */
export interface BuddyBubble {
  text: string
  until: string
}

/** `cohost.buddy.state` (event) and `cohost.buddy.status` (RPC): which
 * persona's images to draw, the state to draw and the bubble, or null. */
export interface BuddyOverlaySnapshot {
  personaId: string
  state: CohostAvatarState
  bubble: BuddyBubble | null
}

/** `captions.overlay.set` (plan 260 S1.2b): the caption line the backend
 * draws for one leg at that leg's canvas, and blits inside `rect`. Mirrors
 * Rust `CaptionOverlaySetRequest`, which still accepts the previous release's
 * `pngBase64` bar for one release. */
export interface SetCaptionOverlayParams {
  text: string
  textSize: 's' | 'm' | 'l'
  styleId: CaptionStyleId
  /** The canvas the bar is drawn for: the leg's output size. */
  canvasWidth: number
  canvasHeight: number
  position: 'top' | 'bottom'
  /** The captions rect for this leg's orientation (plan 164): the bar wraps
   *  to its width. Omitted keeps the `position` bar. */
  rect?: OverlayRect
  target: OverlayTarget
  styleRevision: number
}

/** `buddy.overlay.set` (plan 260 S1.2d): the bubble the backend draws for
 * one output canvas (plan 168 D16: the bubble only, its tail tip on the
 * bitmap's bottom-centre, anchored above the pet's head). `text` must be the
 * line that is up (`cohost.buddy.state`), or the backend refuses it as stale
 * (`buddy-overlay-stale`). `rect` is the Buddy's placed rect for that
 * canvas's orientation, the width the bubble wraps to. Mirrors Rust
 * `BuddyOverlaySetRequest`, which still accepts the previous release's
 * `pngBase64` raster for one release. */
export interface SetBuddyOverlayParams {
  target: OverlayTarget
  text?: string
  style?: CohostBubbleStyle
  canvasWidth?: number
  canvasHeight?: number
  /** The renderer's own raster, the path before plan 260 S1.2d, accepted for
   *  one release. With it the backend ignores the other fields but `rect`. */
  pngBase64?: string
  rect: OverlayRect
}

/** `buddy.bubble.render` (plan 260 S1.2e): a sample bubble for the Sidekick
 * page (the stream demo, the test dialog, the settings sample), drawn by the
 * live bubble's painter for the canvas the sample stands in for and the
 * Sidekick's rect there. Nothing reaches the stream. Mirrors Rust
 * `BuddyBubbleRenderParams`. */
export interface BuddyBubbleRenderParams {
  text: string
  style: CohostBubbleStyle
  canvasWidth: number
  canvasHeight: number
  rect: OverlayRect
}

/** `captions.preview.render` (plan 260 S1.2e): the Captions page's preview,
 * drawn by the backend with the captioned copy's cue-frame painter: the line
 * at its place on a transparent canvas of the preview's size. Mirrors Rust
 * `CaptionPreviewRenderParams`. */
export interface CaptionPreviewRenderParams {
  text: string
  canvasWidth: number
  canvasHeight: number
  position: 'top' | 'bottom'
  textSize: 's' | 'm' | 'l'
  /** Omitted: glass. */
  styleId?: CaptionStyleId
}

/** A drawing the backend made for a page (plan 260 S1.2e): the PNG as base64
 * (no `data:` prefix) and its size. Mirrors Rust `OverlayPng`. */
export interface OverlayPng {
  pngBase64: string
  width: number
  height: number
}

export interface OverlayTargetInfo {
  active: boolean
  width: number
  height: number
  revision: number
  styleRevision: number
}

/** What a per-target overlay slot holds after a set. */
export interface OverlayTargetsInfo {
  active: boolean
  primary: OverlayTargetInfo
  auxiliary: OverlayTargetInfo
}
// --- end Buddy overlay (plan 164) -----------------------------------------

// --- Buddy pets (plan 168, Phase A) ---
// The persona's pet packs (D1 to D4): page-pet manifest v1 folders under the
// managed buddy roots. The pack contract and its validators live in
// `./buddy-pet`; these are the RPC shapes.
export type {
  BuddyAvatar,
  BuddyMotionSettings,
  BuddyPetImportResult,
  BuddyPetSource,
  BuddyPetSummary,
  BuddyReactionTable,
  BuddyTrigger
} from './buddy-pet'

/** `cohost.pet.import` (main only, after it copied the folder): the folder
 * as `<personaId>/pets/<packId>` under the write root. */
export interface CohostPetImportParams {
  folderToken: string
}

/** `cohost.pet.remove`: one of the persona's own packs (never `bundled:`). */
export interface CohostPetRemoveParams {
  packId: string
}

/** The removed id and the settings after it: the persona is Still again
 * when the removed pack was the one it wore. */
export interface CohostPetRemoved {
  packId: string
  settings: CohostSettings
}

/** `cohost.pet.react`: a reaction id of the active pack (the still pack's
 * are `talk`, `laugh`, `think`). Phase C plays it on air. */
export interface CohostPetReactParams {
  reaction: string
}

export interface CohostPetReactAccepted {
  reaction: string
}
// --- end Buddy pets (plan 168, Phase A) ---

// --- Buddy library (plan 170 D12, D13) ---
// The account library and the official avatars: the wire lives in `./buddy-library`.
export type {
  CohostLibraryAccepted,
  CohostLibraryDeleteParams,
  CohostLibrarySyncParams,
  CohostLibraryUpdateParams,
  CohostLibraryUseParams,
  BuddyLibraryBusy,
  BuddyLibraryBusyKind,
  BuddyLibraryEntry,
  BuddyLibraryEntryAlive,
  BuddyOfficialAlive,
  BuddyOfficialAliveState,
  BuddyLibraryError,
  BuddyLibraryId,
  BuddyLibraryState,
  BuddyLibrarySyncReason,
  BuddyOfficialCatalogEntry,
  BuddyOfficialEntry,
  BuddyOfficialId,
  BuddyOfficialSlug,
  BuddyPoseState
} from './buddy-library'
// --- end Buddy library (plan 170) ---

// --- Buddy pets (plan 168, Phase F) ---
// The creator (S-F4): the wire lives in `./buddy-pet-creator`.
export type {
  CohostPetBuildIdParams,
  CohostPetIdentityParams,
  CohostPetSaveParams,
  CohostPetSheetGenerateParams,
  BuddyPetBuildFailure,
  BuddyPetBuildProgressEvent,
  BuddyPetBuildProgressStep,
  BuddyPetCreation,
  BuddyPetCreationAccepted,
  BuddyPetCreationBuild,
  BuddyPetCreationSource,
  BuddyPetCreationStatus,
  BuddyPetCreationStep,
  BuddyPetCreatorError,
  BuddyPetGazeRow,
  BuddyPetIdentityNotes,
  BuddyPetIdentityReadEvent,
  BuddyPetReference,
  BuddyPetSheetGeneratedEvent,
  BuddyPetSheetKey,
  BuddyPetSheetKindName
} from './buddy-pet-creator'

/** What `cohost.pet.save` hands back: the saved pack and the settings with
 * the persona now Alive in it. */
export interface CohostPetSaved {
  pack: import('./buddy-pet').BuddyPetSummary
  settings: CohostSettings
}
// --- end Buddy pets (plan 168, Phase F) ---
// --- Buddy pets (plan 168, Phase B) ---
/** `buddy.overlay.clear`: the bubble ended; drop its raster from one target,
 * or from both without a target. */
export interface ClearBuddyOverlayParams {
  target?: OverlayTarget
}
// --- end Buddy pets (plan 168, Phase B) ---

/** Whether Buddy hears the streamer right now (plan 068). */
export type CohostListeningState = 'off' | 'starting' | 'on' | 'blocked'

export interface CohostListening {
  state: CohostListeningState
  /** Present while `blocked`: `no-microphone`, `no-capture`, `signed-out`, `consent-required`, `listen-monthly-quota-exhausted`, `listen-disabled`, … */
  reasonCode?: string
  message?: string
  /** Listen allowance left this month, when the server reported it. */
  remainingSeconds?: number
}

/** One open viewer question grouped across platforms and askers. */
export interface CohostQuestion {
  id: string
  text: string
  messageIds: string[]
  askers: string[]
  platforms: StreamPlatform[]
  priority: CohostPriority
  /** Draft reply (≤ 200 chars); editable before send. The server pins it to
   * English until a language setting exists — never to locale or geography. */
  suggestedReply: string
  fromNotes: boolean
  firstSeenAt: string
  updatedAt: string
  /** Tick v3 (plan 068): about what the streamer is talking about right now.
   * Omitted by the backend while false. */
  onTopic?: boolean
}

export type CohostPromiseTriggerKind = 'none' | 'viewers' | 'minutes'

/** When a promise reminder fires: at `value` viewers, after `value` minutes,
 * or (`none`) 20 minutes after Buddy first heard it. */
export interface CohostPromiseTrigger {
  kind: CohostPromiseTriggerKind | (string & Record<never, never>)
  value?: number
}

/** A promise the streamer made out loud (plan 068 D8); private until they act. */
export interface CohostPromise {
  id: string
  text: string
  trigger: CohostPromiseTrigger
  firstSeenAt: string
}

/** The engine's latest met trigger, keyed on the promise: toast once per id. */
export interface CohostPromiseReminder {
  promiseId: string
  text: string
  at: string
}

/** A recap for viewers who asked what they missed, or one the streamer
 * drafted; never posted by Buddy. Gone after `expiresAt`. */
export interface CohostRecap {
  text: string
  at: string
  expiresAt: string
}

// --- Know your viewers across platforms (plan 225) ---------------------------

/** Which milestone an arrival celebrates (plan 225 D8). */
export type ViewerMilestoneKind = 'streams' | 'row' | 'anniversary'
export interface ViewerMilestone {
  kind: ViewerMilestoneKind
  /** The stream count, the run, or the anniversary's year. */
  value: number
}

/**
 * What a returning person's arrival row carries (plan 225 Wire shape). Every
 * optional field is absent, never null.
 */
export interface ViewerArrival {
  /** Streams chatted in, including this one. */
  streams: number
  regular: boolean
  /** Only for Back (D7): days since the last chat, 30 or more. */
  awayDays?: number
  inARow: number
  milestone?: ViewerMilestone
  /** Only when the person has two or more accounts. */
  platforms?: StreamPlatform[]
  /** "2026-03", for the hover line. */
  since?: string
}

export type CommunityPersonStatus = 'normal' | 'bot' | 'forgotten'

/** Support totals from Activity rows (D2); every zero is absent. */
export interface CommunitySupport {
  bits?: number
  kicks?: number
  giftedSubs?: number
  subMonths?: number
  /** Tips by currency, in micros. */
  tips?: Record<string, number>
}

export interface CommunityAccount {
  accountKey: string
  platform: StreamPlatform
  authorId: string
  name: string
  handle?: string
  avatarUrl?: string
  firstSeenAt: string
  lastSeenAt: string
}

/** A memory Buddy learned (Premium, D10). */
export interface CommunityMemory {
  id: string
  /** The account whose words taught it. */
  accountKey: string
  text: string
  sessionId?: string
  createdAt: string
  updatedAt: string
}

export type CommunitySuggestionReason = 'name' | 'link-cancelled'
/** "Might be the same person" (D4 c), or a cancelled `!link` (D4 b). */
export interface CommunitySuggestion {
  accountA: CommunityAccount
  accountB: CommunityAccount
  reason: CommunitySuggestionReason
  createdAt: string
}

export type CommunityLinkKind = 'self' | 'manual' | 'split' | 'suggestion-accepted'
export interface CommunityLinkEvent {
  id: string
  accountKey: string
  kind: CommunityLinkKind
  at: string
}

/** `cohost.community.person`: one person in full (D11, D12). */
export interface CommunityPerson {
  /** Empty for the zero-count person an unknown account gets. */
  id: string
  name: string
  avatarUrl?: string
  accounts: CommunityAccount[]
  streams: number
  messages: number
  inARow: number
  bestInARow: number
  regular: boolean
  awayDays?: number
  firstSeenAt?: string
  lastSeenAt?: string
  support: CommunitySupport
  /** Milestone keys celebrated so far ("streams-10"); absent while empty. */
  milestones?: string[]
  note: string
  status: CommunityPersonStatus
  memories?: CommunityMemory[]
  suggestions?: CommunitySuggestion[]
  linkEvents?: CommunityLinkEvent[]
  /** The person has a YouTube account: the card shows the retention line. */
  youtube?: boolean
}

/** `cohost.community.suggestions` (D12 "Links that need you"). */
export interface CommunitySuggestionsPage {
  suggestions: CommunitySuggestion[]
}

export interface CommunityPersonRow {
  id: string
  name: string
  avatarUrl?: string
  platforms: StreamPlatform[]
  streams: number
  regular: boolean
  lastSeenAt?: string
  status: CommunityPersonStatus
}

export type CommunityListFilter = 'regulars' | 'everyone' | 'linked' | 'bots'
export type CommunityListSort = 'streams' | 'recent' | 'name'
export interface CommunityListParams {
  query?: string
  filter?: CommunityListFilter
  sort?: CommunityListSort
  cursor?: string
  /** At most 100. */
  limit?: number
}
export interface CommunityListPage {
  people: CommunityPersonRow[]
  nextCursor?: string
}

export type CommunityBackfillState = 'idle' | 'running' | 'done'
export interface CommunityBackfill {
  state: CommunityBackfillState
  done: number
  total: number
}

/** `cohost.community.summary` and the `cohost.community.changed` event. */
export interface CommunitySummary {
  people: number
  regulars: number
  streams: number
  newRegularsThisWeek: number
  linksPending: number
  backfill: CommunityBackfill
}

/** `cohost.community.person` takes a person id, or a platform and author id. */
export interface CommunityPersonParams {
  personId?: string
  platform?: StreamPlatform
  authorId?: string
  /** The latest name the caller knows, for an unknown account's zero-count person. */
  name?: string
}
export interface CommunityUpdateParams {
  personId: string
  /** At most 300 characters; the backend trims it. */
  note?: string
  /** `normal` or `bot`; forgetting goes through `cohost.community.forget`. */
  status?: 'normal' | 'bot'
}
export interface CommunityLinkParams {
  personId: string
  otherPersonId: string
}
export interface CommunityUnlinkParams {
  accountKey: string
}
export interface CommunityUnlinkResult {
  /** The new person the account moved into. */
  personId: string
}
export interface CommunitySuggestionParams {
  accountA: string
  accountB: string
}
export interface CommunityPersonIdParams {
  personId: string
}
export interface CommunityIdParams {
  id: string
}
/** `cohost.community.export`: the folder, as main's picker issued it (an
 * `output-directory` capability); never a path the renderer names. */
export interface CommunityExportParams {
  outputDirectoryCapability: string
}
/** `cohost.community.import`: the export file, as main's picker issued it
 * (an `input-file` capability); never a path the renderer names. */
export interface CommunityImportParams {
  sourceCapability: string
}
export interface CommunityAccepted {
  accepted: boolean
}
export interface CommunityExportResult {
  people: number
  bytes: number
  /** The file written into the chosen folder: `videorc-community-<date>.json`. */
  fileName: string
}
export interface CommunityImportResult {
  people: number
  merged: number
}

/** `cohost.state.welcomeBack[]` (D11): a returning person under "Say hi". */
export interface CohostWelcomeBack {
  personId: string
  authorKey: string
  name: string
  platform: StreamPlatform
  arrival: ViewerArrival
  firstSeenAt: string
}

/** `cohost.state.linkMade[]` (D4 b): the "Linked … Undo" card. */
export interface CohostLinkMade {
  personId: string
  names: [string, string]
  platforms: [StreamPlatform, StreamPlatform]
  /** The account the Undo splits off. */
  accountKey: string
  at: string
}

/** `cohostSettings.community` (plan 225): every field always present. */
export interface CommunitySettings {
  /** Remember my community (the master switch, default on). */
  enabled: boolean
  /** Regular after N streams, 2 to 10 (default 3). */
  regularStreams: number
  /** Welcome regulars on stream (default on). */
  welcomeOnStream: boolean
  /** Show milestone cards automatically (default off). */
  milestoneCards: boolean
  /** Buddy remembers (Premium, default off). */
  remember: boolean
  /** D10: the one-time "Let Buddy remember…" card was answered. */
  rememberOffered: boolean
  /** Community sync (Premium, default off). */
  sync: boolean
}

// --- end Know your viewers (plan 225) ---

/** A first-time chatter nobody greeted yet (plan 068 D9). */
export interface CohostSayHi {
  /** The engine's author key; `cohost.author.greeted` takes it back. */
  authorKey: string
  name: string
  platform: StreamPlatform
  firstSeenAt: string
}

/** A private dead-air suggestion (plan 068 D9): toast each `key` once. */
export interface CohostDeadAirNudge {
  key: string
  text: string
  at: string
}

export interface CohostFlag {
  messageId: string
  kind: CohostFlagKind
  severity: CohostFlagSeverity
  reason: string
  at: string
  /** Wire v2 extras: absent keys when the server did not send them, never null. */
  /** 0..1; the Sensitivity control filters on it. Absent = always shown. */
  confidence?: number
  /** Who the message is aimed at; absent = nobody in particular. */
  target?: CohostFlagTarget
  action?: CohostFlagAction
  alsoKinds?: CohostFlagKind[]
  /** For `rule` flags: the text of the streamer rule the message broke. */
  rule?: string
}

/** A comment the co-host suggests showing on stream. Never shown by itself. */
export interface CohostHighlight {
  messageId: string
  score: number
  type: CohostHighlightType
}

/** Viewers saying something is broken, aggregated per kind by the backend. */
export interface CohostAlert {
  kind: CohostAlertKind
  /** Distinct authors who reported it in the last two minutes. */
  viewers: number
  lastSeenAt: string
  /** At least two distinct authors reported it within 60 s of each other. */
  active: boolean
}

export interface CohostMoodScores {
  hype: number
  tension: number
  confusion: number
}

/**
 * Known sources of an automatic card; the wire may carry a newer one.
 * `command`: the streamer asked by voice (plan 140).
 */
export type CohostAutoHighlightSource = 'pick' | 'question' | 'voice' | 'command'

/**
 * The engine's automatic "put this on stream" command (plan 060 S1). The
 * BACKEND decides (cadence, roles, safety); the renderer acts on a new
 * `generation` exactly once, renders the card and sets it with always-set
 * semantics. It keeps no history.
 */
export interface CohostAutoHighlight {
  generation: number
  messageId: string
  /** Tolerant on the wire: an unknown source is still executed. */
  source: CohostAutoHighlightSource | (string & Record<never, never>)
  /** The same message is re-set while still live (voice only, once). */
  refresh: boolean
}

/**
 * The comment the streamer is talking about right now (plan 060 S3): the
 * engine's best spotlight match, refreshed while it persists, gone after 15 s.
 * Surfaces pin and mark it (pull-up) with no setting; with `voiceHighlight`
 * the engine also puts it on stream through `autoHighlight` (source `voice`).
 */
export interface CohostSpotlight {
  messageId: string
  /** The open question this message asked, when it is one. */
  questionId?: string
  /** The server's `about` probability, 0..1. */
  score: number
  /** ISO-8601: when this message became the spotlight. */
  at: string
  expiresAt: string
}

/** Why the engine resolved a question by itself; the wire may carry a newer one. */
export type CohostResolveReason = 'voice'

/**
 * A question the engine resolved on its own, kept for a minute so the streamer
 * can put it back with `cohost.question.restore` ("Answered on air").
 */
export interface CohostRecentlyResolved {
  question: CohostQuestion
  reason: CohostResolveReason | (string & Record<never, never>)
  resolvedAt: string
}

/**
 * What the last failed tick actually said. `code` is the server's error
 * envelope code verbatim (`ai-gateway-error`, `quota-exhausted`, ...) or a
 * desktop-assigned `network` / `timeout` / `malformed-response`; `status` is
 * the HTTP status when a response arrived. Cleared as soon as the engine is
 * listening again.
 */
export interface CohostErrorDetail {
  code: string
  message: string
  status: number | null
}

// --- Buddy voice commands (plan 140 S3; contract part B) ---

/**
 * What a voice command asked for. `confirm` and `cancel` answer the open card,
 * so they update that command instead of standing on their own. The banner
 * kinds (plan 186 S11: "show the sponsor banner", "hide the banners") finish
 * at once: `done`, `not-found` or `refused`, with the sentence in `message`.
 */
export type CohostCommandKind =
  | 'greet'
  | 'highlight'
  | 'clear'
  | 'remove'
  | 'confirm'
  | 'cancel'
  | 'unknown'
  | 'show-banner'
  | 'hide-banner'
  | 'hide-banners'
  // "Buddy, show up" / "Buddy, go away": the Buddy itself on or off the
  // stream (`overlayLayout.buddy.showOnStream`), finished at once.
  | 'show-buddy'
  | 'hide-buddy'
  // Plan 209 S19: a sentence Buddy's planner turned into tool calls. `done`
  // or `refused` says what ran; `confirm` asks for a spoken yes first (D14:
  // going live, ending what runs), answered like any card.
  | 'act'
  // Plan 225 B5: "wave at {name}" (done at once) and "remember that {name}
  // {fact}" (a confirm card, then the person's note).
  | 'wave'
  | 'remember'

/**
 * Where the latest voice command stands:
 * - `done`: highlighted, cleared, removed or hidden;
 * - `not-found`: no comment matched, or (kind `unknown`) Buddy didn't catch it;
 * - `ambiguous`: a chooser is open, `candidates` lists the comments;
 * - `confirm`: a card waits for a yes: a voice removal (`operationId`) or a
 *   highlight of a comment Buddy flagged. A removal card without `operationId`
 *   is still opening; one without `expiresAt` was confirmed and is running;
 * - `refused`: chat moderation refused, or the removal failed;
 * - `unavailable`: paused by Videorc, or Premium is required;
 * - `cancelled`, `expired`: nothing happened.
 */
export type CohostCommandStatus =
  | 'done'
  | 'not-found'
  | 'ambiguous'
  | 'confirm'
  | 'refused'
  | 'unavailable'
  | 'cancelled'
  | 'expired'

/** The comment a command points at, as its card shows it. */
export interface CohostCommandTarget {
  messageId: string
  authorName: string
  platform: StreamPlatform
  /** At most 140 characters of the message. */
  excerpt: string
}

/**
 * The latest voice command and what became of it. The command strip, the
 * removal card and the chooser render from it; answers go back through
 * `cohost.command.choose|confirm|cancel` with its `id`.
 */
export interface CohostCommand {
  /** `cmd-<uuid>`. */
  id: string
  /** The words that made the command, as Buddy heard them. */
  heard: string
  kind: CohostCommandKind
  status: CohostCommandStatus
  /** One plain sentence for the strip and the card. */
  message: string
  target?: CohostCommandTarget
  /** The chooser's comments, at most three; absent while empty. */
  candidates?: CohostCommandTarget[]
  /** The chat moderation operation behind a removal (`liveChat.moderationOperation`). */
  operationId?: string
  /** The audit reason heard with a removal ("toxic", "spam"). */
  reason?: string
  /** When the command reached its current status (RFC 3339). */
  at: string
  /** When the open card or chooser expires; absent when nothing waits. */
  expiresAt?: string
}

export type CohostSwitchState = 'on' | 'paused'

/**
 * The remote kill switches (contract part D): "Voice commands are paused by
 * Videorc." and "Removing messages is paused by Videorc." Absent while both
 * are on.
 */
export interface CohostCommandAvailability {
  voiceCommands: CohostSwitchState
  remove: CohostSwitchState
}

/** `cohost.command.choose` (plan 140 S3): pick from the chooser, `index` 0 to 2. */
export interface CohostCommandChooseParams {
  commandId: string
  index: number
}

/** `cohost.command.confirm` / `cohost.command.cancel` (plan 140 S3). */
export interface CohostCommandParams {
  commandId: string
}

/** The `cohost.state` event payload and every `cohost.*` RPC result. */
export interface CohostState {
  sessionId: string | null
  status: CohostStatus
  reason: CohostReason | null
  /**
   * Present only while `reason` describes a failed tick. Optional on the wire
   * so a backend from before the field still validates; absent means null.
   */
  detail?: CohostErrorDetail | null
  questions: CohostQuestion[]
  flags: CohostFlag[]
  mood: CohostMood | null
  lastTickAt: string | null
  tickSeq: number
  /** True when the last tick dropped messages under the 60-message delta cap. */
  partial: boolean
  /**
   * Presence fields (co-host presence W1). All optional on the wire so a
   * backend from before them still validates; absent means the default
   * (false / 0 / null).
   */
  /** A tick HTTP request is outstanding right now ("thinking"). */
  tickInFlight?: boolean
  /** Delta messages collected but not yet sent in a tick ("reading N new"). */
  pendingMessages?: number
  /**
   * ISO-8601 instant of the scheduler's earliest next pass; present only while
   * `pendingMessages > 0` (burst rule bounded by the 8 s min gap, trickle rule
   * at anchor + 20 s, pushed back by a backoff/quota window).
   */
  nextTickAt?: string | null
  /**
   * ISO-8601 instant of the next tick attempt after a failed one; present only
   * while `status` is `error` and the backoff is still climbing (the presence
   * reads "Retrying"). Omitted at the backoff ceiling, where Buddy reads as
   * stopped, and on every other status.
   */
  retryAt?: string | null
  /** Session total of chat messages the engine noted for ticks. */
  messagesSeen?: number
  /** Distinct question ids surfaced this session — lifetime, not open count. */
  questionsTotal?: number
  /**
   * Tick wire v2. Omitted by the backend while empty (never null); absent
   * means none.
   */
  /** Latest tick's suggested comments, best first, at most 5. */
  highlights?: CohostHighlight[]
  alerts?: CohostAlert[]
  moodScores?: CohostMoodScores
  /**
   * The engine's latest automatic on-stream command; absent until it made one
   * this session (never null).
   */
  autoHighlight?: CohostAutoHighlight
  /**
   * The comment the streamer is talking about (plan 060 S3); absent while
   * there is none or once it expired (never null).
   */
  spotlight?: CohostSpotlight
  /**
   * Questions the engine resolved by itself in the last minute, oldest first,
   * at most three; absent while empty (never null).
   */
  recentlyResolved?: CohostRecentlyResolved[]
  /**
   * Whether Buddy hears the streamer (plan 068); absent without a session or
   * from a backend before the field (never null).
   */
  listening?: CohostListening
  /**
   * Tick v3 (plan 068 D7/D8). All absent (never null) until the engine has
   * them: what the streamer is talking about, the open promises (oldest
   * first, at most 20), the latest met promise trigger, and the recap.
   */
  topic?: string
  promises?: CohostPromise[]
  promiseReminder?: CohostPromiseReminder
  recap?: CohostRecap
  /**
   * Plan 068 D9, both absent (never null) while empty: first-time chatters
   * not greeted yet (oldest first, at most five, gone after 15 minutes) and
   * the latest dead-air nudge while it is fresh.
   */
  sayHi?: CohostSayHi[]
  deadAirNudge?: CohostDeadAirNudge
  /** Plan 140 S3: the latest voice command; absent until one was heard this session. */
  command?: CohostCommand
  /** Plan 140 S3: the voice-command kill switches; absent while both are on. */
  commandAvailability?: CohostCommandAvailability
  /**
   * Plan 164 D7: what the Buddy said or proposes this chat session, oldest
   * first, at most 20; absent while empty (never null).
   */
  utterances?: CohostUtterance[]
  /** Plan 164 D10: automatic sends this chat session; absent while zero. */
  autoChatSends?: number
  /**
   * Plan 225 D11: returning people not waved at or welcomed yet, oldest
   * first, gone after 15 minutes; absent while empty (never null).
   */
  welcomeBack?: CohostWelcomeBack[]
  /**
   * Plan 225 D4: links viewers made with `!link`, each with an Undo, for 15
   * minutes; absent while empty (never null).
   */
  linkMade?: CohostLinkMade[]
}

/**
 * Plan 119 S1: what became of a question Buddy caught. The latest outcome
 * wins; a restore puts it back to `open`; `shown` means still open, but its
 * comment was on stream.
 */
export type CohostReportQuestionOutcome =
  | 'open'
  | 'answered-on-air'
  | 'replied'
  | 'marked-answered'
  | 'dismissed'
  | 'shown'

/** One question in the report's log. Optional lists are omitted while empty, never null. */
export interface CohostReportQuestion {
  id: string
  text: string
  /** At most five names. */
  askers?: string[]
  platforms?: StreamPlatform[]
  priority: CohostPriority
  firstSeenAt: string
  outcome: CohostReportQuestionOutcome
}

export interface CohostReportQuestions {
  /** Distinct question ids Buddy surfaced. */
  total: number
  markedAnswered: number
  dismissed: number
  replied: number
  answeredOnAir: number
  restored: number
  shownOnStream: number
  /** First seen first, at most 200. Omitted while empty. */
  items?: CohostReportQuestion[]
}

export interface CohostReportFlagKindCount {
  kind: CohostFlagKind
  count: number
}

export interface CohostReportFlagSeverityCount {
  severity: CohostFlagSeverity
  count: number
}

export interface CohostReportFlags {
  /** Each flagged message counted once. */
  raised: number
  dismissed: number
  byKind?: CohostReportFlagKindCount[]
  bySeverity?: CohostReportFlagSeverityCount[]
}

export interface CohostReportOpenPromise {
  text: string
  firstSeenAt: string
}

export interface CohostReportPromises {
  /** New promises heard this session. */
  heard: number
  /** Marked done, or the transcript showed they were kept. */
  kept: number
  dismissed: number
  reminded: number
  /** Still open at the end, oldest first, at most 20. Omitted while empty. */
  open?: CohostReportOpenPromise[]
}

/**
 * Why Buddy didn't post a greeting (plan 192 D7), counted per reason. Each
 * key is omitted while zero, and the whole block while every count is zero.
 */
export interface CohostReportGreetingSkips {
  /** Nothing to say: every line for the kind was switched off. */
  noLine?: number
  /** Buddy was set to Off ("{name} talks: Off", plan 211; "Chat posting" before). */
  modeOff?: number
  /** Too old to greet by the time it arrived. */
  stale?: number
  /** Already greeted this stream. */
  deduped?: number
  /** Held by the posting limit. */
  held?: number
  /** The destination refused or failed the send. */
  destinationFailed?: number
  /** YouTube chat was paused (the quota breaker). */
  youtubePaused?: number
  /** Plan 211 D9: Bubble mode, and Buddy wasn't on stream, so nobody would have seen it. */
  noBubble?: number
}

/** Greeting totals over every chatter of the session. */
export interface CohostReportGreetings {
  /** Viewers whose first message in the channel landed this session. */
  firstTimers: number
  firstTimersGreeted: number
  byVoice: number
  byChat: number
  /** Their comment went on stream. */
  onStream: number
  /** The streamer pressed Greeted. */
  manual: number
  /** Plan 192 D7: greetings Buddy didn't post; absent while none. */
  skipped?: CohostReportGreetingSkips
}

/** One alert kind viewers raised: the most distinct viewers who said it at
 * once, and whether two of them ever agreed within 60 s. */
export interface CohostReportAlert {
  kind: CohostAlertKind
  peakViewers: number
  active: boolean
  firstSeenAt: string
}

/** Recaps are never posted by Buddy, so posting leaves no count. */
export interface CohostReportRecap {
  offered: number
  drafted: number
  dismissed: number
}

/**
 * Plan 140 S3: what the streamer's voice commands did, counts only. A removal
 * counts once, by its outcome; a card a newer command replaced is not counted
 * as cancelled.
 */
export interface CohostReportCommands {
  highlighted: number
  /** Cards taken down by voice. */
  cleared: number
  /** The platform removed the message. */
  removed: number
  /** The platform could not; Videorc hid it locally. */
  hiddenLocally: number
  cancelled: number
  /** Nobody answered the card in time. */
  expired: number
  /** A removal that failed or ended unknown, or a refused request. */
  failed: number
  /** No comment matched, or Buddy didn't catch what was said. */
  notFound: number
}

/**
 * What Buddy caught in one stream (plan 119 decision 6): counts by outcome,
 * the questions and what became of them, the promises still open. Saved on
 * this computer when the session ends and deleted with the recording.
 * `cohost.report.get` returns it; `cohost.report.saved` announces it. Every
 * optional field is omitted while empty, never null.
 */
export interface CohostSessionReport {
  version: 1
  sessionId: string
  startedAt: string
  endedAt: string
  /** Buddy sessions folded into this report: off and on mid-stream adds one. */
  segments: number
  streamTitle?: string
  messagesSeen: number
  /** Distinct comments that went on stream, automatically or by hand. */
  shownOnStream: number
  questions: CohostReportQuestions
  flags: CohostReportFlags
  promises: CohostReportPromises
  greetings: CohostReportGreetings
  alerts?: CohostReportAlert[]
  recap: CohostReportRecap
  /** Plan 140 S3: voice commands; absent when none was counted (and in older reports). */
  commands?: CohostReportCommands
  /** Plan 164 D10: what the Buddy posted as you, oldest first, at most 200; absent while empty. */
  posts?: CohostReportPost[]
  /**
   * Plan 211 D11: what Buddy said in its bubble on stream (your Say lines
   * too), oldest first, at most 200; absent while empty and in older reports.
   */
  said?: CohostReportSaid[]
  /**
   * Plan 225 D15: who came, from the community store, written when the chat
   * session ends; absent while empty and in older reports.
   */
  community?: CohostReportCommunity
}

/** Plan 225 D15: one regular a report names. */
export interface CohostReportCommunityPerson {
  name: string
  platform: StreamPlatform
  /** Linked platforms, only when two or more. */
  platforms?: StreamPlatform[]
  /** Streams chatted in, including this one. */
  streams: number
}

/** Plan 225 D15: one milestone celebrated this stream. */
export interface CohostReportCommunityMilestone {
  name: string
  platform: StreamPlatform
  milestone: ViewerMilestone
}

/**
 * Plan 225 D15: the report's Community block. Counts are free and local;
 * `summary` is Premium (the memory pass) and absent until it runs. Opt-outs
 * are counted, never named.
 */
export interface CohostReportCommunity {
  regularsBack: number
  /** Most streams first, at most 10. */
  regulars?: CohostReportCommunityPerson[]
  newRegulars: number
  comebacks: number
  firstTimers: number
  /** First-timers whose first and last message were 40+ minutes apart. */
  firstTimersStayed: number
  milestones?: CohostReportCommunityMilestone[]
  linksMade: number
  memoriesLearned: number
  optOuts: number
  /** Premium: at most 280 characters. */
  summary?: string
}

/** Plan 211 D11: one line Buddy said in its bubble on stream, written when it showed. */
export interface CohostReportSaid {
  /** The utterance id. */
  id: string
  /** When it showed. */
  at: string
  trigger: CohostUtteranceTriggerKind
  /** The text as shown, clipped to the bubble's 200 characters. */
  text: string
  /** Greetings only: Buddy's AI or a line; absent on answers, banter and Say lines. */
  source?: CohostReportPostSource
}

export type CohostReportPostResult = 'sent' | 'partial' | 'failed'

/** Who wrote a greeting (plan 192 S2.2): Buddy's AI, or a line (yours or built in). */
export type CohostReportPostSource = 'ai' | 'line'

/** One automatic send in the report (plan 164 D10). */
export interface CohostReportPost {
  /** The utterance id. */
  id: string
  at: string
  trigger: CohostUtteranceTriggerKind
  text: string
  /** The platforms the send reached, or was meant to. */
  destinations: StreamPlatform[]
  result: CohostReportPostResult
  /** Plan 192 S2.2: greetings only; absent on manual, answer and banter
   * posts and on older reports. */
  source?: CohostReportPostSource
}

export interface CohostReportChatPlatformCount {
  platform: StreamPlatform
  messages: number
}

/** Every chat row the session kept, by platform (busiest first). */
export interface CohostReportChat {
  messages: number
  byPlatform: CohostReportChatPlatformCount[]
}

/**
 * `cohost.report.get` / `cohost.report.latest`: the saved report (null when
 * Buddy left none), the session's moments (clip marks and chat peaks, computed
 * on read and never stored) and its chat totals.
 */
export interface CohostReportPayload {
  sessionId: string
  report: CohostSessionReport | null
  moments: ClipMoment[]
  chat: CohostReportChat
}

/** `cohost.report.get`. */
export interface CohostReportGetParams {
  sessionId: string
}

/** `cohost.report.saved`: a report for this session was written. */
export interface CohostReportSavedEvent {
  sessionId: string
}

/**
 * Off-shaped `cohost.state`: what the backend reports when no engine session
 * exists. Presence is unconditional — surfaces render this instead of hiding
 * (null never reaches the Comments window relay any more).
 */
export function offCohostState(): CohostState {
  return {
    sessionId: null,
    status: 'off',
    reason: null,
    detail: null,
    questions: [],
    flags: [],
    mood: null,
    lastTickAt: null,
    tickSeq: 0,
    partial: false,
    tickInFlight: false,
    pendingMessages: 0,
    nextTickAt: null,
    messagesSeen: 0,
    questionsTotal: 0
  }
}

/**
 * `cohost.start`. Cloud-AI consent is renderer-owned, so the renderer passes
 * it on every start; without it the engine pauses with `consent-required` and
 * never sends chat to the server.
 */
export interface CohostStartParams {
  sessionId: string
  consentToProcessChat?: boolean
  streamTitle?: string | null
}

/** `cohost.question.answered` / `cohost.question.dismiss` / `cohost.question.restore`. */
export interface CohostQuestionParams {
  sessionId: string
  questionId: string
}

/** `cohost.flag.dismiss`. */
export interface CohostFlagParams {
  sessionId: string
  messageId: string
}

/** `cohost.promise.done` / `cohost.promise.dismiss` (plan 068 D8). */
export interface CohostPromiseParams {
  sessionId: string
  promiseId: string
}

/** `cohost.recap.dismiss` / `cohost.recap.draft` (plan 068 D8). */
export interface CohostRecapParams {
  sessionId: string
}

/** `cohost.author.greeted` (plan 068 D9). */
export interface CohostAuthorParams {
  sessionId: string
  authorKey: string
}

/** `cohost.utterance.approve` / `cohost.utterance.dismiss` (plan 164 S-D2). */
export interface CohostUtteranceParams {
  sessionId: string
  utteranceId: string
}

/** `cohost.utterance.say` (plan 164 D7): the streamer's own line, 1 to 200
 * characters. One utterance that both posts (in Auto, to the named live-chat
 * session) and bubbles at once (when the Buddy is on some output). Without a
 * session (recording with no chat, Off, Suggest) it is bubble-only. */
export interface CohostSayParams {
  /** The live live-chat session; omitted or empty = no session, bubble-only. */
  sessionId?: string
  text: string
  /** Defaults to `talk`. */
  state?: CohostUtteranceState
}

/** What made the Buddy speak (plan 164 D7). */
export type CohostUtteranceTriggerKind = 'greeting' | 'answer' | 'banter' | 'manual' | 'community'

export interface CohostUtteranceTrigger {
  kind: CohostUtteranceTriggerKind
  /** The Activity row a greeting answers. */
  eventId?: string
  /** The chat row an answer replies to. */
  messageId?: string
}

/**
 * Where an utterance stands (plan 164 D7). `proposed` waits for the
 * streamer (Suggest) or for the send (Auto); `sent` landed on at least one
 * destination; `failed` reached none; `dismissed` was declined or expired;
 * `bubble-only` never goes to chat.
 */
export type CohostUtteranceStatus = 'proposed' | 'sent' | 'dismissed' | 'bubble-only' | 'failed'

/** One thing the Buddy said or wants to say (plan 164 D7). */
export interface CohostUtterance {
  id: string
  text: string
  state: CohostUtteranceState
  trigger: CohostUtteranceTrigger
  /** Where a send goes; empty means every writable destination. */
  destinationIds: string[]
  status: CohostUtteranceStatus
  at: string
  /** Present while `proposed` in Suggest mode: the card leaves then. */
  expiresAt?: string
  /**
   * Plan 225 B6: a milestone welcome's card facts (the person and the
   * milestone, never the message text), so the Stream Manager can put the
   * milestone card on stream. Absent on every other line (never null).
   */
  milestone?: CohostUtteranceMilestone
}

/** Plan 225 B6: what the milestone card draws. `messageId` is the arrival
 * row the backend highlights, so its eligibility and 10 s lifetime hold. */
export interface CohostUtteranceMilestone {
  messageId: string
  name: string
  avatarUrl?: string
  platform: StreamPlatform
  /** "10th stream", "5 in a row", "One year". */
  label: string
}

/**
 * What the detached Comments window needs to render the Co-host segment. The
 * MAIN renderer owns the backend socket, the entitlement snapshot and the
 * renderer-local cloud-AI consent, so it resolves all three and relays one
 * value; the window never re-derives gating.
 */
export interface CohostWindowState {
  /** Always concrete: `offCohostState()` until the engine reports, never null. */
  state: CohostState
  /** Premium gate result. Fail-closed: false until the main renderer says otherwise. */
  entitled: boolean
  entitlementReason: string | null
  upgradeUrl: string | null
  /** Renderer-local cloud-AI consent (`videorc.aiConsent`). */
  consented: boolean
  /** Persisted `cohost.settings.enabled`. */
  enabled: boolean
  /**
   * Persisted `cohost.settings.listen` (plan 068). Absent from a relay seeded
   * without it (smokes); the window then never offers the listening card.
   */
  listen?: boolean
  /**
   * Persisted `cohost.settings.autoChat` (plan 164 S-D6): the mode control
   * and the three behaviour switches render it. Absent from a relay seeded
   * without it (smokes); the window then shows the controls off.
   */
  autoChat?: CohostAutoChat
  /** The Buddy on stream (plan 164 Phase C): what the pane's header shows
   * and operates. Absent from a relay seeded without it (older Studio,
   * smokes); the window then shows no header. */
  buddy?: CohostWindowBuddy
  /** Chat on stream (plan 215 G, D5): `overlayLayout.chat.showOnStream`, for
   * the chat pane's switch. Absent from a relay seeded without it (older
   * Studio, smokes); the window then shows no switch. */
  chatOnStream?: boolean
}

/** The Buddy as the Stream Manager operates it (plan 164 S-C4). The window
 * resolves the state image itself (its own file or the bundled pack). */
export interface CohostWindowBuddy {
  /** Plan 168 S-D3 adds `avatar` and `motion` for the header's living
   * preview; optional so a window seeded by an older Studio still renders. */
  persona: Pick<CohostPersona, 'id' | 'name' | 'images' | 'bubbleStyle' | 'source'> &
    Partial<Pick<CohostPersona, 'avatar' | 'motion'>>
  state: CohostAvatarState
  /** The bubble's text while one is up. */
  bubble: string | null
  /** `overlayLayout.buddy.showOnStream`. */
  showOnStream: boolean
  /** `overlayLayout.buddy.showInRecording`; optional so a window seeded by
   * an older Studio still renders (read as off). */
  showInRecording?: boolean
}

/**
 * Fail-closed seed for the Comments window relay: co-host presence must be
 * knowable from the first frame, so the window mounts on this instead of null.
 */
export function offCohostWindowState(): CohostWindowState {
  return {
    state: offCohostState(),
    entitled: false,
    entitlementReason: null,
    upgradeUrl: null,
    consented: false,
    enabled: false,
    listen: false
  }
}

export type CohostActionKind =
  | 'answered'
  | 'dismiss-question'
  | 'dismiss-flag'
  | 'restore'
  | 'promise-done'
  | 'promise-dismiss'
  | 'recap-dismiss'
  | 'recap-draft'
  | 'author-greeted'
  | 'approve-utterance'
  | 'dismiss-utterance'
  | 'say-utterance'

/** Every action kind the relay accepts; main validates against it. */
export const COHOST_ACTION_KINDS: readonly CohostActionKind[] = [
  'answered',
  'dismiss-question',
  'dismiss-flag',
  'restore',
  'promise-done',
  'promise-dismiss',
  'recap-dismiss',
  'recap-draft',
  'author-greeted',
  'approve-utterance',
  'dismiss-utterance',
  'say-utterance'
]

/** The Buddy's own actions from the Stream Manager (plan 164 S-C4): the Say
 * box (D7) and the Show on stream switch. Not chat commands, so they need no
 * live session: Studio routes `buddy-say` to `cohost.utterance.say` (one
 * utterance that posts per the chat mode when a live session is named, and
 * bubbles) and the switch to the overlay layout. */
export type CohostBuddyActionCommand =
  | {
      requestId: string
      kind: 'buddy-say'
      /** 1 to 200 characters. */
      text: string
      state: CohostUtteranceState
      /** The live session the line may be posted to; absent = bubble-only. */
      sessionId?: string
    }
  | { requestId: string; kind: 'buddy-show-on-stream'; showOnStream: boolean }
  /** Plan 168 S-D3: a reaction chip beside the Say box; Studio routes it to
   * `cohost.pet.react`. `reaction` is a reaction id (`[a-z0-9-]{1,40}`). */
  | { requestId: string; kind: 'buddy-react'; reaction: string }
  /** Plan 215 G (D5): the chat pane's Chat on stream switch. It rides this
   * relay like the Buddy's switch; Studio writes `overlayLayout.chat`. */
  | { requestId: string; kind: 'chat-show-on-stream'; showOnStream: boolean }

export const COHOST_BUDDY_ACTION_KINDS = [
  'buddy-say',
  'buddy-show-on-stream',
  'buddy-react',
  'chat-show-on-stream'
] as const

/** Correlated co-host action from the Comments window, brokered through main
 * to the main renderer (which makes the actual `cohost.*` RPC). */
/**
 * Stream Manager → main → Studio (plan 140, S6 part B): an answer to Buddy's
 * open voice command, by its id. `choose` picks from the chooser (0 to 2),
 * `confirm` and `cancel` answer the card. Studio makes the matching
 * `cohost.command.*` call; the reply is the state after the answer.
 */
export type CohostCommandRelayCommand =
  | {
      requestId: string
      sessionId: string
      action: 'choose'
      commandId: string
      index: number
    }
  | {
      requestId: string
      sessionId: string
      action: 'confirm' | 'cancel'
      commandId: string
    }

export interface CohostSessionActionCommand {
  requestId: string
  sessionId: string
  kind: CohostActionKind
  /** Question id for question actions; the flagged message id for flags; the
   * promise id for promise actions; the session id again for recap actions
   * (they have no target of their own); the author key for `author-greeted`;
   * the utterance id for `approve-utterance` / `dismiss-utterance`; the
   * session id again for `say-utterance`. */
  targetId: string
  /** `say-utterance` (plan 164 D7): the line, 1 to 200 characters. */
  text?: string
  /** `say-utterance`: the avatar state; defaults to `talk`. */
  state?: CohostUtteranceState
}

export type CohostActionCommand = CohostSessionActionCommand | CohostBuddyActionCommand

/**
 * Correlated "turn the co-host on/off" from the Comments window (presence W2).
 * Session-independent by design: the header popover is reachable while idle,
 * which is exactly when a streamer discovers the feature.
 */
export interface CohostEnableCommand {
  requestId: string
  enabled: boolean
  /** Grant renderer-local cloud-AI consent in the same click. */
  grantConsent?: boolean
  /** Also set `cohost.settings.listen` in the same save (plan 068 D3). */
  listen?: boolean
  /**
   * The listening card's own Turn on (plan 174 S3.14a): the streamer read the
   * microphone disclosure and asked for it, so `listen: true` is saved even
   * while Buddy already runs. Without it the relay writes `listen` only in
   * the command that turns Buddy on, never on a later one.
   */
  grantListen?: boolean
  /**
   * Plan 164 S-D6: the Stream Manager's mode control and behaviour switches.
   * A partial block; the Studio renderer merges it into the stored
   * `autoChat` (templates and cooldowns stay) in the same save.
   */
  autoChat?: CohostAutoChatRelayPatch
}

/**
 * "Open Buddy → Chat" from the Stream Manager (plan 174 S3.14a): the tab id
 * as the Buddy page names it (`lib/buddy-tabs.ts`); the shell drops an id it
 * does not know and opens the page on its first tab.
 */
export interface OpenBuddyTabCommand {
  requestId: string
  tab: string
}

/** "Use Sign in" from the Stream Manager (plan 213 J1): the destination's id. */
export interface OpenDestinationCommand {
  requestId: string
  targetId: string
}

/** "Sign in to Videorc" from the Stream Manager (plan 215 A3): nothing but
 * the request id. Main shows the main window, which starts the sign-in it
 * owns; the Chat window never sees the authorize URL. */
export interface SignInToVideorcCommand {
  requestId: string
}

/** The part of `autoChat` the Stream Manager may change (plan 164 S-D6,
 * plan 211 D3: `talk`, never the legacy `mode`). */
export interface CohostAutoChatRelayPatch {
  talk?: CohostTalkMode
  greetings?: boolean
  answers?: boolean
  banter?: boolean
}

// Live captions (captions.* RPCs + events; premium cloud-AI feature).
// `live` remains accepted during the rolling upgrade from the Alpha backend;
// new coordinators publish the more truthful ready/listening state machine.
export type CaptionsState =
  | 'idle'
  | 'ready'
  | 'starting'
  | 'listening'
  | 'reconnecting'
  | 'degraded'
  | 'blocked'
  | 'error'
  | 'live'

export type CaptionStyleId = 'classic' | 'glass' | 'lower-third' | 'high-contrast'
export type CaptionTransport = 'realtime' | 'chunked'
export type CaptionAudioSource = 'microphone'

export interface CaptionsStatus {
  state: CaptionsState
  desiredEnabled?: boolean
  transport?: CaptionTransport
  audioSource?: CaptionAudioSource
  audioFramesSeen?: number
  droppedAudioFrames?: number
  droppedAudioSeconds?: number
  providerReady?: boolean
  reasonCode?: string
  message?: string
  remainingSeconds?: number
  sessionClientId?: string
}

export interface CaptionsUpdate {
  sessionClientId: string
  seq: number
  /** 'partial' = streaming hypothesis that REPLACES the same seq; 'final' = settled. */
  kind?: 'partial' | 'final'
  text: string
  chunkSeconds: number
  remainingSeconds?: number
}

/** Detached captions window shell state (clone of the Comments window shape). */
export interface CaptionsWindowState {
  open: boolean
  visible: boolean
  bounds: { x: number; y: number; width: number; height: number } | null
  windowId?: number
  alwaysOnTop: boolean
  captureProtectionMarkerInstalled?: boolean
  enabled: boolean
  message?: string
}

/** Complete detached-reader view so it follows style, status, and cue finality. */
export interface CaptionWindowSnapshot {
  lines: CaptionsUpdate[]
  status: CaptionsStatus
  styleId: CaptionStyleId
  position: 'top' | 'bottom'
  textSize: 's' | 'm' | 'l'
}

// --- OBS setup import (plan: vault 2026-07-07 OBS Import) ----------------

/** One OBS input source, reduced to the kinds Videorc can reason about. */
export interface ObsSource {
  name: string
  /** Videorc-facing classification of the OBS source id. */
  kind:
    | 'display'
    | 'window'
    | 'application'
    | 'camera'
    | 'microphone'
    | 'image'
    | 'browser'
    | 'text'
    | 'media'
    | 'other'
  /** The raw OBS source id (e.g. "screen_capture") for the report. */
  obsKind: string
  /** Camera/mic device name when OBS recorded one. */
  deviceName?: string
  /** Window/application hint for window captures. */
  applicationHint?: string
  /** Image file path for image sources. */
  filePath?: string
  /** Main-imported managed copy; renderer receives this instead of filePath. */
  managedBackground?: BackgroundImportResult
  /** Mixer state OBS stored on the source (mics). volume is a 0..1 multiplier. */
  volume?: number
  muted?: boolean
  /** Camera capture preset dimensions when OBS recorded one. */
  presetWidth?: number
  presetHeight?: number
}

export interface ObsSceneItem {
  sourceName: string
  visible: boolean
  /** Position in canvas pixels. */
  x: number
  y: number
  scaleX: number
  scaleY: number
  boundsType: number
  boundsX: number
  boundsY: number
  cropLeft: number
  cropTop: number
  cropRight: number
  cropBottom: number
}

export interface ObsScene {
  name: string
  current: boolean
  items: ObsSceneItem[]
}

export interface ObsStreamService {
  type: 'rtmp_common' | 'rtmp_custom'
  /** rtmp_common service label ("YouTube - RTMPS", "Twitch"). */
  service?: string
  server?: string
  /** The key itself NEVER crosses to the renderer in discovery — only on apply. */
  hasKey: boolean
}

export interface ObsSetup {
  collectionName: string
  canvasWidth: number
  canvasHeight: number
  outputWidth: number
  outputHeight: number
  fps: number
  recordingPath?: string
  recordingDirectory?: ResourceSelection
  sources: ObsSource[]
  scenes: ObsScene[]
  globalMicDeviceName?: string
  hasDesktopAudio: boolean
  service?: ObsStreamService
}

export interface ViewerPlatformCount {
  platform: StreamPlatform
  count: number
}

/**
 * Live concurrent-viewer sample (viewer rider V1) — viewers, not subs. `total`
 * sums every platform with a fresh count across all samplers (plan 055, B1).
 */
export interface ViewerSample {
  sessionId: string
  platforms: ViewerPlatformCount[]
  total: number
  at: string
}

/** What a platform's audience number counts: YouTube has subscribers, not followers. */
export type AudienceMetric = 'followers' | 'subscribers'

/**
 * Whether a platform's audience can be shown (plan 055, S3): `pending` until
 * the first read, `hidden` when the channel hides it, `needs-reconnect` when
 * the platform refused the token, `unavailable` when this build or account
 * cannot read it (`message` says why).
 */
export type AudienceCapability =
  | 'pending'
  | 'available'
  | 'hidden'
  | 'needs-reconnect'
  | 'unavailable'
  /** No total exists; `delta` counts follow events this stream (Kick). */
  | 'delta-only'

export interface PlatformAudience {
  platform: StreamPlatform
  metric: AudienceMetric
  capability: AudienceCapability
  total?: number
  /** The session's first reading; `delta` is `total - baseline`. */
  baseline?: number
  delta?: number
  at?: string
  message?: string
  /** Twitch only, with the opt-in `channel:read:subscriptions` scope. */
  subscribers?: number
  subscriberPoints?: number
  /** Twitch only: false when follow alerts and the sub count need a reconnect. */
  audienceScopes?: boolean
  /** Twitch only: false when Power-ups and channel point redemptions need a
   * reconnect (plan 162). */
  bitsPointsScopes?: boolean
  /** Followers gained this stream, one per read that set a new high, oldest first. */
  followerGains?: FollowerGain[]
  /** Since when a follow event subscription names each new follower (plan
   * 071): gains read in [since, until) are already named rows. */
  namedFollowsSince?: string | null
  /** When that subscription stopped; gains read from then on are unnamed again. */
  namedFollowsUntil?: string | null
}

/** New followers seen by one audience read; the platform never said who. */
export interface FollowerGain {
  at: string
  count: number
}

/**
 * `youtube.quota` event (plan 094): the shared YouTube Data API quota breaker.
 * `pausedUntil` is present (RFC 3339) while every YouTube call is paused and
 * absent, never null, once they may resume. One state for the Destinations page,
 * the Stream Manager and the Comments destination status.
 */
export interface YouTubeQuotaStatus {
  pausedUntil?: string
  /** The per-install daily budget (plan 094, S6); always sent by current backends. */
  budget?: YouTubeQuotaBudget
}

/**
 * How much of this install's daily YouTube budget is spent, highest step last.
 * `shed-extras` (80%): no subscribers or thumbnails, viewers every 2 minutes;
 * `shed-viewers` (95%): no viewers; `essentials-only` (100%): Go Live, Stop
 * and chat read only. Never blocks a running stream.
 */
export type YouTubeQuotaBudgetStep = 'normal' | 'shed-extras' | 'shed-viewers' | 'essentials-only'

export interface YouTubeQuotaBudget {
  /** Estimated units spent this Pacific day. */
  units: number
  /** The budget in effect; 0 means the budget is off. */
  limit: number
  step: YouTubeQuotaBudgetStep
}

/** `stream.audience` event and `stream.audience.snapshot` result (wire mirror of audience.rs). */
export interface AudienceSnapshot {
  sessionId: string
  platforms: PlatformAudience[]
  updatedAt: string
}

/** `sessions.viewers.list` (plan 055, S1): a session's saved samples, oldest first. */
export interface SessionViewersListParams {
  sessionId: string
}

export interface SessionViewersPage {
  samples: ViewerSample[]
}

export interface ObsDiscovery {
  available: boolean
  collections: string[]
  profiles: string[]
  currentCollection?: string
  currentProfile?: string
}

export type ScheduledStreamProvider = 'youtube' | 'x'
export interface ScheduledEventMetadata {
  title: string
  description: string
  privacy: 'private' | 'unlisted' | 'public'
  madeForKids: boolean
  localStart: string
  timeZone: string
  offsetChoice: 'earlier' | 'later' | null
  thumbnailAssetId: string | null
  /** X only: planned end as a local wall time in `timeZone`. */
  plannedEndLocal?: string | null
  /** X only: keep the replay available after the broadcast ends. */
  availableForReplay?: boolean | null
}
export interface ScheduledStreamTimes {
  /** Minutes east of UTC at `startUtc`: Vancouver in December is -420. */
  startOffsetMinutes: number
  /** X only: the planned end the broadcast is sent with. */
  plannedEndUtc: string | null
  plannedEndOffsetMinutes: number | null
  /**
   * Present when the platform's start (or X's end) is not what the typed wall
   * time means under the backend's tz data (sent with older rules, or a Fix
   * time the platform refused): Upcoming offers Fix time.
   */
  repair?: {
    /** `end`: X only, the start is right but the planned end is not. */
    part: 'start' | 'end'
    /** What the platform shows now. */
    platformUtc: string
    /** `null` when the wall time no longer exists: only an edit can fix it. */
    correctedUtc: string | null
    correctedOffsetMinutes: number | null
  }
}
/** `scheduledStreams.resolveTime`: a form's times in the backend's tz data. */
/** One stretch of a zone's UTC offset, from `fromMs` until the next span. */
export interface LocalOffsetSpan {
  fromMs: number
  offsetMinutes: number
}

/** `time.localOffsets`: a zone's offsets from the backend's bundled tz data. */
export interface LocalOffsets {
  timeZone: string
  /** The window the spans cover; outside it, ask for that window. */
  fromMs: number
  untilMs: number
  spans: LocalOffsetSpan[]
}

export interface ScheduledTimeResolution {
  /** `null` only while a repeated hour waits for its earlier/later choice. */
  startUtc: string | null
  startOffsetMinutes: number | null
  /** The start's two offsets, earlier first, when its wall time happens twice. */
  repeatedHourOffsets: [number, number] | null
  plannedEndUtc: string | null
  plannedEndOffsetMinutes: number | null
}
export interface ScheduledStreamEvent {
  id: string
  schemaVersion: number
  revision: number
  provider: ScheduledStreamProvider
  accountId: string
  accountLabel: string
  requested: ScheduledEventMetadata
  startUtc: string
  /**
   * The UTC offsets to show the times at, from the backend's bundled tz data
   * (the renderer's ICU data can be older). Absent when the zone is unknown.
   */
  times?: ScheduledStreamTimes
  providerEventId: string | null
  watchUrl: string | null
  lifecycle:
    | 'draft'
    | 'scheduled'
    | 'preparing'
    | 'live'
    | 'completed'
    | 'canceled'
    | 'missing'
    | 'unknown'
  operationState: 'idle' | 'pending' | 'needs-retry' | 'needs-reconciliation'
  thumbnailState: 'none' | 'pending' | 'uploaded' | 'error'
  error: { code: string; message: string } | null
  lastSyncedAt: string | null
  preparation: {
    attemptId: string
    targetId: string
    phase: string
    sessionId: string | null
  } | null
  createUncertain: boolean
}
export interface ScheduledStreamOperation {
  id: string
  eventId: string
  action: string
  state: 'pending' | 'complete' | 'needs-retry' | 'needs-reconciliation'
  stage: string
  error: { code: string; message: string } | null
  result: unknown
}
export interface ScheduledStreamProviderCapability {
  provider: ScheduledStreamProvider
  available: boolean
  reason: string | null
  accounts: PlatformAccount[]
  fields: string[]
  audienceEditable: false
}
export interface ScheduledStreamCapabilities {
  /** One entry per provider; `available`/`accounts` below mirror YouTube for older callers. */
  providers: ScheduledStreamProviderCapability[]
  available: boolean
  reason: string | null
  accounts: PlatformAccount[]
  audienceEditable: false
}
export interface ScheduledThumbnail {
  id: string
  previewUrl: string
  width: number
  height: number
}

export interface ScheduledStreamMutation {
  confirmationFingerprint?: string
  operationId: string
  eventId: string
  expectedRevision: number
  metadata?: ScheduledEventMetadata
  /** Provider of a brand-new draft; YouTube when absent. */
  provider?: ScheduledStreamProvider
  accountId?: string
  candidateId?: string
  candidateKind?: 'broadcast' | 'ingest'
  attemptId?: string
  targetId?: string
  video?: VideoSettings
  sessionId?: string
}

export interface ScheduledStreamCandidate {
  candidateKind: 'broadcast' | 'ingest'
  id: string
  snippet: { title: string; scheduledStartTime: string | null }
  profile: { resolution: string | null; frameRate: string | null }
}

/** Session selection revisions are independent of compositor scene revisions. */
export type SessionSourceKind = 'capture' | 'camera' | 'microphone'
export interface SourceSwitchParams {
  sessionId: string
  requestId: string
  expectedSourceRevision: number
  kind: SessionSourceKind
  deviceId: string | null
  protectedOverlayWindowIds?: number[]
  /** Kind `camera`, plan 279: the picked camera's own background; `{}` when none is saved. */
  camera?: { background?: CameraBackground }
}
export interface SourceSwitchOperation {
  requestId: string
  kind: SessionSourceKind
  deviceId: string | null
  stage: 'admitted' | 'preparing' | 'restoring' | 'committing' | 'applied' | 'failed' | 'cancelled'
  reason: string | null
  previousSource: 'preserved' | 'restored' | 'unavailable'
  outputObserved: boolean
  outputSuperseded?: boolean
}
export interface SessionSources {
  audio: {
    sampleCursor: number
    generation: number
    deviceId: string | null
    deviceName: string
    lastCommit: {
      sessionId: string
      requestId: string
      generation: number
      cutoverSample: number
      deviceId: string | null
      outputObserved: boolean
    } | null
    selectedInput: boolean
    counters: {
      capturedFrames: number
      generatedFrames: number
      discardedFrames: number
      droppedFrames: number
    }
  } | null
  sessionId: string
  sourceRevision: number
  outputProcessId: number | null
  confirmed: {
    screenId?: string | null
    windowId?: string | null
    cameraId?: string | null
    microphoneId?: string | null
    testPattern?: boolean
  }
  health: Array<{
    kind: SessionSourceKind
    deviceId: string | null
    health: 'none' | 'starting' | 'ready' | 'unavailable' | 'unknown'
  }>
  pending: SourceSwitchOperation | null
  lastOperation: SourceSwitchOperation | null
  capabilities: Array<{
    kind: SessionSourceKind
    supported: boolean
    allowsNone?: boolean
    reason: string | null
  }>
}

/** Local copy of cloud program; never independent offline capture. */
export interface CloudArchiveView {
  id: string
  showId: string
  state:
    | 'waiting'
    | 'copying'
    | 'finalizing'
    | 'interrupted'
    | 'partial'
    | 'corrupt'
    | 'cancelled'
    | 'complete'
  reason: string
  bytes: number
  segments: number
  localSessionId: string | null
}
export interface CloudArchiveStart {
  consent: true
  showId: string
  orientation: 'h' | 'v'
  outputDirectoryCapability?: string
  outputDirectory?: string
  ffmpegPath?: string
}

// --- Plan 249 S22: opt-in cloud ISO ("Separate files") -----------------------
// docs/cloud/249-s22-contract.md §5. The web's JSON passes through the
// backend; a take's manifest stays `unknown` on the wire and the renderer
// reads it only through `parseIsoManifest` (shared/cloud-source-iso.ts), so
// the strict parser loads with the Guests tab and the Library, never eagerly.

/** The web's `managedIsoAvailability()`: what still stands in the way. */
export interface CloudIsoAvailability {
  enabled: boolean
  productionQualified: boolean
  provider?: {
    adapter: string
    sdkSupport: string
    /** Published figures (`microsPerTrackEgressMinute`, …), never a bill. */
    facts: Record<string, string | number | boolean>
  }
  /** Each unmet prerequisite and its state ("not-run", "missing", …). */
  unmet?: Record<string, string>
}
export interface CloudIsoRequest {
  atMs: number
  consentVersion: 'iso-consent-v1'
  maxActiveEntries: number
  maxMinutes: number
  costCeilingMicros: number
  /** The plan's recording retention; separate files never outlive it. */
  retentionDays: number
}
export interface CloudIsoTake {
  /** `IsoManifestV1`, validated by the backend; parse again before use. */
  manifest: unknown
  /** The S20 / S21c id of the take's mixed program recording. */
  programRecordingId: string
}
export interface CloudIsoStatus {
  /** The host's consent and limits; null while separate files are off. */
  request: CloudIsoRequest | null
  /** Guests who agreed, by room identity (`g_…`). */
  guestConsent: Array<{ identity: string; atMs: number }>
  /** Why the last take could not start separate files (an admission code). */
  lastRefusal: { reason: string; atMs: number; takeId: string | null } | null
  takes: CloudIsoTake[]
}
/** `cloud.iso.status`, `cloud.iso.enable` and `cloud.iso.disable`. */
export interface CloudIsoAnswer {
  availability: CloudIsoAvailability
  iso: CloudIsoStatus | null
}
export interface CloudIsoEnableParams {
  showId: string
  /** Sent only from the confirmation the host checked. */
  consent: true
  maxActiveEntries: number
  maxMinutes: number
  costCeilingMicros: number
}
export interface CloudIsoImportParams {
  showId: string
  takeId: string
  /** Output's folder as the capability main issued, like `cloud.recordings.download`. */
  outputDirectoryCapability?: string
  /** A raw folder: the admin role only (the smokes); refused from the renderer. */
  outputDirectory?: string
  ffmpegPath?: string
}
export type CloudIsoImportState = 'pending' | 'downloading' | 'complete' | 'failed' | 'expired'
/** The backend's `IsoDownloadRecord` (camelCase). */
export interface CloudIsoDownloadRecord {
  entryId: string
  objectKey: string
  expectedBytes: number | null
  state: CloudIsoImportState
  attempts: number
  localFileName: string
  bytes: number | null
  error: string | null
}
/** `cloud.iso.imports`: one per take this computer imported from. */
export interface CloudIsoImportJournal {
  showId: string
  takeId: string
  programRecordingId: string
  records: CloudIsoDownloadRecord[]
}
/** The `cloud.iso.import` event: one file of an import job. */
export interface CloudIsoImportEvent {
  jobId: string
  showId: string
  takeId: string
  /** Null for a job-level failure that names no file. */
  entryId: string | null
  state: CloudIsoImportState
  bytes?: number | null
  error?: string | null
  /** The Library recording a complete file was registered as. */
  localSessionId?: string | null
}
