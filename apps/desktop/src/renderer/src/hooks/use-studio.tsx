import { talkShowOutputPlan, talkShowOutputStartProblem } from '@/lib/talk-show-outputs'
import { seedRoomFixtureDevices, withRoomFixtureDevices } from '@/lib/room-fixture-devices'
import { roomSystemResources, takeRoomSystemObservations } from '@/lib/room-system-audio-state'
import { roomAudioRouting } from '@/lib/room-audio-routing'
import {
  resetRoomFrameSurfaces,
  roomFrameEncodeObserverEnabled,
  roomFrameTestResources,
  setRoomFrameEncodeObserver,
  setRoomFrameTestEnabled
} from '../lib/room-frame-test-state'
import {
  roomNativeMicrophoneEnabled,
  setRoomNativeMicrophoneEnabled,
  roomMicrophoneState,
  roomMicrophoneResources
} from '../lib/room-microphone-state'
import { roomPcmTestResources, setRoomPcmTestEnabled } from '../lib/room-pcm-test-state'
import { cloudTerminalOwner } from '@/lib/cloud-provider-lifecycle'
import { REPLAY_CAMERA_WAIT_NONE, roomHoldsTheCamera } from '@/lib/replay-buffer-reconcile'
import type { RoomSceneResult, RoomSceneTarget } from '@/lib/cloud-scene-adapter'
import type { IdleCommit, IdleCommitState } from '@/lib/room-idle-commit'
import { createRoomSceneEditSync } from '@/lib/room-scene-resender'
import { outputSessionFacts } from '../../../shared/output-session'
import { cloudRoomActivityFromCloudStatus } from '../../../shared/cloud-room-activity'
import type { TalkShowRoomClient, TalkShowRoomSnapshot } from '@/lib/talk-show-room'
import {
  cameraIsAvailable,
  cameraSelectionDiagnostics,
  cameraPreviewStartAllowed,
  freshestPreviewCameraStatus,
  returningSourceChoices,
  sourceReturnAction
} from '@/lib/source-return'
import {
  IDLE_CAMERA_FRAME_RATE_WATCH,
  nextCameraFrameRateWatch,
  sameCameraLowFrameRate,
  type CameraLowFrameRate
} from '@/lib/camera-frame-rate'
import type { CameraLowLightRequest } from '@/hooks/use-camera-low-light'
import { cameraLookLayout, normalizeCameraLook, createCameraLookThrottle } from '@/lib/camera-look'
import {
  cameraBackgroundForRoom,
  cameraBackgroundMigrated,
  cameraOutputLayout,
  moveCameraSettingsOnReconcile,
  saveCameraBackground,
  savedCameraName,
  withCameraAliasesResolved
} from '@/lib/camera-background'
import type { ChatOverlayDriver } from '@/lib/chat-overlay'
import type { MicrophonePermissionProof } from '@/lib/system-permission-orchestration'
import { isReplacementPermissionClient, mediaAccessStatusForPane } from '@/lib/permission-evidence'
import type { SystemAccessContext, systemAccessRows } from '@/lib/system-access'
import type { TakeoverImporter, TakeoverImportPhase } from '@/lib/takeover-import'
import type { BannerImporter, BannerImportKind, BannerImportPhase } from '@/lib/banner-import'
import { markChatDeliveryIncomplete } from '../../../shared/chat-delivery'
import { WINDOW_NAMES } from '../../../shared/window-names'
import {
  configuredSourcesRefusal,
  fixtureDeviceNames,
  pickSmokeDevice
} from '../../../shared/smoke-fixture-devices'
import type { CommentsViewSnapshot } from '../../../shared/backend'
import { closeVisualMicrophoneStreams } from '@/lib/mic-visual-ownership'
import { LazyLiveSourceSelectionController } from '@/lib/live-source-selection-loader'
import { confirmedSourceSelection } from '@/lib/source-selection-confirmed'
import { streamOutputCheckFailureMessage } from '@/lib/stream-output-check-message'
import type { LiveSourceSelectionState } from '@/lib/live-source-selection'
import { withoutSceneShortcut } from '../../../shared/global-shortcuts'
import { screenHideAccelerator } from '@/lib/screen-privacy-view'
import { nextEligibleScene } from '@/lib/scene-shortcut-walk'
import {
  NO_SOURCE_PICTURE_SIZES,
  sourcePictureSizesFromCapture,
  sourcePictureSizesFromCompositor,
  type SourcePictureSizes
} from '@/lib/scene-source-sizes'
import { acceleratorLabel } from '@/lib/accelerator'
import {
  DEFAULT_CLIP_SECONDS,
  LONG_CLIP_SECONDS,
  clipMarkSavedClip,
  clipMarkedToast
} from '../../../shared/clip-marks'
import {
  idleEndsSessionThatRan,
  sessionActivity,
  sessionIsLive,
  sessionIsReplayOnly,
  sessionOwnsTransport
} from '../../../shared/capture-state'
import {
  END_LIVESTREAM_ARMED_TOAST,
  END_LIVESTREAM_ARMED_TOAST_ID,
  END_LIVESTREAM_ARM_WINDOW_MS,
  exitForStopOrigin,
  stopDecision,
  type SessionStopConfirmation,
  type SessionStopOrigin
} from '@/lib/session-stop'
import type { AppExitKind } from '@/lib/backend'
import { useTheme } from 'next-themes'
import { useSceneLibrary, type SceneLibraryActions } from '@/hooks/use-scene-library'
import { prepareScenes, sceneDeletion, scenesStored } from '@/hooks/use-scenes'
import {
  cameraSources,
  captureSources,
  noScreenLayoutReason,
  sameCaptureTarget,
  savedSceneView,
  sceneCaptureIsBorrowed,
  sceneDrawsScreen,
  sceneFromSaved,
  sceneKeepsCapture,
  sceneLegLayouts,
  sceneOnStreamAtLaunch,
  verticalLegBorrowsScreen
} from '@/lib/scene-studio'
import {
  firstSceneWithLayout,
  GOING_ON_STREAM_REASON,
  layoutShowsScreen,
  sceneLayout,
  showsFromSources
} from '@/lib/scenes'
import type { Scene as StoredScene, SceneShows } from '@/lib/scenes'
import {
  hydrateWorkingScene,
  WORKING_SCENE_KEY,
  normalizeSceneAudio,
  normalizeSceneVisual,
  visualSources,
  usingVisualSources,
  snapshotBackground,
  resolveSavedBackground,
  sameSceneAudio,
  sameSceneBackground,
  sameSceneVisual,
  sceneAudio,
  sceneMicrophone,
  sceneNameError,
  sceneSourceProblems,
  sceneSourceBlockedReason,
  sceneSourcesTurnedOff,
  sourceVisibilityFromScene,
  withSceneDisplay,
  type SceneApp,
  type SceneVisual,
  type SavedScene
} from '@/lib/scene-presets'
import {
  withoutSceneApp,
  SCENE_WINDOW_APPS_KEY,
  appWindowFailureCopy,
  rememberedSceneApps,
  sceneAppState,
  reconcileWorkingSceneSources,
  type SceneAppState
} from '@/lib/scene-window-state'
import type { SavedSceneApplyOptions, SavedSceneApplyResult } from '@/lib/scene-window-resolution'
import type * as SavedSceneApply from '@/lib/saved-scene-apply'
import { recalledLayoutFraming, rememberLayoutFraming } from '@/lib/layout-framing-memory'
import { backgroundLibrarySyncDecision, firstRunLookWritesHeld } from '@/lib/first-run'
import type { FirstRunLook } from '@/lib/first-run-look'
import { warmFirstRunLook, withFirstRunLook } from '@/lib/first-run-look-door'
import {
  noteLayoutCommitted,
  noteLayoutLeavingFreeform,
  restoreLayoutUndo,
  sourceOverrideOf,
  takeLayoutUndo
} from '@/lib/freeform-memory'
import {
  commitSceneTransform,
  transformLayoutIntent,
  transformSourceIdentity,
  type TransformCommitResult
} from '@/lib/scene-transform-commit'
import {
  createContext,
  lazy,
  Suspense,
  useCallback,
  useContext,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type Dispatch,
  type ReactElement,
  type ReactNode,
  type SetStateAction
} from 'react'
import { loadNotifications, withAppNotifications, withWorkNotifications } from '@/lib/notify'
import { notifyOnce } from '@/lib/notify-once'
import {
  advanceStreamDropActivity,
  emptyStreamDropActivity,
  recentStreamDrops,
  type RecentStreamDrops,
  type StreamDropActivity
} from '@/lib/stream-drop-activity'
import { connectionBlockedReason, START_BLOCKED_COPY } from '@/lib/start-blocked-copy'
import { copyText } from '@/lib/copy-text'
import { platformLabel } from '@/lib/platform-copy'
import {
  currentPlatform,
  osSettingsName,
  revealInFileManagerLabel,
  trashName
} from '@/lib/platform'
import {
  nextPortalShareGrant,
  replayStartWaitsForGrant,
  replayStartWaitsForPreview,
  replayStartWaitsForScreen
} from '@/lib/replay-buffer-grants'
import { registerSupportBundleExport, toast } from '@/lib/toast'
import { uiSettingsStorage, windowUiSettingsHydrated } from '@/lib/ui-settings-storage'
import { CLOUD_TOAST_ID } from '@/lib/cloud-toast-id'
import { NO_TALK_SHOW, type TalkShowContextValue } from '@/lib/talk-show-context'
import type { TalkShowRoomControllerDeps } from '@/hooks/use-talk-show-room'
import {
  talkShowLiveStartedAt as talkShowLiveStartedAtFrom,
  talkShowStartBlockedReason,
  startTalkShowLivestream,
  talkShowSessionView
} from '@/lib/talk-show-session'
import { openWorkspaceTab } from '@/lib/workspace-navigation'

import { BackendClient, BackendRequestError } from '@/backendClient'
import {
  YOUTUBE_QUOTA_PAUSED_CODE,
  isSettledYouTubeCompletionError,
  isYouTubeQuotaPausedError,
  youtubeQuotaPausedUntil
} from '@/lib/youtube-quota'
import type {
  GlobalShortcutAction,
  GlobalShortcutContext,
  GlobalShortcutsRegistrar
} from '@/lib/global-shortcuts'
import type { AgentSurfaceInput } from '@/lib/agent-surface'
import type { AgentStudioLink } from '@/lib/agent-studio-link'
import type { RemoteSurfacePublisher, RemoteSurfaceValues } from '@/lib/remote-surface'
import { useCaptionsStop } from './use-captions-stop'
import { useScreenPrivacy } from './use-screen-privacy'
import { useMarkerContextPublisher } from './use-marker-context-publisher'
import type { MarkerContext } from '../../../shared/session-markers'
import { SrtInputContext } from './srt-input-context'
import type { SrtInputControls } from './use-srt-input'
import type * as SrtInputHostChunk from './srt-input-host'
import { VirtualCameraContext, useVirtualCameraController } from './use-virtual-camera'
import type { FollowFrontAppHost, FollowSceneApply } from './use-follow-front-app'
import type { AgentIntent, AgentIntentOutcome, StudioActionSource } from '@/lib/studio-actions'
import type {
  GoLiveConfirmOutcome,
  GoLivePreflightRun,
  HeadlessGoLiveConfirmation
} from '@/lib/go-live-headless'
import { GoLiveStartRefused, type GoLiveStartGate } from '@/lib/go-live-start-gate'
import { previewSurfaceBoundsChanged } from '../../../shared/native-preview-bounds'
import {
  commentsRefreshRevisionIsCurrent,
  reconcileCommentsSendOperation
} from '../../../shared/comments-send-operation'
import {
  COMMENTS_HIGHLIGHT_TIMING_CONTRACT,
  COMMENTS_SEND_TIMING_CONTRACT
} from '../../../shared/comments-command-timing'
import {
  nativePreviewSceneProofWaitSettled,
  nativePreviewStatusProvesSceneRevision
} from '../../../shared/native-preview-scene-authority'
import { compositorStatusFromFrameReady } from '../../../shared/compositor-frame-ready'
import { rendererCompositorUpdateWasAccepted } from '../../../shared/native-preview-present-ownership'
import type {
  WindowsLiveAudioSmokeRequest,
  WindowsLiveAudioSmokeState,
  WindowsLiveAudioSmokeTelemetry
} from '../../../shared/windows-live-audio-smoke'
import type {
  WindowsD3d11PreviewSmokeRequest,
  WindowsD3d11PreviewSmokeState
} from '../../../shared/windows-d3d11-preview-smoke'
import {
  applyStoredManualStreamKeyResult,
  auxiliaryStreamOutputVideoSettings,
  bridgeStreamingToLegacy,
  buildCameraSources,
  buildCaptureSources,
  areEnabledStreamTargetsStartReady,
  coerceVideoToOrientation,
  defaultSettings,
  isPlatformOAuthAvailable,
  legacyStreamKeyMigrationCandidates,
  loadCaptureConfig,
  loadJson,
  isPreviewFeedableScreenSourceId,
  isPreviewFeedableWindowSourceId,
  patchPreparedStreamTarget,
  patchStreamTargetForEdit,
  streamOutputVideoForTarget,
  persistableCaptureConfig,
  previewDeviceRefreshSignature,
  oauthUnavailableReason,
  preparedXActivationTargets,
  preparedXCompletionTargets,
  preparedYouTubeActivationTargets,
  preparedYouTubeCompletionTargets,
  providerStreamOutputPlanOptions,
  readyStreamTargetLabels,
  removableCameraAliasFor,
  reconcileSourceSelectionForLayoutTransaction,
  deviceDefaultsWithheld,
  resolveProviderStreamOutputPlan,
  separateSourceRecordingsForSession,
  simulcastArmed,
  simulcastLegLiveRequest,
  simulcastLegVideo,
  smokePreviewCompositorCaptureConfig,
  sourceSelectionChangeEvents,
  layoutPresetMemoryPatch,
  layoutPresetOrientation,
  mergeSourceKind,
  STORAGE_KEYS,
  streamOutputVideosForTargets,
  streamOutputVideoSettings,
  verticalOrientationVideoPatch,
  videoProfileCompatibility,
  videoPresets,
  withoutRetiredSettings,
  HORIZONTAL_LAYOUT_PRESETS,
  VERTICAL_LAYOUT_PRESETS,
  type CaptureConfig,
  type SettingsState,
  type SimulcastScene,
  type WsStatus
} from '@/lib/capture'
import {
  DEFAULT_OVERLAY_LAYOUT,
  overlayLayoutsEqual,
  overlayOrientationForCanvas,
  overlaySnapRect
} from '@/lib/overlay-layout'
import { buddyOverlayKey, buddyOverlayTargetPlan } from '@/lib/buddy-overlay-targets'
import {
  autoApplyPreset,
  isShippedDefaultOutput,
  isUntrustedPerformanceCheckResult,
  performanceCheckCeiling,
  performanceCheckTooHeavyToast
} from '@/lib/performance-check'
import type * as GoLiveOutput from '@/lib/go-live-output'
import {
  decideCancelGoLiveConfirmation,
  decideContinueGoLiveWithReadyDestinations,
  decideGoLivePreflight,
  decidePreparedGoLiveSetup,
  LIVESTREAM_STILL_SETTLING,
  shouldIgnoreGoLiveAction,
  type GoLivePartialSetup,
  type GoLiveSetupFailure
} from '@/lib/go-live-flow'
import {
  RECORD_INTENT,
  captureConfigForIntent,
  livestreamIntent,
  remoteOutputIntent,
  sameSessionStartIntent,
  savedModeIntent,
  type SessionStartIntent
} from '@/lib/session-start-intent'
import { GO_LIVE_NO_DESTINATION_TITLE, OPEN_DESTINATIONS_LABEL } from '@/lib/go-live-copy'
import { RECORDING_STOP_FINALIZE_OVERRUN_CODE } from '@/lib/studio-session-view'
import {
  isYouTubeChannelAuthFailure,
  shouldAutoRefreshYouTubeChannels
} from '@/lib/youtube-channels'
import { providerOAuthRetryDelayMs } from '@/lib/provider-oauth-retry'
import { isRetryableBackgroundSurfaceSyncError } from '@/lib/surface-sync-retry'
import { accountCallbackRetryDelayMs } from '@/lib/account-callback-retry'
import { buildStartSessionParams, sessionScene } from '@/lib/session-params'
import {
  rebindRememberedWindow,
  shouldRefreshWindowListBeforeStart
} from '@/lib/window-source-rebind'
import {
  applyFinalizationEvent,
  finalizationEventNeedsRefresh,
  finalizationNoticesForRows,
  finalizingBadgeLabel,
  FinalizationSnapshotJournal
} from '@/lib/session-finalization'
import {
  clickEpochMs,
  createRecordLatencyTracker,
  formatRecordLatencyLog,
  type RecordLatencyKind,
  type RecordLatencyOrigin,
  type RecordLatencySample
} from '@/lib/record-latency'
import { ipcErrorMessage } from '@/lib/ipc-error-message'
import { showMp4ExportFailed, showMp4Finalizing, showMp4Ready } from '@/lib/finalization-toast'
import {
  cohostStatusDetail,
  cohostStatusToast,
  showBrowserApproval,
  showStreamTargetNotices,
  showTakeoverEditRefused,
  showChatNeedsVideorcSignIn,
  showVideorcSignInExpired,
  showXBroadcastProblem,
  sourceSwitchFailedDescription,
  sourceSwitchFailedTitle
} from '@/lib/studio-toasts'
import { beginVideorcSignIn } from '@/lib/videorc-web-links'
import {
  OFFLINE_TOAST_ID,
  offlineError,
  toastOffline,
  toastUserError,
  UserFacingError,
  type UserErrorContext
} from '@/lib/user-error'
import { recentUserErrors } from '@/lib/user-error-log'
import {
  layoutSwitchTarget,
  pendingLayoutEvidence,
  type LayoutSwitchTarget
} from '@/lib/layout-switch-pending'
import { layoutPresetLabel } from '@/lib/layout-labels'
import {
  advanceSceneSwitchProgress,
  startSceneSwitchProgress,
  type SceneSwitchProgress
} from '@/lib/scene-switch-progress'
import {
  INITIAL_ACCOUNT_READY_REFRESH_STATE,
  reduceAccountReadyRefresh,
  type AccountReadyRefreshState
} from '@/lib/account-ready-refresh'
import {
  LatestRequestByKey,
  SingleFlightByKey,
  SingleFlightGeneration
} from '@/lib/single-flight-generation'
import { AccountSnapshotCommitCoordinator } from '@/lib/account-snapshot-policy'
import {
  loadScreenTakeoverMuteOwnership,
  persistScreenTakeoverMuteOwnership,
  screenTakeoverMicrophoneTransition
} from '@/lib/screen-takeover-microphone'
import {
  latestLayoutTransactionCommit,
  idlePreviewLayoutProofRequired,
  layoutTransactionBackendSnapshotIsStable,
  layoutTransactionFailureDisposition,
  layoutTransactionFailureReconciliation,
  layoutTransactionProofDisposition,
  layoutTransactionSourcesFromScene,
  layoutTransactionUnprovenSeverity,
  NativePreviewPresentationProofError,
  isSceneReloadSuperseded,
  sceneReloadRetryDelayMs,
  shouldReloadSceneFromCaptureConfig
} from '@/lib/layout-transaction-policy'
import {
  mergePreviewSurfaceHostStatus,
  nativePreviewFramePollingRequestKey,
  nativePreviewProofPollingRecording,
  nativePreviewFramePollingResponseCanCommit,
  nativePreviewFramePollingShouldSuppress,
  nativePreviewMainStatusReadGenerationMatches,
  previewSurfaceStatusWithoutMainAuthority,
  previewSurfaceStatusRequiresMainAuthority,
  nativePreviewSurfaceSyncCanCommit,
  nativePreviewSurfaceSyncNeedsCreate
} from '@/lib/native-preview-surface-lifecycle'
import type {
  AccountCallbackEnvelope,
  AccountChangedEvent,
  AiCapabilities,
  AudioLevelsEvent,
  CohostActionCommand,
  CohostAuthorParams,
  CohostEnableCommand,
  CohostFlagParams,
  CohostPromiseParams,
  CohostSayParams,
  CohostUtteranceParams,
  CohostQuestionParams,
  CohostRecapParams,
  CohostSettings,
  CohostSettingsPatch,
  CohostState,
  CohostWindowState,
  CloudSettingsPatch,
  CloudStatus,
  CloudTestOutput,
  BuddyOverlaySnapshot,
  CommentHighlightAnchor,
  CommentHighlightCommand,
  CohostUtteranceMilestone,
  CommentHighlightState,
  CommentsClearCommand,
  CommentsSendCommand,
  CommentsSendOperation,
  SessionStorageTotals,
  AiQuotaStatus,
  AutomaticSourceFallbackEvent,
  AudioMeterResult,
  AudioProcessingUpdateResult,
  BackendConnection,
  Banner,
  BannerUpdateParams,
  HtmlOverlayStatus,
  HtmlOverlayStatuses,
  BackendHealth,
  BackendLifecycleEvent,
  BackendLogEvent,
  ChatEmotesSettings,
  CommentsWindowState,
  CompositorFrameReady,
  CompositorStatus,
  DiagnosticStats,
  ClipLength,
  ClipMarkCommand,
  ClipMarkedEvent,
  ReplaySaveFailedEvent,
  ReplaySavedEvent,
  ReplayStateEvent,
  Device,
  DeviceList,
  EntitlementsSnapshot,
  NoiseCleanupJob,
  CleanCutJob,
  MediaAccessSnapshot,
  FileAssessment,
  EventsLaggedPayload,
  GateStatus,
  GoLivePreflight,
  HealthEvent,
  LayoutPreset,
  LayoutSettings,
  LiveLayoutApplyStatus,
  LiveChatMessage,
  LiveChatProviderState,
  ModerationOperation,
  CaptionsStatus,
  CaptionsUpdate,
  CaptionsWindowState,
  CaptionStyleId,
  CaptureRecoveryStatus,
  LiveChatSnapshot,
  PlatformConnectOptions,
  NotesWindowState,
  PreviewCameraStatus,
  PreviewScreenStatus,
  PreviewSurfaceBounds,
  PreviewSurfacePresentParams,
  PreviewSurfaceStatus,
  PreviewSupervisorState,
  PreviewWindowMode,
  PreviewWindowState,
  EncoderPreferenceState,
  PerformanceCheckProgress,
  PerformanceCheckState,
  WindowsH264EncoderPreference,
  PreviewLiveStatus,
  PlatformAccount,
  PlatformAccountValidation,
  PreparedXStreamSource,
  PreparedTwitchBroadcast,
  TwitchAppliedMetadata,
  PreparedYouTubeBroadcast,
  OAuthCompleteParams,
  OAuthCallbackEnvelope,
  OAuthStartResult,
  OAuthProviderCredentialStatus,
  RecordingFinalizationEvent,
  RecordingStatus,
  RemoteControlStatus,
  RemoteLanPairing,
  RemoteLanStatus,
  ResourceSelection,
  RuntimeInfo,
  Scene,
  SceneCommitStatus,
  SceneConfigParams,
  SceneEditorDraftAck,
  SceneEditorDraftParams,
  SceneTransformPatch,
  SessionDeletionOperation,
  SessionDetails,
  SessionHealthEventsPage,
  SessionListPage,
  SessionLogEntry,
  SessionSummary,
  SourceSelection,
  SourceTransformOverride,
  StartSessionParams,
  StreamMetadataDraft,
  StreamMetadataValidation,
  StreamScreen,
  StreamHealth,
  StreamOutputTopologyProbeParams,
  StreamOutputTopologyProbeResult,
  StoreManualStreamKeyResult,
  StreamingSettings,
  StreamTargetRuntime,
  StreamTargetState,
  StreamTargetSettings,
  StreamTargetStatus,
  StreamTargetsSnapshot,
  SupportBundleExportParams,
  SupportBundleExportResult,
  SystemPermissionPane,
  TwitchCategory,
  KickAppliedMetadata,
  KickCategory,
  XLiveCategory,
  XLiveCategoriesResult,
  XBroadcastUpdated,
  XUpdateBroadcastParams,
  PreparedKickBroadcast,
  VideoPreset,
  VideoSettings,
  VideorcAccountRefreshResult,
  VideorcAccountSnapshot,
  VideorcApi,
  WarmMicrophoneStatus,
  XNativeLiveCapability,
  XEndResult,
  XLiveAuthorizationStart,
  XLiveChatStartParams,
  XPlaybackEvent,
  XPublishResult,
  YouTubeBroadcastTransitionResult,
  YouTubeChannel,
  YouTubeQuotaStatus,
  YouTubeStreamStatusResult,
  OverlayLayout,
  OverlayRect,
  SetCaptionOverlayParams,
  SetCommentHighlightParams,
  CameraBackground,
  ViewerSample
} from '@/lib/backend'
import {
  createEmptyLiveChatSnapshot,
  DEFAULT_COMMENT_HIGHLIGHT_ANCHOR,
  normalizeCommentHighlightAnchor,
  offCohostState
} from '@/lib/backend'
import type { WatchdogAlert, WatchdogAlertFix, WatchdogAlertsView } from '@/lib/backend'
import type { RoomMediaStatus, SrtInputState } from '@/lib/backend'
import type { SceneContent } from '@/lib/room-scene-publisher'
import { backendAudioLevels } from '@/lib/backend-audio-levels'
import { soundboard } from '@/lib/soundboard-store'
import {
  appendCaptionLine,
  captionDwellMs,
  captionLineAboveFloor,
  captionLineIdentity,
  captionOverlayKey,
  captionOverlayTargetPlan,
  captionSessionFloor,
  captionsBarRunning,
  captionsStatusIsActive,
  captionsHaveATake,
  captionsStopWanted,
  decideCaptionsRuntimeIntent,
  decideOverlayPush,
  LatestWinsScheduler,
  type CaptionSessionFloor
} from '@/lib/captions-ui'
import {
  captionRuntimeStartBlocked,
  captionsPlatformUnavailableReason,
  captionSessionOutputReadiness,
  decideGoLiveCaptionsReadiness,
  type GoLiveCaptionsReadiness
} from '@/lib/captions-preflight'
import { sceneVisibilityIdentity } from '@/lib/scene-visibility-identity'
import { streamingWithoutTargets, updateGoLiveExclusions } from '@/lib/go-live-exclusions'
import type { GoLivePhase } from '@/lib/go-live-dialog-view'
import {
  goLiveEntitlementGate,
  liveCohostGate,
  videoProfileEntitlementGate,
  type EntitlementUiGate
} from '@/lib/entitlement-ui'
import { commentCanHighlight, CHAT_PLATFORM_LABELS } from '@/lib/live-chat-view'
import type { AutoShowQueue } from '@/lib/activity-auto-highlight'
import {
  applyCohostState,
  cohostEnableRelayPatch,
  mergeAutoChatRelayPatch,
  buddyLiveSettingsPatch
} from '@/lib/cohost-state'
import { entitlementDisabledReason } from '@/lib/entitlements'
import { upsertCleanCutJob } from '@/lib/clean-cut-jobs'
import { upsertNoiseCleanupJob } from '@/lib/noise-cleanup-jobs'
import {
  applyLiveChatMessages,
  applyLiveChatProviderStatus,
  applyLiveChatSnapshot,
  chatSetupToastWarnings,
  chatVideorcSignInWarnings,
  liveChatSendOperationQueryDecision,
  MAX_LIVE_CHAT_VIEW_MESSAGES,
  LiveChatRecoveryOverflowError,
  LiveChatMessageBatcher,
  reconcileLiveChatRecovery,
  replayLiveChatBootstrapEvents,
  runBoundedLiveChatRecovery,
  type LiveChatSendOperationsQueryResult,
  type LiveChatBootstrapEvent
} from '@/lib/live-chat-view'
import {
  buildNativePreviewCompositorUpdateParams,
  compositorStatusCanDriveProofScene,
  compositorStatusHasRenderedSceneRevision,
  decideNativePreviewCompositorPresent,
  nativePreviewDroppedFramesWithSuppressed,
  rendererFallbackCompositorStatusIsFresh,
  rendererFallbackSeedCompositorStatus,
  rendererFallbackOwnsPresentation,
  nativePreviewSceneProofPresentationOwner,
  pendingCompositorStatusSupersedes,
  type NativePreviewRendererTimingFields
} from '@/lib/native-preview-present-policy'
import { isPremiumUpgradeMessage, premiumRequiredIssueMessage } from '@/lib/premium-upgrade'
import {
  reconcileSessionStartResponse,
  reduceSessionStartFailure,
  SESSION_START_FAILED_TOAST_ID,
  sessionStartFailedTitle,
  sessionStartFailureMessage,
  sessionStartFailureToastOptions,
  type SessionStartFailure,
  type SessionStartFailureKind
} from '@/lib/session-start-failure'
import type { SessionRuntimeActivity, SessionRuntimeNotice } from '@/lib/session-runtime-notice'
import { assertYouTubeTransitionConfirmed } from '@/lib/youtube-transition'
import {
  applyLiveBackground as applyLiveBackgroundToRegistry,
  effectiveSceneBackground,
  nextLiveBackgroundStatusView,
  registryForCommittedLiveBackground,
  removeSlotAsset,
  type LiveBackgroundStatusView
} from '@/lib/background-assets'
import type { LiveBackgroundId } from '../../../shared/live-background-ids'
import { useBackgroundAssets } from '@/hooks/use-background-assets'
import { useChatNewCount } from '@/hooks/use-chat-new-count'
import { findDevice, isActiveRecordingState, mergeStreamHealth, plural } from '@/lib/format'
import {
  REMOTE_SOUND_STALE_MESSAGE,
  createRemoteIntentQueue,
  remoteIntentKind
} from '@/lib/remote-intent-queue'
import {
  confirmedSystemAudioMix,
  nextSystemAudioJoin,
  systemAudioIssueFromHealthEvent,
  systemAudioJoining as isSystemAudioJoining,
  type SystemAudioIssue,
  type SystemAudioJoin
} from '@/lib/system-audio-session'
import {
  activeAudioProcessingUpdateParams,
  systemAudioProcessingDelta,
  type LiveSystemAudioValues,
  LatestWinsLiveAudioProcessingQueue,
  liveAudioProcessingSessionSyncDecision,
  rejectedLiveAudioProcessingUpdate,
  type LiveAudioProcessingSessionStartSnapshot,
  type LiveAudioProcessingValues
} from '@/lib/live-audio-processing'
import {
  loadValidatedPlatformAccountsOnIsolatedClient,
  StudioBootstrapGuard
} from '@/lib/studio-bootstrap'
import {
  deviceListWithoutProtectedOverlayWindows,
  protectedOverlayWindowIdsFromOverlayWindows,
  streamManagerProtectedOverlayWindow
} from '@/lib/protected-overlay-windows'

export type { GoLivePartialSetup, GoLiveSetupFailure } from '@/lib/go-live-flow'

type CaptionOverlayWork = {
  room?: { sessionClientId: string; expiresAt: number; stream: boolean; recording: boolean }

  client: BackendClient
  epoch: number
  key: string
  text: string
  outputs: Array<{
    target: 'primary' | 'auxiliary'
    canvasWidth: number
    canvasHeight: number
    rect?: OverlayRect
  }>
  styleId: CaptionStyleId
  styleRevision: number
  textSize: 's' | 'm' | 'l'
  position: 'top' | 'bottom'
}

type PlatformLifecycleOwner = {
  sessionId: string
  streaming: StreamingSettings
}

type PlatformBroadcastCleanupResult = {
  streaming: StreamingSettings
  complete: boolean
}

type PlatformLifecycleSettlement = {
  sessionId: string
  promise: Promise<PlatformBroadcastCleanupResult>
}

const NATIVE_PREVIEW_SURFACE_PRESENT_REPORT_INTERVAL_MS = 250
const PREPARED_PLATFORM_LIFECYCLE_OWNER_PREFIX = 'prepared-platform:'
const PLATFORM_CLEANUP_X_END_TIMEOUT_MS = 4000
const AI_CONSENT_STORAGE_KEY = 'videorc.aiConsent'
/**
 * Plan 231 D18: the vertical leg would show a capture the scene on stream
 * doesn't own (`verticalLegBorrowsScreen`), judged on the config as it is.
 */
function legBorrowsScreen(
  scene: StoredScene,
  config: CaptureConfig,
  workingApp: SceneApp | undefined
): boolean {
  return verticalLegBorrowsScreen(
    scene,
    config.layout,
    simulcastArmed(config),
    showsFromSources(visualSources({ ...config.sources, app: workingApp }))
  )
}

function isPreparedPlatformLifecycleOwner(sessionId: string): boolean {
  return sessionId.startsWith(PREPARED_PLATFORM_LIFECYCLE_OWNER_PREFIX)
}

/** Plan 250 S6: the notification sources for platforms and Videorc Cloud, on demand. */
function loadPlatformNotifications() {
  return import('@/lib/notifications/sources/platforms')
}
function loadCloudNotifications() {
  return import('@/lib/notifications/sources/cloud')
}

function loadSessionRuntimeRecovery() {
  return import('@/lib/session-runtime-recovery')
}

function loadBannerImport() {
  return import('@/lib/banner-import')
}

function loadTakeoverImport() {
  return import('@/lib/takeover-import')
}

function loadCommandFailurePolicy() {
  return import('@/lib/command-failure-policy')
}

// Banner refusal copy (plan 186): read only when a banner call fails.
function loadBannerRules() {
  return import('@/lib/banners')
}

function loadCaptionOverlay() {
  return import('@/lib/caption-overlay')
}

// Chat on stream (plan 215 G): the box's driver and painter, lazy, loaded the
// first time a chat switch is on while live.
// Cloud actions and notices, including plan 234's managed-show warning,
// load with the first cloud status or user action; the provider keeps the id.
const loadCloudNotices = () => import('@/lib/cloud-notices')
// Plan 224 C-G4: the room controller mounts lazily under the provider.
const TalkShowRoomHost = lazy(() => import('@/components/studio/talk-show-room-host'))

// The files the backend draws a highlight card or the chat box from (plan
// 260 S1.2), cached before the request: the backend reads its chat image
// cache and never fetches. Bounded by the highlight's avatar slice; a file
// that is not cached in time draws the monogram or the emote's name.
async function warmChatImages(urls: readonly string[]): Promise<void> {
  const cache = window.videorc?.cacheChatAvatar
  if (!cache || urls.length === 0) return
  await Promise.race([
    Promise.allSettled(urls.map((url) => cache(url))),
    new Promise((resolve) => setTimeout(resolve, COMMENTS_HIGHLIGHT_TIMING_CONTRACT.avatarFetchMs))
  ])
}

async function loadChatOverlayDriver(client: BackendClient): Promise<ChatOverlayDriver> {
  const [{ createChatOverlayDriver }, { chatOverlayImageUrls }] = await Promise.all([
    import('@/lib/chat-overlay'),
    import('@/lib/comment-highlight-layout')
  ])
  return createChatOverlayDriver({
    set: (params) => client.requestTyped('chat.overlay.set', params),
    clear: () => client.requestTyped('chat.overlay.clear'),
    canvases: () => client.requestTyped('chat.overlay.canvases'),
    warm: (messages) => warmChatImages(chatOverlayImageUrls(messages))
  })
}

// Plan 210 S10: the follower and the password-manager list it reads load on
// macOS once the backend is up, never in the eager shell.
function loadFollowFrontApp() {
  return import('./use-follow-front-app')
}

// Plan 255: the SRT input's controller and its Go Live start check load once
// the backend is up, never in the eager shell. Once in, Go Live builds its
// check synchronously, so a click claims the Go Live lock before any await.
let srtInputHostChunk: typeof SrtInputHostChunk | null = null

function loadSrtInputHost(): Promise<typeof SrtInputHostChunk> {
  return import('./srt-input-host').then((chunk) => (srtInputHostChunk = chunk))
}

// Plan 210 D5: a saved scene's app-window resolution and strict preflight live
// in a chunk warmed at connect. Once in it is read synchronously, so no switch
// pays the import.
let savedSceneApplyChunk: typeof SavedSceneApply | null = null

async function loadSavedSceneApply(): Promise<typeof SavedSceneApply> {
  savedSceneApplyChunk ??= await import('@/lib/saved-scene-apply')
  return savedSceneApplyChunk
}

// Steady-state telemetry (surface counters, diagnostics stats) commits to
// React state at most once a second. Every commit re-renders the entire
// StudioContext tree, and in dev each of those renders also feeds React's
// per-component performance instrumentation — at the backend's 4Hz event
// cadence that alone kept the renderer permanently busy. State-machine flips
// still commit immediately via the significant-change fast path.
const TELEMETRY_UI_COMMIT_INTERVAL_MS = 1000
const SIGNED_IN_ENTITLEMENT_REFRESH_INTERVAL_MS = 5 * 60_000
/** Window focus syncs the Buddy library at most this often (plan 170 D12). */
const BUDDY_LIBRARY_FOCUS_SYNC_MS = 60_000
// Main and the renderer hear the idle status on separate sockets. A short settle
// keeps the post-capture replay from racing Main into a second deferral.
const ACCOUNT_REFRESH_IDLE_REPLAY_DELAY_MS = 1_000
const LIVE_CHAT_RECOVERY_RETRY_DELAY_MS = 250
// The engine dropped this window's socket but may still be running: how long
// to wait before each quiet check that it still answers.
const ENGINE_RECONNECT_DELAY_MS = 2_000
/// Scene-motion duration: content motion on-air sits just above the UI's
/// 100-150ms tier; >=500ms reads as a broadcast wipe.
const SCENE_TRANSITION_MS = 320

const SESSION_LIST_PAGE_LIMIT = 50

function outputChosenByUser(): boolean {
  try {
    // Before the UI settings store has its snapshot nothing is known, and an
    // unknown answer must never let a check apply an output: say chosen.
    if (!windowUiSettingsHydrated()) return true
    return uiSettingsStorage().getItem(STORAGE_KEYS.outputChosenByUser) !== null
  } catch {
    return true
  }
}

function markOutputChosenByUser(): void {
  try {
    uiSettingsStorage().setItem(STORAGE_KEYS.outputChosenByUser, '1')
  } catch {
    // Storage unavailable: the check then only ever suggests.
  }
}
export const SESSION_DETAIL_BUFFER_LIMIT = 120
const SESSION_DETAIL_CACHE_LIMIT = 8
const EMPTY_KICK_CATEGORIES: KickCategory[] = []
const EMPTY_X_LIVE_CATEGORIES: XLiveCategory[] = []

export function capSessionDetailBuffer<T>(entries: T[]): T[] {
  return entries.slice(-SESSION_DETAIL_BUFFER_LIMIT)
}

function mergeSessionDetailEntries<TEntry extends { id: string; createdAt: string }>(
  ...collections: TEntry[][]
): TEntry[] {
  const byId = new Map<string, TEntry>()
  for (const collection of collections) {
    for (const entry of collection) byId.set(entry.id, entry)
  }
  return capSessionDetailBuffer(
    [...byId.values()].sort(
      (left, right) =>
        left.createdAt.localeCompare(right.createdAt) || left.id.localeCompare(right.id)
    )
  )
}

function appendBoundedSessionDetailEntry<TEntry>(entries: TEntry[], entry: TEntry): void {
  entries.push(entry)
  const overflow = entries.length - SESSION_DETAIL_BUFFER_LIMIT
  if (overflow > 0) entries.splice(0, overflow)
}

async function requestLiveChatSendOperations(
  request: () => Promise<CommentsSendOperation[]>
): Promise<LiveChatSendOperationsQueryResult> {
  try {
    return { ok: true, operations: await request() }
  } catch {
    return { ok: false }
  }
}

function successfulEmptyLiveChatSendOperationsQuery(): LiveChatSendOperationsQueryResult {
  return { ok: true, operations: [] }
}

// One target patch, with the derived streaming fields (enabled flag, mode,
// enabled ids) recomputed — shared by the settings editor and the Go Live
// blocker resolutions so a patched snapshot can also be validated immediately.
function streamingWithTargetPatch(
  streaming: StreamingSettings,
  targetId: string,
  patch: Partial<StreamTargetSettings>,
  now: string = new Date().toISOString()
): StreamingSettings {
  const targets = streaming.targets.map((target) =>
    target.id === targetId ? patchStreamTargetForEdit(target, patch, now) : target
  )
  const enabledTargetIds = targets.filter((target) => target.enabled).map((target) => target.id)
  return {
    ...streaming,
    targets,
    enabled: enabledTargetIds.length > 0,
    mode: enabledTargetIds.length > 1 ? 'multi' : 'single',
    enabledTargetIds
  }
}

export function resolvedStreamingProfileEntitlementGate(
  captureConfig: Pick<CaptureConfig, 'video' | 'streaming' | 'streamEnabled' | 'layout'>,
  entitlements: EntitlementsSnapshot | null
): ReturnType<typeof videoProfileEntitlementGate> {
  const providerPlan = resolveProviderStreamOutputPlan(
    captureConfig.video,
    captureConfig.streaming,
    {
      // Recording has its own entitlement gate. Resolve the profile actually
      // destined for providers here so a retained YouTube default cannot
      // accidentally gate a provider-safe Twitch/X output.
      recordEnabled: false,
      simulcastArmed: simulcastArmed(captureConfig)
    }
  )
  return videoProfileEntitlementGate({
    entitlements,
    kind: 'streaming',
    video: providerPlan.streamVideo
  })
}

export type StreamOutputTopologyPreflight =
  | { state: 'not-requested' }
  | { state: 'pending'; requestKey: string }
  | {
      state: 'ready'
      requestKey: string
      result: StreamOutputTopologyProbeResult
    }
  | { state: 'failed'; requestKey: string; message: string }

export function buildStreamOutputTopologyProbeParams(
  captureConfig: CaptureConfig,
  streaming: StreamingSettings = captureConfig.streaming,
  suppressCaptionsForSession = false
): StreamOutputTopologyProbeParams {
  const recordingProfile = { ...captureConfig.video }
  // Probe the highest topology the configured outputs would need. This is
  // deliberately optimistic: the backend's production capability selector is
  // the authority that proves or rejects the separate encoded role. Building
  // this request from the unproved shared plan would make a high-rate YouTube
  // record+stream session preflight one topology and start another.
  const providerPlanOptions = providerStreamOutputPlanOptions({ ...captureConfig, streaming }, true)
  const providerPlan = resolveProviderStreamOutputPlan(
    recordingProfile,
    streaming,
    providerPlanOptions
  )
  const streamProfile = providerPlan.streamVideo
  const streamProfiles = providerPlan.targets.map(({ video }) => video)
  const captionOutputReadiness = captionSessionOutputReadiness({
    burnTarget: 'stream',
    recordEnabled: captureConfig.recordEnabled,
    streamEnabled: true,
    recordingVideo: recordingProfile,
    streamVideos: streamProfiles
  })
  // Live captions on always burn the stream (one switch, 2026-11-20), so a
  // captioned stream beside a recording always needs its own leg; off, the
  // leg is only pre-armed for a mid-stream opt-in.
  const prearmCaptions = !captureConfig.captions.enabled || suppressCaptionsForSession
  const forceSameProfileSplit =
    captureConfig.recordEnabled && (prearmCaptions ? captionOutputReadiness.ready : true)
  const split =
    captureConfig.recordEnabled &&
    (forceSameProfileSplit || !sameTopologyVideoProfile(recordingProfile, streamProfile))

  return {
    streamProfile: { ...streamProfile },
    ...(captureConfig.recordEnabled ? { recordingProfile } : {}),
    outputRoles: split ? ['recording', 'stream'] : ['shared']
  }
}

export function streamOutputTopologyProbeRequestKey(
  params: StreamOutputTopologyProbeParams
): string {
  return JSON.stringify({
    streamProfile: params.streamProfile,
    recordingProfile: params.recordingProfile,
    outputRoles: params.outputRoles
  })
}

/** The host proved it cannot run a separate encoded stream role. */
export function streamOutputTopologySplitRejected(
  result: Pick<StreamOutputTopologyProbeResult, 'outputRoles' | 'effectiveBridgeOutput'>
): boolean {
  return result.outputRoles.includes('stream') && result.effectiveBridgeOutput === 'raw-yuv420p'
}

// The technical reason (probe stage, HRESULT) stays in Destinations → Technical
// details; a toast only says what the user can do.
export const STREAM_OUTPUT_SPLIT_UNAVAILABLE_REASON =
  "This computer can't encode the recording and the livestream separately. Use the same quality for every destination, set captions to burn into both or neither, or turn off recording, then go live."

// The shared-encode re-plan and the Go Live output settling (plan 090) live
// in a chunk loaded with the first rejected split or the first Go Live, so the
// startup bundle does not carry them. A split is only ever marked rejected
// after this chunk loaded, so the topology memo reads it synchronously.
let goLiveOutputChunk: typeof GoLiveOutput | null = null

async function loadGoLiveOutput(): Promise<typeof GoLiveOutput> {
  goLiveOutputChunk ??= await import('@/lib/go-live-output')
  return goLiveOutputChunk
}

export function streamOutputTopologyBlockReason(
  preflight: StreamOutputTopologyPreflight,
  requestKey: string
): string | null {
  if (preflight.state === 'ready' && preflight.requestKey === requestKey) {
    return streamOutputTopologySplitRejected(preflight.result)
      ? STREAM_OUTPUT_SPLIT_UNAVAILABLE_REASON
      : null
  }
  if (preflight.state === 'failed' && preflight.requestKey === requestKey) {
    return `Livestream output check failed: ${preflight.message}`
  }
  return 'Checking the exact livestream output path before Go Live.'
}

export function streamOutputTopologyResultMatchesRequest(
  result: StreamOutputTopologyProbeResult,
  params: StreamOutputTopologyProbeParams
): boolean {
  return (
    sameExactVideoSettings(result.streamProfile, params.streamProfile) &&
    sameOptionalVideoSettings(result.recordingProfile, params.recordingProfile) &&
    result.outputRoles.length === params.outputRoles.length &&
    result.outputRoles.every((role, index) => role === params.outputRoles[index])
  )
}

function sameOptionalVideoSettings(
  left: VideoSettings | undefined,
  right: VideoSettings | undefined
): boolean {
  return left === undefined || right === undefined
    ? left === right
    : sameExactVideoSettings(left, right)
}

function sameExactVideoSettings(left: VideoSettings, right: VideoSettings): boolean {
  return left.preset === right.preset && sameTopologyVideoProfile(left, right)
}

export function sameTopologyVideoProfile(left: VideoSettings, right: VideoSettings): boolean {
  return (
    left.width === right.width &&
    left.height === right.height &&
    left.fps === right.fps &&
    left.bitrateKbps === right.bitrateKbps
  )
}

const NATIVE_PREVIEW_COMPOSITOR_POLL_INTERVAL_MS = 1000 / 60
// Fallback-pump dedupe (issue #157): an unchanged compositor status carries no
// new pixels, so resubmitting it at 60Hz only burns main-process present work.
// A bounded refresh still goes through so main's staleness/liveness gates keep
// seeing a heartbeat while the compositor is genuinely idle.
const NATIVE_PREVIEW_FALLBACK_LIVENESS_REFRESH_MS = 1000
const NATIVE_PREVIEW_COMPOSITOR_TIMING_SAMPLE_LIMIT = 900
const NATIVE_PREVIEW_SCENE_FRAME_WAIT_TIMEOUT_MS = 750
const NATIVE_PREVIEW_SCENE_FRAME_WAIT_INTERVAL_MS = 33
// The native surface presents latest-wins on a busy GPU while streaming; its
// presented-revision readback routinely needs more than the 750 ms compositor
// frame window. Budget it separately, below the 5 s live output proof.
const NATIVE_PREVIEW_SCENE_PROOF_WAIT_TIMEOUT_MS = 3000
const LIVE_LAYOUT_PROOF_WAIT_TIMEOUT_MS = 5000
const LIVE_LAYOUT_PROOF_WAIT_INTERVAL_MS = 100

function recordNativePreviewTimingSample(samples: number[], value: number): void {
  if (!Number.isFinite(value)) {
    return
  }
  samples.push(Math.max(0, value))
  while (samples.length > NATIVE_PREVIEW_COMPOSITOR_TIMING_SAMPLE_LIMIT) {
    samples.shift()
  }
}

function nativePreviewTimingPercentile(
  values: number[],
  percentileRank: number
): number | undefined {
  if (values.length === 0) {
    return undefined
  }
  const sorted = [...values].sort((left, right) => left - right)
  const index = Math.min(
    sorted.length - 1,
    Math.max(0, Math.ceil(sorted.length * percentileRank) - 1)
  )
  return sorted[index]
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms))
}

async function waitForRenderedCompositorSceneRevision(
  activeClient: BackendClient,
  revision: number,
  initialStatus: CompositorStatus,
  options: { linuxCpuProof?: boolean } = {}
): Promise<CompositorStatus> {
  if (compositorStatusCanDriveProofScene(initialStatus, revision, options)) {
    return initialStatus
  }

  const deadline = Date.now() + NATIVE_PREVIEW_SCENE_FRAME_WAIT_TIMEOUT_MS
  while (Date.now() < deadline) {
    await sleep(NATIVE_PREVIEW_SCENE_FRAME_WAIT_INTERVAL_MS)
    let latestStatus: CompositorStatus
    try {
      latestStatus = await activeClient.requestTyped('compositor.status')
    } catch {
      return initialStatus
    }
    if (compositorStatusCanDriveProofScene(latestStatus, revision, options)) {
      return latestStatus
    }
  }

  return initialStatus
}

async function waitForNativePreviewSurfaceSceneRevision(
  sceneRevision: number,
  platform: string
): Promise<PreviewSurfaceStatus | null> {
  const readStatus = window.videorc?.getNativePreviewSurfaceStatus
  if (!readStatus) {
    return null
  }

  const deadline = Date.now() + NATIVE_PREVIEW_SCENE_PROOF_WAIT_TIMEOUT_MS
  let lastStatus: PreviewSurfaceStatus | null = null
  while (Date.now() < deadline) {
    try {
      lastStatus = await readStatus()
    } catch {
      return lastStatus
    }
    if (nativePreviewSceneProofWaitSettled(lastStatus, sceneRevision, platform)) {
      return lastStatus
    }
    await sleep(NATIVE_PREVIEW_SCENE_FRAME_WAIT_INTERVAL_MS)
  }
  return lastStatus
}

async function waitForLiveLayoutProof(
  activeClient: BackendClient,
  status: LiveLayoutApplyStatus
): Promise<CompositorStatus> {
  const deadline = Date.now() + LIVE_LAYOUT_PROOF_WAIT_TIMEOUT_MS
  let lastCompositorStatus: CompositorStatus | null = null
  let lastDiagnostics: DiagnosticStats | null = null
  let lastError: unknown = null

  while (Date.now() < deadline) {
    // A client the window let go never answers again: stop asking.
    if (activeClient.isClosed) break
    try {
      const [compositorStatus, diagnostics] = await Promise.all([
        activeClient.requestTyped('compositor.status'),
        activeClient.request<DiagnosticStats>('diagnostics.stats')
      ])
      lastCompositorStatus = compositorStatus
      lastDiagnostics = diagnostics
      if (
        compositorStatusHasRenderedSceneRevision(compositorStatus, status.sceneRevision) &&
        typeof diagnostics.activeSceneRevision === 'number' &&
        diagnostics.activeSceneRevision >= status.sceneRevision
      ) {
        return compositorStatus
      }
    } catch (error) {
      lastError = error
    }
    await sleep(LIVE_LAYOUT_PROOF_WAIT_INTERVAL_MS)
  }

  const renderedRevision =
    lastCompositorStatus?.frameSceneRevision == null
      ? 'none'
      : lastCompositorStatus.frameSceneRevision.toString()
  const activeRevision =
    lastDiagnostics?.activeSceneRevision == null
      ? 'none'
      : lastDiagnostics.activeSceneRevision.toString()
  const errorDetail =
    lastError instanceof Error && lastError.message ? ` Last error: ${lastError.message}` : ''
  throw new Error(
    `The scene change didn't reach the recording or livestream within ${Math.round(
      LIVE_LAYOUT_PROOF_WAIT_TIMEOUT_MS / 1000
    )}s (scene version wanted ${status.sceneRevision}, drawn ${renderedRevision}, live ${activeRevision}).${errorDetail}`
  )
}

type LayoutTransactionStatus = LiveLayoutApplyStatus & {
  intentId: number
  compositorStatus: CompositorStatus
  presentationProven: boolean
}

/** The room scene adapter's lazy chunk, as the idle commit uses it. */
type RoomIdleCommit = typeof import('@/lib/room-idle-commit')

type LayoutTransactionSnapshot = {
  sceneRevision: number
  scene: Scene
  layout: LayoutSettings
  compositorStatus: CompositorStatus
  captureConfigPatch?: Pick<CaptureConfig, 'video' | 'verticalRestoreVideo'>
  origin?: 'builtin' | 'saved'
  sources?: SourceSelection
  sceneApp?: SceneApp
  savedSceneId?: string | null
  /** Plan 210 D3: putting a saved scene on stream, never an edit that saves into it. */
  sceneSwitch?: boolean
}

type LayoutTransactionSceneEvidence = {
  layout: LayoutSettings
  sources: Array<{
    kind: Scene['sources'][number]['kind']
    deviceId: string | null
    visible?: boolean
  }>
  video: Pick<VideoSettings, 'width' | 'height' | 'fps'> | null
  background: Scene['background'] | null
}

function selectedBaseSourceEvidence(
  sources: SourceSelection
): LayoutTransactionSceneEvidence['sources'][number] {
  if (sources.windowId) return { kind: 'window', deviceId: sources.windowId }
  if (sources.screenId) return { kind: 'screen', deviceId: sources.screenId }
  if (sources.testPattern) return { kind: 'test-pattern', deviceId: null }
  return { kind: 'screen', deviceId: null }
}

function requestedLayoutTransactionSources(
  layout: LayoutSettings,
  sources: SourceSelection
): LayoutTransactionSceneEvidence['sources'] {
  const base = selectedBaseSourceEvidence(sources)
  const camera = sources.cameraId ? { kind: 'camera' as const, deviceId: sources.cameraId } : null
  if (layout.layoutPreset === 'camera-only' || layout.layoutPreset === 'vertical-camera-only') {
    return camera ? [camera] : [base]
  }
  if (layout.layoutPreset === 'screen-only' || layout.layoutPreset === 'vertical-screen-only') {
    return [base]
  }
  if (
    layout.layoutPreset === 'vertical-screen-camera' &&
    !sources.windowId &&
    !sources.screenId &&
    !sources.testPattern &&
    camera
  ) {
    return [camera]
  }
  return camera ? [base, camera] : [base]
}

function requestedLayoutTransactionScene(
  params: Pick<SceneConfigParams, 'sources' | 'layout' | 'video' | 'background'>
): LayoutTransactionSceneEvidence {
  return {
    layout: params.layout,
    sources: requestedLayoutTransactionSources(params.layout, params.sources).map((source) => ({
      ...source,
      visible:
        source.kind === 'camera'
          ? params.layout.sourceVisibility?.camera !== false
          : params.layout.sourceVisibility?.capture !== false
    })),
    video: params.video
      ? { width: params.video.width, height: params.video.height, fps: params.video.fps }
      : null,
    background: params.background ?? null
  }
}

function backendLayoutTransactionScene(
  snapshot: LayoutTransactionSnapshot
): LayoutTransactionSceneEvidence {
  const output = snapshot.scene.outputs.find((candidate) => candidate.kind === 'recording')
  return {
    layout: snapshot.layout,
    sources: snapshot.scene.sources.map((source) => ({
      kind: source.kind,
      deviceId: source.deviceId ?? null,
      visible: source.visible
    })),
    video: output ? { width: output.width, height: output.height, fps: output.fps } : null,
    background: snapshot.scene.background ?? null
  }
}

async function waitForPreviewLayoutProof(
  activeClient: BackendClient,
  status: LayoutTransactionStatus,
  platform?: string
): Promise<CompositorStatus> {
  const linuxCpuProof = platform === 'linux'
  const initialStatus = status.compositorStatus
  if (compositorStatusCanDriveProofScene(initialStatus, status.sceneRevision, { linuxCpuProof })) {
    return initialStatus
  }
  const renderedStatus = await waitForRenderedCompositorSceneRevision(
    activeClient,
    status.sceneRevision,
    initialStatus,
    { linuxCpuProof }
  )
  if (compositorStatusCanDriveProofScene(renderedStatus, status.sceneRevision, { linuxCpuProof })) {
    return renderedStatus
  }
  throw new Error(`The preview didn't show scene version ${status.sceneRevision} in time.`)
}

export type StudioContextValue = {
  // connection + backend state
  connection: BackendConnection | null
  wsStatus: WsStatus
  health: BackendHealth | null
  entitlements: EntitlementsSnapshot | null
  noiseCleanupJobs: NoiseCleanupJob[]
  /** Every Clean cut job this connection has heard on `cleanCut.status`
   * (plan 174 S3.11, E-4): the Library's status chip and its file-action
   * holds. A job reported before this window connected shows at its next
   * status. */
  cleanCutJobs: CleanCutJob[]
  account: VideorcAccountSnapshot | null
  aiCapabilities: AiCapabilities | null
  aiQuota: AiQuotaStatus | null
  aiReadinessError: string | null
  aiReadinessLoading: boolean
  signOutAccount: () => Promise<void>
  deviceList: DeviceList
  recording: RecordingStatus
  logs: BackendLogEvent[]
  healthEvents: HealthEvent[]
  streamHealth: StreamHealth | null
  streamTargets: StreamTargetRuntime[]
  streamOutputTopologyPreflight: StreamOutputTopologyPreflight
  refreshStreamOutputTopology: () => Promise<void>
  /** The profile a record+stream session will share when no separate stream encoder exists. */
  streamSharedEncodeFallbackVideo: VideoSettings | null
  captureRecoveryStatus: CaptureRecoveryStatus
  captureRecoveryRetryPending: boolean
  retryCaptureRecovery: () => Promise<void>
  diagnosticStats: DiagnosticStats
  sessions: SessionSummary[]
  sessionsNextCursor: string | null
  sessionsLoadingMore: boolean
  sessionDetails: Readonly<Record<string, SessionDetails>>
  sessionDetailsLoading: ReadonlySet<string>
  sessionDetailError: { sessionId: string; message: string } | null
  screens: StreamScreen[]
  /** The takeover list has arrived once (plan 174 J2-8): "No takeovers yet" waits for it. */
  screensLoaded: boolean
  activeScreen: StreamScreen | null
  platformAccounts: PlatformAccount[]
  platformAccountValidations: PlatformAccountValidation[]
  oauthProviderCredentials: OAuthProviderCredentialStatus[]
  youtubeChannels: YouTubeChannel[]
  youtubeChannelsLoading: boolean
  twitchCategories: TwitchCategory[]
  twitchCategorySearchPending: boolean
  kickCategories: KickCategory[]
  kickCategorySearchPending: boolean
  /** X's live categories in X's order, read once a session for the X picker. */
  xLiveCategories: XLiveCategory[]
  /** Whether that read is running, done, or failed (the picker says so). */
  xLiveCategoriesStatus: 'idle' | 'loading' | 'ready' | 'failed'
  xNativeCapability: XNativeLiveCapability | null
  /** Plan 094: the shared YouTube API quota breaker; `pausedUntil` while paused. */
  youtubeQuota: YouTubeQuotaStatus
  xNativeCapabilityLoading: boolean
  /** Read-only live-chat snapshot for the studio comments panel, driven by liveChat.* events. */
  liveChatSnapshot: LiveChatSnapshot
  /** Clear the local chat view (calls liveChat.clearLocal; not platform messages). */
  /** Live captions (premium cloud AI): status from captions.* events. The
   * transcript lines are on their own context (`useStudioCaptions`). */
  captionsStatus: CaptionsStatus
  captionsCommandPending: boolean
  startCaptions: (language?: string) => Promise<void>
  stopCaptions: () => Promise<void>
  captionsWindow: CaptionsWindowState
  openCaptionsWindow: () => Promise<void>
  closeCaptionsWindow: () => Promise<void>
  toggleCaptionsWindow: () => Promise<void>
  commentsWindow: CommentsWindowState
  openCommentsWindow: () => Promise<void>
  closeCommentsWindow: () => Promise<void>
  toggleCommentsWindow: () => Promise<void>
  setCommentsWindowAlwaysOnTop: (alwaysOnTop: boolean) => Promise<void>
  /** Hide from stream (plan 215 D6), flipped from ⌘K with the window closed too. */
  setCommentsWindowHiddenFromStream: (hidden: boolean) => Promise<void>
  openSessionCommentsWindow: (sessionId: string, title: string, startedAt: string) => Promise<void>
  highlightedCommentId: string | null
  commentHighlightState: CommentHighlightState
  commentHighlightApplyingId: string | null
  commentHighlightFailure: { messageId: string; reason: string } | null
  toggleCommentHighlight: (message: LiveChatMessage) => void
  /** Live Chat Co-host (Premium): persisted settings + approve/dismiss actions.
   * `cohostState` itself lives on the chat context with the chat snapshot. */
  cohostSettings: CohostSettings | null
  /** Overlay layout (plan 164): where the highlight card, captions and the
   * Buddy sit per orientation and which outputs carry them. Backend-owned. */
  overlayLayout: OverlayLayout
  setOverlayLayout: (layout: OverlayLayout) => Promise<void>
  /** Shows a failed action the way every Studio action does: the error toast
   * (or the Premium prompt) and the diagnostics record. For promises a page
   * starts itself, so no failure is swallowed (plan 174, C-6). */
  reportError: (error: unknown, context?: UserErrorContext) => void
  cohostGate: EntitlementUiGate
  cohostActionPending: boolean
  patchCohostSettings: (patch: CohostSettingsPatch) => Promise<void>
  /**
   * The Buddy Live switch (plan 174 S3.14a, D7). On without cloud-AI consent
   * only raises `buddyConsentRequested` (the Buddy page's consent dialog) and
   * writes nothing; on with consent writes `{enabled: true}`; off writes
   * `{enabled: false}`. Never listening: the microphone is its own switch.
   */
  setBuddyLive: (on: boolean) => Promise<void>
  /** The consent dialog Buddy Live asked for is waiting for an answer. */
  buddyConsentRequested: boolean
  /** Accept: grant cloud-AI consent, then `{enabled: true}` alone (never
   * listening in the same click). Decline: close the dialog and change
   * nothing. */
  answerBuddyConsent: (accepted: boolean) => Promise<void>
  markCohostQuestionAnswered: (questionId: string, sessionId?: string) => void
  /** Put a voice-resolved question back (`cohost.question.restore`, plan 060 D9). */
  streamMetadataDraft: StreamMetadataDraft | null
  streamMetadataValidation: StreamMetadataValidation | null
  goLivePreflight: GoLivePreflight | null
  goLiveConfirmationOpen: boolean
  goLiveConfirmationPending: boolean
  goLivePartialSetup: GoLivePartialSetup | null
  goLiveCaptionsReadiness: GoLiveCaptionsReadiness
  continueGoLiveWithoutCaptions: () => void
  /**
   * What the starting or running session was asked to do (plan 174 S3.1):
   * the explicit Record or Go Live intent, or null when this renderer did
   * not start it. Clears when the session ends.
   */
  sessionStartIntent: SessionStartIntent | null
  /** The stop overran its finalize window: the warning under Force stop (B-16). */
  sessionStopOverrun: boolean
  /**
   * Destinations left out of this Go Live only ("Go live without …", plan
   * 174 S3.4, B-8): every start step sends the saved settings minus these,
   * and nothing writes them back. Cleared when the attempt ends.
   */
  goLiveExcludedTargetIds: readonly string[]
  /** Plan 255 D15: the main scene `session.start` sends, for the SRT ask. */
  goLiveMainScene: Scene | undefined
  /** Plan 224: a talk show room is open; Go Live streams the Show stage. */
  talkShowRoomOpen: boolean
  /** Where a confirmed Go Live is, for the dialog's pending label (B-14). */
  goLivePhase: GoLivePhase | null
  /** Runs the Go Live check again (after a Reconnect), with this attempt's exclusions. */
  recheckGoLive: () => Promise<void>
  // preview + audio
  previewUrl: string | null
  previewLoading: boolean
  previewLiveStatus: PreviewLiveStatus
  previewCameraStatus: PreviewCameraStatus
  /** Issue #1066: the camera's rate has stayed under its own; null otherwise. */
  previewCameraLowFrameRate: CameraLowFrameRate | null
  previewScreenStatus: PreviewScreenStatus
  previewSurfaceStatus: PreviewSurfaceStatus
  nativePreviewSurfaceEnabled: boolean
  previewWindow: PreviewWindowState
  openPreviewWindow: () => Promise<void>
  closePreviewWindow: () => Promise<void>
  setPreviewWindowMode: (mode: PreviewWindowMode) => Promise<void>
  togglePreviewWindow: () => Promise<void>
  setPreviewWindowAlwaysOnTop: (alwaysOnTop: boolean) => Promise<void>
  notesWindow: NotesWindowState
  openNotesWindow: () => Promise<void>
  closeNotesWindow: () => Promise<void>
  setNotesWindowAlwaysOnTop: (alwaysOnTop: boolean) => Promise<void>
  scene: Scene | null
  /** Plan 216 B2: each scene source's picture size, for the stage's box. */
  sourcePictureSizes: SourcePictureSizes
  sceneEditMode: boolean
  selectedSceneSourceId: string | null
  setSceneEditMode: Dispatch<SetStateAction<boolean>>
  setSelectedSceneSourceId: Dispatch<SetStateAction<string | null>>
  audioMeter: AudioMeterResult | null
  audioMeterLoading: boolean
  /** Real OS camera/mic access status (null before the first read). */
  mediaAccess: MediaAccessSnapshot | null
  systemAccessContext: SystemAccessContext
  // ai + jobs
  aiConsent: boolean
  /** Persists across launches (durable preference, not a per-launch answer). */
  setAiConsent: (consent: boolean) => void
  startRequestPending: boolean
  stopRequestPending: boolean
  screenImportPending: boolean
  screenImportPhase: TakeoverImportPhase
  pendingScreenImports: readonly ResourceSelection[]
  streamMetadataSavePending: boolean
  supportBundleExportPending: boolean
  // remote control (Stream Deck et al) — status is pushed by the backend
  // (remote.control.status events), so consumers never poll.
  remoteControl: {
    status: RemoteControlStatus | null
    enable: () => Promise<RemoteControlStatus | null>
    disable: () => Promise<RemoteControlStatus | null>
    regenerate: () => Promise<RemoteControlStatus | null>
    /** Phone remote (LAN): status is pushed (remote.lan.status), never polled. */
    phone: {
      status: RemoteLanStatus | null
      enable: () => Promise<RemoteLanStatus | null>
      disable: () => Promise<RemoteLanStatus | null>
      beginPairing: (address?: string) => Promise<RemoteLanPairing | null>
      cancelPairing: () => Promise<RemoteLanStatus | null>
      revokeDevice: (id: string) => Promise<RemoteLanStatus | null>
      renameDevice: (id: string, name: string) => Promise<RemoteLanStatus | null>
    }
  }
  // settings + capture config
  settings: SettingsState
  setSettings: Dispatch<SetStateAction<SettingsState>>
  captureConfig: CaptureConfig
  requestRemoteMicrophoneMute: (mode: 'mute' | 'unmute' | 'toggle') => Promise<boolean>
  setCaptureConfig: Dispatch<SetStateAction<CaptureConfig>>
  patchLayout: (patch: Partial<LayoutSettings>) => void
  applyLayoutPatch: (patch: Partial<LayoutSettings>) => void
  applyCameraLook: (look: NonNullable<LayoutSettings['cameraLook']>) => void
  /**
   * Plan 258 S5: the camera's background (Studio's Background, the Scene
   * page's section, ⌘K), stored per camera and committed through the same
   * transaction, so every later commit carries it. False with no camera.
   */
  applyCameraBackground: (background: CameraBackground) => Promise<boolean>
  /** Takes the last committed layout change back (plan 174 S3.9, D15); false when there is none. */
  undoLayoutPatch: () => Promise<boolean>
  /** `keepScene`: the Scene page's Layout edits the saved scene on stream (plan 210 D3). */
  /**
   * Plan 231 D2: sets the layout (or a framing field) of the scene on stream.
   * `toOrientation`: the preset only names the orientation, and the scene
   * goes on in its own layout for it (the 16:9 / 9:16 toggle).
   */
  applyCameraPreset: (patch: Partial<LayoutSettings>, options?: { toOrientation?: boolean }) => void
  /**
   * Plan 207 S4: the look chosen in first-run setup, written as state only so
   * the idle scene reload commits it without opening a device. While a
   * backend session runs (the Clips ring during a replay of setup) the look
   * is held here and applied through one transaction when setup closes.
   */
  firstRunLookHold: FirstRunLook | null
  applyFirstRunLook: (look: FirstRunLook) => void
  savedScenes: SavedScene[]
  activeSavedSceneId: string | null
  savedScenePendingId: string | null
  savedSceneModified: boolean
  sceneLibraryError: string | null
  setSceneGesturePending: (pending: boolean) => void
  renameSavedScene: (id: string, name: string) => boolean
  /** Plan 231 D16; off air, the scene on stream switches to the one before it first. */
  deleteSavedScene: (id: string) => Promise<boolean>
  savedSceneWindowApps: Readonly<Record<string, string>>
  savedSceneAppStates: Readonly<Record<string, SceneAppState | undefined>>
  /** Add scene…, Change screen…, the scene lists' order and their ⋯ edits (plan 231 S7). */
  sceneLibraryActions: SceneLibraryActions
  applySavedSceneResult: (
    id: string,
    repaired?: SceneVisual,
    options?: SavedSceneApplyOptions
  ) => Promise<SavedSceneApplyResult>
  applySavedScene: (id: string, repaired?: SceneVisual) => Promise<boolean>
  applyBackgroundSlot: (slotId: string | null) => void
  applyWorkingBackgroundStyle: (patch: Partial<Scene['background']>) => void
  /** Plan 190: put a live background on the scene; null takes it off. */
  applyLiveBackground: (id: LiveBackgroundId | null) => void
  /**
   * Plan 190: how the applied live background is drawn (null with none), for
   * Assets' still-frame reason. It changes only when that summary does.
   */
  liveBackgroundStatus: LiveBackgroundStatusView | null
  /**
   * Plan 231 D4: the scene on stream as the library stores it, with its 16:9
   * and its 9:16 layout. Null only while the library has no such scene. An
   * edit of its 9:16 layout (`sceneLibraryActions.replace` with that layout,
   * the Vertical stream panel) goes live on the vertical stream only.
   */
  sceneOnStream: StoredScene | null
  // The layout a switch is applying, if any: its preset and whether it lands
  // in Freeform (drives the one pending control; plan slice D2, plan 216 A4).
  layoutSwitchPending: LayoutSwitchTarget | null
  /** Issue #1275: what the pending switch is called and what it waits for. */
  sceneSwitchProgress: SceneSwitchProgress | null
  sourceDeviceSwitchPending: LiveSourceDeviceSwitchPending | null
  sourceSelectionState: LiveSourceSelectionState
  sourceSwitchReason: (kind: LiveSourceDeviceSwitchPending) => string | null
  allowCaptureNone: boolean
  retrySourceStatus: () => Promise<void>
  switchSourceDeviceLive: (
    sourceKind: LiveSourceDeviceSwitchPending,
    sources: SourceSelection
  ) => Promise<void>
  patchVideo: (patch: Partial<VideoSettings>) => void
  applyVideoPreset: (preset: VideoPreset, options?: { kind?: 'recording' | 'streaming' }) => void
  /** What this computer measured; undefined until the backend answered. */
  performanceCheck: PerformanceCheckState | undefined
  /** Windows raw-path encoder choice; null until the backend answers. */
  encoderPreference: EncoderPreferenceState | null
  setEncoderPreference: (preference: WindowsH264EncoderPreference) => Promise<void>
  /** Issue #1066: reads or saves a camera's low-light compensation. */
  requestCameraLowLight: CameraLowLightRequest
  performanceCheckProgress: PerformanceCheckProgress | null
  runPerformanceCheck: () => Promise<void>
  patchStreamingTarget: (targetId: string, patch: Partial<StreamTargetSettings>) => void
  /**
   * The Go Live dialog's fixes: leave a destination out of this livestream
   * (`exclude`, never saved), bring it back (`include`), or switch it to its
   * stream key (`manual-rtmp`, which is saved).
   */
  resolveGoLiveBlocker: (
    targetId: string,
    resolution: 'exclude' | 'include' | 'manual-rtmp'
  ) => Promise<void>
  // Resolves true only when the key was actually stored (lets the UI clear
  // the typed draft without ever losing an unsaved key).
  saveManualStreamKey: (targetId: string, streamKey: string) => Promise<boolean>
  restorePreviousStreamKey: (targetId: string) => Promise<void>
  patchStreamMetadataDraft: (patch: Partial<StreamMetadataDraft>) => void
  patchStreamTargetMetadataDraft: (
    platform: StreamMetadataDraft['targetOverrides'][number]['platform'],
    patch: Partial<StreamMetadataDraft['targetOverrides'][number]>
  ) => void
  // notices
  lastError: string | null
  runtimeInfo: RuntimeInfo | null
  // actions
  /** `fresh` is for an explicit user Refresh: it never joins older in-flight work. */
  refreshBackend: (options?: { fresh?: boolean }) => Promise<void>
  /**
   * Sources' Refresh (plan 174 C-32): media access and `devices.list` only.
   * Never joins a read that started before the click.
   */
  refreshDevices: () => Promise<void>
  loadMoreSessions: () => Promise<void>
  loadSessionDetails: (sessionId: string) => Promise<void>
  /**
   * Starts a platform sign-in in the browser and resolves its link, or null
   * when it never got there. A caller that shows the browser step itself
   * (the destination card, plan 174 S3.5a) passes `showsBrowserStep` and the
   * toast stays quiet.
   */
  connectPlatformAccount: (
    platform: PlatformAccount['platform'],
    options?: PlatformConnectOptions,
    flow?: { showsBrowserStep?: boolean }
  ) => Promise<string | null>
  disconnectPlatformAccount: (platform: PlatformAccount['platform']) => Promise<void>
  refreshYouTubeChannels: (accountId?: string) => Promise<void>
  selectYouTubeChannel: (channelId: string, accountId?: string) => Promise<void>
  searchTwitchCategories: (query: string) => Promise<void>
  searchKickCategories: (query: string) => Promise<void>
  /** Read X's live categories; `refresh` asks X again instead of the session's copy. */
  loadXLiveCategories: (refresh?: boolean) => Promise<void>
  /** Live on X: change the broadcast's title or category while it runs; X's answer. */
  updateXBroadcast: (params: XUpdateBroadcastParams) => Promise<XBroadcastUpdated>
  refreshXNativeCapability: (accountId?: string) => Promise<void>
  authorizeXLive: () => Promise<void>
  saveStreamMetadataDraft: () => Promise<void>
  cancelGoLiveConfirmation: () => void
  /** `goLiveAnyway`: the streamer chose "Go live anyway" for an SRT Camera
   * with no signal (plan 255 D15). */
  confirmGoLive: (goLiveAnyway?: boolean) => Promise<void>
  continueGoLiveWithReadyDestinations: (goLiveAnyway?: boolean) => Promise<void>
  /** Why the last Record / Go Live was refused; null once the user starts
   * again or dismisses it. Rendered next to the Record control (B0). */
  sessionStartFailure: SessionStartFailure | null
  dismissSessionStartFailure: () => void
  /** A mid-session failure or degraded recording condition. It stays beside
   * the transport controls until dismissed or the next session starts. */
  sessionRuntimeNotice: SessionRuntimeNotice | null
  dismissSessionRuntimeNotice: () => void
  /** Re-run the exact start that failed (same streaming override). */
  retrySessionStart: () => void
  importScreenImages: () => Promise<void>
  importDroppedScreenImages: (files: File[]) => Promise<void>
  renameScreen: (screenId: string, name: string) => Promise<void>
  deleteScreen: (screenId: string) => Promise<void>
  reorderScreen: (screenId: string, targetIndex: number) => Promise<void>
  activateScreen: (screenId: string) => Promise<boolean>
  clearActiveScreen: () => Promise<boolean>
  refreshPreview: () => Promise<void>
  reloadSceneFromCaptureConfig: () => Promise<void>
  resetSceneSource: (sourceId?: string) => Promise<void>
  nudgeSceneSource: (
    sourceId: string,
    directionX: number,
    directionY: number,
    large?: boolean
  ) => Promise<void>
  setSceneSourceTransform: (
    sourceId: string,
    patch: SceneTransformPatch
  ) => Promise<TransformCommitResult>
  /** Live drag drafts for the Scene canvas (plan 058); refused while a session runs. */
  setSceneEditorDraft: (params: SceneEditorDraftParams) => Promise<SceneEditorDraftAck>
  clearSceneEditorDraft: () => Promise<SceneEditorDraftAck>
  setSceneSourceVisible: (sourceId: string, visible: boolean) => Promise<void>
  handleSystemPermission: (pane: SystemPermissionPane) => Promise<void>
  openSystemPermissionSettings: (pane: SystemPermissionPane) => Promise<void>
  revealPermissionTarget: () => Promise<void>
  scheduleHardwareAccelerationRetry: () => Promise<void>
  exportSupportBundle: () => Promise<void>
  syncNativePreviewSurfaceBounds: (
    bounds: PreviewSurfaceBounds,
    generation?: number
  ) => Promise<void>
  sampleAudioMeter: () => Promise<boolean>
  /**
   * Instant record (P5): keep the selected CoreAudio microphone open while
   * Studio is visible so `session.start` takes it warm. Never load-bearing.
   * Plan 260 S1.3a: it is also the idle meter's only feed; `meterOnly`
   * (Keep microphone ready off) opens it for the meter and Record opens the
   * device fresh.
   */
  armWarmMicrophone: (options?: { meterOnly?: boolean }) => Promise<WarmMicrophoneStatus | null>
  disarmWarmMicrophone: () => Promise<WarmMicrophoneStatus | null>
  warmMicrophone: WarmMicrophoneStatus | null
  /** A start in the saved output mode: the smoke harness's hook, nothing in the app. */
  startSession: () => Promise<boolean>
  /**
   * The Studio transport's two starts, which ⌘K, the hotkeys and the remotes
   * share (plan 174 S2.2 D3, S3.1 B-3). Record starts a local take; Go Live
   * opens the Go Live dialog, and records too only when the Output page's
   * "Save local recording" is on. Neither writes the saved output mode. A
   * start that cannot run says why and resolves false; one that only opened
   * the dialog resolves false too.
   */
  roomScreenPrivacy?: TalkShowRoomSnapshot['screenPrivacy']
  screenPrivacy: import('@/lib/backend').ScreenPrivacy
  hideScreen: ReturnType<typeof useScreenPrivacy>['hideScreen']
  showScreen: ReturnType<typeof useScreenPrivacy>['showScreen']
  toggleScreenHidden: ReturnType<typeof useScreenPrivacy>['toggleScreenHidden']
  startRecording: () => Promise<boolean>
  startLivestream: () => Promise<boolean>
  stopSession: () => Promise<boolean>
  /**
   * Every stop path goes through here (plan 174 S0.1, D2). A recording stops
   * at once; a livestream asks first (the End livestream dialog the shell
   * hosts), or arms a global hotkey for a second press. Resolves true only
   * when the session stopped on this call.
   */
  requestStopSession: (origin: SessionStopOrigin) => Promise<boolean>
  /** Arms the record start/stop latency clock at the moment of a user click. */
  noteRecordClick: (kind: RecordLatencyKind, origin?: RecordLatencyOrigin) => void
  remuxSession: (sessionId: string) => Promise<void>
  ensureSessionPoster: (sessionId: string) => Promise<boolean>
  renameSession: (sessionId: string, title: string) => Promise<void>
  deleteSessions: (targets: SessionSummary[]) => Promise<void>
  /** Resolves with the copy's id, so Library can focus its row. */
  duplicateSession: (sessionId: string) => Promise<string | null>
  /** Resolves with the imported recording's id, or null when nothing was picked. */
  importRecording: () => Promise<string | null>
  startNoiseCleanup: (sessionId: string) => Promise<NoiseCleanupJob>
  cancelNoiseCleanup: (jobId: string) => Promise<NoiseCleanupJob>
  sessionStorageTotals: SessionStorageTotals | null
  /** Mark the current moment for a clip (plan 068 D6). The `clip.marked`
   * event, not the reply, carries the toast so every source reads the same.
   * Plan 199: `seconds` is 30 or 60; none is today's 30-second clip. */
  markClip: (seconds?: ClipLength) => Promise<ClipMarkedEvent | null>
  assessRecording: (path: string) => Promise<FileAssessment>
  repairRecording: (path: string) => Promise<GateStatus>
  restoreRecording: (path: string) => Promise<boolean>
  // derived
  outputEnabled: boolean
  streamReady: boolean
  isSessionActive: boolean
  /** The running session's word on a scene edit (plan 215 D1), from
   * `recording.status.acceptsLiveSceneEdits`: true on every compositor
   * path, false on the legacy FFmpeg graph (a fixed picture), null while it
   * has not said (nothing runs, a start still pending, an older backend).
   * Read it only while `isSessionActive`: a replay-only Clips ring reports
   * its own word, but the page never locks for a ring and the backend
   * never refuses an idle edit for one. */
  acceptsLiveSceneEdits: boolean | null
  /** A recording, livestream or Clips ring has a running audio bus (plan 201). */
  audioBusActive: boolean
  /** Whether the active session mixes system audio, from `recording.status`
   * `mixSources` (plan 069); null until the backend reports it. */
  systemAudioConfirmed: boolean | null
  /** The session still opens the System audio it started with (`systemAudioJoining`). */
  systemAudioJoining: boolean
  /** The newest system-audio health issue for the active session. */
  systemAudioIssue: SystemAudioIssue | null
  startBlockedReason: string | null
  canStart: boolean
  canStop: boolean
  /**
   * Why each transport button is off right now (plan 174 S3.1, B-9): the
   * one function behind both, asked for the record intent and the Go Live
   * intent. Null when that start can run.
   */
  recordBlockedReason: string | null
  liveStreamBlockedReason: string | null
  /** The reason the Session section shows while nothing runs: Record's first, else Go Live's. */
  visibleStartBlockedReason: string | null
  selectedCaptureDevice?: Device
  selectedCamera?: Device
  selectedMicrophone?: Device
  meterLevel: number
  canSampleAudio: boolean
}

/** What the Output page and the status bar show and do for the clip ring
 * (plan 181, the owner's redesign). */
export interface ReplayBufferControls {
  state: ReplayStateEvent
  /** The ring is wanted right now. The backend's `state` says what is. */
  armed: boolean
  /**
   * The backend refused the default start on this computer (a software
   * encoder path): the switch stays off and the Output page says why, until
   * the user turns it on themselves.
   */
  blockedReason: string | null
  /**
   * Why the ring is waiting rather than starting (plan 203 S2, plan 207 S2):
   * a grant macOS has not asked for yet, or a screen the layout shows that
   * nobody has chosen. The Output page's Clips row says it; never a toast.
   */
  waitReason?: string | null
  /** The one switch (Output → Clips → Keep the last seconds). */
  setEnabled: (enabled: boolean) => void
}

const REPLAY_STATE_OFF: ReplayStateEvent = { state: 'off', seconds: 30, bufferedSeconds: 0 }

/** The backend's idle after a buffer-only stop, bounded (the stop's own reply
 * may still say stopping). */
async function waitForRecordingIdle(
  recordingRef: { current: { state: string } },
  timeoutMs: number
): Promise<void> {
  const deadline = Date.now() + timeoutMs
  while (recordingRef.current.state !== 'idle' && Date.now() < deadline) {
    await new Promise((resolveWait) => setTimeout(resolveWait, 50))
  }
}
/** `session.start`'s code for a default ring start the backend keeps off a
 * software encoder path (mirrors `replay_buffer::SOFTWARE_ENCODER_REFUSAL_CODE`). */
const REPLAY_SOFTWARE_ENCODER_REFUSAL = 'replay-software-encoder'
/** `session.start`'s code for a default ring start whose scene camera has no
 * frame yet (mirrors `replay_buffer::SOURCES_NOT_READY_CODE`). */
const REPLAY_SOURCES_NOT_READY = 'replay-sources-not-ready'

export type StudioCoreContextValue = Omit<
  StudioContextValue,
  | 'captureRecoveryRetryPending'
  | 'captureRecoveryStatus'
  | 'diagnosticStats'
  | 'healthEvents'
  | 'liveChatSnapshot'
  | 'logs'
  | 'previewCameraStatus'
  | 'previewCameraLowFrameRate'
  | 'previewLiveStatus'
  | 'previewScreenStatus'
  | 'streamHealth'
  | 'retryCaptureRecovery'
  | 'previewSurfaceStatus'
  | 'audioMeter'
  | 'audioMeterLoading'
  | 'meterLevel'
  | 'recording'
>

export type StudioRecordingStateContextValue = {
  /** `streamUrl` tells a record+stream session (Go Live) from a recording:
   * the backend reports both as `recording` (plan 095 S5). `startedAt` feeds
   * the shell's clocks (the status bar, the sidebar's Studio row; plan 174
   * S1.3, D8) and changes only when a session starts. */
  recording: Pick<RecordingStatus, 'state' | 'sessionId' | 'streamUrl' | 'startedAt' | 'replayOnly'>
}

export type StudioRecordingContextValue = Pick<StudioContextValue, 'recording'>

export type StudioPreviewContextValue = Pick<
  StudioContextValue,
  'previewLiveStatus' | 'previewCameraStatus' | 'previewCameraLowFrameRate' | 'previewScreenStatus'
>

type RecordLatencyState = {
  start: RecordLatencySample | null
  stop: RecordLatencySample | null
}

interface StudioDiagnosticsContextValue {
  captureRecoveryStatus: CaptureRecoveryStatus
  captureRecoveryRetryPending: boolean
  diagnosticStats: DiagnosticStats
  /**
   * Which stages dropped frames within the last few seconds (#981), read
   * from the growth of the diagnostics' session totals. One window for every
   * surface, so the Studio, Go Live and Health cannot disagree.
   */
  recentStreamDrops: RecentStreamDrops
  /** Latest renderer-measured Record/Stop click latency samples. */
  recordLatency: RecordLatencyState
  healthEvents: HealthEvent[]
  logs: BackendLogEvent[]
  streamHealth: StreamHealth | null
  previewSurfaceStatus: PreviewSurfaceStatus
  retryCaptureRecovery: () => Promise<void>
  /** The stream watchdog's open alerts (plan 223): the backend's list, as sent. */
  watchdogAlerts: WatchdogAlert[]
  /** A card's buttons: the fix, Got it, Snooze (plan 223 A5). */
  watchdogAct: (action: WatchdogAction) => void
  /** The backend socket, for the Destinations page's Watchdog section (its own RPCs, lazily). */
  client: BackendClient | null
}

export type WatchdogAction =
  | { kind: 'fix'; alert: WatchdogAlert; fix: WatchdogAlertFix }
  | { kind: 'acknowledge'; alert: WatchdogAlert }
  | { kind: 'snooze'; alert: WatchdogAlert; scope: 'ten-minutes' | 'stream' }

interface StudioChatContextValue {
  liveChatSnapshot: LiveChatSnapshot
  /** Chat messages since the Stream Manager last showed (plan 213 B1): the Studio's Chat row. */
  chatNewCount: number
  /** Latest `cohost.state`; null until the engine reports for the first time. */
  cohostState: CohostState | null
}

interface StudioAudioContextValue {
  audioMeter: AudioMeterResult | null
  audioMeterLoading: boolean
  meterLevel: number
}

/**
 * Banners (plan 186): the one set, backend-owned. Its own context, so a show,
 * a hide or a move publishes nothing to core consumers. Assets manages them,
 * the Scene page places them, and the Stream Manager relay and the remotes
 * show and hide them through these same actions. A refusal is a warning toast
 * with the backend's sentence; the actions resolve false (or null) after any
 * failure, which has already said so.
 */
export type StudioBannersContextValue = {
  /** Assets order, which is also the drawing order: later is on top. */
  banners: Banner[]
  /** `banners.list` has answered once: "No banners yet" waits for it. */
  bannersLoaded: boolean
  /** Videorc is reconnecting: every banner action waits for it. */
  bannersOffline: boolean
  bannerImportPhase: BannerImportPhase
  /** Which import is running while the phase is not idle (plan 232). */
  bannerImportKind: BannerImportKind
  /** Where each showing HTML overlay stands (plan 232): loading, live, or why not. */
  htmlOverlayStatuses: readonly HtmlOverlayStatus[]
  /** The banner the Scene page selects (Assets → Place on Scene); null when none, or deleted. */
  selectedBannerId: string | null
  selectBanner: (id: string | null) => void
  /** Assets → Import image…: the picker, then `banners.importImage`, which shows the new banner
   * (plan 205 D3) unless four already show or a running session can't take one: then it
   * arrives hidden (with four showing, the Scene list's limit reason says why).
   * `'html'` is Import HTML… (plan 232): an `.html` file or a folder with `index.html`. */
  importBanner: (kind?: BannerImportKind) => Promise<void>
  updateBanner: (id: string, patch: Omit<BannerUpdateParams, 'id'>) => Promise<Banner | null>
  /** Every banner id in the new Assets order (`bannerOrderAfterMove`). */
  reorderBanners: (ids: string[]) => Promise<boolean>
  deleteBanner: (id: string) => Promise<boolean>
  showBanner: (id: string) => Promise<boolean>
  /** No id hides every banner. */
  hideBanner: (id?: string) => Promise<boolean>
  toggleBanner: (id: string) => Promise<boolean>
}

/** The live caption lines from `captions.update` (plan 191). */
export type StudioCaptionsContextValue = {
  captionLines: CaptionsUpdate[]
}

/** The takeover list before it loads: one stable empty array. */
const NO_SCREENS: StreamScreen[] = []
/** The banner list before it loads: one stable empty array. */
const NO_BANNERS: Banner[] = []
/** No HTML overlay shows (plan 232): one stable empty array. */
const NO_HTML_OVERLAY_STATUSES: readonly HtmlOverlayStatus[] = []
/** What a failed takeover Show names, offline or busy (plan 195 S4). */
const SHOW_TAKEOVER: UserErrorContext = { action: 'show', object: 'the takeover' }
/** What a failed takeover Take off names, offline or busy (plan 195 S4). */
const TAKE_OFF_TAKEOVER: UserErrorContext = { action: 'take off', object: 'the takeover' }

const StudioContext = createContext<StudioCoreContextValue | null>(null)
const StudioRecordingStateContext = createContext<StudioRecordingStateContextValue | null>(null)
// Plan 181: the ring reports once a second while it is on. Its own context
// keeps that tick away from the core value and the shell; only the Studio
// row, the status bar chip and the palette item subscribe.
const StudioReplayContext = createContext<ReplayBufferControls | null>(null)
const StudioRecordingContext = createContext<StudioRecordingContextValue | null>(null)
const StudioPreviewContext = createContext<StudioPreviewContextValue | null>(null)
const StudioDiagnosticsContext = createContext<StudioDiagnosticsContextValue | null>(null)
const StudioChatContext = createContext<StudioChatContextValue | null>(null)
const StudioAudioContext = createContext<StudioAudioContextValue | null>(null)
const StudioBannersContext = createContext<StudioBannersContextValue | null>(null)
// Plan 191: a streaming caption partial lands several times a second while
// anyone speaks. Its own context keeps it out of core and the shell; only the
// Captions page and its preview subscribe.
const StudioCaptionsContext = createContext<StudioCaptionsContextValue | null>(null)

/**
 * Videorc Cloud (plan 184): the backend's whole `CloudStatus`, plus the three
 * things the renderer can ask of it. Its own context because the status
 * changes every couple of seconds during a cloud show, and nothing else
 * should re-render for it.
 */
export interface StudioCloudContextValue {
  /** Null until the backend answers (an older backend never does). */
  cloudStatus: CloudStatus | null
  setCloudSettings: (patch: CloudSettingsPatch) => Promise<void>
  refreshCloudAllowance: () => Promise<void>
  endCloudShow: () => Promise<void>
  /**
   * The Resume notice (plan 184 C5b): feed the show that is live again. No
   * dialog, no preflight, no metadata update and nothing set up on a
   * platform; the runner keeps the legs it holds. Resolves like a start.
   */
  resumeCloudShow: () => Promise<boolean>
  /**
   * Test cloud (plan 184 C6b): 10 seconds of test video to a runner, with no
   * platforms. The backend runs it on its own and reports through
   * `cloud.state` (`CloudStatus.test`); this only starts it.
   */
  runCloudTest: (outputs: CloudTestOutput[]) => Promise<void>
  /**
   * Plan 224: the talk show's room from the renderer's side (C-G4): the
   * LiveKit connection and its tracks, and every move the Guests tab and the
   * Show stage make. Idle outside a room.
   */
  talkShow: TalkShowContextValue
}

const NO_CLOUD: StudioCloudContextValue = {
  cloudStatus: null,
  setCloudSettings: async () => {},
  refreshCloudAllowance: async () => {},
  endCloudShow: async () => {},
  resumeCloudShow: async () => false,
  runCloudTest: async () => {},
  talkShow: NO_TALK_SHOW
}

/** Which start RPC a session start sends (plan 184 C5b). */
type SessionStartRpc = 'session.start' | 'cloud.show.resume'

const StudioCloudContext = createContext<StudioCloudContextValue | null>(null)

interface StudioShellContextValue {
  wsStatus: WsStatus
  backendConnected: boolean
  recordingState: RecordingStatus['state']
  runtimeInfo: RuntimeInfo | null
  entitlementTier: EntitlementsSnapshot['tier'] | null
  /** Chat or Buddy waits on the Videorc sign-in (plan 215 A5): the sidebar's account dot. */
  accountNeedsSignIn: boolean
  /** Plan 185 T4: `max` names the account Max; absent for every other plan. */
  entitlementPlan: EntitlementsSnapshot['plan'] | null
  previewWindowOpen: boolean
  togglePreviewWindow: () => Promise<void>
  notesWindowOpen: boolean
  openNotesWindow: () => Promise<void>
  closeNotesWindow: () => Promise<void>
  commentsWindowOpen: boolean
  openCommentsWindow: () => Promise<void>
  closeCommentsWindow: () => Promise<void>
  toggleCommentsWindow: () => Promise<void>
  toggleCaptionsWindow: () => Promise<void>
  /** The End livestream question waiting for an answer, if any (plan 174 S0.1). */
  stopConfirmation: SessionStopConfirmation | null
  confirmStopSession: () => void
  /** Plan 243: the question's "Continue on another device" answer. */
  handOffStopSession: () => void
  cancelStopSession: () => void
  /** First-run setup replaces the workspace (plan 203 S5): preview and global keys wait. */
  firstRunSetupOpen: boolean
  setFirstRunSetupOpen: (open: boolean) => void
}

const StudioShellContext = createContext<StudioShellContextValue | null>(null)

const idleCaptureRecoveryStatus = (): CaptureRecoveryStatus => ({
  revision: 0,
  phase: 'idle',
  retryable: false,
  attempts: 0
})

const idleDiagnosticStats = (): DiagnosticStats => ({
  skippedFrames: 0,
  droppedFrames: 0,
  encoderBridgeQueueDepth: 0,
  encoderBridgeOutputQueueHighWaterFrames: 0,
  encoderBridgeOutputQueueOldestFrameAgeMs: undefined,
  encoderBridgeOutputQueueOldestFrameAgeHighWaterMs: undefined,
  encoderBridgeOutputLastProgressAgeMs: undefined,
  encoderBridgeOutputQueueCapacityPressureEvents: 0,
  encoderBridgeOutputPressureRecoveryEvents: 0,
  encoderBridgeOutputQueueDroppedFrames: 0,
  encoderBridgeOutputPreEncodeSkippedFrames: 0,
  encoderBridgeVideoToolboxPendingEncodeFrames: 0,
  encoderBridgeVideoToolboxPendingFifoFrames: 0,
  encoderBridgeEncodedAccessUnitDroppedFrames: 0,
  encoderBridgeDroppedFrames: 0,
  encoderBridgeRecordingDroppedFrames: 0,
  encoderBridgeStreamDroppedFrames: 0,
  encoderBridgeRecordingEncoderSpeed: undefined,
  encoderBridgeStreamEncoderSpeed: undefined,
  encoderBridgeRepeatedFrames: 0,
  encoderBridgeRepeatedFrameBursts: 0,
  encoderBridgeMaxRepeatedFrameRun: 0,
  encoderBridgeSyntheticFrames: 0,
  encoderBridgeSourceAgeP95Ms: undefined,
  encoderBridgeRepeatedFrameAgeP95Ms: undefined,
  encoderBridgeRepeatedFrameAgeMaxMs: undefined,
  encoderBridgeMetalTargetFrames: 0,
  encoderBridgeRawVideoCopiedFrames: 0,
  encoderBridgeRecordingRawVideoCopiedFrames: 0,
  encoderBridgeStreamRawVideoCopiedFrames: 0,
  encoderBridgeMetalTargetCopiedFrames: 0,
  encoderBridgeMetalTargetHandleFrames: 0,
  encoderBridgeZeroCopyFrames: 0,
  encoderBridgeVideoToolboxProbeFrames: 0,
  encoderBridgeVideoToolboxProbeBytes: 0,
  encoderBridgeVideoToolboxProbeErrors: 0,
  encoderBridgeVideoToolboxOutputFrames: 0,
  encoderBridgeVideoToolboxOutputBytes: 0,
  encoderBridgeVideoToolboxOutputEncodeMs: undefined,
  recordingOutputWidth: undefined,
  recordingOutputHeight: undefined,
  recordingOutputFps: undefined,
  recordingOutputBitrateKbps: undefined,
  streamOutputWidth: undefined,
  streamOutputHeight: undefined,
  streamOutputFps: undefined,
  streamOutputBitrateKbps: undefined,
  encoderBridgeActiveVideoToolboxOutputEncoders: 0,
  encoderBridgeRecordingVideoToolboxOutputFrames: 0,
  encoderBridgeRecordingVideoToolboxOutputBytes: 0,
  encoderBridgeStreamVideoToolboxOutputFrames: 0,
  encoderBridgeStreamVideoToolboxOutputBytes: 0,
  encoderBridgeSeparateOutputEncodersActive: false,
  encoderBridgeCompositorWaitP95Ms: undefined,
  encoderBridgeVideoToolboxSubmitP95Ms: undefined,
  encoderBridgeVideoToolboxFifoWriteP95Ms: undefined,
  encoderBridgeVideoToolboxFifoEnqueueP95Ms: undefined,
  encoderBridgeVideoToolboxFifoEnqueueMaxMs: undefined,
  encoderBridgeWriterLoopP95Ms: undefined,
  encoderBridgeWriterSleepP95Ms: undefined,
  encoderBridgeWriterActiveP95Ms: undefined,
  encoderBridgeDeadlineLagP95Ms: undefined,
  encoderBridgeDeadlineLagMaxMs: undefined,
  encoderBridgeLateDeadlineTicks: 0,
  encoderBridgeScheduleSkippedMs: 0,
  encoderBridgeRecordingInputFps: undefined,
  encoderBridgeStreamInputFps: undefined,
  encoderBridgeRecordingQueueDepth: 0,
  encoderBridgeRecordingQueueOldestFrameAgeMs: undefined,
  encoderBridgeRecordingQueueCapacityPressureEvents: 0,
  encoderBridgeRecordingQueueDroppedFrames: 0,
  encoderBridgeStreamQueueDepth: 0,
  encoderBridgeStreamQueueOldestFrameAgeMs: undefined,
  encoderBridgeStreamQueueCapacityPressureEvents: 0,
  encoderBridgeStreamQueueDroppedFrames: 0,
  encoderBridgeRecordingWriterLoopP95Ms: undefined,
  encoderBridgeStreamWriterLoopP95Ms: undefined,
  encoderBridgeRecordingWriterActiveP95Ms: undefined,
  encoderBridgeStreamWriterActiveP95Ms: undefined,
  encoderBridgeRecordingVideoToolboxFifoEnqueueP95Ms: undefined,
  encoderBridgeStreamVideoToolboxFifoEnqueueP95Ms: undefined,
  encoderBridgeRecordingVideoToolboxFifoEnqueueMaxMs: undefined,
  encoderBridgeStreamVideoToolboxFifoEnqueueMaxMs: undefined,
  compositorCpuFrames: 0,
  compositorCpuFallbackFrames: 0,
  compositorTicks: 0,
  compositorTickSkipped: 0,
  encoderBridgeFreshFrames: 0,
  encoderBridgeMfSubmittedFrames: 0,
  encoderBridgeMfInputCreditTimeouts: 0,
  encoderBridgeMfInputCreditWaitP95Ms: undefined,
  websocketTransport: {
    reliableResponseQueue: {
      currentDepth: 0,
      maxDepth: 0,
      oldestAgeMs: undefined,
      coalescedCount: 0,
      evictedOrDroppedCount: 0
    },
    incomingCommandQueue: {
      currentDepth: 0,
      maxDepth: 0,
      oldestAgeMs: undefined,
      coalescedCount: 0,
      evictedOrDroppedCount: 0
    },
    coalescedTelemetryQueue: {
      currentDepth: 0,
      maxDepth: 0,
      oldestAgeMs: undefined,
      coalescedCount: 0,
      evictedOrDroppedCount: 0
    },
    commandLanes: {},
    slowPressureDisconnectCount: 0
  },
  compositorSourceIosurfaceImportFrames: 0,
  compositorSourceCvpixelbufferImportFrames: 0,
  compositorSourceByteUploadFrames: 0,
  compositorSourceCaptureTextureReuses: 0,
  compositorCameraSourceCaptureTextureReuses: 0,
  compositorScreenSourceCaptureTextureReuses: 0,
  compositorSourceTextureCacheFlushes: 0,
  compositorSourceImportFailures: 0,
  compositorCameraSourceIosurfaceImportFrames: 0,
  compositorCameraSourceCvpixelbufferImportFrames: 0,
  compositorCameraSourceByteUploadFrames: 0,
  compositorCameraSourceImportFailures: 0,
  compositorScreenSourceIosurfaceImportFrames: 0,
  compositorScreenSourceCvpixelbufferImportFrames: 0,
  compositorScreenSourceByteUploadFrames: 0,
  compositorScreenSourceImportFailures: 0,
  previewImagePollCounts: {
    cameraPng: 0,
    screenPng: 0,
    productionPng: 0,
    cameraBmp: 0,
    screenBmp: 0,
    liveJpeg: 0,
    liveMjpeg: 0
  },
  recordingAtRisk: false,
  recordingRiskReasons: [],
  recordingProtected: false,
  recordingStartupBarrierState: undefined,
  recordingStartupBarrierWaitMs: undefined,
  recordingStartupBarrierTimeoutReason: undefined,
  firstSourceFrameMs: undefined,
  firstFullResolutionCompositorFrameMs: undefined,
  firstEncodedFrameMs: undefined,
  previewTransport: 'unavailable',
  previewSourceFps: {},
  previewSurfaceBacking: 'none',
  previewFramePollingSuppressed: false,
  previewSourcePixelsPresent: false,
  compositorPreviewSurfaceLockContentions: 0,
  compositorStatusLockContentions: 0,
  compositorCameraSourceTryLockMisses: 0,
  compositorScreenSourceTryLockMisses: 0,
  compositorCameraSourceBlockingRefreshes: 0,
  compositorScreenSourceBlockingRefreshes: 0,
  compositorCameraSourceFreshServes: 0,
  compositorCameraSourceHeldServes: 0,
  compositorCameraSourceServedAgeMaxMs: 0,
  compositorScreenSourceFreshServes: 0,
  compositorScreenSourceHeldServes: 0,
  compositorScreenSourceServedAgeMaxMs: 0,
  previewRepeatedFrames: 0,
  previewSurfaceResizeCount: 0,
  previewDroppedFrames: 0,
  previewCameraDroppedFrames: 0,
  previewCameraCaptureCallbackCount: 0,
  previewCameraDidDropCallbackCount: 0,
  previewCameraFrameStorePublications: 0,
  previewCameraDropReasons: {
    frameWasLate: 0,
    outOfBuffers: 0,
    discontinuity: 0,
    unknown: 0
  },
  previewCameraSurfaceBacking: {
    liveCount: 0,
    peakCount: 0,
    estimatedBytes: 0,
    peakEstimatedBytes: 0
  },
  previewCameraCapabilityFormats: [],
  previewCameraFrameBytes: 0,
  previewScreenDroppedFrames: 0,
  previewScreenCaptureCallbackCount: 0,
  previewScreenFrameStorePublications: 0,
  previewScreenFrameStatuses: {
    complete: 0,
    idle: 0,
    blank: 0,
    suspended: 0,
    started: 0,
    stopped: 0,
    unknown: 0
  },
  previewScreenSurfaceBacking: {
    liveCount: 0,
    peakCount: 0,
    estimatedBytes: 0,
    peakEstimatedBytes: 0
  },
  previewScreenFrameBytes: 0,
  previewScreenCaptureQueueDepth: 0,
  previewSourceFrameBufferCount: 0,
  previewSourceFrameBytes: 0,
  previewSourceFrameDroppedFrames: 0,
  micDroppedFrames: 0,
  deviceDisconnected: false,
  activeFfmpegProcesses: 0,
  activeFfprobeProcesses: 0,
  ffmpegCaptureActive: false,
  ffmpegFinalizingActive: false,
  ffmpegMaintenanceRunning: false,
  ffmpegMaintenanceCancelRequested: false,
  duplicateCaptureSources: [],
  sourceRegistry: { entries: [] },
  bottleneck: 'none',
  updatedAt: new Date().toISOString()
})

const idlePreviewSurfaceStatus = (): PreviewSurfaceStatus => ({
  state: 'unavailable',
  source: 'synthetic',
  transport: 'unavailable',
  backing: 'none',
  targetFps: 60,
  width: 0,
  height: 0,
  framesRendered: 0,
  droppedFrames: 0,
  framePollingSuppressed: false,
  sourcePixelsPresent: false,
  pendingHostCommandCount: 0,
  updatedAt: new Date().toISOString(),
  message: "Native preview surface isn't running."
})

const isPreviewSurfaceTransport = (transport: PreviewLiveStatus['transport']): boolean =>
  transport === 'native-surface' || transport === 'electron-proof-surface'

type LiveSourceDeviceSwitchPending = 'capture' | 'camera' | 'microphone'

const idlePreviewCameraStatus = (): PreviewCameraStatus => ({
  state: 'device-missing',
  targetFps: 0,
  framesCaptured: 0,
  droppedFrames: 0,
  updatedAt: new Date().toISOString(),
  message: "Native camera preview isn't running."
})

const idlePreviewScreenStatus = (): PreviewScreenStatus => ({
  state: 'source-missing',
  targetFps: 0,
  framesCaptured: 0,
  droppedFrames: 0,
  includeCursor: true,
  excludeCurrentProcessWindows: true,
  updatedAt: new Date().toISOString(),
  message: "Native screen preview isn't running."
})

function selectedPreviewScreenDevice(
  sources: SourceSelection,
  devices: Device[]
): Device | undefined {
  const sourceId = sources.windowId ?? sources.screenId
  return sourceId ? devices.find((device) => device.id === sourceId) : undefined
}

function selectedPreviewScreenBlockedStatus(
  sources: SourceSelection,
  devices: Device[]
): PreviewScreenStatus | null {
  if (devices.length === 0) {
    return null
  }
  const sourceId = sources.windowId ?? sources.screenId
  if (!sourceId) {
    return null
  }

  const selectedDevice = selectedPreviewScreenDevice(sources, devices)
  const screenPermissionRequired = devices.some(
    (device) =>
      (device.kind === 'screen' || device.kind === 'window') &&
      device.status === 'permission-required'
  )
  const sourceKind = sources.windowId ? 'window' : 'screen'
  const base = {
    sourceId,
    sourceKind,
    targetFps: 0,
    framesCaptured: 0,
    droppedFrames: 0,
    includeCursor: true,
    excludeCurrentProcessWindows: false,
    updatedAt: new Date().toISOString()
  } satisfies Omit<PreviewScreenStatus, 'state' | 'message'>

  if (
    (sourceKind === 'screen' && !isPreviewFeedableScreenSourceId(sourceId)) ||
    (sourceKind === 'window' && !isPreviewFeedableWindowSourceId(sourceId))
  ) {
    return {
      ...base,
      state: 'source-missing',
      message: 'Preview requires a display, app window, or desktop-portal source.'
    }
  }

  if (
    selectedDevice?.status === 'permission-required' ||
    (!selectedDevice && screenPermissionRequired)
  ) {
    return {
      ...base,
      state: 'permission-needed',
      message: 'Screen Recording permission is required before this source can preview.'
    }
  }

  if (selectedDevice && selectedDevice.status !== 'available') {
    return {
      ...base,
      state: 'source-missing',
      message: selectedDevice.detail ?? "The screen source you chose isn't available."
    }
  }

  if (!selectedDevice) {
    return {
      ...base,
      state: 'source-missing',
      message: "The screen source you chose isn't available anymore."
    }
  }

  return null
}

const idleNotesWindowState = (): NotesWindowState => ({
  open: false,
  visible: false,
  bounds: null,
  alwaysOnTop: false,
  protected: false,
  enabled: false,
  message: 'Notes is turned off for this run.'
})

const idleCommentsWindowState = (): CommentsWindowState => ({
  open: false,
  visible: false,
  bounds: null,
  alwaysOnTop: false,
  hiddenFromStream: false,
  hideFromStreamMethod: 'unsupported',
  screenId: null,
  screens: [],
  highlightAnchor: DEFAULT_COMMENT_HIGHLIGHT_ANCHOR,
  autoShowActivity: false,
  protected: false,
  enabled: false,
  message: 'Stream Manager is turned off for this run.'
})

const idleCaptionsWindowState = (): CaptionsWindowState => ({
  open: false,
  visible: false,
  bounds: null,
  alwaysOnTop: false,
  enabled: false,
  message: 'Captions reader is turned off for this run.'
})

const idlePreviewSupervisorState = (): PreviewSupervisorState => ({
  lifecycleState: 'closed',
  generation: 0,
  windowOpen: false,
  windowVisible: false,
  surfaceRequested: false,
  surfaceActive: false,
  transport: 'none',
  backing: 'none',
  permissionStatus: 'ok',
  updatedAt: new Date(0).toISOString()
})

async function currentProtectedOverlayWindowIds(): Promise<number[]> {
  // Notes is capture-protected: it is a private teleprompter. Comments and
  // Captions are part of the show and stay visible in recordings (owner
  // call, 2026-08-19), so they are neither excluded from capture nor hidden
  // from the source picker. The one choice (plan 215 D6): the Stream Manager
  // joins the list while its Hide from stream switch is on. The backend
  // applies a changed list to a running capture in place (C2).
  const [latestNotesWindow, latestCommentsWindow] = await Promise.all([
    window.videorc?.getNotesWindowState?.().catch(() => null),
    window.videorc?.getCommentsWindowState?.().catch(() => null)
  ])
  return protectedOverlayWindowIdsFromOverlayWindows(
    latestNotesWindow ?? idleNotesWindowState(),
    streamManagerProtectedOverlayWindow(latestCommentsWindow ?? idleCommentsWindowState())
  )
}

export function useStudioCore(): StudioCoreContextValue {
  const value = useContext(StudioContext)
  if (!value) {
    throw new Error('useStudioCore must be used within a StudioProvider')
  }
  return value
}

export function useStudioDiagnostics(): StudioDiagnosticsContextValue {
  const value = useContext(StudioDiagnosticsContext)
  if (!value) {
    throw new Error('useStudioDiagnostics must be used within a StudioProvider')
  }
  return value
}

/** Outside a provider (tests, isolated renders) the cloud simply isn't there. */
export function useStudioCloud(): StudioCloudContextValue {
  return useContext(StudioCloudContext) ?? NO_CLOUD
}

export function useStudioRecordingState(): StudioRecordingStateContextValue {
  const value = useContext(StudioRecordingStateContext)
  if (!value) {
    throw new Error('useStudioRecordingState must be used within a StudioProvider')
  }
  return value
}

/** The clip ring (plan 181): the backend's state, the Output switch, the guard's reason. */
export function useStudioReplay(): ReplayBufferControls {
  const value = useContext(StudioReplayContext)
  if (!value) {
    throw new Error('useStudioReplay must be used within a StudioProvider')
  }
  return value
}

export function useStudioPreview(): StudioPreviewContextValue {
  const value = useContext(StudioPreviewContext)
  if (!value) {
    throw new Error('useStudioPreview must be used within a StudioProvider')
  }
  return value
}

export function useStudioRecording(): StudioRecordingContextValue {
  const value = useContext(StudioRecordingContext)
  if (!value) {
    throw new Error('useStudioRecording must be used within a StudioProvider')
  }
  return value
}

export function useStudioChat(): StudioChatContextValue {
  const value = useContext(StudioChatContext)
  if (!value) {
    throw new Error('useStudioChat must be used within a StudioProvider')
  }
  return value
}

export function useStudioAudio(): StudioAudioContextValue {
  const value = useContext(StudioAudioContext)
  if (!value) {
    throw new Error('useStudioAudio must be used within a StudioProvider')
  }
  return value
}

export function useStudioBanners(): StudioBannersContextValue {
  const value = useContext(StudioBannersContext)
  if (!value) {
    throw new Error('useStudioBanners must be used within a StudioProvider')
  }
  return value
}

export function useStudioCaptions(): StudioCaptionsContextValue {
  const value = useContext(StudioCaptionsContext)
  if (!value) {
    throw new Error('useStudioCaptions must be used within a StudioProvider')
  }
  return value
}

/** Compatibility hook for consumers that genuinely span every state domain. */
export function useStudio(): StudioContextValue {
  const core = useStudioCore()
  const recording = useStudioRecording()
  const preview = useStudioPreview()
  const diagnostics = useStudioDiagnostics()
  const chat = useStudioChat()
  const audio = useStudioAudio()
  return useMemo(
    () => ({ ...core, ...recording, ...preview, ...diagnostics, ...chat, ...audio }),
    [audio, chat, core, diagnostics, preview, recording]
  )
}

/**
 * Plan 215 A5, pure: the backend's `account.changed` event, applied. The
 * snapshot is the backend's current truth, so it lands unless a sign-in or
 * sign-out this renderer started is still in flight (that call commits its
 * own answer). A sign-out the server made (`session-expired`) is news the
 * streamer must hear (D7): until now it was silent, the sidebar read "Sign
 * in", and chat failed at the next Go Live.
 */
export function handleAccountChangedEvent(
  event: AccountChangedEvent,
  deps: {
    coordinator: AccountSnapshotCommitCoordinator
    setAccount: (account: VideorcAccountSnapshot) => void
  }
): void {
  const token = deps.coordinator.beginRefresh()
  if (token && deps.coordinator.canCommit(token)) {
    deps.setAccount(event.account)
  }
  if (event.reason === 'session-expired') {
    void showVideorcSignInExpired()
  } else if (event.account.status === 'signed-in') {
    // Plan 250 S6: what waited on the sign-in resolves.
    void loadPlatformNotifications().then((source) =>
      source.resolveSignedIn(Object.values(CHAT_PLATFORM_LABELS))
    )
  }
}

export function useStudioShell(): StudioShellContextValue {
  const value = useContext(StudioShellContext)
  if (!value) {
    throw new Error('useStudioShell must be used within a StudioProvider')
  }
  return value
}

type StudioContextProvidersProps = {
  core: StudioCoreContextValue
  recordingState: StudioRecordingStateContextValue
  recording: StudioRecordingContextValue
  preview: StudioPreviewContextValue
  diagnostics: StudioDiagnosticsContextValue
  chat: StudioChatContextValue
  audio: StudioAudioContextValue
  /** Plan 181. Optional so a test that mounts the providers alone keeps a ring that is off. */
  replay?: ReplayBufferControls
  /** Plan 191. Optional so a test that mounts the providers alone has no caption lines. */
  captions?: StudioCaptionsContextValue
  cloud?: StudioCloudContextValue
  /**
   * Plan 224 C-G4: the room controller's inputs. When given, the lazy
   * controller runs under the cloud provider and its value replaces
   * `cloud.talkShow`.
   */
  talkShowDeps?: TalkShowRoomControllerDeps
  children?: ReactNode
}

const REPLAY_BUFFER_OFF_CONTROLS: ReplayBufferControls = Object.freeze({
  state: REPLAY_STATE_OFF,
  armed: false,
  blockedReason: null,
  waitReason: null,
  setEnabled: () => {}
})

const NO_CAPTION_LINES: StudioCaptionsContextValue = Object.freeze({ captionLines: [] })

/**
 * Keep volatile Studio domains behind their own providers. Besides making the
 * ownership explicit, this boundary is independently render-testable: a
 * recording elapsed-time or preview telemetry update must not publish a new
 * core context value to unrelated consumers.
 */
export function StudioContextProviders({
  core,
  recordingState,
  recording,
  preview,
  diagnostics,
  chat,
  audio,
  replay = REPLAY_BUFFER_OFF_CONTROLS,
  captions = NO_CAPTION_LINES,
  cloud,
  talkShowDeps,
  children
}: StudioContextProvidersProps): ReactElement {
  return (
    <StudioContext.Provider value={core}>
      <StudioRecordingStateContext.Provider value={recordingState}>
        <StudioRecordingContext.Provider value={recording}>
          <StudioPreviewContext.Provider value={preview}>
            <StudioDiagnosticsContext.Provider value={diagnostics}>
              <StudioChatContext.Provider value={chat}>
                <StudioAudioContext.Provider value={audio}>
                  <StudioReplayContext.Provider value={replay}>
                    <StudioCaptionsContext.Provider value={captions}>
                      <StudioCloudProvider cloud={cloud} talkShowDeps={talkShowDeps}>
                        {children}
                      </StudioCloudProvider>
                    </StudioCaptionsContext.Provider>
                  </StudioReplayContext.Provider>
                </StudioAudioContext.Provider>
              </StudioChatContext.Provider>
            </StudioDiagnosticsContext.Provider>
          </StudioPreviewContext.Provider>
        </StudioRecordingContext.Provider>
      </StudioRecordingStateContext.Provider>
    </StudioContext.Provider>
  )
}

/**
 * The cloud context, with the talk show's room controller mounted lazily
 * beside it (plan 224 C-G4). The controller's value lives here, below the
 * Studio provider, so a room snapshot re-renders only the cloud's readers.
 */
function StudioCloudProvider({
  cloud,
  talkShowDeps,
  children
}: {
  cloud?: StudioCloudContextValue
  talkShowDeps?: TalkShowRoomControllerDeps
  children?: ReactNode
}): ReactElement {
  const [talkShow, setTalkShow] = useState<TalkShowContextValue>(NO_TALK_SHOW)
  const value = useMemo(() => {
    if (!cloud || !talkShowDeps) return cloud ?? null
    // DEV only: a scripted room (screenshots, probes) stands in for the status.
    if (import.meta.env.DEV && talkShow.scriptedCloudStatus) {
      return { ...cloud, cloudStatus: talkShow.scriptedCloudStatus, talkShow }
    }
    return { ...cloud, talkShow }
  }, [cloud, talkShow, talkShowDeps])
  return (
    <>
      {talkShowDeps ? (
        <Suspense fallback={null}>
          <TalkShowRoomHost deps={talkShowDeps} onValue={setTalkShow} />
        </Suspense>
      ) : null}
      <StudioCloudContext.Provider value={value}>{children}</StudioCloudContext.Provider>
    </>
  )
}

/**
 * Plan 231 D15: a profile with no scene library gets one made before the
 * Studio first renders. The migration is a chunk of its own, loaded only on
 * that launch; every other launch reads the stored library and renders at once.
 */

/** Plan 260 S1.8c: the backend room's screen privacy in the room client's
 * `screenPrivacy` shape, for the Studio's Hide screen status. */
function backendScreenPrivacy(
  media: RoomMediaStatus | null
): TalkShowRoomSnapshot['screenPrivacy'] | undefined {
  const screen = media?.screen
  if (!screen) return undefined
  return {
    epoch: screen.epoch,
    generation: screen.generation,
    hidden: screen.hidden,
    sourceBlockedAt: screen.sourceBlockedAt,
    status: screen.status,
    observations: screen.observations
  }
}

export function StudioProvider({ children }: { children: ReactNode }): ReactElement | null {
  const [ready, setReady] = useState(scenesStored)
  useEffect(() => {
    if (ready) return
    let disposed = false
    void prepareScenes().finally(() => {
      if (!disposed) setReady(true)
    })
    return () => {
      disposed = true
    }
  }, [ready])
  return ready ? <StudioProviderReady>{children}</StudioProviderReady> : null
}

function StudioProviderReady({ children }: { children: ReactNode }): ReactElement {
  const [connection, setConnection] = useState<BackendConnection | null>(null)
  const [client, setClient] = useState<BackendClient | null>(null)
  const clientRef = useRef<BackendClient | null>(null)
  // Remote control (issue #143): the backend pushes remote.control.status on
  // every change (enable/disable/regenerate/deck connect), so nothing polls.
  const [remoteControlStatus, setRemoteControlStatus] = useState<RemoteControlStatus | null>(null)
  const [remoteLanStatus, setRemoteLanStatus] = useState<RemoteLanStatus | null>(null)
  // Plan 203 S5: while first-run setup replaces the workspace the Studio is not
  // mounted and the preview has no slot. Auto-preview capture, the native
  // source previews, the Preview window and the OS-global shortcuts wait for it
  // to close; the shell owns the flag.
  const [firstRunSetupOpen, setFirstRunSetupOpenState] = useState(false)
  // PH-08: the shell reports the flag once it has decided whether setup opens.
  // Until then the launch's first Preview start keeps its 500 ms debounce.
  const [firstRunDecided, setFirstRunDecided] = useState(false)
  const setFirstRunSetupOpen = useCallback((open: boolean) => {
    setFirstRunDecided(true)
    setFirstRunSetupOpenState(open)
  }, [])
  // Plan 209 S14: `update_settings` sets the theme through next-themes, like
  // Settings → General's control.
  const { theme: appTheme, setTheme: setAppTheme } = useTheme()

  // Plan 207 S4: a look chosen in setup while a session holds the idle
  // reload back (the Clips ring in a replay); applied once setup closes.
  const [firstRunLookHold, setFirstRunLookHold] = useState<FirstRunLook | null>(null)
  const firstRunLookHoldRef = useRef<FirstRunLook | null>(null)
  // Keep the remote-control bridges out of the eager Studio bundle. They are
  // loaded only when their lifecycle starts, while refs preserve their
  // imperative change-detection, debounce, and retry behavior.
  const remoteSurfacePublisherRef = useRef<RemoteSurfacePublisher | null>(null)
  const remoteSurfaceValuesRef = useRef<RemoteSurfaceValues | null>(null)
  const remoteOutputsRef = useRef<SessionStartIntent | null>(null)
  // Plan 209 S6: the agents' link (their projection and tool calls), the
  // same lazy latest-value bridge.
  const agentLinkRef = useRef<AgentStudioLink | null>(null)
  const agentSurfaceInputRef = useRef<AgentSurfaceInput | null>(null)
  const globalShortcutsRegistrarRef = useRef<GlobalShortcutsRegistrar | null>(null)
  const accountCallbacksInFlightRef = useRef<Set<string>>(new Set())
  const accountCallbacksCompletedRef = useRef<Set<string>>(new Set())
  const providerOAuthCallbacksInFlightRef = useRef<Set<string>>(new Set())
  const providerOAuthCallbacksCompletedRef = useRef<Set<string>>(new Set())
  const bootstrapGenerationRef = useRef(0)
  const focusRefreshCoordinatorRef = useRef(new SingleFlightGeneration())
  const deviceRefreshCoordinatorRef = useRef(new SingleFlightGeneration())
  // Device lists commit in the order they were asked for: a full refresh that
  // started earlier never overwrites a newer device-only Refresh.
  const deviceListReadsRef = useRef({ issued: 0, committed: 0 })
  const [wsStatus, setWsStatus] = useState<WsStatus>('waiting')
  const wsStatusRef = useRef<WsStatus>('waiting')
  clientRef.current = client
  wsStatusRef.current = wsStatus
  const [health, setHealth] = useState<BackendHealth | null>(null)
  const [entitlements, setEntitlements] = useState<EntitlementsSnapshot | null>(null)
  const entitlementsRevisionRef = useRef(0)
  const commitEntitlementsSnapshot = useCallback((snapshot: EntitlementsSnapshot) => {
    entitlementsRevisionRef.current += 1
    setEntitlements(snapshot)
  }, [])
  const [noiseCleanupJobs, setNoiseCleanupJobs] = useState<NoiseCleanupJob[]>([])
  const [cleanCutJobs, setCleanCutJobs] = useState<CleanCutJob[]>([])
  const announcedNoiseCleanupCompletionsRef = useRef(new Set<string>())
  const entitlementRefreshInFlightRef = useRef<{
    client: BackendClient
    revisionAtStart: number
    promise: Promise<EntitlementsSnapshot>
  } | null>(null)
  const [account, setAccount] = useState<VideorcAccountSnapshot | null>(null)
  const accountSnapshotCoordinatorRef = useRef(new AccountSnapshotCommitCoordinator())
  const accountRefreshInFlightRef = useRef<{
    client: BackendClient
    promise: Promise<VideorcAccountRefreshResult>
  } | null>(null)
  // Main deferred an account refresh because capture was active. The session
  // going idle owes exactly one replay, so "deferred until idle" stays true.
  const accountRefreshDeferredRef = useRef(false)
  const [aiCapabilities, setAiCapabilities] = useState<AiCapabilities | null>(null)
  const [aiQuota, setAiQuota] = useState<AiQuotaStatus | null>(null)
  const [aiReadinessError, setAiReadinessError] = useState<string | null>(null)
  const [aiReadinessLoading, setAiReadinessLoading] = useState(false)
  const [deviceList, commitDeviceList] = useState<DeviceList>({ devices: [], warnings: [] })
  // A connection alone is not proof: only its published devices.list counts.
  const [permissionEvidenceClient, setPermissionEvidenceClient] = useState<BackendClient | null>(
    null
  )
  const setDeviceList = useCallback((nextDevices: DeviceList) => {
    setPermissionEvidenceClient(clientRef.current)
    commitDeviceList(import.meta.env.DEV ? withRoomFixtureDevices(nextDevices) : nextDevices)
  }, [])
  const previewDevicesSignature = useMemo(
    () => previewDeviceRefreshSignature(deviceList.devices),
    [deviceList.devices]
  )
  const deviceListRef = useRef(deviceList)
  useEffect(() => {
    deviceListRef.current = deviceList
  }, [deviceList])
  const runPrivacyRelay = useEffectEvent((mode: 'hide' | 'show', caller: 'you') =>
    privacy.runScreenPrivacy(mode, caller)
  )
  const [recording, setRecording] = useState<RecordingStatus>({ state: 'idle', message: 'Ready.' })
  const privacy = useScreenPrivacy(client, recording.state, wsStatus)
  // Plan 181: the backend's replay ring, and the switch (the user's intent).
  const [replayState, setReplayState] = useState<ReplayStateEvent>(REPLAY_STATE_OFF)
  const replayStateRef = useRef<ReplayStateEvent>(REPLAY_STATE_OFF)
  const [replayArmed, setReplayArmedState] = useState(false)
  const replayArmedRef = useRef(false)
  // An 'error' disarmed the ring, not the user: it is armed again later.
  const replayDiedRef = useRef(false)
  // The backend refused the default start here (a software encoder path).
  const [replayBlockedReason, setReplayBlockedReasonState] = useState<string | null>(null)
  const replayBlockedReasonRef = useRef<string | null>(null)
  const replayStartInFlightRef = useRef(false)
  // The ring's own start while it is in flight. Its session.start carries
  // the scene as the Studio held it when the start was asked for, and the
  // backend commits that scene as the session starts: a layout transaction
  // committed meanwhile would be put back. A transaction asked for in that
  // window waits for the start to answer (0.36.1: an agent's background and
  // a Freeform entry were lost this way).
  const replayStartPromiseRef = useRef<Promise<void> | null>(null)
  // The same race on a Record or Go Live start: its session.start carries
  // the scene of the render it was asked for in, and the backend commits it
  // as the session starts. From that moment until the start answers, a
  // layout transaction waits for it; a start asked for while a transaction
  // awaits its proof waits for the render that takes the transaction's
  // scene (the waiters run from an effect on `layoutProofSettledTick`).
  const sessionStartScenePromiseRef = useRef<Promise<void> | null>(null)
  const layoutProofWaitersRef = useRef<Array<() => void>>([])
  const [layoutProofSettledTick, setLayoutProofSettledTick] = useState(0)
  // A source picked while the ring's own start was in flight: that start
  // carried the old sources, so the ring restarts once it answers.
  const replaySourcesMovedDuringStartRef = useRef<'visual' | 'audio' | null>(null)
  const restartReplayForSourcesRef = useRef<(visualChanged: boolean) => void>(() => {})
  // Scene loads for a screen or camera picked while the ring was armed: the
  // ring waits for them, or its start would carry the old scene.
  const replaySceneReloadsRef = useRef(0)
  const replayFailedStartsRef = useRef(0)
  // The backend refused the default ring because the scene's camera has no
  // frame yet; it starts again once the camera preview goes live.
  const replayWaitingForCameraRef = useRef(false)
  // A camera that says live and sends no frame (lib/replay-buffer-camera-wait).
  const replayCameraWaitRef = useRef(REPLAY_CAMERA_WAIT_NONE)
  const replayReconcileTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const replayGaveUpToastedRef = useRef(false)
  const replayLaunchArmedRef = useRef(false)
  const setReplayArmedRef = useRef<(armed: boolean) => void>(() => {})
  const stopReplayBufferRef = useRef<() => Promise<void>>(async () => {})
  const scheduleReplayReconcileRef = useRef<(delayMs?: number) => void>(() => {})
  const rearmReplayAfterErrorRef = useRef<() => void>(() => {})
  // Whether the last session to run was the buffer-only ring: its own end
  // never re-arms a ring that died (no retry loop on a failing session).
  const replayLastSessionRingOnlyRef = useRef(false)
  // Held while a layout transaction stops the default ring to change the
  // canvas orientation, so the reconcile does not re-arm it in the old
  // orientation before the new layout lands.
  const replayReconcileHoldRef = useRef(false)
  // A performance check needs an idle studio: the Clips ring steps aside
  // from its request until its completed event.
  const performanceCheckHoldRef = useRef(false)
  // Open the room in flight (plan 224 D6): the ring stepped aside for it
  // and stays off until the room's own phase holds the camera.
  const roomOpenHoldRef = useRef(false)
  const [cloudStatus, setCloudStatus] = useState<CloudStatus | null>(null)
  // Plan 260 C4 gallery seed (DEV only): while a seeded room is on show, the
  // backend's own cloud.status pushes go to the ref and are never drawn, so a
  // push between the seed and the shot can't put the real (signed-out) status
  // back. Unseeding draws the last real status again.
  const smokeSeededCloudStatusRef = useRef(false)
  const cloudStatusRef = useRef<CloudStatus | null>(null)
  const [logs, setLogs] = useState<BackendLogEvent[]>([])
  const [healthEvents, setHealthEvents] = useState<HealthEvent[]>([])
  // Plan 223: the watchdog's alerts, drawn here and in the Stream Manager.
  const [watchdogAlerts, setWatchdogAlerts] = useState<WatchdogAlert[]>([])
  const watchdogAlertsRef = useRef<WatchdogAlert[]>([])
  const watchdogActRef = useRef<(action: WatchdogAction) => void>(() => {})
  // Ids that left without a recovery (M2), gathered from every event until
  // the surface drains them with the next list.
  const watchdogWithdrawnRef = useRef<string[]>([])
  // Whether the session streams (L5): the surface notifies for a stream,
  // never for a recording alone.
  const watchdogLiveRef = useRef(false)
  // The Studio's action source is built far below (plan 209 S5); a fix
  // pressed on a card reads it at click time.
  const studioActionSourceRef = useRef<(() => StudioActionSource | null) | null>(null)
  // Plan 069: the newest system-audio health issue, kept apart from the
  // bounded event list so a long session cannot scroll it away.
  const [systemAudioIssueEvent, setSystemAudioIssueEvent] = useState<{
    sessionId: string
    issue: SystemAudioIssue
  } | null>(null)
  const [systemAudioRetry, retrySystemAudio] = useState(0)
  // Which session is still opening the System audio it started with.
  const [systemAudioJoin, setSystemAudioJoin] = useState<SystemAudioJoin | null>(null)
  const [streamHealth, setStreamHealth] = useState<StreamHealth | null>(null)
  const [streamTargets, setStreamTargets] = useState<StreamTargetRuntime[]>([])
  const [diagnosticStats, setDiagnosticStats] = useState<DiagnosticStats>(idleDiagnosticStats)
  // The drop window advances once per committed diagnostics sample. Folding
  // the same sample twice is a no-op (no counter grows), so a repeated memo
  // under StrictMode cannot flag a stage.
  const streamDropActivityRef = useRef<StreamDropActivity>(emptyStreamDropActivity())
  const recentDrops = useMemo(() => {
    const nowMs = Date.now()
    streamDropActivityRef.current = advanceStreamDropActivity(
      streamDropActivityRef.current,
      diagnosticStats,
      streamHealth,
      nowMs
    )
    return recentStreamDrops(streamDropActivityRef.current, nowMs)
  }, [diagnosticStats, streamHealth])
  const [captureRecoveryStatus, setCaptureRecoveryStatus] =
    useState<CaptureRecoveryStatus>(idleCaptureRecoveryStatus)
  const [captureRecoveryRetryPending, setCaptureRecoveryRetryPending] = useState(false)
  const captureRecoveryConnectionGenerationRef = useRef(0)
  const captureRecoveryServerRevisionRef = useRef(-1)
  const captureRecoveryRetryInFlightRef = useRef<{
    token: symbol
    client: BackendClient
    connectionGeneration: number
  } | null>(null)
  const commitCaptureRecoveryStatus = useCallback(
    (status: CaptureRecoveryStatus, connectionGeneration: number): boolean => {
      if (
        captureRecoveryConnectionGenerationRef.current !== connectionGeneration ||
        status.revision <= captureRecoveryServerRevisionRef.current
      ) {
        return false
      }
      captureRecoveryServerRevisionRef.current = status.revision
      setCaptureRecoveryStatus(status)
      return true
    },
    []
  )
  const [sessions, setSessions] = useState<SessionSummary[]>([])
  const sessionsRef = useRef<SessionSummary[]>([])
  sessionsRef.current = sessions
  const remuxSessionRef = useRef<((sessionId: string) => Promise<void>) | null>(null)
  const [sessionsNextCursor, setSessionsNextCursor] = useState<string | null>(null)
  const [sessionsLoadingMore, setSessionsLoadingMore] = useState(false)
  const announcedFinalizationsRef = useRef(new Set<string>())
  const finalizationJournalRef = useRef(new FinalizationSnapshotJournal())
  const activeFinalizationNoticesRef = useRef(new Set<string>())
  useEffect(() => {
    // Restore progress after relaunch; settle a notice whose terminal event
    // was missed while disconnected using the authoritative database row.
    for (const notice of finalizationNoticesForRows(
      sessions,
      activeFinalizationNoticesRef.current,
      announcedFinalizationsRef.current
    )) {
      if (notice.kind === 'finalizing') {
        showMp4Finalizing(notice.sessionId, notice.label)
      } else if (notice.kind === 'ready') {
        showMp4Ready(notice.sessionId)
      } else {
        showMp4ExportFailed(
          notice.sessionId,
          () => void remuxSessionRef.current?.(notice.sessionId),
          notice.error
        )
      }
    }
  }, [sessions])
  const sessionListGenerationRef = useRef(0)
  const sessionListRefreshRequestRef = useRef(new LatestRequestByKey<'first-page'>())
  const sessionListMoreSingleFlightRef = useRef(new SingleFlightByKey<'next-page', BackendClient>())
  const [sessionDetails, setSessionDetails] = useState<Record<string, SessionDetails>>({})
  const [sessionDetailsLoading, setSessionDetailsLoading] = useState<Set<string>>(() => new Set())
  const [sessionDetailError, setSessionDetailError] = useState<{
    sessionId: string
    message: string
  } | null>(null)
  const sessionDetailRecencyRef = useRef<string[]>([])
  const sessionDetailRequestRef = useRef(new LatestRequestByKey<string>())
  const sessionDetailSingleFlightRef = useRef(new SingleFlightByKey<string, BackendClient>())
  const sessionDetailLiveEntriesRef = useRef(
    new Map<string, { healthEvents: HealthEvent[]; sessionLogs: SessionLogEntry[] }>()
  )
  // Plan 0007 (release test 146): the latest finalization-driven totals read
  // wins, so an older answer never replaces a newer total.
  const sessionStorageTotalsReadRef = useRef(0)
  const [sessionStorageTotals, setSessionStorageTotals] = useState<SessionStorageTotals | null>(
    null
  )
  // Null until the backend first answers, so an empty list is never claimed
  // before it is known (plan 174 J2-8).
  const [screenList, setScreens] = useState<StreamScreen[] | null>(null)
  const screens = screenList ?? NO_SCREENS
  const screensLoaded = screenList !== null
  const [activeScreen, setActiveScreen] = useState<StreamScreen | null>(null)
  // Banners (plan 186): null until `banners.list` first answers (J2-8 again).
  const [bannerList, setBanners] = useState<Banner[] | null>(null)
  const bannerListRef = useRef(bannerList)
  bannerListRef.current = bannerList
  const [selectedBannerId, setSelectedBannerId] = useState<string | null>(null)
  // The Stream Manager's read-only copy (plan 186 S7): `{id, name, shown}`.
  useEffect(() => {
    void window.videorc?.pushCommentsBanners?.(
      bannerList && bannerList.map(({ id, name, shown }) => ({ id, name, shown }))
    )
  }, [bannerList])
  // Plan 189: the soundboard's monitor, its Stream Manager copy and the
  // starter seeding run here, in the main window, whatever page is in front.
  // Their own chunk, loaded at once: the eager bundle carries only the store.
  useEffect(() => {
    let stop: (() => void) | undefined
    let disposed = false
    void import('@/lib/soundboard-host').then(
      ({ startSoundboardHost }) => {
        if (!disposed) stop = startSoundboardHost(soundboard)
      },
      (error: unknown) => console.warn('[sounds] the soundboard did not start:', error)
    )
    return () => {
      disposed = true
      stop?.()
    }
  }, [])
  const [platformAccounts, setPlatformAccounts] = useState<PlatformAccount[]>([])
  const [platformAccountValidations, setPlatformAccountValidations] = useState<
    PlatformAccountValidation[]
  >([])
  const [oauthProviderCredentials, setOauthProviderCredentials] = useState<
    OAuthProviderCredentialStatus[]
  >([])
  const [youtubeChannels, setYoutubeChannels] = useState<YouTubeChannel[]>([])
  const [youtubeChannelsLoading, setYoutubeChannelsLoading] = useState(false)
  const [twitchCategories, setTwitchCategories] = useState<TwitchCategory[]>([])
  const [twitchCategorySearchPending, setTwitchCategorySearchPending] = useState(false)
  const [kickCategoryResults, setKickCategoryResults] = useState<KickCategory[]>([])
  const [kickCategorySearchPending, setKickCategorySearchPending] = useState(false)
  const [xNativeCapability, setXNativeCapability] = useState<XNativeLiveCapability | null>(null)
  const [xNativeCapabilityLoading, setXNativeCapabilityLoading] = useState(false)
  const [xLiveCategories, setXLiveCategories] = useState<XLiveCategory[]>(EMPTY_X_LIVE_CATEGORIES)
  const [xLiveCategoriesStatus, setXLiveCategoriesStatus] =
    useState<StudioContextValue['xLiveCategoriesStatus']>('idle')
  // Plan 094: one shared paused state for every YouTube Data API caller. The
  // backend owns it; the event clears it ({} = not paused) on its own.
  const [youtubeQuota, setYoutubeQuota] = useState<YouTubeQuotaStatus>({})
  const youtubeQuotaRef = useRef<YouTubeQuotaStatus>({})
  youtubeQuotaRef.current = youtubeQuota
  const refreshEntitlementsForClient = useCallback(
    async (activeClient: BackendClient): Promise<EntitlementsSnapshot> => {
      let refresh = entitlementRefreshInFlightRef.current
      if (!refresh || refresh.client !== activeClient) {
        refresh = {
          client: activeClient,
          revisionAtStart: entitlementsRevisionRef.current,
          promise: activeClient.requestTyped('entitlements.refresh', undefined)
        }
        entitlementRefreshInFlightRef.current = refresh
      }
      try {
        const snapshot = await refresh.promise
        // A newer pushed snapshot wins over this query's cached response. In
        // particular, sign-out Basic must not be overwritten by stale Premium.
        if (
          clientRef.current === activeClient &&
          entitlementsRevisionRef.current === refresh.revisionAtStart
        ) {
          commitEntitlementsSnapshot(snapshot)
        }
        return snapshot
      } finally {
        if (entitlementRefreshInFlightRef.current === refresh) {
          entitlementRefreshInFlightRef.current = null
        }
      }
    },
    [commitEntitlementsSnapshot]
  )
  // Read-only live chat store: persisted by the backend when available, live-updated by
  // liveChat.* websocket events, and mirrored to the detached Comments window cache.
  const [liveChatSnapshot, setLiveChatSnapshot] = useState<LiveChatSnapshot>(() =>
    applyLiveChatSnapshot(createEmptyLiveChatSnapshot(new Date().toISOString()))
  )
  const liveChatSnapshotRef = useRef(liveChatSnapshot)
  const liveChatStateRevisionRef = useRef(0)
  const liveChatReplacementRevisionRef = useRef(0)
  liveChatSnapshotRef.current = liveChatSnapshot
  const updateLiveChatSnapshot = useCallback((next: SetStateAction<LiveChatSnapshot>): void => {
    liveChatStateRevisionRef.current += 1
    const resolved = typeof next === 'function' ? next(liveChatSnapshotRef.current) : next
    liveChatSnapshotRef.current = resolved
    setLiveChatSnapshot(resolved)
  }, [])
  const replaceLiveChatSnapshotState = useCallback(
    (next: LiveChatSnapshot): void => {
      liveChatReplacementRevisionRef.current += 1
      updateLiveChatSnapshot(next)
    },
    [updateLiveChatSnapshot]
  )
  const publishedChatBoundaryRef = useRef<string | null>(null)
  const publishLiveCommentsSnapshot = useCallback(
    (view: CommentsViewSnapshot): Promise<void> | undefined => {
      if (view.mode.kind === 'live') {
        const delivery = view.snapshot.delivery
        const current = liveChatSnapshotRef.current.delivery
        // Never authorize an obsolete async bootstrap/recovery publisher.
        if (
          !delivery ||
          delivery.ownerId !== current?.ownerId ||
          delivery.generation !== current.generation
        )
          return
        const key = `${delivery.ownerId}:${delivery.generation}`
        if (publishedChatBoundaryRef.current !== key) {
          publishedChatBoundaryRef.current = key
          void window.videorc?.pushCommentsDelta?.({
            kind: 'adopt',
            deliveryBoundary: { ownerId: delivery.ownerId, generation: delivery.generation },
            updatedAt: view.snapshot.updatedAt
          })
        }
      }
      return window.videorc?.pushCommentsSnapshot?.(view)
    },
    []
  )
  const clearLiveChatForTerminalSession = useCallback(
    (sessionId?: string): void => {
      if (!sessionId || liveChatSnapshotRef.current.sessionId !== sessionId) {
        return
      }
      const cleared = applyLiveChatSnapshot(
        createEmptyLiveChatSnapshot(new Date().toISOString()),
        liveChatSnapshotRef.current,
        true
      )
      latestLiveChatSendOperationRef.current = undefined
      liveChatSendOperationRevisionRef.current += 1
      replaceLiveChatSnapshotState(cleared)
      void window.videorc?.pushCommentsDelta?.({
        kind: 'clear',
        sessionId,
        updatedAt: cleared.updatedAt,
        deliveryBoundary: {
          ownerId: cleared.delivery!.ownerId,
          generation: cleared.delivery!.generation
        }
      })
      void publishLiveCommentsSnapshot({
        mode: { kind: 'live' },
        snapshot: cleared
      })
    },
    [publishLiveCommentsSnapshot, replaceLiveChatSnapshotState]
  )
  const latestLiveChatSendOperationRef = useRef<CommentsSendOperation | undefined>(undefined)
  const liveChatSendOperationRevisionRef = useRef(0)
  // Chat removals (plan 140, S6): the lazy relay while a backend is connected.
  // It follows the live chat session.
  const chatModerationRef = useRef<
    import('@/lib/chat-moderation-relay').ChatModerationRelay | null
  >(null)
  useEffect(() => {
    chatModerationRef.current?.session(liveChatSnapshot.sessionId)
  }, [liveChatSnapshot.sessionId])
  const replaceLiveChatSendOperation = useCallback(
    (
      operation: CommentsSendOperation | undefined,
      options: { publishSnapshot?: boolean } = {}
    ): void => {
      const current = latestLiveChatSendOperationRef.current
      const next = operation
        ? current?.sessionId === operation.sessionId
          ? reconcileCommentsSendOperation(current, operation)
          : operation
        : undefined
      latestLiveChatSendOperationRef.current = next
      liveChatSendOperationRevisionRef.current += 1
      if (options.publishSnapshot) {
        const snapshot = liveChatSnapshotRef.current
        void publishLiveCommentsSnapshot({
          mode: { kind: 'live' },
          snapshot,
          latestSendOperation: next?.sessionId === snapshot.sessionId ? next : undefined
        })
      }
    },
    [publishLiveCommentsSnapshot]
  )
  const applyLiveChatSendOperation = useCallback(
    (operation: CommentsSendOperation): void => {
      replaceLiveChatSendOperation(operation, { publishSnapshot: true })
    },
    [replaceLiveChatSendOperation]
  )
  const applyLiveChatSendOperationsQuery = useCallback(
    (
      result: LiveChatSendOperationsQueryResult,
      sessionId: string | undefined,
      revisionAtStart: number
    ): CommentsSendOperation | undefined => {
      const decision = liveChatSendOperationQueryDecision({
        result,
        sessionId,
        revisionAtStart,
        currentRevision: liveChatSendOperationRevisionRef.current
      })
      if (decision.kind === 'replace') {
        replaceLiveChatSendOperation(decision.operation)
      }
      const current = latestLiveChatSendOperationRef.current
      return current?.sessionId === sessionId ? current : undefined
    },
    [replaceLiveChatSendOperation]
  )
  // A silently empty Comments feed must never be the only signal that chat
  // setup failed at go-live (2026-07-10: Twitch chat needed a reconnect and
  // the failure lived only in a backend warn log). Toast each broken
  // destination once per session, with a jump to the Destinations page.
  const chatSetupWarnedRef = useRef<{
    sessionId?: string
    warned: Set<string>
    /** The platform of each chat warned about, to resolve its entry (plan 250). */
    platforms: Map<string, keyof typeof CHAT_PLATFORM_LABELS>
  }>({
    warned: new Set(),
    platforms: new Map()
  })
  const workingAppRef = useRef<SceneApp | undefined>(
    hydrateWorkingScene(loadJson(WORKING_SCENE_KEY, null))?.visual.sources.app
  )
  const [settings, setSettings] = useState<SettingsState>(() =>
    withoutRetiredSettings(loadJson(STORAGE_KEYS.settings, defaultSettings))
  )
  const [storedCaptureConfig, setCaptureConfig] = useState<CaptureConfig>(() => {
    const config = loadCaptureConfig()
    const working = hydrateWorkingScene(loadJson(WORKING_SCENE_KEY, null))
    return working
      ? {
          ...config,
          sources: withoutSceneApp({ ...config.sources, ...working.visual.sources }),
          layout: working.visual.layout,
          video: coerceVideoToOrientation(
            config.video,
            layoutPresetOrientation(working.visual.layout.layoutPreset)
          )
        }
      : config
  })
  const captureConfig = useMemo(
    () => ({
      ...storedCaptureConfig,
      layout: cameraOutputLayout(
        storedCaptureConfig.layout,
        storedCaptureConfig.sources.cameraId,
        withCameraAliasesResolved(
          {
            cameraLooks: settings.cameraLooks,
            cameraBackgrounds: settings.cameraBackgrounds,
            cameraBackgroundMigration: settings.cameraBackgroundMigration
          },
          deviceList.devices
        ),
        deviceList.devices,
        storedCaptureConfig.sources.cameraName
      )
    }),
    [
      storedCaptureConfig,
      settings.cameraLooks,
      settings.cameraBackgrounds,
      settings.cameraBackgroundMigration,
      deviceList.devices
    ]
  )
  useEffect(() => {
    const sessionId = liveChatSnapshot.sessionId
    if (!sessionId) {
      return
    }
    // Chat setup warnings are a GO-LIVE concern. The backend no longer
    // attaches chat providers to record-only sessions, and this gate keeps a
    // future backend regression from nagging every recording about comments
    // (owner report 2026-07-13: "Twitch comments are not connected" toast on
    // every record with a disconnected Twitch target configured).
    if (!captureConfig.streamEnabled) {
      return
    }
    if (chatSetupWarnedRef.current.sessionId !== sessionId) {
      chatSetupWarnedRef.current = { sessionId, warned: new Set(), platforms: new Map() }
    }
    const chatWarnings = chatSetupToastWarnings(liveChatSnapshot.providers)
    for (const warning of chatWarnings) {
      if (chatSetupWarnedRef.current.warned.has(warning.id)) {
        continue
      }
      chatSetupWarnedRef.current.warned.add(warning.id)
      chatSetupWarnedRef.current.platforms.set(warning.id, warning.platform)
      // Plan 250 S6: one entry per destination's chat, behind the bell.
      void loadPlatformNotifications().then((source) =>
        source.publishChatNotConnected(warning, CHAT_PLATFORM_LABELS[warning.platform])
      )
    }
    // A chat that connected after all resolves its entry. Only a provider
    // that says it is connected counts: one that is connecting again, or
    // gone from the snapshot, proves nothing.
    for (const [id, platform] of chatSetupWarnedRef.current.platforms) {
      if (liveChatSnapshot.providers.find((provider) => provider.id === id)?.state !== 'connected')
        continue
      chatSetupWarnedRef.current.platforms.delete(id)
      chatSetupWarnedRef.current.warned.delete(id)
      void loadPlatformNotifications().then((source) =>
        source.resolveChatNotConnected(id, CHAT_PLATFORM_LABELS[platform])
      )
    }
    // Plan 215 A3: a connector parked on the Videorc sign-in is not "isn't
    // connected", and Livestream would show X healthy. The toast names the
    // account, once per destination, with Sign in as the fix.
    for (const warning of chatVideorcSignInWarnings(liveChatSnapshot.providers)) {
      const key = `videorc-sign-in:${warning.id}`
      if (chatSetupWarnedRef.current.warned.has(key)) {
        continue
      }
      chatSetupWarnedRef.current.warned.add(key)
      void showChatNeedsVideorcSignIn(CHAT_PLATFORM_LABELS[warning.platform])
    }
  }, [liveChatSnapshot, captureConfig.streamEnabled])
  // Live captions: status + transcript driven by captions.* events; the mic
  // audio itself never reaches the renderer (the Rust backend uploads chunks).
  const [captionsStatus, setCaptionsStatus] = useState<CaptionsStatus>({ state: 'idle' })
  const captionsStatusRevisionRef = useRef(0)
  const commitCaptionsStatus = useCallback((status: CaptionsStatus): void => {
    captionsStatusRevisionRef.current += 1
    setCaptionsStatus(status)
  }, [])
  const [captionLines, setCaptionLines] = useState<CaptionsUpdate[]>([])
  const captionLinesRef = useRef(captionLines)
  captionLinesRef.current = captionLines
  // Captions belong to the video they were spoken in: recorded at each
  // capture-session start (see the rising-edge effect below), this floor
  // rejects late transcripts of previous-video audio — the chunked uploader's
  // responses can land seconds after the next recording began, and the
  // capture-epoch filter only guards the .srt/burn chunks, not these events.
  const captionSessionFloorRef = useRef<CaptionSessionFloor | null>(null)
  const [captionsCommandPending, setCaptionsCommandPending] = useState(false)
  const captionsCommandTailRef = useRef<Promise<void>>(Promise.resolve())
  const captionsCommandCountRef = useRef(0)
  const runCaptionsCommand = useCallback(
    (command: () => Promise<CaptionsStatus>): Promise<CaptionsStatus> => {
      captionsCommandCountRef.current += 1
      setCaptionsCommandPending(true)
      const result = captionsCommandTailRef.current.catch(() => undefined).then(command)
      captionsCommandTailRef.current = result.then(
        () => undefined,
        () => undefined
      )
      const finish = (): void => {
        captionsCommandCountRef.current = Math.max(0, captionsCommandCountRef.current - 1)
        if (captionsCommandCountRef.current === 0) setCaptionsCommandPending(false)
      }
      void result.then(finish, finish)
      return result
    },
    []
  )
  const startCaptions = useCallback(
    async (language = 'auto') => {
      // F-022: both failure shapes must THROW so the toggle's error handler can
      // toast — a missing client and a non-live status used to revert the switch
      // silently.
      if (!client) {
        throw offlineError()
      }
      setCaptionLines([])
      let status: CaptionsStatus
      try {
        status = await runCaptionsCommand(() =>
          client.request<CaptionsStatus>('captions.start', {
            language: language === 'auto' ? undefined : language
          })
        )
      } catch (error) {
        const failurePolicy = await loadCommandFailurePolicy()
        if (failurePolicy.failureCode(error) !== 'request-outcome-unknown') {
          throw error
        }
        const authoritative = await client
          .request<CaptionsStatus>('captions.status.get', undefined, { timeoutMs: 2_000 })
          .catch(() => null)
        if (!authoritative) throw error
        commitCaptionsStatus(authoritative)
        if (failurePolicy.captionsStartFailureCanReconcile(error, authoritative)) {
          return
        }
        throw error
      }
      commitCaptionsStatus(status)
      if (!captionsStatusIsActive(status) && status.state !== 'ready') {
        throw new Error(status.message ?? `Live captions didn't start (status: ${status.state}).`)
      }
    },
    [client, commitCaptionsStatus, runCaptionsCommand]
  )
  const startCaptionsRef = useRef(startCaptions)
  startCaptionsRef.current = startCaptions
  const stopCaptions = useCallback(async () => {
    if (!client) return
    let status: CaptionsStatus
    try {
      status = await runCaptionsCommand(() => client.request<CaptionsStatus>('captions.stop'))
    } catch (error) {
      const failurePolicy = await loadCommandFailurePolicy()
      if (failurePolicy.failureCode(error) !== 'request-outcome-unknown') {
        throw error
      }
      const authoritative = await client
        .request<CaptionsStatus>('captions.status.get', undefined, { timeoutMs: 2_000 })
        .catch(() => null)
      if (!authoritative) throw error
      commitCaptionsStatus(authoritative)
      if (failurePolicy.captionsStopFailureCanReconcile(error, authoritative)) {
        return
      }
      throw error
    }
    commitCaptionsStatus(status)
  }, [client, commitCaptionsStatus, runCaptionsCommand])
  // Detached captions window: same relay-via-main pattern as Comments — the
  // caption-line buffer is pushed to main, which caches + forwards it.
  const [captionsWindow, setCaptionsWindow] = useState<CaptionsWindowState>(idleCaptionsWindowState)
  useEffect(() => {
    let cancelled = false
    const reconcile = async (): Promise<void> => {
      const fresh = await window.videorc?.getCaptionsWindowState?.()
      if (!fresh || cancelled) {
        return
      }
      setCaptionsWindow((current) =>
        JSON.stringify(current) === JSON.stringify(fresh) ? current : fresh
      )
    }
    void reconcile()
    const offState = window.videorc?.onCaptionsWindowState?.((state) => setCaptionsWindow(state))
    return () => {
      cancelled = true
      offState?.()
    }
  }, [])
  useEffect(() => {
    void window.videorc?.pushCaptionSnapshot?.({
      lines: captionLines,
      status: captionsStatus,
      styleId: captureConfig.captions.styleId,
      position: captureConfig.captions.position,
      textSize: captureConfig.captions.textSize
    })
  }, [captionLines, captionsStatus, captureConfig.captions])
  const openCaptionsWindow = useCallback(async () => {
    await window.videorc
      ?.pushCaptionSnapshot?.({
        // Plan 191: the latest lines through the ref, so a caption partial
        // does not re-create this (and toggleCaptionsWindow, core and the
        // shell with it). The effect above pushes every change anyway.
        lines: captionLinesRef.current,
        status: captionsStatus,
        styleId: captureConfig.captions.styleId,
        position: captureConfig.captions.position,
        textSize: captureConfig.captions.textSize
      })
      .catch(() => {})
    await window.videorc?.openCaptionsWindow?.()
  }, [captionsStatus, captureConfig.captions])
  const closeCaptionsWindow = useCallback(async () => {
    await window.videorc?.closeCaptionsWindow?.()
  }, [])
  const toggleCaptionsWindow = useCallback(async () => {
    if (captionsWindow.open) {
      await closeCaptionsWindow()
      return
    }
    await openCaptionsWindow()
  }, [captionsWindow.open, closeCaptionsWindow, openCaptionsWindow])
  const [commentsWindow, setCommentsWindow] = useState<CommentsWindowState>(idleCommentsWindowState)
  // Overlay layout (plan 164): backend-owned, loaded on connect and pushed
  // to every window on change. A ref feeds the highlight and caption pushes
  // so a placement applies to the very next raster without re-creating the
  // relay listeners.
  const [overlayLayout, setOverlayLayoutState] = useState<OverlayLayout>(DEFAULT_OVERLAY_LAYOUT)
  const overlayLayoutRef = useRef<OverlayLayout>(DEFAULT_OVERLAY_LAYOUT)
  overlayLayoutRef.current = overlayLayout
  const commitOverlayLayout = useCallback((next: OverlayLayout) => {
    setOverlayLayoutState((current) => (overlayLayoutsEqual(current, next) ? current : next))
  }, [])
  // The layout itself: loaded on connect, pushed on change (`overlays.layout`).
  useEffect(() => {
    if (!client || wsStatus !== 'connected') return
    let cancelled = false
    void client
      .requestTyped('overlays.layout.get')
      .then((layout) => {
        if (!cancelled) commitOverlayLayout(layout)
      })
      // An older backend has no such method (or answers off-contract); the
      // shipped defaults stand.
      .catch(() => undefined)
    const off = client.on('overlays.layout', commitOverlayLayout)
    return () => {
      cancelled = true
      off()
    }
  }, [client, commitOverlayLayout, wsStatus])
  const setOverlayLayout = useCallback(
    async (layout: OverlayLayout): Promise<void> => {
      if (!client) throw offlineError()
      const saved = await client.requestTyped('overlays.layout.set', layout)
      commitOverlayLayout(saved)
    },
    [client, commitOverlayLayout]
  )
  // The streamer's corner pick lives in main (it must survive the Chat window
  // being closed). A ref, not state, feeds the highlight RPC so a pick applies
  // to the very next highlight without re-creating the relay listeners.
  const commentHighlightAnchorRef = useRef<CommentHighlightAnchor>(DEFAULT_COMMENT_HIGHLIGHT_ANCHOR)
  const moveLiveCommentHighlightRef = useRef<((anchor: CommentHighlightAnchor) => void) | null>(
    null
  )
  // The Stream Manager corner menu is a SNAP (plan 164, D11): it writes the
  // highlight rect on both orientations; the layout change then re-sends a
  // live card. A ref, so the relay listeners below never re-subscribe.
  const snapHighlightToAnchorRef = useRef<(anchor: CommentHighlightAnchor) => void>(() => {})
  snapHighlightToAnchorRef.current = (anchor) => {
    const current = overlayLayoutRef.current
    void setOverlayLayout({
      ...current,
      highlight: {
        ...current.highlight,
        horizontal: overlaySnapRect('highlight', 'horizontal', anchor),
        vertical: overlaySnapRect('highlight', 'vertical', anchor)
      }
    }).catch(() => {})
  }
  useEffect(() => {
    let cancelled = false
    const noteHighlightAnchor = (state: CommentsWindowState, move: boolean): void => {
      const anchor = normalizeCommentHighlightAnchor(state.highlightAnchor)
      if (anchor === commentHighlightAnchorRef.current) return
      commentHighlightAnchorRef.current = anchor
      // A pick writes the layout; the placement effect moves a live card.
      if (move) snapHighlightToAnchorRef.current(anchor)
    }
    const reconcile = async (): Promise<void> => {
      const fresh = await window.videorc?.getCommentsWindowState?.()
      if (!fresh || cancelled) {
        return
      }
      noteHighlightAnchor(fresh, false)
      setCommentsWindow((current) =>
        JSON.stringify(current) === JSON.stringify(fresh) ? current : fresh
      )
    }
    void reconcile()
    const offState = window.videorc?.onCommentsWindowState?.((state) => {
      noteHighlightAnchor(state, true)
      setCommentsWindow(state)
    })
    const offClear = window.videorc?.onCommentsClearRequest?.((command: CommentsClearCommand) => {
      void (async () => {
        if (!client) throw offlineError()
        if (liveChatSnapshotRef.current.sessionId !== command.sessionId) {
          throw new Error('That chat view is no longer the active livestream.')
        }
        return client.request<LiveChatSnapshot>('liveChat.clearLocal')
      })()
        .then(async (snapshot) => {
          await window.videorc?.pushCommentsClearResult?.({
            requestId: command.requestId,
            ok: true,
            value: snapshot
          })
        })
        .catch(async (error) => {
          await window.videorc?.pushCommentsClearResult?.({
            requestId: command.requestId,
            ok: false,
            error: error instanceof Error ? error.message : "Couldn't clear the chat view."
          })
        })
    })
    const offMarkerCreated = client?.on('session.marker.created', (marker) => {
      if (marker.source !== 'voice') return
      setLastVoiceMarker(marker)
      void import('../lib/marker-toast').then((module) => module.showMarkerToast(client, marker))
    })
    const offCloudMarkerCreated = client?.on('cloud.marker.created', (marker) => {
      if (marker.source !== 'voice') return
      setLastVoiceMarker(marker)
      void import('../lib/marker-toast').then((module) => module.showMarkerToast(client, marker))
    })
    const offMarkerChanged = client?.on('session.marker.changed', (changed) => {
      setLastVoiceMarker((previous) =>
        previous?.id === changed.markerId && changed.revision >= previous.revision
          ? changed.deleted
            ? null
            : (changed.marker ?? previous)
          : previous
      )
    })
    const offMarkerRefused = client?.on('session.marker.voice.refused', ({ message }) =>
      toast.error("Couldn't add the marker", { id: 'voice-marker-refused', description: message })
    )
    const offMarker = window.videorc?.onMarkerRequest?.((command) => {
      void (async () => {
        if (!client) throw offlineError()
        switch (command.action) {
          case 'screenHide':
          case 'screenShow': {
            const outcome = await runPrivacyRelay(
              command.action === 'screenHide' ? 'hide' : 'show',
              'you'
            )
            if (!outcome.ok) throw new Error(outcome.message)
            return { hidden: command.action === 'screenHide' }
          }
          case 'cloudCreate':
            return client.requestTyped('cloud.marker.create', command.params)
          case 'cloudGet':
            return client.requestTyped('cloud.marker.get', command.params)
          case 'cloudDelete':
            return client.requestTyped('cloud.marker.delete', command.params)
          case 'create':
            return client.requestTyped('session.marker.create', command.params)
          case 'get':
            return client.requestTyped('session.marker.get', command.params)
          case 'delete':
            return client.requestTyped('session.marker.delete', command.params)
        }
      })()
        .then((value) =>
          window.videorc?.pushMarkerResult?.({ requestId: command.requestId, ok: true, value })
        )
        .catch((error) =>
          window.videorc?.pushMarkerResult?.({
            requestId: command.requestId,
            ok: false,
            error: error instanceof Error ? error.message : "Couldn't save marker."
          })
        )
    })
    // Mark clip from the Stream Manager (plan 068 D6): the same relay shape
    // as clear, resolved with where the mark landed.
    const offClipMark = window.videorc?.onClipMarkRequest?.((command: ClipMarkCommand) => {
      void (async () => {
        if (!client) throw offlineError()
        if (
          !isActiveRecordingState(recordingRef.current.state) &&
          cloudStatusRef.current?.room?.phase !== 'open'
        ) {
          throw new Error("No session is running, so there's nothing to mark.")
        }
        // Plan 199: main checked the length (30, 60 or none).
        const { seconds } = command
        return client.request<ClipMarkedEvent>(
          'clip.mark',
          cloudStatusRef.current?.room?.phase === 'open'
            ? { seconds: seconds ?? 30, requestId: command.requestId }
            : seconds && { seconds }
        )
      })()
        .then(async (event) => {
          await window.videorc?.pushClipMarkResult?.({
            requestId: command.requestId,
            ok: true,
            value: event
          })
        })
        .catch(async (error) => {
          await window.videorc?.pushClipMarkResult?.({
            requestId: command.requestId,
            ok: false,
            error: error instanceof Error ? error.message : "Couldn't mark the clip."
          })
        })
    })
    // Banners from the Stream Manager (plan 186 S7): by id, quietly here; a
    // refusal's sentence goes back to the window that asked.
    const offBanner = window.videorc?.onBannerRequest?.(({ requestId, ...action }) => {
      void (async () => {
        if (!client) throw offlineError()
        const { runBannerAction } = await loadBannerRules()
        return runBannerAction(client, action, bannerListRef.current ?? NO_BANNERS)
      })()
        .catch((error: unknown) => ({ ok: false, message: ipcErrorMessage(error) }))
        .then(({ ok, message }) =>
          window.videorc?.pushBannerResult?.(
            ok
              ? { requestId, ok, value: true }
              : { requestId, ok, error: message || "Couldn't change the banner." }
          )
        )
    })
    return () => {
      cancelled = true
      offState?.()
      offClear?.()
      offClipMark?.()
      offBanner?.()
      offMarker?.()
      offMarkerCreated?.()
      offCloudMarkerCreated?.()
      offMarkerRefused?.()
      offMarkerChanged?.()
    }
  }, [client])
  const [lastVoiceMarker, setLastVoiceMarker] = useState<
    import('../../../shared/cloud-markers').TimelineMarker | null
  >(null)
  const [markerVoice, setMarkerVoice] = useState<{
    sessionId: string
    listening: import('@/lib/backend').CohostListening
  } | null>(null)
  useEffect(() => client?.on('session.marker.voice.status', setMarkerVoice), [client])
  useEffect(
    () =>
      client?.on('cloud.marker.voice.status', ({ showId, listening }) =>
        setMarkerVoice({ sessionId: showId, listening })
      ),
    [client]
  )
  // Backend-authoritative comment highlight. The renderer owns only the
  // temporary rasterization phase; `On stream` comes from the backend state.
  const [commentHighlightState, setCommentHighlightState] = useState<CommentHighlightState>({
    generation: 0,
    phase: 'idle'
  })
  const commentHighlightIntentRef = useRef(0)
  const [commentHighlightApplyingId, setCommentHighlightApplyingId] = useState<string | null>(null)
  const [commentHighlightFailure, setCommentHighlightFailure] = useState<{
    messageId: string
    reason: string
  } | null>(null)
  useEffect(() => {
    if (!commentHighlightFailure) return
    const timer = window.setTimeout(() => setCommentHighlightFailure(null), 5_000)
    return () => window.clearTimeout(timer)
  }, [commentHighlightFailure])
  const highlightedCommentId =
    commentHighlightState.phase === 'live' ? (commentHighlightState.messageId ?? null) : null

  const applyCommentHighlight = useCallback(
    async (
      message: LiveChatMessage,
      expectedSessionId: string | undefined,
      intent: number,
      // `alwaysSet` re-sends the message that is already live instead of reading
      // the repeat as "un-pin": a corner move re-places the card, and a phone
      // remote 'show' restarts its lifetime. `milestone` (plan 225 B6) draws
      // the milestone card for the row instead of its text.
      options?: { alwaysSet?: boolean; milestone?: CohostUtteranceMilestone }
    ): Promise<CommentHighlightState | null> => {
      if (!client) throw offlineError()
      const sessionId = expectedSessionId ?? liveChatSnapshot.sessionId
      if (!sessionId || message.sessionId !== sessionId) {
        throw new Error("That message doesn't belong to the active livestream.")
      }
      setCommentHighlightApplyingId(message.id)
      try {
        if (
          !options?.alwaysSet &&
          commentHighlightState.phase === 'live' &&
          commentHighlightState.messageId === message.id
        ) {
          let cleared: CommentHighlightState
          try {
            cleared = await client.request<CommentHighlightState>('comments.highlight.clear')
          } catch (error) {
            const failurePolicy = await loadCommandFailurePolicy()
            if (failurePolicy.failureCode(error) !== 'request-outcome-unknown') throw error
            const authoritative = await client
              .request<CommentHighlightState>('comments.highlight.status', undefined, {
                timeoutMs: COMMENTS_HIGHLIGHT_TIMING_CONTRACT.reconciliationMs
              })
              .catch(() => null)
            if (!failurePolicy.commentHighlightClearFailureCanReconcile(error, authoritative)) {
              throw error
            }
            cleared = authoritative!
          }
          return commentHighlightIntentRef.current === intent ? cleared : null
        }
        const streamVideo =
          cloudStatusRef.current?.room?.phase === 'open'
            ? { width: 1920, height: 1080 }
            : streamOutputVideoSettings(
                captureConfig.video,
                captureConfig.streamEnabled ? captureConfig.streaming : undefined
              )
        // Plan 260 S1.2: the backend draws the card (or the milestone card)
        // from the message it holds; the renderer caches the files it reads
        // first and names the canvas it sized the card for.
        const milestone = options?.milestone
        const { commentHighlightImageUrls } = await import('@/lib/comment-highlight-layout')
        await warmChatImages(
          milestone
            ? milestone.avatarUrl
              ? [milestone.avatarUrl]
              : []
            : commentHighlightImageUrls(message)
        )
        if (commentHighlightIntentRef.current !== intent) return null
        // The streamer's placement (plan 164): the card wraps to the rect's
        // width on each canvas and the backend blits it inside that rect.
        const highlightLayout = overlayLayoutRef.current.highlight
        const rect =
          highlightLayout[overlayOrientationForCanvas(streamVideo.width, streamVideo.height)]
        const verticalRect = highlightLayout.vertical
        const personaName = cohostSettingsRef.current?.persona.name ?? null
        let state: CommentHighlightState
        try {
          state = await client.request<CommentHighlightState>('comments.highlight.set', {
            sessionId,
            messageId: message.id,
            anchor: commentHighlightAnchorRef.current,
            rect,
            verticalRect,
            canvasWidth: streamVideo.width,
            canvasHeight: streamVideo.height,
            ...(milestone
              ? {
                  milestone: {
                    name: milestone.name,
                    label: milestone.label,
                    platform: milestone.platform,
                    ...(milestone.avatarUrl ? { avatarUrl: milestone.avatarUrl } : {}),
                    ...(personaName ? { personaName } : {})
                  }
                }
              : {})
          } satisfies SetCommentHighlightParams)
        } catch (error) {
          const failurePolicy = await loadCommandFailurePolicy()
          if (failurePolicy.failureCode(error) !== 'request-outcome-unknown') throw error
          const authoritative = await client
            .request<CommentHighlightState>('comments.highlight.status', undefined, {
              timeoutMs: COMMENTS_HIGHLIGHT_TIMING_CONTRACT.reconciliationMs
            })
            .catch(() => null)
          if (
            !failurePolicy.commentHighlightSetFailureCanReconcile(
              error,
              sessionId,
              message.id,
              authoritative
            )
          ) {
            throw error
          }
          state = authoritative!
        }
        return commentHighlightIntentRef.current === intent ? state : null
      } finally {
        if (commentHighlightIntentRef.current === intent) {
          setCommentHighlightApplyingId(null)
        }
      }
    },
    [captureConfig, client, commentHighlightState, liveChatSnapshot.sessionId]
  )

  const publishCommentHighlightState = useCallback((state: CommentHighlightState): void => {
    setCommentHighlightState(state)
    void window.videorc?.pushCommentHighlightState?.(state)
  }, [])

  const toggleCommentHighlight = useCallback(
    (message: LiveChatMessage): void => {
      const intent = ++commentHighlightIntentRef.current
      setCommentHighlightFailure(null)
      void applyCommentHighlight(message, undefined, intent)
        .then((state) => {
          if (!state || commentHighlightIntentRef.current !== intent) return
          setCommentHighlightFailure(null)
          publishCommentHighlightState(state)
        })
        .catch(async (error) => {
          if (commentHighlightIntentRef.current !== intent) return
          setCommentHighlightFailure({
            messageId: message.id,
            reason: error instanceof Error ? error.message : 'Highlight failed.'
          })
          const authoritative = await client
            ?.request<CommentHighlightState>('comments.highlight.status')
            .catch(() => null)
          if (authoritative) publishCommentHighlightState(authoritative)
        })
    },
    [applyCommentHighlight, client, publishCommentHighlightState]
  )

  // Placement changed while a card is live (plan 164): the same re-send.
  const highlightPlacementKey = JSON.stringify([
    overlayLayout.highlight.horizontal,
    overlayLayout.highlight.vertical
  ])
  const highlightPlacementSeenRef = useRef(highlightPlacementKey)
  useEffect(() => {
    if (highlightPlacementSeenRef.current === highlightPlacementKey) return
    highlightPlacementSeenRef.current = highlightPlacementKey
    moveLiveCommentHighlightRef.current?.(commentHighlightAnchorRef.current)
  }, [highlightPlacementKey])

  // Corner changed while a card is live: re-send the same message so it moves.
  // The backend TTL restarts, which suits an adjustment the streamer is watching.
  moveLiveCommentHighlightRef.current = () => {
    if (commentHighlightState.phase !== 'live') return
    const message = liveChatSnapshotRef.current.messages.find(
      (candidate) =>
        candidate.id === commentHighlightState.messageId &&
        candidate.sessionId === commentHighlightState.sessionId
    )
    if (!message) return
    const intent = ++commentHighlightIntentRef.current
    void applyCommentHighlight(message, commentHighlightState.sessionId, intent, {
      alwaysSet: true
    })
      .then((state) => {
        if (state && commentHighlightIntentRef.current === intent) {
          publishCommentHighlightState(state)
        }
      })
      .catch(async () => {
        // The card stays where the backend says it is; never guess.
        const authoritative = await client
          ?.request<CommentHighlightState>('comments.highlight.status')
          .catch(() => null)
        if (authoritative && commentHighlightIntentRef.current === intent) {
          publishCommentHighlightState(authoritative)
        }
      })
  }

  useEffect(() => {
    const off = window.videorc?.onCommentHighlightRequest?.((command: CommentHighlightCommand) => {
      const intent = ++commentHighlightIntentRef.current
      setCommentHighlightFailure(null)
      const message = liveChatSnapshot.messages.find(
        (candidate) =>
          candidate.id === command.messageId && candidate.sessionId === command.sessionId
      )
      void (
        message
          ? applyCommentHighlight(
              message,
              command.sessionId,
              intent,
              command.milestone ? { milestone: command.milestone } : undefined
            )
          : Promise.reject(new Error('The selected live message is no longer available.'))
      )
        .then(async (state) => {
          if (!state) {
            throw new Error('A newer highlight replaced this request.')
          }
          if (commentHighlightIntentRef.current === intent) {
            publishCommentHighlightState(state)
          }
          await window.videorc?.pushCommentHighlightResult?.({
            requestId: command.requestId,
            ok: true,
            value: state
          })
        })
        .catch(async (error) => {
          if (commentHighlightIntentRef.current === intent) {
            setCommentHighlightFailure({
              messageId: command.messageId,
              reason: error instanceof Error ? error.message : 'Highlight failed.'
            })
          }
          const authoritative = await client
            ?.request<CommentHighlightState>('comments.highlight.status')
            .catch(() => null)
          if (authoritative && commentHighlightIntentRef.current === intent) {
            publishCommentHighlightState(authoritative)
          }
          await window.videorc?.pushCommentHighlightResult?.({
            requestId: command.requestId,
            ok: false,
            error: error instanceof Error ? error.message : 'Highlight failed.'
          })
        })
    })
    return off
  }, [applyCommentHighlight, client, liveChatSnapshot.messages, publishCommentHighlightState])

  useEffect(() => {
    const off = window.videorc?.onChatSendRequest?.((command: CommentsSendCommand) => {
      void (async () => {
        if (!client) throw offlineError()
        return client.request<CommentsSendOperation>('liveChat.send', {
          operationId: command.operationId,
          sessionId: command.sessionId,
          text: command.text,
          // Co-host reply: the engine marks the question answered on a
          // terminal sent/partial phase, so the pane clears itself.
          ...(command.inReplyToQuestionId
            ? { inReplyToQuestionId: command.inReplyToQuestionId }
            : {}),
          ...(Array.isArray(command.destinationIds)
            ? { destinationIds: command.destinationIds }
            : {})
        })
      })()
        .then(async (operation) => {
          await window.videorc?.pushChatSendResult?.({
            requestId: command.requestId,
            ok: true,
            value: operation
          })
        })
        .catch(async (error) => {
          const failurePolicy = await loadCommandFailurePolicy()
          if (failurePolicy.failureCode(error) === 'request-outcome-unknown') {
            const reconciled = await client
              ?.request<CommentsSendOperation[]>(
                'liveChat.sendOperations.list',
                { sessionId: command.sessionId },
                { timeoutMs: COMMENTS_SEND_TIMING_CONTRACT.reconciliationMs }
              )
              .then((operations) =>
                operations.find((operation) => operation.id === command.operationId)
              )
              .catch(() => undefined)
            if (failurePolicy.commentsSendFailureCanReconcile(error, command, reconciled)) {
              await window.videorc?.pushChatSendResult?.({
                requestId: command.requestId,
                ok: true,
                value: reconciled
              })
              return
            }
          }
          await window.videorc?.pushChatSendResult?.({
            requestId: command.requestId,
            ok: false,
            error: error instanceof Error ? error.message : 'Send failed.'
          })
        })
    })
    return off
  }, [client])

  const refreshLiveChatSnapshotForComments = useCallback(async (): Promise<void> => {
    if (!client) {
      return
    }
    const stateRevisionAtStart = liveChatStateRevisionRef.current
    const replacementRevisionAtStart = liveChatReplacementRevisionRef.current
    const snapshot = await client.request<LiveChatSnapshot>('liveChat.status')
    if (
      !commentsRefreshRevisionIsCurrent(
        replacementRevisionAtStart,
        liveChatReplacementRevisionRef.current
      )
    ) {
      return
    }
    const currentSnapshotAtCommit = liveChatSnapshotRef.current
    const stateChangedDuringStatus = !commentsRefreshRevisionIsCurrent(
      stateRevisionAtStart,
      liveChatStateRevisionRef.current
    )
    const next = reconcileLiveChatRecovery(
      snapshot,
      currentSnapshotAtCommit,
      stateChangedDuringStatus ? currentSnapshotAtCommit.messages : [],
      stateChangedDuringStatus
    )
    replaceLiveChatSnapshotState(next)
    const installedReplacementRevision = liveChatReplacementRevisionRef.current
    const sendOperationRevisionAtStart = liveChatSendOperationRevisionRef.current
    const operationsResult = next.sessionId
      ? await requestLiveChatSendOperations(() =>
          client.request<CommentsSendOperation[]>('liveChat.sendOperations.list', {
            sessionId: next.sessionId
          })
        )
      : successfulEmptyLiveChatSendOperationsQuery()
    if (
      !commentsRefreshRevisionIsCurrent(
        installedReplacementRevision,
        liveChatReplacementRevisionRef.current
      )
    ) {
      return
    }
    const currentSnapshot = liveChatSnapshotRef.current
    if (currentSnapshot.sessionId !== next.sessionId) return
    const latestSendOperation = applyLiveChatSendOperationsQuery(
      operationsResult,
      next.sessionId,
      sendOperationRevisionAtStart
    )
    await publishLiveCommentsSnapshot({
      mode: { kind: 'live' },
      snapshot: currentSnapshot,
      latestSendOperation
    })
  }, [
    applyLiveChatSendOperationsQuery,
    client,
    publishLiveCommentsSnapshot,
    replaceLiveChatSnapshotState
  ])
  const openCommentsWindow = useCallback(async () => {
    await refreshLiveChatSnapshotForComments().catch(() => {})
    await window.videorc?.setCommentsViewMode?.({ kind: 'live' })
    await window.videorc?.openCommentsWindow?.()
    await refreshLiveChatSnapshotForComments().catch(() => {})
  }, [refreshLiveChatSnapshotForComments])
  const openCommentsWindowRef = useRef(openCommentsWindow)
  openCommentsWindowRef.current = openCommentsWindow
  const closeCommentsWindow = useCallback(async () => {
    await window.videorc?.closeCommentsWindow?.()
  }, [])
  const toggleCommentsWindow = useCallback(async () => {
    await refreshLiveChatSnapshotForComments().catch(() => {})
    await window.videorc?.setCommentsViewMode?.({ kind: 'live' })
    await window.videorc?.toggleCommentsWindow?.()
    await refreshLiveChatSnapshotForComments().catch(() => {})
  }, [refreshLiveChatSnapshotForComments])
  const setCommentsWindowAlwaysOnTop = useCallback(async (alwaysOnTop: boolean) => {
    await window.videorc?.setCommentsWindowAlwaysOnTop?.(alwaysOnTop)
  }, [])
  const setCommentsWindowHiddenFromStream = useCallback(async (hidden: boolean) => {
    await window.videorc?.setCommentsWindowHiddenFromStream?.(hidden)
  }, [])
  const openSessionCommentsWindowRef = useRef<
    ((sessionId: string, title: string, startedAt: string) => Promise<void>) | null
  >(null)
  const openSessionCommentsWindow = useCallback(
    async (sessionId: string, title: string, startedAt: string): Promise<void> => {
      const context = { action: 'open', object: "this stream's chat" }
      if (!client) {
        toastOffline(context)
        return
      }
      try {
        // Plan 220 S1.6a: the backend reads (and caches) the transcript and
        // its saved stats in one call.
        const history = await client.requestTyped('sessions.comments.history', { sessionId })
        const messages = history.messages.slice(-MAX_LIVE_CHAT_VIEW_MESSAGES)
        const snapshot = applyLiveChatSnapshot({
          sessionId,
          providers: [],
          messages,
          unreadCount: messages.length,
          updatedAt: new Date().toISOString()
        })
        await publishLiveCommentsSnapshot({
          mode: { kind: 'history', sessionId, title, startedAt },
          snapshot,
          latestSendOperation: history.latestSendOperation,
          history: {
            viewers: history.viewers,
            audience: history.audience,
            chatTotals: history.chatTotals
          }
        })
        await window.videorc?.setCommentsViewMode?.({
          kind: 'history',
          sessionId,
          title,
          startedAt
        })
        await window.videorc?.openCommentsWindow?.()
      } catch (error) {
        toastUserError(error, context, {
          id: `session-chat:${sessionId}`,
          action: {
            label: 'Retry',
            onClick: () => void openSessionCommentsWindowRef.current?.(sessionId, title, startedAt)
          }
        })
      }
    },
    [client, publishLiveCommentsSnapshot]
  )
  openSessionCommentsWindowRef.current = openSessionCommentsWindow
  const [streamMetadataDraft, setStreamMetadataDraft] = useState<StreamMetadataDraft | null>(null)
  const [streamMetadataValidation, setStreamMetadataValidation] =
    useState<StreamMetadataValidation | null>(null)
  const [streamOutputTopologyPreflight, setStreamOutputTopologyPreflight] =
    useState<StreamOutputTopologyPreflight>({ state: 'not-requested' })
  const streamOutputTopologyPreflightRef = useRef<StreamOutputTopologyPreflight>({
    state: 'not-requested'
  })
  const streamOutputTopologyProbeGenerationRef = useRef(0)
  const streamOutputTopologyProbeInFlightRef = useRef<{
    client: BackendClient
    requestKey: string
    controller: AbortController
    promise: Promise<StreamOutputTopologyProbeResult>
  } | null>(null)
  const commitStreamOutputTopologyPreflight = useCallback((next: StreamOutputTopologyPreflight) => {
    streamOutputTopologyPreflightRef.current = next
    setStreamOutputTopologyPreflight(next)
  }, [])
  // Declared up here because the Go Live output plan reads it (plan 090 D2);
  // the check itself is driven further down.
  const [performanceCheck, setPerformanceCheck] = useState<PerformanceCheckState>()
  // Split requests this backend has rejected. The ref is the synchronous
  // authority for an in-progress Go Live; the state re-plans the idle check.
  const [rejectedStreamOutputSplitKeys, setRejectedStreamOutputSplitKeys] = useState<
    ReadonlySet<string>
  >(() => new Set())
  const rejectedStreamOutputSplitKeysRef = useRef<ReadonlySet<string>>(
    rejectedStreamOutputSplitKeys
  )
  const streamOutputTopologySessionResultsRef = useRef(
    new Map<string, StreamOutputTopologyProbeResult>()
  )
  const commitRejectedStreamOutputSplitKeys = useCallback((next: ReadonlySet<string>) => {
    rejectedStreamOutputSplitKeysRef.current = next
    setRejectedStreamOutputSplitKeys(next)
  }, [])
  const [goLivePreflight, setGoLivePreflight] = useState<GoLivePreflight | null>(null)
  const [goLiveConfirmationOpen, setGoLiveConfirmationOpen] = useState(false)
  // Plan 209 review fix 10: an agent's Go Live reads it when it confirms.
  const dialogOpenRef = useRef(false)
  dialogOpenRef.current = goLiveConfirmationOpen
  const [goLiveConfirmationPending, setGoLiveConfirmationPending] = useState(false)
  const [goLivePartialSetup, setGoLivePartialSetup] = useState<GoLivePartialSetup | null>(null)
  const [suppressCaptionsChoice, setSuppressCaptionsForSession] = useState(false)
  const suppressCaptionsChoiceRef = useRef(suppressCaptionsChoice)
  suppressCaptionsChoiceRef.current = suppressCaptionsChoice
  const [runtimeInfo, setRuntimeInfo] = useState<RuntimeInfo | null>(null)
  // Smoke runs take no first camera or microphone on their own (incident
  // 2026-12-09); read by every source reconcile.
  const withholdDeviceDefaults = deviceDefaultsWithheld(runtimeInfo, import.meta.env.DEV)
  const withholdDeviceDefaultsRef = useRef(withholdDeviceDefaults)
  withholdDeviceDefaultsRef.current = withholdDeviceDefaults
  // The smoke hooks that pick a camera or microphone by id or name
  // (`__videorcSmokeScenePresets.camera`, `.configure`,
  // `.roomMicrophoneSelect`) take only fixtures in such a run.
  const refuseRealSmokeSources = useCallback(
    (sources: Readonly<Record<string, unknown>> | null | undefined): void => {
      if (!withholdDeviceDefaultsRef.current) return
      const refusal = configuredSourcesRefusal(
        sources,
        fixtureDeviceNames(deviceListRef.current.devices)
      )
      if (refusal) throw new Error(refusal)
    },
    []
  )
  // Plan 214 E: Videorc Camera's status, switch and actions, in its own context.
  const virtualCamera = useVirtualCameraController(client, wsStatus, runtimeInfo)
  // Plan 255: the SRT input setting and its camera's status, unknown until
  // its controller's chunk lands.
  const srtInputStateRef = useRef<SrtInputState | null>(null)
  const [srtInput, setSrtInput] = useState<SrtInputControls | null>(null)
  const [SrtInputHost, setSrtInputHost] = useState<typeof SrtInputHostChunk.SrtInputHost | null>(
    () => srtInputHostChunk?.SrtInputHost ?? null
  )
  useEffect(() => {
    if (wsStatus !== 'connected' || SrtInputHost) return
    void loadSrtInputHost()
      .then((chunk) => setSrtInputHost(() => chunk.SrtInputHost))
      .catch((error: unknown) => console.warn('[srt-input] load failed', error))
  }, [wsStatus, SrtInputHost])
  // Linux can't caption at all (no native microphone path): every session
  // skips captions there, as if "Continue without captions" were chosen.
  const captionsPlatformUnavailable = captionsPlatformUnavailableReason(runtimeInfo?.platform)
  const suppressCaptionsForSession = suppressCaptionsChoice || captionsPlatformUnavailable !== null
  // "Go live without …" for this attempt only (plan 174 S3.4, B-8).
  const [goLiveExcludedTargetIds, setGoLiveExcludedTargetIds] = useState<readonly string[]>([])
  const goLiveExcludedTargetIdsRef = useRef<readonly string[]>([])
  const commitGoLiveExclusions = useCallback((next: readonly string[]) => {
    goLiveExcludedTargetIdsRef.current = next
    setGoLiveExcludedTargetIds(next)
  }, [])
  const [goLivePhase, setGoLivePhase] = useState<GoLivePhase | null>(null)
  // Plan 174 S3.1: the intent behind the starting or running session, so
  // the captions runtime reads what the session does rather than the saved
  // mode; null once it ends or when another client started it.
  const [activeStartIntent, setActiveStartIntent] = useState<SessionStartIntent | null>(null)
  // B-16: the backend said the stop overran its finalize window; cleared by
  // the next status that is not `stopping`.
  const [stopOverrun, setStopOverrun] = useState(false)
  // B-7: one Go Live preflight at a time, from the first click.
  const openGoLiveConfirmationInFlightRef = useRef<Promise<void> | null>(null)
  const captionReadinessForIntent = useCallback(
    (intent: SessionStartIntent) => {
      const config = captureConfigForIntent(captureConfig, intent)
      const streamVideos = streamOutputVideosForTargets(
        config.video,
        config.streamEnabled ? config.streaming : undefined,
        providerStreamOutputPlanOptions(config)
      ).map(({ video }) => video)
      return captionSessionOutputReadiness({
        burnTarget: config.captions.burnTarget,
        recordEnabled: config.recordEnabled,
        streamEnabled: config.streamEnabled,
        recordingVideo: config.video,
        streamVideos
      })
    },
    [captureConfig]
  )
  const captionOutputReadiness = useMemo(
    () =>
      captionReadinessForIntent(
        remoteOutputIntent({
          sessionActive: isActiveRecordingState(recording.state),
          startIntent: activeStartIntent,
          status: recording,
          config: captureConfig,
          previous: null
        })
      ),
    [activeStartIntent, captionReadinessForIntent, captureConfig, recording]
  )
  // The Go Live dialog asks about a Go Live, whatever the saved mode is.
  const goLiveCaptionOutputReadiness = useMemo(
    () => captionReadinessForIntent(livestreamIntent(captureConfig.recordEnabled)),
    [captionReadinessForIntent, captureConfig.recordEnabled]
  )
  const goLiveCaptionsReadiness = useMemo(
    () =>
      decideGoLiveCaptionsReadiness({
        persistedEnabled: captureConfig.captions.enabled && cloudStatus?.room?.phase !== 'open',
        suppressForSession: suppressCaptionsForSession,
        capabilities: aiCapabilities,
        outputReadiness: goLiveCaptionOutputReadiness,
        platformUnavailable: captionsPlatformUnavailable
      }),
    [
      aiCapabilities,
      goLiveCaptionOutputReadiness,
      cloudStatus?.room?.phase,
      captureConfig.captions.enabled,
      suppressCaptionsForSession,
      captionsPlatformUnavailable
    ]
  )
  const continueGoLiveWithoutCaptions = useCallback(() => setSuppressCaptionsForSession(true), [])
  const [previewUrl, setPreviewUrl] = useState<string | null>(null)
  const [previewLoading, setPreviewLoading] = useState(false)
  const [previewLiveStatus, setPreviewLiveStatus] = useState<PreviewLiveStatus>({
    state: 'unavailable',
    source: 'unavailable',
    transport: 'unavailable',
    backing: 'none',
    message: "Live preview isn't running."
  })
  const [previewSurfaceStatus, setPreviewSurfaceStatus] =
    useState<PreviewSurfaceStatus>(idlePreviewSurfaceStatus)
  const [previewCameraStatus, setPreviewCameraStatus] =
    useState<PreviewCameraStatus>(idlePreviewCameraStatus)
  const [previewCameraLowFrameRate, setPreviewCameraLowFrameRate] =
    useState<CameraLowFrameRate | null>(null)
  const [previewScreenStatus, setPreviewScreenStatus] =
    useState<PreviewScreenStatus>(idlePreviewScreenStatus)
  // Linux: the portal source whose share this run granted (Clips waits for it).
  const [portalShareGrantedSourceId, setPortalShareGrantedSourceId] = useState<string | null>(null)
  const [scene, setScene] = useState<Scene | null>(null)
  // Plan 216 B2: changes only when a source's picture size does (a display
  // swap, a camera format), never on a status tick.
  const [sourcePictureSizes, setSourcePictureSizes] =
    useState<SourcePictureSizes>(NO_SOURCE_PICTURE_SIZES)
  const transformSceneRef = useRef<Scene | null>(null)
  const [sceneEditMode, setSceneEditMode] = useState(false)
  const [selectedSceneSourceId, setSelectedSceneSourceId] = useState<string | null>(null)
  const [audioMeter, setAudioMeter] = useState<AudioMeterResult | null>(null)
  const audioMeterRef = useRef<AudioMeterResult | null>(null)
  const audioMeterSampleGenerationRef = useRef(0)
  // A fresh mic grant can defer its backend restart until capture becomes idle.
  // Remember the pre-grant client so proof can run only on the replacement.
  const [pendingMicrophonePermissionProof, setPendingMicrophonePermissionProof] = useState<
    | (MicrophonePermissionProof & {
        retry: number
      })
    | null
  >(null)
  audioMeterRef.current = audioMeter
  const [audioMeterLoading, setAudioMeterLoading] = useState(false)
  // The OS's exact camera/mic access state (Electron getMediaAccessStatus).
  // This distinguishes never-asked from denied on macOS and is the only
  // truthful privacy-toggle signal on Windows.
  const [mediaAccess, setMediaAccess] = useState<MediaAccessSnapshot | null>(null)
  const mediaAccessRef = useRef<MediaAccessSnapshot | null>(null)
  const permissionGrantBoundariesRef = useRef<
    Partial<Record<SystemPermissionPane, MicrophonePermissionProof>>
  >({})
  const [pendingPermissionPane, setPendingPermissionPane] = useState<SystemPermissionPane | null>(
    null
  )
  const [permissionProofs, setPermissionProofs] = useState<
    Partial<Record<SystemPermissionPane, MicrophonePermissionProof>>
  >({})
  // Retain inputs for the last chip, never a stored Waiting/Reopen state.
  const [permissionEvidenceBeforeGrant, setPermissionEvidenceBeforeGrant] = useState<Pick<
    Parameters<typeof systemAccessRows>[0],
    'deviceList' | 'audioMeter' | 'platform' | 'mediaAccess' | 'pendingPane'
  > | null>(null)
  const [lastPermissionStates, setLastPermissionStates] = useState<
    SystemAccessContext['lastKnownStates']
  >({})
  useEffect(() => {
    if (!permissionEvidenceBeforeGrant) {
      setLastPermissionStates({})
      return
    }
    let cancelled = false
    void import('@/lib/system-access')
      .then(({ systemAccessRows }) => {
        if (cancelled) return
        setLastPermissionStates(
          Object.fromEntries(
            systemAccessRows(permissionEvidenceBeforeGrant).map((row) => [row.id, row.state])
          )
        )
      })
      .catch(() => undefined)
    return () => {
      cancelled = true
    }
  }, [permissionEvidenceBeforeGrant])
  const notePermissionRestart = useCallback(
    (pane: SystemPermissionPane, proof: MicrophonePermissionProof) => {
      permissionGrantBoundariesRef.current[pane] = proof
      setPermissionProofs((current) => ({ ...current, [pane]: proof }))
    },
    []
  )
  const screenGrantStale =
    !permissionEvidenceClient ||
    Boolean(
      permissionProofs['screen-recording'] &&
      !isReplacementPermissionClient(permissionEvidenceClient, permissionProofs['screen-recording'])
    )
  const captureRestarting = Object.values(permissionProofs).some(
    (proof) => !isReplacementPermissionClient(permissionEvidenceClient, proof)
  )
  useEffect(() => {
    if (
      !Object.values(permissionProofs).some((proof) =>
        isReplacementPermissionClient(permissionEvidenceClient, proof)
      )
    )
      return
    setPermissionProofs((current) =>
      Object.fromEntries(
        Object.entries(current).filter(
          ([, proof]) => !isReplacementPermissionClient(permissionEvidenceClient, proof)
        )
      )
    )
  }, [permissionEvidenceClient, permissionProofs])
  const systemAccessContext = useMemo<SystemAccessContext>(
    () => ({
      pendingPane: pendingPermissionPane,
      captureRestarting,
      screenGrantStale,
      lastKnownStates: lastPermissionStates
    }),
    [pendingPermissionPane, captureRestarting, screenGrantStale, lastPermissionStates]
  )
  const systemAccessContextRef = useRef(systemAccessContext)
  systemAccessContextRef.current = systemAccessContext
  const permissionPlatformRef = useRef(runtimeInfo?.platform)
  permissionPlatformRef.current = runtimeInfo?.platform
  const pendingPermissionPaneRef = useRef(pendingPermissionPane)
  pendingPermissionPaneRef.current = pendingPermissionPane
  const permissionEvidenceClientRef = useRef(permissionEvidenceClient)
  permissionEvidenceClientRef.current = permissionEvidenceClient
  const refreshMediaAccess = useCallback(async (): Promise<MediaAccessSnapshot | null> => {
    const bridge = window.videorc?.getMediaAccessStatus
    if (!bridge) {
      return null
    }
    try {
      const snapshot = await bridge()
      const previous = mediaAccessRef.current
      if (previous && permissionPlatformRef.current === 'darwin') {
        const newlyGranted = (['screen-recording', 'camera', 'microphone'] as const).filter(
          (pane) =>
            ['not-determined', 'denied', 'restricted'].includes(
              mediaAccessStatusForPane(previous, pane) ?? ''
            ) && mediaAccessStatusForPane(snapshot, pane) === 'granted'
        )
        if (newlyGranted.length > 0) {
          // An action may have begun before this grant. Its decision after
          // the await must see the new restart boundary in the same turn.
          systemAccessContextRef.current = {
            ...systemAccessContextRef.current,
            captureRestarting: true,
            screenGrantStale:
              newlyGranted.includes('screen-recording') ||
              systemAccessContextRef.current.screenGrantStale
          }
          setPermissionEvidenceBeforeGrant({
            deviceList: deviceListRef.current,
            audioMeter: audioMeterRef.current,
            platform: permissionPlatformRef.current,
            mediaAccess: previous,
            pendingPane: pendingPermissionPaneRef.current
          })
          setPermissionProofs((current) => {
            const next = { ...current }
            for (const pane of newlyGranted)
              next[pane] ??= permissionGrantBoundariesRef.current[pane] ?? {
                previousClient: permissionEvidenceClientRef.current
              }
            return next
          })
        }
      }
      setPermissionProofs((current) => {
        const revoked = Object.keys(current).filter(
          (pane) => mediaAccessStatusForPane(snapshot, pane as SystemPermissionPane) !== 'granted'
        )
        if (revoked.length === 0) return current
        const next = { ...current }
        for (const pane of revoked) delete next[pane as SystemPermissionPane]
        return next
      })
      for (const pane of ['screen-recording', 'camera', 'microphone'] as const) {
        if (mediaAccessStatusForPane(snapshot, pane) !== 'granted') {
          const previousClient = clientRef.current
          permissionGrantBoundariesRef.current[pane] = {
            previousClient,
            ...(previousClient ? { staleBackend: previousClient.connection } : {})
          }
        }
      }
      mediaAccessRef.current = snapshot
      setPendingPermissionPane((pane) =>
        pane && mediaAccessStatusForPane(snapshot, pane) === 'granted' ? null : pane
      )
      setMediaAccess(snapshot)
      return snapshot
    } catch {
      // Non-fatal: callers retain the last exact snapshot and the rows fall
      // back to backend device/meter evidence when none has ever loaded.
      return null
    }
  }, [])
  // Cloud-AI consent is a durable preference, not a per-launch answer: a
  // consent that silently reset to off on every launch left cloud AI doing
  // nothing with no visible reason (2026-07-11 report).
  const [aiConsent, setAiConsentState] = useState(
    () => uiSettingsStorage().getItem(AI_CONSENT_STORAGE_KEY) === '1'
  )
  const setAiConsent = useCallback((consent: boolean) => {
    setAiConsentState(consent)
    uiSettingsStorage().setItem(AI_CONSENT_STORAGE_KEY, consent ? '1' : '0')
  }, [])
  const [startRequestPending, setStartRequestPending] = useState(false)
  const [stopRequestPending, setStopRequestPending] = useState(false)
  // Plan 174 S0.1: the End livestream question in flight, and when a global
  // hotkey was last armed for its second press.
  const [stopConfirmation, setStopConfirmation] = useState<SessionStopConfirmation | null>(null)
  const endLivestreamArmedAtRef = useRef<number | null>(null)
  const [screenImportPhase, setScreenImportPhase] = useState<TakeoverImportPhase>('idle')
  const screenImportPending = screenImportPhase !== 'idle'
  const [pendingScreenImports, setPendingScreenImports] = useState<readonly ResourceSelection[]>([])
  // Read by the connection-drop toast: committed state only, so a render
  // React throws away can't change the count it reports.
  const pendingScreenImportsRef = useRef(pendingScreenImports)
  useLayoutEffect(() => {
    pendingScreenImportsRef.current = pendingScreenImports
  }, [pendingScreenImports])
  // Made on the first takeover import, from the lazy takeover-import module.
  const screenImporter = useRef<TakeoverImporter | null>(null)
  const screenListEventRevision = useRef(0)
  const activeScreenEventRevision = useRef(0)
  const [bannerImportPhase, setBannerImportPhase] = useState<BannerImportPhase>('idle')
  const [bannerImportKind, setBannerImportKind] = useState<BannerImportKind>('image')
  // Plan 232: where each showing HTML overlay stands. Empty until the
  // backend says otherwise, and empty again when the connection goes.
  const [htmlOverlayStatuses, setHtmlOverlayStatuses] =
    useState<readonly HtmlOverlayStatus[]>(NO_HTML_OVERLAY_STATUSES)
  // Made on the first banner import, from the lazy banner-import module.
  const bannerImporter = useRef<BannerImporter | null>(null)
  // Bumped by every `banners.changed`: the reliable full list wins over a
  // late reply, the way the takeover list does.
  const bannerListEventRevision = useRef(0)
  useEffect(() => {
    screenImporter.current?.reset()
    setScreenImportPhase('idle')
    bannerImporter.current?.reset()
    setBannerImportPhase('idle')
    if (wsStatus !== 'connected') setHtmlOverlayStatuses(NO_HTML_OVERLAY_STATUSES)
    setPendingScreenImports([])
    // The holders, not their values: an importer may be made after this effect.
    const screenImport = screenImporter
    const bannerImport = bannerImporter
    return () => {
      screenImport.current?.reset()
      bannerImport.current?.reset()
    }
  }, [client, wsStatus])
  const [streamMetadataSavePending, setStreamMetadataSavePending] = useState(false)
  const [supportBundleExportPending, setSupportBundleExportPending] = useState(false)

  const settingsRef = useRef(settings)
  settingsRef.current = settings
  // Plan 250: the notification store asks these two when something might pop
  // up. The store is a lazy chunk; nothing is published before this lands.
  useEffect(() => {
    void loadNotifications().then(({ notifications, startMainNotificationRelay }) => {
      notifications.configure({
        // A cloud room on air or recording has no local session, and is
        // live all the same (as for the watchdog, plan 249 S26).
        live: () =>
          sessionOwnsTransport(recordingRef.current) ||
          cloudRoomActivityFromCloudStatus(cloudStatusRef.current) !== null
      })
      // S8: the Stream Manager's bell reads a copy of the list through main.
      startMainNotificationRelay()
    })
  }, [])
  // Stable handle for callbacks that only need to READ the config (labels,
  // lookups) without re-creating themselves on every config change.
  const lastRecordingStateRef = useRef<RecordingStatus['state'] | null>(null)
  const lastSessionActivityRef = useRef<SessionRuntimeActivity>('recording')
  // The idle status tick that ends a session does not reliably carry the
  // finished session's id; remember the last one seen so the saved-toast
  // actions can target the right recording.
  const lastRecordingSessionIdRef = useRef<string | null>(null)
  // Quality-gate toast dedupe: the gate can re-emit an updated not-100 verdict for
  // the same session (fast assessment, then post-repair); one toast is enough.
  const qualityToastSessionsRef = useRef<Set<string>>(new Set())
  const recordingFailureSessionRef = useRef<string | null>(null)
  const microphoneInputLostSessionRef = useRef<string | null>(null)
  const sessionRuntimeEpochRef = useRef(0)
  const captureConfigRef = useRef(captureConfig)
  const [liveAudioProcessingApplied, setLiveAudioProcessingApplied] = useState<
    (LiveAudioProcessingValues & { sessionId: string }) | null
  >(null)
  const liveAudioProcessingAppliedRef = useRef<
    (LiveAudioProcessingValues & { sessionId: string }) | null
  >(null)
  const liveMicrophoneSettlementWaitersRef = useRef<
    Set<{
      sessionId: string
      microphoneMuted: boolean
      resolve: (applied: boolean) => void
    }>
  >(new Set())
  const commitLiveAudioProcessingApplied = useCallback(
    (next: LiveAudioProcessingValues & { sessionId: string }): void => {
      liveAudioProcessingAppliedRef.current = next
      setLiveAudioProcessingApplied((current) =>
        current?.sessionId === next.sessionId &&
        current.microphoneGainDb === next.microphoneGainDb &&
        current.microphoneMuted === next.microphoneMuted &&
        current.microphoneNoiseSuppression === next.microphoneNoiseSuppression
          ? current
          : next
      )
    },
    []
  )
  const settleLiveMicrophoneWaiters = useCallback(
    (sessionId: string, microphoneMuted: boolean, terminal: boolean): void => {
      for (const waiter of liveMicrophoneSettlementWaitersRef.current) {
        if (waiter.sessionId !== sessionId) continue
        if (waiter.microphoneMuted === microphoneMuted) {
          liveMicrophoneSettlementWaitersRef.current.delete(waiter)
          waiter.resolve(true)
        } else if (terminal) {
          liveMicrophoneSettlementWaitersRef.current.delete(waiter)
          waiter.resolve(false)
        }
      }
    },
    []
  )
  const failLiveMicrophoneWaiters = useCallback((sessionId?: string): void => {
    for (const waiter of liveMicrophoneSettlementWaitersRef.current) {
      if (sessionId && waiter.sessionId !== sessionId) continue
      liveMicrophoneSettlementWaitersRef.current.delete(waiter)
      waiter.resolve(false)
    }
  }, [])
  const liveAudioProcessingSyncRef = useRef<{
    token: object
    sessionId: string
    lastApplied: LiveAudioProcessingValues
    /** System audio as last sent to this session (start request or update);
     * null until known, and again after an update the session did not apply,
     * so it is sent again. Confirmation comes from `recording.status`. */
    systemAudioSent: LiveSystemAudioValues | null
    authoritative: boolean
    disabled: boolean
    queue: LatestWinsLiveAudioProcessingQueue
  } | null>(null)
  const liveAudioProcessingStartSnapshotRef =
    useRef<LiveAudioProcessingSessionStartSnapshot | null>(null)
  const liveAudioProcessingStartRequestInFlightRef = useRef(false)
  const windowsLiveAudioSmokeTelemetryRef = useRef<WindowsLiveAudioSmokeTelemetry>({
    requestedCount: 0,
    settledCount: 0,
    lastSettled: null
  })
  const layoutShortcutTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const sceneShortcutRequestedRef = useRef<string | null>(null)
  useEffect(
    () => () => {
      if (layoutShortcutTimerRef.current) clearTimeout(layoutShortcutTimerRef.current)
    },
    []
  )
  const latestRequestedLayoutRef = useRef<LayoutPreset | null>(null)
  const layoutIntentIdRef = useRef(Date.now())
  const layoutIntentAwaitingProofRef = useRef<number | null>(null)
  const latestLayoutTransactionCommitRef = useRef<LayoutTransactionSnapshot | null>(null)
  const skipNextConfigSceneReloadRef = useRef(false)
  // A reload the backend refused because a session held the slot tries again
  // through this tick (backoff in `sceneReloadRetryDelayMs`).
  const [sceneReloadRetryTick, setSceneReloadRetryTick] = useState(0)
  const sceneReloadRetryTimerRef = useRef<number | null>(null)
  const sceneReloadSupersededAttemptsRef = useRef(0)
  useEffect(() => {
    captureConfigRef.current = captureConfig
  }, [captureConfig])
  // Backend screen state is authoritative across commands, events, bootstrap,
  // and reconnects. Persist the ownership bit separately so a renderer reload
  // can still restore only the microphone mute introduced by the takeover.
  const takeoverMuteOwnershipRef = useRef(loadScreenTakeoverMuteOwnership())
  const commitActiveScreen = useCallback((screen: StreamScreen | null): void => {
    roomAudioRouting.takeover(screen !== null)
    if (cloudStatusRef.current?.room?.phase === 'open') {
      takeoverMuteOwnershipRef.current = null
      persistScreenTakeoverMuteOwnership(null)
      // D3: program gain owns takeover silence. Conversation and operator mute
      // are independent; clearing a takeover never writes microphone settings.
      setActiveScreen(screen)
      return
    }
    const transition = screenTakeoverMicrophoneTransition({
      active: screen !== null,
      microphoneMuted: captureConfigRef.current.audio.microphoneMuted,
      ownership: takeoverMuteOwnershipRef.current
    })
    takeoverMuteOwnershipRef.current = transition.ownership
    setActiveScreen(screen)
    const muteChanges =
      captureConfigRef.current.audio.microphoneMuted !== transition.microphoneMuted
    if (muteChanges) {
      captureConfigRef.current = {
        ...captureConfigRef.current,
        audio: {
          ...captureConfigRef.current.audio,
          microphoneMuted: transition.microphoneMuted
        }
      }
    }
    // Persist the mute in the same step as its ownership record; left to the
    // captureConfig effect, a quit between the two writes strands a muted
    // microphone with no takeover to release it. The record is what lets a
    // later launch release the mute, so a stored takeover mute never goes
    // without it: taking a mute writes the record first, releasing one writes
    // the restored config first.
    if (transition.ownership) {
      persistScreenTakeoverMuteOwnership(transition.ownership)
    }
    if (muteChanges) {
      try {
        uiSettingsStorage().setItem(
          STORAGE_KEYS.captureConfig,
          JSON.stringify(persistableCaptureConfig(captureConfigRef.current))
        )
      } catch {
        // Storage is best effort; the effect below writes the same value.
      }
    }
    if (!transition.ownership) {
      persistScreenTakeoverMuteOwnership(null)
    }
    if (muteChanges) {
      setCaptureConfig((current) => ({
        ...current,
        audio: { ...current.audio, microphoneMuted: transition.microphoneMuted }
      }))
    }
  }, [])
  useEffect(
    () => () => {
      liveAudioProcessingSyncRef.current?.queue.stop()
      failLiveMicrophoneWaiters()
    },
    [failLiveMicrophoneWaiters]
  )
  useEffect(() => {
    latestLayoutTransactionCommitRef.current = null
  }, [client])
  // Plan 224 C-G5: the lifecycle probe scripts a room open and close with
  // no LiveKit behind it, to prove the Preview hides and comes back.
  const [smokeTalkShowRoomOpen, setSmokeTalkShowRoomOpen] = useState(false)
  // Smoke-only: isolated smoke profiles persist no camera selection, so
  // camera-dependent layout presets would always be disabled under gates.
  // DEV-gated like the synthetic-source toggle; driven by the
  // select-camera-device smoke command (a fixture camera unless the run
  // opts in to real devices).
  useEffect(() => {
    if (!import.meta.env.DEV) {
      return
    }
    const smokeWindow = window as Window & {
      __videorcSmokeSetTalkShowRoomOpen?: (open: boolean) => boolean
      /** Plan 260 C4 gallery / Electron baseline: synthetic CloudStatus (no LiveKit). */
      __videorcSmokeSeedShowStage?: (
        status: CloudStatus | null,
        opts?: { cameraOff?: boolean }
      ) => boolean
      __videorcSmokeSelectFirstCamera?: (request?: {
        cameraId?: string
        allowRealDevices?: boolean
      }) => string | null
      __videorcSmokeSelectFirstScreen?: (
        sourceId?: string
      ) => { id: string; kind: 'screen' | 'window' } | null
    }
    // Plan 181: the record-latency and replay smokes arm the ring the way
    // the Studio switch does.
    ;(
      smokeWindow as Window & {
        __videorcSmokeSetReplayBuffer?: (armed: boolean, seconds?: number) => boolean
      }
    ).__videorcSmokeSetReplayBuffer = (armed, seconds) => {
      // The Output switch's own path (explicit, so the software encoder
      // guard never applies to a smoke), with a shorter ring when given
      // (plan 199: the product's ring is always the minute).
      const patch = {
        enabled: armed,
        explicit: true,
        ...(typeof seconds === 'number' ? { smokeRingSeconds: seconds } : {})
      }
      setCaptureConfig((current) => ({
        ...current,
        replayBuffer: { ...current.replayBuffer, ...patch }
      }))
      captureConfigRef.current = {
        ...captureConfigRef.current,
        replayBuffer: { ...captureConfigRef.current.replayBuffer, ...patch }
      }
      setReplayArmedRef.current(armed)
      return true
    }
    smokeWindow.__videorcSmokeSetTalkShowRoomOpen = (open: boolean): boolean => {
      setSmokeTalkShowRoomOpen(open)
      return open
    }
    smokeWindow.__videorcSmokeSeedShowStage = (status, opts): boolean => {
      if (!status) {
        smokeSeededCloudStatusRef.current = false
        setCloudStatus(cloudStatusRef.current)
        setSmokeTalkShowRoomOpen(false)
        setCaptureConfig((current) => ({
          ...current,
          sources: { ...current.sources, cameraOff: false }
        }))
        return true
      }
      smokeSeededCloudStatusRef.current = true
      setCloudStatus(status)
      setSmokeTalkShowRoomOpen(status.room?.phase === 'open')
      if (opts?.cameraOff !== undefined) {
        const off = opts.cameraOff
        setCaptureConfig((current) => ({
          ...current,
          sources: { ...current.sources, cameraOff: off }
        }))
      }
      return true
    }
    // A fixture camera only, unless main says the run opted in to real
    // devices (shared/smoke-fixture-devices.ts, incident 2026-12-09).
    smokeWindow.__videorcSmokeSelectFirstCamera = (request): string | null => {
      const camera = pickSmokeDevice(
        deviceList.devices,
        'camera',
        request?.cameraId,
        request?.allowRealDevices === true
      )
      if (!camera) {
        return null
      }
      setCaptureConfig((current) => ({
        ...current,
        sources: buildCameraSources(current.sources, [camera], camera.id)
      }))
      return camera.id
    }
    // An explicit source ID pins a display, e.g. one held static by a fixture,
    // on any platform (a Windows DXGI display too); without one, the first
    // ScreenCaptureKit source.
    smokeWindow.__videorcSmokeSelectFirstScreen = (sourceId) => {
      const source = deviceList.devices.find(
        (device) =>
          (device.kind === 'screen' || device.kind === 'window') &&
          device.status === 'available' &&
          (sourceId ? device.id === sourceId : device.id.includes('screencapturekit'))
      )
      if (!source || (source.kind !== 'screen' && source.kind !== 'window')) {
        return null
      }
      setCaptureConfig((current) => ({
        ...current,
        sources: {
          ...current.sources,
          screenId: source.kind === 'screen' ? source.id : undefined,
          screenName: source.kind === 'screen' ? source.name : undefined,
          screenUuid: source.kind === 'screen' ? source.displayUuid : undefined,
          windowId: source.kind === 'window' ? source.id : undefined,
          windowName: source.kind === 'window' ? source.name : undefined,
          testPattern: false
        }
      }))
      return { id: source.id, kind: source.kind }
    }
    return () => {
      delete smokeWindow.__videorcSmokeSetTalkShowRoomOpen
      delete smokeWindow.__videorcSmokeSeedShowStage
      delete smokeWindow.__videorcSmokeSelectFirstCamera
      delete smokeWindow.__videorcSmokeSelectFirstScreen
    }
  }, [deviceList])
  const legacyStreamKeyMigrationAttemptedRef = useRef<Set<string>>(new Set())
  const [lastError, setLastError] = useState<string | null>(null)
  const lastErrorRef = useRef(lastError)
  lastErrorRef.current = lastError
  // The Stream Manager's marker and clip facts (plan 068, plan 181 R4): sits
  // after the settings and runtime state it reads.
  const screenHidden = privacy.screenPrivacy.hidden
  const screenHideRefusal = privacy.screenPrivacy.unavailable
  const screenHideKey = screenHideAccelerator(settings.globalShortcuts?.screenHideToggle)
  const markerContextForWindow = useMemo<MarkerContext>(() => {
    // A buffer-only session (plan 181) has no Library row to hold a marker,
    // so the voice marker waits for a recording or a livestream.
    const cloudShowId =
      cloudStatus?.room?.phase === 'open' && cloudStatus.onAir?.thisDevice !== false
        ? cloudStatus.show?.id
        : undefined
    const available = Boolean(
      cloudShowId ||
      (client &&
        recording.sessionId &&
        (recording.state === 'recording' || recording.state === 'streaming') &&
        recording.replayOnly !== true)
    )
    // The Clip action (R4): the last seconds whenever the ring holds frames,
    // a mark while a session runs; the window shows the button on either.
    const clipAvailable =
      Boolean(cloudShowId) || replayState.state === 'on' || isActiveRecordingState(recording.state)
    const clipShortcut = settings.globalShortcuts?.clipMark
    const longClipShortcut = settings.globalShortcuts?.clipMarkLong
    const clipOff = clipAvailable
      ? undefined
      : replayBlockedReason
        ? ('blocked' as const)
        : !captureConfig.replayBuffer.enabled
          ? ('switch' as const)
          : replayState.state === 'starting'
            ? ('starting' as const)
            : ('idle' as const)
    return {
      sessionId: recording.sessionId,
      ...(cloudShowId ? { cloudShowId } : {}),
      available,
      reason: available ? undefined : 'Start a recording or livestream to make a marker.',
      lastMarker: lastVoiceMarker ?? undefined,
      voice:
        markerVoice && markerVoice.sessionId === (cloudShowId ?? recording.sessionId)
          ? markerVoice.listening
          : undefined,
      clip: {
        available: clipAvailable,
        // Plan 199: the two clip lengths, never the ring's (the minute).
        seconds: DEFAULT_CLIP_SECONDS,
        longSeconds: LONG_CLIP_SECONDS,
        ...(clipShortcut
          ? { shortcutLabel: acceleratorLabel(clipShortcut, runtimeInfo?.platform) }
          : {}),
        ...(longClipShortcut
          ? { longShortcutLabel: acceleratorLabel(longClipShortcut, runtimeInfo?.platform) }
          : {}),
        ...(clipOff ? { off: clipOff } : {})
      },
      // Plan 210 S8b: the Stream Manager's Hide screen action and stats chip.
      screen: {
        hidden: screenHidden,
        ...(screenHideRefusal ? { unavailable: screenHideRefusal } : {}),
        ...(screenHideKey ? { accelerator: screenHideKey } : {})
      }
    }
  }, [
    captureConfig.replayBuffer.enabled,
    cloudStatus,
    client,
    recording.sessionId,
    recording.state,
    recording.replayOnly,
    replayBlockedReason,
    replayState.state,
    runtimeInfo?.platform,
    settings.globalShortcuts?.clipMark,
    settings.globalShortcuts?.clipMarkLong,
    markerVoice,
    lastVoiceMarker,
    screenHidden,
    screenHideRefusal,
    screenHideKey
  ])
  // One push per change, never a null between two contexts: the window's
  // composer mounts on the context and keeps Buddy's answer in that mount.
  useMarkerContextPublisher(markerContextForWindow, window.videorc?.pushMarkerContext)
  const previewRequestPending = useRef(false)
  const previewRefreshQueued = useRef(false)
  const previewSurfaceStatusRef = useRef<PreviewSurfaceStatus>(idlePreviewSurfaceStatus())
  // True while the MAIN process pumps presents itself; the renderer's 60Hz
  // relay stays dormant then (it leaked IPC serialization buffers at scale).
  const mainPumpActiveRef = useRef(false)
  const nativePreviewRendererPumpOwnershipGenerationRef = useRef(0)
  const nativePreviewRendererFallbackActivatedAtRef = useRef(0)
  const [mainPumpActive, setMainPumpActive] = useState(false)
  const previewSurfaceStatusCommitTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const previewSurfaceStatusLastCommitAtRef = useRef(0)
  const nativePreviewMainStatusReadSerialRef = useRef(0)
  const diagnosticStatsPendingRef = useRef<DiagnosticStats | null>(null)
  const diagnosticStatsCommitTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const diagnosticStatsLastCommitAtRef = useRef(0)
  const nativePreviewRendererTimingFieldsCacheRef = useRef<{
    fields: NativePreviewRendererTimingFields
    computedAtMs: number
  } | null>(null)
  const previewCameraStatusRef = useRef<PreviewCameraStatus>(idlePreviewCameraStatus())
  // Issue #1066: watched here, so Sources knows the moment it opens.
  const cameraFrameRateWatchRef = useRef(IDLE_CAMERA_FRAME_RATE_WATCH)
  const previewScreenStatusRef = useRef<PreviewScreenStatus>(idlePreviewScreenStatus())
  const sourceStatusUnknownRef = useRef(true)
  const [sourceStatusKnown, setSourceStatusKnown] = useState(false)
  const recordingRef = useRef<RecordingStatus>({ state: 'idle', message: 'Ready.' })
  const sessionStartLifecycleActiveRef = useRef(false)
  const sessionStartLifecycleSessionIdRef = useRef<string | null>(null)
  const sessionStartLifecycleInvalidatedSessionIdsRef = useRef<Set<string>>(new Set())
  const sessionStartInFlightRef = useRef<{
    captureConfig: CaptureConfig
    sceneWithBackground: Scene | null
    sceneEditMode: boolean
    settings: SettingsState
    streamingOverride?: StreamingSettings
    suppressCaptionsForSession: boolean
    intent: SessionStartIntent
    rpc: SessionStartRpc
    promise: Promise<boolean>
  } | null>(null)
  const confirmGoLiveInFlightPromiseRef = useRef<Promise<GoLiveConfirmOutcome> | null>(null)
  const stopSessionInFlightPromiseRef = useRef<Promise<boolean> | null>(null)
  const sessionStartAuthoritativeStatusesRef = useRef<Map<string, RecordingStatus>>(new Map())
  // Late-bound mirror so applyRecordingStatus (declared earlier) can trigger the
  // consolidated frame-polling suppression defined with the preview window state.
  const syncFramePollingSuppressionRef = useRef<(() => void) | null>(null)
  const nativePreviewFramePollingRequestKeyRef = useRef<string | null>(null)
  const nativePreviewCameraKeyRef = useRef<string | null>(null)
  const nativePreviewScreenKeyRef = useRef<string | null>(null)
  const nativePreviewCommittedSceneRef = useRef<{
    sceneId: string
    sceneRevision: number
    compositorStatus: CompositorStatus
  } | null>(null)
  const nativePreviewSurfaceBoundsPendingRef = useRef<PreviewSurfaceBounds | null>(null)
  const nativePreviewSurfaceBoundsPendingGenerationRef = useRef<number | undefined>(undefined)
  const nativePreviewSurfaceBoundsSyncInFlightRef = useRef(false)
  const nativePreviewSurfaceCreatedRef = useRef(false)
  const nativePreviewSurfaceLastSyncedBoundsRef = useRef<PreviewSurfaceBounds | null>(null)
  const nativePreviewCompositorPendingRef = useRef<CompositorStatus | null>(null)
  const nativePreviewCompositorLatestStatusRef = useRef<CompositorStatus | null>(null)
  const nativePreviewFrameReadyLastEventAtRef = useRef(0)
  const nativePreviewCompositorPresentingRef = useRef(false)
  const nativePreviewCompositorSuppressedPresentsRef = useRef(0)
  const nativePreviewCompositorLastEventAtRef = useRef(0)
  const nativePreviewCompositorPollInFlightRef = useRef(false)
  const nativePreviewCompositorPumpTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const nativePreviewFallbackLastPresentRef = useRef<{ key: string; at: number } | null>(null)
  const nativePreviewCompositorPollIntervalSamplesRef = useRef<number[]>([])
  const nativePreviewCompositorPollRoundTripSamplesRef = useRef<number[]>([])
  const nativePreviewCompositorPresentRoundTripSamplesRef = useRef<number[]>([])
  const nativePreviewCompositorLastPollStartedAtRef = useRef(0)
  const nativePreviewCompositorPollInFlightSkipsRef = useRef(0)
  const nativePreviewSurfacePresentReportPendingRef = useRef<PreviewSurfacePresentParams | null>(
    null
  )
  const nativePreviewSurfacePresentReportInFlightRef = useRef(false)
  const nativePreviewSurfacePresentReportAbortRef = useRef<AbortController | null>(null)
  const nativePreviewSurfacePresentReportTimerRef = useRef<ReturnType<typeof setTimeout> | null>(
    null
  )
  const nativePreviewSurfacePresentReportLastSentAtRef = useRef(0)
  const automaticSourceFallbacks = useRef<AutomaticSourceFallbackEvent[]>([])
  const streamTargetStatesRef = useRef<Map<string, StreamTargetState>>(new Map())
  const platformLifecycleRun = useRef(0)
  const platformLifecycleOwnerRef = useRef<PlatformLifecycleOwner | null>(null)
  const preparedPlatformLifecycleOwnersRef = useRef<PlatformLifecycleOwner[]>([])
  const preparedPlatformLifecycleOwnerSequenceRef = useRef(0)
  const platformLifecycleMutationRef = useRef<{
    sessionId: string
    promise: Promise<StreamingSettings>
  } | null>(null)
  const platformLifecycleSettlementRef = useRef<PlatformLifecycleSettlement | null>(null)
  const claimPlatformLifecycleOwner = useCallback((sessionId?: string) => {
    if (!sessionId || platformLifecycleOwnerRef.current?.sessionId !== sessionId) {
      return null
    }
    const owner = platformLifecycleOwnerRef.current
    platformLifecycleOwnerRef.current = null
    return owner
  }, [])
  // Plan 243 D7: a hand-off or a take-over stops this computer's session and
  // the show goes on, so no broadcast of it is completed or ended: its owner
  // is dropped, and the session's and the show's ids (a talk show's owner
  // keys on the show) stay latched until this computer is on air again
  // (R2 B-H1: a Continue here that fails keeps the protection).
  const handedOffRef = useRef<(string | undefined)[]>([])
  const latchHandOff = useCallback((ids: (string | undefined)[]) => {
    const owner = platformLifecycleOwnerRef.current
    handedOffRef.current = ids.filter(Boolean)
    if (!owner || !handedOffRef.current.includes(owner.sessionId)) return null
    platformLifecycleRun.current += 1
    platformLifecycleOwnerRef.current = null
    return owner
  }, [])
  const settleClaimedPlatformLifecycleOwnerRef = useRef<
    | ((
        owner: PlatformLifecycleOwner,
        task?: (owner: PlatformLifecycleOwner) => Promise<PlatformBroadcastCleanupResult>
      ) => Promise<PlatformBroadcastCleanupResult>)
    | null
  >(null)
  const youtubeCompletionInFlightByBroadcastRef = useRef<
    Map<string, { client: BackendClient; promise: Promise<YouTubeBroadcastTransitionResult> }>
  >(new Map())
  const youtubeCompletedBroadcastResultsRef = useRef<Map<string, YouTubeBroadcastTransitionResult>>(
    new Map()
  )
  const xEndInFlightByBroadcastRef = useRef<
    Map<string, { client: BackendClient; promise: Promise<XEndResult> }>
  >(new Map())
  const xEndedBroadcastResultsRef = useRef<Map<string, XEndResult>>(new Map())
  // One-shot playback toasts per broadcast+status (probe events may repeat).
  const xPlaybackToastsRef = useRef(new Set<string>())
  const [previewRefreshNonce, setPreviewRefreshNonce] = useState(0)
  // PH-08 (11-20): the client whose first automatic Preview start ran, and the
  // device list the working sources were last reconciled with. A connection's
  // first start runs once its sources are reconciled, not after 500 ms.
  const autoPreviewStartedForRef = useRef<BackendClient | null>(null)
  const sourcesReconciledForRef = useRef<DeviceList | null>(null)
  const nativePreviewSurfaceEnabled = Boolean(runtimeInfo?.nativePreviewSurfaceProofEnabled)

  // Surface a per-target stream drop from any tab (the Streaming tab has the full
  // banner + badges). Each destination toasts on the transitions that are news:
  // stopped, reconnecting, not received by its platform, back (plan 161). The
  // previous states are cleared whenever streaming returns to an empty snapshot.
  useEffect(() => {
    if (streamTargets.length === 0) {
      streamTargetStatesRef.current = new Map()
      return
    }
    const previous = streamTargetStatesRef.current
    streamTargetStatesRef.current = new Map(
      streamTargets.map((target) => [target.targetId, target.state])
    )
    void import('@/lib/stream-target-notices')
      .then(({ streamTargetNotices }) => {
        showStreamTargetNotices(streamTargetNotices(previous, streamTargets))
      })
      .catch(() => undefined)
  }, [streamTargets])

  const { registry: backgroundRegistry, setRegistry: setBackgroundRegistry } = useBackgroundAssets()
  // Plan 231 S2: the Studio runs on the scene library (v2), read in the
  // studio's orientation with the one camera every scene shares (D9).
  const sceneLibrary = useSceneLibrary(
    layoutPresetOrientation(captureConfig.layout.layoutPreset),
    captureConfig.sources
  )
  const rememberedAppsRef = useRef(
    rememberedSceneApps(loadJson(SCENE_WINDOW_APPS_KEY, {}), sceneLibrary.scenes)
  )
  const [resolvedAppStates, setResolvedAppStates] = useState<Record<string, SceneAppState>>({})
  useEffect(() => {
    setResolvedAppStates({})
  }, [deviceList.devices])
  // Plan 231 D4, D18: a scene needs its app only while a leg that is on
  // draws a screen for it (the program, and the vertical stream while one is
  // armed). Camera only made for Figma never waits for Figma.
  const appsVerticalLeg = simulcastArmed(captureConfig)
  const savedSceneAppStates = useMemo(() => {
    const stored = new Map(sceneLibrary.storedList.map((scene) => [scene.id, scene]))
    return Object.fromEntries(
      sceneLibrary.scenes.map((scene) => {
        const own = stored.get(scene.id)
        return [
          scene.id,
          own && !sceneDrawsScreen(own, scene.visual.layout, appsVerticalLeg)
            ? undefined
            : sceneAppState(scene.visual, deviceList.devices, resolvedAppStates[scene.id])
        ]
      })
    )
  }, [
    sceneLibrary.scenes,
    sceneLibrary.storedList,
    appsVerticalLeg,
    deviceList.devices,
    resolvedAppStates
  ])
  useEffect(() => {
    rememberedAppsRef.current = rememberedSceneApps(rememberedAppsRef.current, sceneLibrary.scenes)
    try {
      uiSettingsStorage().setItem(SCENE_WINDOW_APPS_KEY, JSON.stringify(rememberedAppsRef.current))
    } catch {
      /* Device memory is best effort. */
    }
  }, [sceneLibrary.scenes])
  const {
    remove: removeSceneEntry,
    edit: editStoredScene,
    autosave: autosaveSavedScene,
    refreshDisplay: refreshSavedSceneDisplay,
    stored: storedScene,
    storedScenes,
    editAll: editAllScenes,
    setOnStream: setSceneOnStream,
    setShows: setSceneShows,
    nameMainDisplay,
    migratedShortcuts,
    settleShortcuts: settleSceneShortcuts
  } = sceneLibrary
  // Plan 231 D2: a scene is always on stream. The id moves when a switch
  // commits, and the library keeps it for the next launch.
  const [activeSavedSceneId, setActiveSavedSceneId] = useState<string | null>(() =>
    sceneOnStreamAtLaunch(storedScenes(), sceneLibrary.onStreamId, captureConfig.layout)
  )
  const activeSavedSceneIdRef = useRef(activeSavedSceneId)
  useEffect(() => {
    if (activeSavedSceneId) setSceneOnStream(activeSavedSceneId)
  }, [activeSavedSceneId, setSceneOnStream])
  const sceneOnStream = useMemo(
    () => sceneLibrary.storedList.find((scene) => scene.id === activeSavedSceneId) ?? null,
    [sceneLibrary.storedList, activeSavedSceneId]
  )
  // D15: on the launch that migrated, the layout keys became scene keys. The
  // library keeps them pending until the settings holding them are stored
  // (below), so a launch cut short between the two writes saves them again.
  useEffect(() => {
    if (migratedShortcuts)
      setSettings((current) => ({ ...current, globalShortcuts: migratedShortcuts }))
  }, [migratedShortcuts])
  // Plan 258 D4: the scenes' green or blue screen moves to the camera, once
  // (S5 settles it: from then on the camera's choice is what keys, at the
  // output boundary). A key waits for a selected camera rather than being
  // lost. The scenes keep their key fields for a rollback.
  const migrationCameraId = captureConfig.sources.cameraId
  const migrationScenes = sceneLibrary.storedList
  // Loaded only while it has not settled; until then the scenes' own key
  // still goes out (`cameraOutputLayout` keys from the camera once settled).
  const migrationSettled = cameraBackgroundMigrated(settings.cameraBackgroundMigration)
  useEffect(() => {
    if (migrationSettled) return
    let stale = false
    void import('@/lib/camera-background-migration').then(
      ({ migratedSettings }) =>
        // A run superseded by a newer camera or scene writes nothing.
        stale ||
        setSettings((settings) =>
          migratedSettings(
            settings,
            migrationCameraId,
            deviceListRef.current.devices,
            migrationScenes,
            activeSavedSceneId,
            captureConfigRef.current.sources.cameraName
          )
        )
    )
    return () => {
      stale = true
    }
  }, [migrationSettled, migrationCameraId, migrationScenes, activeSavedSceneId])
  // A new user's scenes show the main display before the device list names it.
  useEffect(() => {
    const display = deviceList.devices.find(
      (device) => device.kind === 'screen' && device.status === 'available'
    )
    if (display) nameMainDisplay(display)
  }, [deviceList.devices, nameMainDisplay])
  // Plan 210's origin of the working look. Nothing reads it any more (a scene
  // is always on stream); it stays in the working checkpoint and the undo
  // entries, where a build before plan 231 reads it.
  const workingOriginRef = useRef<'builtin' | 'saved'>(
    hydrateWorkingScene(loadJson(WORKING_SCENE_KEY, null))?.origin ?? 'saved'
  )
  const setWorkingOrigin = useCallback((origin: 'builtin' | 'saved') => {
    workingOriginRef.current = origin
  }, [])
  // Plan 210 D5: the window each app's scene last showed, so its next switch
  // is answered from the held device list (`heldAppWindow`).
  const sceneWindowHintsRef = useRef<Record<string, string | undefined>>({})
  // The saved scene and look last persisted, so a commit that only repeats
  // them (an updater run twice) is not mistaken for an edit. Launch starts
  // with none: the scene coming back on stream is not an edit of it, so a
  // working look that drifted before this build (Modified, never Updated)
  // is never written into the scene without the streamer's action.
  const persistedWorkingRef = useRef<{
    sceneId: string | null
    key: string
    shows: SceneShows | null
  }>({ sceneId: null, key: '', shows: null })
  const [visualTransactionPending, setVisualTransactionPending] = useState(false)
  const [sceneGesturePending, setSceneGesturePending] = useState(false)
  const [sceneTransformPending, setSceneTransformPending] = useState(false)
  const [sceneVisibilityPending, setSceneVisibilityPending] = useState(false)
  const sceneVisibilityRequestIdRef = useRef(0)
  const [savedScenePendingId, setSavedScenePendingId] = useState<string | null>(null)
  const [workingBackground, setWorkingBackground] = useState(() => {
    const working = hydrateWorkingScene(loadJson(WORKING_SCENE_KEY, null))
    return working
      ? resolveSavedBackground(working.visual.background)
      : effectiveSceneBackground(backgroundRegistry)
  })
  const workingBackgroundRef = useRef(workingBackground)
  // Plan 190: how the applied live background is drawn, from compositor status.
  const [liveBackgroundStatus, setLiveBackgroundStatus] = useState<LiveBackgroundStatusView | null>(
    null
  )
  const confirmedVisualRef = useRef<SceneVisual>(
    normalizeSceneVisual({
      layout: captureConfig.layout,
      sources: visualSources({ ...captureConfig.sources, app: workingAppRef.current }),
      background: snapshotBackground(workingBackground)
    })
  )
  const backgroundRegistryRef = useRef(backgroundRegistry)
  backgroundRegistryRef.current = backgroundRegistry
  const activeSceneBackground = workingBackground ?? undefined
  const desiredLibraryBackground = useMemo(
    () => effectiveSceneBackground(backgroundRegistry),
    [backgroundRegistry]
  )
  const libraryBackgroundFingerprintRef = useRef(
    JSON.stringify(snapshotBackground(desiredLibraryBackground))
  )
  const sceneWithBackground = useMemo<Scene | null>(
    () => (scene ? { ...scene, background: activeSceneBackground } : null),
    [scene, activeSceneBackground]
  )
  const goLiveMainScene = useMemo(
    () => sessionScene(sceneWithBackground, sceneEditMode),
    [sceneWithBackground, sceneEditMode]
  )
  const goLiveMainSceneRef = useRef(goLiveMainScene)
  goLiveMainSceneRef.current = goLiveMainScene
  const persistWorkingVisual = useCallback(
    (
      layout: LayoutSettings,
      sources: SourceSelection,
      background: Scene['background'] | null,
      savedSceneId: string | null
    ) => {
      const visual = normalizeSceneVisual({
        layout,
        sources: visualSources({ ...sources, app: workingAppRef.current }),
        background: snapshotBackground(background)
      })
      confirmedVisualRef.current = visual
      // Plan 231 D11 (plan 210 D3): every confirmed edit made while a scene
      // is on stream saves into it: its look, and a picked screen (never its
      // audio). Out of band, because some callers run inside a state updater.
      const key = JSON.stringify(visual)
      const persisted = persistedWorkingRef.current
      if (persisted.sceneId !== savedSceneId || persisted.key !== key) {
        persistedWorkingRef.current = {
          sceneId: savedSceneId,
          key,
          shows: showsFromSources(visual.sources)
        }
        queueMicrotask(() => autosaveSavedScene(persisted, savedSceneId, visual))
      }
      try {
        uiSettingsStorage().setItem(
          WORKING_SCENE_KEY,
          JSON.stringify({
            version: 1,
            origin: workingOriginRef.current,
            sceneId: savedSceneId,
            visual
          })
        )
      } catch {
        toast.error("Couldn't remember this scene for next time", {
          id: 'working-scene-storage',
          description: "Your stream and recording aren't affected."
        })
      }
    },
    [autosaveSavedScene]
  )

  const [layoutSwitchPending, setLayoutSwitchPending] = useState<LayoutSwitchTarget | null>(null)
  const [sceneSwitchProgress, setSceneSwitchProgress] = useState<SceneSwitchProgress | null>(null)
  // Issue #1275: a phase only moves the switch that reached it, never a newer one.
  const noteSceneSwitchPhase = useCallback(
    (
      intentId: number,
      patch: Partial<Pick<SceneSwitchProgress, 'phase' | 'showsCamera' | 'showsScreen'>>
    ) => setSceneSwitchProgress((current) => advanceSceneSwitchProgress(current, intentId, patch)),
    []
  )
  const [sourceSelectionState, setSourceSelectionState] = useState<LiveSourceSelectionState>({
    snapshot: null,
    pending: null,
    checking: false,
    error: null
  })
  // The controller's latest state the moment it publishes, for an agent's
  // switch that must say how it ended before React renders (plan 209 S11).
  const sourceSelectionStateRef = useRef(sourceSelectionState)
  const [sourceSelectionController] = useState(
    () =>
      new LazyLiveSourceSelectionController({
        get: async (sessionId) => {
          if (!clientRef.current) throw offlineError()
          return clientRef.current.requestTyped('session.sources.get', { sessionId })
        },
        switch: async (request) => {
          if (request.kind === 'microphone') closeVisualMicrophoneStreams()
          if (!clientRef.current) throw offlineError()
          if (request.kind !== 'camera' || !request.deviceId)
            return clientRef.current.requestTyped('session.source.switch', request)
          // Plan 279: the picked camera's own background goes with the pick,
          // as saved now, or the camera would come up without it.
          const background = cameraBackgroundForRoom(
            request.deviceId,
            deviceListRef.current.devices,
            settingsRef.current.cameraBackgrounds,
            savedCameraName(request.deviceId, captureConfigRef.current.sources)
          )
          return clientRef.current.requestTyped('session.source.switch', {
            ...request,
            camera: background ? { background } : {}
          })
        },
        changed: (next) => {
          sourceSelectionStateRef.current = next
          setSourceSelectionState(next)
        },
        failed: (requestId, message, source) =>
          toast.error(sourceSwitchFailedTitle(source, deviceListRef.current.devices), {
            id: `source-switch-${requestId}`,
            description: sourceSwitchFailedDescription(message)
          }),
        requestId: () => crypto.randomUUID(),
        confirmed: (snapshot) => {
          // A scene commit publishes its sources before the renderer puts that
          // scene on stream. Its transaction owns the complete visual update;
          // merging this event early would save the next screen into the scene
          // being left. Visual pickers are fenced until it settles; the scene's
          // microphone can still be confirmed independently of its picture.
          const scenePending = layoutIntentAwaitingProofRef.current !== null
          const confirm = (current: SourceSelection): SourceSelection => {
            const selected = confirmedSourceSelection(
              current,
              snapshot,
              deviceListRef.current.devices
            )
            return scenePending ? mergeSourceKind(current, selected, 'microphone') : selected
          }
          const current = captureConfigRef.current
          const sources = confirm(current.sources)
          if (JSON.stringify(sources) === JSON.stringify(current.sources)) return
          captureConfigRef.current = { ...current, sources }
          setCaptureConfig((latest) => ({
            ...latest,
            sources: confirm(latest.sources)
          }))
          if (
            JSON.stringify(visualSources(sources)) !==
            JSON.stringify(visualSources(current.sources))
          ) {
            persistWorkingVisual(
              current.layout,
              sources,
              resolveSavedBackground(confirmedVisualRef.current.background),
              activeSavedSceneIdRef.current
            )
          }
        }
      })
  )
  useEffect(() => () => sourceSelectionController.dispose(), [sourceSelectionController])
  // `get` reads `clientRef`, which follows `client` at render. A bootstrap
  // `recording.status` that lands before React commits a new client asks with
  // no client yet, fails ("couldn't check your sources") and nothing asks
  // again. So the committed client reads once more; with no active session
  // this is a no-op, and a read in flight runs again after it.
  useEffect(() => {
    if (client) void sourceSelectionController.refresh()
  }, [client, sourceSelectionController])
  const allowCaptureNone =
    !sessionOwnsTransport(recording) ||
    sourceSelectionState.snapshot?.capabilities.some(
      (capability) => capability.kind === 'capture' && capability.allowsNone === true
    ) === true
  const sourceDeviceSwitchPending = sourceSelectionState.pending
  const sourceSwitchReason = useCallback(
    (kind: LiveSourceDeviceSwitchPending): string | null => {
      if (roomHoldsTheCamera(cloudStatusRef.current?.room) && kind === 'capture')
        return 'Use the room screen-share control.'
      // Only a live socket can be mid-bootstrap. With no backend there is no
      // session to fence, and the next recording.status reconciles the pick.
      if (sourceStatusUnknownRef.current && (wsStatus === 'connecting' || wsStatus === 'connected'))
        return 'Checking the current session…'
      // An idle microphone is not part of the scene, so a scene change cannot race it.
      if (
        layoutSwitchPending &&
        (kind !== 'microphone' || sessionOwnsTransport(recordingRef.current))
      )
        return 'The scene is changing.'
      if (sessionStartInFlightRef.current || sessionStartLifecycleActiveRef.current)
        return 'The session is starting.'
      return sourceSelectionController.reason(kind)
    },
    [sourceSelectionController, layoutSwitchPending, wsStatus]
  )
  const retrySourceStatus = useCallback(
    () => sourceSelectionController.retryStatus(),
    [sourceSelectionController]
  )

  // Plan 174 S2.4: the toast says what failed and what to do
  // (`userErrorMessage`); the raw text stays in the diagnostic record.
  const reportError = useCallback((error: unknown, context?: UserErrorContext) => {
    const message = ipcErrorMessage(error)
    // Always keep the diagnostic record, even for suppressed transients.
    setLastError(message)
    if (isPremiumUpgradeMessage(message)) {
      void loadSessionRuntimeRecovery().then((runtime) => runtime.showPremiumUpgrade(message))
      return
    }
    const status = wsStatusRef.current
    void loadSessionRuntimeRecovery().then((runtime) =>
      runtime.showBackendError(error, status, context)
    )
  }, [])
  // What Videorc tried on its own failed: a load at launch, a reload, a
  // retry. Nobody pressed anything, so it is an entry behind the bell and
  // never a toast (the owner, 2026-11-22: "the first thing you see is a bunch
  // of toasts"). The record and the console line are a toast's.
  const reportUnasked = useCallback((error: unknown, context?: UserErrorContext) => {
    setLastError(ipcErrorMessage(error))
    const status = wsStatusRef.current
    void loadSessionRuntimeRecovery().then((runtime) =>
      runtime.noteBackgroundError(error, status, context)
    )
  }, [])

  useEffect(() => {
    const stopped = pendingScreenImportsRef.current.length
    if (stopped === 0) return
    void loadTakeoverImport().then(({ takeoverConnectionDropError }) =>
      reportError(takeoverConnectionDropError(stopped), { action: 'import', object: 'the images' })
    )
  }, [client, reportError, wsStatus])

  const retryCaptureRecovery = useCallback(async (): Promise<void> => {
    const activeClient = clientRef.current
    const connectionGeneration = captureRecoveryConnectionGenerationRef.current
    const inFlight = captureRecoveryRetryInFlightRef.current
    if (
      !activeClient ||
      (inFlight?.client === activeClient && inFlight.connectionGeneration === connectionGeneration)
    ) {
      return
    }
    const token = Symbol('capture-recovery-retry')
    captureRecoveryRetryInFlightRef.current = {
      token,
      client: activeClient,
      connectionGeneration
    }
    setCaptureRecoveryRetryPending(true)
    try {
      const status = await activeClient.requestTyped('capture.recovery.retry', undefined)
      if (
        clientRef.current === activeClient &&
        captureRecoveryConnectionGenerationRef.current === connectionGeneration
      ) {
        commitCaptureRecoveryStatus(status, connectionGeneration)
      }
    } catch (error) {
      if (
        clientRef.current === activeClient &&
        captureRecoveryConnectionGenerationRef.current === connectionGeneration
      ) {
        reportError(error, { action: 'restart', object: 'capture' })
      }
    } finally {
      if (captureRecoveryRetryInFlightRef.current?.token === token) {
        captureRecoveryRetryInFlightRef.current = null
        setCaptureRecoveryRetryPending(false)
      }
    }
  }, [commitCaptureRecoveryStatus, reportError])

  // --- Session-start failures are unmissable (B0) ----------------------------
  // A refused Record / Go Live used to be one default 4s toast while the user
  // was watching the stream. Now: one keyed persistent toast with Retry, plus a
  // failure state the Session panel renders beside the Record control until the
  // user starts again or dismisses it. The retry closure is held in a ref so the
  // toast action (created once) always re-runs the LATEST failed start.
  const [sessionStartFailure, setSessionStartFailure] = useState<SessionStartFailure | null>(null)
  const [sessionRuntimeNotice, setSessionRuntimeNotice] = useState<SessionRuntimeNotice | null>(
    null
  )
  const sessionRuntimeNoticeRef = useRef<SessionRuntimeNotice | null>(null)
  const replaceSessionRuntimeNotice = useCallback((notice: SessionRuntimeNotice | null) => {
    sessionRuntimeNoticeRef.current = notice
    setSessionRuntimeNotice(notice)
  }, [])
  const sessionStartRetryRef = useRef<(() => void) | null>(null)
  const dismissSessionStartFailure = useCallback(() => {
    sessionStartRetryRef.current = null
    setSessionStartFailure((current) => reduceSessionStartFailure(current, { type: 'dismissed' }))
    toast.dismiss(SESSION_START_FAILED_TOAST_ID)
  }, [])
  const dismissSessionRuntimeNotice = useCallback(() => {
    sessionRuntimeEpochRef.current += 1
    // Plan 250: this clears the Studio's inline alert. The entry behind the
    // bell stays until it resolves or the streamer clears it.
    replaceSessionRuntimeNotice(null)
  }, [replaceSessionRuntimeNotice])
  const clearSessionRuntimeState = useCallback(() => {
    recordingFailureSessionRef.current = null
    microphoneInputLostSessionRef.current = null
    dismissSessionRuntimeNotice()
  }, [dismissSessionRuntimeNotice])
  const retrySessionStart = useCallback(() => {
    const retry = sessionStartRetryRef.current
    if (!retry) {
      return
    }
    retry()
  }, [])
  const noteSessionStartAttempt = useCallback(() => {
    setSessionStartFailure((current) =>
      reduceSessionStartFailure(current, { type: 'start-attempted' })
    )
    clearSessionRuntimeState()
    toast.dismiss(SESSION_START_FAILED_TOAST_ID)
  }, [clearSessionRuntimeState])
  const reportSessionStartFailure = useCallback(
    (error: unknown, retry: () => void, kind: SessionStartFailureKind) => {
      const message = sessionStartFailureMessage(error)
      setLastError(message)
      sessionStartRetryRef.current = retry
      setSessionStartFailure((current) =>
        reduceSessionStartFailure(current, { type: 'failed', message, at: Date.now() })
      )
      if (isPremiumUpgradeMessage(message)) {
        // Premium gate: the upgrade link is the only useful action, and the
        // Session-panel line still carries the reason persistently.
        void loadSessionRuntimeRecovery().then((runtime) => runtime.showPremiumUpgrade(message))
        return
      }
      toast.error(
        sessionStartFailedTitle(kind),
        sessionStartFailureToastOptions(message, retrySessionStart, () => {
          // The user closed the toast: the Session-panel line goes with it.
          sessionStartRetryRef.current = null
          setSessionStartFailure((current) =>
            reduceSessionStartFailure(current, { type: 'dismissed' })
          )
        })
      )
    },
    [retrySessionStart]
  )

  const publishRecordingFailure = useCallback(
    async (status: RecordingStatus, activityOverride?: SessionRuntimeActivity): Promise<void> => {
      const activity = activityOverride ?? lastSessionActivityRef.current
      const continuationEpoch = sessionRuntimeEpochRef.current
      const expectedSessionId = status.sessionId ?? lastRecordingSessionIdRef.current ?? undefined
      const runtime = await loadSessionRuntimeRecovery()
      if (
        !runtime.sessionRuntimeContinuationIsCurrent(
          continuationEpoch,
          sessionRuntimeEpochRef.current,
          expectedSessionId,
          recordingRef.current.sessionId ?? lastRecordingSessionIdRef.current ?? undefined
        )
      ) {
        return
      }
      const presentation = runtime.recordingFailurePresentation({
        status,
        activity,
        ...(lastRecordingSessionIdRef.current
          ? { fallbackSessionId: lastRecordingSessionIdRef.current }
          : {}),
        currentDedupeKey: recordingFailureSessionRef.current
      })
      if (!presentation) return
      recordingFailureSessionRef.current = presentation.dedupeKey
      replaceSessionRuntimeNotice(presentation.notice)
      runtime.showRecordingFailure(presentation)
    },
    [replaceSessionRuntimeNotice]
  )

  const publishMicrophoneInputLost = useCallback(
    async (event: HealthEvent): Promise<void> => {
      const continuationEpoch = sessionRuntimeEpochRef.current
      const expectedSessionId = event.sessionId ?? lastRecordingSessionIdRef.current ?? undefined
      const runtime = await loadSessionRuntimeRecovery()
      if (
        !runtime.sessionRuntimeContinuationIsCurrent(
          continuationEpoch,
          sessionRuntimeEpochRef.current,
          expectedSessionId,
          recordingRef.current.sessionId ?? lastRecordingSessionIdRef.current ?? undefined
        )
      ) {
        return
      }
      const presentation = runtime.microphoneLossPresentation({
        event,
        recording: recordingRef.current,
        ...(lastRecordingSessionIdRef.current
          ? { lastSessionId: lastRecordingSessionIdRef.current }
          : {}),
        lastActivity: lastSessionActivityRef.current,
        currentNotice: sessionRuntimeNoticeRef.current,
        currentDedupeKey: microphoneInputLostSessionRef.current
      })
      if (!presentation) return
      microphoneInputLostSessionRef.current = presentation.dedupeKey
      lastSessionActivityRef.current = presentation.activity
      // A terminal capture failure is the authoritative, higher-priority
      // outcome for this session. A correlated microphone event may arrive
      // later from durable health history, but it must not replace or cover
      // the failure with a lower-priority persistent warning.
      if (sessionRuntimeNoticeRef.current?.kind === 'recording-failed') return
      replaceSessionRuntimeNotice(presentation.notice)
      runtime.showMicrophoneLoss(presentation)
    },
    [replaceSessionRuntimeNotice]
  )

  // --- Videorc Cloud (plan 184) ----------------------------------------------
  // The BACKEND owns the show (cloud_show.rs); the renderer renders
  // `cloud.state` and asks for three things. Toast discipline: a Go Live that
  // streamed directly says why once (the fallback names its session), a
  // show the cloud lost while this computer fed it warns once, and so does a
  // runner restart (its platforms reconnect, or they could not), and so
  // does the hour before a show's 12-hour cap (D18). Nothing else
  // here is news: the Destinations page and the Stream health stat show the rest.
  const stopOutputRef = useRef<((output: 'recording' | 'live') => Promise<boolean>) | null>(null)
  const roomControlsRef = useRef<TalkShowRoomClient | null>(null)
  /** Plan 249 S12: asks for the room scene to be sent again after a confirmed edit. */
  const requestRoomSceneResendRef = useRef<() => void>(() => {})
  const [roomMedia, setRoomMedia] = useState<TalkShowRoomSnapshot | undefined>()
  // Plan 260 S1.8c: the host's media in the backend's room (its dev switch),
  // a token for that room (one per hold, as the room client is), and the
  // scene last committed there.
  const [backendRoomMedia, setBackendRoomMedia] = useState<RoomMediaStatus | null>(null)
  const backendRoomMediaRef = useRef(backendRoomMedia)
  backendRoomMediaRef.current = backendRoomMedia
  const backendRoomRef = useRef<object | null>(null)
  const backendSceneContentRef = useRef<SceneContent | null>(null)
  const onBackendRoomMedia = useCallback((media: RoomMediaStatus | null) => {
    if (!media) {
      backendRoomRef.current = null
      backendSceneContentRef.current = null
    } else backendRoomRef.current ??= {}
    setBackendRoomMedia(media)
  }, [])
  const onRoomMediaSnapshot = useCallback((snapshot: TalkShowRoomSnapshot) => {
    setRoomMedia((previous) =>
      previous?.state === snapshot.state &&
      previous.identity === snapshot.identity &&
      previous.local.micMuted === snapshot.local.micMuted &&
      previous.local.cameraOff === snapshot.local.cameraOff &&
      previous.local.microphone === snapshot.local.microphone &&
      JSON.stringify(previous.screenPrivacy) === JSON.stringify(snapshot.screenPrivacy)
        ? previous
        : snapshot
    )
    if (snapshot.state !== 'connected') return
    setCaptureConfig((current) => {
      // A camera the background effect holds out of the room keeps the
      // streamer's own Off as it was (plan 258 S5).
      const cameraOff = snapshot.local.cameraHeld
        ? current.sources.cameraOff
        : snapshot.local.cameraOff
      if (
        current.audio.microphoneMuted === snapshot.local.micMuted &&
        current.sources.cameraOff === cameraOff
      )
        return current
      const next = {
        ...current,
        audio: { ...current.audio, microphoneMuted: snapshot.local.micMuted },
        sources: { ...current.sources, cameraOff }
      }
      captureConfigRef.current = next
      return next
    })
  }, [])
  const commitCloudStatus = useCallback(
    (next: CloudStatus): void => {
      const previous = cloudStatusRef.current
      cloudStatusRef.current = next
      if (import.meta.env.DEV && smokeSeededCloudStatusRef.current) return
      // Plan 243 D7: sent before the session stops, so its stop completes
      // nothing; this computer back on air (Continue here) ends the latch.
      const here = (status: CloudStatus | null) =>
        status?.onAir?.thisDevice && !status.onAir.waiting
      if (next.stoppedBy && !previous?.stoppedBy) {
        latchHandOff([next.sessionId, recordingRef.current.sessionId, next.show?.id])
      } else if (here(next) && !here(previous)) handedOffRef.current = []
      const terminalOwner = cloudTerminalOwner(previous, next)
      if (
        terminalOwner &&
        !handedOffRef.current.includes(terminalOwner) &&
        !stopSessionInFlightPromiseRef.current
      ) {
        platformLifecycleRun.current += 1
        const owner = claimPlatformLifecycleOwner(terminalOwner)
        if (owner) void settleClaimedPlatformLifecycleOwnerRef.current?.(owner).catch(reportError)
      }
      setCloudStatus(next)
      void loadCloudNotifications().then((source) => source.publishCloudStatus(previous, next))
    },
    [claimPlatformLifecycleOwner, latchHandOff, reportError]
  )

  // --- Live Chat Co-host (Premium cloud AI) --------------------------------
  // The BACKEND owns the engine: the tick scheduler, the open-question set,
  // flags and every failure reason. The renderer renders `cohost.state`, fires
  // approve/dismiss RPCs, and supplies the two facts only it holds — the
  // renderer-local cloud-AI consent and the entitlement snapshot. It NEVER
  // talks to the web.
  const [cohostState, setCohostState] = useState<CohostState | null>(null)
  const [cohostSettings, setCohostSettings] = useState<CohostSettings | null>(null)
  // The Buddy on stream (`cohost.buddy.state`, plan 164 Phase C): the state
  // and the bubble that is up; null until the backend reported. Plan 191: only
  // the overlay push and the Comments-window relay below read it, so it stays
  // out of core and a bubble's show or expiry re-renders no Studio view.
  const [buddyOverlay, setBuddyOverlay] = useState<BuddyOverlaySnapshot | null>(null)
  const cohostSettingsRef = useRef(cohostSettings)
  cohostSettingsRef.current = cohostSettings
  const [cohostActionPending, setCohostActionPending] = useState(false)
  const cohostStateRef = useRef<CohostState | null>(null)
  const streamTitleRef = useRef<string | null>(null)
  streamTitleRef.current =
    captureConfig.streaming.targets.find((target) => target.enabled && target.scheduledEventId)
      ?.scheduledEventTitle ??
    (streamMetadataDraft?.title?.trim() || null)

  const commitCohostState = useCallback((next: CohostState): void => {
    const previous = cohostStateRef.current
    const merged = applyCohostState(previous, next)
    if (merged === previous) return
    cohostStateRef.current = merged
    setCohostState(merged)
    // Toast discipline: the pane and the destination chip already show every
    // co-host state. Only a NEW failure (reason + server error code) is news;
    // backoff retries of the same failure stay silent.
    // Plan 140 S1: the backend ends a running session when Premium lapses
    // mid-stream (or the account signs out). The chip only turns "off", so
    // one plain, untinted line says why; a streamer's own Stop stays silent.
    // Plan 174 S2.4: failures and stops share one id and carry their fix.
    const statusToast = cohostStatusToast(previous, merged)
    if (statusToast) {
      const detail = cohostStatusDetail(merged)
      if (detail) console.warn('[buddy] stopped:', detail)
      // Sidekick's status reaches the Studio on its own (at launch too):
      // an entry behind the bell with its fix, never a toast.
      withAppNotifications((app) => app.publishSidekickStatus(statusToast, beginVideorcSignIn))
    }
  }, [])

  const cohostGate = useMemo(() => liveCohostGate(entitlements), [entitlements])
  // Plan 209 S20: `/buddy` reads the consent and Buddy's Premium gate when
  // asked (a render-body mirror, like the refs above; no effect).
  const buddyActGateRef = useRef({ consent: aiConsent, entitled: cohostGate.allowed })
  buddyActGateRef.current = { consent: aiConsent, entitled: cohostGate.allowed }
  const cohostEnabled = cohostSettings?.enabled === true
  const cohostListen = cohostSettings?.listen === true
  const cohostLiveSessionId = liveChatSnapshot.sessionId ?? null

  // Persisted co-host preferences live in the backend profile, not in local
  // settings — the engine reads the same row when it builds a tick.
  useEffect(() => {
    if (!client || wsStatus !== 'connected') return
    let cancelled = false
    void Promise.all([
      client.request<CohostSettings>('cohost.settings.get').catch(() => null),
      client.request<CohostState>('cohost.status').catch(() => null),
      // An older backend has no Buddy overlay (plan 164); the avatar stays off.
      client.requestTyped('cohost.buddy.status').catch(() => null)
    ]).then(([nextSettings, nextState, nextBuddy]) => {
      if (cancelled) return
      if (nextSettings) setCohostSettings(nextSettings)
      if (nextState) commitCohostState(nextState)
      if (nextBuddy) setBuddyOverlay(nextBuddy)
    })
    return () => {
      cancelled = true
    }
  }, [client, commitCohostState, wsStatus])

  // The cloud status once per connection; `cloud.state` keeps it current. An
  // older backend has no cloud, and the Livestream section simply stays away.
  useEffect(() => {
    if (!client || wsStatus !== 'connected') return
    let cancelled = false
    void client
      .requestTyped('cloud.status')
      .then((next) => {
        if (!cancelled) commitCloudStatus(next)
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [client, commitCloudStatus, wsStatus])

  // Plan 223: the watchdog's alerts once per connection (a reload mid-stream
  // must show the open card); `watchdog.alerts` keeps them current. The
  // toasts, the system notification and the fixes live in a chunk loaded
  // with the first alert.
  useEffect(() => {
    if (!client || wsStatus !== 'connected') return
    let cancelled = false
    void client
      .requestTyped('watchdog.alerts.list')
      .then((view) => {
        if (!cancelled) setWatchdogAlerts(view.alerts)
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [client, wsStatus])
  const watchdogDeps = useCallback(
    () => ({
      client,
      live: () => watchdogLiveRef.current,
      source: () => studioActionSourceRef.current?.() ?? null,
      openStudioPanel: (panel: 'assets' | 'layouts') => openWorkspaceTab(panel)
    }),
    [client]
  )
  useEffect(() => {
    const previous = watchdogAlertsRef.current
    watchdogAlertsRef.current = watchdogAlerts
    const withdrawn = watchdogWithdrawnRef.current.splice(0)
    if (previous.length === 0 && watchdogAlerts.length === 0) return
    void import('@/lib/watchdog-surface').then((surface) =>
      surface.onWatchdogAlertsChanged(previous, watchdogAlerts, watchdogDeps())
    )
    // Plan 250: each open alert is an entry behind the bell, on its subject.
    void Promise.all([
      import('@/lib/notifications'),
      import('@/lib/notifications/sources/watchdog')
    ]).then(([{ notifications }, source]) =>
      source.syncWatchdogAlerts(
        notifications,
        previous,
        watchdogAlerts,
        {
          fix: (alert, fix) => watchdogActRef.current({ kind: 'fix', alert, fix }),
          acknowledge: (alert) => watchdogActRef.current({ kind: 'acknowledge', alert }),
          snooze: (alert, scope) => watchdogActRef.current({ kind: 'snooze', alert, scope })
        },
        { withdrawn }
      )
    )
  }, [watchdogAlerts, watchdogDeps])
  const watchdogAct = useCallback(
    (action: WatchdogAction) => {
      void import('@/lib/watchdog-surface').then((surface) => {
        if (action.kind === 'fix')
          return surface.runWatchdogFix(action.alert, action.fix, watchdogDeps())
        if (action.kind === 'acknowledge')
          return surface.acknowledgeWatchdogAlert(client, action.alert.id)
        return surface.snoozeWatchdogAlert(client, action.alert.id, action.scope)
      })
    },
    [client, watchdogDeps]
  )
  watchdogActRef.current = watchdogAct
  // The notification's click, a fix from the Stream Manager and the idle
  // time for still-there (plan 223 A6, A7), mounted from the lazy chunk.
  // Plan 249 S26: a cloud room on air is live too: it has no local session,
  // and its alerts notify like any livestream's.
  const watchdogLive =
    sessionIsLive(recording) || cloudRoomActivityFromCloudStatus(cloudStatus) === 'live'
  watchdogLiveRef.current = watchdogLive
  useEffect(() => {
    let dispose: (() => void) | null = null
    let cancelled = false
    void import('@/lib/watchdog-surface').then((surface) => {
      if (cancelled) return
      dispose = surface.mountWatchdogSurface({
        client,
        live: watchdogLive,
        alerts: () => watchdogAlertsRef.current,
        act: (alert, fix) => watchdogAct({ kind: 'fix', alert, fix })
      })
    })
    return () => {
      cancelled = true
      dispose?.()
    }
  }, [client, watchdogLive, watchdogAct])

  const setCloudSettings = useCallback(
    async (patch: CloudSettingsPatch): Promise<void> => {
      if (!client) return
      return (await loadCloudNotices()).setCloudSettings(client, patch, commitCloudStatus)
    },
    [client, commitCloudStatus]
  )
  const refreshCloudAllowance = useCallback(async (): Promise<void> => {
    if (!client) return
    return (await loadCloudNotices()).refreshCloudAllowance(client, commitCloudStatus)
  }, [client, commitCloudStatus])
  const endCloudShow = useCallback(async (): Promise<void> => {
    if (!client) return
    if (cloudStatusRef.current?.room?.live && !(await stopOutputRef.current?.('live'))) return
    return (await loadCloudNotices()).endCloudShow(client, commitCloudStatus)
  }, [client, commitCloudStatus])
  // The result is never a toast: the Livestream row shows it (C6b). Only a
  // refusal of the click itself reaches one, as a warning.
  const runCloudTest = useCallback(
    async (outputs: CloudTestOutput[]): Promise<void> => {
      if (!client) return
      return (await loadCloudNotices()).runCloudTest(client, outputs, commitCloudStatus)
    },
    [client, commitCloudStatus]
  )
  // `cloudValue` is built after the starts below: Resume is one of them.

  useEffect(() => {
    if (
      !client ||
      wsStatus !== 'connected' ||
      (!(cloudStatus?.room?.phase === 'open' && cloudStatus.onAir?.thisDevice !== false) &&
        (!recording.sessionId || !['recording', 'streaming'].includes(recording.state)))
    )
      return
    let cancelled = false
    const showId = cloudStatus?.room?.phase === 'open' ? cloudStatus.show?.id : undefined
    const sessionId = showId ?? recording.sessionId!
    const configured = showId
      ? client.requestTyped('cloud.marker.voice.configure', { showId, consent: aiConsent })
      : client.requestTyped('session.marker.voice.configure', { sessionId, consent: aiConsent })
    void configured
      .then((listening) => {
        if (!cancelled) setMarkerVoice({ sessionId, listening })
      })
      .catch((error) => {
        if (!cancelled)
          setMarkerVoice({
            sessionId,
            listening: {
              state: 'blocked',
              reasonCode: 'configuration_failed',
              message: error instanceof Error ? error.message : "Couldn't enable voice markers."
            }
          })
      })
    return () => {
      cancelled = true
    }
  }, [
    client,
    wsStatus,
    recording.sessionId,
    recording.state,
    aiConsent,
    cohostEnabled,
    cohostListen,
    cohostGate.allowed,
    cohostState?.status,
    cloudStatus?.room?.phase,
    cloudStatus?.show?.id,
    cloudStatus?.onAir?.thisDevice
  ])
  // The Buddy on stream (plan 164 S-C2, plan 168 S-B1, plan 260 S1.2d). The
  // backend owns the state and the bubble and draws the pet from its atlas
  // and the bubble from its line; this renderer names, once per output
  // canvas, the line that is up, the persona's bubble style, the canvas and
  // the Buddy's rect there (`buddy.overlay.set`, no pixels), and the backend
  // draws it into the `buddy_overlay` slot (anchored above the pet's head),
  // or clears the slot when the bubble ends. A push happens on every change
  // of bubble, style, placement or canvas, whether or not a session runs: the
  // slot is app-global. Latest wins: the backend draws only the line that is
  // still up, and this effect stops at a newer state.
  const buddyPersona = cohostSettings?.persona ?? null
  const buddyTargetsKey = useMemo(
    () =>
      JSON.stringify(
        buddyOverlayTargetPlan({
          streamEnabled: captureConfig.streamEnabled,
          recordingVideo: captureConfig.video,
          streamVideo: auxiliaryStreamOutputVideoSettings(
            captureConfig.video,
            captureConfig.streamEnabled ? captureConfig.streaming : undefined
          ),
          verticalLeg: simulcastLegVideo(captureConfig),
          layout: overlayLayout.buddy
        })
      ),
    [captureConfig, overlayLayout.buddy]
  )
  const buddyPushEpochRef = useRef(0)
  const buddyPushedKeyRef = useRef<string | null>(null)
  useEffect(() => {
    if (wsStatus !== 'connected') buddyPushedKeyRef.current = null
  }, [wsStatus])
  useEffect(() => {
    if (!client || wsStatus !== 'connected' || !buddyPersona) return
    const targets = JSON.parse(buddyTargetsKey) as ReturnType<typeof buddyOverlayTargetPlan>
    if (targets.length === 0) return
    const bubble = buddyOverlay?.bubble?.text ?? null
    const style = buddyPersona.bubbleStyle
    const key = buddyOverlayKey({ bubble, style, targets })
    if (key === buddyPushedKeyRef.current) return
    const epoch = ++buddyPushEpochRef.current
    void (async () => {
      if (bubble === null) {
        await client.requestTyped('buddy.overlay.clear', {})
      } else {
        for (const target of targets) {
          if (epoch !== buddyPushEpochRef.current) return
          await client.requestTyped('buddy.overlay.set', {
            target: target.target,
            text: bubble,
            style,
            canvasWidth: target.canvasWidth,
            canvasHeight: target.canvasHeight,
            rect: target.rect
          })
        }
      }
      if (epoch === buddyPushEpochRef.current) buddyPushedKeyRef.current = key
    })().catch((error: unknown) => {
      // The line ended or was replaced while it was named: the newer state
      // is already on its way here, so there is nothing to report.
      if ((error as { code?: unknown } | null)?.code === 'buddy-overlay-stale') return
      console.warn(`Buddy overlay: ${error instanceof Error ? error.message : String(error)}`)
    })
  }, [client, wsStatus, buddyPersona, buddyOverlay, buddyTargetsKey])

  // Start with the live-chat session, and re-assert on a consent flip.
  // The backend applies changed consent in place and returns its confirmed
  // state; unchanged consent is idempotent. It stops itself when chat ends.
  useEffect(() => {
    if (!client || wsStatus !== 'connected') return
    if (!cohostLiveSessionId || !cohostEnabled || !cohostGate.allowed) return
    let cancelled = false
    void client
      .request<CohostState>('cohost.start', {
        sessionId: cohostLiveSessionId,
        consentToProcessChat: aiConsent,
        streamTitle: streamTitleRef.current
      })
      .then((state) => {
        if (!cancelled) commitCohostState(state)
      })
      .catch(() => {
        // A failed start is not silent: the engine reports the reason through
        // `cohost.state`, which the pane and the chip already render.
      })
    return () => {
      cancelled = true
    }
  }, [
    aiConsent,
    client,
    cohostEnabled,
    cohostGate.allowed,
    cohostLiveSessionId,
    commitCohostState,
    wsStatus
  ])

  const patchCohostSettings = useCallback(
    async (patch: CohostSettingsPatch): Promise<void> => {
      if (!client) throw offlineError()
      const next = await client.request<CohostSettings>('cohost.settings.set', patch)
      setCohostSettings(next)
    },
    [client]
  )

  // The Buddy Live switch (plan 174 S3.14a, D7). Consent comes first: on
  // without it only asks (the Buddy page's consent dialog), and nothing is
  // written until the streamer accepts. On is `{enabled: true}` alone: one
  // click never grants consent and the microphone at once, so listening
  // keeps its own switch and its own disclosure.
  const [buddyConsentRequested, setBuddyConsentRequested] = useState(false)
  const setBuddyLive = useCallback(
    async (on: boolean): Promise<void> => {
      if (on && !aiConsent) {
        setBuddyConsentRequested(true)
        return
      }
      await patchCohostSettings(buddyLiveSettingsPatch(on))
    },
    [aiConsent, patchCohostSettings]
  )
  const answerBuddyConsent = useCallback(
    async (accepted: boolean): Promise<void> => {
      setBuddyConsentRequested(false)
      if (!accepted) return
      setAiConsent(true)
      await patchCohostSettings(buddyLiveSettingsPatch(true))
    },
    [patchCohostSettings, setAiConsent]
  )

  // Plan 119 S15: with "Make a clean cut of every recording" on, a finished
  // recording starts its clean cut once. The decision, the ledger and the
  // call live in lib/clean-cut-auto.ts, loaded only when a session finalizes.
  const autoRunCleanCutRef = useRef<((event: RecordingFinalizationEvent) => void) | null>(null)
  autoRunCleanCutRef.current = (event) => {
    const activeClient = clientRef.current
    if (!activeClient) return
    void import('@/lib/clean-cut-auto')
      .then((auto) =>
        auto.autoRunCleanCut(event, {
          request: activeClient.request.bind(activeClient),
          sessions: sessionsRef.current,
          consent: aiConsent,
          entitlements,
          capabilities: aiCapabilities
        })
      )
      .catch(() => undefined)
  }

  const runCohostAction = useCallback(
    async (
      method:
        | 'cohost.question.answered'
        | 'cohost.question.dismiss'
        | 'cohost.question.restore'
        | 'cohost.flag.dismiss'
        | 'cohost.promise.done'
        | 'cohost.promise.dismiss'
        | 'cohost.recap.dismiss'
        | 'cohost.recap.draft'
        | 'cohost.author.greeted'
        | 'cohost.utterance.approve'
        | 'cohost.utterance.dismiss'
        | 'cohost.utterance.say',
      params:
        | CohostQuestionParams
        | CohostFlagParams
        | CohostPromiseParams
        | CohostRecapParams
        | CohostAuthorParams
        | CohostUtteranceParams
        | CohostSayParams
    ): Promise<CohostState> => {
      if (!client) throw offlineError()
      setCohostActionPending(true)
      try {
        const state = await client.request<CohostState>(method, params)
        commitCohostState(state)
        return state
      } finally {
        setCohostActionPending(false)
      }
    },
    [client, commitCohostState]
  )

  const markCohostQuestionAnswered = useCallback(
    (questionId: string, sessionId?: string): void => {
      const target = sessionId ?? cohostStateRef.current?.sessionId
      if (!target) return
      void runCohostAction('cohost.question.answered', { sessionId: target, questionId }).catch(
        (error: unknown) => reportError(error)
      )
    },
    [reportError, runCohostAction]
  )

  // Buddy's automatic card (plan 060 S1): the ENGINE decides (cadence, roles,
  // safety gate, one command per decision with an engine-wide generation) and
  // the renderer only executes it. Always-set semantics: an automatic path
  // must never read a repeat as "un-pin" (the H key keeps its toggle). No
  // renderer history: a command the message list cannot serve is simply not
  // executed, and the engine never asks for the same message twice. Failures
  // stay quiet; the backend's status is the truth either way.
  const cohostAutoHighlightGeneration = cohostState?.autoHighlight?.generation ?? 0
  const cohostAutoHighlightMessageId = cohostState?.autoHighlight?.messageId ?? null
  const executeCohostAutoHighlightRef = useRef<(messageId: string) => void>(() => {})
  executeCohostAutoHighlightRef.current = (messageId) => {
    // A card the streamer is setting by hand (H pressed, PNG still
    // rendering) always wins: the engine only sees the backend phase, which
    // is still idle while the manual apply is in flight. The engine reclaims
    // an unserved command after its apply timeout.
    if (commentHighlightApplyingId !== null) return
    const message = liveChatSnapshotRef.current.messages.find(
      (candidate) => candidate.id === messageId
    )
    if (!message || !commentCanHighlight(message)) return
    const intent = ++commentHighlightIntentRef.current
    // Plan 225 B6: a milestone welcome's row goes on as the milestone card.
    const milestone = cohostState?.utterances?.find(
      (utterance) => utterance.milestone?.messageId === messageId
    )?.milestone
    void applyCommentHighlight(message, undefined, intent, { alwaysSet: true, milestone })
      .then((state) => {
        if (state && commentHighlightIntentRef.current === intent) {
          publishCommentHighlightState(state)
        }
      })
      .catch(async () => {
        const authoritative = await client
          ?.request<CommentHighlightState>('comments.highlight.status')
          .catch(() => null)
        if (authoritative && commentHighlightIntentRef.current === intent) {
          publishCommentHighlightState(authoritative)
        }
      })
  }
  useEffect(() => {
    if (cohostAutoHighlightGeneration === 0 || !cohostAutoHighlightMessageId) return
    executeCohostAutoHighlightRef.current(cohostAutoHighlightMessageId)
  }, [cohostAutoHighlightGeneration, cohostAutoHighlightMessageId])

  // Plan 156: the Activity auto-show engine. Manual and Buddy cards always
  // win — auto only fires into an idle slot with no apply in flight, never
  // un-pins (always-set semantics), and a backlog or History view never
  // replays: the queue reseeds on session change and on switch-on, so only
  // what arrives from "now" is shown. Draining needs no timer — when the
  // backend expires a card it pushes comments.highlight.status, the phase
  // flips to idle, and this effect pops the next pending celebration.
  // Failures stay quiet; the backend's status is the truth either way.
  const autoShowActivityEnabled =
    commentsWindow.autoShowActivity && Boolean(liveChatSnapshot.sessionId)
  const activityAutoShowQueueRef = useRef<AutoShowQueue | null>(null)
  const activityAutoShowSessionRef = useRef<string | null>(null)
  useEffect(() => {
    if (!autoShowActivityEnabled) {
      // Off (or no live session): forget the queue so the next enable starts
      // from "now" instead of replaying what arrived while it was off.
      activityAutoShowQueueRef.current = null
      activityAutoShowSessionRef.current = null
      return
    }
    let cancelled = false
    void import('@/lib/activity-auto-highlight')
      .then(({ enqueueAutoShow, seedAutoShowQueue, takeNextAutoShow }) => {
        if (cancelled) return
        const sessionId = liveChatSnapshot.sessionId ?? null
        const seeded = activityAutoShowQueueRef.current
        if (!seeded || activityAutoShowSessionRef.current !== sessionId) {
          activityAutoShowQueueRef.current = seedAutoShowQueue(liveChatSnapshot.messages)
          activityAutoShowSessionRef.current = sessionId
          return
        }
        const queue = enqueueAutoShow(seeded, liveChatSnapshot.messages)
        activityAutoShowQueueRef.current = queue
        if (commentHighlightState.phase !== 'idle' || commentHighlightApplyingId !== null) return
        const next = takeNextAutoShow(queue, liveChatSnapshot.messages, Date.now())
        activityAutoShowQueueRef.current = next.queue
        const message = next.message
        if (!message) return
        const intent = ++commentHighlightIntentRef.current
        void applyCommentHighlight(message, undefined, intent, { alwaysSet: true })
          .then((state) => {
            if (state && commentHighlightIntentRef.current === intent) {
              publishCommentHighlightState(state)
            }
          })
          .catch(async () => {
            // The card stays where the backend says it is; never guess.
            const authoritative = await client
              ?.request<CommentHighlightState>('comments.highlight.status')
              .catch(() => null)
            if (authoritative && commentHighlightIntentRef.current === intent) {
              publishCommentHighlightState(authoritative)
            }
          })
      })
      .catch(() => undefined)
    return () => {
      cancelled = true
    }
  }, [
    applyCommentHighlight,
    autoShowActivityEnabled,
    client,
    commentHighlightApplyingId,
    commentHighlightState.phase,
    liveChatSnapshot,
    publishCommentHighlightState
  ])

  // One relayed value for the detached Comments window: the window never
  // re-derives Premium or consent, it renders what the main renderer resolved.
  // Presence is unconditional: before the engine reports (or when it is off)
  // the relay carries the off shape, never null.
  const buddyShowOnStream = overlayLayout.buddy.showOnStream
  const buddyShowInRecording = overlayLayout.buddy.showInRecording
  const chatOnStream = overlayLayout.chat.showOnStream
  const cohostAutoChat = cohostSettings?.autoChat
  const cohostWindowState = useMemo<CohostWindowState>(
    () => ({
      state: cohostState ?? offCohostState(),
      entitled: cohostGate.allowed,
      entitlementReason: cohostGate.allowed ? null : cohostGate.reason,
      upgradeUrl: (cohostGate.allowed ? undefined : cohostGate.upgradeUrl) ?? null,
      consented: aiConsent,
      enabled: cohostEnabled,
      listen: cohostListen,
      // The Buddy on stream (plan 164 S-C4): the pane's header operates it.
      ...(buddyPersona
        ? {
            buddy: {
              persona: {
                id: buddyPersona.id,
                name: buddyPersona.name,
                images: buddyPersona.images,
                bubbleStyle: buddyPersona.bubbleStyle,
                source: buddyPersona.source,
                // Plan 168 S-D3: the header's living preview wears the same pack.
                avatar: buddyPersona.avatar,
                motion: buddyPersona.motion
              },
              state: buddyOverlay?.state ?? 'idle',
              bubble: buddyOverlay?.bubble?.text ?? null,
              showOnStream: buddyShowOnStream,
              showInRecording: buddyShowInRecording
            }
          }
        : {}),
      ...(cohostAutoChat ? { autoChat: cohostAutoChat } : {}),
      // Plan 215 G: the chat pane's Chat on stream switch.
      chatOnStream
    }),
    [
      aiConsent,
      chatOnStream,
      cohostAutoChat,
      cohostEnabled,
      cohostGate,
      cohostListen,
      cohostState,
      buddyOverlay,
      buddyPersona,
      buddyShowOnStream,
      buddyShowInRecording
    ]
  )

  const cohostWindowStateRef = useRef(cohostWindowState)
  useEffect(() => {
    cohostWindowStateRef.current = cohostWindowState
    void window.videorc?.pushCohostWindowState?.(cohostWindowState)
  }, [cohostWindowState])

  // Buddy's settings from the Comments window (plan 119): its Buddy Live
  // switch, nudge, consent dialog and one-time listening card, and the
  // posting mode (plan 164 S-D6, plan 174 S3.14a). The settings and cloud-AI
  // consent are main-renderer owned, so the window asks and gets the resolved
  // window state back. The save is `cohostEnableRelayPatch` (plan 174 S0.2,
  // S3.14a): `enabled` only when it changes, and `listen: true` only in the
  // command that turns Buddy on or one that carries `grantListen` (the
  // listening card), so a mode change saves `{autoChat}` alone and the
  // consent dialog's accept grants consent without turning listening on.
  useEffect(() => {
    const off = window.videorc?.onCohostEnableRequest?.((command: CohostEnableCommand) => {
      void (async () => {
        if (command.grantConsent === true) setAiConsent(true)
        if (!client) throw offlineError()
        // The mode control and behaviour switches ride the same save, merged
        // into the stored block so the templates and cooldowns stay.
        const autoChat = command.autoChat
          ? mergeAutoChatRelayPatch(cohostSettingsRef.current?.autoChat ?? null, command.autoChat)
          : null
        const current = cohostSettingsRef.current
        const patch = cohostEnableRelayPatch(current, command, autoChat)
        const next =
          current && Object.keys(patch).length === 0
            ? current
            : await client.request<CohostSettings>('cohost.settings.set', patch)
        setCohostSettings(next)
        return {
          ...cohostWindowStateRef.current,
          consented: command.grantConsent === true || cohostWindowStateRef.current.consented,
          enabled: next.enabled,
          listen: next.listen === true,
          autoChat: next.autoChat
        } satisfies CohostWindowState
      })()
        .then(async (state) => {
          await window.videorc?.pushCohostEnableResult?.({
            requestId: command.requestId,
            ok: true,
            value: state
          })
        })
        .catch(async (error) => {
          await window.videorc?.pushCohostEnableResult?.({
            requestId: command.requestId,
            ok: false,
            error: error instanceof Error ? error.message : "Couldn't change the Sidekick setting."
          })
        })
    })
    return off
  }, [client, setAiConsent])

  useEffect(() => {
    const off = window.videorc?.onCohostActionRequest?.((command: CohostActionCommand) => {
      void (async () => {
        if (!client) throw offlineError()
        // The Buddy's own actions (plan 164 S-C4): the Say box and the output
        // switch. The Say box is one utterance (D7): it posts per the chat
        // mode when the window named its live session, and bubbles at once
        // when the Buddy is on some output. The backend owns the bubble.
        if (command.kind === 'buddy-say') {
          return runCohostAction('cohost.utterance.say', {
            ...(command.sessionId ? { sessionId: command.sessionId } : {}),
            text: command.text,
            state: command.state
          })
        }
        // Plan 168 S-D3: a reaction chip; the backend plays it on air.
        if (command.kind === 'buddy-react') {
          await client.requestTyped('cohost.pet.react', { reaction: command.reaction })
          return cohostStateRef.current ?? offCohostState()
        }
        if (command.kind === 'buddy-show-on-stream') {
          const current = overlayLayoutRef.current
          if (current.buddy.showOnStream !== command.showOnStream) {
            await setOverlayLayout({
              ...current,
              buddy: { ...current.buddy, showOnStream: command.showOnStream }
            })
          }
          return cohostStateRef.current ?? offCohostState()
        }
        // Plan 215 G (D5): Chat on stream, the same overlay write.
        if (command.kind === 'chat-show-on-stream') {
          const current = overlayLayoutRef.current
          if (current.chat.showOnStream !== command.showOnStream) {
            await setOverlayLayout({
              ...current,
              chat: { ...current.chat, showOnStream: command.showOnStream }
            })
          }
          return cohostStateRef.current ?? offCohostState()
        }
        if (command.kind === 'dismiss-flag') {
          return runCohostAction('cohost.flag.dismiss', {
            sessionId: command.sessionId,
            messageId: command.targetId
          })
        }
        // Plan 068 D8: promises and recaps, relayed like questions.
        if (command.kind === 'promise-done' || command.kind === 'promise-dismiss') {
          return runCohostAction(
            command.kind === 'promise-done' ? 'cohost.promise.done' : 'cohost.promise.dismiss',
            { sessionId: command.sessionId, promiseId: command.targetId }
          )
        }
        if (command.kind === 'recap-dismiss' || command.kind === 'recap-draft') {
          return runCohostAction(
            command.kind === 'recap-draft' ? 'cohost.recap.draft' : 'cohost.recap.dismiss',
            { sessionId: command.sessionId }
          )
        }
        // Plan 068 D9: the Greeted button on a "Say hi" row.
        if (command.kind === 'author-greeted') {
          return runCohostAction('cohost.author.greeted', {
            sessionId: command.sessionId,
            authorKey: command.targetId
          })
        }
        // Plan 164 S-D2 / D7: the Buddy's proposed cards and the Say box.
        if (command.kind === 'approve-utterance' || command.kind === 'dismiss-utterance') {
          return runCohostAction(
            command.kind === 'approve-utterance'
              ? 'cohost.utterance.approve'
              : 'cohost.utterance.dismiss',
            { sessionId: command.sessionId, utteranceId: command.targetId }
          )
        }
        if (command.kind === 'say-utterance') {
          return runCohostAction('cohost.utterance.say', {
            sessionId: command.sessionId,
            text: command.text ?? '',
            ...(command.state ? { state: command.state } : {})
          })
        }
        const method =
          command.kind === 'answered'
            ? 'cohost.question.answered'
            : command.kind === 'restore'
              ? 'cohost.question.restore'
              : 'cohost.question.dismiss'
        return runCohostAction(method, {
          sessionId: command.sessionId,
          questionId: command.targetId
        })
      })()
        .then(async (state) => {
          await window.videorc?.pushCohostActionResult?.({
            requestId: command.requestId,
            ok: true,
            value: state
          })
        })
        .catch(async (error) => {
          await window.videorc?.pushCohostActionResult?.({
            requestId: command.requestId,
            ok: false,
            error: error instanceof Error ? error.message : 'Sidekick action failed.'
          })
        })
    })
    return off
  }, [client, runCohostAction, setOverlayLayout])

  const refreshAiReadinessForClient = useCallback(
    async (
      activeClient: BackendClient | null,
      accountSnapshot: VideorcAccountSnapshot | null,
      isCurrent: () => boolean = () => true
    ) => {
      if (!isCurrent()) {
        return
      }
      if (!activeClient || accountSnapshot?.status !== 'signed-in') {
        setAiCapabilities(null)
        setAiQuota(null)
        setAiReadinessError(null)
        setAiReadinessLoading(false)
        return
      }

      setAiReadinessLoading(true)
      try {
        const [nextCapabilities, nextQuota] = await Promise.all([
          activeClient.request<AiCapabilities>('ai.capabilities.get'),
          activeClient.request<AiQuotaStatus>('ai.quota.get')
        ])
        if (!isCurrent()) {
          return
        }
        setAiCapabilities(nextCapabilities)
        setAiQuota(nextQuota)
        setAiReadinessError(null)
      } catch (error) {
        if (!isCurrent()) {
          return
        }
        setAiCapabilities(null)
        setAiQuota(null)
        setAiReadinessError(error instanceof Error ? error.message : String(error))
      } finally {
        if (isCurrent()) {
          setAiReadinessLoading(false)
        }
      }
    },
    []
  )

  const refreshAccountSnapshotForClient = useCallback(
    async (
      activeClient: BackendClient
    ): Promise<{
      snapshot: VideorcAccountSnapshot
      isCurrent: () => boolean
    } | null> => {
      const coordinator = accountSnapshotCoordinatorRef.current
      const token = coordinator.beginRefresh()
      if (!token) return null

      let inFlight = accountRefreshInFlightRef.current
      if (!inFlight || inFlight.client !== activeClient) {
        const refreshAccount = window.videorc?.refreshAccount
        inFlight = {
          client: activeClient,
          promise: refreshAccount
            ? refreshAccount()
            : activeClient
                .requestTyped('account.get')
                .then((snapshot) => ({ outcome: 'refreshed' as const, snapshot }))
        }
        accountRefreshInFlightRef.current = inFlight
      }

      let result: VideorcAccountRefreshResult
      try {
        result = await inFlight.promise
      } finally {
        if (accountRefreshInFlightRef.current === inFlight) {
          accountRefreshInFlightRef.current = null
        }
      }
      // Deferral is Main's designed answer during capture, not a failure: keep
      // the current snapshot and replay once the session is idle.
      if (result.outcome === 'deferred') {
        accountRefreshDeferredRef.current = true
        return null
      }
      accountRefreshDeferredRef.current = false
      const snapshot = result.snapshot
      if (
        !snapshot ||
        !coordinator.canCommit(token) ||
        clientRef.current !== activeClient ||
        wsStatusRef.current !== 'connected'
      ) {
        return null
      }
      setAccount(snapshot)
      return {
        snapshot,
        isCurrent: () =>
          coordinator.isCurrent(token) &&
          clientRef.current === activeClient &&
          wsStatusRef.current === 'connected'
      }
    },
    []
  )

  const appendLog = useCallback((log: BackendLogEvent) => {
    setLogs((current) => [...current.slice(-79), log])
  }, [])

  const applyPreviewLiveStatus = useCallback(
    (status: PreviewLiveStatus) => {
      if (nativePreviewSurfaceEnabled && !isPreviewSurfaceTransport(status.transport)) {
        setPreviewLoading(false)
        setPreviewUrl(null)
        return
      }
      setPreviewLiveStatus(status)
      setPreviewLoading(status.state === 'connecting' || status.state === 'reconnecting')
      setPreviewUrl(
        status.url
          ? `${status.url}${status.url.includes('?') ? '&' : '?'}cache=${Date.now()}`
          : null
      )
    },
    [nativePreviewSurfaceEnabled]
  )

  const applyPreviewSurfaceStatus = useCallback((status: PreviewSurfaceStatus) => {
    previewSurfaceStatusRef.current = status
    setPreviewSurfaceStatus(status)
  }, [])

  // Present results arrive per frame (~60/s); committing each one to React
  // state re-rendered every StudioContext consumer per frame and dominated the
  // renderer's CPU profile. The ref stays per-frame fresh for logic, the state
  // commit happens at telemetry cadence, and a flip of any field that drives
  // UI state machines (transport badges, suppression) commits immediately.
  const applyPreviewSurfaceStatusThrottled = useCallback(
    (status: PreviewSurfaceStatus) => {
      const previous = previewSurfaceStatusRef.current
      previewSurfaceStatusRef.current = status
      const significantChange =
        previous.state !== status.state ||
        previous.transport !== status.transport ||
        previous.backing !== status.backing ||
        previous.source !== status.source ||
        previous.framePollingSuppressed !== status.framePollingSuppressed ||
        previous.sourcePixelsPresent !== status.sourcePixelsPresent
      if (significantChange) {
        if (previewSurfaceStatusCommitTimerRef.current) {
          clearTimeout(previewSurfaceStatusCommitTimerRef.current)
          previewSurfaceStatusCommitTimerRef.current = null
        }
        previewSurfaceStatusLastCommitAtRef.current = Date.now()
        setPreviewSurfaceStatus(status)
        return
      }
      if (previewSurfaceStatusCommitTimerRef.current) {
        return
      }
      const elapsedMs = Date.now() - previewSurfaceStatusLastCommitAtRef.current
      const delayMs = Math.max(0, TELEMETRY_UI_COMMIT_INTERVAL_MS - elapsedMs)
      previewSurfaceStatusCommitTimerRef.current = setTimeout(() => {
        previewSurfaceStatusCommitTimerRef.current = null
        previewSurfaceStatusLastCommitAtRef.current = Date.now()
        setPreviewSurfaceStatus(previewSurfaceStatusRef.current)
      }, delayMs)
    },
    [setPreviewSurfaceStatus]
  )

  useEffect(
    () => () => {
      if (previewSurfaceStatusCommitTimerRef.current) {
        clearTimeout(previewSurfaceStatusCommitTimerRef.current)
        previewSurfaceStatusCommitTimerRef.current = null
      }
    },
    []
  )

  // diagnostics.stats streams at the backend's 4Hz cadence; the UI only needs
  // the latest snapshot once a second (latest wins, trailing commit).
  const commitDiagnosticStatsThrottled = useCallback((stats: DiagnosticStats) => {
    diagnosticStatsPendingRef.current = stats
    if (diagnosticStatsCommitTimerRef.current) {
      return
    }
    const elapsedMs = Date.now() - diagnosticStatsLastCommitAtRef.current
    const delayMs = Math.max(0, TELEMETRY_UI_COMMIT_INTERVAL_MS - elapsedMs)
    diagnosticStatsCommitTimerRef.current = setTimeout(() => {
      diagnosticStatsCommitTimerRef.current = null
      diagnosticStatsLastCommitAtRef.current = Date.now()
      if (diagnosticStatsPendingRef.current) {
        setDiagnosticStats(diagnosticStatsPendingRef.current)
      }
    }, delayMs)
  }, [])

  useEffect(
    () => () => {
      if (diagnosticStatsCommitTimerRef.current) {
        clearTimeout(diagnosticStatsCommitTimerRef.current)
        diagnosticStatsCommitTimerRef.current = null
      }
    },
    []
  )

  // Record start/stop latency (instant-record plan): a click arms the clock,
  // the authoritative status that completes the transition closes the sample.
  const recordLatencyTrackerRef = useRef(createRecordLatencyTracker())
  const recordClickAtRef = useRef<{ start: number | null; stop: number | null }>({
    start: null,
    stop: null
  })
  const [recordLatency, setRecordLatency] = useState<RecordLatencyState>({
    start: null,
    stop: null
  })
  const noteRecordClick = useCallback(
    (kind: RecordLatencyKind, origin: RecordLatencyOrigin = 'click') => {
      const now = performance.now()
      recordLatencyTrackerRef.current.markClick(kind, now, origin)
      if (origin === 'click') {
        recordClickAtRef.current[kind] = now
      }
    },
    []
  )
  const takeRecordClickEpochMs = useCallback((kind: RecordLatencyKind): number => {
    const perfNow = performance.now()
    const clickAt = recordClickAtRef.current[kind] ?? perfNow
    recordClickAtRef.current[kind] = null
    return clickEpochMs(clickAt, perfNow, Date.now())
  }, [])

  const applyRecordingStatus = useCallback(
    (status: RecordingStatus) => {
      if (
        (status.state === 'recording' || status.state === 'streaming') &&
        !sessionIsReplayOnly(status)
      ) {
        // Go Live reports `recording` with a stream URL (plan 174 B-6). A
        // buffer-only session (plan 181) saves nothing, so it never becomes
        // the activity a finished session is announced as.
        lastSessionActivityRef.current = sessionActivity(status)
      }
      const replacedSessionId = recordingRef.current.sessionId
      if (
        status.sessionId &&
        replacedSessionId &&
        status.sessionId !== replacedSessionId &&
        sessionStartInFlightRef.current === null &&
        !sessionStartLifecycleActiveRef.current
      ) {
        // A session this renderer did not start replaced the one it did
        // (its end was missed): the old start intent says nothing about it.
        setActiveStartIntent(null)
      }
      recordingRef.current = status
      if (!isActiveRecordingState(status.state)) {
        // Plan 174 S3.1: whatever ended the session, an armed hotkey press
        // means nothing now, and the next start brings its own intent.
        endLivestreamArmedAtRef.current = null
        toast.dismiss(END_LIVESTREAM_ARMED_TOAST_ID)
        setActiveStartIntent(null)
      }
      if (status.state !== 'stopping') {
        setStopOverrun(false)
      }
      sourceStatusUnknownRef.current = false
      setSourceStatusKnown(true)
      sourceSelectionController.setSession(
        status.sessionId,
        status.state,
        sessionIsReplayOnly(status)
      )
      void sourceSelectionController.refresh()
      setRecording(status)
      syncFramePollingSuppressionRef.current?.()
      const latencySample = recordLatencyTrackerRef.current.observe(status, performance.now())
      if (latencySample) {
        setRecordLatency((current) => ({ ...current, [latencySample.kind]: latencySample }))
        appendLog({
          level: 'info',
          message: formatRecordLatencyLog(latencySample),
          timestamp: new Date().toISOString()
        })
        if (typeof performance.mark === 'function') {
          performance.mark(`videorc:record-${status.state}`)
        }
      }
    },
    [appendLog, sourceSelectionController]
  )

  // Smoke-only state hydration for harnesses that start a capture through a
  // second backend client. It uses the same authoritative status query and
  // reducer as normal bootstrap, without reloading the renderer mid-session.
  useEffect(() => {
    const smokeWindow = window as Window & {
      __videorcSmokeHydrateRecordingStatus?: () => Promise<RecordingStatus>
    }
    if (!runtimeInfo?.previewSmokeMode || !client) {
      delete smokeWindow.__videorcSmokeHydrateRecordingStatus
      return
    }
    smokeWindow.__videorcSmokeHydrateRecordingStatus = async () => {
      const status = await client.requestTyped('recording.status')
      applyRecordingStatus(status)
      return status
    }
    return () => {
      delete smokeWindow.__videorcSmokeHydrateRecordingStatus
    }
  }, [applyRecordingStatus, client, runtimeInfo?.previewSmokeMode])

  const queueNativePreviewSurfacePresentReport = useCallback(
    (activeClient: BackendClient, params: PreviewSurfacePresentParams) => {
      nativePreviewSurfacePresentReportPendingRef.current = params

      const flushReport = () => {
        if (
          nativePreviewSurfacePresentReportInFlightRef.current ||
          !nativePreviewSurfacePresentReportPendingRef.current
        ) {
          return
        }

        const elapsedSinceLastSendMs =
          Date.now() - nativePreviewSurfacePresentReportLastSentAtRef.current
        const delayMs = NATIVE_PREVIEW_SURFACE_PRESENT_REPORT_INTERVAL_MS - elapsedSinceLastSendMs
        if (delayMs > 0) {
          if (!nativePreviewSurfacePresentReportTimerRef.current) {
            nativePreviewSurfacePresentReportTimerRef.current = setTimeout(() => {
              nativePreviewSurfacePresentReportTimerRef.current = null
              flushReport()
            }, delayMs)
          }
          return
        }

        const nextParams = nativePreviewSurfacePresentReportPendingRef.current
        nativePreviewSurfacePresentReportPendingRef.current = null
        nativePreviewSurfacePresentReportInFlightRef.current = true
        nativePreviewSurfacePresentReportLastSentAtRef.current = Date.now()
        const reportAbort = new AbortController()
        nativePreviewSurfacePresentReportAbortRef.current = reportAbort
        void activeClient
          .request<PreviewSurfaceStatus>('preview.surface.present', nextParams, {
            signal: reportAbort.signal
          })
          .catch((error: unknown) => {
            if (!(error instanceof Error && error.name === 'AbortError')) {
              console.error('Native preview surface present report failed:', error)
            }
          })
          .finally(() => {
            if (nativePreviewSurfacePresentReportAbortRef.current === reportAbort) {
              nativePreviewSurfacePresentReportAbortRef.current = null
            }
            nativePreviewSurfacePresentReportInFlightRef.current = false
            flushReport()
          })
      }

      flushReport()
    },
    []
  )

  const resetNativePreviewCompositorTiming = useCallback(() => {
    nativePreviewCompositorPollIntervalSamplesRef.current = []
    nativePreviewCompositorPollRoundTripSamplesRef.current = []
    nativePreviewCompositorPresentRoundTripSamplesRef.current = []
    nativePreviewCompositorLastPollStartedAtRef.current = 0
    nativePreviewCompositorPollInFlightSkipsRef.current = 0
    nativePreviewRendererTimingFieldsCacheRef.current = null
  }, [])

  // These p95s feed the 250ms present reports; recomputing them (three array
  // sorts) for every 60Hz present burned measurable CPU for no extra signal.
  const nativePreviewRendererTimingStatusFields =
    useCallback((): NativePreviewRendererTimingFields => {
      const cached = nativePreviewRendererTimingFieldsCacheRef.current
      const nowMs = Date.now()
      if (
        cached &&
        nowMs - cached.computedAtMs < NATIVE_PREVIEW_SURFACE_PRESENT_REPORT_INTERVAL_MS
      ) {
        return cached.fields
      }
      const fields: NativePreviewRendererTimingFields = {
        nativePreviewRendererPollIntervalP95Ms: nativePreviewTimingPercentile(
          nativePreviewCompositorPollIntervalSamplesRef.current,
          0.95
        ),
        nativePreviewRendererPollRoundTripP95Ms: nativePreviewTimingPercentile(
          nativePreviewCompositorPollRoundTripSamplesRef.current,
          0.95
        ),
        nativePreviewRendererPresentRoundTripP95Ms: nativePreviewTimingPercentile(
          nativePreviewCompositorPresentRoundTripSamplesRef.current,
          0.95
        ),
        nativePreviewRendererPollInFlightSkips: nativePreviewCompositorPollInFlightSkipsRef.current
      }
      nativePreviewRendererTimingFieldsCacheRef.current = { fields, computedAtMs: nowMs }
      return fields
    }, [])

  const queueNativePreviewCompositorPresent = useCallback(
    (activeClient: BackendClient, status: CompositorStatus) => {
      if (mainPumpActiveRef.current) {
        nativePreviewCompositorPendingRef.current = null
        return
      }
      const updateCompositor =
        typeof window === 'undefined'
          ? undefined
          : window.videorc?.updateNativePreviewSurfaceCompositor
      const presentDecision = decideNativePreviewCompositorPresent({
        nativePreviewSurfaceEnabled,
        updateCompositorAvailable: Boolean(updateCompositor),
        recordingState: recordingRef.current.state
      })
      if (presentDecision.kind === 'disabled' || !updateCompositor) {
        nativePreviewCompositorPendingRef.current = null
        return
      }
      if (presentDecision.kind === 'suppress-starting') {
        nativePreviewCompositorPendingRef.current = null
        nativePreviewCompositorSuppressedPresentsRef.current += 1
        return
      }

      nativePreviewCompositorPendingRef.current = status
      if (nativePreviewCompositorPresentingRef.current) {
        return
      }

      nativePreviewCompositorPresentingRef.current = true
      const ownershipGeneration = nativePreviewRendererPumpOwnershipGenerationRef.current
      void (async () => {
        try {
          while (nativePreviewCompositorPendingRef.current) {
            if (
              mainPumpActiveRef.current ||
              ownershipGeneration !== nativePreviewRendererPumpOwnershipGenerationRef.current
            ) {
              break
            }
            const nextStatus = nativePreviewCompositorPendingRef.current
            nativePreviewCompositorPendingRef.current = null
            const updateParams = buildNativePreviewCompositorUpdateParams(
              nextStatus,
              nativePreviewRendererTimingStatusFields(),
              {
                recordingActive: isActiveRecordingState(recordingRef.current.state),
                windowOpen: previewWindowRef.current.open,
                platform: runtimeInfo?.platform ?? 'darwin',
                status: previewSurfaceStatusRef.current
              }
            )
            const presentStartedAt = performance.now()
            const surfaceStatus = await updateCompositor(updateParams)
            if (!rendererCompositorUpdateWasAccepted(surfaceStatus)) {
              nativePreviewCompositorSuppressedPresentsRef.current += 1
              return
            }
            if (
              mainPumpActiveRef.current ||
              ownershipGeneration !== nativePreviewRendererPumpOwnershipGenerationRef.current
            ) {
              nativePreviewCompositorSuppressedPresentsRef.current += 1
              return
            }
            recordNativePreviewTimingSample(
              nativePreviewCompositorPresentRoundTripSamplesRef.current,
              performance.now() - presentStartedAt
            )
            const rendererTimingFields = nativePreviewRendererTimingStatusFields()
            const pendingStatus =
              nativePreviewCompositorPendingRef.current as CompositorStatus | null
            if (
              pendingCompositorStatusSupersedes(pendingStatus, nextStatus, {
                includeSameRunFrameAdvance: false
              })
            ) {
              nativePreviewCompositorSuppressedPresentsRef.current += 1
              continue
            }
            const droppedFrames = nativePreviewDroppedFramesWithSuppressed(
              surfaceStatus,
              nativePreviewCompositorSuppressedPresentsRef.current
            )
            const nextSurfaceStatus: PreviewSurfaceStatus = {
              ...surfaceStatus,
              ...rendererTimingFields,
              framesRendered: Math.max(surfaceStatus.framesRendered, nextStatus.framesRendered),
              droppedFrames
            }
            applyPreviewSurfaceStatusThrottled(nextSurfaceStatus)
            const presentParams: PreviewSurfacePresentParams = {
              transport: surfaceStatus.transport,
              backing: surfaceStatus.backing,
              presentedFrameId: surfaceStatus.presentedFrameId,
              compositorFrameLag: surfaceStatus.compositorFrameLag,
              droppedFrames,
              inputToPresentLatencyMs: surfaceStatus.inputToPresentLatencyMs,
              inputToPresentLatencyP50Ms: surfaceStatus.inputToPresentLatencyP50Ms,
              inputToPresentLatencyP95Ms: surfaceStatus.inputToPresentLatencyP95Ms,
              inputToPresentLatencyP99Ms: surfaceStatus.inputToPresentLatencyP99Ms,
              presentFps: surfaceStatus.presentFps,
              intervalP95Ms: surfaceStatus.intervalP95Ms,
              intervalP99Ms: surfaceStatus.intervalP99Ms,
              ...rendererTimingFields,
              nativePreviewMainQueueWaitP95Ms: surfaceStatus.nativePreviewMainQueueWaitP95Ms,
              nativePreviewMainPresentP95Ms: surfaceStatus.nativePreviewMainPresentP95Ms,
              nativePreviewMainQueuedBehindCount: surfaceStatus.nativePreviewMainQueuedBehindCount,
              nativePreviewHelperRoundTripP95Ms: surfaceStatus.nativePreviewHelperRoundTripP95Ms,
              nativePreviewMainStatusFetchP95Ms: surfaceStatus.nativePreviewMainStatusFetchP95Ms,
              nativePreviewMainStatusFetchFailures:
                surfaceStatus.nativePreviewMainStatusFetchFailures,
              nativePreviewMainStatusFetchSuccesses:
                surfaceStatus.nativePreviewMainStatusFetchSuccesses,
              nativePreviewMainPresentedStatusAgeMs:
                surfaceStatus.nativePreviewMainPresentedStatusAgeMs,
              nativePreviewMainPresentedStatusAgeP95Ms:
                surfaceStatus.nativePreviewMainPresentedStatusAgeP95Ms,
              nativePreviewMainPresentedFrameAgeP95Ms:
                surfaceStatus.nativePreviewMainPresentedFrameAgeP95Ms,
              framePollingSuppressed: surfaceStatus.framePollingSuppressed,
              sourcePixelsPresent: surfaceStatus.sourcePixelsPresent
            }
            queueNativePreviewSurfacePresentReport(activeClient, presentParams)
            if (
              pendingCompositorStatusSupersedes(pendingStatus, nextStatus, {
                includeSameRunFrameAdvance: true
              })
            ) {
              nativePreviewCompositorSuppressedPresentsRef.current += 1
              continue
            }
          }
        } catch (error: unknown) {
          console.error('Native preview compositor present failed:', error)
        } finally {
          nativePreviewCompositorPresentingRef.current = false
          if (nativePreviewCompositorPendingRef.current && !mainPumpActiveRef.current) {
            queueNativePreviewCompositorPresent(
              activeClient,
              nativePreviewCompositorPendingRef.current
            )
          }
        }
      })()
    },
    [
      applyPreviewSurfaceStatusThrottled,
      nativePreviewRendererTimingStatusFields,
      nativePreviewSurfaceEnabled,
      queueNativePreviewSurfacePresentReport,
      runtimeInfo?.platform
    ]
  )

  useEffect(() => {
    if (!window.videorc?.getNativePreviewMainPumpActive) {
      return
    }
    let cancelled = false
    const applyMainPumpActive = (active: boolean): void => {
      const nextActive = active === true
      const wasActive = mainPumpActiveRef.current
      if (wasActive !== nextActive) {
        nativePreviewRendererPumpOwnershipGenerationRef.current += 1
        nativePreviewRendererFallbackActivatedAtRef.current =
          wasActive && !nextActive ? Date.now() : 0
        nativePreviewCompositorLatestStatusRef.current = rendererFallbackSeedCompositorStatus({
          wasMainPumpActive: wasActive,
          nextMainPumpActive: nextActive,
          latestStatus: nativePreviewCompositorLatestStatusRef.current
        })
      }
      mainPumpActiveRef.current = nextActive
      if (nextActive) {
        nativePreviewCompositorPendingRef.current = null
        nativePreviewSurfacePresentReportPendingRef.current = null
        nativePreviewSurfacePresentReportAbortRef.current?.abort()
        nativePreviewSurfacePresentReportAbortRef.current = null
        if (nativePreviewSurfacePresentReportTimerRef.current) {
          clearTimeout(nativePreviewSurfacePresentReportTimerRef.current)
          nativePreviewSurfacePresentReportTimerRef.current = null
        }
      }
      setMainPumpActive(nextActive)
    }
    void window.videorc.getNativePreviewMainPumpActive().then((active) => {
      if (!cancelled) {
        applyMainPumpActive(active === true)
      }
    })
    const unsubscribe = window.videorc.onNativePreviewMainPumpActive?.((active) => {
      applyMainPumpActive(active === true)
    })
    return () => {
      cancelled = true
      unsubscribe?.()
    }
  }, [])

  // While main pumps presents, the renderer has no use for the per-frame
  // compact frame-ready firehose — receiving even the small latest-wins lane
  // is unnecessary while main owns presentation. Mute it per connection;
  // unmute the moment this renderer must take over as the fallback pump.
  useEffect(() => {
    if (!client || wsStatus !== 'connected') {
      return
    }
    void client
      .request('events.setExcluded', {
        events: mainPumpActive ? ['preview.frameReady'] : []
      })
      .catch(() => {
        // Older backends without connection controls keep the full stream.
      })
  }, [client, wsStatus, mainPumpActive])

  useEffect(() => {
    if (!nativePreviewSurfaceEnabled || !client || wsStatus !== 'connected') {
      return
    }
    // No timer at all while the main process pumps presents: even a dormant
    // 60Hz setTimeout chain churns measurable renderer memory, and the effect
    // re-runs to start the fallback pump the moment main's socket drops.
    if (mainPumpActive) {
      return
    }

    let cancelled = false
    const tick = () => {
      if (cancelled) {
        return
      }
      // Dormant while the main process pumps presents from its own backend
      // socket; this 60Hz relay only resumes as the fallback if that drops.
      const surfaceLive =
        !mainPumpActiveRef.current && previewSurfaceStatusRef.current.state === 'live'
      if (surfaceLive) {
        const latestStatus = nativePreviewCompositorLatestStatusRef.current
        const pollStartedAt = performance.now()
        const previousPollStartedAt = nativePreviewCompositorLastPollStartedAtRef.current
        if (previousPollStartedAt > 0) {
          recordNativePreviewTimingSample(
            nativePreviewCompositorPollIntervalSamplesRef.current,
            pollStartedAt - previousPollStartedAt
          )
        }
        nativePreviewCompositorLastPollStartedAtRef.current = pollStartedAt
        if (latestStatus) {
          // A new frame, run, or scene presents immediately (its key differs);
          // an unchanged status is only re-presented as a bounded liveness
          // refresh instead of 60 times per second.
          const presentKey = `${latestStatus.runId ?? ''}:${latestStatus.framesRendered}:${latestStatus.sceneRevision ?? ''}`
          const lastPresent = nativePreviewFallbackLastPresentRef.current
          if (
            !lastPresent ||
            lastPresent.key !== presentKey ||
            pollStartedAt - lastPresent.at >= NATIVE_PREVIEW_FALLBACK_LIVENESS_REFRESH_MS
          ) {
            nativePreviewFallbackLastPresentRef.current = { key: presentKey, at: pollStartedAt }
            queueNativePreviewCompositorPresent(client, latestStatus)
          }
        }
      }
      nativePreviewCompositorPumpTimerRef.current = setTimeout(
        tick,
        NATIVE_PREVIEW_COMPOSITOR_POLL_INTERVAL_MS
      )
    }

    nativePreviewCompositorPumpTimerRef.current = setTimeout(
      tick,
      NATIVE_PREVIEW_COMPOSITOR_POLL_INTERVAL_MS
    )
    return () => {
      cancelled = true
      nativePreviewCompositorPollInFlightRef.current = false
      nativePreviewFallbackLastPresentRef.current = null
      if (nativePreviewCompositorPumpTimerRef.current) {
        clearTimeout(nativePreviewCompositorPumpTimerRef.current)
        nativePreviewCompositorPumpTimerRef.current = null
      }
    }
  }, [
    client,
    mainPumpActive,
    nativePreviewSurfaceEnabled,
    queueNativePreviewCompositorPresent,
    wsStatus
  ])

  const applyPreviewCameraStatus = useCallback((status: PreviewCameraStatus) => {
    previewCameraStatusRef.current = status
    setPreviewCameraStatus(status)
    const watch = nextCameraFrameRateWatch(cameraFrameRateWatchRef.current, status, Date.now())
    if (!sameCameraLowFrameRate(watch.low, cameraFrameRateWatchRef.current.low)) {
      setPreviewCameraLowFrameRate(watch.low)
    }
    cameraFrameRateWatchRef.current = watch
    setSourcePictureSizes((current) => sourcePictureSizesFromCapture(current, 'camera', status))
  }, [])

  const applyPreviewScreenStatus = useCallback((status: PreviewScreenStatus) => {
    previewScreenStatusRef.current = status
    setPreviewScreenStatus(status)
    setSourcePictureSizes((current) => sourcePictureSizesFromCapture(current, 'screen', status))
    setPortalShareGrantedSourceId((current) => nextPortalShareGrant(current, status))
  }, [])

  const applyScene = useCallback((nextScene: Scene) => {
    transformSceneRef.current = nextScene
    setScene(nextScene)
    setSelectedSceneSourceId((current) =>
      current && nextScene.sources.some((source) => source.id === current)
        ? current
        : (nextScene.sources.at(-1)?.id ?? null)
    )
  }, [])

  const applyCommittedScene = useCallback(
    (status: Pick<SceneCommitStatus, 'scene' | 'sceneRevision' | 'compositorStatus'>) => {
      nativePreviewCommittedSceneRef.current = {
        sceneId: status.scene.id,
        sceneRevision: status.sceneRevision,
        compositorStatus: status.compositorStatus
      }
      applyScene(status.scene)
    },
    [applyScene]
  )

  const pendingDeletionResumeRef = useRef<Promise<void> | null>(null)
  const resumePendingSessionDeletions = useCallback(
    async (activeClient: BackendClient): Promise<void> => {
      if (pendingDeletionResumeRef.current) {
        return pendingDeletionResumeRef.current
      }
      const pending = (async () => {
        const operations: SessionDeletionOperation[] =
          await activeClient.requestTyped('sessions.delete.pending')
        for (const operation of operations) {
          try {
            await window.videorc?.trashSessionDeletion?.(operation.operationId)
          } catch {
            // The backend tombstone remains pending; the next Library refresh
            // retries the opaque operation id through Electron main.
          }
        }
      })()
      pendingDeletionResumeRef.current = pending
      try {
        await pending
      } finally {
        if (pendingDeletionResumeRef.current === pending) {
          pendingDeletionResumeRef.current = null
        }
      }
    },
    []
  )

  const refreshSessions = useCallback(
    async (activeClient: BackendClient | null) => {
      if (!activeClient) {
        return
      }

      const refreshRequests = sessionListRefreshRequestRef.current
      const finalizationCheckpoint = finalizationJournalRef.current.checkpoint()
      const requestToken = refreshRequests.begin('first-page')
      sessionListGenerationRef.current += 1
      sessionListMoreSingleFlightRef.current.invalidate('next-page')
      setSessionsLoadingMore(false)
      try {
        await resumePendingSessionDeletions(activeClient)
        // Refetch every row already loaded (Load more; one page holds at most
        // 200), so a rename or delete on page 2+ keeps the user's place (QA F5).
        const page = await activeClient.requestTyped('sessions.list', {
          limit: Math.min(200, Math.max(SESSION_LIST_PAGE_LIMIT, sessionsRef.current.length))
        })
        const nextTotals = await activeClient.request<SessionStorageTotals>('sessions.storage')
        if (
          clientRef.current !== activeClient ||
          !refreshRequests.isCurrent('first-page', requestToken)
        ) {
          return
        }
        // A next-page request can start while this refresh is in flight using
        // the old cursor. Advancing again at commit prevents it from appending
        // that stale page after the new first page becomes authoritative.
        sessionListGenerationRef.current += 1
        setSessions(finalizationJournalRef.current.reconcile(page.items, finalizationCheckpoint))
        setSessionsNextCursor(page.nextCursor ?? null)
        setSessionStorageTotals(nextTotals)
      } finally {
        refreshRequests.finish('first-page', requestToken)
      }
    },
    [resumePendingSessionDeletions]
  )

  const loadMoreSessions = useCallback(async (): Promise<void> => {
    const activeClient = clientRef.current
    const cursor = sessionsNextCursor
    if (!activeClient || !cursor) {
      return
    }

    await sessionListMoreSingleFlightRef.current.run('next-page', activeClient, async () => {
      const generation = sessionListGenerationRef.current
      const finalizationCheckpoint = finalizationJournalRef.current.checkpoint()
      setSessionsLoadingMore(true)
      try {
        const page = await activeClient.requestTyped('sessions.list', {
          cursor,
          limit: SESSION_LIST_PAGE_LIMIT
        })
        if (clientRef.current !== activeClient || sessionListGenerationRef.current !== generation) {
          return
        }
        setSessions((current) => {
          const seen = new Set(current.map((session) => session.id))
          return [
            ...current,
            ...finalizationJournalRef.current
              .reconcile(page.items, finalizationCheckpoint)
              .filter((session) => !seen.has(session.id))
          ]
        })
        setSessionsNextCursor(page.nextCursor ?? null)
      } finally {
        if (clientRef.current === activeClient && sessionListGenerationRef.current === generation) {
          setSessionsLoadingMore(false)
        }
      }
    })
  }, [sessionsNextCursor])

  const loadSessionDetailsForClient = useCallback(
    (activeClient: BackendClient, sessionId: string): Promise<void> =>
      sessionDetailSingleFlightRef.current.run(sessionId, activeClient, async () => {
        const requestCoordinator = sessionDetailRequestRef.current
        const requestToken = requestCoordinator.begin(sessionId)
        setSessionDetailsLoading((current) => new Set(current).add(sessionId))
        setSessionDetailError((current) => (current?.sessionId === sessionId ? null : current))
        try {
          sessionDetailLiveEntriesRef.current.delete(sessionId)
          const [healthPage, logsPage] = await Promise.all([
            activeClient.requestTyped('sessions.healthEvents.list', {
              sessionId,
              limit: SESSION_DETAIL_BUFFER_LIMIT
            }),
            activeClient.requestTyped('sessions.logs.list', {
              sessionId,
              limit: SESSION_DETAIL_BUFFER_LIMIT
            })
          ])
          if (
            clientRef.current !== activeClient ||
            !requestCoordinator.isCurrent(sessionId, requestToken)
          ) {
            return
          }
          const liveEntries = sessionDetailLiveEntriesRef.current.get(sessionId)
          sessionDetailLiveEntriesRef.current.delete(sessionId)
          const loadedDetails: SessionDetails = {
            healthEvents: capSessionDetailBuffer(healthPage.events),
            sessionLogs: capSessionDetailBuffer(logsPage.entries)
          }
          const recency = [
            ...sessionDetailRecencyRef.current.filter((candidate) => candidate !== sessionId),
            sessionId
          ]
          const evicted = recency.slice(0, Math.max(0, recency.length - SESSION_DETAIL_CACHE_LIMIT))
          sessionDetailRecencyRef.current = recency.slice(-SESSION_DETAIL_CACHE_LIMIT)
          for (const evictedId of evicted) {
            requestCoordinator.invalidate(evictedId)
            sessionDetailSingleFlightRef.current.invalidate(evictedId)
            sessionDetailLiveEntriesRef.current.delete(evictedId)
          }
          setSessionDetails((current) => {
            const currentDetails = current[sessionId]
            const details: SessionDetails = liveEntries
              ? {
                  healthEvents: mergeSessionDetailEntries(
                    loadedDetails.healthEvents,
                    currentDetails?.healthEvents ?? [],
                    liveEntries.healthEvents
                  ),
                  sessionLogs: mergeSessionDetailEntries(
                    loadedDetails.sessionLogs,
                    currentDetails?.sessionLogs ?? [],
                    liveEntries.sessionLogs
                  )
                }
              : loadedDetails
            const next = { ...current, [sessionId]: details }
            for (const evictedId of evicted) {
              delete next[evictedId]
            }
            return next
          })
          if (evicted.length > 0) {
            const evictedIds = new Set(evicted)
            setSessionDetailsLoading((current) => {
              const next = new Set(current)
              for (const evictedId of evictedIds) {
                next.delete(evictedId)
              }
              return next
            })
            setSessionDetailError((current) =>
              current && evictedIds.has(current.sessionId) ? null : current
            )
          }
        } catch (error) {
          if (
            clientRef.current === activeClient &&
            requestCoordinator.isCurrent(sessionId, requestToken)
          ) {
            const message = error instanceof Error ? error.message : String(error)
            setSessionDetailError({ sessionId, message })
            reportError(error)
          }
        } finally {
          if (requestCoordinator.finish(sessionId, requestToken)) {
            // These buffers belong to the latest request token for this
            // session. A stale request can settle after eviction/replacement;
            // it must not erase events buffered by its successor.
            sessionDetailLiveEntriesRef.current.delete(sessionId)
            setSessionDetailsLoading((current) => {
              const next = new Set(current)
              next.delete(sessionId)
              return next
            })
          }
        }
      }),
    [reportError]
  )

  const loadSessionDetails = useCallback(
    async (sessionId: string): Promise<void> => {
      const activeClient = clientRef.current
      if (!activeClient || wsStatusRef.current !== 'connected') {
        return
      }
      await loadSessionDetailsForClient(activeClient, sessionId)
    },
    [loadSessionDetailsForClient]
  )

  const refreshNoiseCleanupJobs = useCallback(async (activeClient: BackendClient | null) => {
    if (!activeClient) {
      return
    }
    const nextJobs = await activeClient.requestTyped('noiseCleanup.list', undefined)
    // Source mutations can invalidate completed derivatives without emitting a
    // cleanup status event. This list replaces local state authoritatively.
    setNoiseCleanupJobs(nextJobs)
  }, [])

  const refreshPlatformAccountsForClient = useCallback(
    async (activeClient: BackendClient | null) => {
      if (!activeClient) {
        setPlatformAccounts([])
        setOauthProviderCredentials([])
        return
      }

      const [accounts, credentials] = await Promise.all([
        activeClient.request<PlatformAccount[]>('platformAccounts.list'),
        activeClient.request<OAuthProviderCredentialStatus[]>(
          'platformAccounts.oauth.providerCredentials'
        )
      ])
      setPlatformAccounts(accounts)
      setOauthProviderCredentials(credentials)
    },
    []
  )

  const validatePlatformAccountsForClient = useCallback(
    async (activeClient: BackendClient | null) => {
      if (!activeClient) {
        setPlatformAccountValidations([])
        return []
      }

      const validations = await activeClient.request<PlatformAccountValidation[]>(
        'platformAccounts.validate'
      )
      setPlatformAccountValidations(validations)
      return validations
    },
    []
  )

  const refreshYouTubeChannels = useCallback(
    async (accountId?: string, options: { background?: boolean } = {}) => {
      const unavailable = oauthUnavailableReason('youtube')
      if (unavailable) {
        // No toast: the streaming tab's destination card already states the
        // unavailable reason inline, and this fires on routine refreshes —
        // repeating it as a toast was pure nag (owner request 2026-08-14).
        setYoutubeChannels([])
        return
      }
      if (!client) {
        setYoutubeChannels([])
        return
      }

      try {
        if (!options.background) {
          setLastError(null)
        }
        setYoutubeChannelsLoading(true)
        const result = await client.request<{ channels: YouTubeChannel[] }>(
          'platformAccounts.youtube.channels',
          {
            accountId
          }
        )
        setYoutubeChannels(result.channels)
      } catch (error) {
        setYoutubeChannels([])
        if (options.background && isYouTubeChannelAuthFailure(error)) {
          return
        }
        ;(options.background ? reportUnasked : reportError)(error, {
          action: 'load',
          object: 'your YouTube channels'
        })
      } finally {
        setYoutubeChannelsLoading(false)
      }
    },
    [client, reportError, reportUnasked]
  )

  const selectYouTubeChannel = useCallback(
    async (channelId: string, accountId?: string) => {
      if (oauthUnavailableReason('youtube')) {
        // Silent: the channel picker is not rendered while OAuth is
        // unavailable, so this is unreachable through the UI; if reached
        // programmatically the inline destination status already explains it.
        return
      }
      if (!client || wsStatus !== 'connected') {
        toastOffline()
        return
      }

      try {
        setLastError(null)
        const selected = await client.request<PlatformAccount>(
          'platformAccounts.youtube.selectChannel',
          {
            accountId,
            channelId
          }
        )
        await Promise.all([
          refreshPlatformAccountsForClient(client),
          validatePlatformAccountsForClient(client)
        ])
        setCaptureConfig((current) => {
          const targets = current.streaming.targets.map((target) => {
            if (target.platform !== 'youtube') {
              return target
            }
            const sameAccount = target.accountId === selected.accountId
            return {
              ...target,
              accountId: selected.accountId,
              accountLabel: selected.accountLabel,
              streamKeySecretRef: sameAccount ? target.streamKeySecretRef : undefined,
              streamKeyPresent: sameAccount ? target.streamKeyPresent : false,
              platformBroadcastId: sameAccount ? target.platformBroadcastId : undefined,
              platformStreamId: sameAccount ? target.platformStreamId : undefined,
              status: sameAccount ? target.status : undefined
            }
          })
          return bridgeStreamingToLegacy({
            ...current,
            streaming: { ...current.streaming, targets }
          })
        })
        await refreshYouTubeChannels(selected.accountId)
      } catch (error) {
        reportError(error, { action: 'change', object: 'the YouTube channel' })
      }
    },
    [
      client,
      refreshPlatformAccountsForClient,
      refreshYouTubeChannels,
      reportError,
      validatePlatformAccountsForClient,
      wsStatus
    ]
  )

  useEffect(() => {
    const account = platformAccounts.find((item) => item.platform === 'youtube')
    if (
      !isPlatformOAuthAvailable('youtube') ||
      !account ||
      !shouldAutoRefreshYouTubeChannels(account, platformAccountValidations)
    ) {
      setYoutubeChannels([])
      return
    }
    void refreshYouTubeChannels(account.accountId, { background: true })
  }, [platformAccountValidations, platformAccounts, refreshYouTubeChannels])

  const searchTwitchCategories = useCallback(
    async (query: string) => {
      const trimmed = query.trim()
      if (!client || trimmed.length < 2) {
        setTwitchCategories([])
        return
      }

      try {
        setLastError(null)
        setTwitchCategorySearchPending(true)
        const account = platformAccounts.find((item) => item.platform === 'twitch')
        const result = await client.request<{ categories: TwitchCategory[] }>(
          'streamTargets.twitch.searchCategories',
          {
            accountId: account?.accountId,
            query: trimmed,
            first: 10
          }
        )
        setTwitchCategories(result.categories)
      } catch (error) {
        setTwitchCategories([])
        reportError(error, { action: 'search', object: 'Twitch categories' })
      } finally {
        setTwitchCategorySearchPending(false)
      }
    },
    [client, platformAccounts, reportError]
  )

  useEffect(() => {
    if (!platformAccounts.some((item) => item.platform === 'twitch')) {
      setTwitchCategories([])
    }
  }, [platformAccounts])

  const kickAccountConnected = platformAccounts.some((item) => item.platform === 'kick')
  // Derived, not an effect: results from a disconnected account never show.
  const kickCategories = kickAccountConnected ? kickCategoryResults : EMPTY_KICK_CATEGORIES

  const searchKickCategories = useCallback(
    async (query: string) => {
      const trimmed = query.trim()
      if (!client || trimmed.length < 2) {
        setKickCategoryResults([])
        return
      }

      try {
        setLastError(null)
        setKickCategorySearchPending(true)
        const account = platformAccounts.find((item) => item.platform === 'kick')
        const result = await client.request<{ categories: KickCategory[] }>(
          'streamTargets.kick.searchCategories',
          {
            accountId: account?.accountId,
            query: trimmed,
            limit: 10
          }
        )
        setKickCategoryResults(result.categories)
      } catch (error) {
        setKickCategoryResults([])
        reportError(error, { action: 'search', object: 'Kick categories' })
      } finally {
        setKickCategorySearchPending(false)
      }
    },
    [client, platformAccounts, reportError]
  )

  const refreshXNativeCapability = useCallback(
    async (accountId?: string) => {
      if (!client) {
        setXNativeCapability(null)
        return
      }

      try {
        setLastError(null)
        setXNativeCapabilityLoading(true)
        const capability = await client.request<XNativeLiveCapability>(
          'streamTargets.x.capability',
          { accountId }
        )
        setXNativeCapability(capability)
      } catch (error) {
        setXNativeCapability(null)
        // Read for the X account on its own, never at a press.
        reportUnasked(error)
      } finally {
        setXNativeCapabilityLoading(false)
      }
    },
    [client, reportUnasked]
  )

  useEffect(() => {
    const account = platformAccounts.find((item) => item.platform === 'x')
    if (!account) {
      setXNativeCapability(null)
      return
    }
    void refreshXNativeCapability(account.accountId)
  }, [platformAccounts, refreshXNativeCapability])

  // X's live categories (sorted by viewership, changing rarely): read once
  // X Live can go live, for the Stream details picker. A failed read is the
  // picker's to say, never a notification: nobody pressed anything.
  const loadXLiveCategories = useCallback(
    async (refresh = false) => {
      if (!client) return
      const account = platformAccounts.find((item) => item.platform === 'x')
      try {
        setXLiveCategoriesStatus('loading')
        const result = await client.request<XLiveCategoriesResult>(
          'streamTargets.x.liveCategories',
          { accountId: account?.accountId, ...(refresh ? { refresh: true } : {}) }
        )
        setXLiveCategories(result.categories)
        setXLiveCategoriesStatus('ready')
      } catch (error) {
        console.warn('[x] live categories unavailable', error)
        setXLiveCategoriesStatus('failed')
      }
    },
    [client, platformAccounts]
  )

  const updateXBroadcast = useCallback(
    async (params: XUpdateBroadcastParams): Promise<XBroadcastUpdated> => {
      if (!client) throw new Error('Videorc is reconnecting. Try again in a moment.')
      return client.request<XBroadcastUpdated>('streamTargets.x.updateBroadcast', params)
    },
    [client]
  )

  const xLiveReady = Boolean(xNativeCapability?.nativeAvailable)
  useEffect(() => {
    if (!xLiveReady) {
      setXLiveCategories(EMPTY_X_LIVE_CATEGORIES)
      setXLiveCategoriesStatus('idle')
      return
    }
    void loadXLiveCategories()
  }, [xLiveReady, loadXLiveCategories])

  const authorizeXLive = useCallback(async () => {
    if (!client || wsStatus !== 'connected') {
      toastOffline()
      return
    }
    if (!window.videorc?.openOAuthUrl) {
      console.warn('[oauth] no browser launcher in this renderer')
      return
    }

    try {
      setLastError(null)
      const result = await client.request<XLiveAuthorizationStart>(
        'streamTargets.x.startLiveAuthorization',
        {}
      )
      await window.videorc.openOAuthUrl(result.authUrl)
      await showBrowserApproval('Approve X Live in your browser', result.authUrl)
    } catch (error) {
      reportError(error, { action: 'start', object: 'X Live approval' })
    }
  }, [client, reportError, wsStatus])

  // D15: once settings that hold the migrated keys are stored, the scene
  // library lets its pending migration go. Every later settings state comes
  // from that one, so a store that failed is done by the next that lands.
  const shortcutMigrationHeldRef = useRef(false)
  useEffect(() => {
    if (migratedShortcuts && settings.globalShortcuts === migratedShortcuts)
      shortcutMigrationHeldRef.current = true
    uiSettingsStorage().setItem(STORAGE_KEYS.settings, JSON.stringify(settings))
    if (shortcutMigrationHeldRef.current && settleSceneShortcuts())
      shortcutMigrationHeldRef.current = false
  }, [settings, migratedShortcuts, settleSceneShortcuts])

  useEffect(() => {
    uiSettingsStorage().setItem(
      STORAGE_KEYS.captureConfig,
      JSON.stringify(persistableCaptureConfig(captureConfig))
    )
  }, [captureConfig])

  // X is the one destination where a connected RTMP feed is NOT live yet: the
  // user must start a Broadcast in Media Studio Producer attached to their
  // source. Remind them the moment the stream goes up, once per session. Go
  // Live records too, and the backend calls that `recording` (plan 095 S5).
  const xProducerReminderShownRef = useRef(false)
  const recordingLive = sessionIsLive(recording)

  // Chat on stream (plan 215 G, D5): while a livestream is on air and one of
  // the chat box's switches is on, the box follows chat (repainted at most
  // twice a second); it clears when chat empties, both switches go off or the
  // livestream ends. Nothing loads until the box is first switched on.
  const chatOverlayLayout = overlayLayout.chat
  const graphicsOutputFacts = outputSessionFacts(recording, cloudStatus, wsStatus === 'connected')
  const chatOverlayOn =
    graphicsOutputFacts.freshness === 'fresh' &&
    (graphicsOutputFacts.live || graphicsOutputFacts.recording) &&
    (chatOverlayLayout.showOnStream || chatOverlayLayout.showInRecording)
  const chatOverlayDriverRef = useRef<{
    client: BackendClient
    driver: Promise<ChatOverlayDriver | null>
  } | null>(null)
  useEffect(() => {
    const held = chatOverlayDriverRef.current
    if (held && held.client !== client) {
      void held.driver.then((driver) => driver?.dispose())
      chatOverlayDriverRef.current = null
    }
    if (!client || (!chatOverlayDriverRef.current && !chatOverlayOn)) return
    chatOverlayDriverRef.current ??= {
      client,
      driver: loadChatOverlayDriver(client).catch(() => null)
    }
    const streamVideo = streamOutputVideoSettings(
      captureConfig.video,
      captureConfig.streamEnabled ? captureConfig.streaming : undefined
    )
    const input = {
      on: chatOverlayOn,
      sessionId: liveChatSnapshot.sessionId,
      messages: liveChatSnapshot.messages,
      layout: chatOverlayLayout,
      canvas: { width: streamVideo.width, height: streamVideo.height }
    }
    void chatOverlayDriverRef.current.driver.then((driver) => driver?.update(input))
  }, [
    captureConfig.streamEnabled,
    captureConfig.streaming,
    captureConfig.video,
    chatOverlayLayout,
    chatOverlayOn,
    client,
    liveChatSnapshot.messages,
    liveChatSnapshot.sessionId
  ])
  useEffect(() => {
    if (!recordingLive) {
      if (recording.state === 'idle' || recording.state === 'failed') {
        xProducerReminderShownRef.current = false
      }
      return
    }
    if (xProducerReminderShownRef.current) {
      return
    }
    const xManualTarget = captureConfigRef.current.streaming.targets.find(
      (target) => target.platform === 'x' && target.enabled && target.authMode === 'manual-rtmp'
    )
    if (!xManualTarget) {
      return
    }
    xProducerReminderShownRef.current = true
    // Plan 250 S6: a step of Go Live, so it still pops up; the entry keeps
    // the Media Studio door after the toast has gone.
    void loadPlatformNotifications().then((source) => source.publishXStartBroadcast())
  }, [recording.state, recordingLive])

  useEffect(() => {
    audioMeterSampleGenerationRef.current += 1
    setAudioMeterLoading(false)
    setAudioMeter(null)
  }, [captureConfig.sources.microphoneId])

  useEffect(() => {
    let disposed = false
    let latestLifecycleEvent: BackendLifecycleEvent | null = null

    if (typeof window === 'undefined' || !window.videorc) {
      // The preload bridge is unavailable (e.g. rendered outside Electron).
      return
    }

    window.videorc.getBackendLogs().then((backendLogs) => {
      if (!disposed) {
        setLogs(backendLogs.slice(-80))
      }
    })
    window.videorc.getRuntimeInfo?.().then((nextRuntimeInfo) => {
      if (!disposed) {
        setRuntimeInfo(nextRuntimeInfo)
      }
    })
    window.videorc.getBackendConnection().then((nextConnection) => {
      if (!disposed && nextConnection) {
        setConnection(nextConnection)
      }
    })

    const offConnection = window.videorc.onBackendConnection(setConnection)
    const offLog = window.videorc.onBackendLog(appendLog)
    // F-014: surface backend crashes instead of zombie-ing with a Ready badge.
    const offLifecycle = window.videorc.onBackendLifecycle?.((event) => {
      latestLifecycleEvent = event
      // Crash evidence (runtimeInfo.backendCrashes) is written by main at the
      // moment of the exit; re-read it so Diagnostics and the next bundle
      // export carry the record without a relaunch.
      if (event.state === 'restarting' || event.state === 'failed') {
        window.videorc?.getRuntimeInfo?.().then((nextRuntimeInfo) => {
          if (!disposed) {
            setRuntimeInfo(nextRuntimeInfo)
          }
        })
      }
      // Plan 250: one `backend` entry: restarting opens it, running resolves
      // it, failed and lost make it urgent.
      void loadSessionRuntimeRecovery().then((runtime) => {
        if (!disposed && latestLifecycleEvent === event) runtime.showBackendLifecycle(event)
      })
    })

    return () => {
      disposed = true
      offConnection()
      offLog()
      offLifecycle?.()
    }
  }, [appendLog])

  const recordAutomaticSourceFallbacks = useCallback(
    (previous: SourceSelection, next: SourceSelection) => {
      const fallbackEvents = sourceSelectionChangeEvents(previous, next)
      if (fallbackEvents.length === 0) {
        return
      }
      const occurredAt = new Date().toISOString()
      const session = recordingRef.current
      const sessionState = session.state
      const enrichedEvents = fallbackEvents.map((event) => ({
        ...event,
        occurredAt,
        sessionState
      }))
      automaticSourceFallbacks.current = [
        ...automaticSourceFallbacks.current,
        ...enrichedEvents
      ].slice(-50)

      if (isActiveRecordingState(sessionState)) {
        void loadSessionRuntimeRecovery().then((runtime) =>
          runtime.showSourceFallbackActiveSession(session, fallbackEvents[0])
        )
      }
    },
    []
  )

  useEffect(() => {
    if (
      sourceStatusUnknownRef.current ||
      isActiveRecordingState(recordingRef.current.state) ||
      sessionStartInFlightRef.current ||
      sessionStartLifecycleActiveRef.current ||
      layoutIntentAwaitingProofRef.current !== null
    )
      return
    const before = captureConfigRef.current.sources
    const appBefore = workingAppRef.current
    let disposed = false
    void reconcileWorkingSceneSources(
      { ...before, app: appBefore },
      deviceList.devices,
      (params) => {
        if (!clientRef.current) throw offlineError()
        return clientRef.current.requestTyped('sources.resolve_app_window', params)
      },
      {
        disconnectedCameraId:
          previewCameraStatusRef.current.state === 'disconnected'
            ? previewCameraStatusRef.current.cameraId
            : undefined,
        withholdDeviceDefaults
      }
    )
      .then(({ sources: nextSources, appState }) => {
        if (
          disposed ||
          isActiveRecordingState(recordingRef.current.state) ||
          sessionStartInFlightRef.current ||
          sessionStartLifecycleActiveRef.current ||
          layoutIntentAwaitingProofRef.current !== null
        )
          return
        // Plan 210 D1: the scene list and the start reason say what the
        // resolver found ("Figma's window is minimized"), not the device
        // list's guess.
        const activeId = activeSavedSceneIdRef.current
        if (appState && activeId && workingAppRef.current === appBefore)
          setResolvedAppStates((states) =>
            states[activeId] === appState ? states : { ...states, [activeId]: appState }
          )
        const cleanNextSources = withoutSceneApp(nextSources)
        const movedSettings = moveCameraSettingsOnReconcile(
          settingsRef.current,
          before,
          cleanNextSources,
          deviceList.devices
        )
        if (movedSettings) {
          settingsRef.current = movedSettings
          setSettings(
            (current) =>
              moveCameraSettingsOnReconcile(
                current,
                before,
                cleanNextSources,
                deviceList.devices
              ) ?? current
          )
        }
        setCaptureConfig((current) => {
          if (
            current.sources !== before ||
            workingAppRef.current !== appBefore ||
            JSON.stringify(cleanNextSources) === JSON.stringify(before)
          )
            return current
          recordAutomaticSourceFallbacks(before, nextSources)
          return { ...current, sources: cleanNextSources }
        })
        // PH-08: a connection's first Preview start waits for this, not a
        // timer; the bump commits with the sources above and runs it.
        sourcesReconciledForRef.current = deviceList
        if (autoPreviewStartedForRef.current !== clientRef.current)
          setPreviewRefreshNonce((current) => current + 1)
      })
      .catch((error) => console.warn('[scenes] working window resolution failed', error))
    return () => {
      disposed = true
    }
  }, [
    deviceList,
    sourceStatusKnown,
    recording.state,
    recordAutomaticSourceFallbacks,
    withholdDeviceDefaults
  ])

  useEffect(() => {
    if (!connection) {
      return
    }

    let disposed = false
    const generation = bootstrapGenerationRef.current + 1
    bootstrapGenerationRef.current = generation
    captureRecoveryConnectionGenerationRef.current = generation
    captureRecoveryServerRevisionRef.current = -1
    captureRecoveryRetryInFlightRef.current = null
    setCaptureRecoveryRetryPending(false)
    setCaptureRecoveryStatus(idleCaptureRecoveryStatus())
    sessionRuntimeEpochRef.current += 1
    const priorSessionState = lastRecordingStateRef.current ?? recordingRef.current.state
    const priorSessionId = lastRecordingSessionIdRef.current ?? recordingRef.current.sessionId
    const priorSessionWasActive = ['starting', 'recording', 'streaming', 'stopping'].includes(
      priorSessionState
    )
    // What the prior session was doing while it ran: Go Live reads `recording`
    // with a stream URL (plan 174 B-6).
    const priorSessionActivity = ['recording', 'streaming'].includes(priorSessionState)
      ? sessionActivity(recordingRef.current)
      : undefined
    const focusRefreshCoordinator = focusRefreshCoordinatorRef.current
    const deviceRefreshCoordinator = deviceRefreshCoordinatorRef.current
    const accountSnapshotCoordinator = accountSnapshotCoordinatorRef.current
    entitlementsRevisionRef.current += 1
    accountSnapshotCoordinator.invalidate()
    accountRefreshInFlightRef.current = null
    finalizationJournalRef.current = new FinalizationSnapshotJournal()
    const sessionListRefreshRequests = sessionListRefreshRequestRef.current
    const sessionListMoreSingleFlight = sessionListMoreSingleFlightRef.current
    const sessionDetailRequests = sessionDetailRequestRef.current
    const sessionDetailSingleFlight = sessionDetailSingleFlightRef.current
    const sessionDetailLiveEntries = sessionDetailLiveEntriesRef.current
    focusRefreshCoordinator.invalidate()
    deviceRefreshCoordinator.invalidate()
    sessionListRefreshRequests.clear()
    sessionListMoreSingleFlight.clear()
    sessionListGenerationRef.current += 1
    setSessionsLoadingMore(false)
    sessionDetailRequests.clear()
    sessionDetailSingleFlight.clear()
    sessionDetailLiveEntries.clear()
    sessionDetailRecencyRef.current = []
    setSessionDetails({})
    setSessionDetailsLoading(new Set())
    setSessionDetailError(null)
    const bootstrapAbort = new AbortController()
    const generationIsCurrent = (): boolean =>
      !disposed && bootstrapGenerationRef.current === generation
    const liveChatBootstrapInitialSnapshot = liveChatSnapshotRef.current
    const initialDelivery = liveChatBootstrapInitialSnapshot.delivery!
    // Ordered control boundary, before any raw events or bootstrap publication.
    publishedChatBoundaryRef.current = `${initialDelivery.ownerId}:${initialDelivery.generation}`
    void window.videorc?.pushCommentsDelta?.({
      kind: 'adopt',
      deliveryBoundary: {
        ownerId: initialDelivery.ownerId,
        generation: initialDelivery.generation
      },
      updatedAt: liveChatBootstrapInitialSnapshot.updatedAt
    })
    const nextClient = new BackendClient(connection)
    const platformBootstrapClient = new BackendClient(connection)
    let engineReconnectTimer: number | null = null
    // The engine closes a socket whose replies sat unread too long (a renderer
    // stalled by a busy machine) and keeps running. Main only pushes a
    // connection when the engine (re)starts, so nothing else would bring this
    // window back. While Main still reports this engine, ping it quietly on a
    // fresh socket; once it answers, a fresh connection object re-runs this
    // effect as a restart would. An engine stopping for a restart fails the
    // ping, and its successor arrives through onBackendConnection.
    const reconnectAfterEngineDrop = (): void => {
      if (disposed || engineReconnectTimer !== null) return
      engineReconnectTimer = window.setTimeout(() => {
        engineReconnectTimer = null
        void (async () => {
          const current = await window.videorc.getBackendConnection()
          if (
            disposed ||
            !current ||
            current.host !== connection.host ||
            current.port !== connection.port ||
            current.token !== connection.token
          ) {
            return
          }
          const probe = new BackendClient(current)
          try {
            await probe.connect()
            await probe.request<BackendHealth>('health.ping')
          } finally {
            probe.close()
          }
          if (!disposed) setConnection({ ...current })
        })().catch(() => reconnectAfterEngineDrop())
      }, ENGINE_RECONNECT_DELAY_MS)
    }
    const bootstrapRequest = <TPayload,>(method: string, params?: unknown): Promise<TPayload> =>
      nextClient.request<TPayload>(method, params, { signal: bootstrapAbort.signal })
    const bootstrapGuard = new StudioBootstrapGuard()
    let liveChatBootstrapComplete = false
    let liveChatBootstrapOverflowed = false
    const liveChatBootstrapEvents: LiveChatBootstrapEvent[] = []
    const markLiveChatOverflow = (): void => {
      if (generationIsCurrent()) updateLiveChatSnapshot(markChatDeliveryIncomplete)
    }
    const liveChatMessageBatcher = new LiveChatMessageBatcher({
      onOverflow: markLiveChatOverflow,
      onFlush: (messages) => {
        if (generationIsCurrent()) {
          updateLiveChatSnapshot((current) => applyLiveChatMessages(current, messages))
        }
      },
      schedule: (flush) => {
        const timer = window.setTimeout(flush, 16)
        return () => window.clearTimeout(timer)
      }
    })
    // Stream Manager dashboard (plan 055, S7): a lazy chunk folds these
    // events into one relayed state; the few that arrive first wait for it.
    type DashboardFeed = Awaited<
      ReturnType<typeof import('@/lib/live-dashboard-relay').startLiveDashboardRelay>
    >
    let dashboard: DashboardFeed | null = null
    const dashboardBacklog: Parameters<DashboardFeed['feed']>[] = []
    const feedDashboard: DashboardFeed['feed'] = (event, payload) => {
      if (dashboard) dashboard.feed(event, payload)
      else if (dashboardBacklog.length < 256) dashboardBacklog.push([event, payload])
    }
    void import('@/lib/live-dashboard-relay')
      .then(({ startLiveDashboardRelay }) =>
        startLiveDashboardRelay({ client: nextClient, isCurrent: generationIsCurrent })
      )
      .then((started) => {
        if (!generationIsCurrent()) return started.dispose()
        dashboard = started
        for (const [event, payload] of dashboardBacklog.splice(0)) started.feed(event, payload)
      })
      .catch(() => undefined)
    // Chat removals (plan 140, S6): a lazy chunk keeps the live session's
    // removal ledger, relays the Stream Manager's Remove from chat and card
    // answers, and mirrors an open Buddy card as a toast while the Stream
    // Manager is closed. Events that arrive first wait for it.
    let moderation: typeof chatModerationRef.current = null
    let stopCohostCommandRelay: (() => void) | null = null
    let stopBuddyActRelay: (() => void) | null = null
    let stopCommunityRelay: (() => void) | null = null
    const moderationBacklog: ModerationOperation[] = []
    void import('@/lib/chat-moderation-relay')
      .then((relays) => {
        const { startChatModerationRelay, startCohostCommandRelay, startBuddyActRelay } = relays
        if (!generationIsCurrent()) return
        // Plan 140, S6 part B: the Stream Manager's answers to Buddy's cards.
        stopCohostCommandRelay = startCohostCommandRelay({
          client: nextClient,
          sessionId: () => liveChatSnapshotRef.current.sessionId,
          commit: commitCohostState
        })
        // Plan 209 S20: `/buddy <words>` from the Stream Manager.
        stopBuddyActRelay = startBuddyActRelay({
          client: nextClient,
          consent: () => buddyActGateRef.current.consent,
          entitled: () => buddyActGateRef.current.entitled
        })
        stopCommunityRelay = relays.startCommunityRelay({ client: nextClient })
        moderation = startChatModerationRelay({
          client: nextClient,
          sessionId: () => liveChatSnapshotRef.current.sessionId,
          publish: (moderationOperations) => {
            const snapshot = liveChatSnapshotRef.current
            if (!snapshot.sessionId) return
            void publishLiveCommentsSnapshot({
              mode: { kind: 'live' },
              snapshot,
              moderationOperations
            })
          }
        })
        chatModerationRef.current = moderation
        for (const operation of moderationBacklog.splice(0)) moderation.feed(operation)
      })
      .catch(() => undefined)
    const bufferLiveChatBootstrapEvent = (event: LiveChatBootstrapEvent): void => {
      if (liveChatBootstrapComplete) {
        return
      }
      if (liveChatBootstrapEvents.length >= 2048) {
        liveChatBootstrapEvents.shift()
        liveChatBootstrapOverflowed = true
      }
      liveChatBootstrapEvents.push(event)
    }
    let liveChatRecovery: Promise<void> | null = null
    let liveChatRecoveryRetryTimer: number | null = null
    let commentHighlightRevision = 0
    type LiveChatRecoveryResult =
      | { kind: 'disposed' | 'superseded' }
      | {
          kind: 'candidate'
          snapshot: LiveChatSnapshot
          queued: LiveChatMessage[]
          stateRevisionAtStart: number
          highlight: CommentHighlightState | null
          highlightRevisionAtStart: number
          operationsResult: LiveChatSendOperationsQueryResult
          sendOperationRevisionAtStart: number
        }
    const scheduleLiveChatRecoveryRetry = (): void => {
      if (disposed || liveChatRecoveryRetryTimer !== null) return
      liveChatRecoveryRetryTimer = window.setTimeout(() => {
        liveChatRecoveryRetryTimer = null
        void recoverLiveChatSnapshot().catch((error: unknown) => {
          if (!disposed) reportUnasked(error)
        })
      }, LIVE_CHAT_RECOVERY_RETRY_DELAY_MS)
    }
    function recoverLiveChatSnapshot(): Promise<void> {
      if (disposed) return Promise.resolve()
      if (liveChatRecovery) return liveChatRecovery
      if (liveChatRecoveryRetryTimer !== null) {
        window.clearTimeout(liveChatRecoveryRetryTimer)
        liveChatRecoveryRetryTimer = null
      }
      liveChatMessageBatcher.suspend()
      liveChatRecovery = (async () => {
        try {
          const recovery = await runBoundedLiveChatRecovery<LiveChatRecoveryResult>(async () => {
            const stateRevisionAtStart = liveChatStateRevisionRef.current
            const replacementRevisionAtStart = liveChatReplacementRevisionRef.current
            const highlightRevisionAtStart = commentHighlightRevision
            const sendOperationRevisionAtStart = liveChatSendOperationRevisionRef.current
            const [snapshot, highlight] = await Promise.all([
              nextClient.request<LiveChatSnapshot>('liveChat.status'),
              nextClient
                .request<CommentHighlightState>('comments.highlight.status')
                .catch(() => null)
            ])
            const operationsResult = snapshot.sessionId
              ? await requestLiveChatSendOperations(() =>
                  nextClient.request<CommentsSendOperation[]>('liveChat.sendOperations.list', {
                    sessionId: snapshot.sessionId
                  })
                )
              : successfulEmptyLiveChatSendOperationsQuery()
            if (disposed) {
              return { value: { kind: 'disposed' }, overflowed: false }
            }
            if (
              !commentsRefreshRevisionIsCurrent(
                replacementRevisionAtStart,
                liveChatReplacementRevisionRef.current
              )
            ) {
              return { value: { kind: 'superseded' }, overflowed: false }
            }
            const pending = liveChatMessageBatcher.drainPending()
            if (pending.overflowed) markLiveChatOverflow()
            return {
              value: {
                kind: 'candidate',
                snapshot,
                queued: pending.messages,
                stateRevisionAtStart,
                highlight,
                highlightRevisionAtStart,
                operationsResult,
                sendOperationRevisionAtStart
              },
              overflowed: pending.overflowed
            }
          })
          if (recovery.kind !== 'candidate' || disposed) return

          const recoveredSnapshot = reconcileLiveChatRecovery(
            recovery.snapshot,
            liveChatSnapshotRef.current,
            recovery.queued,
            !commentsRefreshRevisionIsCurrent(
              recovery.stateRevisionAtStart,
              liveChatStateRevisionRef.current
            )
          )
          replaceLiveChatSnapshotState(recoveredSnapshot)
          const latestSendOperation = applyLiveChatSendOperationsQuery(
            recovery.operationsResult,
            recoveredSnapshot.sessionId,
            recovery.sendOperationRevisionAtStart
          )
          void publishLiveCommentsSnapshot({
            mode: { kind: 'live' },
            snapshot: recoveredSnapshot,
            latestSendOperation
          })
          if (
            recovery.highlight &&
            commentHighlightRevision === recovery.highlightRevisionAtStart
          ) {
            publishCommentHighlightState(recovery.highlight)
            setCommentHighlightApplyingId(null)
          }
        } catch (error) {
          if (error instanceof LiveChatRecoveryOverflowError) {
            scheduleLiveChatRecoveryRetry()
          }
          throw error
        } finally {
          liveChatRecovery = null
          liveChatMessageBatcher.resume()
        }
      })()
      return liveChatRecovery
    }
    setClient(nextClient)
    sourceStatusUnknownRef.current = true
    setSourceStatusKnown(false)
    setWsStatus('connecting')
    setLastError(null)

    let remoteSurfaceConnected = false
    let remoteSurfacePublisher: RemoteSurfacePublisher | null = null
    void loadSavedSceneApply().catch((error: unknown) =>
      console.warn('[scenes] scene switch chunk failed to load', error)
    )
    void import('@/lib/remote-surface')
      .then(({ RemoteSurfacePublisher }) => {
        if (disposed) return
        remoteSurfacePublisher = new RemoteSurfacePublisher()
        remoteSurfacePublisherRef.current = remoteSurfacePublisher
        remoteSurfacePublisher.attach(nextClient)
        const values = remoteSurfaceValuesRef.current
        if (values) remoteSurfacePublisher.syncValues(values)
        if (remoteSurfaceConnected) remoteSurfacePublisher.markConnected()
      })
      .catch((error: unknown) => {
        if (!disposed) reportUnasked(error)
      })
    const remoteIntents = createRemoteIntentQueue({
      run: async (payload) => {
        if (!disposed) await handleRemoteIntent(payload)
      },
      // Plan 209 S5/S6: an agent's tool call, on its own lane.
      runAgent: (intent) => handleAgentIntent(intent, disposed),
      refuseStale: async (payload) => {
        const intentId = (payload as { intentId?: unknown } | null)?.intentId
        if (disposed || typeof intentId !== 'string') return
        await nextClient
          .request('remote.intent.ack', {
            intentId,
            ok: false,
            message: REMOTE_SOUND_STALE_MESSAGE
          })
          .catch(() => undefined)
      }
    })
    // Plan 209 S6: the agents' link (lib/agent-studio-link.ts): their
    // projection, published only while Agents is on, and their tool calls.
    let agentLink: AgentStudioLink | null = null
    void import('@/lib/agent-studio-link')
      .then(({ AgentStudioLink }) => {
        if (disposed) return
        agentLink = new AgentStudioLink(nextClient, {
          run: (intent) => remoteIntents.enqueueAgent(intent),
          recordingRenamed: () => void refreshSessions(nextClient),
          reportError: (error) => {
            if (!disposed) reportError(error)
          }
        })
        agentLinkRef.current = agentLink
        const input = agentSurfaceInputRef.current
        if (input) agentLink.sync(input)
        if (remoteSurfaceConnected) agentLink.markConnected()
      })
      .catch((error: unknown) => {
        if (!disposed) reportUnasked(error)
      })
    const unsubscribers = [
      nextClient.on('session.sources.changed', () => {
        // Read the complete current authority; event delivery can race RPC completion.
        void sourceSelectionController.refresh()
      }),
      nextClient.on('backend.ready', () => {
        setWsStatus('connected')
        // The backend's remote surface slate is blank on (re)connect.
        remoteSurfaceConnected = true
        remoteSurfacePublisher?.markConnected()
        agentLink?.markConnected()
        // Seed the pushed remote-control status; every later change arrives
        // as a remote.control.status event.
        void nextClient
          .request<RemoteControlStatus>('remote.control.status')
          .then(setRemoteControlStatus)
          .catch(reportUnasked)
        void nextClient
          .request<RemoteLanStatus>('remote.lan.status')
          .then(setRemoteLanStatus)
          .catch(reportUnasked)
      }),
      // Remote-control intents (Stream Deck et al) arrive as events relayed
      // by the backend and run in arrival order (lib/remote-intent-queue.ts);
      // sound presses on a lane of their own, so a slow scene switch never
      // holds an airhorn back (release test 147, plan 0003).
      nextClient.on('remote.intent', (payload) => {
        remoteIntents.enqueue(payload).catch((error: unknown) => {
          if (!disposed) reportError(error)
        })
      }),
      nextClient.on('remote.control.status', (payload) => {
        setRemoteControlStatus(payload as RemoteControlStatus)
      }),
      nextClient.on('remote.lan.status', (payload) => {
        setRemoteLanStatus(payload as RemoteLanStatus)
      }),
      nextClient.on('remote.lan.paired', (payload) => {
        // A new device on the control surface is never silent: an unexpected
        // pairing must be visible to the person at the desk.
        const deviceName = (payload as { deviceName?: string } | null)?.deviceName ?? 'A phone'
        toast.success(`${deviceName} paired with Videorc`)
      }),
      // OS-global shortcut triggers ride the same lifecycle as the backend
      // subscriptions: they can only act when a backend exists anyway.
      window.videorc?.onGlobalShortcut?.((action) => handleGlobalShortcut(action)) ?? (() => {}),
      nextClient.on('devices.changed', (payload) => {
        bootstrapGuard.mark('devices')
        setDeviceList(payload as DeviceList)
      }),
      nextClient.on('entitlements.updated', (payload) => {
        commitEntitlementsSnapshot(payload)
      }),
      // Plan 215 A5: the backend says when the account changes, so a sign-out
      // the server made is news (D7), not a "Sign in" button nobody noticed.
      nextClient.on('account.changed', (payload) => {
        handleAccountChangedEvent(payload, {
          coordinator: accountSnapshotCoordinatorRef.current,
          setAccount
        })
      }),
      nextClient.on('recording.finalization', (payload) => {
        // Background MP4 export (instant-record P2): patch the Library row in
        // place; refetch only when a finalized row is not loaded yet.
        const event = payload
        bootstrapGuard.mark('sessions')
        finalizationJournalRef.current.record(event)
        setSessions((current) => applyFinalizationEvent(current, event))
        if (event.state === 'finalizing') {
          activeFinalizationNoticesRef.current.add(event.sessionId)
          announcedFinalizationsRef.current.delete(event.sessionId)
          showMp4Finalizing(
            event.sessionId,
            finalizingBadgeLabel({
              status: 'completed',
              finalizationProgressPercent: event.progressPercent
            })
          )
        }
        if (finalizationEventNeedsRefresh(sessionsRef.current, event)) {
          void refreshSessions(nextClient)
        } else if (event.state === 'finalized' || event.state === 'failed') {
          // Plan 0007 (release test 146): the event patches the row's size,
          // but "N recordings · X MB" only moved on a full refresh, so a take
          // that finished while Library was loaded kept the old total.
          const read = ++sessionStorageTotalsReadRef.current
          void nextClient.request<SessionStorageTotals>('sessions.storage').then(
            (totals) => {
              if (
                clientRef.current === nextClient &&
                sessionStorageTotalsReadRef.current === read
              ) {
                setSessionStorageTotals(totals)
              }
            },
            () => undefined
          )
        }
        if (
          event.state === 'finalized' &&
          !announcedFinalizationsRef.current.has(event.sessionId)
        ) {
          announcedFinalizationsRef.current.add(event.sessionId)
          showMp4Ready(event.sessionId)
          autoRunCleanCutRef.current?.(event)
        }
        if (event.state === 'failed') {
          showMp4ExportFailed(
            event.sessionId,
            () => void remuxSessionRef.current?.(event.sessionId),
            event.error
          )
        }
      }),
      // A clean cut that finished out of view (plan 119 S15): its copy joins
      // the Library, and the ready toast says so once per cut-list revision.
      nextClient.on('cloud.clip.job', (job) => {
        if (job.state === 'complete' && job.localSessionId) void refreshSessions(nextClient)
      }),
      nextClient.on('cloud.recordings.download', (event) => {
        if (event.state === 'done' && event.localSessionId) void refreshSessions(nextClient)
      }),
      nextClient.on('cleanCut.status', (job) => {
        setCleanCutJobs((current) => upsertCleanCutJob(current, job))
        if (job.state !== 'completed') return
        void refreshSessions(nextClient)
        void import('@/lib/clean-cut-notify')
          .then((notify) => notify.announceCleanCutReady(job))
          .catch(() => undefined)
      }),
      nextClient.on('noiseCleanup.status', (payload) => {
        const job = payload
        setNoiseCleanupJobs((current) => upsertNoiseCleanupJob(current, job))
        if (job.status === 'completed') {
          void refreshSessions(nextClient)
          const outputSessionId = job.outputSessionId
          if (outputSessionId && !announcedNoiseCleanupCompletionsRef.current.has(job.id)) {
            announcedNoiseCleanupCompletionsRef.current.add(job.id)
            void loadSessionRuntimeRecovery().then((runtime) =>
              runtime.showNoiseCleanupCompleted(job.id, outputSessionId)
            )
          }
        }
      }),
      nextClient.on('recording.status', (payload) => {
        bootstrapGuard.mark('recording')
        bootstrapGuard.mark('sessions')
        const incomingStatus = payload as RecordingStatus
        const previousState = recordingRef.current.state ?? lastRecordingStateRef.current
        const previouslyLive = sessionIsLive(recordingRef.current)
        const previouslyReplayOnly = sessionIsReplayOnly(recordingRef.current)
        const previousSessionId =
          recordingRef.current.sessionId ?? lastRecordingSessionIdRef.current
        const exactTerminalSessionId =
          incomingStatus.sessionId ??
          ((incomingStatus.state === 'idle' || incomingStatus.state === 'failed') &&
          ['recording', 'streaming', 'stopping'].includes(previousState ?? '') &&
          previousSessionId &&
          platformLifecycleOwnerRef.current?.sessionId === previousSessionId
            ? previousSessionId
            : undefined)
        // Some backend terminal pushes omit the session ID. Once the renderer
        // owns an exact active-session provider snapshot, correlate that push
        // before startup reconciliation as well as autonomous settlement.
        const status =
          exactTerminalSessionId && !incomingStatus.sessionId
            ? { ...incomingStatus, sessionId: exactTerminalSessionId }
            : incomingStatus
        if (
          sessionStartLifecycleActiveRef.current &&
          status.sessionId &&
          (status.state === 'stopping' || status.state === 'idle' || status.state === 'failed')
        ) {
          sessionStartAuthoritativeStatusesRef.current.set(status.sessionId, status)
          if (
            sessionStartLifecycleSessionIdRef.current === status.sessionId &&
            !sessionStartLifecycleInvalidatedSessionIdsRef.current.has(status.sessionId)
          ) {
            sessionStartLifecycleInvalidatedSessionIdsRef.current.add(status.sessionId)
            platformLifecycleRun.current += 1
          }
        }
        if (
          !sessionStartLifecycleActiveRef.current &&
          exactTerminalSessionId &&
          (status.state === 'idle' || status.state === 'failed')
        ) {
          const settleOwner = settleClaimedPlatformLifecycleOwnerRef.current
          const owner = settleOwner ? claimPlatformLifecycleOwner(exactTerminalSessionId) : null
          if (owner && settleOwner) {
            platformLifecycleRun.current += 1
            void settleOwner(owner).catch(reportError)
          }
          liveChatMessageBatcher.clear()
          clearLiveChatForTerminalSession(exactTerminalSessionId)
        }
        lastRecordingStateRef.current = status.state
        if (status.sessionId) {
          lastRecordingSessionIdRef.current = status.sessionId
        }
        applyRecordingStatus(status)
        feedDashboard('recording.status', status)
        if (['idle', 'failed'].includes(status.state)) {
          setStreamTargets([])
          void refreshSessions(nextClient)
          // Session over: the viewer chip must clear, not freeze (rider V2).
          void window.videorc?.pushViewerSample?.(null)
          feedDashboard('stream.viewers', null)
        }
        // Capture started: pull the fresh 'running' row so the Library shows
        // the live session immediately (status ticks repeat the state, so
        // only refresh on the transition).
        if (
          ['recording', 'streaming'].includes(status.state) &&
          (!['recording', 'streaming'].includes(previousState ?? '') ||
            (status.sessionId && status.sessionId !== previousSessionId))
        ) {
          clearSessionRuntimeState()
          void refreshSessions(nextClient)
        }
        // "Open Stream Manager when you go live" (plan 055, decision 6). Go Live
        // is record+stream, which the backend reports as `recording` with a
        // stream URL (plan 095 S5).
        if (
          sessionIsLive(status) &&
          !previouslyLive &&
          settingsRef.current.openStreamManagerOnLive
        ) {
          void openCommentsWindowRef.current().catch(() => undefined)
        }
        // A terminal session moves a persistent degradation notice to past
        // tense. A saved recording also gets its two natural next steps: watch
        // it, or find it in the Library. Stream-only sessions have no local
        // artifact, so they must not claim that a recording was saved; nor
        // does a buffer-only session (plan 181) ending for the switch or the
        // handover into a real session.
        const ranToIdle = idleEndsSessionThatRan(previousState, status.state)
        if (ranToIdle && !previouslyReplayOnly) {
          const finishedActivity = lastSessionActivityRef.current
          const finishedSessionId =
            status.sessionId ?? lastRecordingSessionIdRef.current ?? undefined
          const continuationEpoch = sessionRuntimeEpochRef.current
          void loadSessionRuntimeRecovery().then((runtime) => {
            if (
              recordingRef.current.state !== 'idle' ||
              !runtime.sessionRuntimeContinuationIsCurrent(
                continuationEpoch,
                sessionRuntimeEpochRef.current,
                finishedSessionId,
                recordingRef.current.sessionId ?? lastRecordingSessionIdRef.current ?? undefined
              )
            ) {
              return
            }
            runtime.showSessionFinished({
              status,
              ...(lastRecordingSessionIdRef.current
                ? { lastSessionId: lastRecordingSessionIdRef.current }
                : {}),
              activity: finishedActivity,
              currentNotice: sessionRuntimeNoticeRef.current,
              replaceNotice: replaceSessionRuntimeNotice
            })
          })
        }
        // Treat the backend's terminal state as authoritative even when it
        // races the initial snapshot. Dedupe in publishRecordingFailure keeps
        // repeated status events to one persistent notice.
        // A buffer-only Clips ring that died is not a recording: the
        // replay.state error says "Clips stopped" instead.
        if (status.state === 'failed' && !sessionIsReplayOnly(status)) {
          void publishRecordingFailure(status)
        }
        // Plan 181: a session ended or began; the switch decides what the
        // ring does next (re-arm after a recording, stop after the switch).
        // A session that ran and ended is proof a start can work: the
        // failed-start count begins again. A refused start's Idle is not
        // (plan 198), or the give-up limit never trips. A ring that died
        // with its own session comes back after the next recording or livestream.
        if (isActiveRecordingState(status.state))
          replayLastSessionRingOnlyRef.current = status.replayOnly === true
        if (ranToIdle) replayFailedStartsRef.current = 0
        if (
          (status.state === 'idle' || status.state === 'failed') &&
          !replayLastSessionRingOnlyRef.current
        )
          rearmReplayAfterErrorRef.current()
        scheduleReplayReconcile()
      }),
      // Viewer rider V2: relay the latest concurrent-viewer sample to the
      // Comments window (main-process cache + push, same shape as highlight).
      nextClient.on('stream.viewers', (payload) => {
        void window.videorc?.pushViewerSample?.(payload as ViewerSample)
        feedDashboard('stream.viewers', payload)
      }),
      // Twitch GIFs in chat (plan 155, D6): the Stream Manager window has no
      // backend socket, so this renderer relays the setting through main.
      nextClient.on('liveChat.emotes', (payload) => {
        const settings = payload as ChatEmotesSettings
        if (settings.twitchGifs) void window.videorc?.pushChatGifMode?.(settings.twitchGifs)
      }),
      nextClient.on('stream.audience', (payload) => feedDashboard('stream.audience', payload)),
      nextClient.on('watchdog.alerts', (payload) => {
        const view = payload as WatchdogAlertsView
        if (view.withdrawn?.length) watchdogWithdrawnRef.current.push(...view.withdrawn)
        setWatchdogAlerts(view.alerts)
        feedDashboard('watchdog.alerts', payload)
      }),
      nextClient.on('health.event', (payload) => {
        bootstrapGuard.mark('sessions')
        const event = payload as HealthEvent
        setHealthEvents((current) => [event, ...current].slice(0, 40))
        if (event.code === RECORDING_STOP_FINALIZE_OVERRUN_CODE) {
          // B-16: the Studio explains Force stop while the stop drags on.
          setStopOverrun(true)
        }
        const systemAudioIssue = systemAudioIssueFromHealthEvent(event)
        const systemAudioIssueSessionId = event.sessionId ?? recordingRef.current.sessionId
        if (systemAudioIssue && systemAudioIssueSessionId) {
          setSystemAudioIssueEvent({
            sessionId: systemAudioIssueSessionId,
            issue: systemAudioIssue
          })
        }
        if (event.sessionId) {
          if (sessionDetailRequestRef.current.isActive(event.sessionId)) {
            const liveEntries = sessionDetailLiveEntriesRef.current.get(event.sessionId) ?? {
              healthEvents: [],
              sessionLogs: []
            }
            appendBoundedSessionDetailEntry(liveEntries.healthEvents, event)
            sessionDetailLiveEntriesRef.current.set(event.sessionId, liveEntries)
          }
          setSessions((current) => {
            // Plan 191: a session the Library has not loaded keeps the same
            // array, so core and the Library rows don't re-render for it
            // (setSessionDetails below guards the same way).
            if (!current.some((session) => session.id === event.sessionId)) return current
            return current.map((session) =>
              session.id === event.sessionId
                ? { ...session, healthEventCount: session.healthEventCount + 1 }
                : session
            )
          })
          setSessionDetails((current) => {
            const details = current[event.sessionId!]
            return details
              ? {
                  ...current,
                  [event.sessionId!]: {
                    ...details,
                    healthEvents: capSessionDetailBuffer([...details.healthEvents, event])
                  }
                }
              : current
          })
        }
        if (event.code.startsWith('recording-quality-')) {
          void refreshSessions(nextClient)
        }
        // isSessionAudioLossCode lives in the lazy recovery chunk; this stays
        // byte-cheap for the eager renderer budget. Issue 1064: a microphone
        // the bus reads as digital silence takes the same notice.
        if (
          /^(?:(?:microphone-(?:input|timeline)|system-audio)-lost|microphone-silent)$/.test(
            event.code
          )
        ) {
          void publishMicrophoneInputLost(event)
        } else {
          // Plan 076: a timeline loss that recovered clears its notice. Only
          // the audio's own recoveries: disk space or the connection coming
          // back says nothing about a microphone that is still lost.
          if (
            /^(?:microphone-(?:input|timeline|signal)|system-audio)-recovered$/.test(event.code) &&
            sessionRuntimeNoticeRef.current?.kind === 'microphone-input-lost'
          ) {
            microphoneInputLostSessionRef.current = null
            dismissSessionRuntimeNotice()
          }
          const qualityDedupeKey = event.sessionId ?? event.message
          const continuationEpoch = sessionRuntimeEpochRef.current
          void loadSessionRuntimeRecovery().then((runtime) => {
            if (
              continuationEpoch !== sessionRuntimeEpochRef.current ||
              (event.sessionId &&
                event.sessionId !==
                  (recordingRef.current.sessionId ?? lastRecordingSessionIdRef.current))
            ) {
              return
            }
            // A last-session ID is useful for terminal quality notices, but
            // never proves a delayed active-only warning still belongs on screen.
            if (
              event.code === 'recording-degraded' &&
              (!['recording', 'streaming'].includes(recordingRef.current.state) ||
                event.sessionId !== recordingRef.current.sessionId)
            )
              return
            const shownKey = runtime.showSessionHealthEvent(
              event,
              qualityToastSessionsRef.current.has(qualityDedupeKey),
              recordingRef.current
            )
            if (shownKey) qualityToastSessionsRef.current.add(shownKey)
          })
        }
      }),
      nextClient.on('session.log', (payload) => {
        bootstrapGuard.mark('sessions')
        const entry = payload as SessionLogEntry
        if (sessionDetailRequestRef.current.isActive(entry.sessionId)) {
          const liveEntries = sessionDetailLiveEntriesRef.current.get(entry.sessionId) ?? {
            healthEvents: [],
            sessionLogs: []
          }
          appendBoundedSessionDetailEntry(liveEntries.sessionLogs, entry)
          sessionDetailLiveEntriesRef.current.set(entry.sessionId, liveEntries)
        }
        setSessions((current) => {
          // Plan 191: same as health.event above, an unloaded session keeps the array.
          if (!current.some((session) => session.id === entry.sessionId)) return current
          return current.map((session) =>
            session.id === entry.sessionId
              ? { ...session, sessionLogCount: session.sessionLogCount + 1 }
              : session
          )
        })
        setSessionDetails((current) => {
          const details = current[entry.sessionId]
          return details
            ? {
                ...current,
                [entry.sessionId]: {
                  ...details,
                  sessionLogs: capSessionDetailBuffer([...details.sessionLogs, entry])
                }
              }
            : current
        })
      }),
      nextClient.on('stream.health', (payload) => {
        setStreamHealth((current) => mergeStreamHealth(current, payload as StreamHealth))
        feedDashboard('stream.health', payload)
      }),
      nextClient.on('stream.targets', (payload) => {
        setStreamTargets((payload as StreamTargetsSnapshot).targets)
        feedDashboard('stream.targets', payload)
      }),
      nextClient.on('diagnostics.stats', (payload) => {
        bootstrapGuard.mark('diagnostics')
        commitDiagnosticStatsThrottled(payload as DiagnosticStats)
      }),
      // Plan 092 Phase C: about 20 a second during a session. Kept out of React
      // state; the mixer's level sources read the store directly.
      nextClient.on('audio.levels', (payload) => {
        backendAudioLevels.publish(payload as AudioLevelsEvent)
      }),
      nextClient.on('capture.recovery.status', (payload) => {
        commitCaptureRecoveryStatus(payload as CaptureRecoveryStatus, generation)
      }),
      nextClient.on('preview.live.status', (payload) => {
        bootstrapGuard.mark('previewLive')
        applyPreviewLiveStatus(payload as PreviewLiveStatus)
      }),
      nextClient.on('preview.surface.status', (payload) => {
        bootstrapGuard.mark('previewSurface')
        const backendStatus = payload as PreviewSurfaceStatus
        const readSerial = ++nativePreviewMainStatusReadSerialRef.current
        const previewGeneration = previewWindowRef.current.supervisor.generation
        const mainStatusReadCanCommit = (): boolean =>
          !disposed &&
          readSerial === nativePreviewMainStatusReadSerialRef.current &&
          nativePreviewMainStatusReadGenerationMatches(
            previewGeneration,
            previewWindowRef.current.supervisor.generation
          )
        if (
          previewSurfaceStatusRequiresMainAuthority(backendStatus) &&
          window.videorc?.getNativePreviewSurfaceStatus
        ) {
          void window.videorc
            .getNativePreviewSurfaceStatus()
            .then((mainStatus) => {
              if (mainStatusReadCanCommit()) {
                applyPreviewSurfaceStatusThrottled(mainStatus)
              }
            })
            .catch(() => {
              if (mainStatusReadCanCommit()) {
                applyPreviewSurfaceStatusThrottled(
                  previewSurfaceStatusWithoutMainAuthority(backendStatus)
                )
              }
            })
          return
        }
        applyPreviewSurfaceStatusThrottled(backendStatus)
      }),
      nextClient.on('compositor.status', (payload) => {
        bootstrapGuard.mark('compositor')
        const status = payload as CompositorStatus
        setLiveBackgroundStatus((current) =>
          nextLiveBackgroundStatusView(current, status.liveBackground)
        )
        // Plan 216 B2: the sizes the compositor fits each scene source at.
        setSourcePictureSizes((current) =>
          sourcePictureSizesFromCompositor(current, status.sceneSources ?? [])
        )
        // Backend-authored commits (live source switches) arrive only as this
        // event; advance committed truth so a later resync never re-presents
        // an older revision. Layout transactions record their own proven commit.
        const sceneRevision = status.sceneRevision ?? -1
        if (
          layoutIntentAwaitingProofRef.current === null &&
          status.sceneId &&
          sceneRevision > (nativePreviewCommittedSceneRef.current?.sceneRevision ?? -1)
        ) {
          nativePreviewCommittedSceneRef.current = {
            sceneId: status.sceneId,
            sceneRevision,
            compositorStatus: status
          }
        }
        const receivedAtMs = Date.now()
        const fallbackOwnsPresentation = rendererFallbackOwnsPresentation({
          mainPumpActive: mainPumpActiveRef.current,
          recordingState: recordingRef.current.state
        })
        if (
          fallbackOwnsPresentation &&
          !rendererFallbackCompositorStatusIsFresh({
            fallbackActivatedAtMs: nativePreviewRendererFallbackActivatedAtRef.current,
            statusUpdatedAt: status.updatedAt
          })
        ) {
          return
        }
        nativePreviewCompositorLastEventAtRef.current = receivedAtMs
        nativePreviewCompositorLatestStatusRef.current = status
        if (
          !fallbackOwnsPresentation ||
          receivedAtMs - nativePreviewFrameReadyLastEventAtRef.current <= 1000
        ) {
          return
        }
        queueNativePreviewCompositorPresent(nextClient, status)
      }),
      nextClient.on('preview.frameReady', (payload) => {
        bootstrapGuard.mark('compositor')
        const frame = payload as CompositorFrameReady
        const fallbackOwnsPresentation = rendererFallbackOwnsPresentation({
          mainPumpActive: mainPumpActiveRef.current,
          recordingState: recordingRef.current.state
        })
        if (
          fallbackOwnsPresentation &&
          !rendererFallbackCompositorStatusIsFresh({
            fallbackActivatedAtMs: nativePreviewRendererFallbackActivatedAtRef.current,
            statusUpdatedAt: frame.updatedAt
          })
        ) {
          return
        }
        const receivedAtMs = Date.now()
        nativePreviewFrameReadyLastEventAtRef.current = receivedAtMs
        const status = compositorStatusFromFrameReady(
          frame,
          nativePreviewCompositorLatestStatusRef.current
        )
        nativePreviewCompositorLastEventAtRef.current = receivedAtMs
        nativePreviewCompositorLatestStatusRef.current = status
        if (!fallbackOwnsPresentation) {
          return
        }
        queueNativePreviewCompositorPresent(nextClient, status)
      }),
      nextClient.on('preview.camera.status', (payload) => {
        bootstrapGuard.mark('previewCamera')
        applyPreviewCameraStatus(payload as PreviewCameraStatus)
      }),
      nextClient.on('preview.screen.status', (payload) => {
        bootstrapGuard.mark('previewScreen')
        applyPreviewScreenStatus(payload as PreviewScreenStatus)
      }),
      nextClient.on('scene.changed', (payload) => {
        if (layoutIntentAwaitingProofRef.current !== null) {
          return
        }
        bootstrapGuard.mark('scene')
        applyScene(payload as Scene)
      }),
      nextClient.on('screens.changed', (payload) => {
        screenListEventRevision.current += 1
        bootstrapGuard.mark('screenList')
        setScreens(payload as StreamScreen[])
      }),
      nextClient.on('screens.active.changed', (payload) => {
        activeScreenEventRevision.current += 1
        bootstrapGuard.mark('activeScreen')
        commitActiveScreen(payload as StreamScreen | null)
      }),
      // Plan 186: every banner change carries the full list to every window.
      nextClient.on('banners.changed', (payload) => {
        bannerListEventRevision.current += 1
        setBanners(payload)
      }),
      // Plan 232: an HTML overlay that is loading, or cannot be drawn, says so.
      nextClient.on('htmlOverlays.status', (payload) => setHtmlOverlayStatuses(payload.overlays)),
      // Plan 189: the soundboard lives outside React (lib/soundboard-store).
      nextClient.on('sounds.changed', (payload) => soundboard.acceptBoard(payload)),
      nextClient.on('sounds.playback', (payload) => soundboard.acceptPlayback(payload)),
      nextClient.on('platformAccounts.changed', (payload) => {
        // The authorization link toast is persistent; retire it as soon
        // as the connection resolves.
        toast.dismiss('oauth-authorization-link')
        bootstrapGuard.mark('platformAccounts')
        setPlatformAccounts(payload as PlatformAccount[])
      }),
      nextClient.on('liveChat.snapshot', (payload) => {
        bootstrapGuard.mark('liveChat')
        liveChatMessageBatcher.flush()
        const snapshot = applyLiveChatSnapshot(
          payload as LiveChatSnapshot,
          liveChatSnapshotRef.current
        )
        bufferLiveChatBootstrapEvent({ kind: 'snapshot', snapshot })
        liveChatMessageBatcher.clear()
        replaceLiveChatSnapshotState(snapshot)
        const latestSendOperation = latestLiveChatSendOperationRef.current
        void publishLiveCommentsSnapshot({
          mode: { kind: 'live' },
          snapshot,
          latestSendOperation:
            latestSendOperation?.sessionId === snapshot.sessionId ? latestSendOperation : undefined
        })
      }),
      nextClient.on('liveChat.message', (payload) => {
        bootstrapGuard.mark('liveChat')
        const message = payload as LiveChatMessage
        bufferLiveChatBootstrapEvent({ kind: 'message', message })
        liveChatMessageBatcher.enqueue(message)
        void window.videorc?.pushCommentsDelta?.({
          kind: 'message',
          message,
          sessionId: message.sessionId
        })
      }),
      nextClient.on('liveChat.totals', (payload) => feedDashboard('liveChat.totals', payload)),
      nextClient.on('liveChat.providerStatus', (payload) => {
        bootstrapGuard.mark('liveChat')
        const provider = payload as LiveChatProviderState
        bufferLiveChatBootstrapEvent({ kind: 'provider', provider })
        liveChatMessageBatcher.flush()
        updateLiveChatSnapshot((current) => applyLiveChatProviderStatus(current, provider))
        void window.videorc?.pushCommentsDelta?.({
          kind: 'provider',
          provider,
          sessionId: liveChatSnapshotRef.current.sessionId,
          updatedAt: new Date().toISOString()
        })
      }),
      nextClient.on('liveChat.cleared', (payload) => {
        bootstrapGuard.mark('liveChat')
        const snapshot = applyLiveChatSnapshot(
          payload as LiveChatSnapshot,
          liveChatSnapshotRef.current,
          true
        )
        bufferLiveChatBootstrapEvent({ kind: 'snapshot', snapshot })
        liveChatMessageBatcher.clear()
        replaceLiveChatSnapshotState(snapshot)
        void window.videorc?.pushCommentsDelta?.({
          kind: 'clear',
          sessionId: snapshot.sessionId,
          updatedAt: snapshot.updatedAt,
          deliveryBoundary: {
            ownerId: snapshot.delivery!.ownerId,
            generation: snapshot.delivery!.generation
          }
        })
        const latestSendOperation = latestLiveChatSendOperationRef.current
        void publishLiveCommentsSnapshot({
          mode: { kind: 'live' },
          snapshot,
          latestSendOperation:
            latestSendOperation?.sessionId === snapshot.sessionId ? latestSendOperation : undefined
        })
      }),
      nextClient.on('liveChat.sendOperation', (payload) => {
        const operation = payload as CommentsSendOperation
        if (operation.sessionId === liveChatSnapshotRef.current.sessionId) {
          applyLiveChatSendOperation(operation)
        }
      }),
      nextClient.on('liveChat.moderationOperation', (operation) => {
        if (moderation) moderation.feed(operation)
        else if (moderationBacklog.length < 64) moderationBacklog.push(operation)
      }),
      nextClient.on('cohost.state', (payload) => {
        commitCohostState(payload as CohostState)
      }),
      nextClient.on('cloud.state', (payload) => {
        commitCloudStatus(payload)
        feedDashboard('cloud.state', payload)
      }),
      nextClient.on('cohost.buddy.state', (payload) => {
        setBuddyOverlay(payload as BuddyOverlaySnapshot)
      }),
      // Plan 170 D12: a library job (use, sync, keep, delete) can change the
      // Buddy in the backend; the persona and notes are read again when it ends.
      nextClient.on('cohost.library.changed', (library) => {
        if (library.busy !== null) return
        void nextClient
          .requestTyped('cohost.settings.get')
          .then((next) => setCohostSettings(next))
          .catch(() => undefined)
      }),
      // Clip that (plan 068 D6): one toast per mark, whether it came from a
      // spoken phrase, a shortcut, a deck key, or the Stream Manager.
      nextClient.on('clip.marked', (payload) => {
        const event = payload as ClipMarkedEvent
        // The ring's save says "Clip saved" itself (replay.saved below); a
        // press that also marked the recording needs no second toast.
        if (clipMarkSavedClip(event)) return
        // A recording that never went live has no stream report to point at.
        const copy = clipMarkedToast(event, { streaming: sessionIsLive(recordingRef.current) })
        ;(copy.kind === 'success' ? toast.success : toast.warning)(copy.title, {
          id: 'clip-marked',
          description: copy.description,
          ...(copy.kind === 'warning'
            ? { action: { label: 'Open Output', onClick: () => openWorkspaceTab('recording') } }
            : {})
        })
      }),
      // Plan 181: the clip ring's state, and every save's outcome.
      nextClient.on('replay.state', (payload) => {
        const next = payload as ReplayStateEvent
        applyReplayState(next)
        if (next.state === 'error') {
          // The ring died with its session: it stays off and says why; the
          // next session's end re-arms it (the switch is still on).
          replayArmedRef.current = false
          replayDiedRef.current = true
          setReplayArmedState(false)
          void import('@/lib/replay-buffer').then((replay) => replay.showClipsStopped(next.reason))
        } else if (next.state === 'on') {
          // The ring keeps the last seconds again: its entry resolves.
          withWorkNotifications((work) => work.resolveClips())
        }
        scheduleReplayReconcile()
      }),
      nextClient.on('replay.saved', (payload) => {
        const event = payload as ReplaySavedEvent
        void refreshSessions(nextClient)
        void import('@/lib/replay-buffer').then((replay) => replay.showClipSaved(event))
      }),
      nextClient.on('replay.saveFailed', (payload) => {
        void import('@/lib/replay-buffer').then((replay) =>
          replay.showClipSaveFailed(payload as ReplaySaveFailedEvent)
        )
      }),
      nextClient.on('comments.highlight.status', (payload) => {
        commentHighlightRevision += 1
        const status = payload as CommentHighlightState
        publishCommentHighlightState(status)
        setCommentHighlightApplyingId(null)
      }),
      nextClient.on('events.lagged', (payload) => {
        const lagged = payload as EventsLaggedPayload
        if (lagged.skipped < 1) return
        feedDashboard('events.lagged', payload)
        void recoverLiveChatSnapshot().catch((error: unknown) => {
          if (!disposed) reportUnasked(error)
        })
      }),
      nextClient.on('captions.status', (payload) =>
        commitCaptionsStatus(payload as CaptionsStatus)
      ),
      nextClient.on('captions.cleared', () => {
        captionSessionFloorRef.current = null
        setCaptionLines([])
      }),
      nextClient.on('captions.update', (payload) =>
        setCaptionLines((current) =>
          captionLineAboveFloor(payload as CaptionsUpdate, captionSessionFloorRef.current)
            ? appendCaptionLine(current, payload as CaptionsUpdate)
            : current
        )
      ),
      nextClient.on('streamTargets.metadata.changed', (payload) => {
        bootstrapGuard.mark('streamMetadata')
        const draft = payload as StreamMetadataDraft
        setStreamMetadataDraft(draft)
        void nextClient
          .request<StreamMetadataValidation>('streamTargets.metadata.validate', draft)
          .then(setStreamMetadataValidation)
      }),
      // Plan 083: a failed Broadcast info thumbnail warns with Retry.
      nextClient.on('streamTargets.youtube.thumbnail', (payload) => {
        void loadSessionRuntimeRecovery().then((runtime) => {
          const failure = runtime.youtubeThumbnailFailure(payload)
          if (failure && generationIsCurrent())
            runtime.showYouTubeThumbnailFailure(nextClient, failure)
        })
      }),
      // Plan 187: a go-live post that failed is news wherever the streamer
      // is (D13). Success stays quiet; Livestream shows "Last post".
      nextClient.on('discord.announce.changed', (snapshot) => {
        if (!snapshot.webhooks.some((webhook) => webhook.lastError)) return
        void loadSessionRuntimeRecovery().then((runtime) => {
          if (generationIsCurrent()) runtime.showDiscordAnnounceFailure(snapshot)
        })
      }),
      nextClient.on('youtube.quota', (payload) => {
        const status = payload as YouTubeQuotaStatus
        const previous = youtubeQuotaRef.current
        youtubeQuotaRef.current = status
        setYoutubeQuota(status)
        // Plan 094 (S6): one quiet notice per budget step, on the way up only.
        void loadSessionRuntimeRecovery().then((runtime) => {
          if (generationIsCurrent()) runtime.showYouTubeBudgetStep(previous, status)
        })
      }),
      nextClient.on('platformAccounts.oauth.callback', (result) => {
        void loadSessionRuntimeRecovery().then((runtime) => {
          if (generationIsCurrent()) runtime.showOAuthCallbackResult(result)
        })
        if (result.status === 'success' && result.accountConnected) {
          void refreshPlatformAccountsForClient(nextClient)
          void validatePlatformAccountsForClient(nextClient)
        } else if (result.status === 'success' && result.platform === 'x' && result.tokenStored) {
          // Authorize X Live (OAuth 1.0a) landed a token in the secret store;
          // re-check the capability so Ready appears without a manual refresh.
          void nextClient
            .request<XNativeLiveCapability>('streamTargets.x.capability', {})
            .then(setXNativeCapability)
            .catch(() => undefined)
        }
      }),
      nextClient.on('streamTargets.x.playback', (payload) => {
        const event = payload as XPlaybackEvent
        // One toast per broadcast+status; the probe may re-emit while polling.
        const toastKey = `${event.broadcastId}:${event.status}`
        const patch =
          event.status === 'verified'
            ? {
                state: 'live' as const,
                message: `Viewers can watch your X broadcast: ${event.shareUrl}`,
                redactedUrl: event.shareUrl
              }
            : event.status === 'pending'
              ? {
                  state: 'warning' as const,
                  message:
                    'X is still provisioning playback. Viewers may see a loading spinner. Keep streaming; this can take a few minutes.',
                  redactedUrl: event.shareUrl
                }
              : {
                  state: 'warning' as const,
                  message:
                    'X ended your broadcast while Videorc was still streaming (usually no video reached X). Your local recording is unaffected.',
                  redactedUrl: event.shareUrl
                }
        setCaptureConfig((current) => {
          const target = current.streaming.targets.find(
            (candidate) =>
              candidate.platform === 'x' && candidate.enabled && candidate.authMode === 'oauth'
          )
          if (!target) {
            return current
          }
          return bridgeStreamingToLegacy({
            ...current,
            streaming: patchPreparedStreamTarget(current.streaming, target.id, { status: patch })
          })
        })
        if (!xPlaybackToastsRef.current.has(toastKey)) {
          void loadSessionRuntimeRecovery().then((runtime) => {
            if (!generationIsCurrent() || xPlaybackToastsRef.current.has(toastKey)) return
            xPlaybackToastsRef.current.add(toastKey)
            runtime.showXPlaybackEvent(event)
          })
        }
      }),
      nextClient.on('log', (payload) => appendLog(payload as BackendLogEvent)),
      nextClient.on('error', (payload) => {
        const error = payload as { message?: string }
        const message = error.message ?? 'Unknown engine error.'
        setLastError(message)
        // Plan 174 S2.4: the raw text is for the console and the support
        // bundle; the streamer gets what to do. A backend `error` event can
        // repeat every reconnect: one toast per text.
        console.warn('[backend-error] event:', message)
        // Plan 250: one counted entry behind the bell, with the door to Health.
        withAppNotifications((app) => app.publishBackendError())
      }),
      nextClient.on('connection.closed', () => {
        soundboard.disconnect(nextClient)
        setWsStatus('closed')
        reconnectAfterEngineDrop()
      })
    ]

    nextClient
      .connect()
      .then(async () => {
        if (!generationIsCurrent()) {
          return
        }
        setWsStatus('connected')
        // Plan 189: the soundboard reads its board on this connection,
        // outside the batch: nothing on startup waits for it.
        soundboard.connect(nextClient)
        // Plan 226: chat commands follow this connection from their own chunk.
        void import('@/lib/chat-commands-host').then(
          ({ attachChatCommands }) => generationIsCurrent() && attachChatCommands(nextClient),
          () => undefined
        )
        // Seed the Stream Manager's GIF mode relay outside the bootstrap
        // batch: nothing on startup waits for it, and a failure costs only
        // the default (Animated) until the next liveChat.emotes event.
        void nextClient
          .request<ChatEmotesSettings>('liveChat.emotes.get')
          .then((settings) => {
            if (generationIsCurrent() && settings.twitchGifs)
              void window.videorc?.pushChatGifMode?.(settings.twitchGifs)
          })
          .catch(() => undefined)
        const bootstrapSnapshot = bootstrapGuard.snapshot()
        const entitlementsRevisionAtBootstrapStart = entitlementsRevisionRef.current
        const accountBootstrapToken = accountSnapshotCoordinator.beginRefresh()
        const commentHighlightRevisionAtBootstrapStart = commentHighlightRevision
        const captionsStatusRevisionAtBootstrapStart = captionsStatusRevisionRef.current
        // Session authority must settle even if device discovery or another
        // bootstrap query fails. Idle fallback remains blocked until this read.
        // A failed read retries: otherwise every picker stays on "Checking the
        // current session…" until some later recording.status event.
        const readRecordingStatus = (attempt: number): Promise<RecordingStatus> => {
          const snapshot = bootstrapGuard.snapshot()
          const read = bootstrapRequest<RecordingStatus>('recording.status')
          read.then(
            (status) => {
              if (generationIsCurrent() && bootstrapGuard.isCurrent(snapshot, 'recording')) {
                applyRecordingStatus(status)
                feedDashboard('recording.status', status)
              }
            },
            () =>
              attempt < 4 &&
              setTimeout(
                () => generationIsCurrent() && readRecordingStatus(attempt + 1),
                1000 * attempt
              )
          )
          return read
        }
        const recordingStatusBootstrap = readRecordingStatus(1)
        // Plan 181 (redesign R2): the ring's state, then the switch once per
        // launch: on by default, the ring runs whenever Videorc is open.
        void bootstrapRequest<ReplayStateEvent>('replay.status').then(
          (state) => {
            if (!generationIsCurrent()) return
            applyReplayState(state)
            if (!replayLaunchArmedRef.current) {
              replayLaunchArmedRef.current = true
              setReplayArmed(captureConfigRef.current.replayBuffer.enabled)
            } else {
              scheduleReplayReconcile()
            }
          },
          () => undefined
        )
        // The takeover commit also releases the microphone mute a takeover
        // owns, so it must not wait on the rest of the batch: one unrelated
        // failed request used to skip it and strand a muted microphone with
        // no takeover selected. Plan 195 S4: it stays out of the batch too.
        // `screens.active` rides the liveControl lane, which a slow Record
        // start or a long poster can hold past its queue age, and its expiry
        // used to fail the whole launch with "Videorc hit a problem". A failed
        // read stays unknown, commits nothing, never toasts, and retries until
        // the lane frees or a `screens.active.changed` says the truth.
        const readActiveScreen = (attempt: number): void => {
          const snapshot = bootstrapGuard.snapshot()
          void bootstrapRequest<StreamScreen | null>('screens.active').then(
            (nextActiveScreen) => {
              if (generationIsCurrent() && bootstrapGuard.isCurrent(snapshot, 'activeScreen')) {
                commitActiveScreen(nextActiveScreen)
              }
            },
            (error: unknown) => {
              if (!generationIsCurrent()) return
              console.warn('[takeover] reading the active takeover failed:', error)
              if (attempt < 4 && bootstrapGuard.isCurrent(bootstrapSnapshot, 'activeScreen')) {
                setTimeout(
                  () => generationIsCurrent() && readActiveScreen(attempt + 1),
                  1000 * attempt
                )
              }
            }
          )
        }
        readActiveScreen(1)
        // Banners (plan 186) load outside the batch: nothing on startup waits
        // for them, and a failed read must never fail the batch. Until a list
        // arrives (this read or the next `banners.changed`), Assets says
        // "Loading banners…", never "No banners yet".
        const bannerListRevision = bannerListEventRevision.current
        void bootstrapRequest<Banner[]>('banners.list').then(
          (nextBanners) => {
            if (generationIsCurrent() && bannerListEventRevision.current === bannerListRevision)
              setBanners(nextBanners)
          },
          (error: unknown) => console.warn('[banners] list read failed:', error)
        )
        // Plan 232: the same way, and as optional: an event that arrives
        // first is newer than this read's answer only if it is not empty.
        void bootstrapRequest<HtmlOverlayStatuses>('htmlOverlays.status.get').then(
          (statuses) => {
            if (generationIsCurrent())
              setHtmlOverlayStatuses((current) =>
                current.length > 0 ? current : statuses.overlays
              )
          },
          (error: unknown) => console.warn('[banners] overlay status read failed:', error)
        )
        // PH-08 (11-20): the batch below gates health, devices and the
        // camera/Preview start, so it reads the backend's entitlements as they
        // stand (`entitlements.get`, local). The revalidation with the Videorc
        // API (up to 10 s) runs beside it and commits its answer unless a newer
        // snapshot (an `entitlements.updated`) came in after the batch's.
        let entitlementsLaunchRevision = entitlementsRevisionAtBootstrapStart
        void bootstrapRequest<EntitlementsSnapshot>('entitlements.refresh').then(
          (refreshed) => {
            if (
              generationIsCurrent() &&
              entitlementsRevisionRef.current === entitlementsLaunchRevision
            )
              commitEntitlementsSnapshot(refreshed)
          },
          (error: unknown) => console.warn('[entitlements] launch refresh failed:', error)
        )
        const [
          nextHealth,
          nextEntitlements,
          nextAccount,
          nextDevices,
          nextRecording,
          nextDiagnostics,
          nextCaptureRecoveryStatus,
          nextCaptionsStatus,
          nextLiveChat,
          nextCommentHighlight,
          nextPreview,
          nextPreviewSurface,
          nextPreviewCamera,
          nextPreviewScreen,
          nextScene,
          nextScreens,
          nextStreamMetadataDraft,
          nextSessions,
          nextSessionStorage,
          nextNoiseCleanupJobs
        ] = await Promise.all([
          bootstrapRequest<BackendHealth>('health.ping'),
          bootstrapRequest<EntitlementsSnapshot>('entitlements.get'),
          bootstrapRequest<VideorcAccountSnapshot>('account.get'),
          bootstrapRequest<DeviceList>('devices.list'),
          recordingStatusBootstrap,
          bootstrapRequest<DiagnosticStats>('diagnostics.stats'),
          bootstrapRequest<CaptureRecoveryStatus>('capture.recovery.status'),
          bootstrapRequest<CaptionsStatus>('captions.status.get'),
          bootstrapRequest<LiveChatSnapshot>('liveChat.status'),
          bootstrapRequest<CommentHighlightState>('comments.highlight.status'),
          bootstrapRequest<PreviewLiveStatus>('preview.live.status'),
          bootstrapRequest<PreviewSurfaceStatus>('preview.surface.status'),
          bootstrapRequest<PreviewCameraStatus>('preview.camera.status'),
          bootstrapRequest<PreviewScreenStatus>('preview.screen.status'),
          bootstrapRequest<Scene>('scene.get'),
          bootstrapRequest<StreamScreen[]>('screens.list'),
          bootstrapRequest<StreamMetadataDraft>('streamTargets.metadata.get'),
          bootstrapRequest<SessionListPage>('sessions.list', { limit: SESSION_LIST_PAGE_LIMIT }),
          bootstrapRequest<SessionStorageTotals>('sessions.storage'),
          bootstrapRequest<NoiseCleanupJob[]>('noiseCleanup.list')
        ])
        if (!generationIsCurrent()) {
          return
        }

        let runtimeRecovery:
          | {
              kind: 'recording-failed'
              status: RecordingStatus
              activity: SessionRuntimeActivity
            }
          | { kind: 'microphone-input-lost'; event: HealthEvent }
          | null = null
        if (
          priorSessionWasActive ||
          ['recording', 'streaming', 'failed'].includes(nextRecording.state)
        ) {
          const recovery = await loadSessionRuntimeRecovery()
          runtimeRecovery = await recovery.recoverSessionRuntime({
            recording: nextRecording,
            sessions: nextSessions.items,
            ...(priorSessionId ? { priorSessionId } : {}),
            priorSessionState,
            ...(priorSessionActivity ? { priorSessionActivity } : {}),
            loadHealthEvents: (sessionId) =>
              bootstrapRequest<SessionHealthEventsPage>('sessions.healthEvents.list', {
                sessionId,
                limit: SESSION_DETAIL_BUFFER_LIMIT
              }).then((page) => page.events)
          })
          if (!generationIsCurrent()) {
            return
          }
        }

        let resolvedPreviewSurface = nextPreviewSurface
        if (
          previewSurfaceStatusRequiresMainAuthority(nextPreviewSurface) &&
          window.videorc?.getNativePreviewSurfaceStatus
        ) {
          const previewGeneration = previewWindowRef.current.supervisor.generation
          resolvedPreviewSurface = await window.videorc
            .getNativePreviewSurfaceStatus()
            .catch(() => previewSurfaceStatusWithoutMainAuthority(nextPreviewSurface))
          if (
            !generationIsCurrent() ||
            !nativePreviewMainStatusReadGenerationMatches(
              previewGeneration,
              previewWindowRef.current.supervisor.generation
            )
          ) {
            return
          }
        }

        // Commit the local, UI-critical snapshot before optional provider
        // validation. A slow or failing provider network call must not hold
        // devices, recording, or preview in the loading state.
        setHealth(nextHealth)
        // Plan 094: a window that opens mid-pause still shows the paused state.
        void nextClient
          .request<YouTubeQuotaStatus>('youtube.quota.status')
          .then((status) => {
            if (generationIsCurrent()) setYoutubeQuota(status)
          })
          .catch(() => undefined)
        if (entitlementsRevisionRef.current === entitlementsRevisionAtBootstrapStart) {
          commitEntitlementsSnapshot(nextEntitlements)
          entitlementsLaunchRevision = entitlementsRevisionRef.current
        }
        if (accountBootstrapToken && accountSnapshotCoordinator.canCommit(accountBootstrapToken)) {
          setAccount(nextAccount)
          setAiReadinessLoading(nextAccount.status === 'signed-in')
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'devices')) {
          setDeviceList(nextDevices)
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'recording')) {
          if (
            ['recording', 'streaming', 'stopping'].includes(nextRecording.state) &&
            nextRecording.sessionId !== priorSessionId
          ) {
            clearSessionRuntimeState()
          }
          applyRecordingStatus(nextRecording)
          if (nextRecording.sessionId) {
            lastRecordingSessionIdRef.current = nextRecording.sessionId
          }
          if (runtimeRecovery?.kind === 'recording-failed') {
            await publishRecordingFailure(runtimeRecovery.status, runtimeRecovery.activity)
          } else if (runtimeRecovery?.kind === 'microphone-input-lost') {
            await publishMicrophoneInputLost(runtimeRecovery.event)
          }
          lastRecordingStateRef.current = nextRecording.state
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'diagnostics')) {
          setDiagnosticStats(nextDiagnostics)
        }
        commitCaptureRecoveryStatus(nextCaptureRecoveryStatus, generation)
        if (captionsStatusRevisionRef.current === captionsStatusRevisionAtBootstrapStart) {
          commitCaptionsStatus(nextCaptionsStatus)
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'previewLive')) {
          applyPreviewLiveStatus(nextPreview)
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'previewSurface')) {
          applyPreviewSurfaceStatus(resolvedPreviewSurface)
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'previewCamera')) {
          applyPreviewCameraStatus(nextPreviewCamera)
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'previewScreen')) {
          applyPreviewScreenStatus(nextPreviewScreen)
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'screenList')) {
          setScreens(nextScreens)
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'streamMetadata')) {
          setStreamMetadataDraft(nextStreamMetadataDraft)
        }
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'sessions')) {
          sessionListGenerationRef.current += 1
          sessionListMoreSingleFlight.invalidate('next-page')
          setSessionsLoadingMore(false)
          setSessions(nextSessions.items)
          setSessionsNextCursor(nextSessions.nextCursor ?? null)
          setSessionStorageTotals(nextSessionStorage)
        } else {
          void refreshSessions(nextClient)
        }
        setNoiseCleanupJobs((current) =>
          nextNoiseCleanupJobs.reduce((jobs, job) => upsertNoiseCleanupJob(jobs, job), current)
        )
        if (bootstrapGuard.isCurrent(bootstrapSnapshot, 'scene') && nextScene.sources.length) {
          applyScene(nextScene)
        }
        if (commentHighlightRevision === commentHighlightRevisionAtBootstrapStart) {
          publishCommentHighlightState(nextCommentHighlight)
          setCommentHighlightApplyingId(null)
        }

        const liveChatBootstrapBase = liveChatBootstrapOverflowed
          ? await bootstrapRequest<LiveChatSnapshot>('liveChat.status').catch(() => nextLiveChat)
          : nextLiveChat
        if (!generationIsCurrent()) {
          return
        }
        let initialLiveChatSnapshot = replayLiveChatBootstrapEvents(
          liveChatBootstrapBase,
          liveChatBootstrapEvents,
          liveChatBootstrapInitialSnapshot
        )
        if (liveChatBootstrapOverflowed)
          initialLiveChatSnapshot = markChatDeliveryIncomplete(initialLiveChatSnapshot)
        liveChatMessageBatcher.clear()
        liveChatBootstrapComplete = true
        replaceLiveChatSnapshotState(initialLiveChatSnapshot)
        const sendOperationRevisionAtStart = liveChatSendOperationRevisionRef.current
        const initialSendOperationsResult = initialLiveChatSnapshot.sessionId
          ? await requestLiveChatSendOperations(() =>
              bootstrapRequest<CommentsSendOperation[]>('liveChat.sendOperations.list', {
                sessionId: initialLiveChatSnapshot.sessionId
              })
            )
          : successfulEmptyLiveChatSendOperationsQuery()
        if (!generationIsCurrent()) return
        const initialSendOperation = applyLiveChatSendOperationsQuery(
          initialSendOperationsResult,
          initialLiveChatSnapshot.sessionId,
          sendOperationRevisionAtStart
        )
        void publishLiveCommentsSnapshot({
          mode: { kind: 'live' },
          snapshot: initialLiveChatSnapshot,
          latestSendOperation: initialSendOperation
        })

        const [
          nextAiReadiness,
          nextPlatformAccountBootstrap,
          nextStreamMetadataValidation,
          nextCompositorStatus
        ] = await Promise.all([
          nextAccount.status === 'signed-in'
            ? Promise.all([
                bootstrapRequest<AiCapabilities>('ai.capabilities.get'),
                bootstrapRequest<AiQuotaStatus>('ai.quota.get')
              ])
                .then(([capabilities, quota]) => ({ capabilities, quota, error: null }))
                .catch((error: unknown) => ({
                  capabilities: null,
                  quota: null,
                  error: error instanceof Error ? error.message : String(error)
                }))
            : Promise.resolve({ capabilities: null, quota: null, error: null }),
          loadValidatedPlatformAccountsOnIsolatedClient<
            PlatformAccount,
            PlatformAccountValidation,
            OAuthProviderCredentialStatus
          >(platformBootstrapClient, bootstrapAbort.signal).catch((error: unknown) => {
            console.warn('Optional platform-account bootstrap failed:', error)
            return null
          }),
          bootstrapRequest<StreamMetadataValidation>(
            'streamTargets.metadata.validate',
            nextStreamMetadataDraft
          ).catch((error: unknown) => {
            console.warn('Optional stream-metadata validation failed:', error)
            return null
          }),
          nextScene.sources.length
            ? bootstrapRequest<CompositorStatus>('compositor.status').catch((error: unknown) => {
                console.warn('Optional compositor bootstrap failed:', error)
                return null
              })
            : Promise.resolve(null)
        ])
        if (!generationIsCurrent()) {
          return
        }

        if (accountBootstrapToken && accountSnapshotCoordinator.canCommit(accountBootstrapToken)) {
          setAiCapabilities(nextAiReadiness.capabilities)
          setAiQuota(nextAiReadiness.quota)
          setAiReadinessError(nextAiReadiness.error)
          setAiReadinessLoading(false)
        }
        if (
          nextPlatformAccountBootstrap &&
          bootstrapGuard.isCurrent(bootstrapSnapshot, 'platformAccounts')
        ) {
          setPlatformAccounts(nextPlatformAccountBootstrap.accounts)
        }
        if (nextPlatformAccountBootstrap) {
          setOauthProviderCredentials(nextPlatformAccountBootstrap.credentials)
          setPlatformAccountValidations(nextPlatformAccountBootstrap.validations)
        }
        if (
          nextStreamMetadataValidation &&
          bootstrapGuard.isCurrent(bootstrapSnapshot, 'streamMetadata')
        ) {
          setStreamMetadataValidation(nextStreamMetadataValidation)
        }
        if (
          bootstrapGuard.isCurrent(bootstrapSnapshot, 'compositor') &&
          nextCompositorStatus &&
          typeof nextCompositorStatus.sceneRevision === 'number'
        ) {
          nativePreviewCommittedSceneRef.current = {
            sceneId: nextScene.id,
            sceneRevision: nextCompositorStatus.sceneRevision,
            compositorStatus: nextCompositorStatus
          }
        }
      })
      .catch((error: unknown) => {
        if (!generationIsCurrent()) {
          return
        }
        // A bootstrap data request can fail while the established WebSocket
        // remains healthy. Keep transport truth separate from snapshot health
        // so captions and other live controls do not freeze behind a false
        // "Backend offline" state.
        setWsStatus(nextClient.connected ? 'connected' : 'failed')
        // The launch's own reads: an entry behind the bell, never a toast.
        reportUnasked(error)
      })

    return () => {
      disposed = true
      sessionRuntimeEpochRef.current += 1
      focusRefreshCoordinator.invalidate()
      deviceRefreshCoordinator.invalidate()
      entitlementsRevisionRef.current += 1
      accountSnapshotCoordinator.invalidate()
      accountRefreshInFlightRef.current = null
      sessionListRefreshRequests.clear()
      sessionListMoreSingleFlight.clear()
      sessionListGenerationRef.current += 1
      setSessionsLoadingMore(false)
      sessionDetailRequests.clear()
      sessionDetailSingleFlight.clear()
      sessionDetailLiveEntries.clear()
      bootstrapAbort.abort()
      liveChatMessageBatcher.dispose()
      dashboard?.dispose()
      dashboardBacklog.length = 0
      moderation?.dispose()
      stopCohostCommandRelay?.()
      stopBuddyActRelay?.()
      stopCommunityRelay?.()
      if (chatModerationRef.current === moderation) chatModerationRef.current = null
      moderationBacklog.length = 0
      if (liveChatRecoveryRetryTimer !== null) {
        window.clearTimeout(liveChatRecoveryRetryTimer)
        liveChatRecoveryRetryTimer = null
      }
      if (engineReconnectTimer !== null) {
        window.clearTimeout(engineReconnectTimer)
        engineReconnectTimer = null
      }
      platformBootstrapClient.close()
      nativePreviewCompositorPendingRef.current = null
      nativePreviewMainStatusReadSerialRef.current += 1
      nativePreviewCompositorLatestStatusRef.current = null
      nativePreviewFrameReadyLastEventAtRef.current = 0
      nativePreviewRendererFallbackActivatedAtRef.current = 0
      nativePreviewCompositorPresentingRef.current = false
      nativePreviewCompositorSuppressedPresentsRef.current = 0
      nativePreviewCompositorLastEventAtRef.current = 0
      nativePreviewCompositorPollInFlightRef.current = false
      resetNativePreviewCompositorTiming()
      if (nativePreviewCompositorPumpTimerRef.current) {
        clearTimeout(nativePreviewCompositorPumpTimerRef.current)
        nativePreviewCompositorPumpTimerRef.current = null
      }
      if (replayReconcileTimerRef.current) {
        clearTimeout(replayReconcileTimerRef.current)
        replayReconcileTimerRef.current = null
      }
      nativePreviewSurfaceCreatedRef.current = false
      nativePreviewSurfaceLastSyncedBoundsRef.current = null
      nativePreviewSurfaceBoundsPendingGenerationRef.current = undefined
      nativePreviewSurfacePresentReportPendingRef.current = null
      nativePreviewSurfacePresentReportAbortRef.current?.abort()
      nativePreviewSurfacePresentReportAbortRef.current = null
      nativePreviewSurfacePresentReportInFlightRef.current = false
      nativePreviewSurfacePresentReportLastSentAtRef.current = 0
      if (nativePreviewSurfacePresentReportTimerRef.current) {
        clearTimeout(nativePreviewSurfacePresentReportTimerRef.current)
        nativePreviewSurfacePresentReportTimerRef.current = null
      }
      for (const unsubscribe of unsubscribers) {
        unsubscribe()
      }
      remoteSurfacePublisher?.detach()
      if (remoteSurfacePublisherRef.current === remoteSurfacePublisher) {
        remoteSurfacePublisherRef.current = null
      }
      agentLink?.detach()
      if (agentLinkRef.current === agentLink) {
        agentLinkRef.current = null
      }
      setRemoteControlStatus(null)
      soundboard.disconnect(nextClient)
      nextClient.close()
      setClient(null)
      if (captureRecoveryConnectionGenerationRef.current === generation) {
        captureRecoveryConnectionGenerationRef.current = 0
        captureRecoveryServerRevisionRef.current = -1
        captureRecoveryRetryInFlightRef.current = null
        setCaptureRecoveryStatus(idleCaptureRecoveryStatus())
        setCaptureRecoveryRetryPending(false)
      }
      setEntitlements(null)
      setNoiseCleanupJobs([])
      entitlementRefreshInFlightRef.current = null
      setAccount(null)
      setAiCapabilities(null)
      setAiQuota(null)
      setAiReadinessError(null)
      setAiReadinessLoading(false)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    appendLog,
    applyLiveChatSendOperation,
    applyLiveChatSendOperationsQuery,
    applyPreviewLiveStatus,
    applyPreviewCameraStatus,
    applyPreviewScreenStatus,
    applyPreviewSurfaceStatus,
    applyPreviewSurfaceStatusThrottled,
    applyRecordingStatus,
    claimPlatformLifecycleOwner,
    clearLiveChatForTerminalSession,
    publishLiveCommentsSnapshot,
    commitActiveScreen,
    commitCloudStatus,
    commitCohostState,
    commitCaptureRecoveryStatus,
    commitDiagnosticStatsThrottled,
    clearSessionRuntimeState,
    connection,
    nativePreviewSurfaceEnabled,
    publishMicrophoneInputLost,
    publishRecordingFailure,
    queueNativePreviewCompositorPresent,
    resetNativePreviewCompositorTiming,
    publishCommentHighlightState,
    refreshPlatformAccountsForClient,
    replaceSessionRuntimeNotice,
    replaceLiveChatSnapshotState,
    updateLiveChatSnapshot,
    validatePlatformAccountsForClient,
    refreshSessions,
    reportError,
    reportUnasked
  ])

  const loadScene = useCallback(
    async (
      config: Pick<CaptureConfig, 'sources' | 'layout' | 'video'>,
      requestedSources = config.sources
    ) => {
      if (!client || wsStatus !== 'connected') {
        return
      }

      const requestedSceneId = activeSavedSceneIdRef.current
      const requestedIntentId = layoutIntentIdRef.current
      const params: SceneConfigParams = {
        ...config,
        background: activeSceneBackground
      }
      const status = await client.request<SceneCommitStatus>(
        'scene.load_from_capture_config',
        params
      )
      applyCommittedScene(status)
      // A reload can finish after a key puts another scene on stream. Its
      // old source is not a screen pick made in that new scene (D2, D11).
      if (
        activeSavedSceneIdRef.current !== requestedSceneId ||
        layoutIntentIdRef.current !== requestedIntentId
      )
        return
      persistWorkingVisual(
        config.layout,
        requestedSources,
        status.scene.background ?? null,
        requestedSceneId
      )
    },
    [activeSceneBackground, applyCommittedScene, client, wsStatus, persistWorkingVisual]
  )

  const reloadSceneFromCaptureConfig = useCallback(async () => {
    const config = {
      sources: captureConfig.sources,
      layout: captureConfig.layout,
      video: captureConfig.video
    }
    await loadScene(
      runtimeInfo?.previewSmokeMode ? smokePreviewCompositorCaptureConfig(config) : config,
      config.sources
    )
  }, [
    captureConfig.layout,
    captureConfig.sources,
    captureConfig.video,
    loadScene,
    runtimeInfo?.previewSmokeMode
  ])

  const patchLayout = useCallback((patch: Partial<LayoutSettings>) => {
    setCaptureConfig((current) => ({ ...current, layout: { ...current.layout, ...patch } }))
  }, [])

  // Persist committed transforms back into the layout so a scene rebuilt from
  // capture config (or the next launch) re-derives them. Freeform writes the
  // whole per-source override map; preset mode keeps the legacy camera-only
  // custom transform (position + free-resize size).
  const syncSourceTransformsToLayout = useCallback(
    (nextScene: Scene, changedSourceId?: string) => {
      if (captureConfigRef.current.layout.arrangementMode === 'freeform') {
        const sourceTransformOverrides: Record<string, SourceTransformOverride> = {}
        for (const source of nextScene.sources) {
          sourceTransformOverrides[source.id] = sourceOverrideOf(source)
        }
        const layout = { ...captureConfigRef.current.layout, sourceTransformOverrides }
        patchLayout({ sourceTransformOverrides })
        persistWorkingVisual(
          layout,
          captureConfigRef.current.sources,
          workingBackgroundRef.current,
          activeSavedSceneIdRef.current
        )
        // Plan 249 S12: a Freeform drag, nudge or reset reaches the room scene.
        captureConfigRef.current = { ...captureConfigRef.current, layout }
        requestRoomSceneResendRef.current()
        return
      }

      const camera = nextScene.sources.find((source) => source.kind === 'camera')
      if (!camera || (changedSourceId !== undefined && camera.id !== changedSourceId)) {
        return
      }

      const transformPatch = {
        cameraTransformMode: 'custom' as const,
        cameraTransform: {
          x: camera.transform.x,
          y: camera.transform.y,
          width: camera.transform.width,
          height: camera.transform.height
        }
      }
      patchLayout(transformPatch)
      const layout = { ...captureConfigRef.current.layout, ...transformPatch }
      persistWorkingVisual(
        layout,
        captureConfigRef.current.sources,
        workingBackgroundRef.current,
        activeSavedSceneIdRef.current
      )
      captureConfigRef.current = { ...captureConfigRef.current, layout }
      requestRoomSceneResendRef.current()
    },
    [patchLayout, persistWorkingVisual]
  )

  const refreshBackend = useCallback(
    (options?: { fresh?: boolean }): Promise<void> =>
      focusRefreshCoordinatorRef.current[options?.fresh ? 'runFresh' : 'run'](
        async (generationIsCurrent) => {
          await window.videorc?.recheckPermissionGrants?.()
          await refreshMediaAccess()
          const activeClient = clientRef.current
          // Multiple focus listeners intentionally share this one coordinator.
          // During backend replacement, the connection generation invalidates
          // this work before any response can commit into the new client state.
          if (!activeClient || wsStatusRef.current !== 'connected' || !generationIsCurrent()) {
            return
          }

          const refreshIsCurrent = (): boolean =>
            generationIsCurrent() && clientRef.current === activeClient
          const sessionListRefreshRequests = sessionListRefreshRequestRef.current
          const finalizationCheckpoint = finalizationJournalRef.current.checkpoint()
          const sessionListRequestToken = sessionListRefreshRequests.begin('first-page')
          sessionListGenerationRef.current += 1
          sessionListMoreSingleFlightRef.current.invalidate('next-page')
          setSessionsLoadingMore(false)
          let accountFailure: { error: unknown } | null = null
          const deviceRead = ++deviceListReadsRef.current.issued
          const screenListRevision = screenListEventRevision.current
          const activeScreenRevision = activeScreenEventRevision.current
          // Plan 195 S4: the takeover read rides the liveControl lane, which a
          // slow Record start or a long poster can hold past its queue age. It
          // is background work: it commits on its own and a failure never
          // fails this refresh or toasts ("Videorc hit a problem").
          const activeScreenRead = activeClient.request<StreamScreen | null>('screens.active').then(
            (nextActiveScreen) => {
              if (refreshIsCurrent() && activeScreenEventRevision.current === activeScreenRevision)
                commitActiveScreen(nextActiveScreen)
            },
            (error: unknown) => {
              if (refreshIsCurrent())
                console.warn('[takeover] reading the active takeover failed:', error)
            }
          )
          try {
            setLastError(null)
            const [
              nextHealth,
              ,
              nextDevices,
              nextSessions,
              nextSessionStorage,
              nextDiagnostics,
              nextScreens,
              nextPlatformAccounts,
              nextOauthProviderCredentials,
              nextPlatformAccountValidations,
              nextStreamMetadataDraft,
              nextNoiseCleanupJobs
            ] = await Promise.all([
              activeClient.request<BackendHealth>('health.ping'),
              refreshEntitlementsForClient(activeClient),
              activeClient.request<DeviceList>('devices.list'),
              activeClient.requestTyped('sessions.list', { limit: SESSION_LIST_PAGE_LIMIT }),
              activeClient.request<SessionStorageTotals>('sessions.storage'),
              activeClient.request<DiagnosticStats>('diagnostics.stats'),
              activeClient.request<StreamScreen[]>('screens.list'),
              activeClient.request<PlatformAccount[]>('platformAccounts.list'),
              activeClient.request<OAuthProviderCredentialStatus[]>(
                'platformAccounts.oauth.providerCredentials'
              ),
              activeClient.request<PlatformAccountValidation[]>('platformAccounts.validate'),
              activeClient.request<StreamMetadataDraft>('streamTargets.metadata.get'),
              activeClient.requestTyped('noiseCleanup.list', undefined)
            ])
            if (!refreshIsCurrent()) {
              return
            }
            // Fetch identity after the maintenance batch and through the same
            // Main-owned refresh path as the provider-focus listener. An early
            // account.get snapshot must not land after a newer provider refresh.
            // Identity is best-effort: a failure keeps the current snapshot and
            // must never discard the devices, sessions and accounts fetched
            // above (a live Sources Refresh did nothing but toast, plan 073).
            try {
              const accountCommit = await refreshAccountSnapshotForClient(activeClient)
              if (accountCommit) {
                await refreshAiReadinessForClient(activeClient, accountCommit.snapshot, () =>
                  Boolean(refreshIsCurrent() && accountCommit.isCurrent())
                )
              }
            } catch (error) {
              accountFailure = { error }
            }
            if (!refreshIsCurrent()) {
              return
            }
            const nextStreamMetadataValidation =
              await activeClient.request<StreamMetadataValidation>(
                'streamTargets.metadata.validate',
                nextStreamMetadataDraft
              )
            if (!refreshIsCurrent()) {
              return
            }
            setHealth(nextHealth)
            if (deviceRead > deviceListReadsRef.current.committed) {
              deviceListReadsRef.current.committed = deviceRead
              setDeviceList(nextDevices)
            }
            if (sessionListRefreshRequests.isCurrent('first-page', sessionListRequestToken)) {
              sessionListGenerationRef.current += 1
              setSessions(
                finalizationJournalRef.current.reconcile(nextSessions.items, finalizationCheckpoint)
              )
              setSessionsNextCursor(nextSessions.nextCursor ?? null)
              setSessionStorageTotals(nextSessionStorage)
            }
            setDiagnosticStats(nextDiagnostics)
            if (screenListEventRevision.current === screenListRevision) setScreens(nextScreens)
            setPlatformAccounts(nextPlatformAccounts)
            setOauthProviderCredentials(nextOauthProviderCredentials)
            setPlatformAccountValidations(nextPlatformAccountValidations)
            setStreamMetadataDraft(nextStreamMetadataDraft)
            setStreamMetadataValidation(nextStreamMetadataValidation)
            setNoiseCleanupJobs((current) =>
              nextNoiseCleanupJobs.reduce((jobs, job) => upsertNoiseCleanupJob(jobs, job), current)
            )
            if (accountFailure) {
              reportError(accountFailure.error)
            }
          } catch (error) {
            if (refreshIsCurrent()) {
              reportError(error)
            }
          } finally {
            sessionListRefreshRequests.finish('first-page', sessionListRequestToken)
          }
          await activeScreenRead
        }
      ),
    [
      commitActiveScreen,
      refreshAccountSnapshotForClient,
      refreshAiReadinessForClient,
      refreshEntitlementsForClient,
      refreshMediaAccess,
      setDeviceList,
      reportError
    ]
  )

  // Sources' Refresh (plan 174 C-32): a full refresh ran 13 requests, and any
  // unrelated failure (accounts, sessions) left the device list stale.
  const refreshDevices = useCallback(
    (): Promise<void> =>
      deviceRefreshCoordinatorRef.current.runFresh(async (generationIsCurrent) => {
        await refreshMediaAccess()
        const activeClient = clientRef.current
        if (!activeClient || wsStatusRef.current !== 'connected' || !generationIsCurrent()) {
          return
        }
        const deviceRead = ++deviceListReadsRef.current.issued
        try {
          const nextDevices = await activeClient.request<DeviceList>('devices.list')
          if (
            generationIsCurrent() &&
            clientRef.current === activeClient &&
            deviceRead > deviceListReadsRef.current.committed
          ) {
            deviceListReadsRef.current.committed = deviceRead
            setDeviceList(nextDevices)
          }
        } catch (error) {
          if (generationIsCurrent() && clientRef.current === activeClient) {
            reportError(error, { action: 'refresh', object: 'the device list' })
          }
        }
      }),
    [refreshMediaAccess, reportError, setDeviceList]
  )

  // Purchases and token expiry must not remain stale. App ready (first connect)
  // covers a cold launch, focus covers return from the Premium browser, and
  // the bounded signed-in timer covers an app left open.
  const accountReadyRefreshRef = useRef<AccountReadyRefreshState>(
    INITIAL_ACCOUNT_READY_REFRESH_STATE
  )
  useEffect(() => {
    if (!client || wsStatus !== 'connected') {
      accountReadyRefreshRef.current = reduceAccountReadyRefresh(accountReadyRefreshRef.current, {
        type: 'disconnected'
      }).state
      return
    }
    // The identity snapshot was otherwise frozen at the last interactive
    // sign-in — account.refresh existed backend-side but was never wired,
    // so a web-side avatar/name change never reached the app (owner
    // report, 2026-08-19). Failures keep the current snapshot.
    const refreshAccountSnapshot = (): void => {
      void refreshAccountSnapshotForClient(client)
        .then(async (commit) => {
          if (!commit) return
          await refreshAiReadinessForClient(client, commit.snapshot, commit.isCurrent)
        })
        .catch(() => {
          // Keep the last committed identity on provider/network failure.
        })
    }
    const refreshOnFocus = (): void => {
      void refreshEntitlementsForClient(client).catch(() => {
        // Preserve the current fail-closed snapshot on transport failure.
      })
      // Plan 243 D10: and a show live from another device, unless this
      // computer is live (the chunk asks at most once per 10 s).
      if (!sessionIsLive(recordingRef.current)) {
        void loadCloudNotices().then((n) => n.checkCloudShow(client))
      }
      if (account?.status === 'signed-in') {
        refreshAccountSnapshot()
      }
    }
    // Cold launch: account.get returns the persisted snapshot, which for a
    // Google-linked account may predate the avatar the web now serves. One
    // refresh per connection, so the snapshot it sets does not re-trigger it.
    const onReady = reduceAccountReadyRefresh(accountReadyRefreshRef.current, {
      type: 'connected',
      client,
      signedIn: account?.status === 'signed-in'
    })
    accountReadyRefreshRef.current = onReady.state
    if (onReady.refresh) {
      refreshAccountSnapshot()
    }
    window.addEventListener('focus', refreshOnFocus)
    const timer =
      account?.status === 'signed-in'
        ? window.setInterval(refreshOnFocus, SIGNED_IN_ENTITLEMENT_REFRESH_INTERVAL_MS)
        : null
    return () => {
      window.removeEventListener('focus', refreshOnFocus)
      if (timer !== null) {
        window.clearInterval(timer)
      }
    }
  }, [
    account,
    client,
    refreshAccountSnapshotForClient,
    refreshAiReadinessForClient,
    refreshEntitlementsForClient,
    wsStatus
  ])

  // Plan 170 D12: the Buddy library follows the account when the window is
  // focused, at most once a minute (the Buddy tab also syncs as it opens; the
  // backend syncs at launch and never applies a choice while live). A sync the
  // backend refuses changes nothing; the Buddy tab shows the library's state.
  const buddyLibrarySyncAtRef = useRef(0)
  const buddyLibrarySignedIn = account?.status === 'signed-in'
  useEffect(() => {
    if (!client || wsStatus !== 'connected' || !buddyLibrarySignedIn) return
    const syncOnFocus = (): void => {
      const now = Date.now()
      if (now - buddyLibrarySyncAtRef.current < BUDDY_LIBRARY_FOCUS_SYNC_MS) return
      buddyLibrarySyncAtRef.current = now
      void client.requestTyped('cohost.library.sync', { reason: 'focus' }).catch(() => undefined)
    }
    window.addEventListener('focus', syncOnFocus)
    return () => window.removeEventListener('focus', syncOnFocus)
  }, [client, buddyLibrarySignedIn, wsStatus])

  // Main defers account maintenance while capture is active. When the session
  // goes idle, replay exactly one deferred refresh so a purchase or avatar
  // change made mid-stream lands now instead of at the next focus or timer.
  const captureActive = isActiveRecordingState(recording.state)
  const accountSignedIn = account?.status === 'signed-in'
  useEffect(() => {
    if (captureActive || !accountSignedIn || !client || wsStatus !== 'connected') return
    if (!accountRefreshDeferredRef.current) return
    const timer = window.setTimeout(() => {
      if (!accountRefreshDeferredRef.current) return
      accountRefreshDeferredRef.current = false
      void refreshAccountSnapshotForClient(client)
        .then(async (commit) => {
          if (!commit) return
          await refreshAiReadinessForClient(client, commit.snapshot, commit.isCurrent)
        })
        .catch(() => {
          // Keep the last committed identity on provider/network failure.
        })
    }, ACCOUNT_REFRESH_IDLE_REPLAY_DELAY_MS)
    return () => window.clearTimeout(timer)
  }, [
    accountSignedIn,
    captureActive,
    client,
    refreshAccountSnapshotForClient,
    refreshAiReadinessForClient,
    wsStatus
  ])

  // Real OS camera/mic access status (Electron getMediaAccessStatus, over IPC —
  // independent of the backend socket). Refresh on mount and whenever the window
  // regains focus, since grants flip in the OS Settings while we're backgrounded.
  useEffect(() => {
    const refresh = (): void => {
      void (async () => {
        await window.videorc?.recheckPermissionGrants?.()
        await refreshMediaAccess()
      })()
    }
    void refreshMediaAccess()
    window.addEventListener('focus', refresh)
    return () => {
      window.removeEventListener('focus', refresh)
    }
  }, [refreshMediaAccess])

  // Plan 212: a performance check's sessions never reach `recording`, and the
  // backend refuses an idle reload while one runs. The hold covers the run
  // request; the completed event clears both and re-arms the held reload.
  const performanceCheckRunning = performanceCheck?.running === true
  useEffect(() => {
    const checkRunning = (): boolean => performanceCheckHoldRef.current || performanceCheckRunning
    if (
      !client ||
      !shouldReloadSceneFromCaptureConfig({
        connected: wsStatus === 'connected',
        sceneEditMode,
        recordingState: recording.state,
        startRequestPending,
        stopRequestPending,
        performanceCheckRunning: checkRunning()
      })
    ) {
      return
    }
    if (skipNextConfigSceneReloadRef.current) {
      skipNextConfigSceneReloadRef.current = false
      return
    }

    const timer = window.setTimeout(() => {
      if (
        !shouldReloadSceneFromCaptureConfig({
          connected: wsStatusRef.current === 'connected',
          sceneEditMode,
          recordingState: recordingRef.current.state,
          startRequestPending,
          stopRequestPending,
          performanceCheckRunning: checkRunning()
        })
      ) {
        return
      }
      void reloadSceneFromCaptureConfig().then(
        () => {
          sceneReloadSupersededAttemptsRef.current = 0
        },
        (error: unknown) => {
          // A session took the slot first (a check's hidden session can do so
          // before the guards above see it). Nothing failed: never a toast,
          // and the reload tries again so the scene still follows the config.
          if (isSceneReloadSuperseded(error)) {
            const attempt = sceneReloadSupersededAttemptsRef.current
            sceneReloadSupersededAttemptsRef.current = attempt + 1
            if (sceneReloadRetryTimerRef.current !== null) {
              window.clearTimeout(sceneReloadRetryTimerRef.current)
            }
            sceneReloadRetryTimerRef.current = window.setTimeout(() => {
              sceneReloadRetryTimerRef.current = null
              setSceneReloadRetryTick((tick) => tick + 1)
            }, sceneReloadRetryDelayMs(attempt))
            return
          }
          if (
            shouldReloadSceneFromCaptureConfig({
              connected: wsStatusRef.current === 'connected',
              sceneEditMode,
              recordingState: recordingRef.current.state,
              startRequestPending,
              stopRequestPending,
              performanceCheckRunning: checkRunning()
            })
          ) {
            // The scene follows the saved config on its own: nobody pressed.
            reportUnasked(error)
          }
        }
      )
    }, 250)

    return () => window.clearTimeout(timer)
  }, [
    client,
    performanceCheckRunning,
    recording.state,
    reloadSceneFromCaptureConfig,
    reportUnasked,
    sceneEditMode,
    sceneReloadRetryTick,
    startRequestPending,
    stopRequestPending,
    wsStatus
  ])
  useEffect(
    () => () => {
      if (sceneReloadRetryTimerRef.current !== null) {
        window.clearTimeout(sceneReloadRetryTimerRef.current)
        sceneReloadRetryTimerRef.current = null
      }
    },
    []
  )

  const resetSceneSource = useCallback(
    async (sourceId = selectedSceneSourceId ?? undefined) => {
      if (!client || !sourceId) {
        return
      }

      try {
        const status = await client.request<SceneCommitStatus>('scene.source.transform.reset', {
          sourceId
        })
        applyCommittedScene(status)
        if (captureConfigRef.current.layout.arrangementMode === 'freeform') {
          // Freeform: the reset value becomes the source's override.
          syncSourceTransformsToLayout(status.scene)
        } else if (
          status.scene.sources.find((source) => source.id === sourceId)?.kind === 'camera'
        ) {
          patchLayout({ cameraTransformMode: 'preset', cameraTransform: null })
        }
      } catch (error) {
        reportError(error, { action: 'change', object: 'the scene' })
      }
    },
    [
      applyCommittedScene,
      client,
      patchLayout,
      reportError,
      selectedSceneSourceId,
      syncSourceTransformsToLayout
    ]
  )

  const nudgeSceneSource = useCallback(
    async (sourceId: string, directionX: number, directionY: number, large = false) => {
      if (!client) {
        return
      }

      try {
        const status = await client.request<SceneCommitStatus>('scene.source.nudge', {
          sourceId,
          directionX,
          directionY,
          large
        })
        applyCommittedScene(status)
        syncSourceTransformsToLayout(status.scene, sourceId)
      } catch (error) {
        reportError(error, { action: 'change', object: 'the scene' })
      }
    },
    [applyCommittedScene, client, reportError, syncSourceTransformsToLayout]
  )

  // Precision edits return the authoritative status so a stage draft can stay
  // visible until React has applied this exact commit. BackendClient rejects
  // disconnects/timeouts; failures must never masquerade as acknowledgement.
  const setSceneSourceTransform = useCallback(
    async (sourceId: string, patch: SceneTransformPatch): Promise<TransformCommitResult> => {
      const requestedScene = transformSceneRef.current
      const requestedLayoutIntentId = layoutIntentIdRef.current
      const identity = transformSourceIdentity(requestedScene)
      const layoutIntent = transformLayoutIntent({ ...captureConfigRef.current.layout })
      const captureIdentity = JSON.stringify({
        sources: captureConfigRef.current.sources,
        video: captureConfigRef.current.video
      })
      setSceneTransformPending(true)
      try {
        return await commitSceneTransform({
          sourceId,
          patch,
          request:
            client && requestedScene?.sources.some((source) => source.id === sourceId)
              ? (params) =>
                  client.request<SceneCommitStatus>('scene.source.transform.update', params)
              : null,
          isCurrent: (status) =>
            clientRef.current === client &&
            layoutIntentIdRef.current === requestedLayoutIntentId &&
            transformSourceIdentity(transformSceneRef.current) === identity &&
            status.scene.id === requestedScene?.id &&
            transformLayoutIntent({ ...captureConfigRef.current.layout }) === layoutIntent &&
            JSON.stringify({
              sources: captureConfigRef.current.sources,
              video: captureConfigRef.current.video
            }) === captureIdentity &&
            (nativePreviewCommittedSceneRef.current?.sceneRevision ?? 0) <= status.sceneRevision,
          apply: applyCommittedScene,
          persist: syncSourceTransformsToLayout,
          reportError
        })
      } finally {
        setSceneTransformPending(false)
      }
    },
    [applyCommittedScene, client, reportError, syncSourceTransformsToLayout]
  )

  // Drafts are preview-tick state owned by the stage's channel: no scene
  // bookkeeping here, and a disconnect rejects so the channel can log it.
  const setSceneEditorDraft = useCallback(
    (params: SceneEditorDraftParams): Promise<SceneEditorDraftAck> =>
      client
        ? client.request<SceneEditorDraftAck>('scene.editor.draft.set', params)
        : Promise.reject(offlineError()),
    [client]
  )
  const clearSceneEditorDraft = useCallback(
    (): Promise<SceneEditorDraftAck> =>
      client
        ? client.request<SceneEditorDraftAck>('scene.editor.draft.clear')
        : Promise.reject(offlineError()),
    [client]
  )

  const setSceneSourceVisible = useCallback(
    async (sourceId: string, visible: boolean) => {
      const requestedScene = transformSceneRef.current
      if (!client || !requestedScene?.sources.some((source) => source.id === sourceId)) return
      const requestId = ++sceneVisibilityRequestIdRef.current
      const intentId = layoutIntentIdRef.current
      // The request's own scene.changed echo may arrive before its ACK. Only
      // that source's visibility is allowed to differ; other scene edits retire it.
      const visibilityIdentity = (candidate: Scene | null): string =>
        sceneVisibilityIdentity(candidate, sourceId)
      const identity = visibilityIdentity(requestedScene)
      const layoutIntent = transformLayoutIntent({ ...captureConfigRef.current.layout })
      setSceneVisibilityPending(true)
      try {
        const status = await client.request<SceneCommitStatus>('scene.source.visibility.update', {
          sourceId,
          visible
        })
        if (
          clientRef.current !== client ||
          sceneVisibilityRequestIdRef.current !== requestId ||
          layoutIntentIdRef.current !== intentId ||
          visibilityIdentity(transformSceneRef.current) !== identity ||
          transformLayoutIntent({ ...captureConfigRef.current.layout }) !== layoutIntent ||
          (nativePreviewCommittedSceneRef.current?.sceneRevision ?? 0) > status.sceneRevision
        )
          return
        if (
          !status.applied ||
          visibilityIdentity(status.scene) !== identity ||
          status.scene.sources.find((source) => source.id === sourceId)?.visible !== visible
        ) {
          throw new Error("Source visibility wasn't acknowledged.")
        }
        applyCommittedScene(status)
        const current = captureConfigRef.current
        const sourceVisibility = sourceVisibilityFromScene(
          status.scene,
          current.layout.sourceVisibility
        )
        const layout = { ...current.layout, sourceVisibility }
        captureConfigRef.current = { ...current, layout }
        patchLayout({ sourceVisibility })
        persistWorkingVisual(
          layout,
          current.sources,
          workingBackgroundRef.current,
          activeSavedSceneIdRef.current
        )
        // Plan 249 S12: Show and Hide reach the room scene.
        requestRoomSceneResendRef.current()
      } catch (error) {
        if (
          clientRef.current === client &&
          sceneVisibilityRequestIdRef.current === requestId &&
          layoutIntentIdRef.current === intentId
        )
          reportError(error, { action: 'change', object: 'the scene' })
      } finally {
        if (sceneVisibilityRequestIdRef.current === requestId) setSceneVisibilityPending(false)
      }
    },
    [applyCommittedScene, client, patchLayout, persistWorkingVisual, reportError]
  )

  const rememberLayoutTransactionSnapshot = useCallback((snapshot: LayoutTransactionSnapshot) => {
    const previous = latestLayoutTransactionCommitRef.current
    const latest = latestLayoutTransactionCommit(previous, snapshot)
    latestLayoutTransactionCommitRef.current = latest
    if (latest !== snapshot) return
    // The layout undo (plan 174 S3.9, D15) remembers the committed layout this
    // commit replaced: the last commit's, or before any commit this launch,
    // the layout the renderer started from. A commit that changes no layout
    // field (a background edit, a reconciliation) leaves the slot alone.
    noteLayoutCommitted(
      previous
        ? {
            layout: previous.layout,
            savedSceneId: previous.savedSceneId ?? null,
            origin: previous.origin ?? 'builtin'
          }
        : {
            layout: captureConfigRef.current.layout,
            savedSceneId: activeSavedSceneIdRef.current,
            origin: workingOriginRef.current
          },
      snapshot.layout
    )
  }, [])

  const rememberLayoutCommit = useCallback(
    async (
      status: LayoutTransactionStatus,
      sessionActive: boolean,
      intentId: number
    ): Promise<boolean> => {
      if (!client) {
        return false
      }

      const previewWindowState = await window.videorc?.getPreviewWindowState?.()
      // While the preview is hidden (dialog overlay, minimized, fullscreen,
      // scrolled away) the host benign-skips presents. With no detached preview
      // open, the idle compositor also intentionally has no presentation
      // consumer. In either case, do not wait for a proof that cannot arrive.
      const surfaceCanPresent =
        previewWindowState?.open === true &&
        previewWindowState.visible &&
        previewWindowState.dockHiddenReason == null
      const compositorStatus = sessionActive
        ? await waitForLiveLayoutProof(client, status)
        : idlePreviewLayoutProofRequired({ surfaceCanPresent })
          ? await waitForPreviewLayoutProof(client, status, runtimeInfo?.platform)
          : status.compositorStatus
      if (layoutIntentIdRef.current !== intentId || status.intentId !== intentId) {
        return false
      }
      if (nativePreviewSurfaceEnabled && surfaceCanPresent) {
        noteSceneSwitchPhase(intentId, { phase: 'presenting' })
        const proofOwner = nativePreviewSceneProofPresentationOwner({
          mainPumpActive: mainPumpActiveRef.current,
          statusReaderAvailable: Boolean(window.videorc?.getNativePreviewSurfaceStatus),
          rendererUpdaterAvailable: Boolean(window.videorc?.updateNativePreviewSurfaceCompositor)
        })
        const surfaceStatus =
          proofOwner === 'main-pump'
            ? await waitForNativePreviewSurfaceSceneRevision(
                status.sceneRevision,
                runtimeInfo?.platform ?? 'darwin'
              )
            : proofOwner === 'renderer-fallback' &&
                window.videorc?.updateNativePreviewSurfaceCompositor
              ? await window.videorc.updateNativePreviewSurfaceCompositor(compositorStatus)
              : null
        if (!surfaceStatus) {
          throw new NativePreviewPresentationProofError(
            `The preview couldn't confirm it shows scene version ${status.sceneRevision}.`
          )
        }
        applyPreviewSurfaceStatus(surfaceStatus)
        if (
          surfaceStatus.nativePreviewHostKind !== 'proof-surface' &&
          !nativePreviewStatusProvesSceneRevision(
            surfaceStatus,
            status.sceneRevision,
            runtimeInfo?.platform ?? 'darwin'
          )
        ) {
          throw new NativePreviewPresentationProofError(
            `The preview didn't show scene version ${status.sceneRevision}.`
          )
        }
      }
      if (layoutIntentIdRef.current !== intentId || status.intentId !== intentId) {
        return false
      }
      if (typeof compositorStatus.sceneRevision === 'number') {
        nativePreviewCommittedSceneRef.current = {
          sceneId: status.scene.id,
          sceneRevision: compositorStatus.sceneRevision,
          compositorStatus
        }
      }
      return true
    },
    [
      applyPreviewSurfaceStatus,
      client,
      nativePreviewSurfaceEnabled,
      noteSceneSwitchPhase,
      runtimeInfo?.platform
    ]
  )

  const applyLayoutTransactionState = useCallback(
    (snapshot: LayoutTransactionSnapshot) => {
      applyScene(snapshot.scene)
      latestRequestedLayoutRef.current = snapshot.layout.layoutPreset
      const background = snapshot.scene.background ?? null
      workingBackgroundRef.current = background
      setWorkingBackground(background)
      const registry = backgroundRegistryRef.current
      const activeSlotId =
        background && !background.live
          ? (registry.slots.find(
              (slot) =>
                slot.assetId === background.assetId &&
                slot.status === 'ready' &&
                // The backend's scene writes its keys in another order.
                sameSceneBackground(
                  effectiveSceneBackground({ ...registry, activeSlotId: slot.id }),
                  background
                )
            )?.id ?? null)
          : null
      // Plan 190: a committed live background is the registry's truth; a
      // picture or none takes the live one off.
      const nextRegistry = background?.live
        ? registryForCommittedLiveBackground(registry, background)
        : registry.activeSlotId === activeSlotId && !registry.live.activeId
          ? registry
          : { ...registry, activeSlotId, live: { ...registry.live, activeId: null } }
      if (nextRegistry !== registry) {
        libraryBackgroundFingerprintRef.current = JSON.stringify(
          snapshotBackground(effectiveSceneBackground(nextRegistry))
        )
        setBackgroundRegistry(nextRegistry)
      }
      setWorkingOrigin(snapshot.origin ?? 'builtin')
      // A scene going on stream is not an edit of it (D3): its commit saves
      // nothing, even when it was already on (a repaired apply).
      if (snapshot.sceneSwitch)
        persistedWorkingRef.current = { sceneId: null, key: '', shows: null }
      // A scene is always on stream (plan 231 D2): a commit that names none keeps it.
      const named = snapshot.savedSceneId ?? activeSavedSceneIdRef.current
      // D16: a scene the library no longer has is never named on stream. The
      // scene on stream stays (the first one, if that went too) and goes on
      // again, so the stream shows a scene the list has.
      const gone = named !== null && storedScene(named) === undefined
      const savedId = gone
        ? (storedScene(activeSavedSceneIdRef.current)?.id ?? storedScenes()[0]?.id ?? null)
        : named
      activeSavedSceneIdRef.current = savedId
      setActiveSavedSceneId(savedId)
      if (gone && savedId) {
        console.warn(`[scenes] committed scene ${named} is gone; putting ${savedId} back on`)
        const restore = savedId
        queueMicrotask(() => void applySavedSceneResultRef.current(restore))
      }
      skipNextConfigSceneReloadRef.current = true
      const committed = (current: CaptureConfig): CaptureConfig => {
        // Orientation and canvas are one committed program state. Derive the
        // patch for backend-truth recovery when the response carrying the
        // original patch was lost; ordinary successful transactions carry it.
        const recoveredOrientationPatch = verticalOrientationVideoPatch(
          current.layout.layoutPreset,
          snapshot.layout.layoutPreset,
          current.video,
          current.verticalRestoreVideo
        )
        const captureConfigPatch =
          snapshot.captureConfigPatch ??
          (recoveredOrientationPatch
            ? {
                video: recoveredOrientationPatch.video,
                verticalRestoreVideo: recoveredOrientationPatch.verticalRestoreVideo
              }
            : undefined)
        // The committed preset becomes its mode's remembered scene — the
        // orientation toggle re-enters each mode where the user left it.
        const next = {
          ...current,
          ...captureConfigPatch,
          sources: snapshot.sources ?? current.sources,
          ...layoutPresetMemoryPatch(snapshot.layout.layoutPreset),
          layout: snapshot.layout,
          // A scene going on stream brings its own framing; an edit is remembered.
          layoutFramingMemory: snapshot.sceneSwitch
            ? current.layoutFramingMemory
            : rememberLayoutFraming(current.layoutFramingMemory, snapshot.layout)
        }
        return next
      }
      // The ref takes the commit now, not at the render the update below
      // waits for: the Clips ring re-arms and the next edit builds on it
      // before a busy renderer has rendered (a ring start sent the layout
      // before Freeform, and the camera left the scene).
      captureConfigRef.current = committed(captureConfigRef.current)
      setCaptureConfig((current) => {
        const next = committed(current)
        workingAppRef.current = snapshot.sceneApp
        captureConfigRef.current = next
        persistWorkingVisual(next.layout, next.sources, background, savedId)
        return next
      })
    },
    [
      applyScene,
      persistWorkingVisual,
      setBackgroundRegistry,
      setWorkingOrigin,
      storedScene,
      storedScenes
    ]
  )

  /**
   * A native scene commit while a room holds the camera: idle, then the same
   * working-state update a native transaction makes. The plan and the commit
   * live in the room scene adapter's lazy chunk (`lib/room-idle-commit.ts`).
   */
  const commitSceneIdle = useCallback(
    async (
      plan: (adapter: RoomIdleCommit, state: IdleCommitState) => IdleCommit
    ): Promise<boolean> => {
      const client = clientRef.current
      if (!client) return false
      const state = {
        config: captureConfigRef.current,
        background: workingBackgroundRef.current,
        app: workingAppRef.current,
        origin: workingOriginRef.current
      }
      try {
        const adapter = await import('@/lib/cloud-scene-adapter')
        // Plan 258: a room's idle commit is an output boundary too, so the
        // selected camera's look and background go with it, as on a native
        // switch.
        const snapshot = await adapter.commitSceneIdle(
          client,
          adapter.idleCommitOutput(
            plan(adapter, state),
            settingsRef.current,
            deviceListRef.current.devices
          )
        )
        applyCommittedScene(snapshot)
        applyLayoutTransactionState(snapshot)
        return true
      } catch (error) {
        reportError(error, { action: 'switch', object: 'the scene' })
        return false
      }
    },
    [applyCommittedScene, applyLayoutTransactionState, reportError]
  )

  const readLayoutTransactionBackendTruth = useCallback(async () => {
    if (!client) {
      return null
    }

    // The first `scene.get` is an ordering barrier for accepted overlapping layout
    // commands. The second proves the same scene contents surrounded the compositor
    // status read, since layout commits reuse the same scene id.
    const sceneBefore = await client.requestTyped('scene.get')
    const compositorStatus = await client.requestTyped('compositor.status')
    const sceneAfter = await client.requestTyped('scene.get')
    if (
      typeof compositorStatus.sceneRevision !== 'number' ||
      !compositorStatus.sceneLayout ||
      !layoutTransactionBackendSnapshotIsStable({
        sceneBefore,
        compositorSceneId: compositorStatus.sceneId,
        sceneAfter
      })
    ) {
      return null
    }

    // Plan 212 S2: the packaged app never adopts a test-pattern source.
    const sources = layoutTransactionSourcesFromScene(
      captureConfigRef.current.sources,
      sceneAfter.sources,
      { packaged: !import.meta.env.DEV }
    )
    const visual = normalizeSceneVisual({
      layout: compositorStatus.sceneLayout,
      sources: visualSources({ ...sources, app: workingAppRef.current }),
      background: snapshotBackground(sceneAfter.background)
    })
    const matchesWorking = sameSceneVisual(visual, confirmedVisualRef.current)
    return {
      sources,
      sceneApp: matchesWorking ? workingAppRef.current : undefined,
      // The scene on stream stays (plan 231 D2). A recovered look that is not
      // the working one is no edit of it, so it is not saved into the scene.
      savedSceneId: activeSavedSceneIdRef.current,
      ...(matchesWorking ? {} : { sceneSwitch: true }),
      origin: matchesWorking ? workingOriginRef.current : ('saved' as const),
      sceneRevision: compositorStatus.sceneRevision,
      scene: sceneAfter,
      layout: compositorStatus.sceneLayout,
      compositorStatus
    } satisfies LayoutTransactionSnapshot
  }, [client])

  /**
   * Send the vertical simulcast leg of a RUNNING dual-orientation session:
   * `scene`'s 9:16 layout over the program `config` (its sources, and the
   * camera's look, which `captureConfig` carries), built exactly like the
   * session-start leg (plan 231 D4).
   * It is an explicit leg request: the backend commits it to the leg only (no
   * layout intent, the horizontal program is untouched) and refuses it,
   * never redirects it, when no leg is running. Synchronous on purpose:
   * requests go out in call order, so the latest derivation is the one the
   * leg ends on. `skipIfUnchanged` skips a request equal to the last one sent.
   */
  const lastSimulcastLegKeyRef = useRef<string | null>(null)
  const sendSimulcastLeg = useCallback(
    (config: CaptureConfig, scene: SimulcastScene | undefined, skipIfUnchanged = false): void => {
      if (
        !client ||
        wsStatus !== 'connected' ||
        !isActiveRecordingState(recordingRef.current.state)
      ) {
        return
      }
      const request = simulcastLegLiveRequest(config, scene)
      if (!request) {
        return
      }
      const key = JSON.stringify(request)
      if (skipIfUnchanged && key === lastSimulcastLegKeyRef.current) {
        return
      }
      lastSimulcastLegKeyRef.current = key
      client
        .requestTyped('scene.layout.apply_live', {
          ...request,
          // Echoed back, never registered: the leg must not supersede a
          // horizontal intent that is still in flight.
          intentId: Math.max(1, layoutIntentIdRef.current)
        })
        .catch((error: unknown) => {
          // A request that raced Stop is refused by design; only a failure
          // while the session is still running is news. A client the window
          // let go rejects what it still had in flight: that is teardown.
          if (!client.isClosed && isActiveRecordingState(recordingRef.current.state)) {
            reportError(error)
          }
        })
    },
    [client, reportError, wsStatus]
  )
  // An edit of the scene on stream's 9:16 layout from a 16:9 studio (the
  // Vertical stream panel) is no commit of the program: it goes live on the
  // vertical stream from here. Any other write of that scene derives the
  // leg already sent, which is never sent twice.
  useEffect(() => {
    const config = captureConfigRef.current
    // A leg that would show a capture the scene doesn't own waits for the
    // scene to go on again with its own screen (below), which sends it.
    if (sceneOnStream && legBorrowsScreen(sceneOnStream, config, workingAppRef.current)) return
    sendSimulcastLeg(config, sceneOnStream ?? undefined, true)
  }, [sceneOnStream, sendSimulcastLeg])
  // Plan 231 D18: the vertical leg starts drawing a screen for the scene on
  // stream (its 9:16 layout edited, a vertical stream armed) while the
  // capture is one an earlier scene left: the scene goes on again with its
  // own screen. Asked once per scene, screen and 9:16 layout, so a refusal
  // ("Figma isn't open") is said once.
  const verticalLegArmed = simulcastArmed(captureConfig)
  const ownScreenAskedRef = useRef<string | null>(null)
  useEffect(() => {
    if (!sceneOnStream || wsStatus !== 'connected' || layoutIntentAwaitingProofRef.current !== null)
      return
    if (!legBorrowsScreen(sceneOnStream, captureConfigRef.current, workingAppRef.current)) return
    const ask = `${sceneOnStream.id}|${JSON.stringify(sceneOnStream.shows)}|${sceneOnStream.layouts.vertical.layoutPreset}`
    if (ownScreenAskedRef.current === ask) return
    ownScreenAskedRef.current = ask
    void applySavedSceneResultRef.current(sceneOnStream.id)
  }, [sceneOnStream, verticalLegArmed, captureConfig.sources, captureConfig.layout, wsStatus])

  const requestLayoutTransaction = useCallback(
    (
      layout: LayoutSettings,
      options?: {
        pendingIndicator?: boolean
        cameraLookOnly?: boolean
        videoOverride?: VideoSettings
        captureConfigPatch?: Pick<CaptureConfig, 'video' | 'verticalRestoreVideo'>
        sceneApp?: SceneApp
        sourcesOverride?: SourceSelection
        backgroundOverride?: Scene['background'] | null
        strictSources?: boolean
        savedSceneId?: string | null
        origin?: 'builtin' | 'saved'
        sceneSwitch?: boolean
        /** The name the streamer clicked (a saved scene's); a layout's label by default. */
        targetName?: string
        /** Called once the transaction is over: refused, failed, superseded or landed. */
        onSettled?: () => void
      }
    ): Promise<boolean> => {
      // The ring's start is in flight with the scene as it was: this change
      // runs once it answers, as a change to the session it started, so the
      // start's scene commit never lands over it.
      const replayStart = replayStartPromiseRef.current
      if (replayStart) {
        return replayStart.then(() => requestLayoutTransactionRef.current(layout, options))
      }
      // A Record or Go Live start holds the scene as it was: the same.
      const sessionStart = sessionStartScenePromiseRef.current
      if (sessionStart) {
        return sessionStart.then(() => requestLayoutTransactionRef.current(layout, options))
      }
      const crossesOrientation =
        layoutPresetOrientation(layout.layoutPreset) !==
        layoutPresetOrientation(captureConfigRef.current.layout.layoutPreset)
      if (crossesOrientation && sessionIsReplayOnly(recordingRef.current)) {
        // Plan 181: the default ring is no reason to keep the canvas. It
        // stops here, the transaction runs as idle, and the reconcile re-arms
        // it in the new orientation once the layout has landed.
        replayReconcileHoldRef.current = true
        return stopReplayBufferRef
          .current()
          .then(() => waitForRecordingIdle(recordingRef, 5_000))
          .then(() => requestLayoutTransactionRef.current(layout, options))
          .finally(() => {
            replayReconcileHoldRef.current = false
            scheduleReplayReconcileRef.current()
            options?.onSettled?.()
          })
      }
      const sessionActive = isActiveRecordingState(recordingRef.current.state)
      if (sessionActive && crossesOrientation) {
        toast.warning('Stop the recording or stream before switching orientation', {
          id: 'scene-orientation-lock'
        })
        options?.onSettled?.()
        return Promise.resolve(false)
      }
      if (!client || wsStatus !== 'connected') {
        toast.warning('Videorc is reconnecting', {
          id: OFFLINE_TOAST_ID,
          description: "The scene didn't change. Try again in a moment."
        })
        options?.onSettled?.()
        return Promise.resolve(false)
      }
      // Live test 3 (2026-11-20): a background picked in Assets while a room
      // was open never changed. The room holds the camera (plan 224 D6), so
      // this transaction waited 15 s for it and failed, and the background
      // the room camera is keyed onto never moved. In a room every native
      // change commits idle and then goes to the room: the working
      // background reaches the room camera, the rest the scene on its program.
      if (roomHoldsTheCamera(cloudStatusRef.current?.room))
        return commitSceneIdle((adapter, state) =>
          adapter.roomTransactionCommit(state, layout, options)
        ).then((committed) => {
          if (committed) requestRoomSceneResendRef.current()
          options?.onSettled?.()
          return committed
        })

      if (layoutShortcutTimerRef.current) {
        clearTimeout(layoutShortcutTimerRef.current)
        layoutShortcutTimerRef.current = null
        sceneShortcutRequestedRef.current = null
      }
      latestRequestedLayoutRef.current = layout.layoutPreset
      const intentId = Math.max(layoutIntentIdRef.current + 1, Date.now())
      layoutIntentIdRef.current = intentId
      layoutIntentAwaitingProofRef.current = intentId
      setVisualTransactionPending(true)
      setSavedScenePendingId(options?.savedSceneId ?? null)
      // Background-only commits keep the same preset; flashing the layout
      // controls into their pending mark for them reads as an unrelated change.
      if (options?.pendingIndicator !== false) {
        setLayoutSwitchPending(layoutSwitchTarget(layout))
        const target =
          options?.targetName ??
          (layout.arrangementMode === 'freeform'
            ? 'Freeform'
            : layoutPresetLabel(layout.layoutPreset))
        setSceneSwitchProgress((previous) =>
          startSceneSwitchProgress(previous, { intentId, target, nowMs: Date.now() })
        )
      }

      let commitReceiptSettled = false
      let resolveCommitReceipt: (committed: boolean) => void = () => undefined
      const commitReceipt = new Promise<boolean>((resolve) => {
        resolveCommitReceipt = resolve
      })
      const settleCommitReceipt = (committed: boolean): void => {
        if (commitReceiptSettled) return
        commitReceiptSettled = true
        resolveCommitReceipt(committed)
      }

      void (async () => {
        let requestedSceneEvidence: LayoutTransactionSceneEvidence | null = null
        let sceneRevisionBeforeRequest: number | undefined
        let sceneRequestDispatched = false
        try {
          const requestedConfig = captureConfigRef.current
          const requestedSources =
            options?.sourcesOverride ??
            reconcileSourceSelectionForLayoutTransaction(
              requestedConfig.sources,
              deviceListRef.current.devices,
              // Plan 213 D6: a stand-in never gives way mid-session without a
              // click, not even on a scene switch.
              {
                holdStandIns: sessionOwnsTransport(recordingRef.current),
                disconnectedCameraId:
                  previewCameraStatusRef.current.state === 'disconnected'
                    ? previewCameraStatusRef.current.cameraId
                    : undefined,
                withholdDeviceDefaults: withholdDeviceDefaultsRef.current
              }
            )
          layout = cameraOutputLayout(
            layout,
            requestedSources.cameraId,
            withCameraAliasesResolved(settingsRef.current, deviceListRef.current.devices),
            deviceListRef.current.devices,
            requestedSources.cameraName
          )
          const requestedBackground =
            options && 'backgroundOverride' in options
              ? (options.backgroundOverride ?? undefined)
              : (workingBackgroundRef.current ?? undefined)
          // Plan 210 S3: the strict check judges the device list the Studio
          // holds (one fresh list only for a source missing from it) and runs
          // beside the other round trips a switch needs; a fresh enumeration
          // per switch cost most of the click-to-picture budget.
          const strictPreflight = options?.strictSources
            ? (savedSceneApplyChunk ?? (await loadSavedSceneApply())).runSavedScenePreflight({
                visual: {
                  layout,
                  sources: { ...usingVisualSources(requestedSources), app: undefined },
                  background: snapshotBackground(requestedBackground)
                },
                sceneApp: options.sceneApp,
                devices: deviceListRef.current.devices,
                listDevices: () =>
                  client.request<DeviceList>('devices.list').then((list) => list.devices),
                backgroundExists: requestedBackground
                  ? () =>
                      Promise.resolve(
                        window.videorc?.backgroundAssetExists?.(requestedBackground.assetId)
                      ).then((exists) => exists === true)
                  : null
              })
            : null
          const [protectedOverlayWindowIds, baselineCompositorStatus, preflight] =
            await Promise.all([
              currentProtectedOverlayWindowIds(),
              client.requestTyped('compositor.status').catch(() => null),
              strictPreflight
            ])
          if (preflight?.issues.length) throw new Error(preflight.issues.join(' '))
          if (
            !options?.strictSources &&
            JSON.stringify(requestedSources) !== JSON.stringify(requestedConfig.sources)
          ) {
            recordAutomaticSourceFallbacks(requestedConfig.sources, requestedSources)
            setCaptureConfig((current) =>
              JSON.stringify(current.sources) === JSON.stringify(requestedConfig.sources)
                ? { ...current, sources: requestedSources }
                : current
            )
          }
          const method =
            sessionActive || options?.cameraLookOnly
              ? 'scene.layout.apply_live'
              : 'scene.layout.apply_preview'
          // Plan 231 D4, D18: the screen beyond what the program draws. The
          // running vertical leg of the scene this commit puts or keeps on
          // stream may draw the selected screen: then it is needed (started,
          // or switched to, and kept). Otherwise a program with no screen keeps
          // an existing capture of that same target, and only that one: a
          // capture kept running is never another screen than the selection.
          const programDrawsScreen = layoutShowsScreen(layout)
          const legScene = storedScene(
            options && 'savedSceneId' in options
              ? options.savedSceneId
              : activeSavedSceneIdRef.current
          )
          const selectsScreen =
            requestedSources.captureOff !== true &&
            Boolean(requestedSources.screenId || requestedSources.windowId)
          const verticalLegScreen =
            method === 'scene.layout.apply_live' &&
            sessionActive &&
            !programDrawsScreen &&
            selectsScreen &&
            legScene !== undefined &&
            simulcastArmed({ ...requestedConfig, layout }) &&
            layoutShowsScreen(legScene.layouts.vertical)
          const retainScreen =
            !programDrawsScreen &&
            !verticalLegScreen &&
            requestedSources.captureOff !== true &&
            sameCaptureTarget(requestedSources, requestedConfig.sources) &&
            (previewScreenStatusRef.current.state === 'live' ||
              previewScreenStatusRef.current.state === 'starting')
          const requestedTransaction = {
            intentId,
            sources: requestedSources,
            layout,
            // Orientation and canvas commit to React only after backend proof.
            // Until then the ref intentionally remains on the previous program
            // state, so the transaction carries its target canvas explicitly.
            video: options?.videoOverride ?? requestedConfig.video,
            background: requestedBackground,
            protectedOverlayWindowIds,
            // D18: retain only an existing owner. Explicit Screen picker Off
            // clears the sources and must keep the backend's retirement path.
            ...(verticalLegScreen
              ? { verticalLegScreen: true as const }
              : retainScreen
                ? { retainScreen: true as const }
                : {}),
            // Scene motion (opt-in): the committed layout glides into place
            // (320ms ease) in preview, stream, and recording alike. Absent =
            // instant cut.
            ...(settingsRef.current.animateSceneChanges === true && !options?.cameraLookOnly
              ? { transitionMs: SCENE_TRANSITION_MS }
              : {})
          }
          requestedSceneEvidence = requestedLayoutTransactionScene(requestedTransaction)
          const shownSources = requestedSceneEvidence.sources.filter(
            (source) => source.visible !== false
          )
          noteSceneSwitchPhase(intentId, {
            phase: 'starting',
            showsCamera: shownSources.some((source) => source.kind === 'camera'),
            showsScreen: shownSources.some(
              (source) => source.kind === 'screen' || source.kind === 'window'
            )
          })
          sceneRevisionBeforeRequest =
            typeof baselineCompositorStatus?.sceneRevision === 'number'
              ? baselineCompositorStatus.sceneRevision
              : undefined
          sceneRequestDispatched = true
          const status: LayoutTransactionStatus = await client.requestTyped(
            method,
            requestedTransaction
          )
          const committedSnapshot: LayoutTransactionSnapshot = {
            sceneRevision: status.sceneRevision,
            scene: status.scene,
            layout: status.compositorStatus.sceneLayout ?? layout,
            compositorStatus: status.compositorStatus,
            captureConfigPatch: options?.captureConfigPatch,
            sources: requestedSources,
            sceneApp: options && 'sceneApp' in options ? options.sceneApp : workingAppRef.current,
            savedSceneId:
              options && 'savedSceneId' in options
                ? options.savedSceneId
                : activeSavedSceneIdRef.current,
            origin: options?.origin ?? workingOriginRef.current,
            sceneSwitch: options?.sceneSwitch
          }
          // This is the remote-control acknowledgement edge: the backend has
          // returned an authoritative commit. Presentation proof and React
          // reconciliation continue below, but a bounded deck ack must not
          // consume their additional preview/readback budget.
          settleCommitReceipt(true)
          // Dual-orientation (plan 231 D4): the vertical leg shows the 9:16
          // layout of the scene this commit puts or keeps on stream, over the
          // committed program (its sources, the shared camera settings), so a
          // scene switch cuts both legs to the same scene, each in its own
          // layout. Always from what committed, never by comparing against a
          // pre-commit snapshot that a faster click may already have made
          // stale. Idempotent on the backend.
          const legSceneId = committedSnapshot.savedSceneId ?? activeSavedSceneIdRef.current
          if (sessionActive)
            sendSimulcastLeg(
              {
                ...captureConfigRef.current,
                sources: requestedSources,
                layout: committedSnapshot.layout
              },
              storedScene(legSceneId)
            )
          // Intent freshness and backend commit freshness are separate. A may be
          // superseded by B after A commits; remember A before waiting for proof
          // so a failed B can reconcile the renderer to committed backend truth.
          rememberLayoutTransactionSnapshot(committedSnapshot)
          noteSceneSwitchPhase(intentId, { phase: 'drawing' })
          let proofSucceeded = false
          let proofError: unknown = null
          try {
            proofSucceeded = await rememberLayoutCommit(status, sessionActive, intentId)
          } catch (error) {
            proofError = error
          }
          const disposition = layoutTransactionProofDisposition({
            latestIntentId: layoutIntentIdRef.current,
            committedIntentId: status.intentId,
            proofSucceeded
          })
          if (disposition === 'ignore-stale') {
            return
          }

          // The backend commit is authoritative even if a bounded compositor or
          // native-surface proof misses. Keep React/config in the same committed
          // state, then surface the presentation fault; leaving the old selection
          // visible would create a third, false scene truth.
          applyLayoutTransactionState(committedSnapshot)
          if (sessionActive) {
            // A Vertical stream edit made while this commit waited for proof
            // went out for the scene on stream before it; re-derive once for
            // this commit's scene, if the leg did not end on it.
            sendSimulcastLeg(
              {
                ...captureConfigRef.current,
                sources: requestedSources,
                layout: committedSnapshot.layout
              },
              storedScene(legSceneId),
              true
            )
          }
          if (disposition === 'apply-unproven') {
            const detail =
              proofError instanceof Error ? proofError.message : 'Presentation proof timed out.'
            if (layoutTransactionUnprovenSeverity(proofError) === 'presentation-warning') {
              // The commit and the recording/streaming output proof already
              // passed; only the preview window's presented-revision readback
              // missed. Keep it diagnostic — a destructive error here reads as
              // a session failure while everything the viewer sees is correct.
              console.warn(
                `Layout committed at revision ${status.sceneRevision}; native preview presentation proof was not observed. ${detail}`
              )
              withAppNotifications((app) =>
                app.publishAppNews(
                  'preview-behind',
                  'The preview may be behind',
                  'Your stream and recording have the new scene. Reopen the preview if it looks stale.'
                )
              )
              return
            }
            if (client.isClosed || !client.connected) {
              // The connection went away while the switch waited: the window
              // let it go (it closed, or a newer connection replaced it), or
              // it dropped and has not come back. The Session badge says so,
              // and connection recovery reads the scene again, so there is
              // nothing to tell the streamer about this switch.
              console.warn(
                `Layout committed at revision ${status.sceneRevision}, but preview proof was not observed before its engine connection closed. ${detail}`
              )
              return
            }
            console.warn(
              `Layout committed at revision ${status.sceneRevision}, but preview proof was not observed. The controls were reconciled to the backend commit. ${detail}`
            )
            reportError(
              new UserFacingError("Check the preview, and choose the scene again if it's wrong."),
              { action: 'confirm', object: 'the scene change' }
            )
            return
          }
          // A successful layout commit is the EXPECTED outcome — the stage
          // already shows it (owner call, 2026-07-16: no green popups for
          // routine scene changes). Only lag/failure states surface above.
        } catch (error) {
          if (!sceneRequestDispatched) {
            if (layoutIntentIdRef.current === intentId)
              reportError(error, { action: 'switch', object: 'the scene' })
            settleCommitReceipt(false)
            return
          }
          // Superseded requests are expected and must not overwrite the newer
          // selection or flash an error. The latest request still reports exact
          // readiness/presentation failures.
          if (layoutIntentIdRef.current === intentId) {
            let backendTruth: LayoutTransactionSnapshot | null = null
            try {
              backendTruth = await readLayoutTransactionBackendTruth()
            } catch {
              // The last observed commit remains the safe fallback. Connection
              // recovery performs its own authoritative scene.get reconciliation.
            }
            const failurePolicy = await loadCommandFailurePolicy()
            const failureDisposition = layoutTransactionFailureDisposition({
              failureCode: failurePolicy.failureCode(error),
              sceneRevisionBeforeRequest,
              requestedScene: requestedSceneEvidence,
              backendTruth: backendTruth
                ? {
                    sceneRevision: backendTruth.sceneRevision,
                    scene: backendLayoutTransactionScene(backendTruth)
                  }
                : null
            })
            const backendTruthForReconciliation =
              failureDisposition === 'requested-scene-applied' && backendTruth
                ? {
                    ...backendTruth,
                    captureConfigPatch: options?.captureConfigPatch,
                    sources: options?.sourcesOverride ?? captureConfigRef.current.sources,
                    sceneApp:
                      options && 'sceneApp' in options ? options.sceneApp : workingAppRef.current,
                    savedSceneId:
                      options && 'savedSceneId' in options
                        ? options.savedSceneId
                        : activeSavedSceneIdRef.current,
                    origin: options?.origin ?? workingOriginRef.current,
                    sceneSwitch: options?.sceneSwitch
                  }
                : backendTruth
            const reconciliation = layoutTransactionFailureReconciliation({
              latestIntentId: layoutIntentIdRef.current,
              failedIntentId: intentId,
              backendTruth: backendTruthForReconciliation,
              latestCommit: latestLayoutTransactionCommitRef.current
            })
            if (reconciliation) {
              rememberLayoutTransactionSnapshot(reconciliation.snapshot)
              applyLayoutTransactionState(reconciliation.snapshot)
              settleCommitReceipt(failureDisposition === 'requested-scene-applied')
              if (failureDisposition !== 'requested-scene-applied') {
                reportError(error, { action: 'switch', object: 'the scene' })
              }
              return
            } else if (layoutIntentIdRef.current === intentId) {
              reportError(error, { action: 'switch', object: 'the scene' })
            }
          }
          settleCommitReceipt(false)
        } finally {
          settleCommitReceipt(false)
          if (layoutIntentAwaitingProofRef.current === intentId) {
            layoutIntentAwaitingProofRef.current = null
            // The ring held its start for this transaction: start it now,
            // with the scene the transaction left.
            if (replayArmedRef.current) scheduleReplayReconcileRef.current()
            // A Record or Go Live start held for it runs once this
            // transaction's scene has rendered.
            if (layoutProofWaitersRef.current.length) setLayoutProofSettledTick((tick) => tick + 1)
          }
          if (layoutIntentIdRef.current === intentId) {
            setLayoutSwitchPending(null)
            setSceneSwitchProgress(null)
            setSavedScenePendingId(null)
            setVisualTransactionPending(false)
          }
          options?.onSettled?.()
        }
      })().catch((error) => {
        settleCommitReceipt(false)
        options?.onSettled?.()
        reportError(error, { action: 'switch', object: 'the scene' })
      })
      return commitReceipt
    },
    [
      applyLayoutTransactionState,
      client,
      commitSceneIdle,
      noteSceneSwitchPhase,
      readLayoutTransactionBackendTruth,
      recordAutomaticSourceFallbacks,
      rememberLayoutCommit,
      rememberLayoutTransactionSnapshot,
      reportError,
      sendSimulcastLeg,
      storedScene,
      wsStatus
    ]
  )
  const requestLayoutTransactionRef = useRef(requestLayoutTransaction)
  requestLayoutTransactionRef.current = requestLayoutTransaction
  const applySavedSceneResultRef = useRef<
    (
      id: string,
      repaired?: SceneVisual,
      options?: SavedSceneApplyOptions
    ) => Promise<SavedSceneApplyResult>
  >(async () => ({ ok: false }))

  // Library edits request a new working background. Only the committed target
  // drives preview/session parameters; applying a saved snapshot never edits the library.
  // Plan 207 S4: held while first-run setup is open (the transaction starts
  // the scene's devices), and run once when the workspace shows. Setup's own
  // background choice goes through the idle reload and keeps the applied
  // fingerprint in step, so the held sync usually finds nothing to do.
  useEffect(() => {
    const fingerprint = JSON.stringify(snapshotBackground(desiredLibraryBackground))
    if (
      backgroundLibrarySyncDecision({
        setupOpen: firstRunSetupOpen,
        fingerprint,
        applied: libraryBackgroundFingerprintRef.current
      }) !== 'apply'
    )
      return
    libraryBackgroundFingerprintRef.current = fingerprint
    void requestLayoutTransaction(captureConfigRef.current.layout, {
      pendingIndicator: false,
      backgroundOverride: desiredLibraryBackground
    })
  }, [desiredLibraryBackground, firstRunSetupOpen, requestLayoutTransaction])

  // Resolves whether the layout committed (an agent's `set_scene_item` reads
  // it, plan 209 S11b); the inspector ignores it.
  const applyLayoutPatch = useCallback(
    (patch: Partial<LayoutSettings>): Promise<boolean> =>
      requestLayoutTransaction({
        ...captureConfigRef.current.layout,
        ...patch
      }),
    [requestLayoutTransaction]
  )

  const cameraLookThrottleRef = useRef<ReturnType<typeof createCameraLookThrottle> | null>(null)
  useEffect(() => () => cameraLookThrottleRef.current?.dispose(), [])
  const applyCameraLook = useCallback((value: NonNullable<LayoutSettings['cameraLook']>): void => {
    const cameraId = captureConfigRef.current.sources.cameraId
    if (!cameraId) return
    const cameraLooks = { ...settingsRef.current.cameraLooks }
    const look = normalizeCameraLook(value)
    if (look) cameraLooks[cameraId] = look
    else delete cameraLooks[cameraId]
    const aliasId = removableCameraAliasFor(cameraId, deviceListRef.current.devices)
    if (aliasId) delete cameraLooks[aliasId]
    settingsRef.current = { ...settingsRef.current, cameraLooks }
    // The live transaction updates the existing source. Suppress the idle
    // reload so dragging never tears down and reopens the camera.
    skipNextConfigSceneReloadRef.current = true
    captureConfigRef.current = {
      ...captureConfigRef.current,
      layout: cameraLookLayout(captureConfigRef.current.layout, cameraId, cameraLooks)
    }
    setSettings((current) => ({ ...current, cameraLooks }))
    cameraLookThrottleRef.current ??= createCameraLookThrottle(() => {
      void requestLayoutTransactionRef.current(captureConfigRef.current.layout, {
        pendingIndicator: false,
        cameraLookOnly: true
      })
    })
    cameraLookThrottleRef.current.schedule()
  }, [])

  // Plan 258 S5: the camera's background is a per-camera setting (D3), like
  // the look: stored under the camera that renders and put on every output
  // at the boundary (`cameraOutputLayout`), so a scene switch, an idle commit
  // or any other layout transaction carries it and nothing the renderer
  // commits can drop it. The commit right after reaches the live camera's
  // stage (`apply_camera_background`); the stage itself confirms, so no toast.
  const applyCameraBackground = useCallback(
    (background: CameraBackground): Promise<boolean> => {
      const cameraId = captureConfigRef.current.sources.cameraId
      if (!cameraId) return Promise.resolve(false)
      const cameraBackgrounds = saveCameraBackground(
        settingsRef.current.cameraBackgrounds,
        deviceListRef.current.devices,
        cameraId,
        background,
        captureConfigRef.current.sources.cameraName
      )
      if (!cameraBackgrounds) return Promise.resolve(false)
      // An explicit pick settles the D4 migration, so a run still loading
      // can't replace it with a scene's key.
      const migrated = { cameraBackgrounds, cameraBackgroundMigration: 1 }
      const nextSettings = { ...settingsRef.current, ...migrated }
      settingsRef.current = nextSettings
      // The transaction below commits it to the live camera; suppress the
      // idle reload, so a pick never tears down and reopens the camera.
      skipNextConfigSceneReloadRef.current = true
      captureConfigRef.current = {
        ...captureConfigRef.current,
        layout: cameraOutputLayout(
          captureConfigRef.current.layout,
          cameraId,
          nextSettings,
          deviceListRef.current.devices,
          captureConfigRef.current.sources.cameraName
        )
      }
      setSettings((current) => ({ ...current, ...migrated }))
      return requestLayoutTransaction(captureConfigRef.current.layout, {
        pendingIndicator: false
      }).then((committed) => {
        // Refused (Videorc reconnecting): the next idle reload carries it.
        if (!committed) skipNextConfigSceneReloadRef.current = false
        return committed
      })
    },
    [requestLayoutTransaction]
  )

  // Single-level undo of the last committed layout change (plan 174 S3.9,
  // D15): the remembered layout goes back through the same transaction, with
  // the saved scene it belonged to and the orientation ⇄ canvas coupling a
  // preset switch would carry. Resolves false, and keeps the entry, when there
  // is nothing to undo or the commit was refused.
  const undoLayoutPatch = useCallback(async (): Promise<boolean> => {
    const entry = takeLayoutUndo()
    if (!entry) return false
    // Plan 231: the undone commit put another scene on stream, so undo
    // switches back to that scene, its screen included.
    if (entry.savedSceneId && entry.savedSceneId !== activeSavedSceneIdRef.current) {
      const switched = (await applySavedSceneResultRef.current(entry.savedSceneId)).ok
      if (!switched) restoreLayoutUndo(entry)
      return switched
    }
    const current = captureConfigRef.current
    const crossesOrientation =
      layoutPresetOrientation(entry.layout.layoutPreset) !==
      layoutPresetOrientation(current.layout.layoutPreset)
    if (crossesOrientation && sessionIsReplayOnly(recordingRef.current)) {
      // Plan 181: the default ring steps aside for the undo, as for a preset.
      replayReconcileHoldRef.current = true
      try {
        await stopReplayBufferRef.current()
        await waitForRecordingIdle(recordingRef, 5_000)
      } finally {
        replayReconcileHoldRef.current = false
        scheduleReplayReconcileRef.current()
      }
    }
    const sessionActive = isActiveRecordingState(recordingRef.current.state)
    if (sessionActive && crossesOrientation) {
      // The canvas is fixed mid-session; the transaction's own refusal would
      // say so, but the entry must stay for after the session.
      restoreLayoutUndo(entry)
      toast.error('Stop the recording or stream before switching orientation', {
        id: 'scene-orientation-lock'
      })
      return false
    }
    // Undoing an entry into Freeform leaves it: remember the arrangement, as a
    // preset click would (C-4).
    if (
      current.layout.arrangementMode === 'freeform' &&
      entry.layout.arrangementMode !== 'freeform'
    )
      noteLayoutLeavingFreeform(current.layout)
    const coupling = sessionActive
      ? null
      : verticalOrientationVideoPatch(
          current.layout.layoutPreset,
          entry.layout.layoutPreset,
          current.video,
          current.verticalRestoreVideo
        )
    const committed = await requestLayoutTransaction(entry.layout, {
      savedSceneId: entry.savedSceneId,
      origin: entry.origin,
      ...(coupling
        ? {
            videoOverride: coupling.video,
            captureConfigPatch: {
              video: coupling.video,
              verticalRestoreVideo: coupling.verticalRestoreVideo
            }
          }
        : {})
    })
    if (!committed) restoreLayoutUndo(entry)
    return committed
  }, [requestLayoutTransaction])

  const talkShowRoomPhaseForScenes = cloudStatus?.room?.phase ?? 'closed'
  // Plan 249 S12: while a room holds the camera, scene commands (click,
  // hotkey, remote, agent, Follow) go to the room program. Per room and off
  // by default (production qualification is not run); the room's own
  // layouts stay until the host turns scenes on.
  const roomScenesEnabledRef = useRef(false)
  /** The guest roles of the scene on the room program, for a re-send after an edit. */
  const roomSceneExtensionRef = useRef<unknown>(undefined)
  const roomScenesShowRef = useRef<string | null>(null)
  const roomScenesOn = useCallback((): boolean => {
    const show = cloudStatusRef.current?.show?.id ?? null
    if (roomScenesShowRef.current !== show) {
      roomScenesShowRef.current = show
      roomScenesEnabledRef.current = false
    }
    return roomScenesEnabledRef.current
  }, [])
  const setRoomScenesEnabled = useCallback((enabled: boolean) => {
    roomScenesShowRef.current = cloudStatusRef.current?.show?.id ?? null
    roomScenesEnabledRef.current = enabled
  }, [])
  /** Plan 249 S14: the capturer source a scene last asked the room to share (smoke evidence). */
  const roomScreenWantedRef = useRef<string | null>(null)
  /** Plan 249 S14: one background preparer per Studio (its live clock continues). */
  const roomBackgroundsRef = useRef<Promise<
    Awaited<ReturnType<typeof import('@/lib/room-background').createAppRoomBackgrounds>>
  > | null>(null)
  /** One send through the scene adapter, with the room as it is now. */
  const sendSceneToRoom = useCallback(
    async (
      target: Omit<RoomSceneTarget, 'video'>,
      animate: boolean,
      current?: () => boolean
    ): Promise<RoomSceneResult> => {
      const { applySceneToRoom } = await import('@/lib/cloud-scene-adapter')
      const { capturerIdForNative } = await import('@/lib/room-screen-source')
      return applySceneToRoom(
        { ...target, video: captureConfigRef.current.video },
        {
          resolve: (params) => {
            if (!clientRef.current) throw offlineError()
            return clientRef.current.requestTyped('cloud.scene.resolve', params)
          },
          room: () => {
            const controls = roomControlsRef.current
            const status = cloudStatusRef.current
            const backend = backendRoomMediaRef.current
            // Plan 260 S1.8c: the backend's room, from its media status.
            if (!controls && backend && status?.room && status.show) {
              const showId = status.show.id
              return {
                identity: status.room.client === 'connected' ? `host:${showId}` : null,
                cameraPublished: backend.camera,
                cameraOff: captureConfigRef.current.sources.cameraOff === true,
                screenPublished: backend.screen?.published === true,
                screenSourceId: backend.screen
                  ? capturerIdForNative(backend.screen.sourceId)
                  : null,
                stage: status.room.stage,
                commitScene: async (content, assets) => {
                  const backendClient = clientRef.current
                  if (!backendClient)
                    return { state: 'failed', reason: 'Videorc is offline.', observed: {} }
                  const { commitSceneToBackend } = await import('@/lib/room-scene-backend')
                  const answered = await commitSceneToBackend(
                    backendClient,
                    showId,
                    content,
                    assets ?? []
                  ).catch(() => null)
                  if (!answered)
                    return {
                      state: 'failed',
                      reason: 'The room did not take the scene.',
                      observed: {}
                    }
                  backendSceneContentRef.current = content
                  return answered
                }
              }
            }
            if (!controls || !status?.room || !status.show) return null
            const snapshot = controls.snapshot
            return {
              identity:
                snapshot.state === 'connected' && snapshot.identity === `host:${status.show.id}`
                  ? snapshot.identity
                  : null,
              cameraPublished: Boolean(snapshot.local.camera) && !snapshot.local.cameraOff,
              cameraOff: snapshot.local.cameraOff,
              screenPublished: Boolean(snapshot.local.screen),
              screenSourceId: controls.screenSourceId,
              stage: status.room.stage,
              commitScene: async (content, assets) => {
                // Plan 260 S1.8b: the backend's room takes the commit when it
                // holds the host seat; the room client commits otherwise.
                const backendClient = clientRef.current
                const showId = status.show?.id
                if (backendClient && showId) {
                  const { commitSceneToBackend } = await import('@/lib/room-scene-backend')
                  const answered = await commitSceneToBackend(
                    backendClient,
                    showId,
                    content,
                    assets ?? []
                  ).catch(() => null)
                  if (answered) return answered
                }
                return controls.commitScene(content, assets)
              }
            }
          },
          // Plan 249 S14: the scene's own screen or window, through main's
          // one-shot source grant and the room's privacy-gated capture.
          shareScreen: async (want) => {
            const controls = roomControlsRef.current
            // Plan 260 S1.8c: the backend's room shares by native id.
            if (!controls && backendRoomMediaRef.current) {
              if (!clientRef.current) throw offlineError()
              if (!want.nativeId) throw new Error("the room can't share this source here.")
              roomScreenWantedRef.current = want.capturerId
              const answer = await clientRef.current.requestTyped('cloud.room.screen.set', {
                screen: { sourceId: want.nativeId }
              })
              if (!answer.held) throw new Error('the room is not open.')
              return
            }
            if (!controls) throw new Error('The room is not open.')
            roomScreenWantedRef.current = want.capturerId
            const granted = await window.videorc?.setTalkShowMediaGrant?.({
              video: true,
              screenSourceId: want.capturerId
            })
            if (!granted) throw new Error('the room did not accept the source.')
            await controls.replaceScreenSource(want.capturerId)
            if (controls.screenSourceId !== want.capturerId)
              throw new Error('another share replaced it.')
          },
          background: async (background) => {
            roomBackgroundsRef.current ??= import('@/lib/room-background').then((module) =>
              module.createAppRoomBackgrounds()
            )
            const backgrounds = await roomBackgroundsRef.current.catch((error: unknown) => {
              roomBackgroundsRef.current = null
              throw error
            })
            return backgrounds.prepare(background)
          },
          setStage: async (stage) => {
            if (!clientRef.current) throw offlineError()
            commitCloudStatus(
              await clientRef.current.requestTyped('cloud.stage.set', {
                ...stage,
                hostShape:
                  stage.hostShape ??
                  (captureConfigRef.current.layout.cameraShape === 'circle' ? 'circle' : 'rounded')
              })
            )
          },
          animate,
          ...(current ? { current } : {})
        }
      )
    },
    [commitCloudStatus]
  )
  /**
   * The native working scene follows the scene put on the room program: an
   * idle commit (no capture start, no camera wait) and the same working-state
   * update a native switch makes. So the Scene editor's drags, nudges, resets
   * and Show/Hide act on the scene viewers see, and the Preview shows it
   * when the room closes.
   */
  const alignNativeToRoomScene = useCallback(
    (target: Omit<RoomSceneTarget, 'video'>, savedSceneId: string | null) =>
      commitSceneIdle((adapter, state) => adapter.roomAlignmentCommit(state, target, savedSceneId)),
    [commitSceneIdle]
  )
  /** A scene is on this room's program and scenes are on: edits go to the room. */
  const roomSceneLive = useCallback(
    (): boolean =>
      roomHoldsTheCamera(cloudStatusRef.current?.room) &&
      roomScenesOn() &&
      Boolean(roomControlsRef.current?.sceneContent ?? backendSceneContentRef.current),
    [roomScenesOn]
  )
  // Plan 249 S12: confirmed edits (drag, nudge, reset, Show/Hide, a look
  // change, new guest roles) reach the room scene, coalesced and fenced.
  const roomSceneEditSyncRef = useRef<{ request(): void; cancel(): void } | null>(null)
  const roomSceneEditDepsRef = useRef({ live: roomSceneLive, send: sendSceneToRoom })
  roomSceneEditDepsRef.current = { live: roomSceneLive, send: sendSceneToRoom }
  roomSceneEditSyncRef.current ??= createRoomSceneEditSync({
    live: () => roomSceneEditDepsRef.current.live(),
    room: () => roomControlsRef.current ?? backendRoomRef.current,
    target: () => ({
      layout: captureConfigRef.current.layout,
      sources: captureConfigRef.current.sources,
      background: workingBackgroundRef.current ?? null,
      extension: roomSceneExtensionRef.current
    }),
    // An edit lands at once, as a native drag does.
    send: (target, current) => roomSceneEditDepsRef.current.send(target, false, current),
    failed: (result) =>
      result.ok || result.commit?.state === 'superseded' || result.commit?.state === 'waiting'
        ? null
        : (result.message ?? "The scene change couldn't be sent to the room."),
    warn: (message) => toast.warning(message, { id: 'room-scene' }),
    now: () => performance.now()
  })
  requestRoomSceneResendRef.current = () => roomSceneEditSyncRef.current?.request()
  const applySceneInRoom = useCallback(
    async (
      target: Omit<RoomSceneTarget, 'video'>,
      retry: () => void,
      savedSceneId: string | null = null
    ): Promise<{ ok: boolean; message?: string }> => {
      if (!roomScenesOn()) {
        // The copy lives with the lazy adapter: the entry chunk has no room for it.
        const { ROOM_SCENES_OFF: message, USE_SCENES: label } =
          await import('@/lib/cloud-scene-adapter')
        toast.warning(message, {
          id: 'room-scenes',
          action: {
            label,
            onClick: () => {
              setRoomScenesEnabled(true)
              retry()
            }
          }
        })
        return { ok: false, message }
      }
      // A scene chosen now outranks any edit still waiting to be sent.
      roomSceneEditSyncRef.current?.cancel()
      roomSceneExtensionRef.current = target.extension
      const result = await sendSceneToRoom(target, settingsRef.current.animateSceneChanges === true)
      if (result.message)
        (result.ok ? toast.message : toast.warning)(result.message, { id: 'room-scene' })
      const state = result.commit?.state
      if (state && state !== 'failed' && state !== 'superseded')
        await alignNativeToRoomScene(target, savedSceneId)
      return { ok: result.ok, ...(result.message ? { message: result.message } : {}) }
    },
    [alignNativeToRoomScene, roomScenesOn, sendSceneToRoom, setRoomScenesEnabled]
  )
  useEffect(() => {
    // A room closing or another show drops whatever edit was waiting.
    if (talkShowRoomPhaseForScenes === 'closed') roomSceneEditSyncRef.current?.cancel()
  }, [talkShowRoomPhaseForScenes, cloudStatus?.show?.id])
  useEffect(() => {
    // New guest roles for the saved scene on the room program (⋯ → Guests in
    // the room…) reach the room like any other edit.
    const active = sceneLibrary.scenes.find((entry) => entry.id === activeSavedSceneId)
    if (!active || !roomSceneLive()) return
    if (
      JSON.stringify(active.cloud ?? null) === JSON.stringify(roomSceneExtensionRef.current ?? null)
    )
      return
    roomSceneExtensionRef.current = active.cloud
    requestRoomSceneResendRef.current()
  }, [activeSavedSceneId, roomSceneLive, sceneLibrary.scenes])

  // Plan 231 D2: a layout is a choice inside the scene on stream. This sets
  // that scene's layout for the studio's orientation (the commit saves it,
  // D11) and never leaves the scene. A layout of the other orientation starts
  // from the scene's own layout there (D4); `toOrientation` puts that layout
  // on as it is, for the 16:9 / 9:16 toggle.
  const requestCameraPresetTransaction = useCallback(
    (
      patch: Partial<LayoutSettings>,
      options?: { backgroundOverride?: Scene['background'] | null; toOrientation?: boolean }
    ): Promise<boolean> => {
      const current = captureConfigRef.current
      const targetOrientation = layoutPresetOrientation(
        patch.layoutPreset ?? current.layout.layoutPreset
      )
      const onStream =
        targetOrientation !== layoutPresetOrientation(current.layout.layoutPreset)
          ? storedScene(activeSavedSceneIdRef.current)
          : undefined
      const own = onStream ? sceneLayout(onStream, targetOrientation) : undefined
      const keepsOwn = own !== undefined && options?.toOrientation === true
      const base = own ?? current.layout
      const nextPreset = keepsOwn ? own.layoutPreset : (patch.layoutPreset ?? base.layoutPreset)
      // Choosing a preset scene EXITS freeform (unless the patch says
      // otherwise): the preset's fixed arrangement is what the user asked
      // for, and stale overrides must not leak into a later freeform entry.
      // The overrides it clears are remembered for the next Freeform
      // (plan 174, C-4), so one click never loses an arrangement.
      const leavesArrangement =
        patch.layoutPreset !== undefined && patch.arrangementMode === undefined
      const arrangementPatch = leavesArrangement
        ? { arrangementMode: 'preset' as const, sourceTransformOverrides: {} }
        : {}
      const nextLayout: LayoutSettings = keepsOwn
        ? own
        : {
            ...base,
            ...recalledLayoutFraming(current.layoutFramingMemory, base.layoutPreset, nextPreset),
            ...arrangementPatch,
            ...patch,
            cameraTransformMode: 'preset',
            cameraTransform: null
          }

      const scene = storedScene(activeSavedSceneIdRef.current)
      // Plan 249 S12 on plan 231 scenes: while a room holds the camera, a
      // layout goes to the room program as the scene on stream's layout and,
      // once drawn, saves into it (D11) through the native alignment. Its
      // screen is the scene's own (owner, 2026-11-19); a screen layout on a
      // scene that shows none asks for a screen first, as natively (D19).
      if (roomHoldsTheCamera(cloudStatusRef.current?.room) && patch.layoutPreset !== undefined) {
        if (scene?.shows.kind === 'none' && layoutShowsScreen(nextLayout)) {
          toast.warning(noScreenLayoutReason(scene.name), { id: 'scene-layout-no-screen' })
          return Promise.resolve(false)
        }
        if (leavesArrangement) noteLayoutLeavingFreeform(current.layout)
        return applySceneInRoom(
          {
            layout: nextLayout,
            sources: current.sources,
            background:
              options?.backgroundOverride === undefined
                ? (workingBackgroundRef.current ?? null)
                : options.backgroundOverride,
            extension: scene?.cloud
          },
          () => void requestCameraPresetTransactionRef.current(patch, options),
          scene?.id ?? null
        ).then((result) => result.ok)
      }
      if (patch.layoutPreset !== undefined) {
        const issues = sceneSourceProblems(
          {
            layout: keepsOwn
              ? own
              : { ...base, layoutPreset: nextPreset, arrangementMode: 'preset' },
            sources: usingVisualSources(current.sources),
            background: null
          },
          deviceListRef.current.devices
        )
        if (issues.length) {
          toast.warning(issues.join(' '), { id: 'layout-source-unavailable' })
          return Promise.resolve(false)
        }
      }

      // Vertical scene ⇄ canvas orientation coupling, OFF-AIR ONLY: entering
      // vertical flips the canvas to 1080×1920 and remembers the landscape
      // profile; leaving restores it. Mid-session the canvas is fixed (the
      // vertical card is disabled and the backend refuses the switch).
      let videoOverride: VideoSettings | undefined
      let captureConfigPatch: Pick<CaptureConfig, 'video' | 'verticalRestoreVideo'> | undefined
      if (
        !isActiveRecordingState(recordingRef.current.state) &&
        cloudStatusRef.current?.room?.phase !== 'open'
      ) {
        const coupling = verticalOrientationVideoPatch(
          current.layout.layoutPreset,
          nextPreset,
          current.video,
          current.verticalRestoreVideo
        )
        if (coupling) {
          videoOverride = coupling.video
          captureConfigPatch = {
            video: coupling.video,
            verticalRestoreVideo: coupling.verticalRestoreVideo
          }
        }
      }

      // Plan 231 D18, D19: a layout that starts drawing a screen shows the
      // scene's own, never a capture an earlier scene left running under it.
      // A scene that shows none asks for one first (Studio and the Scene page
      // open Change screen… before they get here; anything else is refused).
      // A scene with a screen of its own goes on again with it, in this
      // layout, in one switch.
      if (
        scene &&
        layoutShowsScreen(nextLayout) &&
        !sceneDrawsScreen(scene, current.layout, simulcastArmed(current))
      ) {
        if (scene.shows.kind === 'none') {
          toast.warning(noScreenLayoutReason(scene.name), { id: 'scene-layout-no-screen' })
          return Promise.resolve(false)
        }
        const working = showsFromSources(
          visualSources({ ...current.sources, app: workingAppRef.current })
        )
        if (
          sceneCaptureIsBorrowed(scene, working) &&
          !(options && 'backgroundOverride' in options)
        ) {
          if (leavesArrangement) noteLayoutLeavingFreeform(current.layout)
          return applySavedSceneResultRef
            .current(scene.id, undefined, { layout: nextLayout })
            .then((result) => result.ok)
        }
      }
      if (leavesArrangement) noteLayoutLeavingFreeform(current.layout)

      // Plan 249 S12: a look edit (shape, corner, size, mirror, framing)
      // made while a scene is on the room program goes to the room too, once
      // the native commit landed, coalesced with other edits.
      const resendRoomScene = (committed: boolean): boolean => {
        if (committed) requestRoomSceneResendRef.current()
        return committed
      }
      return requestLayoutTransaction(nextLayout, {
        videoOverride,
        captureConfigPatch,
        ...(options && 'backgroundOverride' in options
          ? { backgroundOverride: options.backgroundOverride }
          : {})
      }).then(resendRoomScene)
    },
    [applySceneInRoom, requestLayoutTransaction, storedScene]
  )
  const requestCameraPresetTransactionRef = useRef(requestCameraPresetTransaction)
  requestCameraPresetTransactionRef.current = requestCameraPresetTransaction

  const applyBackgroundSlot = useCallback(
    (slotId: string | null): void => {
      const registry = backgroundRegistryRef.current
      const background = slotId
        ? effectiveSceneBackground({ ...registry, activeSlotId: slotId })
        : null
      void requestLayoutTransaction(captureConfigRef.current.layout, {
        pendingIndicator: false,
        backgroundOverride: background
      })
    },
    [requestLayoutTransaction]
  )

  // Plan 190: put a live background on the scene (null takes it off). Its
  // look, motion and style come from the registry; changing them edits the
  // registry, and the library sync below applies the edit.
  // Resolves whether the scene committed (an agent's `set_background` reads
  // it, plan 209 S11); the tile ignores it.
  const applyLiveBackground = useCallback(
    (id: LiveBackgroundId | null): Promise<boolean> => {
      const registry = backgroundRegistryRef.current
      const background = id
        ? effectiveSceneBackground(applyLiveBackgroundToRegistry(registry, id))
        : null
      return requestLayoutTransaction(captureConfigRef.current.layout, {
        pendingIndicator: false,
        backgroundOverride: background
      })
    },
    [requestLayoutTransaction]
  )

  const applyWorkingBackgroundStyle = useCallback(
    (patch: Partial<Scene['background']>): void => {
      const current = workingBackgroundRef.current
      if (!current) return
      const background = resolveSavedBackground({ ...snapshotBackground(current)!, ...patch })
      void requestLayoutTransaction(captureConfigRef.current.layout, {
        pendingIndicator: false,
        backgroundOverride: background
      })
    },
    [requestLayoutTransaction]
  )

  const workingVisual: SceneVisual = useMemo(
    () =>
      normalizeSceneVisual({
        layout: captureConfig.layout,
        sources: visualSources({ ...captureConfig.sources, app: workingAppRef.current }),
        background: snapshotBackground(workingBackground)
      }),
    [captureConfig.layout, captureConfig.sources, workingBackground]
  )
  const workingAudio = useMemo(
    () => sceneAudio(captureConfig.sources, captureConfig.audio),
    [captureConfig.sources, captureConfig.audio]
  )
  // The look on stream that the scene has not taken yet (an edit saves as it
  // lands, D11), or audio that differs from the audio it pins. Its screen is
  // not part of it: a scene that shows no screen keeps the capture (D18).
  const savedSceneModified = Boolean(
    activeSavedSceneId &&
    sceneLibrary.scenes.some(
      (entry) =>
        entry.id === activeSavedSceneId &&
        (!sameSceneVisual({ ...entry.visual, sources: workingVisual.sources }, workingVisual) ||
          !sameSceneAudio(entry.audio, workingAudio))
    )
  )
  // Plan 231 D16: the scenes a switch is putting on stream, from the click
  // until its last transaction settles. Delete refuses them, so the stream
  // never lands on a scene the library no longer has.
  const scenesGoingOnRef = useRef(new Map<string, number>())
  const holdSceneGoingOn = useCallback((id: string): (() => void) => {
    const holds = scenesGoingOnRef.current
    holds.set(id, (holds.get(id) ?? 0) + 1)
    let held = true
    return () => {
      if (!held) return
      held = false
      const left = (holds.get(id) ?? 1) - 1
      if (left > 0) holds.set(id, left)
      else holds.delete(id)
    }
  }, [])
  /** A switch to it runs, or it committed and the stream waits for its proof. */
  const sceneIsGoingOn = useCallback(
    (id: string): boolean =>
      scenesGoingOnRef.current.has(id) ||
      (layoutIntentAwaitingProofRef.current !== null &&
        latestLayoutTransactionCommitRef.current?.savedSceneId === id &&
        activeSavedSceneIdRef.current !== id),
    []
  )
  // Plan 231 D16: the last scene stays. Off air, deleting the scene on stream
  // first switches to the scene before it; while recording or live it can't
  // be deleted, nor can a scene going on stream.
  const deleteSavedScene = useCallback(
    async (id: string): Promise<boolean> => {
      const sessionActive = isActiveRecordingState(recordingRef.current.state)
      const verdict = sceneDeletion({
        scenes: storedScenes(),
        id,
        onStreamId: activeSavedSceneIdRef.current ?? '',
        sessionActive,
        goingOn: sceneIsGoingOn(id)
      })
      if (!verdict.allowed) {
        if (verdict.reason) toast.warning(verdict.reason, { id: 'scene-delete-refused' })
        return false
      }
      if (verdict.switchToId && !(await applySavedSceneResultRef.current(verdict.switchToId)).ok)
        return false
      // The switch to the scene before it may have handed over to another
      // switch meanwhile: never delete a scene that is now going on.
      if (sceneIsGoingOn(id)) {
        toast.warning(GOING_ON_STREAM_REASON, { id: 'scene-delete-refused' })
        return false
      }
      if (!removeSceneEntry(id, { sessionActive })) return false
      setSettings((current) => ({
        ...current,
        globalShortcuts: withoutSceneShortcut(current.globalShortcuts, id)
      }))
      return true
    },
    [removeSceneEntry, sceneIsGoingOn, storedScenes, setSettings]
  )
  // A shortcut or remote request is sent even when it repeats the last one:
  // the retry after a failed start or a lost update.
  const setSystemAudioEnabled = useCallback((systemAudioEnabled: boolean): void => {
    if (liveAudioProcessingSyncRef.current)
      liveAudioProcessingSyncRef.current.systemAudioSent = null
    retrySystemAudio((count) => count + 1)
    setCaptureConfig((current) => ({
      ...current,
      audio: { ...current.audio, systemAudioEnabled }
    }))
  }, [])
  const savedSceneResolveGenerationRef = useRef(0)
  // Plan 210 S10: the follower hears every apply that is not its own, so a
  // scene the streamer picks (click, key, remote, agent) holds until the next
  // app change.
  const manualSceneApplyListenersRef = useRef(new Set<(sceneId: string) => void>())
  const subscribeManualSceneApply = useCallback((listener: (sceneId: string) => void) => {
    manualSceneApplyListenersRef.current.add(listener)
    return () => {
      manualSceneApplyListenersRef.current.delete(listener)
    }
  }, [])
  const applySavedSceneResult = useCallback(
    async (
      id: string,
      repaired?: SceneVisual,
      options?: SavedSceneApplyOptions
    ): Promise<SavedSceneApplyResult> => {
      const stored = storedScene(id)
      if (!stored) return { ok: false }
      // The scene as it is stored now, with what this switch brings: a
      // remote's screen, or a layout chosen on it (plan 231). It keeps them
      // once the switch lands.
      const orientation = layoutPresetOrientation(
        (options?.layout ?? captureConfigRef.current.layout).layoutPreset
      )
      const target: StoredScene = {
        ...stored,
        ...(options?.shows ? { shows: options.shows } : {}),
        ...(options?.layout
          ? { layouts: { ...stored.layouts, [orientation]: options.layout } }
          : {})
      }
      const { cameraId, cameraName, cameraOff } = captureConfigRef.current.sources
      const saved = savedSceneView(target, orientation, { cameraId, cameraName, cameraOff })
      if (roomHoldsTheCamera(cloudStatusRef.current?.room)) {
        // Plan 249 S12: the room program takes the scene; native capture,
        // Follow's window resolution and the scene's microphone stay as they
        // are (the room publishes its own camera, screen and microphone).
        // Plan 231 in a room (owner, 2026-11-19): the scene's own screen
        // wins, so a switch changes what the room shares. A scene whose
        // layout draws no screen (Camera only) leaves the room's share as it
        // is, as D18 keeps the native capture: the adapter only swaps the
        // share for a layout that shows a screen.
        if (options?.origin !== 'follow')
          for (const listener of manualSceneApplyListenersRef.current) listener(id)
        // Plan 249 S14: the scene's own display (by UUID) and, for an app
        // scene or a Follow window swap, the app's window, resolved as
        // natively, so the room shares what the scene names.
        let visual = withSceneDisplay(
          normalizeSceneVisual(repaired ?? saved.visual),
          deviceListRef.current.devices
        )
        if (visual.sources.app || options?.preferWindowId) {
          try {
            const sceneApply = savedSceneApplyChunk ?? (await loadSavedSceneApply())
            const resolved = await sceneApply.resolveSceneWindowForApply(
              visual,
              deviceListRef.current.devices,
              (params) => {
                if (!clientRef.current) throw offlineError()
                return clientRef.current.requestTyped('sources.resolve_app_window', params)
              },
              rememberedAppsRef.current[id],
              options?.preferWindowId
            )
            if (resolved.kind === 'blocked') {
              const refusal = sceneApply.sceneWindowRefusal(visual, resolved.reason)
              if (!refusal.ok) toast.warning(refusal.message, { id: 'scene-app-unavailable' })
              return refusal
            }
            if (resolved.kind === 'ready') visual = { ...visual, sources: resolved.sources }
          } catch (error) {
            reportError(error, { action: 'switch', object: 'the scene' })
            return { ok: false }
          }
        }
        const result = await applySceneInRoom(
          {
            layout: visual.layout,
            sources: {
              ...captureConfigRef.current.sources,
              ...captureSources(visual.sources),
              ...visual.sources
            },
            background: resolveSavedBackground(visual.background),
            extension: stored.cloud
          },
          () => void applySavedSceneResultRef.current(id, repaired, options),
          id
        )
        return result.ok ? { ok: true } : { ok: false, message: result.message }
      }
      if (options?.origin !== 'follow')
        for (const listener of manualSceneApplyListenersRef.current) listener(id)
      const generation = ++savedSceneResolveGenerationRef.current
      // Plan 231 D16: a scene going on stream can't be deleted under its
      // switch, from the click until its last transaction settles.
      const releaseGoingOn = holdSceneGoingOn(id)
      try {
        let layoutIntentBefore = layoutIntentIdRef.current
        let sceneApply: typeof SavedSceneApply
        try {
          sceneApply = savedSceneApplyChunk ?? (await loadSavedSceneApply())
        } catch (error) {
          reportError(error, { action: 'switch', object: 'the scene' })
          return { ok: false }
        }
        // Plan 231 D4, D18: whether any leg that is on draws a screen for it. A
        // scene none draws one for keeps the capture (and the app it follows),
        // and needs no window of its own app: its app may well be closed.
        const verticalLeg = simulcastArmed(captureConfigRef.current)
        const keepsCapture =
          !repaired && sceneKeepsCapture(target, saved.visual.layout, verticalLeg)
        let visual = normalizeSceneVisual(repaired ?? saved.visual)
        let current = captureConfigRef.current
        let microphone: ReturnType<typeof sceneMicrophone> | null = null
        let live = false
        let applied = false
        let lastIntent = layoutIntentBefore
        // Plan 210 D5: an app scene's window is answered from the held device
        // list when it can be (no resolver round trip). A refused switch gets
        // one more try, resolved over the backend, while the pick is still
        // the latest: the held window may have gone since the list was read,
        // or a capture restart (the Clips ring, recovery) may have superseded
        // this switch's own start.
        for (let attempt = 0; attempt < 2; attempt += 1) {
          // Plan 213 F1: the scene's display as listed now, found by its UUID first.
          visual = withSceneDisplay(
            normalizeSceneVisual(repaired ?? saved.visual),
            deviceListRef.current.devices
          )
          const windowHint = sceneWindowHintsRef.current[id]
          if (visual.sources.app && !visual.sources.windowId && windowHint)
            visual = { ...visual, sources: { ...visual.sources, windowId: windowHint } }
          // A scene no leg draws a screen for keeps the capture: its app's
          // window is never asked for, so a closed app doesn't refuse it (D18).
          if (!keepsCapture) {
            try {
              const resolved = await sceneApply.resolveSceneWindowForApply(
                visual,
                deviceListRef.current.devices,
                (params) => {
                  if (!clientRef.current) throw offlineError()
                  return clientRef.current.requestTyped('sources.resolve_app_window', params)
                },
                rememberedAppsRef.current[id],
                options?.preferWindowId,
                { forceResolve: attempt > 0 }
              )
              if (
                generation !== savedSceneResolveGenerationRef.current ||
                layoutIntentBefore !== layoutIntentIdRef.current
              )
                return { ok: false, superseded: true }
              if (resolved.kind === 'blocked') {
                setResolvedAppStates((current) => ({
                  ...current,
                  [id]: resolved.reason.slice(4) as SceneAppState
                }))
                const refusal = sceneApply.sceneWindowRefusal(visual, resolved.reason)
                if (!refusal.ok) toast.warning(refusal.message, { id: 'scene-app-unavailable' })
                return refusal
              }
              if (resolved.kind === 'ready') {
                visual = { ...visual, sources: resolved.sources }
                if (visual.sources.app)
                  setResolvedAppStates((current) => ({ ...current, [id]: 'ready' }))
              }
            } catch (error) {
              reportError(error, { action: 'switch', object: 'the scene' })
              return { ok: false }
            }
          } else if (
            generation !== savedSceneResolveGenerationRef.current ||
            layoutIntentBefore !== layoutIntentIdRef.current
          )
            return { ok: false, superseded: true }
          current = captureConfigRef.current
          // Idle, the scene's microphone rides in its sources and the commit makes
          // it the pick. A recording or livestream switches to it after the
          // commit, and only the session's confirmation changes the pick.
          microphone = saved.audio
            ? sceneMicrophone(saved.audio, deviceListRef.current.devices)
            : null
          live = sessionOwnsTransport(recordingRef.current)
          const coupling = !isActiveRecordingState(recordingRef.current.state)
            ? verticalOrientationVideoPatch(
                current.layout.layoutPreset,
                visual.layout.layoutPreset,
                current.video,
                current.verticalRestoreVideo
              )
            : null
          // Plan 231 D18: a scene no leg draws a screen for leaves the capture,
          // and the app it follows, as they are: going back is a swap in place.
          // D9: a scene never changes the camera device; only sources chosen
          // again for it (Resolve scene sources) carry one.
          const releaseTransaction = holdSceneGoingOn(id)
          const transaction = requestLayoutTransaction(visual.layout, {
            onSettled: releaseTransaction,
            sceneApp: keepsCapture ? workingAppRef.current : visual.sources.app,
            sourcesOverride: withoutSceneApp({
              ...current.sources,
              ...(keepsCapture ? null : captureSources(visual.sources)),
              ...(repaired ? cameraSources(visual.sources) : null),
              ...(live ? null : microphone)
            }),
            backgroundOverride: resolveSavedBackground(visual.background),
            savedSceneId: id,
            origin: 'saved',
            sceneSwitch: true,
            strictSources: true,
            targetName: saved.name,
            ...(coupling
              ? {
                  videoOverride: coupling.video,
                  captureConfigPatch: {
                    video: coupling.video,
                    verticalRestoreVideo: coupling.verticalRestoreVideo
                  }
                }
              : {})
          })
          // The intent this switch minted, read before anything newer can.
          const intent = layoutIntentIdRef.current
          lastIntent = intent
          applied = await transaction
          if (applied) break
          if (
            !sceneApply.savedSceneApplyRetryAllowed({
              attempt,
              generation,
              latestGeneration: savedSceneResolveGenerationRef.current,
              intent,
              latestIntent: layoutIntentIdRef.current
            }) ||
            // A source turned off on purpose refuses the same way twice.
            sceneApply.judgeSceneSources(visual, deviceListRef.current.devices, visual.sources.app)
              .kind === 'refused'
          )
            break
          layoutIntentBefore = intent
        }
        // A newer click took the switch over (issue #1275): not a failure of this scene.
        if (!applied && layoutIntentIdRef.current !== lastIntent)
          return { ok: false, superseded: true }
        if (applied) {
          // What it went on with is the scene's own from now on (D2, D11).
          if (options?.shows || options?.layout) {
            const latest = storedScene(id)
            if (latest)
              editStoredScene({
                ...latest,
                ...(options.shows ? { shows: options.shows } : {}),
                ...(options.layout
                  ? { layouts: { ...latest.layouts, [orientation]: options.layout } }
                  : {}),
                updatedAt: new Date().toISOString()
              })
          }
          sceneWindowHintsRef.current[id] = visual.sources.app ? visual.sources.windowId : undefined
          if (!repaired) refreshSavedSceneDisplay(id, deviceListRef.current.devices)
          rememberedAppsRef.current = sceneApply.rememberSceneWindowApp(
            rememberedAppsRef.current,
            id,
            visual.sources,
            deviceListRef.current.devices,
            sceneLibrary.scenes
          )
          try {
            uiSettingsStorage().setItem(
              SCENE_WINDOW_APPS_KEY,
              JSON.stringify(rememberedAppsRef.current)
            )
          } catch {
            /* Best effort. */
          }
        }
        if (!applied || !saved.audio) return { ok: applied }
        if (saved.audio.systemAudioEnabled !== captureConfigRef.current.audio.systemAudioEnabled)
          setSystemAudioEnabled(saved.audio.systemAudioEnabled)
        if (!microphone) {
          if (saved.audio.microphoneId)
            toast.warning(
              `${saved.audio.microphoneName ?? "The scene's microphone"} isn't available`,
              {
                id: 'saved-scene-microphone',
                description:
                  'The scene kept your current microphone. Connect it, then choose the scene again.'
              }
            )
          return { ok: applied }
        }
        if (
          live &&
          sessionOwnsTransport(recordingRef.current) &&
          microphone.microphoneId !== current.sources.microphoneId
        ) {
          // The commit moved the session's sources on, and a read already in
          // flight may predate it: a switch carrying that would be refused.
          await sourceSelectionController.refresh()
          await sourceSelectionController.refresh()
          const blocked = sourceSelectionController.reason('microphone')
          if (blocked) {
            toast.warning(blocked, {
              id: 'source-switch-blocked',
              description: 'The scene kept your current microphone.'
            })
            return { ok: applied }
          }
          // Plan 0027: the session confirms only the device; None is renderer intent.
          if (microphone.microphoneOff)
            setCaptureConfig((latest) =>
              latest.sources.microphoneOff
                ? latest
                : { ...latest, sources: { ...latest.sources, microphoneOff: true } }
            )
          try {
            await sourceSelectionController.select(
              'microphone',
              microphone.microphoneId ?? null,
              currentProtectedOverlayWindowIds(),
              microphone.microphoneName
            )
          } catch (error) {
            reportError(error, { action: 'switch', object: 'the microphone' })
          }
        }
        return { ok: applied }
      } finally {
        releaseGoingOn()
      }
    },
    [
      sceneLibrary.scenes,
      storedScene,
      editStoredScene,
      holdSceneGoingOn,
      refreshSavedSceneDisplay,
      requestLayoutTransaction,
      setSystemAudioEnabled,
      sourceSelectionController,
      reportError,
      applySceneInRoom
    ]
  )
  applySavedSceneResultRef.current = applySavedSceneResult

  // Plan 231 D14: a remote that names a layout switches to the first
  // scene with that layout in the studio's orientation, or is refused.
  // `options.shows`: a remote's screen with it, which the scene goes on with.
  const switchToSceneWithLayout = useCallback(
    (
      layoutPreset: LayoutPreset,
      options?: Pick<SavedSceneApplyOptions, 'shows'>
    ): Promise<SavedSceneApplyResult> => {
      const orientation = layoutPresetOrientation(captureConfigRef.current.layout.layoutPreset)
      const target = firstSceneWithLayout(storedScenes(), orientation, layoutPreset)
      if (target)
        return options?.shows
          ? applySavedSceneResult(target.id, undefined, { shows: options.shows })
          : applySavedSceneResult(target.id)
      const label = layoutPresetLabel(layoutPreset, {
        bothOrientations: layoutPresetOrientation(layoutPreset) !== orientation
      })
      return Promise.resolve({ ok: false, message: `No scene uses ${label}` })
    },
    [applySavedSceneResult, storedScenes]
  )

  const applySavedScene = useCallback(
    async (id: string, repaired?: SceneVisual): Promise<boolean> =>
      (await applySavedSceneResult(id, repaired)).ok,
    [applySavedSceneResult]
  )

  // Plan 210 S10 (D10, D11): the stream follows the app in front, macOS only.
  const followSceneApply = useCallback<FollowSceneApply>(
    (sceneId, preferWindowId) =>
      applySavedSceneResult(sceneId, undefined, { preferWindowId, origin: 'follow' }),
    [applySavedSceneResult]
  )
  const followFrontAppEnabled = runtimeInfo?.platform === 'darwin'
  const followFrontAppWanted = followFrontAppEnabled && wsStatus === 'connected'
  const [FollowFrontApp, setFollowFrontApp] = useState<ComponentType<FollowFrontAppHost> | null>(
    null
  )
  useEffect(() => {
    if (!followFrontAppWanted || FollowFrontApp) return
    void loadFollowFrontApp()
      .then(({ FollowFrontAppController }) => setFollowFrontApp(() => FollowFrontAppController))
      .catch((error: unknown) => console.warn('[follow-front-app] load failed', error))
  }, [followFrontAppWanted, FollowFrontApp])
  const followFrontAppHost: FollowFrontAppHost = {
    enabled: followFrontAppEnabled,
    cloudScreenPublication: roomHoldsTheCamera(cloudStatus?.room),
    scenes: sceneLibrary.scenes,
    activeSceneId: activeSavedSceneId,
    sources: captureConfig.sources,
    sessionState: recording.state,
    orientation: layoutPresetOrientation(captureConfig.layout.layoutPreset),
    screenPrivacy: privacy.screenPrivacy,
    hideScreen: privacy.hideScreen,
    showScreen: privacy.showScreen,
    applyScene: followSceneApply,
    subscribeManualApply: subscribeManualSceneApply
  }

  const applyCameraPreset = useCallback(
    (patch: Partial<LayoutSettings>, options?: { toOrientation?: boolean }) => {
      sceneShortcutRequestedRef.current = null
      void requestCameraPresetTransaction(
        patch,
        options?.toOrientation ? { toOrientation: true } : undefined
      )
    },
    [requestCameraPresetTransaction]
  )
  const {
    readOnly: sceneLibraryReadOnly,
    insert: insertScenes,
    edit: editScene,
    move: moveScene,
    replace: replaceScene
  } = sceneLibrary
  const sceneLibraryActions = useMemo<SceneLibraryActions>(
    () => ({
      readOnly: sceneLibraryReadOnly,
      workingAudio,
      stored: storedScene,
      // The picker's front window is where an app's scene looks first (D5).
      add: (scenes, windowHints) => {
        Object.assign(sceneWindowHintsRef.current, windowHints)
        return insertScenes(scenes)
      },
      edit: (scene, windowHint) => {
        if (windowHint) sceneWindowHintsRef.current[scene.id] = windowHint
        return editScene(scene)
      },
      move: moveScene,
      replace: (scene) => {
        if (scene.visual.sources.app && scene.visual.sources.windowId)
          sceneWindowHintsRef.current[scene.id] = scene.visual.sources.windowId
        return replaceScene(scene)
      },
      listAppPreviews: async (params) => {
        if (!clientRef.current) throw offlineError()
        return clientRef.current.requestTyped('sources.app_previews', params)
      }
    }),
    [
      sceneLibraryReadOnly,
      storedScene,
      insertScenes,
      editScene,
      moveScene,
      replaceScene,
      workingAudio
    ]
  )

  // Plan 207 S4: "Your look" writes state only. The scene reload commits it
  // idle (`scene.load_from_capture_config` starts nothing and carries the
  // background), so no device opens while setup is open. The library sync
  // above sees the fingerprint already applied. Setup's changes start the
  // Studio with no undo history. Plan 231: the look goes on the first scene
  // with its layout (the scene on stream when none has it), and the default
  // scenes take its camera shape and background.
  // The look's helpers load when setup opens, so a choice is applied inside
  // its own press: React draws it before the next press. Applied a tick
  // later, a second choice 2 ms after the first rebuilt the look from the
  // one still drawn and undid the first.
  useEffect(() => {
    if (firstRunSetupOpen) warmFirstRunLook()
  }, [firstRunSetupOpen])
  const applyFirstRunLook = useCallback(
    (look: FirstRunLook): void => {
      if (firstRunLookWritesHeld(recordingRef.current)) {
        firstRunLookHoldRef.current = look
        setFirstRunLookHold(look)
        return
      }
      // The session that held an earlier look has ended: this write wins.
      if (firstRunLookHoldRef.current) {
        firstRunLookHoldRef.current = null
        setFirstRunLookHold(null)
      }
      withFirstRunLook(
        ({ firstRunBackgroundChoice, firstRunLookPatch, scenesWithFirstRunLook }) => {
          const current = captureConfigRef.current
          if (current.layout.arrangementMode === 'freeform') {
            noteLayoutLeavingFreeform(current.layout)
          }
          const next = firstRunLookPatch(current, look)
          latestRequestedLayoutRef.current = next.layout.layoutPreset
          setWorkingOrigin('builtin')
          const onStreamId =
            firstSceneWithLayout(
              storedScenes(),
              layoutPresetOrientation(next.layout.layoutPreset),
              next.layout.layoutPreset
            )?.id ?? activeSavedSceneIdRef.current
          // The scene coming on is not an edit of it; the library write below is.
          persistedWorkingRef.current = { sceneId: null, key: '', shows: null }
          activeSavedSceneIdRef.current = onStreamId
          setActiveSavedSceneId(onStreamId)
          setCaptureConfig((latest) => firstRunLookPatch(latest, look))
          const registry = backgroundRegistryRef.current
          const nextRegistry = firstRunBackgroundChoice(registry, look.liveBackgroundId)
          const background = effectiveSceneBackground(nextRegistry)
          if (onStreamId)
            editAllScenes((all) =>
              scenesWithFirstRunLook(all, {
                onStreamId,
                layout: normalizeSceneVisual({ layout: next.layout, sources: {}, background: null })
                  .layout,
                background: snapshotBackground(background)
              })
            )
          libraryBackgroundFingerprintRef.current = JSON.stringify(snapshotBackground(background))
          workingBackgroundRef.current = background
          setWorkingBackground(background)
          if (nextRegistry !== registry) setBackgroundRegistry(nextRegistry)
        }
      )
    },
    [editAllScenes, storedScenes, setBackgroundRegistry, setWorkingOrigin]
  )
  // A look held behind a running session lands when setup closes, through
  // the Studio's own transaction: one commit with the preset, the shape and
  // the background. It may open the layout's devices, as a Studio change does.
  useEffect(() => {
    if (firstRunSetupOpen) return
    const held = firstRunLookHoldRef.current
    if (!held) return
    firstRunLookHoldRef.current = null
    setFirstRunLookHold(null)
    void import('@/lib/first-run-look').then(
      ({ cameraShapeLayoutPatch, firstRunBackgroundChoice, firstRunLookPreset }) => {
        const registry = firstRunBackgroundChoice(
          backgroundRegistryRef.current,
          held.liveBackgroundId
        )
        void requestCameraPresetTransaction(
          {
            layoutPreset: firstRunLookPreset(held),
            ...cameraShapeLayoutPatch(held.cameraShape)
          },
          { backgroundOverride: effectiveSceneBackground(registry) }
        )
      }
    )
  }, [firstRunSetupOpen, requestCameraPresetTransaction])

  const switchSourceDeviceLive = useCallback(
    async (sourceKind: LiveSourceDeviceSwitchPending, sources: SourceSelection) => {
      if (roomHoldsTheCamera(cloudStatusRef.current?.room)) {
        const controls = roomControlsRef.current
        if (!controls || controls.snapshot.identity !== `host:${cloudStatusRef.current?.show?.id}`)
          throw new Error('The room is not connected.')
        if (sourceKind === 'microphone') {
          const microphone = deviceListRef.current.devices.find(
            (d) => d.kind === 'microphone' && d.id === sources.microphoneId
          )
          if (sources.microphoneId && !microphone)
            throw new Error('The selected microphone is unavailable.')
          await controls.setMicrophoneSelection(microphone?.id ?? null, microphone?.name ?? null)
          setCaptureConfig((current) => ({
            ...current,
            sources: mergeSourceKind(current.sources, sources, 'microphone')
          }))
          return
        }
        if (sourceKind !== 'camera') throw new Error('Use the room screen-share control.')
        const camera = deviceListRef.current.devices.find(
          (d) => d.kind === 'camera' && d.id === sources.cameraId
        )
        if (sources.cameraId && !camera) throw new Error('The selected camera is unavailable.')
        await controls.setCameraSelection(
          camera?.name ?? null,
          sources.cameraOff === true || !sources.cameraId,
          // Plan 258 S5 / 279 M1: the new camera's resolved background (plain,
          // stripped of stored metadata), before its settings reach the room,
          // so an effect camera or its twin never goes out raw.
          cameraBackgroundForRoom(
            sources.cameraId,
            deviceListRef.current.devices,
            settingsRef.current.cameraBackgrounds,
            sources.cameraName ?? camera?.name
          )
        )
        setCaptureConfig((current) => ({
          ...current,
          sources: mergeSourceKind(current.sources, sources, 'camera')
        }))
        return
      }
      const blocked = sourceSwitchReason(sourceKind)
      if (blocked) {
        // A refusal is "can't now", never an error (plan 174 S2.4).
        toast.warning(blocked, {
          id: 'source-switch-blocked',
          description: 'Try again in a second.'
        })
        return
      }
      if (sourceKind === 'capture') {
        // Plan 231 D2: a Screen pick changes the screen of the scene on
        // stream. It never leaves the scene, and a scene made for an app
        // shows the picked screen from now on.
        workingAppRef.current = undefined
        // Idle, the pick is the screen at once. A recording or livestream
        // confirms the switch first, and that commit saves it (D11).
        if (!sessionOwnsTransport(recordingRef.current))
          setSceneShows(activeSavedSceneIdRef.current, showsFromSources(visualSources(sources)))
      }
      if (!sessionOwnsTransport(recordingRef.current)) {
        // Pickers build `sources` from a render-time snapshot; merge only the
        // picked kind so a concurrent confirmation or reconcile is not undone.
        // A buffer-only Clips session is idle here: persist, then the source
        // effect stops the ring and reconcile re-arms it with the new pick.
        // A chained layout commit (Change screen… → No screen) must read
        // this pick even before React flushes the state update.
        captureConfigRef.current = {
          ...captureConfigRef.current,
          sources: mergeSourceKind(captureConfigRef.current.sources, sources, sourceKind)
        }
        setCaptureConfig((current) => {
          const next = {
            ...current,
            sources: mergeSourceKind(current.sources, sources, sourceKind)
          }
          captureConfigRef.current = next
          return next
        })
        if (sceneEditMode && sourceKind !== 'microphone') {
          await loadScene({
            sources: mergeSourceKind(captureConfigRef.current.sources, sources, sourceKind),
            layout: captureConfigRef.current.layout,
            video: captureConfigRef.current.video
          }).catch(reportError)
        }
        return
      }
      const deviceId =
        sourceKind === 'camera'
          ? sources.cameraId
          : sourceKind === 'microphone'
            ? sources.microphoneId
            : (sources.screenId ?? sources.windowId)
      if (sourceKind === 'camera') {
        // Plan 080 S4: the backend confirms only the device; the Off intent
        // is renderer state, so it must be recorded here to outlive the
        // session's end (reconcile would otherwise fill in the first camera).
        // Plan 213 E1: a pick ends the wish a stand-in was holding, the same way.
        setCaptureConfig((current) =>
          current.sources.cameraOff === sources.cameraOff &&
          current.sources.wantedCameraId === sources.wantedCameraId &&
          current.sources.wantedCameraName === sources.wantedCameraName
            ? current
            : {
                ...current,
                sources: {
                  ...current.sources,
                  cameraOff: sources.cameraOff,
                  wantedCameraId: sources.wantedCameraId,
                  wantedCameraName: sources.wantedCameraName
                }
              }
        )
      }
      if (sourceKind === 'capture') {
        // Plan 0002 (release test 146): the same for a screen set to None.
        setCaptureConfig((current) =>
          current.sources.captureOff === sources.captureOff &&
          current.sources.wantedScreenId === sources.wantedScreenId &&
          current.sources.wantedScreenName === sources.wantedScreenName &&
          current.sources.wantedScreenUuid === sources.wantedScreenUuid &&
          current.sources.wantedWindowId === sources.wantedWindowId &&
          current.sources.wantedWindowName === sources.wantedWindowName
            ? current
            : {
                ...current,
                sources: {
                  ...current.sources,
                  captureOff: sources.captureOff,
                  wantedScreenId: sources.wantedScreenId,
                  wantedScreenName: sources.wantedScreenName,
                  wantedScreenUuid: sources.wantedScreenUuid,
                  wantedWindowId: sources.wantedWindowId,
                  wantedWindowName: sources.wantedWindowName
                }
              }
        )
      }
      if (sourceKind === 'microphone') {
        // Plan 0027: the same for a microphone set to None.
        setCaptureConfig((current) =>
          current.sources.microphoneOff === sources.microphoneOff
            ? current
            : { ...current, sources: { ...current.sources, microphoneOff: sources.microphoneOff } }
        )
      }
      try {
        await sourceSelectionController.select(
          sourceKind,
          deviceId ?? null,
          currentProtectedOverlayWindowIds(),
          sourceKind === 'camera'
            ? sources.cameraName
            : sourceKind === 'microphone'
              ? sources.microphoneName
              : (sources.screenName ?? sources.windowName)
        )
      } catch (error) {
        reportError(error, { action: 'switch', object: 'the source' })
      }
    },
    [
      sourceSelectionController,
      sourceSwitchReason,
      loadScene,
      reportError,
      sceneEditMode,
      setSceneShows
    ]
  )

  const announcedSourceReturnsRef = useRef(new Set<string>())
  useEffect(() => {
    const sources = captureConfigRef.current.sources
    // A missing camera may be retried only after discovery finds it again.
    if (!cameraIsAvailable(sources.cameraId, deviceList.devices)) {
      nativePreviewCameraKeyRef.current = null
    }
    const returns =
      sourceStatusKnown &&
      !startRequestPending &&
      !stopRequestPending &&
      isActiveRecordingState(recording.state)
        ? returningSourceChoices(sources, deviceList.devices)
        : []
    const keys = new Set(returns.map(({ kind, device }) => `${kind}:${device.id}`))
    for (const old of announcedSourceReturnsRef.current) {
      // Used, or unplugged again: its entry goes.
      if (!keys.has(old)) withAppNotifications((app) => app.withdrawSourceReturn(old))
    }
    for (const { kind, device } of returns) {
      const key = `${kind}:${device.id}`
      if (announcedSourceReturnsRef.current.has(key)) continue
      const applyDevice = () => {
        const current = captureConfigRef.current.sources
        if (
          !returningSourceChoices(current, deviceListRef.current.devices).some(
            (choice) => choice.kind === kind && choice.device.id === device.id
          )
        )
          return
        const next =
          kind === 'camera'
            ? buildCameraSources(current, deviceListRef.current.devices, device.id)
            : buildCaptureSources(current, deviceListRef.current.devices, device.id)
        void switchSourceDeviceLive(kind, next).catch((error) => toastUserError(error))
      }
      const action = sourceReturnAction(
        { state: recording.state, replayOnly: recording.replayOnly },
        Boolean(sourceSwitchReason(kind))
      )
      if (action === 'wait') {
        keys.delete(key)
        continue
      }
      if (action === 'restore') {
        applyDevice()
        continue
      }
      // Plan 250: an entry behind the bell with Use it, open until the
      // device is used or unplugged again.
      withAppNotifications((app) => app.publishSourceReturn(key, device.name, applyDevice))
    }
    announcedSourceReturnsRef.current = keys
  }, [
    captureConfig.sources,
    deviceList,
    recording.state,
    recording.replayOnly,
    sourceStatusKnown,
    startRequestPending,
    stopRequestPending,
    sourceSwitchReason,
    switchSourceDeviceLive
  ])

  const ensureNativePreviewCamera = useCallback(async () => {
    if (!client || wsStatus !== 'connected') {
      return previewCameraStatusRef.current
    }

    if (
      firstRunSetupOpen ||
      runtimeInfo?.disableAutoPreview ||
      runtimeInfo?.disableAutoSourcePreview
    ) {
      return previewCameraStatusRef.current
    }

    if (runtimeInfo?.previewSmokeMode) {
      nativePreviewCameraKeyRef.current = null
      const status = await client.request<PreviewCameraStatus>('preview.camera.stop')
      applyPreviewCameraStatus(status)
      return status
    }

    const cameraId = captureConfig.sources.cameraId
    if (!cameraId) {
      nativePreviewCameraKeyRef.current = null
      const status = await client.request<PreviewCameraStatus>('preview.camera.stop')
      applyPreviewCameraStatus(status)
      return status
    }

    // Layout transactions own source retirement. In particular, screen-only keeps
    // the camera alive for a cancelable one-second grace so a rapid side-by-side
    // intent cannot race a renderer-authored stop/cold-start cycle.
    const presetUsesCamera = captureConfig.layout.layoutPreset !== 'screen-only'
    if (!presetUsesCamera) {
      return previewCameraStatusRef.current
    }

    const key = JSON.stringify({
      cameraId,
      width: captureConfig.video.width,
      height: captureConfig.video.height,
      fps: captureConfig.video.fps
    })
    const current = previewCameraStatusRef.current
    if (
      !cameraPreviewStartAllowed(
        cameraId,
        deviceListRef.current.devices,
        key,
        nativePreviewCameraKeyRef.current,
        current.state,
        current.cameraId
      )
    )
      return current

    const reply = await client.request<PreviewCameraStatus>('preview.camera.start', {
      sources: captureConfig.sources,
      layout: captureConfig.layout,
      video: captureConfig.video
    })
    nativePreviewCameraKeyRef.current = key
    const status = freshestPreviewCameraStatus(previewCameraStatusRef.current, reply)
    if (status === reply) applyPreviewCameraStatus(status)
    if (status.state === 'permission-needed') {
      const permissionReport = window.videorc?.reportPreviewPermissionRequired?.(
        'camera-required',
        status.message,
        previewWindowRef.current.supervisor.generation
      )
      void permissionReport?.catch((error: unknown) => {
        console.error('Preview camera permission status report failed:', error)
      })
    }
    return status
  }, [
    applyPreviewCameraStatus,
    captureConfig.layout,
    captureConfig.sources,
    captureConfig.video,
    client,
    firstRunSetupOpen,
    runtimeInfo?.disableAutoPreview,
    runtimeInfo?.disableAutoSourcePreview,
    runtimeInfo?.previewSmokeMode,
    wsStatus
  ])

  const ensureNativePreviewScreen = useCallback(async () => {
    if (!client || wsStatus !== 'connected') {
      return previewScreenStatusRef.current
    }

    if (
      firstRunSetupOpen ||
      runtimeInfo?.disableAutoPreview ||
      runtimeInfo?.disableAutoSourcePreview
    ) {
      return previewScreenStatusRef.current
    }

    if (runtimeInfo?.previewSmokeMode) {
      nativePreviewScreenKeyRef.current = null
      const status = await client.request<PreviewScreenStatus>('preview.screen.stop')
      applyPreviewScreenStatus(status)
      return status
    }

    const sourceId = captureConfig.sources.windowId ?? captureConfig.sources.screenId
    const sourceKind = captureConfig.sources.windowId
      ? 'window'
      : captureConfig.sources.screenId
        ? 'screen'
        : null
    if (!sourceId || !sourceKind) {
      nativePreviewScreenKeyRef.current = null
      const status = await client.request<PreviewScreenStatus>('preview.screen.stop')
      applyPreviewScreenStatus(status)
      return status
    }

    // A scene that draws no screen leaves its retained owner alone, including
    // vertical and freeform layouts. Explicit Off above still stops it.
    if (!layoutShowsScreen(captureConfig.layout)) {
      return previewScreenStatusRef.current
    }

    const blockedStatus = selectedPreviewScreenBlockedStatus(
      captureConfig.sources,
      deviceListRef.current.devices
    )
    if (blockedStatus) {
      nativePreviewScreenKeyRef.current = null
      await client.request<PreviewScreenStatus>('preview.screen.stop')
      applyPreviewScreenStatus(blockedStatus)
      if (blockedStatus.state === 'permission-needed') {
        const permissionReport = window.videorc?.reportPreviewPermissionRequired?.(
          'screen-recording-required',
          blockedStatus.message,
          previewWindowRef.current.supervisor.generation
        )
        void permissionReport?.catch((error: unknown) => {
          console.error('Preview screen permission status report failed:', error)
        })
      }
      return blockedStatus
    }

    const protectedOverlayWindowIds = await currentProtectedOverlayWindowIds()
    const key = JSON.stringify({
      sourceId,
      sourceKind,
      width: captureConfig.video.width,
      height: captureConfig.video.height,
      fps: captureConfig.video.fps,
      protectedOverlayWindowIds
    })
    const current = previewScreenStatusRef.current
    if (
      nativePreviewScreenKeyRef.current === key &&
      current.sourceId === sourceId &&
      current.sourceKind === sourceKind &&
      (current.state === 'starting' || current.state === 'live')
    ) {
      return current
    }

    const status = await client.request<PreviewScreenStatus>('preview.screen.start', {
      sources: captureConfig.sources,
      video: captureConfig.video,
      protectedOverlayWindowIds
    })
    nativePreviewScreenKeyRef.current =
      status.state === 'failed' || status.state === 'source-missing' ? null : key
    applyPreviewScreenStatus(status)
    if (status.state === 'permission-needed') {
      const permissionReport = window.videorc?.reportPreviewPermissionRequired?.(
        'screen-recording-required',
        status.message,
        previewWindowRef.current.supervisor.generation
      )
      void permissionReport?.catch((error: unknown) => {
        console.error('Preview screen permission status report failed:', error)
      })
    }
    return status
  }, [
    applyPreviewScreenStatus,
    captureConfig.sources,
    captureConfig.layout,
    captureConfig.video,
    client,
    firstRunSetupOpen,
    runtimeInfo?.disableAutoPreview,
    runtimeInfo?.disableAutoSourcePreview,
    runtimeInfo?.previewSmokeMode,
    wsStatus
  ])

  // `unasked`: the Studio opened the preview itself (at launch), not a press.
  const refreshPreview = useCallback(
    async (options: { unasked?: boolean } = {}) => {
      if (!client || wsStatus !== 'connected') {
        return
      }

      if (nativePreviewSurfaceEnabled) {
        const cameraStatus = await ensureNativePreviewCamera()
        const screenStatus = await ensureNativePreviewScreen()
        const permissionStatus =
          screenStatus.state === 'permission-needed'
            ? screenStatus
            : cameraStatus.state === 'permission-needed'
              ? cameraStatus
              : null
        if (permissionStatus) {
          setPreviewLoading(false)
          setPreviewUrl(null)
          setPreviewLiveStatus({
            state: 'unavailable',
            source: 'unavailable',
            transport: 'unavailable',
            backing: 'none',
            message: permissionStatus.message ?? 'Permission is required before preview can run.'
          })
          return
        }
        const activeSourceStatus = screenStatus.state === 'live' ? screenStatus : cameraStatus
        setPreviewLoading(false)
        setPreviewUrl(null)
        setPreviewLiveStatus({
          state: 'live',
          source: 'idle-preview',
          transport: 'electron-proof-surface',
          backing: 'electron-browser-window',
          targetFps: activeSourceStatus.targetFps || previewSurfaceStatusRef.current.targetFps,
          width: (activeSourceStatus.width ?? previewSurfaceStatusRef.current.width) || undefined,
          height:
            (activeSourceStatus.height ?? previewSurfaceStatusRef.current.height) || undefined,
          message:
            screenStatus.state === 'live'
              ? 'Screen source is live on the preview surface.'
              : cameraStatus.state === 'live'
                ? 'Camera source is live on the preview surface.'
                : (screenStatus.message ??
                  cameraStatus.message ??
                  'Preview surface proof mode is active.')
        })
        return
      }

      if (previewRequestPending.current) {
        previewRefreshQueued.current = true
        return
      }

      try {
        previewRequestPending.current = true
        setPreviewLoading(true)
        const status = await client.request<PreviewLiveStatus>('preview.live.start', {
          sources: captureConfig.sources,
          layout: captureConfig.layout,
          video: captureConfig.video
        })
        applyPreviewLiveStatus(status)
      } catch (error) {
        ;(options.unasked ? reportUnasked : reportError)(error)
        setPreviewLiveStatus({
          state: 'unavailable',
          source: 'unavailable',
          transport: 'unavailable',
          backing: 'none',
          message: error instanceof Error ? error.message : 'Live preview failed.'
        })
        setPreviewUrl(null)
      } finally {
        previewRequestPending.current = false
        setPreviewLoading(false)
        if (previewRefreshQueued.current) {
          previewRefreshQueued.current = false
          setPreviewRefreshNonce((current) => current + 1)
        }
      }
    },
    [
      applyPreviewLiveStatus,
      captureConfig.layout,
      captureConfig.sources,
      captureConfig.video,
      client,
      ensureNativePreviewCamera,
      ensureNativePreviewScreen,
      nativePreviewSurfaceEnabled,
      reportError,
      reportUnasked,
      wsStatus
    ]
  )

  const syncNativePreviewSurfaceBounds = useCallback(
    async (bounds: PreviewSurfaceBounds, generation?: number) => {
      const generationIsCurrent = (candidate: number | undefined): boolean =>
        nativePreviewSurfaceSyncCanCommit(previewWindowRef.current, candidate)
      if (!nativePreviewSurfaceEnabled || !client || wsStatus !== 'connected') {
        return
      }
      if (!window.videorc?.createNativePreviewSurface) {
        return
      }
      // The explicit session ref is the lifecycle authority. A cached live
      // renderer status may outlive close teardown; treating that stale status
      // as an existing backend session turns reopen into update_bounds instead
      // of create and leaves the compositor stopped.
      const surfaceAlreadyCreated = nativePreviewSurfaceCreatedRef.current
      if (
        surfaceAlreadyCreated &&
        !previewSurfaceBoundsChanged(nativePreviewSurfaceLastSyncedBoundsRef.current, bounds)
      ) {
        return
      }
      nativePreviewSurfaceBoundsPendingRef.current = bounds
      nativePreviewSurfaceBoundsPendingGenerationRef.current = generation
      if (nativePreviewSurfaceBoundsSyncInFlightRef.current) {
        return
      }

      nativePreviewSurfaceBoundsSyncInFlightRef.current = true
      try {
        while (nativePreviewSurfaceBoundsPendingRef.current) {
          const nextBounds: PreviewSurfaceBounds = nativePreviewSurfaceBoundsPendingRef.current
          const nextGeneration = nativePreviewSurfaceBoundsPendingGenerationRef.current
          nativePreviewSurfaceBoundsPendingRef.current = null
          nativePreviewSurfaceBoundsPendingGenerationRef.current = undefined
          if (!generationIsCurrent(nextGeneration)) {
            continue
          }
          const current = previewSurfaceStatusRef.current
          const surfaceAlreadyCreated = nativePreviewSurfaceCreatedRef.current
          if (
            surfaceAlreadyCreated &&
            !previewSurfaceBoundsChanged(
              nativePreviewSurfaceLastSyncedBoundsRef.current,
              nextBounds
            )
          ) {
            continue
          }
          const surfaceSource = captureConfig.sources.windowId
            ? 'window'
            : captureConfig.sources.screenId
              ? 'screen'
              : captureConfig.sources.cameraId
                ? 'camera'
                : 'synthetic'
          // Main is the sole live placement writer. Renderer reports the latest
          // bounds to backend telemetry/lifecycle state, but never sends movement to
          // the native host directly or replays the backend's delayed bounds echo.
          let backendStatus: PreviewSurfaceStatus
          try {
            backendStatus = surfaceAlreadyCreated
              ? await client.request<PreviewSurfaceStatus>('preview.surface.update_bounds', {
                  bounds: nextBounds
                })
              : await client.request<PreviewSurfaceStatus>('preview.surface.create', {
                  bounds: nextBounds,
                  // Plan 257 S3: Linux composes no Preview pixels, so its
                  // ticks are status only; 30 matches the sources.
                  targetFps: permissionPlatformRef.current === 'linux' ? 30 : 60,
                  source: surfaceSource
                })
          } catch (error) {
            // Background bounds sync is latest-wins maintenance. A busy
            // surface, a full lane, or an outcome-unknown timeout is
            // retryable: restore the pending bounds so the periodic window
            // reconciler re-drives them, and stay silent — the 2026-08-27
            // live incident surfaced exactly these as alarming error toasts
            // mid-stream while the backend healed itself. Anything else is a
            // real failure and still propagates to reportError.
            if (isRetryableBackgroundSurfaceSyncError(error)) {
              if (
                generationIsCurrent(nextGeneration) &&
                nativePreviewSurfaceBoundsPendingRef.current === null
              ) {
                nativePreviewSurfaceBoundsPendingRef.current = nextBounds
                nativePreviewSurfaceBoundsPendingGenerationRef.current = nextGeneration
              }
              // Stay inside the single-flight loop: a window event may never
              // arrive to re-drive a stale-bounds retry, so pace and go again.
              // Generation checks end the loop naturally when the surface is
              // torn down or replaced.
              await new Promise((resolveRetry) => setTimeout(resolveRetry, 1500))
              continue
            }
            throw error
          }
          if (!surfaceAlreadyCreated) {
            nativePreviewCompositorSuppressedPresentsRef.current = 0
            resetNativePreviewCompositorTiming()
          }
          // Backend host commands carry privileged native-window lifecycle work.
          // Electron main drains them with the admin credential, drops delayed
          // placement echoes, and applies create/destroy for this generation.
          // The renderer-scoped socket must never request this admin method.
          const hostStatus = window.videorc.drainNativePreviewHostCommands
            ? await window.videorc.drainNativePreviewHostCommands(nextGeneration)
            : !surfaceAlreadyCreated
              ? await window.videorc.createNativePreviewSurface(nextBounds, nextGeneration)
              : window.videorc.getNativePreviewSurfaceStatus
                ? await window.videorc.getNativePreviewSurfaceStatus()
                : current
          if (!generationIsCurrent(nextGeneration)) {
            continue
          }
          if (nativePreviewSurfaceSyncNeedsCreate(surfaceAlreadyCreated, backendStatus.state)) {
            // A close teardown can finish while an older bounds request is in
            // flight. If that stale request observed the old renderer ref, the
            // backend truth wins and this same latest bounds becomes a create.
            nativePreviewSurfaceCreatedRef.current = false
            nativePreviewSurfaceLastSyncedBoundsRef.current = null
            nativePreviewSurfaceBoundsPendingRef.current = nextBounds
            nativePreviewSurfaceBoundsPendingGenerationRef.current = nextGeneration
            continue
          }
          nativePreviewSurfaceCreatedRef.current = backendStatus.state === 'live'
          const backendStatusAfterHostDrain = { ...backendStatus, pendingHostCommandCount: 0 }
          const surfaceStatus = mergePreviewSurfaceHostStatus(
            backendStatusAfterHostDrain,
            hostStatus
          )
          nativePreviewSurfaceLastSyncedBoundsRef.current = nextBounds
          applyPreviewSurfaceStatus(surfaceStatus)
          setPreviewLiveStatus({
            state: 'live',
            source: 'idle-preview',
            transport: surfaceStatus.transport,
            backing: surfaceStatus.backing,
            targetFps: surfaceStatus.targetFps,
            width: surfaceStatus.width,
            height: surfaceStatus.height,
            message:
              surfaceStatus.transport === 'native-surface'
                ? 'Native preview surface is active.'
                : 'Preview surface proof mode is active.'
          })
          setPreviewUrl(null)
          setPreviewLoading(false)
        }
      } finally {
        nativePreviewSurfaceBoundsSyncInFlightRef.current = false
      }
    },
    [
      applyPreviewSurfaceStatus,
      captureConfig.sources.cameraId,
      captureConfig.sources.screenId,
      captureConfig.sources.windowId,
      client,
      nativePreviewSurfaceEnabled,
      resetNativePreviewCompositorTiming,
      wsStatus
    ]
  )

  // --- Detached preview window --------------------------------------------------
  // Main owns the window and is the placement authority; the renderer creates and
  // tears down the backend preview surface session from this state.
  const [previewWindow, setPreviewWindow] = useState<PreviewWindowState>({
    open: false,
    visible: false,
    contentBounds: null,
    scaleFactor: 1,
    screenHeight: 0,
    alwaysOnTop: false,
    mode: 'floating',
    dockEpoch: 0,
    dockHiddenReason: null,
    dockSlot: null,
    supervisor: idlePreviewSupervisorState()
  })
  const previewWindowRef = useRef(previewWindow)
  previewWindowRef.current = previewWindow
  const previewWindowSurfaceActiveRef = useRef(false)

  // Window-state EVENTS are an optimization; the periodic pull is the truth.
  // A lost IPC event (HMR reload, listener not yet registered at auto-restore)
  // previously left the backend session uncreated — open window, dark preview,
  // compositor never started. The reconciler heals that within one tick.
  useEffect(() => {
    let cancelled = false
    const reconcile = async (): Promise<void> => {
      const fresh = await window.videorc?.getPreviewWindowState?.()
      if (!fresh || cancelled) {
        return
      }
      setPreviewWindow((current) => {
        // Force a re-drive when the window is open but the surface session was
        // never created (a swallowed create attempt) even if state looks equal.
        if (fresh.open && !nativePreviewSurfaceCreatedRef.current) {
          return { ...fresh }
        }
        return JSON.stringify(current) === JSON.stringify(fresh) ? current : fresh
      })
    }
    void reconcile()
    const timer = window.setInterval(() => {
      void reconcile()
    }, 4000)
    const unsubscribe = window.videorc?.onPreviewWindowState?.((state) => setPreviewWindow(state))
    return () => {
      cancelled = true
      window.clearInterval(timer)
      unsubscribe?.()
    }
  }, [wsStatus])

  // Frame polling serves only the Electron proof surface. It is redundant
  // during a recording when the platform's canonical native presenter owns
  // pixels. A closed window always suppresses polling — UI rewrite U2.
  const syncFramePollingSuppression = useCallback(() => {
    if (
      !nativePreviewSurfaceEnabled ||
      !window.videorc?.setNativePreviewSurfaceFramePollingSuppressed
    ) {
      return
    }
    const recordingActive = isActiveRecordingState(recordingRef.current.state)
    const generation = previewWindowRef.current.supervisor.generation
    const suppress = nativePreviewFramePollingShouldSuppress({
      recordingActive,
      windowOpen: previewWindowRef.current.open,
      platform: runtimeInfo?.platform ?? 'darwin',
      generation,
      status: previewSurfaceStatusRef.current
    })
    // The polling profile ignores a Clips-only session; suppression above
    // still reads it as recording (macOS keeps its native presenter alone).
    const profileRecording = nativePreviewProofPollingRecording(
      recordingActive,
      recordingRef.current.replayOnly
    )
    const requestKey = nativePreviewFramePollingRequestKey({
      generation,
      suppress,
      recordingActive: profileRecording
    })
    if (nativePreviewFramePollingRequestKeyRef.current === requestKey) {
      return
    }
    nativePreviewFramePollingRequestKeyRef.current = requestKey
    void window.videorc
      .setNativePreviewSurfaceFramePollingSuppressed(suppress, generation, profileRecording)
      .then((status) => {
        if (
          nativePreviewFramePollingResponseCanCommit({
            requestKey,
            currentRequestKey: nativePreviewFramePollingRequestKeyRef.current,
            requestGeneration: generation,
            currentGeneration: previewWindowRef.current.supervisor.generation
          })
        ) {
          applyPreviewSurfaceStatus(status)
        }
      })
      .catch((error: unknown) => {
        if (nativePreviewFramePollingRequestKeyRef.current === requestKey) {
          nativePreviewFramePollingRequestKeyRef.current = null
        }
        console.error('Native preview frame-polling suppression failed:', error)
      })
  }, [applyPreviewSurfaceStatus, nativePreviewSurfaceEnabled, runtimeInfo?.platform])

  syncFramePollingSuppressionRef.current = syncFramePollingSuppression

  // Closing the preview window must cost nothing: tear the surface session down
  // (helper window, proof window, backend session) instead of merely hiding it.
  const teardownDetachedPreviewSurface = useCallback(
    async (generation?: number) => {
      const generationIsCurrent = (): boolean =>
        generation === undefined || previewWindowRef.current.supervisor.generation === generation
      nativePreviewSurfaceCreatedRef.current = false
      nativePreviewSurfaceLastSyncedBoundsRef.current = null
      nativePreviewSurfaceBoundsPendingRef.current = null
      nativePreviewSurfaceBoundsPendingGenerationRef.current = undefined
      try {
        const hostStatus = window.videorc?.applyNativePreviewHostCommands
          ? await window.videorc.applyNativePreviewHostCommands([{ kind: 'destroy' }], generation)
          : null
        const backendStatus =
          generationIsCurrent() && clientRef.current && wsStatusRef.current === 'connected'
            ? await clientRef.current.request<PreviewSurfaceStatus>('preview.surface.destroy')
            : null
        if (!generationIsCurrent()) {
          return
        }
        const status =
          backendStatus && hostStatus
            ? mergePreviewSurfaceHostStatus(backendStatus, hostStatus)
            : (backendStatus ?? hostStatus)
        if (status) {
          applyPreviewSurfaceStatus(status)
        }
      } catch (error) {
        console.error('Detached preview surface teardown failed:', error)
      }
    },
    [applyPreviewSurfaceStatus]
  )

  useEffect(() => {
    if (!nativePreviewSurfaceEnabled || runtimeInfo?.disableAutoPreview) {
      return
    }
    syncFramePollingSuppression()
    if (previewWindow.open && previewWindow.contentBounds) {
      const contentBounds = previewWindow.contentBounds
      const bounds: PreviewSurfaceBounds = {
        screenX: contentBounds.x,
        screenY: contentBounds.y,
        width: contentBounds.width,
        height: contentBounds.height,
        scaleFactor: previewWindow.scaleFactor,
        screenHeight: previewWindow.screenHeight > 0 ? previewWindow.screenHeight : undefined,
        clipX: contentBounds.x,
        clipY: contentBounds.y,
        clipWidth: contentBounds.width,
        clipHeight: contentBounds.height,
        visible: previewWindow.visible
      }
      previewWindowSurfaceActiveRef.current = true
      // The Preview window's surface follows the window on its own (and is
      // restored at launch): a failure is an entry, never a toast.
      void syncNativePreviewSurfaceBounds(bounds, previewWindow.supervisor.generation).catch(
        reportUnasked
      )
      return
    }
    if (!previewWindow.open && previewWindowSurfaceActiveRef.current) {
      previewWindowSurfaceActiveRef.current = false
      void teardownDetachedPreviewSurface(previewWindow.supervisor.generation)
    }
  }, [
    nativePreviewSurfaceEnabled,
    previewWindow,
    reportUnasked,
    runtimeInfo?.disableAutoPreview,
    syncFramePollingSuppression,
    syncNativePreviewSurfaceBounds,
    teardownDetachedPreviewSurface
  ])

  const openPreviewWindow = useCallback(async () => {
    const next = await window.videorc?.openPreviewWindow?.()
    if (next) {
      setPreviewWindow(next)
    }
  }, [])

  const closePreviewWindow = useCallback(async () => {
    const next = await window.videorc?.closePreviewWindow?.()
    if (next) {
      setPreviewWindow(next)
    }
  }, [])

  const togglePreviewWindow = useCallback(async () => {
    const next = await window.videorc?.togglePreviewWindow?.()
    if (next) {
      setPreviewWindow(next)
    }
  }, [])

  // Plan 203 S5: no Preview window beside first-run setup. Main restores the
  // window at launch before the renderer decides, so setup closes it through
  // the same call as the Preview hint and opens it again when setup leaves, only if it
  // closed it.
  const reopenPreviewAfterSetupRef = useRef(false)
  useEffect(() => {
    if (firstRunSetupOpen) {
      if (!previewWindow.open) return
      reopenPreviewAfterSetupRef.current = true
      void closePreviewWindow()
      return
    }
    if (!reopenPreviewAfterSetupRef.current) return
    reopenPreviewAfterSetupRef.current = false
    void openPreviewWindow()
  }, [closePreviewWindow, firstRunSetupOpen, openPreviewWindow, previewWindow.open])

  // Plan 224 D7 (C-G5): the native Preview shows the backend's program, which
  // is not the show while the room is open; the Show stage replaces it. The
  // docked slot and the detached window close when the room opens and come
  // back when it closes, only if the room closed them (the first-run rule
  // above; the dock reporter sees one unmount and one mount).
  const talkShowRoomOpen = cloudStatus?.room?.phase === 'open' || smokeTalkShowRoomOpen
  const reopenPreviewAfterRoomRef = useRef(false)
  useEffect(() => {
    if (talkShowRoomOpen) {
      if (!previewWindow.open) return
      reopenPreviewAfterRoomRef.current = true
      void closePreviewWindow()
      return
    }
    if (!reopenPreviewAfterRoomRef.current) return
    reopenPreviewAfterRoomRef.current = false
    void openPreviewWindow()
  }, [closePreviewWindow, openPreviewWindow, previewWindow.open, talkShowRoomOpen])

  // Plan 224 C-G6: while the room is open, Record and Go Live stay the same
  // buttons and work through the room. The cloud recording and the runner's
  // legs project into the recording-state view the transport, the pill and
  // the clocks already read (`talkShowSessionView`); the start and stop
  // paths fork below. The on-air start is taken once from the runner's
  // clock so the transport's clock never jitters with a status tick.
  const talkShowRoomOpenRef = useRef(false)
  talkShowRoomOpenRef.current = talkShowRoomOpen
  const talkShowLive = cloudStatus?.room?.phase === 'open' && cloudStatus.room.live === true
  const talkShowShowId = cloudStatus?.show?.id ?? null
  const [talkShowLiveStartedAt, setTalkShowLiveStartedAt] = useState<string | null>(null)
  useEffect(() => {
    setTalkShowLiveStartedAt(
      talkShowLive ? talkShowLiveStartedAtFrom(cloudStatusRef.current, Date.now()) : null
    )
  }, [talkShowLive, talkShowShowId])
  const talkShowSession = useMemo(
    () => talkShowSessionView(cloudStatus, talkShowLiveStartedAt),
    [cloudStatus, talkShowLiveStartedAt]
  )
  const talkShowSessionRef = useRef(talkShowSession)
  talkShowSessionRef.current = talkShowSession
  // The runner's legs are the session's destinations while the room is on
  // air (the Session inspector's rows); nothing else feeds them in a talk show.
  const talkShowLegs = cloudStatus?.legs
  useEffect(() => {
    if (talkShowLive) setStreamTargets(talkShowLegs ?? [])
    else if (talkShowRoomOpen) setStreamTargets([])
  }, [talkShowLegs, talkShowLive, talkShowRoomOpen])

  const setPreviewWindowAlwaysOnTop = useCallback(async (alwaysOnTop: boolean) => {
    const next = await window.videorc?.setPreviewWindowAlwaysOnTop?.(alwaysOnTop)
    if (next) {
      setPreviewWindow(next)
    }
  }, [])

  const setPreviewWindowMode = useCallback(async (mode: PreviewWindowMode) => {
    const next = await window.videorc?.setPreviewWindowMode?.(mode)
    if (next) {
      setPreviewWindow(next)
    }
  }, [])

  // --- Detached Notes window ---------------------------------------------------
  // Internal only until the recording artifact smoke proves capture invisibility.
  const [notesWindow, setNotesWindow] = useState<NotesWindowState>(idleNotesWindowState)

  useEffect(() => {
    let cancelled = false
    const reconcile = async (): Promise<void> => {
      const fresh = await window.videorc?.getNotesWindowState?.()
      if (!fresh || cancelled) {
        return
      }
      setNotesWindow((current) =>
        JSON.stringify(current) === JSON.stringify(fresh) ? current : fresh
      )
    }
    void reconcile()
    const unsubscribe = window.videorc?.onNotesWindowState?.((state) => setNotesWindow(state))
    return () => {
      cancelled = true
      unsubscribe?.()
    }
  }, [runtimeInfo?.notesWindowEnabled])

  const openNotesWindow = useCallback(async () => {
    await window.videorc?.openNotesWindow?.()
  }, [])

  const closeNotesWindow = useCallback(async () => {
    await window.videorc?.closeNotesWindow?.()
  }, [])

  const setNotesWindowAlwaysOnTop = useCallback(async (alwaysOnTop: boolean) => {
    await window.videorc?.setNotesWindowAlwaysOnTop?.(alwaysOnTop)
  }, [])

  // The exclusion list's identity: Notes while open, and the Stream Manager
  // while open and hidden from stream (plan 215 C2). A change re-sends the
  // screen start, which the backend applies to the running capture in place.
  const protectedOverlayKey = useMemo(
    () =>
      protectedOverlayWindowIdsFromOverlayWindows(
        notesWindow,
        streamManagerProtectedOverlayWindow(commentsWindow)
      ).join(','),
    [notesWindow, commentsWindow]
  )

  useEffect(() => {
    if (
      !notesWindow.open ||
      !isActiveRecordingState(recording.state) ||
      runtimeInfo?.notesWindowRecordingOverlayAllowed
    ) {
      return
    }
    void window.videorc?.closeNotesWindow?.().then(() => {
      console.warn('[notes] closed for the recording: VIDEORC_NOTES_RECORDING_OVERLAY=0')
      withAppNotifications((app) =>
        app.publishAppNews(
          'notes-closed-for-recording',
          'Notes closed for this recording',
          'Videorc closed them so they stay out of the recording.'
        )
      )
    })
  }, [notesWindow.open, recording.state, runtimeInfo?.notesWindowRecordingOverlayAllowed])

  // Plan 215 D6: with Hide from stream on, the window is out of the capture
  // (macOS: our filter; Windows: content protection, which `protected`
  // already says), so it stays open through the recording.
  const commentsWindowHiddenFromStream =
    commentsWindow.hiddenFromStream && commentsWindow.hideFromStreamMethod !== 'unsupported'
  useEffect(() => {
    if (
      !commentsWindow.open ||
      commentsWindow.protected ||
      commentsWindowHiddenFromStream ||
      !isActiveRecordingState(recording.state) ||
      runtimeInfo?.commentsWindowRecordingOverlayAllowed
    ) {
      return
    }
    void window.videorc?.closeCommentsWindow?.().then(() => {
      console.warn(
        '[stream-manager] closed for the recording: no capture protection and VIDEORC_COMMENTS_RECORDING_OVERLAY=0'
      )
      withAppNotifications((app) =>
        app.publishAppNews(
          'chat-closed-for-recording',
          `${WINDOW_NAMES.streamManager} closed for this recording`,
          'Videorc closed it so your chat stays out of the recording.'
        )
      )
    })
  }, [
    commentsWindow.open,
    commentsWindow.protected,
    commentsWindowHiddenFromStream,
    recording.state,
    runtimeInfo?.commentsWindowRecordingOverlayAllowed
  ])

  useEffect(() => {
    const current = previewScreenStatusRef.current
    if (current.state !== 'starting' && current.state !== 'live') {
      return
    }
    nativePreviewScreenKeyRef.current = null
    void ensureNativePreviewScreen()
  }, [ensureNativePreviewScreen, protectedOverlayKey])

  // The preview window is locked to the OUTPUT aspect ratio — the user can never
  // squeeze or stretch what they will record/stream.
  useEffect(() => {
    void window.videorc?.setPreviewWindowAspectRatio?.(
      captureConfig.video.width,
      captureConfig.video.height
    )
  }, [captureConfig.video.width, captureConfig.video.height])

  const syncNativePreviewSurfaceCompositor = useCallback(async () => {
    if (!nativePreviewSurfaceEnabled || !client || wsStatus !== 'connected') {
      return
    }

    // Scene contents and source readiness now come only from the backend commit.
    // This hook may re-present committed compositor truth, but it must never author
    // another native-surface scene with the same revision and different contents.
    const committed = nativePreviewCommittedSceneRef.current
    const committedStatus = committed?.compositorStatus ?? null
    const compositorStatus = committedStatus ?? (await client.requestTyped('compositor.status'))
    const revision = compositorStatus.sceneRevision
    if (typeof revision !== 'number') {
      return
    }
    const renderedStatus = await waitForRenderedCompositorSceneRevision(
      client,
      revision,
      compositorStatus,
      { linuxCpuProof: runtimeInfo?.platform === 'linux' }
    )
    if (
      !compositorStatusCanDriveProofScene(renderedStatus, revision, {
        linuxCpuProof: runtimeInfo?.platform === 'linux'
      })
    ) {
      return
    }
    const proofOwner = nativePreviewSceneProofPresentationOwner({
      mainPumpActive: mainPumpActiveRef.current,
      statusReaderAvailable: Boolean(window.videorc?.getNativePreviewSurfaceStatus),
      rendererUpdaterAvailable: Boolean(window.videorc?.updateNativePreviewSurfaceCompositor)
    })
    if (proofOwner === 'main-pump') {
      const status = await waitForNativePreviewSurfaceSceneRevision(
        revision,
        runtimeInfo?.platform ?? 'darwin'
      )
      if (status) {
        applyPreviewSurfaceStatus(status)
      }
      return
    }
    if (proofOwner === 'renderer-fallback' && window.videorc.updateNativePreviewSurfaceCompositor) {
      const status = await window.videorc.updateNativePreviewSurfaceCompositor(renderedStatus)
      applyPreviewSurfaceStatus({
        ...status,
        framesRendered: Math.max(
          status.framesRendered,
          previewSurfaceStatusRef.current.framesRendered
        )
      })
      return
    }
  }, [
    applyPreviewSurfaceStatus,
    client,
    nativePreviewSurfaceEnabled,
    runtimeInfo?.platform,
    wsStatus
  ])

  useEffect(() => {
    if (!nativePreviewSurfaceEnabled) {
      return
    }
    void syncNativePreviewSurfaceCompositor().catch((error: unknown) => {
      console.error('Native preview compositor sync failed:', error)
    })
  }, [nativePreviewSurfaceEnabled, syncNativePreviewSurfaceCompositor])

  // First-frame healing ladder: main asks for a scene re-commit when the
  // compositor holds a stale/foreign scene (backend-owned revisions displace it).
  useEffect(() => {
    if (!nativePreviewSurfaceEnabled) {
      return
    }
    const unsubscribe = window.videorc?.onPreviewSceneResyncRequest?.(() => {
      void syncNativePreviewSurfaceCompositor().catch((error: unknown) => {
        console.error('Native preview compositor resync failed:', error)
      })
    })
    return () => unsubscribe?.()
  }, [nativePreviewSurfaceEnabled, syncNativePreviewSurfaceCompositor])

  const importScreenSelections = useCallback(
    async (authorize: (api: VideorcApi) => Promise<ResourceSelection[]>) => {
      if (!client || wsStatus !== 'connected') {
        toastOffline()
        return
      }
      if (!window.videorc) {
        console.warn('[takeovers] no image import in this renderer')
        return
      }

      // The reliable list event wins over a late reply (including deletion
      // from another window). Never refresh/reapply the active takeover.
      const { createTakeoverImporter, runTakeoverBatch } = await loadTakeoverImport()
      if (clientRef.current !== client) return
      let revision = 0
      await runTakeoverBatch((screenImporter.current ??= createTakeoverImporter()), {
        authorize: () => {
          setLastError(null)
          return authorize(window.videorc)
        },
        importImage: (selection) => {
          revision = screenListEventRevision.current
          return client.request<StreamScreen>('screens.importImage', {
            sourceCapability: selection.capabilityId
          })
        },
        isCurrent: () => clientRef.current === client && wsStatusRef.current === 'connected',
        onPhase: setScreenImportPhase,
        onPending: setPendingScreenImports,
        onImported: (screen) => {
          if (screenListEventRevision.current !== revision) return
          setScreens((current) =>
            [...(current ?? []).filter((item) => item.id !== screen.id), screen].sort(
              (a, b) => a.sortOrder - b.sortOrder
            )
          )
        },
        report: reportError,
        release: (capabilityIds) => window.videorc?.releaseScreenImages?.(capabilityIds)
      })
    },
    [client, reportError, wsStatus]
  )

  const importScreenImages = useCallback(
    () => importScreenSelections((api) => api.pickScreenImages()),
    [importScreenSelections]
  )

  const importDroppedScreenImages = useCallback(
    (files: File[]) => importScreenSelections((api) => api.authorizeDroppedScreenImages(files)),
    [importScreenSelections]
  )

  // Banners (plan 186). A refusal ("Four banners are showing. Hide one
  // first.") is a warning with the backend's sentence; anything else is the
  // usual failure. Show, hide and a place never toast success: the picture
  // is the confirmation.
  const reportBannerError = useCallback(
    (error: unknown, context: UserErrorContext) => {
      void loadBannerRules().then(
        ({ bannerRefusalError }) => {
          const refusal = bannerRefusalError(error)
          if (refusal) toastUserError(refusal, context, { id: 'banner-refusal' })
          else reportError(error, context)
        },
        () => reportError(error, context)
      )
    },
    [reportError]
  )

  /**
   * One banner call on the live connection. Its reply commits unless a
   * `banners.changed` overtook it; null after a failure, which has said so.
   */
  const runBannerCommand = useCallback(
    async <T,>(
      context: UserErrorContext,
      command: (active: BackendClient) => Promise<T>,
      commit: (result: T) => void
    ): Promise<T | null> => {
      if (!client || wsStatus !== 'connected') {
        toastOffline(context)
        return null
      }
      const revision = bannerListEventRevision.current
      try {
        setLastError(null)
        const result = await command(client)
        if (clientRef.current === client && bannerListEventRevision.current === revision)
          commit(result)
        return result
      } catch (error) {
        if (clientRef.current === client) reportBannerError(error, context)
        return null
      }
    },
    [client, reportBannerError, wsStatus]
  )

  const commitBanner = useCallback(
    (banner: Banner) =>
      setBanners((current) =>
        [...(current ?? []).filter((item) => item.id !== banner.id), banner].sort(
          (a, b) => a.sortOrder - b.sortOrder
        )
      ),
    []
  )

  const importBanner = useCallback(
    async (kind: BannerImportKind = 'image') => {
      const html = kind === 'html'
      const context = { action: 'import', object: html ? 'the HTML banner' : 'the image' }
      if (!client || wsStatus !== 'connected') {
        toastOffline(context)
        return
      }
      const pick = html ? window.videorc?.pickBannerHtml : window.videorc?.pickBannerImage
      if (!pick) {
        console.warn('[banners] no picker for this import in this renderer')
        return
      }
      const { createBannerImporter } = await loadBannerImport()
      if (clientRef.current !== client) return
      const revision = bannerListEventRevision.current
      await (bannerImporter.current ??= createBannerImporter()).run({
        pick: () => pick(),
        importImage: (selection) => {
          setLastError(null)
          return client.requestTyped(html ? 'banners.importHtml' : 'banners.importImage', {
            sourceCapability: selection.capabilityId
          })
        },
        isCurrent: () => clientRef.current === client && wsStatusRef.current === 'connected',
        onPhase: (phase) => {
          // The kind is the import that got to run, never one that was refused.
          if (phase === 'choosing') setBannerImportKind(kind)
          setBannerImportPhase(phase)
        },
        // The new tile is the confirmation. The backend shows the new banner
        // unless it can't (plan 205 D3); the answer says which, as `shown`.
        onImported: (banner) => {
          if (bannerListEventRevision.current === revision) commitBanner(banner)
        },
        onError: (error) => reportBannerError(error, context)
      })
    },
    [client, commitBanner, reportBannerError, wsStatus]
  )

  const updateBanner = useCallback(
    (id: string, patch: Omit<BannerUpdateParams, 'id'>) =>
      runBannerCommand(
        {
          action:
            patch.name !== undefined
              ? 'rename'
              : patch.horizontal || patch.vertical
                ? 'move'
                : 'change',
          object: 'the banner'
        },
        (active) => active.requestTyped('banners.update', { ...patch, id }),
        commitBanner
      ),
    [commitBanner, runBannerCommand]
  )

  const reorderBanners = useCallback(
    async (ids: string[]) =>
      (await runBannerCommand(
        { action: 'move', object: 'the banner' },
        (active) => active.requestTyped('banners.reorder', { ids }),
        setBanners
      )) !== null,
    [runBannerCommand]
  )

  const deleteBanner = useCallback(
    async (id: string) => {
      const name = bannerListRef.current?.find((banner) => banner.id === id)?.name ?? 'banner'
      const remaining = await runBannerCommand(
        { action: 'delete', object: 'the banner' },
        (active) => active.requestTyped('banners.delete', { id }),
        setBanners
      )
      if (remaining === null) return false
      // A confirmed delete may say so, and names what went (plan 174 C-1).
      toast.success(`Deleted “${name}”`)
      return true
    },
    [runBannerCommand]
  )

  const showBanner = useCallback(
    async (id: string) =>
      (await runBannerCommand(
        { action: 'show', object: 'the banner' },
        (active) => active.requestTyped('banners.show', { id }),
        commitBanner
      )) !== null,
    [commitBanner, runBannerCommand]
  )

  const hideBanner = useCallback(
    async (id?: string) =>
      (await runBannerCommand(
        { action: 'hide', object: id === undefined ? 'the banners' : 'the banner' },
        (active) => active.requestTyped('banners.hide', id === undefined ? {} : { id }),
        setBanners
      )) !== null,
    [runBannerCommand]
  )

  const toggleBanner = useCallback(
    (id: string) =>
      bannerListRef.current?.find((banner) => banner.id === id)?.shown
        ? hideBanner(id)
        : showBanner(id),
    [hideBanner, showBanner]
  )

  const openSystemPermissionSettings = useCallback(
    async (pane: SystemPermissionPane) => {
      if (!window.videorc?.openSystemPermissions) {
        console.warn('[permissions] no settings shortcut in this renderer')
        return
      }

      try {
        await window.videorc.openSystemPermissions(pane)
      } catch (error) {
        reportError(error, { action: 'open', object: osSettingsName(currentPlatform()) })
      }
    },
    [reportError]
  )

  const revealPermissionTarget = useCallback(async () => {
    if (!window.videorc?.revealPermissionTarget) {
      console.warn('[permissions] no reveal shortcut in this renderer')
      return
    }

    try {
      await window.videorc.revealPermissionTarget()
    } catch (error) {
      reportError(error, { action: 'show', object: 'Videorc in the file manager' })
    }
  }, [reportError])

  const exportSupportBundle = useCallback(async () => {
    if (!client) {
      // Plan 174 S1.6b (I-1): plain words, not the socket.
      toast.error("Couldn't export a support bundle", {
        description: 'Videorc is reconnecting. Try again in a moment.'
      })
      return
    }
    if (supportBundleExportPending) {
      return
    }

    try {
      // Plan 216 A5: the last error stays; the bundle is meant to explain it.
      setSupportBundleExportPending(true)
      // Re-read runtime info at export time: backend crash records are
      // appended by main while the app runs, and the startup snapshot would
      // otherwise ship a bundle that predates the crash it is meant to explain.
      const freshRuntimeInfo =
        (await window.videorc?.getRuntimeInfo?.().catch(() => null)) ?? runtimeInfo
      const params: SupportBundleExportParams = {
        // S2 (plan 024): the backend only knows its crate version (stuck at
        // 0.9.0); forward the real Electron app version so the bundle
        // identifies the shipped build. Absent → backend degrades to crate.
        appVersion: freshRuntimeInfo?.version,
        rendererDiagnostics: {
          cameraSelection: cameraSelectionDiagnostics(
            captureConfigRef.current.sources,
            previewCameraStatusRef.current
          ),
          automaticSourceFallbacks: automaticSourceFallbacks.current,
          nativePreviewSurfaceStatus: previewSurfaceStatus,
          runtimeInfo: freshRuntimeInfo ?? undefined,
          // Plan 214 E3: the camera's state, never its words.
          virtualCamera: (await import('@/lib/virtual-camera-view')).virtualCameraBundleLine(
            virtualCamera.status
          ),
          // Plan 216 A5: the toasts this session showed, raw text included;
          // the backend redacts them with the rest of the bundle.
          recentUserErrors: recentUserErrors()
        }
      }
      const result = await client.request<SupportBundleExportResult>(
        'diagnostics.supportBundle.export',
        params
      )
      // The bundle lands in the app's own data folder, which Finder hides,
      // so the toast shows it there (plan 174 S3.18, I-1). Main reveals only
      // a bundle inside that folder. Outside Electron, Copy path stands in.
      const revealSupportBundle = window.videorc?.revealSupportBundle
      toast.success('Support bundle exported', {
        description: basename(result.path),
        duration: 15_000,
        action: revealSupportBundle
          ? {
              label: revealInFileManagerLabel(freshRuntimeInfo?.platform),
              onClick: () =>
                void revealSupportBundle(result.path).catch((error: unknown) =>
                  reportError(error, { action: 'show', object: 'the support bundle' })
                )
            }
          : {
              label: 'Copy path',
              onClick: () => void copyText(result.path, "Couldn't copy the path.")
            }
      })
    } catch (error) {
      reportError(error, { action: 'export', object: 'a support bundle' })
    } finally {
      setSupportBundleExportPending(false)
    }
  }, [
    client,
    previewSurfaceStatus,
    reportError,
    runtimeInfo,
    supportBundleExportPending,
    virtualCamera.status
  ])
  // Plan 174 A-20: a toast whose raw details were withheld offers this export
  // (latest-value hand-off, like the ref mirrors above; idempotent per render).
  registerSupportBundleExport(() => void exportSupportBundle())

  const scheduleHardwareAccelerationRetry = useCallback(async () => {
    if (!window.videorc?.retryHardwareAcceleration) {
      console.warn('[graphics] no hardware acceleration retry in this renderer')
      return
    }

    try {
      const nextRuntimeInfo = await window.videorc.retryHardwareAcceleration()
      setRuntimeInfo(nextRuntimeInfo)
    } catch (error) {
      reportError(error, { action: 'turn on', object: 'hardware acceleration' })
    }
  }, [reportError])

  const sampleAudioMeter = useCallback(async () => {
    if (!client) {
      // F-011: this used to be a silent no-op — the button appeared dead.
      toastOffline({ action: 'check', object: 'the microphone' })
      return false
    }

    const sampleGeneration = audioMeterSampleGenerationRef.current + 1
    audioMeterSampleGenerationRef.current = sampleGeneration
    try {
      setLastError(null)
      setAudioMeterLoading(true)
      const result = await client.request<AudioMeterResult>('audio.meter.sample', {
        microphoneId: captureConfig.sources.microphoneId,
        microphoneGainDb: captureConfig.audio.microphoneGainDb,
        microphoneMuted: captureConfig.audio.microphoneMuted
      })
      if (
        audioMeterSampleGenerationRef.current === sampleGeneration &&
        clientRef.current === client
      ) {
        setAudioMeter(result)
        return true
      }
      return false
    } catch (error) {
      if (
        audioMeterSampleGenerationRef.current === sampleGeneration &&
        clientRef.current === client
      ) {
        reportError(error, { action: 'check', object: 'the microphone' })
      }
      return false
    } finally {
      if (audioMeterSampleGenerationRef.current === sampleGeneration) {
        setAudioMeterLoading(false)
      }
    }
  }, [
    captureConfig.audio.microphoneGainDb,
    captureConfig.audio.microphoneMuted,
    captureConfig.sources.microphoneId,
    client,
    reportError
  ])

  const [warmMicrophone, setWarmMicrophone] = useState<WarmMicrophoneStatus | null>(null)
  const armWarmMicrophone = useCallback(async (options?: { meterOnly?: boolean }) => {
    const activeClient = clientRef.current
    if (!activeClient) return null
    const config = captureConfigRef.current
    try {
      const status = await activeClient.request<WarmMicrophoneStatus>('audio.mic.arm', {
        microphoneId: config.sources.microphoneId,
        microphoneGainDb: config.audio.microphoneGainDb,
        microphoneMuted: config.audio.microphoneMuted,
        // Sent only when set, so the default request is unchanged on the wire.
        ...(options?.meterOnly ? { meterOnly: true } : {})
      })
      if (clientRef.current === activeClient) setWarmMicrophone(status)
      return status
    } catch {
      // A cold open at Record is the fallback; never surface this.
      return null
    }
  }, [])
  const disarmWarmMicrophone = useCallback(async () => {
    const activeClient = clientRef.current
    if (!activeClient) return null
    try {
      const status = await activeClient.request<WarmMicrophoneStatus>('audio.mic.disarm', {})
      if (clientRef.current === activeClient) setWarmMicrophone(status)
      return status
    } catch {
      return null
    }
  }, [])

  const outputEnabled = captureConfig.recordEnabled || captureConfig.streamEnabled
  const streamReady =
    !captureConfig.streamEnabled || areEnabledStreamTargetsStartReady(captureConfig.streaming)
  const livestreamingEntitlementReason = entitlementDisabledReason(entitlements, 'livestreaming')
  // Plan 181 (redesign R2): the ring runs by default, so a buffer-only
  // session is never "a session" to the pages that lock while one runs
  // (Scene positions, Output quality, orientation, Library, Clean cut, the
  // updater): those lock for a recording or a livestream only, and a
  // setting that shapes the ring restarts it instead (below).
  const isSessionActive =
    sessionOwnsTransport(recording) ||
    startRequestPending ||
    stopRequestPending ||
    talkShowSession !== null
  const transportSessionActive =
    sessionOwnsTransport(recording) || startRequestPending || stopRequestPending

  // Plan 222 U1: "Videorc Cloud is on", once per account, never during a
  // session; the backend forgets it for this account once it showed.
  const cloudAnnounceShownRef = useRef(false)
  const cloudAnnounceDue = cloudStatus?.announce === true
  useEffect(() => {
    if (!client || !cloudAnnounceDue || isSessionActive || cloudAnnounceShownRef.current) return
    cloudAnnounceShownRef.current = true
    void loadCloudNotifications().then((source) => source.announceCloud(client, commitCloudStatus))
  }, [client, cloudAnnounceDue, commitCloudStatus, isSessionActive])
  // Plan 215 D1: the Scene page unlocks a source's position and size only
  // once the session says a commit reaches its picture.
  const acceptsLiveSceneEdits = recording.acceptsLiveSceneEdits ?? null
  const mixingSessionActive =
    ['recording', 'streaming'].includes(recording.state) && Boolean(recording.sessionId)
  const systemAudioConfirmed = mixingSessionActive
    ? confirmedSystemAudioMix(recording.audioTracks)
    : null
  const systemAudioIssue =
    mixingSessionActive &&
    systemAudioIssueEvent &&
    systemAudioIssueEvent.sessionId === recording.sessionId
      ? systemAudioIssueEvent.issue
      : null
  // A starting session (the Clips ring at launch, a recording) mixes the
  // microphone alone until its capture opens; that is not the switch going
  // Off. The latch outlives renders; the first mix, an issue or a toggle
  // settles it.
  const nextJoin = nextSystemAudioJoin(systemAudioJoin, {
    sessionId: mixingSessionActive ? (recording.sessionId ?? null) : null,
    requested: captureConfig.audio.systemAudioEnabled,
    confirmed: systemAudioConfirmed,
    issue: systemAudioIssue !== null
  })
  if (nextJoin !== systemAudioJoin) setSystemAudioJoin(nextJoin)
  const systemAudioJoining = isSystemAudioJoining(
    nextJoin,
    captureConfig.audio.systemAudioEnabled,
    systemAudioConfirmed
  )
  // Plan 069 S6: what the shortcut and the remotes act on — the device status
  // and the state the switch shows (the confirmed mix, else the request).
  const systemAudioStatus = deviceList.devices.find(
    (device) => device.kind === 'system-audio'
  )?.status
  // With an issue, or while the session joins, the switch stays as the user
  // set it, so a toggle turns it Off (PR #477 review).
  const systemAudioShown =
    (systemAudioIssue || systemAudioJoining ? null : systemAudioConfirmed) ??
    captureConfig.audio.systemAudioEnabled
  // Plan 076: Resume after the echo guard paused System audio, from its
  // toast or a mixer row (lazy chunks), re-sends On like a shortcut does.
  const resumeSystemAudio = useEffectEvent(() => setSystemAudioEnabled(true))
  useEffect(() => {
    const resume = (): void => resumeSystemAudio()
    window.addEventListener('videorc:resume-system-audio', resume)
    return () => window.removeEventListener('videorc:resume-system-audio', resume)
  }, [])

  const currentStreamOutputTopology =
    useMemo((): GoLiveOutput.StreamOutputTopologyRequest | null => {
      // Go Live is an explicit start (plan 174 S3.1): the output check runs
      // whenever a destination is ready, not only in a saved streaming mode.
      if (talkShowRoomOpen || !areEnabledStreamTargetsStartReady(captureConfig.streaming)) {
        return null
      }
      if (rejectedStreamOutputSplitKeys.size > 0 && goLiveOutputChunk) {
        return goLiveOutputChunk.resolveStreamOutputTopologyRequest(
          captureConfig,
          captureConfig.streaming,
          suppressCaptionsForSession,
          rejectedStreamOutputSplitKeys
        )
      }
      return {
        params: buildStreamOutputTopologyProbeParams(
          captureConfig,
          captureConfig.streaming,
          suppressCaptionsForSession
        ),
        sharedFallbackVideo: null
      }
    }, [captureConfig, rejectedStreamOutputSplitKeys, suppressCaptionsForSession, talkShowRoomOpen])
  const currentStreamOutputTopologyRequest = currentStreamOutputTopology?.params ?? null
  const streamSharedEncodeFallbackVideo = currentStreamOutputTopology?.sharedFallbackVideo ?? null
  const currentStreamOutputTopologyRequestKey = currentStreamOutputTopologyRequest
    ? streamOutputTopologyProbeRequestKey(currentStreamOutputTopologyRequest)
    : null

  const probeStreamOutputTopology = useCallback(
    (
      params: StreamOutputTopologyProbeParams,
      options: { force?: boolean } = {}
    ): Promise<StreamOutputTopologyProbeResult> => {
      if (!client || wsStatus !== 'connected') {
        return Promise.reject(offlineError())
      }

      const requestKey = streamOutputTopologyProbeRequestKey(params)
      const current = streamOutputTopologyPreflightRef.current
      if (!options.force && current.state === 'ready' && current.requestKey === requestKey) {
        return Promise.resolve(current.result)
      }
      const currentFlight = streamOutputTopologyProbeInFlightRef.current
      if (
        !options.force &&
        currentFlight?.client === client &&
        currentFlight.requestKey === requestKey
      ) {
        return currentFlight.promise
      }

      streamOutputTopologyProbeGenerationRef.current += 1
      const generation = streamOutputTopologyProbeGenerationRef.current
      currentFlight?.controller.abort()
      const controller = new AbortController()
      commitStreamOutputTopologyPreflight({ state: 'pending', requestKey })

      const promise = client
        .requestTyped('stream.output.topology.probe', params, {
          signal: controller.signal
        })
        .then(async (result) => {
          if (!streamOutputTopologyResultMatchesRequest(result, params)) {
            throw new Error('The livestream check came back for different settings. Check again.')
          }
          const splitRejected = streamOutputTopologySplitRejected(result)
          if (splitRejected) {
            // The re-plan reads the Go Live chunk; load it before the
            // rejection reaches the topology memo.
            await loadGoLiveOutput()
          }
          if (
            clientRef.current === client &&
            splitRejected &&
            !rejectedStreamOutputSplitKeysRef.current.has(requestKey)
          ) {
            // Committed with the verdict below (one render), so a rejected
            // split re-plans as a shared encode without flashing a blocker.
            commitRejectedStreamOutputSplitKeys(
              new Set(rejectedStreamOutputSplitKeysRef.current).add(requestKey)
            )
          }
          if (
            streamOutputTopologyProbeGenerationRef.current === generation &&
            clientRef.current === client
          ) {
            commitStreamOutputTopologyPreflight({ state: 'ready', requestKey, result })
          }
          return result
        })
        .catch((error: unknown) => {
          if (
            streamOutputTopologyProbeGenerationRef.current === generation &&
            clientRef.current === client &&
            !(error instanceof Error && error.name === 'AbortError')
          ) {
            commitStreamOutputTopologyPreflight({
              state: 'failed',
              requestKey,
              message: streamOutputCheckFailureMessage(error)
            })
          }
          throw error
        })
        .finally(() => {
          if (streamOutputTopologyProbeGenerationRef.current === generation) {
            streamOutputTopologyProbeInFlightRef.current = null
          }
        })
      streamOutputTopologyProbeInFlightRef.current = {
        client,
        requestKey,
        controller,
        promise
      }
      return promise
    },
    [client, commitRejectedStreamOutputSplitKeys, commitStreamOutputTopologyPreflight, wsStatus]
  )

  // Go Live waits for the output check instead of refusing while it runs,
  // takes the shared-encode fallback when the host rejects the split, and
  // steps a software-encoded stream down to what this computer measurably
  // holds. The logic lives in a chunk loaded on the first Go Live, so the
  // startup bundle does not carry it.
  const settleStreamOutputTopology = useCallback(
    async (
      streaming: StreamingSettings,
      // A Go Live without the dialog says whether it skips captions (plan
      // 209 S10); every other caller reads the session's choice.
      suppressCaptions: boolean = suppressCaptionsForSession
    ): Promise<GoLiveOutput.GoLiveSessionOutput> => {
      if (talkShowRoomOpenRef.current)
        return {
          reason: null,
          video: captureConfig.video,
          streaming,
          sharedFallbackVideo: null,
          steppedDown: null,
          belowFloor: null
        }
      const { settleGoLiveSessionOutput } = await loadGoLiveOutput()
      return settleGoLiveSessionOutput({
        captureConfig,
        streaming,
        suppressCaptionsForSession: suppressCaptions,
        performanceCheck,
        rejectedSplitKeys: () => rejectedStreamOutputSplitKeysRef.current,
        noteRejectedSplit: (requestKey) => {
          if (!rejectedStreamOutputSplitKeysRef.current.has(requestKey)) {
            commitRejectedStreamOutputSplitKeys(
              new Set(rejectedStreamOutputSplitKeysRef.current).add(requestKey)
            )
          }
        },
        isSavedRequest: (requestKey) => {
          const slot = streamOutputTopologyPreflightRef.current
          return (
            requestKey === currentStreamOutputTopologyRequestKey ||
            (slot.state !== 'not-requested' && slot.requestKey === requestKey) ||
            streamOutputTopologyProbeInFlightRef.current?.requestKey === requestKey
          )
        },
        probeSaved: probeStreamOutputTopology,
        sessionResults: streamOutputTopologySessionResultsRef.current,
        request: (params) => {
          if (!client || wsStatus !== 'connected') {
            return Promise.reject(offlineError())
          }
          return client.requestTyped('stream.output.topology.probe', params)
        }
      })
    },
    [
      captureConfig,
      client,
      commitRejectedStreamOutputSplitKeys,
      currentStreamOutputTopologyRequestKey,
      performanceCheck,
      probeStreamOutputTopology,
      suppressCaptionsForSession,
      wsStatus
    ]
  )

  useEffect(() => {
    if (
      !currentStreamOutputTopologyRequest ||
      !client ||
      wsStatus !== 'connected' ||
      !health?.ffmpeg.available
    ) {
      streamOutputTopologyProbeGenerationRef.current += 1
      streamOutputTopologyProbeInFlightRef.current?.controller.abort()
      streamOutputTopologyProbeInFlightRef.current = null
      // A reconnect may be a different backend build: ask again.
      streamOutputTopologySessionResultsRef.current.clear()
      if (streamOutputTopologyPreflightRef.current.state !== 'not-requested') {
        commitStreamOutputTopologyPreflight({ state: 'not-requested' })
      }
      return
    }
    if (isSessionActive) {
      return
    }
    void probeStreamOutputTopology(currentStreamOutputTopologyRequest).catch(() => {})
  }, [
    client,
    commitStreamOutputTopologyPreflight,
    currentStreamOutputTopologyRequest,
    health?.ffmpeg.available,
    isSessionActive,
    probeStreamOutputTopology,
    wsStatus
  ])

  useEffect(
    () => () => {
      streamOutputTopologyProbeGenerationRef.current += 1
      streamOutputTopologyProbeInFlightRef.current?.controller.abort()
      streamOutputTopologyProbeInFlightRef.current = null
    },
    []
  )

  const refreshStreamOutputTopology = useCallback(async () => {
    if (!currentStreamOutputTopologyRequest) {
      throw new Error('Enable livestreaming before checking the output path.')
    }
    // Retry re-asks for the separate role from scratch; a rejection is not
    // remembered past an explicit re-check.
    commitRejectedStreamOutputSplitKeys(new Set())
    streamOutputTopologySessionResultsRef.current.clear()
    await probeStreamOutputTopology(
      buildStreamOutputTopologyProbeParams(
        captureConfig,
        captureConfig.streaming,
        suppressCaptionsForSession
      ),
      { force: true }
    )
  }, [
    captureConfig,
    commitRejectedStreamOutputSplitKeys,
    currentStreamOutputTopologyRequest,
    probeStreamOutputTopology,
    suppressCaptionsForSession
  ])

  // Every mic surface edits the same captureConfig. Mirror that one source of
  // truth into the active backend-owned native audio session, scoped by the
  // session id so a delayed update cannot mute/unmute the next capture.
  useEffect(() => {
    const params = activeAudioProcessingUpdateParams(
      { state: recording.state, sessionId: recording.sessionId },
      {
        microphoneNoiseSuppression: captureConfig.audio.microphoneNoiseSuppression ?? 'off',
        microphoneGainDb: captureConfig.audio.microphoneGainDb,
        microphoneMuted: captureConfig.audio.microphoneMuted
      }
    )
    if (!params || !client || wsStatus !== 'connected' || stopRequestPending) {
      liveAudioProcessingSyncRef.current?.queue.stop()
      liveAudioProcessingSyncRef.current = null
      failLiveMicrophoneWaiters()
      return
    }
    if (
      (liveAudioProcessingStartRequestInFlightRef.current || startRequestPending) &&
      liveAudioProcessingStartSnapshotRef.current?.sessionId !== params.sessionId
    ) {
      return
    }

    let sync = liveAudioProcessingSyncRef.current
    let enqueueDesiredForNewSync = false
    if (!sync || sync.sessionId !== params.sessionId) {
      if (sync) {
        failLiveMicrophoneWaiters(sync.sessionId)
      }
      sync?.queue.stop()
      const startSnapshot = liveAudioProcessingStartSnapshotRef.current
      const syncDecision = liveAudioProcessingSessionSyncDecision(params, startSnapshot)
      if (liveAudioProcessingStartSnapshotRef.current?.sessionId === params.sessionId) {
        liveAudioProcessingStartSnapshotRef.current = null
      }
      const token = {}
      const queue = new LatestWinsLiveAudioProcessingQueue(
        params.sessionId,
        (requested) => {
          if (runtimeInfo?.windowsLiveAudioSmokeMode) {
            windowsLiveAudioSmokeTelemetryRef.current.requestedCount += 1
          }
          return client.request<AudioProcessingUpdateResult>('audio.processing.update', requested)
        },
        ({ requested, result, error }) => {
          if (runtimeInfo?.windowsLiveAudioSmokeMode) {
            const settings = result?.applied
              ? {
                  microphoneGainDb: result.microphoneGainDb,
                  microphoneMuted: result.microphoneMuted
                }
              : typeof result?.confirmedMicrophoneGainDb === 'number' &&
                  typeof result.confirmedMicrophoneMuted === 'boolean'
                ? {
                    microphoneGainDb: result.confirmedMicrophoneGainDb,
                    microphoneMuted: result.confirmedMicrophoneMuted
                  }
                : undefined
            windowsLiveAudioSmokeTelemetryRef.current.settledCount += 1
            windowsLiveAudioSmokeTelemetryRef.current.lastSettled = {
              requested: { ...requested },
              applied: result?.applied === true,
              ...(result?.reasonCode ? { reasonCode: result.reasonCode } : {}),
              ...(settings ? { settings } : {}),
              ...(error ? { error: error instanceof Error ? error.message : String(error) } : {})
            }
          }
          const latest = liveAudioProcessingSyncRef.current
          if (
            latest?.token !== token ||
            recordingRef.current.sessionId !== requested.sessionId ||
            !['recording', 'streaming'].includes(recordingRef.current.state)
          ) {
            failLiveMicrophoneWaiters(requested.sessionId)
            return false
          }

          const validResult = result?.sessionId === requested.sessionId ? result : undefined
          const protocolError =
            result && !validResult
              ? new Error('The microphone update came back for a different recording.')
              : undefined
          if (validResult?.applied) {
            latest.lastApplied = {
              microphoneNoiseSuppression:
                validResult.microphoneNoiseSuppression ??
                latest.lastApplied.microphoneNoiseSuppression ??
                'off',
              microphoneGainDb: validResult.microphoneGainDb,
              microphoneMuted: validResult.microphoneMuted
            }
            latest.authoritative = true
            commitLiveAudioProcessingApplied({
              sessionId: requested.sessionId,
              ...latest.lastApplied
            })
            settleLiveMicrophoneWaiters(
              requested.sessionId,
              latest.lastApplied.microphoneMuted,
              !queue.hasOutstandingWork
            )
            return true
          }
          // Not applied: send the system audio fields again (PR #477 review).
          latest.systemAudioSent = null
          if (validResult?.reasonCode === 'session-ended') {
            failLiveMicrophoneWaiters(requested.sessionId)
            return false
          }

          const rejection = rejectedLiveAudioProcessingUpdate({
            recording: recordingRef.current,
            current: captureConfigRef.current.audio,
            requested,
            result: validResult,
            lastApplied: latest.lastApplied
          })
          if (!rejection) {
            settleLiveMicrophoneWaiters(
              requested.sessionId,
              latest.lastApplied.microphoneMuted,
              !queue.hasOutstandingWork
            )
            return true
          }

          latest.disabled = rejection.disableForSession
          const rollbackAuthoritative =
            latest.authoritative ||
            (typeof validResult?.confirmedMicrophoneGainDb === 'number' &&
              typeof validResult.confirmedMicrophoneMuted === 'boolean')
          latest.lastApplied = rejection.rollback
          latest.authoritative = rollbackAuthoritative
          if (rollbackAuthoritative) {
            commitLiveAudioProcessingApplied({
              sessionId: requested.sessionId,
              ...rejection.rollback
            })
          }
          if (
            !rollbackAuthoritative ||
            !validResult ||
            validResult.reasonCode === 'live-audio-control-state-unknown'
          ) {
            failLiveMicrophoneWaiters(requested.sessionId)
          } else {
            settleLiveMicrophoneWaiters(
              requested.sessionId,
              rejection.rollback.microphoneMuted,
              rejection.disableForSession || !queue.hasOutstandingWork
            )
          }
          setCaptureConfig((current) => {
            const currentRejection = rejectedLiveAudioProcessingUpdate({
              recording: recordingRef.current,
              current: current.audio,
              requested,
              result: validResult,
              lastApplied: latest.lastApplied
            })
            if (!currentRejection) return current
            return {
              ...current,
              audio: { ...current.audio, ...currentRejection.rollback }
            }
          })

          const requestError = protocolError ?? error
          const detail =
            requestError instanceof Error
              ? ` ${requestError.message}`
              : requestError
                ? ` ${String(requestError)}`
                : ''
          // The sync runs on its own (a session's start, the Clips ring at
          // launch too): a refusal is an entry behind the bell.
          reportUnasked(new Error(`${rejection.message}${detail}`))
          return !rejection.disableForSession
        }
      )
      const nextSync = {
        token,
        sessionId: params.sessionId,
        lastApplied: syncDecision.lastApplied,
        systemAudioSent:
          startSnapshot?.sessionId === params.sessionId
            ? (startSnapshot.systemAudio ?? null)
            : null,
        authoritative: startSnapshot?.sessionId === params.sessionId,
        disabled: false,
        queue
      }
      sync = nextSync
      liveAudioProcessingSyncRef.current = nextSync
      if (startSnapshot?.sessionId === params.sessionId) {
        commitLiveAudioProcessingApplied({
          sessionId: params.sessionId,
          ...syncDecision.lastApplied
        })
        settleLiveMicrophoneWaiters(
          params.sessionId,
          syncDecision.lastApplied.microphoneMuted,
          false
        )
      }
      enqueueDesiredForNewSync = syncDecision.enqueueDesired
    }

    // Once this session proves it has no native post-controls path, keep every
    // mic surface pinned to the last settings the backend actually accepted.
    // A new capture session creates a fresh sync state and retries normally.
    if (sync.disabled) {
      if (
        params.microphoneGainDb !== sync.lastApplied.microphoneGainDb ||
        params.microphoneMuted !== sync.lastApplied.microphoneMuted ||
        params.microphoneNoiseSuppression !== sync.lastApplied.microphoneNoiseSuppression
      ) {
        const rollback = sync.lastApplied
        setCaptureConfig((current) => ({
          ...current,
          audio: { ...current.audio, ...rollback }
        }))
      }
      return
    }

    // System audio rides the same latest-wins queue, carrying only the fields
    // this session does not already hold (plan 069): a mic edit never re-sends
    // the switch, and a switch flip never needs a mic change.
    // The deps below hold the same values; the ref only avoids a dep on the
    // whole audio object.
    const systemAudio = captureConfigRef.current.audio
    const systemAudioDelta = systemAudioProcessingDelta(systemAudio, sync.systemAudioSent)
    const systemAudioChanged = Object.keys(systemAudioDelta).length > 0
    const desiredMatchesLastApplied =
      params.microphoneGainDb === sync.lastApplied.microphoneGainDb &&
      params.microphoneMuted === sync.lastApplied.microphoneMuted &&
      params.microphoneNoiseSuppression === sync.lastApplied.microphoneNoiseSuppression
    if (
      !enqueueDesiredForNewSync &&
      !sync.queue.hasOutstandingWork &&
      desiredMatchesLastApplied &&
      !systemAudioChanged
    ) {
      return
    }

    // A new switch state supersedes the last issue (PR #477 review).
    if (systemAudioDelta.systemAudioEnabled !== undefined) setSystemAudioIssueEvent(null)
    sync.systemAudioSent = systemAudio
    sync.queue.enqueue({ ...params, ...systemAudioDelta })
  }, [
    client,
    recording.sessionId,
    recording.state,
    captureConfig.audio.microphoneGainDb,
    captureConfig.audio.microphoneMuted,
    captureConfig.audio.microphoneNoiseSuppression,
    captureConfig.audio.systemAudioEnabled,
    captureConfig.audio.systemAudioGainDb,
    captureConfig.audio.systemAudioEchoGuard,
    systemAudioRetry,
    commitLiveAudioProcessingApplied,
    failLiveMicrophoneWaiters,
    reportUnasked,
    runtimeInfo?.windowsLiveAudioSmokeMode,
    startRequestPending,
    stopRequestPending,
    settleLiveMicrophoneWaiters,
    wsStatus
  ])

  // Isolated dev-app smoke: change the same persisted intent as the switch.
  // It never manufactures transcript pixels or calls an overlay RPC.
  useEffect(() => {
    if (!import.meta.env.DEV) return
    const smokeWindow = window as Window & {
      __videorcSmokeSetCaptionsEnabled?: (enabled: boolean) => void
    }
    smokeWindow.__videorcSmokeSetCaptionsEnabled = (enabled) => {
      setCaptureConfig((current) => ({ ...current, captions: { ...current.captions, enabled } }))
    }
    return () => {
      delete smokeWindow.__videorcSmokeSetCaptionsEnabled
    }
  }, [])

  const captionsWereEnabledRef = useRef(captureConfig.captions.enabled)
  useEffect(() => {
    if (captionsWereEnabledRef.current && !captureConfig.captions.enabled) {
      setSuppressCaptionsForSession(false)
    }
    captionsWereEnabledRef.current = captureConfig.captions.enabled
  }, [captureConfig.captions.enabled])

  // Persisted consent is intent; the backend snapshot remains runtime truth.
  // One attempt per capture/toggle/client edge prevents blocked/error states
  // from spinning, while explicit retry edges deliberately try once again.
  const captionsStartAttemptedRef = useRef(false)
  const captionsAttemptClientRef = useRef<BackendClient | null>(null)
  const captionsAttemptScopeRef = useRef('')
  const captionsCaptureActive = captionsHaveATake(recording, talkShowRoomOpen)
  const captionsAttemptScope = [
    captureConfig.captions.enabled ? 'enabled' : 'disabled',
    suppressCaptionsForSession ? 'suppressed' : 'normal',
    talkShowRoomOpen
      ? `room:${cloudStatus?.show?.id ?? 'unknown'}`
      : captionsCaptureActive
        ? `capture:${recording.sessionId ?? 'unknown'}`
        : 'idle',
    captureConfig.captions.language,
    wsStatus
  ].join(':')
  useEffect(() => {
    if (
      captionsAttemptClientRef.current !== client ||
      captionsAttemptScopeRef.current !== captionsAttemptScope
    ) {
      captionsAttemptClientRef.current = client
      captionsAttemptScopeRef.current = captionsAttemptScope
      captionsStartAttemptedRef.current = false
    }
    if (!client || wsStatus !== 'connected' || captionsCommandPending) return
    const action = decideCaptionsRuntimeIntent({
      persistedEnabled: captureConfig.captions.enabled,
      suppressForSession: suppressCaptionsForSession,
      captureActive: captionsCaptureActive,
      status: captionsStatus,
      startAttempted: captionsStartAttemptedRef.current
    })
    if (action === 'start') {
      if (
        !talkShowRoomOpen &&
        captionRuntimeStartBlocked({
          captureActive: captionsCaptureActive,
          outputReadiness: captionOutputReadiness
        })
      ) {
        captionsStartAttemptedRef.current = true
        commitCaptionsStatus({
          state: 'blocked',
          desiredEnabled: true,
          reasonCode: 'captions-output-unsupported',
          message: captionOutputReadiness.description
        })
        // Captions start on their own with a session: an entry behind the
        // bell, never a toast.
        withAppNotifications((app) =>
          app.publishCaptionsOutputUnsupported(captionOutputReadiness.description)
        )
        return
      }
      captionsStartAttemptedRef.current = true
      const language = captureConfig.captions.language
      const start = (current = language): void => {
        void startCaptionsRef.current(current).catch((error: unknown) => {
          withAppNotifications((app) => app.publishCaptionsStartFailure(error, retry))
        })
      }
      // The entry's Retry may be pressed later: it asks the Studio's current
      // client, in the language chosen now, and only while captions are on.
      const retry = (): void => {
        const { captions } = captureConfigRef.current
        if (captions.enabled) start(captions.language)
      }
      start()
    }
  }, [
    captionsAttemptScope,
    talkShowRoomOpen,
    captionsCaptureActive,
    captionsCommandPending,
    captionOutputReadiness,
    captionsStatus,
    captureConfig.captions.enabled,
    captureConfig.captions.language,
    client,
    commitCaptionsStatus,
    startCaptions,
    suppressCaptionsForSession,
    wsStatus
  ])
  // The stop is asked for here, never above: again and again until it is taken.
  // Out of touch, what the backend does isn't known: the next connection
  // starts over and asks at once.
  useCaptionsStop(
    Boolean(client) &&
      wsStatus === 'connected' &&
      captionsStopWanted(
        captureConfig.captions.enabled && !suppressCaptionsForSession,
        captionsStatus
      ),
    !captionsCommandPending,
    stopCaptions
  )

  // A Go Live override survives confirmation and startup, then clears as soon
  // as that attempted session returns to idle. Persisted consent never changes.
  const suppressedCaptionSessionWasActiveRef = useRef(false)
  useEffect(() => {
    if (suppressCaptionsForSession && isSessionActive) {
      suppressedCaptionSessionWasActiveRef.current = true
      return
    }
    if (!isSessionActive && suppressedCaptionSessionWasActiveRef.current) {
      suppressedCaptionSessionWasActiveRef.current = false
      setSuppressCaptionsForSession(false)
    }
  }, [isSessionActive, suppressCaptionsForSession])

  // "Go live without …" belongs to one attempt (plan 174 S3.4, B-8): once the
  // dialog is gone and nothing is starting or running, the next Go Live
  // starts from the saved destinations again, whether this one went live,
  // failed or was cancelled.
  useEffect(() => {
    if (
      goLiveConfirmationOpen ||
      goLiveConfirmationPending ||
      startRequestPending ||
      isSessionActive
    ) {
      return
    }
    if (goLiveExcludedTargetIdsRef.current.length > 0) commitGoLiveExclusions([])
  }, [
    commitGoLiveExclusions,
    goLiveConfirmationOpen,
    goLiveConfirmationPending,
    isSessionActive,
    startRequestPending
  ])

  // Consent is the USER'S durable intent: no code path may revoke it. An
  // earlier effect here silently flipped the toggle off whenever cloud AI
  // readiness was not ready, so every cloud feature quietly did nothing with
  // no visible reason (2026-07-16 owner incident: the server had never been
  // configured, and the app never said so). Readiness gates what runs and the
  // switch's enabled state, never the stored consent.

  // Burn-in driver: a serial latest-wins scheduler replaces the old boolean
  // busy gate, which could permanently drop a final/style update that arrived
  // during rasterization. One render may run and only the newest waits behind it.
  const captionCueExpiryRef = useRef(new WeakMap<CaptionsUpdate, number>())
  const captionOverlayPushedKey = useRef<string | null>(null)
  const captionOverlayEpochRef = useRef(0)
  const captionOverlayWorkActiveRef = useRef(false)
  const captionOverlayExpiredLineRef = useRef<string | null>(null)
  const captionOverlayWorkerRef = useRef<(work: CaptionOverlayWork) => Promise<void>>(
    async () => {}
  )
  const captionOverlaySchedulerRef = useRef<LatestWinsScheduler<CaptionOverlayWork> | null>(null)
  if (!captionOverlaySchedulerRef.current) {
    captionOverlaySchedulerRef.current = new LatestWinsScheduler((work) =>
      captionOverlayWorkerRef.current(work)
    )
  }
  captionOverlayWorkerRef.current = async (work) => {
    let pushed = false
    for (const output of work.outputs) {
      if (work.room) {
        // The cloud room's runner still takes the renderer's PNG (rooms move
        // to the backend in plan 260 S1.8).
        const { renderCaptionOverlayPng } = await loadCaptionOverlay()
        const pngBase64 = await renderCaptionOverlayPng({
          text: work.text,
          canvasWidth: output.canvasWidth,
          canvasHeight: output.canvasHeight,
          textSize: work.textSize,
          styleId: work.styleId,
          maxBarWidthPx: output.rect ? Math.floor(output.rect.w * output.canvasWidth) : undefined
        })
        if (!pngBase64 || work.epoch !== captionOverlayEpochRef.current) return
        const frame = {
          pngBase64,
          position: work.position,
          ...(output.rect ? { rect: output.rect } : {}),
          target: output.target,
          styleRevision: work.styleRevision
        }
        await work.client.requestTyped('cloud.speech.overlay', { ...work.room, frame })
      } else {
        // Plan 260 S1.2b: the backend draws the bar from the line's text at
        // this leg's canvas (`overlay_raster`, this painter in Rust).
        if (!work.text.trim() || work.epoch !== captionOverlayEpochRef.current) return
        const params: SetCaptionOverlayParams = {
          text: work.text,
          textSize: work.textSize,
          styleId: work.styleId,
          canvasWidth: output.canvasWidth,
          canvasHeight: output.canvasHeight,
          position: work.position,
          ...(output.rect ? { rect: output.rect } : {}),
          target: output.target,
          styleRevision: work.styleRevision
        }
        await work.client.request('captions.overlay.set', params)
      }
      pushed = true
    }
    if (pushed && work.epoch === captionOverlayEpochRef.current) {
      captionOverlayPushedKey.current = work.key
    }
  }

  // The backend owns final-copy cue rendering after capture stops, so every
  // live appearance revision is mirrored there as well as into overlay pixels.
  useEffect(() => {
    if (
      !client ||
      !isActiveRecordingState(recording.state) ||
      !captureConfig.captions.enabled ||
      suppressCaptionsForSession
    ) {
      return
    }
    void client
      .request('captions.style.set', {
        position: captureConfig.captions.position,
        textSize: captureConfig.captions.textSize,
        styleId: captureConfig.captions.styleId,
        styleRevision: captureConfig.captions.styleRevision
      })
      .catch(() => {})
  }, [
    client,
    recording.state,
    captureConfig.captions.enabled,
    captureConfig.captions.position,
    captureConfig.captions.styleId,
    captureConfig.captions.styleRevision,
    captureConfig.captions.textSize,
    suppressCaptionsForSession
  ])

  useEffect(() => {
    captionOverlayEpochRef.current += 1
    captionOverlaySchedulerRef.current?.clearPending()
    captionOverlayPushedKey.current = null
    captionOverlayWorkActiveRef.current = false
  }, [client])

  // Capture-session rising edge: the caption strip/window and the burn bar
  // start EMPTY for every new video. The floor is recorded before the buffer
  // clears so a previous-video line — still in the buffer, or arriving late
  // from an in-flight chunk upload — can never be shown or re-pushed into the
  // new session (the 2026-07-04 carry-over bug: the driver re-pushed
  // captionLines.at(-1) from the previous video at each session start).
  const captionSessionWasActiveRef = useRef(false)
  useEffect(() => {
    if (captionsCaptureActive && !captionSessionWasActiveRef.current) {
      const lines = captionLinesRef.current
      captionSessionFloorRef.current = captionSessionFloor(lines) ?? captionSessionFloorRef.current
      captionOverlayEpochRef.current += 1
      captionOverlaySchedulerRef.current?.clearPending()
      captionOverlayPushedKey.current = null
      captionOverlayWorkActiveRef.current = false
      captionOverlayExpiredLineRef.current = null
      if (lines.length > 0) {
        setCaptionLines([])
      }
    }
    captionSessionWasActiveRef.current = captionsCaptureActive
  }, [captionsCaptureActive])

  useEffect(() => {
    if (!client) {
      return
    }
    const sessionConfig = captureConfigForIntent(
      captureConfig,
      remoteOutputIntent({
        sessionActive: captionsCaptureActive,
        startIntent: activeStartIntent,
        status: recording,
        config: captureConfig,
        previous: null
      })
    )
    const latest = captionLines.at(-1)
    if (latest && !captionCueExpiryRef.current.has(latest))
      captionCueExpiryRef.current.set(
        latest,
        Date.now() +
          (latest.kind === 'partial' ? 6000 : Math.min(10000, captionDwellMs(latest.text)))
      )
    const streamVideo = auxiliaryStreamOutputVideoSettings(
      sessionConfig.video,
      sessionConfig.streamEnabled ? sessionConfig.streaming : undefined
    )
    const outputs = talkShowRoomOpen
      ? [
          {
            target: 'primary' as const,
            canvasWidth: 1920,
            canvasHeight: 1080,
            rect: overlayLayout.captions.horizontal
          },
          {
            target: 'auxiliary' as const,
            canvasWidth: 1080,
            canvasHeight: 1920,
            rect: overlayLayout.captions.vertical
          }
        ]
      : captionOverlayTargetPlan({
          burnTarget: captureConfig.captions.burnTarget,
          recordEnabled: sessionConfig.recordEnabled,
          streamEnabled: sessionConfig.streamEnabled,
          recordingVideo: sessionConfig.video,
          streamVideo,
          verticalLeg: simulcastLegVideo(sessionConfig),
          captionsLayout: overlayLayout.captions
        })
    const candidateKey = latest
      ? outputs
          .map(
            (output) =>
              captionOverlayKey(latest, {
                styleId: captureConfig.captions.styleId,
                styleRevision: captureConfig.captions.styleRevision,
                position: captureConfig.captions.position,
                textSize: captureConfig.captions.textSize,
                canvasWidth: output.canvasWidth,
                canvasHeight: output.canvasHeight,
                outputLeg: output.target
              }) + (output.rect ? `@${JSON.stringify(output.rect)}` : '')
          )
          .join('|')
      : undefined
    const burnIn = outputs.length > 0
    const captionsRunning = captionsBarRunning({
      status: captionsStatus,
      latest,
      roomOpen: talkShowRoomOpen
    })
    const decision = decideOverlayPush({
      burnIn,
      captionsRunning,
      sessionActive: captionsCaptureActive,
      latest,
      floor: captionSessionFloorRef.current,
      pushedKey: captionOverlayPushedKey.current,
      candidateKey,
      expiredLineId: captionOverlayExpiredLineRef.current
    })
    if (
      decision.action === 'clear' ||
      ((!burnIn || !captionsRunning || !captionsCaptureActive) &&
        captionOverlayWorkActiveRef.current)
    ) {
      captionOverlayEpochRef.current += 1
      captionOverlaySchedulerRef.current?.clearPending()
      captionOverlayPushedKey.current = null
      captionOverlayWorkActiveRef.current = false
      void client
        .request('captions.overlay.clear', {
          styleRevision: captureConfig.captions.styleRevision
        })
        .catch(() => {})
      return
    }
    if (decision.action !== 'push' || !latest || !decision.key) {
      return
    }
    captionOverlayWorkActiveRef.current = true
    captionOverlaySchedulerRef.current?.enqueue({
      client,
      epoch: captionOverlayEpochRef.current,
      key: decision.key,
      ...(talkShowRoomOpen
        ? {
            room: {
              sessionClientId: latest.sessionClientId,
              expiresAt: captionCueExpiryRef.current.get(latest)!,
              // The managed show follows the same one switch: on stream
              // always, in the recording for "Live stream and recording".
              stream: true,
              recording: captureConfig.captions.burnTarget === 'both'
            }
          }
        : {}),
      text: latest.text,
      outputs: outputs.map((output) => ({
        target: output.target,
        canvasWidth: output.canvasWidth,
        canvasHeight: output.canvasHeight,
        ...(output.rect ? { rect: output.rect } : {})
      })),
      styleId: captureConfig.captions.styleId,
      styleRevision: captureConfig.captions.styleRevision,
      textSize: captureConfig.captions.textSize,
      position: captureConfig.captions.position
    })
    // Keep the existing narrow deps; adding captureConfig would re-push on every config edit.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    client,
    talkShowRoomOpen,
    captionLines,
    captionsStatus,
    captionsCaptureActive,
    activeStartIntent,
    recording.state,
    recording.streamUrl,
    recording.outputPath,
    captureConfig.captions,
    captureConfig.recordEnabled,
    captureConfig.video,
    captureConfig.streamEnabled,
    captureConfig.streaming,
    overlayLayout.captions
  ])

  // Silence expiry belongs to the current line, not to a render attempt. Every
  // partial refresh restarts the clock; finals dwell by readable text length.
  const latestCaption = captionLines.at(-1)
  useEffect(() => {
    if (!client || !latestCaption || !captionsCaptureActive) {
      return
    }
    const identity = captionLineIdentity(latestCaption)
    captionOverlayExpiredLineRef.current = null
    const dwellMs = Math.max(
      0,
      (captionCueExpiryRef.current.get(latestCaption) ?? Date.now()) - Date.now()
    )
    const timer = window.setTimeout(() => {
      const current = captionLinesRef.current.at(-1)
      if (!current || captionLineIdentity(current) !== identity) return
      captionOverlayExpiredLineRef.current = identity
      captionOverlayEpochRef.current += 1
      captionOverlaySchedulerRef.current?.clearPending()
      captionOverlayPushedKey.current = null
      captionOverlayWorkActiveRef.current = false
      void client
        .request('captions.overlay.clear', {
          styleRevision: captureConfig.captions.styleRevision
        })
        .catch(() => {})
    }, dwellMs)
    return () => window.clearTimeout(timer)
  }, [client, captureConfig.captions, captionsCaptureActive, latestCaption])

  const renameScreen = useCallback(
    async (screenId: string, name: string) => {
      if (!client || isSessionActive) {
        showTakeoverEditRefused(isSessionActive)
        return
      }

      const revision = screenListEventRevision.current
      try {
        setLastError(null)
        const screen = await client.request<StreamScreen>('screens.rename', { screenId, name })
        if (clientRef.current !== client || screenListEventRevision.current !== revision) return
        setScreens((current) =>
          (current ?? []).map((item) => (item.id === screen.id ? screen : item))
        )
      } catch (error) {
        reportError(error, { action: 'rename', object: 'the takeover' })
      }
    },
    [client, isSessionActive, reportError]
  )

  const deleteScreen = useCallback(
    async (screenId: string) => {
      if (!client || isSessionActive) {
        showTakeoverEditRefused(isSessionActive)
        return
      }

      const revision = screenListEventRevision.current
      try {
        setLastError(null)
        const name = screens.find((screen) => screen.id === screenId)?.name ?? 'takeover'
        const nextScreens = await client.request<StreamScreen[]>('screens.delete', { screenId })
        if (clientRef.current === client && screenListEventRevision.current === revision)
          setScreens(nextScreens)
        // A confirmed delete may say so, and names what went (plan 174 C-1).
        toast.success(`Deleted “${name}”`)
      } catch (error) {
        reportError(error, { action: 'delete', object: 'the takeover' })
      }
    },
    [client, isSessionActive, reportError, screens]
  )

  const reorderScreen = useCallback(
    async (screenId: string, targetIndex: number) => {
      if (!client || isSessionActive) {
        showTakeoverEditRefused(isSessionActive)
        return
      }

      const currentIndex = screens.findIndex((screen) => screen.id === screenId)
      const nextIndex = Math.max(0, Math.min(screens.length - 1, targetIndex))
      if (currentIndex === -1 || nextIndex === currentIndex) {
        return
      }

      const screenIds = screens.map((screen) => screen.id)
      const [moved] = screenIds.splice(currentIndex, 1)
      if (!moved) {
        return
      }
      screenIds.splice(nextIndex, 0, moved)

      const revision = screenListEventRevision.current
      try {
        setLastError(null)
        const nextScreens = await client.request<StreamScreen[]>('screens.reorder', { screenIds })
        if (clientRef.current === client && screenListEventRevision.current === revision)
          setScreens(nextScreens)
      } catch (error) {
        reportError(error, { action: 'move', object: 'the takeover' })
      }
    },
    [client, isSessionActive, reportError, screens]
  )

  const activateScreen = useCallback(
    async (screenId: string): Promise<boolean> => {
      if (!client) {
        toastOffline(SHOW_TAKEOVER)
        return false
      }

      try {
        setLastError(null)
        const screen = await client.request<StreamScreen>('screens.activate', { screenId })
        commitActiveScreen(screen)
        return true
      } catch (error) {
        const failurePolicy = await loadCommandFailurePolicy()
        if (failurePolicy.failureCode(error) !== 'request-outcome-unknown') {
          reportError(error, SHOW_TAKEOVER)
          return false
        }
        const authoritative = await client
          .request<StreamScreen | null>('screens.active', undefined, { timeoutMs: 2_000 })
          .catch(() => undefined)
        if (authoritative !== undefined) {
          commitActiveScreen(authoritative)
        }
        if (failurePolicy.screenActivateFailureCanReconcile(error, screenId, authoritative)) {
          return true
        }
        reportError(error, SHOW_TAKEOVER)
        return false
      }
    },
    [client, commitActiveScreen, reportError]
  )

  const clearActiveScreen = useCallback(async (): Promise<boolean> => {
    if (!client) {
      toastOffline(TAKE_OFF_TAKEOVER)
      return false
    }

    try {
      setLastError(null)
      await client.request<StreamScreen | null>('screens.clear')
      commitActiveScreen(null)
      return true
    } catch (error) {
      const failurePolicy = await loadCommandFailurePolicy()
      if (failurePolicy.failureCode(error) !== 'request-outcome-unknown') {
        reportError(error, TAKE_OFF_TAKEOVER)
        return false
      }
      const authoritative = await client
        .request<StreamScreen | null>('screens.active', undefined, { timeoutMs: 2_000 })
        .catch(() => undefined)
      if (authoritative !== undefined) {
        commitActiveScreen(authoritative)
      }
      if (failurePolicy.screenClearFailureCanReconcile(error, authoritative)) {
        return true
      }
      reportError(error, TAKE_OFF_TAKEOVER)
      return false
    }
  }, [client, commitActiveScreen, reportError])

  const disconnectPlatformAccount = useCallback(
    async (platform: PlatformAccount['platform']) => {
      if (!client || wsStatus !== 'connected') {
        toastOffline()
        return
      }

      try {
        setLastError(null)
        await client.request<PlatformAccount | null>('platformAccounts.disconnect', { platform })
        await refreshPlatformAccountsForClient(client)
        setCaptureConfig((current) => {
          const targets = current.streaming.targets.map((target) =>
            target.platform === platform
              ? {
                  ...target,
                  accountId: undefined,
                  accountLabel: undefined,
                  streamKeySecretRef: undefined,
                  platformBroadcastId: undefined,
                  platformStreamId: undefined
                }
              : target
          )
          return bridgeStreamingToLegacy({
            ...current,
            streaming: { ...current.streaming, targets }
          })
        })
        toast.success(`Disconnected ${platformLabel(platform)}`)
      } catch (error) {
        reportError(error, { action: 'disconnect', object: platformLabel(platform) })
      }
    },
    [client, refreshPlatformAccountsForClient, reportError, wsStatus]
  )

  const connectPlatformAccount = useCallback(
    async (
      platform: PlatformAccount['platform'],
      options?: PlatformConnectOptions,
      flow?: { showsBrowserStep?: boolean }
    ): Promise<string | null> => {
      if (oauthUnavailableReason(platform)) {
        // Silent: the destination card renders the unavailable reason inline
        // right next to the control that triggers this, so the toast only
        // duplicated visible copy (owner request 2026-08-14).
        return null
      }
      if (!client || wsStatus !== 'connected') {
        toastOffline()
        return null
      }
      if (!window.videorc?.openOAuthUrl) {
        console.warn('[oauth] no browser launcher in this renderer')
        return null
      }

      try {
        setLastError(null)
        const redirectUri = await window.videorc.getOAuthCallbackRedirectUri(platform)
        // A pass-through: callers send `platformConnectOptions(platform)` or,
        // from a permission row, `permissionReconnectOptions(platform)`
        // (shared/platform-scopes, kept out of this eager bundle), and the
        // backend keeps any optional scope the account already holds.
        // Plan 140, S5.
        const optionalScopes = options?.optionalScopes?.length
          ? { optionalScopes: [...options.optionalScopes] }
          : {}
        const params = redirectUri
          ? { platform, redirectUri, ...optionalScopes }
          : { platform, ...optionalScopes }
        const result = await client.request<OAuthStartResult>(
          'platformAccounts.oauth.startProvider',
          params
        )
        await window.videorc.openOAuthUrl(result.authUrl)
        // Auto-open uses the DEFAULT browser, which is often NOT the browser
        // the user is signed into the platform with. Keep the link copyable so
        // it can be pasted into the right one. Stays until dismissed: device
        // authorizations (Twitch) can take a while, and a 4-second toast is
        // gone long before the user has switched browsers and signed in.
        // Callback-URL registration hints live in docs/distribution.md — they
        // are developer-portal instructions, not something an end user can act
        // on, so the toast stays quiet.
        if (!flow?.showsBrowserStep) {
          await showBrowserApproval('Approve the connection in your browser', result.authUrl)
        }
        return result.authUrl
      } catch (error) {
        reportError(error, { action: 'connect', object: platformLabel(platform) })
        return null
      }
    },
    [client, reportError, wsStatus]
  )

  const signOutAccount = useCallback(async () => {
    const signOut = window.videorc?.signOutAccount
    if (!signOut) {
      return
    }
    const coordinator = accountSnapshotCoordinatorRef.current
    const mutation = coordinator.beginMutation()
    accountRefreshInFlightRef.current = null
    try {
      const nextAccount = await signOut()
      if (!coordinator.canCommit(mutation)) return
      setAccount(nextAccount)
      coordinator.finishMutation(mutation)
      if (client && wsStatus === 'connected') {
        await Promise.all([
          refreshAiReadinessForClient(client, nextAccount, () =>
            Boolean(coordinator.isCurrent(mutation) && clientRef.current === client)
          ),
          refreshEntitlementsForClient(client)
        ])
      }
    } catch (error) {
      reportError(error, { action: 'sign out' })
    } finally {
      coordinator.finishMutation(mutation)
    }
  }, [client, refreshAiReadinessForClient, refreshEntitlementsForClient, reportError, wsStatus])

  const completeAccountSignIn = useCallback(
    async (envelope: AccountCallbackEnvelope): Promise<'complete' | 'retry'> => {
      const api = window.videorc
      if (!client || wsStatus !== 'connected' || !api?.acknowledgeAccountCallback) {
        return 'retry'
      }

      const callbackUrl = new URL(envelope.url)
      const code = callbackUrl.searchParams.get('code')?.trim()
      const state = callbackUrl.searchParams.get('state')?.trim()
      const verifier = callbackUrl.searchParams.get('verifier')?.trim()
      if (
        callbackUrl.protocol !== 'videorc:' ||
        callbackUrl.hostname !== 'account' ||
        callbackUrl.pathname !== '/callback' ||
        !code ||
        !state ||
        !verifier ||
        state !== envelope.state
      ) {
        throw new Error("The sign-in link didn't match. Sign in again.")
      }
      const coordinator = accountSnapshotCoordinatorRef.current
      const mutation = coordinator.beginMutation()
      accountRefreshInFlightRef.current = null
      try {
        let nextAccount: VideorcAccountSnapshot
        try {
          nextAccount = await client.requestTyped('account.complete_sign_in', {
            code,
            state,
            verifier,
            intentGeneration: envelope.intentGeneration
          })
        } catch (error) {
          if (error instanceof BackendRequestError && error.code === 'account-sign-in-superseded') {
            // A newer sign-in or explicit sign-out is authoritative. Retire the
            // durable stale envelope; retrying it could never be correct.
            await api.acknowledgeAccountCallback(envelope.id)
            accountCallbacksCompletedRef.current.add(envelope.id)
            return 'complete'
          }
          throw error
        }
        // Backend persistence is the commit edge. Only ACK the durable envelope
        // after that commit; UI/readiness refresh is intentionally outside it.
        await api.acknowledgeAccountCallback(envelope.id)
        accountCallbacksCompletedRef.current.add(envelope.id)
        if (!coordinator.canCommit(mutation)) return 'complete'
        setAccount(nextAccount)
        coordinator.finishMutation(mutation)
        try {
          await Promise.all([
            refreshAiReadinessForClient(client, nextAccount, () =>
              Boolean(coordinator.isCurrent(mutation) && clientRef.current === client)
            ),
            refreshEntitlementsForClient(client)
          ])
        } catch (error) {
          reportError(error)
        }
        return 'complete'
      } finally {
        coordinator.finishMutation(mutation)
      }
    },
    [client, refreshAiReadinessForClient, refreshEntitlementsForClient, reportError, wsStatus]
  )

  useEffect(() => {
    if (
      !window.videorc?.getPendingAccountCallbacks ||
      !window.videorc.acknowledgeAccountCallback ||
      !window.videorc.onAccountCallback ||
      !client ||
      wsStatus !== 'connected'
    ) {
      return
    }

    let disposed = false
    const retryAttempts = new Map<string, number>()
    const retryTimers = new Set<number>()
    const ownedCallbackIds = new Set<string>()
    const exhaustedCallbackIds = new Set<string>()
    const inFlightCallbacks = accountCallbacksInFlightRef.current
    const exhaustRetries = (envelope: AccountCallbackEnvelope): void => {
      retryAttempts.delete(envelope.id)
      ownedCallbackIds.delete(envelope.id)
      inFlightCallbacks.delete(envelope.id)
      exhaustedCallbackIds.add(envelope.id)
      console.warn('[account] sign-in callback retries exhausted; kept unacknowledged')
      notifyOnce('account-callback-retry', 'error', "Couldn't finish signing in", {
        description: 'Sign in again from the account menu.',
        action: { label: 'Sign in', onClick: beginVideorcSignIn }
      })
    }
    const scheduleRetry = (envelope: AccountCallbackEnvelope): void => {
      if (disposed) return
      const attempt = retryAttempts.get(envelope.id) ?? 0
      const retryDelayMs = accountCallbackRetryDelayMs(
        envelope.receivedAtMs,
        envelope.expiresAtMs,
        attempt,
        Date.now()
      )
      if (retryDelayMs === null) {
        exhaustRetries(envelope)
        return
      }
      retryAttempts.set(envelope.id, attempt + 1)
      if (attempt === 0) {
        notifyOnce('account-callback-retry', 'info', 'Finishing sign-in…')
      }
      const timer = window.setTimeout(() => {
        retryTimers.delete(timer)
        inFlightCallbacks.delete(envelope.id)
        processEnvelope(envelope)
      }, retryDelayMs)
      retryTimers.add(timer)
    }
    const processEnvelope = (envelope: AccountCallbackEnvelope): void => {
      if (
        disposed ||
        exhaustedCallbackIds.has(envelope.id) ||
        accountCallbacksCompletedRef.current.has(envelope.id) ||
        inFlightCallbacks.has(envelope.id)
      ) {
        return
      }
      ownedCallbackIds.add(envelope.id)
      inFlightCallbacks.add(envelope.id)
      void completeAccountSignIn(envelope)
        .then((disposition) => {
          if (disposition === 'retry' && !disposed) {
            scheduleRetry(envelope)
            return
          }
          retryAttempts.delete(envelope.id)
          ownedCallbackIds.delete(envelope.id)
          inFlightCallbacks.delete(envelope.id)
        })
        .catch(() => scheduleRetry(envelope))
    }
    void window.videorc
      .getPendingAccountCallbacks()
      .then((envelopes) => envelopes.forEach(processEnvelope))
      .catch(reportError)
    const unsubscribe = window.videorc.onAccountCallback(processEnvelope)
    return () => {
      disposed = true
      retryTimers.forEach((timer) => window.clearTimeout(timer))
      ownedCallbackIds.forEach((id) => inFlightCallbacks.delete(id))
      unsubscribe()
    }
  }, [client, completeAccountSignIn, reportError, wsStatus])

  const completeProviderOAuthCallback = useCallback(
    async (envelope: OAuthCallbackEnvelope): Promise<'complete' | 'retry'> => {
      const api = window.videorc
      if (!client || wsStatus !== 'connected' || !api?.acknowledgeOAuthCallback) {
        return 'retry'
      }

      const parsed = new URL(envelope.url)
      if (
        parsed.protocol !== 'videorc:' ||
        parsed.hostname !== 'oauth' ||
        parsed.pathname !== '/callback' ||
        parsed.username ||
        parsed.password ||
        parsed.port ||
        parsed.hash
      ) {
        throw new Error("The connect link wasn't valid. Connect again.")
      }

      const state = parsed.searchParams.get('state')?.trim()
      if (!state || state !== envelope.state) {
        throw new Error("The connect link didn't match. Connect again.")
      }

      const params: OAuthCompleteParams = {
        state,
        code: parsed.searchParams.get('code') ?? undefined,
        error: parsed.searchParams.get('error') ?? undefined,
        errorDescription: parsed.searchParams.get('error_description') ?? undefined
      }

      // The backend consumes the pending OAuth state and persists any token.
      // Only then may the main-process queue discard its single-use callback.
      const result = await client.requestTyped('platformAccounts.oauth.complete', params)
      if (result.retryable) {
        return 'retry'
      }
      await api.acknowledgeOAuthCallback(envelope.id)
      providerOAuthCallbacksCompletedRef.current.add(envelope.id)
      return 'complete'
    },
    [client, wsStatus]
  )

  useEffect(() => {
    if (
      !window.videorc?.getPendingOAuthCallbacks ||
      !window.videorc.acknowledgeOAuthCallback ||
      !window.videorc.onOAuthCallbackUrl ||
      !client ||
      wsStatus !== 'connected'
    ) {
      return
    }

    let disposed = false
    const retryAttempts = new Map<string, number>()
    const retryTimers = new Set<number>()
    const ownedCallbackIds = new Set<string>()
    const exhaustedCallbackIds = new Set<string>()
    const inFlightCallbacks = providerOAuthCallbacksInFlightRef.current
    const exhaustRetries = (envelope: OAuthCallbackEnvelope): void => {
      retryAttempts.delete(envelope.id)
      ownedCallbackIds.delete(envelope.id)
      inFlightCallbacks.delete(envelope.id)
      exhaustedCallbackIds.add(envelope.id)
      // Plan 094 (S3): the same id as the callback results, so this updates
      // the one connect toast instead of adding a final one.
      void loadSessionRuntimeRecovery().then((runtime) => runtime.showOAuthCallbackExhausted())
    }
    const scheduleRetry = (envelope: OAuthCallbackEnvelope): void => {
      if (disposed) return
      const attempt = retryAttempts.get(envelope.id) ?? 0
      const retryDelayMs = providerOAuthRetryDelayMs(envelope.receivedAtMs, attempt, Date.now())
      if (retryDelayMs === null) {
        exhaustRetries(envelope)
        return
      }
      retryAttempts.set(envelope.id, attempt + 1)
      if (attempt === 0) {
        notifyOnce('oauth-callback-retry', 'info', 'Finishing the connection…')
      }
      const timer = window.setTimeout(() => {
        retryTimers.delete(timer)
        inFlightCallbacks.delete(envelope.id)
        processEnvelope(envelope)
      }, retryDelayMs)
      retryTimers.add(timer)
    }
    const processEnvelope = (envelope: OAuthCallbackEnvelope): void => {
      if (
        disposed ||
        exhaustedCallbackIds.has(envelope.id) ||
        providerOAuthCallbacksCompletedRef.current.has(envelope.id) ||
        inFlightCallbacks.has(envelope.id)
      ) {
        return
      }
      ownedCallbackIds.add(envelope.id)
      inFlightCallbacks.add(envelope.id)
      void completeProviderOAuthCallback(envelope)
        .then((disposition) => {
          if (disposition === 'retry' && !disposed) {
            scheduleRetry(envelope)
            return
          }
          retryAttempts.delete(envelope.id)
          ownedCallbackIds.delete(envelope.id)
          inFlightCallbacks.delete(envelope.id)
        })
        .catch(() => {
          scheduleRetry(envelope)
        })
    }
    void window.videorc
      .getPendingOAuthCallbacks()
      .then((envelopes) => envelopes.forEach(processEnvelope))
      .catch(reportError)
    const unsubscribe = window.videorc.onOAuthCallbackUrl(processEnvelope)
    return () => {
      disposed = true
      retryTimers.forEach((timer) => window.clearTimeout(timer))
      ownedCallbackIds.forEach((id) => inFlightCallbacks.delete(id))
      unsubscribe()
    }
  }, [client, completeProviderOAuthCallback, reportError, wsStatus])

  const patchStreamMetadataDraft = useCallback((patch: Partial<StreamMetadataDraft>) => {
    setStreamMetadataDraft((current) => (current ? { ...current, ...patch } : current))
    setStreamMetadataValidation(null)
  }, [])

  const patchStreamTargetMetadataDraft = useCallback(
    (
      platform: StreamMetadataDraft['targetOverrides'][number]['platform'],
      patch: Partial<StreamMetadataDraft['targetOverrides'][number]>
    ) => {
      setStreamMetadataDraft((current) =>
        current
          ? {
              ...current,
              targetOverrides: current.targetOverrides.map((target) =>
                target.platform === platform ? { ...target, ...patch } : target
              )
            }
          : current
      )
      setStreamMetadataValidation(null)
    },
    []
  )

  const saveStreamMetadataDraft = useCallback(async () => {
    if (!client || wsStatus !== 'connected') {
      toastOffline()
      return
    }
    if (!streamMetadataDraft) {
      toast.warning('Stream details are still loading', { description: 'Try again in a moment.' })
      return
    }

    try {
      setLastError(null)
      setStreamMetadataSavePending(true)
      const validation = await client.request<StreamMetadataValidation>(
        'streamTargets.metadata.validate',
        streamMetadataDraft
      )
      setStreamMetadataValidation(validation)
      const saved = await client.request<StreamMetadataDraft>(
        'streamTargets.metadata.update',
        streamMetadataDraft
      )
      setStreamMetadataDraft(saved)
      // The form is the confirmation of a save; only what still needs work is news.
      if (!validation.valid) {
        const count = validation.issues.length
        toast.warning(
          count > 0
            ? `Saved. ${plural(count, 'detail needs', 'details need')} attention before you go live`
            : 'Saved. Some details need attention before you go live',
          { id: 'stream-details-saved' }
        )
      }
    } catch (error) {
      reportError(error, { action: 'save', object: 'the stream details' })
    } finally {
      setStreamMetadataSavePending(false)
    }
  }, [client, reportError, streamMetadataDraft, wsStatus])

  const runtimeInfoKnown = runtimeInfo !== null
  useEffect(() => {
    if (firstRunSetupOpen || runtimeInfo?.disableAutoPreview) {
      return
    }
    if (
      !client ||
      wsStatus !== 'connected' ||
      isSessionActive ||
      !health?.ffmpeg.available ||
      !previewDevicesSignature
    ) {
      return
    }

    // PH-08 (11-20): a connection's first start runs at once when the working
    // sources are reconciled with the device list in hand (the reconcile bumps
    // the nonce), instead of 500 ms after the launch batch; later changes keep
    // the debounce. Runtime info and the shell's first-run decision first: they
    // hold the smoke flags and whether setup (which holds preview) opens.
    const launchStart =
      autoPreviewStartedForRef.current !== client &&
      runtimeInfoKnown &&
      firstRunDecided &&
      sourcesReconciledForRef.current === deviceListRef.current
    const timer = window.setTimeout(
      () => {
        autoPreviewStartedForRef.current = client
        void refreshPreview({ unasked: true })
      },
      launchStart ? 0 : 500
    )

    return () => window.clearTimeout(timer)
  }, [
    client,
    health?.ffmpeg.available,
    isSessionActive,
    previewDevicesSignature,
    previewRefreshNonce,
    refreshPreview,
    firstRunDecided,
    firstRunSetupOpen,
    runtimeInfo?.disableAutoPreview,
    runtimeInfoKnown,
    wsStatus
  ])

  // Why a start cannot run, for the intent asked (plan 174 S3.1, B-3 and
  // B-9): one function behind the Record button, the Go Live button, the
  // hotkeys, ⌘K and the remotes, read with that start's own flags rather
  // than the saved mode.
  const startBlockedReasonFor = useCallback(
    (intent: SessionStartIntent): string | null => {
      // The start-blocking copy table (plan 174 B-22): what to do next, never
      // "Backend socket is closed." or "Checking FFmpeg…".
      const disconnected = connectionBlockedReason(wsStatus)
      if (disconnected) {
        return disconnected
      }
      if (transportSessionActive) {
        return START_BLOCKED_COPY.sessionRunning
      }
      if (!intent.record && !intent.stream) {
        return START_BLOCKED_COPY.noOutput
      }
      // Plan 224 C-G6: in a talk show the runner composes from the room, so
      // the local scene's sources never block a start; the runner's own
      // recording problem does (the wire notes' `recording.problem`).
      if (talkShowRoomOpen) {
        return (
          talkShowOutputStartProblem(captureConfig, cloudStatus, intent) ??
          talkShowStartBlockedReason(cloudStatus, intent)
        )
      }
      const config = captureConfigForIntent(captureConfig, intent)
      const turnedOff = sceneSourcesTurnedOff(
        { layout: config.layout, sources: usingVisualSources(config.sources), background: null },
        deviceList.devices
      )
      // Plan 210 D1: a scene made for an app whose window isn't there holds
      // Screen None until it is. The start says why in S2's words, never
      // "Screen is set to None".
      const activeApp = activeSavedSceneId
        ? sceneLibrary.scenes.find((scene) => scene.id === activeSavedSceneId)?.visual.sources.app
        : undefined
      if (turnedOff.screen && activeApp) {
        const state = savedSceneAppStates[activeSavedSceneId!]
        return appWindowFailureCopy(
          activeApp.name,
          `app-${state && state !== 'ready' ? state : 'not-running'}`
        )
      }
      const sourceBlocked = sceneSourceBlockedReason(
        turnedOff,
        config.layout,
        config.sources,
        deviceList.devices
      )
      if (sourceBlocked) {
        return sourceBlocked
      }
      const recordingProfileGate = intent.record
        ? videoProfileEntitlementGate({ entitlements, kind: 'recording', video: config.video })
        : { allowed: true as const }
      if (!recordingProfileGate.allowed) {
        return recordingProfileGate.reason
      }
      const streamingProfileGate = intent.stream
        ? resolvedStreamingProfileEntitlementGate(config, entitlements)
        : { allowed: true as const }
      if (!streamingProfileGate.allowed) {
        return streamingProfileGate.reason
      }
      const compatibility = videoProfileCompatibility(config, runtimeInfo?.platform)
      if (compatibility.blockingReason) {
        return compatibility.blockingReason
      }
      if (intent.stream && livestreamingEntitlementReason) {
        return livestreamingEntitlementReason
      }
      if (intent.stream) {
        const goLiveGate = goLiveEntitlementGate({ entitlements, streaming: config.streaming })
        if (!goLiveGate.allowed) {
          return goLiveGate.reason
        }
        if (!areEnabledStreamTargetsStartReady(config.streaming)) {
          return config.streaming.targets.some((target) => target.enabled)
            ? START_BLOCKED_COPY.destinationSetup
            : START_BLOCKED_COPY.noDestination
        }
      }
      if (!health) {
        return START_BLOCKED_COPY.checkingRecorder
      }
      if (!health.ffmpeg.available) {
        return START_BLOCKED_COPY.recorderMissing
      }
      // Only a finished verdict blocks here. A check that is still running or
      // failed is settled when Go Live is pressed: the start waits for it.
      if (
        intent.stream &&
        currentStreamOutputTopologyRequestKey &&
        streamOutputTopologyPreflight.state === 'ready'
      ) {
        const topologyReason = streamOutputTopologyBlockReason(
          streamOutputTopologyPreflight,
          currentStreamOutputTopologyRequestKey
        )
        if (topologyReason) {
          return topologyReason
        }
      }

      return null
    },
    [
      activeSavedSceneId,
      captureConfig,
      cloudStatus,
      talkShowRoomOpen,
      currentStreamOutputTopologyRequestKey,
      deviceList.devices,
      entitlements,
      health,
      transportSessionActive,
      livestreamingEntitlementReason,
      runtimeInfo?.platform,
      savedSceneAppStates,
      sceneLibrary.scenes,
      streamOutputTopologyPreflight,
      wsStatus
    ]
  )
  /** The saved output mode's reason: `canStart` and the smokes' `streamingState()`. */
  const startBlockedReason = startBlockedReasonFor(savedModeIntent(captureConfig))
  const recordBlockedReason = startBlockedReasonFor(RECORD_INTENT)
  const liveStreamBlockedReason = startBlockedReasonFor(
    livestreamIntent(captureConfig.recordEnabled)
  )

  const activatePreparedYouTubeBroadcasts = useCallback(
    async (streamingForStart: StreamingSettings, runId: number, sessionId?: string) => {
      if (!client) {
        return
      }

      const youtubeTargets = preparedYouTubeActivationTargets(streamingForStart)

      for (const target of youtubeTargets) {
        const broadcastId = target.platformBroadcastId
        const streamId = target.platformStreamId
        if (!broadcastId || !streamId) {
          continue
        }
        if (platformLifecycleRun.current !== runId) {
          return
        }

        try {
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'connecting',
                  message: 'Waiting for YouTube ingest.'
                }
              })
            })
          )

          if (talkShowRoomOpenRef.current && sessionId) {
            const { waitForCloudProviderOutput } = await import('@/lib/cloud-provider-lifecycle')
            await waitForCloudProviderOutput({
              showId: sessionId,
              targetId: target.id,
              current: () => platformLifecycleRun.current === runId,
              read: () => client.requestTyped('cloud.status'),
              sleep: delay
            })
          }
          let lastStatus: YouTubeStreamStatusResult | null = null
          for (let attempt = 0; !target.scheduledEventId && attempt < 8; attempt += 1) {
            if (platformLifecycleRun.current !== runId) {
              return
            }
            lastStatus = await client.request<YouTubeStreamStatusResult>(
              'streamTargets.youtube.streamStatus',
              {
                accountId: target.accountId,
                streamId
              }
            )
            if (platformLifecycleRun.current !== runId) {
              return
            }
            const statusSnapshot = lastStatus
            setCaptureConfig((current) =>
              bridgeStreamingToLegacy({
                ...current,
                streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                  status: {
                    state: statusSnapshot.active ? 'connecting' : 'warning',
                    message: statusSnapshot.message
                  }
                })
              })
            )
            if (statusSnapshot.active) {
              break
            }
            await delay(2000)
          }

          if (!target.scheduledEventId && !lastStatus?.active) {
            throw new Error(lastStatus?.message ?? "YouTube ingest didn't become active yet.")
          }
          if (platformLifecycleRun.current !== runId) {
            return
          }

          const transitionRequest = (
            target.scheduledEventId
              ? import('@/lib/scheduled-streams').then(({ scheduledTargetOperation }) =>
                  scheduledTargetOperation<YouTubeBroadcastTransitionResult>(
                    client,
                    'activate',
                    target.scheduledEventId!,
                    { attemptId: target.scheduledAttemptId, sessionId }
                  )
                )
              : client.request<YouTubeBroadcastTransitionResult>(
                  'streamTargets.youtube.transition',
                  {
                    accountId: target.accountId,
                    broadcastId,
                    status: 'live'
                  }
                )
          ).then((result) => {
            assertYouTubeTransitionConfirmed(result, 'live')
            return result
          })
          const mutationEntry = sessionId
            ? {
                sessionId,
                promise: transitionRequest.then(
                  () => streamingForStart,
                  () => streamingForStart
                )
              }
            : null
          if (mutationEntry) {
            platformLifecycleMutationRef.current = mutationEntry
          }
          try {
            await transitionRequest
          } finally {
            if (platformLifecycleMutationRef.current === mutationEntry) {
              platformLifecycleMutationRef.current = null
            }
          }
          if (platformLifecycleRun.current !== runId) {
            return
          }
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'live',
                  message: 'YouTube broadcast is live.'
                }
              })
            })
          )
        } catch (error) {
          if (platformLifecycleRun.current !== runId) {
            return
          }
          const message = error instanceof Error ? error.message : String(error)
          // Plan 094: on quota the broadcast still goes live by itself
          // (enableAutoStart) once ingest arrives; say so instead of "review".
          const quotaPaused = isYouTubeQuotaPausedError(error)
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'warning',
                  message: quotaPaused ? message : `YouTube go-live needs review: ${message}`
                }
              })
            })
          )
          ;(await loadSessionRuntimeRecovery()).showYouTubeBroadcastToast('start', target, message)
        }
      }
    },
    [client]
  )

  const activatePreparedXBroadcasts = useCallback(
    async (
      streamingForStart: StreamingSettings,
      runId: number,
      sessionId?: string
    ): Promise<StreamingSettings> => {
      if (!client) {
        return streamingForStart
      }

      const xTargets = preparedXActivationTargets(streamingForStart)
      let nextStreaming = streamingForStart

      for (const target of xTargets) {
        const sourceId = target.platformStreamId
        const region = target.platformBroadcastId
        if (!sourceId || !region) {
          continue
        }
        if (platformLifecycleRun.current !== runId) {
          return nextStreaming
        }

        try {
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'connecting',
                  message: 'Waiting for X ingest.'
                }
              })
            })
          )

          if (talkShowRoomOpenRef.current && sessionId) {
            const { waitForCloudProviderOutput } = await import('@/lib/cloud-provider-lifecycle')
            await waitForCloudProviderOutput({
              showId: sessionId,
              targetId: target.id,
              current: () => platformLifecycleRun.current === runId,
              read: () => client.requestTyped('cloud.status'),
              sleep: delay
            })
          }
          // Metadata (title, announce-on-timeline) is derived backend-side
          // from the stream metadata draft — never hardcoded here. A saved
          // broadcast goes live through its own schedule instead of a fresh
          // create+publish pair.
          const publishRequest = target.scheduledEventId
            ? import('@/lib/scheduled-streams').then(({ scheduledTargetOperation }) =>
                scheduledTargetOperation<XPublishResult>(
                  client,
                  'activate',
                  target.scheduledEventId!,
                  { attemptId: target.scheduledAttemptId, sessionId }
                )
              )
            : client.request<XPublishResult>('streamTargets.x.publish', {
                accountId: target.accountId,
                sourceId,
                sessionId
              })
          const publishedStreamingPromise = publishRequest.then((result) =>
            patchPreparedStreamTarget(nextStreaming, target.id, {
              accountId: result.accountId,
              platformBroadcastId: result.broadcastId,
              platformStreamId: result.mediaKey,
              status: {
                state: 'live',
                message: `X broadcast is live: ${result.shareUrl}`,
                redactedUrl: result.shareUrl
              }
            })
          )
          const mutationEntry = sessionId
            ? {
                sessionId,
                promise: publishedStreamingPromise.then(
                  (streaming) => streaming,
                  () => nextStreaming
                )
              }
            : null
          if (mutationEntry) {
            platformLifecycleMutationRef.current = mutationEntry
          }
          let result: XPublishResult
          try {
            result = await publishRequest
            nextStreaming = await publishedStreamingPromise
          } finally {
            if (platformLifecycleMutationRef.current === mutationEntry) {
              platformLifecycleMutationRef.current = null
            }
          }

          const publishedBroadcastEndKey = JSON.stringify([result.accountId, result.broadcastId])
          xEndInFlightByBroadcastRef.current.delete(publishedBroadcastEndKey)
          xEndedBroadcastResultsRef.current.delete(publishedBroadcastEndKey)
          const publishedStatus: StreamTargetStatus = {
            state: 'live',
            message: `X broadcast is live: ${result.shareUrl}`,
            redactedUrl: result.shareUrl
          }
          if (sessionId && platformLifecycleOwnerRef.current?.sessionId === sessionId) {
            platformLifecycleOwnerRef.current = {
              sessionId,
              streaming: nextStreaming
            }
          }

          if (platformLifecycleRun.current !== runId) {
            return nextStreaming
          }

          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                accountId: result.accountId,
                platformBroadcastId: result.broadcastId,
                platformStreamId: result.mediaKey,
                status: publishedStatus
              })
            })
          )

          if (sessionId) {
            try {
              const params: XLiveChatStartParams = {
                sessionId,
                broadcastId: result.broadcastId,
                mediaKey: result.mediaKey,
                targetId: target.id
              }
              await client.request<LiveChatSnapshot>('liveChat.x.start', params)
            } catch (chatError) {
              await showXBroadcastProblem('chat', target, chatError)
            }
          }
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error)
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'warning',
              message: `X go-live needs review: ${message}`
            }
          })
          if (platformLifecycleRun.current !== runId) {
            return nextStreaming
          }
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'warning',
                  message: `X go-live needs review: ${message}`
                }
              })
            })
          )
          await showXBroadcastProblem('start', target, error)
        }
      }
      return nextStreaming
    },
    [client]
  )

  const endXBroadcastOnce = useCallback(
    (
      target: StreamTargetSettings,
      broadcastId: string,
      sessionId?: string
    ): Promise<XEndResult> => {
      if (!client) {
        return Promise.reject(offlineError())
      }
      const endKey = JSON.stringify([target.accountId ?? '', broadcastId])
      const completed = xEndedBroadcastResultsRef.current.get(endKey)
      if (completed) {
        return Promise.resolve(completed)
      }
      const pending = xEndInFlightByBroadcastRef.current.get(endKey)
      if (pending?.client === client) {
        return pending.promise
      }

      const promise = client.request<XEndResult>('streamTargets.x.end', {
        accountId: target.accountId,
        broadcastId,
        sessionId
      })
      const entry = { client, promise }
      xEndInFlightByBroadcastRef.current.set(endKey, entry)
      void promise.then(
        (result) => {
          if (xEndInFlightByBroadcastRef.current.get(endKey) !== entry) {
            return
          }
          xEndInFlightByBroadcastRef.current.delete(endKey)
          xEndedBroadcastResultsRef.current.set(endKey, result)
          if (xEndedBroadcastResultsRef.current.size > 128) {
            const oldestKey = xEndedBroadcastResultsRef.current.keys().next().value
            if (oldestKey) {
              xEndedBroadcastResultsRef.current.delete(oldestKey)
            }
          }
        },
        () => {
          if (xEndInFlightByBroadcastRef.current.get(endKey) === entry) {
            xEndInFlightByBroadcastRef.current.delete(endKey)
          }
        }
      )
      return promise
    },
    [client]
  )

  // X's documented broadcast lifecycle is END first, THEN stop the encoder
  // ("After ending, stop your encoder"). Videorc used to do the opposite —
  // SIGKILL the RTMP leg mid-RUNNING, then send a posthumous END — which is
  // the prime suspect for sources going playback-dead on reuse (plan 031).
  // Returns the streaming settings with ended targets patched so a later
  // cleanup pass does not END the same broadcast twice.
  const endPreparedXBroadcasts = useCallback(
    async (
      streamingForCleanup: StreamingSettings,
      sessionId?: string,
      timeoutMs?: number
    ): Promise<StreamingSettings> => {
      if (!client) {
        return streamingForCleanup
      }
      let nextStreaming = streamingForCleanup
      const xTargets = preparedXCompletionTargets(streamingForCleanup)
      for (const target of xTargets) {
        const broadcastId = target.platformBroadcastId
        if (!broadcastId) {
          continue
        }
        try {
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'connecting',
                  message: 'Ending X broadcast.'
                }
              })
            })
          )
          const endRequest = endXBroadcastOnce(target, broadcastId, sessionId)
          // Never hold capture settlement hostage to a slow END. Keep the
          // underlying single-flight request registered, but bound every
          // caller's wait and retain the exact owner for a later retry.
          const result = timeoutMs
            ? await new Promise<XEndResult>((resolve, reject) => {
                const timeout = setTimeout(() => reject(new Error('x-end-timeout')), timeoutMs)
                void endRequest.then(
                  (value) => {
                    clearTimeout(timeout)
                    resolve(value)
                  },
                  (error) => {
                    clearTimeout(timeout)
                    reject(error)
                  }
                )
              })
            : await endRequest
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'stopped',
              message: result.message
            }
          })
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'stopped',
                  message: result.message
                }
              })
            })
          )
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error)
          if (message === 'x-end-timeout') {
            // Leave the target cleanup-eligible. The exact owner is retained
            // and a later settlement can rejoin the same request for a bounded
            // interval without issuing a duplicate END.
            continue
          }
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'warning',
              message: `X cleanup needs review: ${message}`,
              ...(target.status?.redactedUrl ? { redactedUrl: target.status.redactedUrl } : {})
            }
          })
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'warning',
                  message: `X cleanup needs review: ${message}`,
                  ...(target.status?.redactedUrl ? { redactedUrl: target.status.redactedUrl } : {})
                }
              })
            })
          )
          await showXBroadcastProblem('end', target, error)
        }
      }
      return nextStreaming
    },
    [client, endXBroadcastOnce]
  )

  const completeYouTubeBroadcastOnce = useCallback(
    (
      target: StreamTargetSettings,
      broadcastId: string
    ): Promise<YouTubeBroadcastTransitionResult> => {
      if (!client) {
        return Promise.reject(offlineError())
      }
      const completionKey = JSON.stringify([target.accountId ?? '', broadcastId])
      const completed = youtubeCompletedBroadcastResultsRef.current.get(completionKey)
      if (completed) {
        return Promise.resolve(completed)
      }
      const pending = youtubeCompletionInFlightByBroadcastRef.current.get(completionKey)
      if (pending?.client === client) {
        return pending.promise
      }

      const promise = client
        .request<YouTubeBroadcastTransitionResult>('streamTargets.youtube.transition', {
          accountId: target.accountId,
          broadcastId,
          status: 'complete'
        })
        .then((result) => {
          assertYouTubeTransitionConfirmed(result, 'complete')
          return result
        })
      const entry = { client, promise }
      youtubeCompletionInFlightByBroadcastRef.current.set(completionKey, entry)
      void promise.then(
        (result) => {
          if (youtubeCompletionInFlightByBroadcastRef.current.get(completionKey) !== entry) {
            return
          }
          youtubeCompletionInFlightByBroadcastRef.current.delete(completionKey)
          youtubeCompletedBroadcastResultsRef.current.set(completionKey, result)
          if (youtubeCompletedBroadcastResultsRef.current.size > 128) {
            const oldestKey = youtubeCompletedBroadcastResultsRef.current.keys().next().value
            if (oldestKey) {
              youtubeCompletedBroadcastResultsRef.current.delete(oldestKey)
            }
          }
        },
        () => {
          if (youtubeCompletionInFlightByBroadcastRef.current.get(completionKey) === entry) {
            youtubeCompletionInFlightByBroadcastRef.current.delete(completionKey)
          }
        }
      )
      return promise
    },
    [client]
  )

  const completePreparedPlatformBroadcasts = useCallback(
    async (
      streamingForCleanup: StreamingSettings,
      sessionId?: string,
      options?: { skipXCleanup?: boolean; xTimeoutMs?: number }
    ): Promise<PlatformBroadcastCleanupResult> => {
      if (!client) {
        return { streaming: streamingForCleanup, complete: false }
      }
      // Plan 243 D7: handed off or taken over, the broadcast goes on elsewhere.
      if (handedOffRef.current.includes(sessionId)) {
        return { streaming: streamingForCleanup, complete: true }
      }

      let nextStreaming = streamingForCleanup
      let complete = true
      const youtubeTargets = preparedYouTubeCompletionTargets(streamingForCleanup)
      for (const target of youtubeTargets) {
        const broadcastId = target.platformBroadcastId
        if (!broadcastId) {
          continue
        }
        try {
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'connecting',
              message: 'Completing YouTube broadcast.'
            }
          })
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'connecting',
                  message: 'Completing YouTube broadcast.'
                }
              })
            })
          )
          const scheduledResult = target.scheduledEventId
            ? await (
                await import('@/lib/scheduled-streams')
              ).scheduledTargetOperation<YouTubeBroadcastTransitionResult>(
                client,
                'releasePreparation',
                target.scheduledEventId,
                {
                  attemptId: target.scheduledAttemptId,
                  sessionId:
                    sessionId && !isPreparedPlatformLifecycleOwner(sessionId)
                      ? sessionId
                      : undefined
                }
              )
            : await completeYouTubeBroadcastOnce(target, broadcastId)
          const completionMessage =
            target.scheduledEventId && scheduledResult.lifecycleStatus === 'ready'
              ? 'Upcoming event preserved.'
              : 'YouTube broadcast ended.'
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'stopped',
              message: completionMessage
            }
          })
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, {
                status: {
                  state: 'stopped',
                  message: completionMessage
                }
              })
            })
          )
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error)
          // Plan 094 (bug 1): a `complete` refused on quota, or for a broadcast
          // that no longer exists, is settled. YouTube ends the broadcast on
          // its own (enableAutoStop); retaining it would block every later
          // Record and Go Live until the reset. Network and 5xx keep the
          // retain-and-retry path.
          const settled =
            isSettledYouTubeCompletionError(error) &&
            (!target.scheduledEventId || !isYouTubeQuotaPausedError(error))
          if (!settled) {
            complete = false
          }
          const status = settled
            ? { state: 'stopped' as const, message }
            : { state: 'warning' as const, message: `YouTube cleanup needs review: ${message}` }
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, { status })
          setCaptureConfig((current) =>
            bridgeStreamingToLegacy({
              ...current,
              streaming: patchPreparedStreamTarget(current.streaming, target.id, { status })
            })
          )
          ;(await loadSessionRuntimeRecovery()).showYouTubeBroadcastToast('end', target, message)
        }
      }

      if (!options?.skipXCleanup) {
        nextStreaming = await endPreparedXBroadcasts(
          nextStreaming,
          sessionId,
          options?.xTimeoutMs ?? PLATFORM_CLEANUP_X_END_TIMEOUT_MS
        )
      }
      if (preparedXCompletionTargets(nextStreaming).length > 0) {
        complete = false
      }
      // Saved X broadcasts release their preparation exactly once. The
      // scheduler module does it, so it loads only after such a session.
      if (
        nextStreaming.targets.some((target) => target.platform === 'x' && target.scheduledEventId)
      ) {
        const scheduled = await import('@/lib/scheduled-streams')
        const released = await scheduled.releaseScheduledXPreparations(
          client,
          nextStreaming,
          sessionId && !isPreparedPlatformLifecycleOwner(sessionId) ? sessionId : undefined
        )
        const settled = released.streaming
        nextStreaming = settled
        if (!released.complete) complete = false
        setCaptureConfig((current) =>
          bridgeStreamingToLegacy({
            ...current,
            streaming: scheduled.settleScheduledXTargets(current.streaming, settled)
          })
        )
      }
      return { streaming: nextStreaming, complete }
    },
    [client, completeYouTubeBroadcastOnce, endPreparedXBroadcasts]
  )
  const retainPlatformLifecycleOwner = useCallback((owner: PlatformLifecycleOwner) => {
    if (isPreparedPlatformLifecycleOwner(owner.sessionId)) {
      const retained = preparedPlatformLifecycleOwnersRef.current
      const existingIndex = retained.findIndex(
        (candidate) => candidate.sessionId === owner.sessionId
      )
      if (existingIndex >= 0) {
        retained[existingIndex] = owner
      } else {
        retained.push(owner)
      }
      return
    }
    if (
      !platformLifecycleOwnerRef.current ||
      platformLifecycleOwnerRef.current.sessionId === owner.sessionId
    ) {
      platformLifecycleOwnerRef.current = owner
    }
  }, [])
  const createPreparedPlatformLifecycleOwner = useCallback(
    (streaming: StreamingSettings): PlatformLifecycleOwner => {
      preparedPlatformLifecycleOwnerSequenceRef.current += 1
      return {
        sessionId: `${PREPARED_PLATFORM_LIFECYCLE_OWNER_PREFIX}${preparedPlatformLifecycleOwnerSequenceRef.current}`,
        streaming
      }
    },
    []
  )
  const settleClaimedPlatformLifecycleOwner = useCallback(
    (
      owner: PlatformLifecycleOwner,
      task?: (owner: PlatformLifecycleOwner) => Promise<PlatformBroadcastCleanupResult>
    ): Promise<PlatformBroadcastCleanupResult> => {
      const pending = platformLifecycleSettlementRef.current
      if (pending?.sessionId === owner.sessionId) {
        return pending.promise
      }
      if (pending) {
        return Promise.reject(new UserFacingError(LIVESTREAM_STILL_SETTLING))
      }

      let resolvedOwner = owner
      const settlement = {} as PlatformLifecycleSettlement
      const promise = (async (): Promise<PlatformBroadcastCleanupResult> => {
        try {
          const mutation = platformLifecycleMutationRef.current
          if (mutation?.sessionId === owner.sessionId) {
            resolvedOwner = {
              sessionId: owner.sessionId,
              streaming: await mutation.promise
            }
          }
          const result = task
            ? await task(resolvedOwner)
            : await completePreparedPlatformBroadcasts(
                resolvedOwner.streaming,
                isPreparedPlatformLifecycleOwner(resolvedOwner.sessionId)
                  ? undefined
                  : resolvedOwner.sessionId
              )
          if (!result.complete) {
            retainPlatformLifecycleOwner({
              sessionId: owner.sessionId,
              streaming: result.streaming
            })
          }
          return result
        } catch (error) {
          retainPlatformLifecycleOwner(resolvedOwner)
          throw error
        } finally {
          if (platformLifecycleSettlementRef.current === settlement) {
            platformLifecycleSettlementRef.current = null
          }
        }
      })()
      settlement.sessionId = owner.sessionId
      settlement.promise = promise
      platformLifecycleSettlementRef.current = settlement
      return promise
    },
    [completePreparedPlatformBroadcasts, retainPlatformLifecycleOwner]
  )
  settleClaimedPlatformLifecycleOwnerRef.current = settleClaimedPlatformLifecycleOwner

  const settleRetainedPreparedPlatformLifecycles = useCallback(async (): Promise<boolean> => {
    const pending = platformLifecycleSettlementRef.current
    if (pending) {
      try {
        await pending.promise
      } catch (error) {
        reportError(error)
      }
    }

    while (preparedPlatformLifecycleOwnersRef.current.length > 0) {
      const retainedOwner = preparedPlatformLifecycleOwnersRef.current.shift()
      if (!retainedOwner) {
        break
      }
      try {
        const result = await settleClaimedPlatformLifecycleOwner(retainedOwner)
        if (!result.complete) {
          reportError(new UserFacingError(LIVESTREAM_STILL_SETTLING), { action: 'go live' })
          return false
        }
      } catch (error) {
        reportError(error)
        return false
      }
    }
    return true
  }, [reportError, settleClaimedPlatformLifecycleOwner])

  const settlePreparedPlatformLifecycle = useCallback(
    async (streaming: StreamingSettings): Promise<PlatformBroadcastCleanupResult> => {
      const owner = createPreparedPlatformLifecycleOwner(streaming)
      if (!(await settleRetainedPreparedPlatformLifecycles())) {
        retainPlatformLifecycleOwner(owner)
        return { streaming, complete: false }
      }
      try {
        return await settleClaimedPlatformLifecycleOwner(owner)
      } catch (error) {
        reportError(error)
        return { streaming, complete: false }
      }
    },
    [
      createPreparedPlatformLifecycleOwner,
      reportError,
      retainPlatformLifecycleOwner,
      settleClaimedPlatformLifecycleOwner,
      settleRetainedPreparedPlatformLifecycles
    ]
  )

  const settlePreviousPlatformLifecycle = useCallback(async (): Promise<boolean> => {
    if (!(await settleRetainedPreparedPlatformLifecycles())) {
      return false
    }
    const previousOwner = platformLifecycleOwnerRef.current
    if (!previousOwner) {
      return true
    }
    const claimedOwner = claimPlatformLifecycleOwner(previousOwner.sessionId)
    if (!claimedOwner) {
      return false
    }
    try {
      const result = await settleClaimedPlatformLifecycleOwner(claimedOwner)
      if (result.complete) {
        return true
      }
      reportError(new UserFacingError(LIVESTREAM_STILL_SETTLING), { action: 'go live' })
      return false
    } catch (error) {
      reportError(error)
      return false
    }
  }, [
    claimPlatformLifecycleOwner,
    reportError,
    settleClaimedPlatformLifecycleOwner,
    settleRetainedPreparedPlatformLifecycles
  ])

  const preparedGoLiveOutputRef = useRef<GoLiveOutput.GoLiveSessionOutput | null>(null)
  const runStartSessionRef = useRef<
    | ((
        streamingOverride?: StreamingSettings,
        preparedOutput?: GoLiveOutput.GoLiveSessionOutput | null,
        intent?: SessionStartIntent,
        suppressCaptions?: boolean,
        rpc?: SessionStartRpc,
        startGate?: GoLiveStartGate
      ) => Promise<boolean>)
    | null
  >(null)
  // Plan 255 D15: the streamer's own start (the dialog's, or a Retry)
  // checks the SRT Camera right before `session.start`: the hold can run
  // out after the dialog asked, and a Retry can come long after. A Retry
  // never carries "Go live anyway". Without it, no signal refuses the start,
  // and Go Live opens again to ask. Before the SRT chunk lands there is no
  // gate: the dialog and the agent's Go Live already treat an unloaded SRT
  // state as no signal, so only a Retry in that short window skips it.
  const dialogSrtStartGate = useCallback(
    (goLiveAnyway: boolean): GoLiveStartGate | undefined =>
      srtInputHostChunk?.srtStartGate(srtInputStateRef, goLiveAnyway),
    []
  )
  // The refused start is still pending when the gate answers, and Go Live
  // refuses to open over a pending start: it opens again once both settle,
  // as the same attempt, with the destinations it left out still out.
  const [srtAskAgain, setSrtAskAgain] = useState<{
    intent: SessionStartIntent
    excludedTargetIds: readonly string[]
    withoutCaptions: boolean
  } | null>(null)
  const askAgainAfterSrtRefusal = useCallback(
    (
      gate: GoLiveStartGate | undefined,
      excludedTargetIds: readonly string[] = goLiveExcludedTargetIdsRef.current
    ): void => {
      if (!gate || gate.refusal === null) return
      toast.warning('The SRT Camera has no signal', {
        id: 'srt-no-signal-start',
        description: 'Go Live opens again to ask before it starts.'
      })
      setSrtAskAgain({
        intent: livestreamIntent(captureConfigRef.current.recordEnabled),
        excludedTargetIds,
        withoutCaptions: suppressCaptionsChoiceRef.current
      })
    },
    []
  )
  useEffect(() => {
    if (srtAskAgain === null || startRequestPending || goLiveConfirmationPending) return
    setSrtAskAgain(null)
    // The attempt's own cleanup (above) has just cleared them, and the
    // preflight clears "Go live without captions": both come back.
    commitGoLiveExclusions(srtAskAgain.excludedTargetIds)
    void openGoLiveConfirmationRef.current?.(srtAskAgain.intent).then(() => {
      // Only for the dialog it reopened: no dialog, no attempt to keep it for.
      if (srtAskAgain.withoutCaptions && dialogOpenRef.current) setSuppressCaptionsForSession(true)
    })
  }, [commitGoLiveExclusions, srtAskAgain, startRequestPending, goLiveConfirmationPending])
  const runStartSession = useCallback(
    (
      streamingOverride?: StreamingSettings,
      preparedOutput?: GoLiveOutput.GoLiveSessionOutput | null,
      // Plan 174 S3.1: what this start asks for; the saved mode only for the
      // smokes' hook, never for a transport button.
      intent: SessionStartIntent = savedModeIntent(captureConfig),
      // A Go Live without the dialog says whether it skips captions (plan
      // 209 S10); every other start reads the session's choice.
      suppressCaptionsOverride?: boolean,
      // Plan 184 C5b: a cloud resume is the same start bound to the live show.
      // Its destinations are the runner's, so no account is checked and no
      // broadcast is activated here.
      rpc: SessionStartRpc = 'session.start',
      // A start gate (an agent's, the dialog's or a Retry's) checks the exact
      // composition once more right before the RPC (plan 255 D15). A cloud
      // resume picks up a show that is already live: no Go Live to ask in,
      // so it ignores the gate.
      startGate?: GoLiveStartGate
    ): Promise<boolean> => {
      // A scene change awaiting its proof has not reached this render's
      // scene: started now, the session would commit the scene it is
      // leaving. The start runs from the render that takes its scene.
      if (layoutIntentAwaitingProofRef.current !== null) {
        return new Promise<void>((resolve) => {
          layoutProofWaitersRef.current.push(resolve)
        }).then(() =>
          runStartSessionRef.current!(
            streamingOverride,
            preparedOutput,
            intent,
            suppressCaptionsOverride,
            rpc,
            startGate
          )
        )
      }
      const suppressCaptions = suppressCaptionsOverride ?? suppressCaptionsForSession
      // R2 B-H1: a resume's saved destinations are reconnect candidates, never
      // broadcasts this start may complete: no owner, no cleanup, success or not.
      const resumingCloudShow = rpc === 'cloud.show.resume'
      recordLatencyTrackerRef.current.markClick('start', performance.now(), 'session-call')
      const requestSnapshot = {
        captureConfig,
        sceneWithBackground,
        sceneEditMode,
        settings,
        streamingOverride,
        suppressCaptionsForSession: suppressCaptions,
        intent,
        rpc
      }
      const pendingStart = sessionStartInFlightRef.current
      if (pendingStart) {
        const sameRequest =
          pendingStart.captureConfig === requestSnapshot.captureConfig &&
          pendingStart.sceneWithBackground === requestSnapshot.sceneWithBackground &&
          pendingStart.sceneEditMode === requestSnapshot.sceneEditMode &&
          pendingStart.settings === requestSnapshot.settings &&
          pendingStart.streamingOverride === requestSnapshot.streamingOverride &&
          pendingStart.suppressCaptionsForSession === requestSnapshot.suppressCaptionsForSession &&
          pendingStart.rpc === requestSnapshot.rpc &&
          sameSessionStartIntent(pendingStart.intent, requestSnapshot.intent)
        if (sameRequest) {
          return pendingStart.promise
        }
        if (streamingOverride && !resumingCloudShow) {
          return pendingStart.promise
            .catch(() => false)
            .then(() => settlePreparedPlatformLifecycle(streamingOverride))
            .then(() => false)
        }
        return Promise.resolve(false)
      }

      // This start carries `sceneWithBackground` as this render holds it: a
      // scene change asked for before its session.start answers waits.
      let answerStartScene: () => void = () => undefined
      const startScene = new Promise<void>((resolve) => {
        answerStartScene = resolve
      })
      sessionStartScenePromiseRef.current = startScene
      const releaseStartScene = (): void => {
        if (sessionStartScenePromiseRef.current === startScene) {
          sessionStartScenePromiseRef.current = null
        }
        answerStartScene()
      }
      const startPromise = (async (): Promise<boolean> => {
        if (!client) {
          return false
        }
        if (!isSessionActive && !(await settlePreviousPlatformLifecycle())) {
          return false
        }
        const blockedReason = startBlockedReasonFor(intent)
        if (blockedReason) {
          if (!isSessionActive) {
            reportError(new Error(blockedReason))
          }
          return false
        }

        let streamingForStart: StreamingSettings | null = null
        let platformSessionId: string | undefined
        try {
          setLastError(null)
          noteSessionStartAttempt()
          setActiveStartIntent(intent)
          streamingForStart = streamingOverride ?? null
          // The session is built from the intent, never from the saved mode.
          let sessionCaptureConfig = captureConfigForIntent(captureConfig, intent)
          if (streamingForStart) {
            const output = preparedOutput
              ? { ...preparedOutput, streaming: streamingForStart }
              : await settleStreamOutputTopology(streamingForStart)
            if (output.reason) {
              throw new Error(output.reason)
            }
            streamingForStart = output.streaming
            sessionCaptureConfig = {
              ...sessionCaptureConfig,
              video: output.video,
              streaming: output.streaming
            }
            const notice = (await loadGoLiveOutput()).goLiveSessionOutputNotice(output)
            if (notice) {
              void loadPlatformNotifications().then((source) =>
                source.publishStreamOutputAdjusted(notice)
              )
            }
          }
          if (talkShowRoomOpenRef.current) {
            const outputProblem = talkShowOutputStartProblem(
              captureConfigRef.current,
              cloudStatusRef.current,
              intent,
              streamingForStart ?? undefined
            )
            if (outputProblem) throw new Error(outputProblem)
          }
          setStreamHealth(null)
          setStreamTargets([])
          setStartRequestPending(true)
          const lifecycleRunId = platformLifecycleRun.current + 1
          platformLifecycleRun.current = lifecycleRunId
          const enabledOauthTargets = resumingCloudShow
            ? []
            : (streamingForStart?.targets.filter(
                (target) => target.enabled && target.authMode === 'oauth'
              ) ?? [])
          if (enabledOauthTargets.length) {
            const validations = await validatePlatformAccountsForClient(client)
            let unhealthy: StreamTargetSettings | null = null
            let unhealthyMessage: string | null = null
            for (const target of enabledOauthTargets) {
              if (oauthUnavailableReason(target.platform)) {
                // Feature-flagged-off OAuth (YouTube pending Google review) is a
                // known product state: the go-live setup skips the target with an
                // inline status, so it must not block or toast here either.
                continue
              }
              if (target.platform === 'x') {
                const capability = await client.request<XNativeLiveCapability>(
                  'streamTargets.x.capability',
                  {
                    accountId: target.accountId
                  }
                )
                if (!capability.nativeAvailable) {
                  unhealthy = target
                  unhealthyMessage = capability.message
                  break
                }
                continue
              }
              const validation = validations.find((item) => item.platform === target.platform)
              if (!validation || !['valid', 'refreshed'].includes(validation.state)) {
                unhealthy = target
                unhealthyMessage = `Reconnect ${target.label} in Destinations → Setup, then go live.`
                break
              }
            }
            if (unhealthy) {
              throw new Error(
                unhealthyMessage ??
                  `Reconnect ${unhealthy.label} in Destinations → Setup, then go live.`
              )
            }
          }
          // Plan 224 C-G6: Go Live in a talk show. The platforms' setup ran
          // as today (the preflight, the YouTube broadcast); the destinations
          // go to the runner over the socket this computer already holds,
          // and no local session, leg or file starts. The YouTube and X
          // activations run against the show id, the way they run against a
          // session id; Stop completes them the same way.
          if (talkShowRoomOpenRef.current && streamingForStart) {
            // No local session starts, so no scene is committed.
            releaseStartScene()
            const talkStreaming = streamingForStart
            const cloudAfterGoLive = await startTalkShowLivestream(
              intent.record,
              cloudStatusRef.current?.recording?.active === true,
              async () => {
                commitCloudStatus(await client.requestTyped('cloud.recording.start'))
              },
              () => client.requestTyped('cloud.show.goLive', { streaming: talkStreaming })
            )
            commitCloudStatus(cloudAfterGoLive)
            const showId = cloudAfterGoLive.show?.id
            if (!showId) throw new Error('The cloud did not return the owning show.')
            platformLifecycleOwnerRef.current = { sessionId: showId, streaming: streamingForStart }
            await activatePreparedYouTubeBroadcasts(streamingForStart, lifecycleRunId, showId)
            streamingForStart = await activatePreparedXBroadcasts(
              streamingForStart,
              lifecycleRunId,
              showId
            )
            if (platformLifecycleRun.current === lifecycleRunId)
              platformLifecycleOwnerRef.current = {
                sessionId: showId,
                streaming: streamingForStart
              }
            return true
          }
          const optimisticRecording = isActiveRecordingState(recordingRef.current.state)
            ? recordingRef.current
            : {
                state: 'starting' as const,
                message: streamingOverride ? 'Preparing livestream…' : 'Preparing recording…'
              }
          applyRecordingStatus(optimisticRecording)
          const outputDirectory = settings.outputDirectoryHandle
            ? await window.videorc?.authorizeOutputDirectory?.(settings.outputDirectoryHandle)
            : null
          if (settings.outputDirectoryHandle && !outputDirectory) {
            throw new Error(
              'The recordings folder you chose isn’t available. Choose it again in Output → Where recordings go.'
            )
          }
          // Plan 219 S3: a picked window that is not already live may have
          // been closed and reopened under a new id. One window-list read,
          // only then; no match leaves the pick alone (never a display or
          // another window), and the backend names the refusal.
          if (
            shouldRefreshWindowListBeforeStart(
              sessionCaptureConfig.sources,
              previewScreenStatusRef.current
            )
          ) {
            try {
              const deviceRead = ++deviceListReadsRef.current.issued
              const freshDevices = await client.request<DeviceList>('devices.list')
              const rebound = rebindRememberedWindow(
                sessionCaptureConfig.sources,
                freshDevices.devices
              )
              if (rebound) {
                sessionCaptureConfig = { ...sessionCaptureConfig, sources: rebound }
                const patch = { windowId: rebound.windowId, windowName: rebound.windowName }
                setCaptureConfig((current) => ({
                  ...current,
                  sources: { ...current.sources, ...patch }
                }))
                captureConfigRef.current = {
                  ...captureConfigRef.current,
                  sources: { ...captureConfigRef.current.sources, ...patch }
                }
                if (deviceRead > deviceListReadsRef.current.committed) {
                  deviceListReadsRef.current.committed = deviceRead
                  setDeviceList(freshDevices)
                }
              }
            } catch (error) {
              // The start goes on with the saved id; S2's copy says what
              // happened to the window if it is gone.
              console.warn('[session-start] window list read before start failed', error)
            }
          }
          // Plan 231 D4: the vertical stream starts on the scene's 9:16 layout.
          const sessionParams = buildStartSessionParams({
            captureConfig: sessionCaptureConfig,
            scene: sceneWithBackground,
            sceneOnStream: storedScene(activeSavedSceneIdRef.current),
            sceneEditMode,
            settings,
            devices: deviceListRef.current.devices,
            suppressCaptionsForSession: suppressCaptions,
            // Plan 181 S7: the ring rides every session while the switch is on.
            replayArmed: replayArmedRef.current,
            platform: runtimeInfo?.platform
          })
          const authorizedOutput = {
            ...sessionParams.output,
            ...(outputDirectory ? { outputDirectoryCapability: outputDirectory.capabilityId } : {})
          }
          const nextSessionParams: StartSessionParams = streamingForStart
            ? {
                ...sessionParams,
                output: { ...authorizedOutput, streamEnabled: true },
                streaming: streamingForStart
              }
            : {
                ...sessionParams,
                output: { ...authorizedOutput, streamEnabled: false },
                streaming: undefined
              }
          const startAudioSnapshot = nextSessionParams.audio
            ? {
                microphoneNoiseSuppression:
                  nextSessionParams.audio.microphoneNoiseSuppression ?? 'off',
                microphoneGainDb: nextSessionParams.audio.microphoneGainDb,
                microphoneMuted: nextSessionParams.audio.microphoneMuted,
                systemAudio: {
                  systemAudioEnabled: nextSessionParams.audio.systemAudioEnabled,
                  systemAudioGainDb: nextSessionParams.audio.systemAudioGainDb,
                  systemAudioEchoGuard: nextSessionParams.audio.systemAudioEchoGuard
                }
              }
            : null
          // No await between here and the RPC: what the gate reads is what
          // goes live.
          const gate = resumingCloudShow ? undefined : startGate
          const refusal = gate?.check(nextSessionParams) ?? null
          if (gate && refusal !== null) {
            gate.refusal = refusal
            throw new GoLiveStartRefused(refusal)
          }
          liveAudioProcessingStartSnapshotRef.current = null
          liveAudioProcessingStartRequestInFlightRef.current = true
          sessionStartAuthoritativeStatusesRef.current.clear()
          sessionStartLifecycleInvalidatedSessionIdsRef.current.clear()
          sessionStartLifecycleSessionIdRef.current = null
          sessionStartLifecycleActiveRef.current = true
          let status: RecordingStatus
          try {
            status = await client.requestTyped(rpc, {
              ...nextSessionParams,
              requestedAtMs: takeRecordClickEpochMs('start')
            })
          } finally {
            liveAudioProcessingStartRequestInFlightRef.current = false
          }
          platformSessionId = status.sessionId
          sessionStartLifecycleSessionIdRef.current = status.sessionId ?? null
          const reconcileLatestStartStatus = () =>
            reconcileSessionStartResponse(
              status,
              status.sessionId
                ? sessionStartAuthoritativeStatusesRef.current.get(status.sessionId)
                : undefined
            )
          const invalidateTerminalPlatformLifecycle = (terminalStatus: RecordingStatus) => {
            const sessionId = terminalStatus.sessionId
            if (
              sessionId &&
              !sessionStartLifecycleInvalidatedSessionIdsRef.current.has(sessionId)
            ) {
              sessionStartLifecycleInvalidatedSessionIdsRef.current.add(sessionId)
              platformLifecycleRun.current += 1
            }
          }
          const settleTerminalStart = async (
            resolution: ReturnType<typeof reconcileSessionStartResponse>
          ): Promise<boolean> => {
            if (resolution.sessionActive) {
              return false
            }
            status = resolution.status
            invalidateTerminalPlatformLifecycle(status)
            liveAudioProcessingStartSnapshotRef.current = null
            applyRecordingStatus(status)
            clearLiveChatForTerminalSession(status.sessionId)
            if (resumingCloudShow) return true
            const pendingSettlement =
              status.sessionId &&
              platformLifecycleSettlementRef.current?.sessionId === status.sessionId
                ? platformLifecycleSettlementRef.current
                : null
            if (pendingSettlement) {
              const pendingResult = await pendingSettlement.promise
              if (pendingResult.complete) {
                return true
              }
            }
            const claimedOwner = status.sessionId
              ? claimPlatformLifecycleOwner(status.sessionId)
              : null
            const ownerForCleanup =
              claimedOwner ??
              (status.sessionId && streamingForStart
                ? { sessionId: status.sessionId, streaming: streamingForStart }
                : null)
            if (ownerForCleanup) {
              await settleClaimedPlatformLifecycleOwner(ownerForCleanup)
            } else if (streamingForStart) {
              await settlePreparedPlatformLifecycle(streamingForStart)
            }
            return true
          }
          let startResolution = reconcileLatestStartStatus()
          status = startResolution.status
          liveAudioProcessingStartSnapshotRef.current =
            startResolution.sessionActive && status.sessionId && startAudioSnapshot
              ? { sessionId: status.sessionId, ...startAudioSnapshot }
              : null
          applyRecordingStatus(status)
          // The start's scene is committed and the session's state known: a
          // scene change held for it now goes to the session it started.
          releaseStartScene()
          if (
            startResolution.sessionActive &&
            streamingForStart &&
            status.sessionId &&
            !resumingCloudShow
          ) {
            platformLifecycleOwnerRef.current = {
              sessionId: status.sessionId,
              streaming: streamingForStart
            }
          }
          if (await settleTerminalStart(startResolution)) {
            return false
          }
          if (streamingForStart) {
            // Go-live keeps the awaited refresh: a terminal status landing during
            // it must be observed before any broadcast is activated below.
            await refreshSessions(client)
          } else {
            // Record-only: the recording.status transition handler refreshes the
            // Library too; do not hold startRequestPending (the disabled Record
            // button) on a second sessions.list round trip.
            void refreshSessions(client)
          }
          startResolution = reconcileLatestStartStatus()
          if (await settleTerminalStart(startResolution)) {
            return false
          }
          if (streamingForStart && !resumingCloudShow) {
            startResolution = reconcileLatestStartStatus()
            if (await settleTerminalStart(startResolution)) {
              return false
            }
            await activatePreparedYouTubeBroadcasts(
              streamingForStart,
              lifecycleRunId,
              status.sessionId ?? recordingRef.current.sessionId
            )
            startResolution = reconcileLatestStartStatus()
            if (await settleTerminalStart(startResolution)) {
              return false
            }
            streamingForStart = await activatePreparedXBroadcasts(
              streamingForStart,
              lifecycleRunId,
              status.sessionId ?? recordingRef.current.sessionId
            )
            if (
              status.sessionId &&
              platformLifecycleRun.current === lifecycleRunId &&
              platformLifecycleOwnerRef.current?.sessionId === status.sessionId
            ) {
              platformLifecycleOwnerRef.current = {
                sessionId: status.sessionId,
                streaming: streamingForStart
              }
            }
            startResolution = reconcileLatestStartStatus()
            if (await settleTerminalStart(startResolution)) {
              return false
            }
          }
          return true
        } catch (error) {
          if (streamingOverride && streamingForStart && !resumingCloudShow) {
            const pendingSettlement =
              platformSessionId &&
              platformLifecycleSettlementRef.current?.sessionId === platformSessionId
                ? platformLifecycleSettlementRef.current
                : null
            if (pendingSettlement) {
              await pendingSettlement.promise
            } else if (platformSessionId) {
              const owned = claimPlatformLifecycleOwner(platformSessionId) ?? {
                sessionId: platformSessionId,
                streaming: streamingForStart
              }
              await settleClaimedPlatformLifecycleOwner(owned)
            } else {
              await settlePreparedPlatformLifecycle(streamingForStart)
            }
          }
          // Every start rejection — the compositor startup barrier, topology
          // probe, platform activation, the RPC itself — is unmissable: keyed
          // persistent toast + Session-panel line, Retry re-runs this exact start.
          // A start gate's refusal is the caller's answer instead. Retry is
          // the streamer's own start, with the dialog's check, not an agent's.
          if (!(error instanceof GoLiveStartRefused)) {
            reportSessionStartFailure(
              error,
              () => {
                const gate = dialogSrtStartGate(false)
                void runStartSessionRef
                  .current?.(
                    streamingOverride,
                    preparedOutput,
                    intent,
                    suppressCaptionsOverride,
                    rpc,
                    gate
                  )
                  .then(() =>
                    // The failed start ended the attempt and its list; the
                    // Retry's own streaming still says what it left out.
                    askAgainAfterSrtRefusal(
                      gate,
                      streamingOverride && srtInputHostChunk
                        ? srtInputHostChunk.targetsLeftOut(
                            captureConfigRef.current.streaming,
                            streamingOverride
                          )
                        : []
                    )
                  )
              },
              resumingCloudShow ? 'resume' : streamingOverride ? 'live' : 'record'
            )
          }
          if (recordingRef.current.state === 'starting' && !recordingRef.current.sessionId) {
            applyRecordingStatus({ state: 'idle', message: 'Ready to start a capture session.' })
          }
          if (
            !isActiveRecordingState(recordingRef.current.state) ||
            recordingRef.current.sessionId !== platformSessionId
          ) {
            // Nothing runs, or the session that runs is not this start's.
            setActiveStartIntent(null)
          }
          return false
        } finally {
          sessionStartLifecycleActiveRef.current = false
          sessionStartLifecycleSessionIdRef.current = null
          sessionStartLifecycleInvalidatedSessionIdsRef.current.clear()
          sessionStartAuthoritativeStatusesRef.current.clear()
          setStartRequestPending(false)
        }
      })()
      sessionStartInFlightRef.current = { ...requestSnapshot, promise: startPromise }
      const clearStartPromise = () => {
        if (sessionStartInFlightRef.current?.promise === startPromise) {
          sessionStartInFlightRef.current = null
        }
      }
      void startPromise.then(clearStartPromise, clearStartPromise)
      // Every other way out (refused, failed, a talk show) answers the hold.
      void startPromise.then(releaseStartScene, releaseStartScene)
      return startPromise
    },
    [
      takeRecordClickEpochMs,
      activatePreparedYouTubeBroadcasts,
      commitCloudStatus,
      setDeviceList,
      activatePreparedXBroadcasts,
      applyRecordingStatus,
      askAgainAfterSrtRefusal,
      captureConfig,
      claimPlatformLifecycleOwner,
      clearLiveChatForTerminalSession,
      client,
      dialogSrtStartGate,
      isSessionActive,
      noteSessionStartAttempt,
      refreshSessions,
      reportError,
      reportSessionStartFailure,
      runtimeInfo?.platform,
      sceneEditMode,
      sceneWithBackground,
      settings,
      storedScene,
      settleClaimedPlatformLifecycleOwner,
      settlePreparedPlatformLifecycle,
      settlePreviousPlatformLifecycle,
      settleStreamOutputTopology,
      startBlockedReasonFor,
      suppressCaptionsForSession,
      validatePlatformAccountsForClient
    ]
  )
  runStartSessionRef.current = runStartSession
  // A start held for a scene change's proof runs from the first render after
  // the transaction ended, so it reads the scene the transaction left (a
  // newer transaction awaiting proof keeps it waiting for that one).
  useEffect(() => {
    if (layoutIntentAwaitingProofRef.current !== null) return
    const waiters = layoutProofWaitersRef.current.splice(0)
    for (const resume of waiters) resume()
  }, [layoutProofSettledTick])

  const prepareOauthTargetsForGoLive = useCallback(
    async (
      confirmedPreflight?: GoLivePreflight,
      // What this session will really send (plan 090): a broadcast prepared
      // at the saved profile would advertise a size the stream never reaches.
      sessionOutput?: Pick<GoLiveOutput.GoLiveSessionOutput, 'video' | 'streaming'>,
      // Left out of this livestream (plan 174 S3.4, B-8): never prepared on
      // its platform and never started, yet still on in the saved settings.
      excludedTargetIds: readonly string[] = []
    ): Promise<GoLivePartialSetup> => {
      if (!client) {
        throw offlineError()
      }
      if (!(await settlePreviousPlatformLifecycle())) {
        throw new UserFacingError(LIVESTREAM_STILL_SETTLING)
      }

      const outputVideo = sessionOutput?.video ?? captureConfig.video
      const outputStreaming = sessionOutput?.streaming ?? captureConfig.streaming
      const outputTarget = (target: StreamTargetSettings): StreamTargetSettings =>
        outputStreaming.targets.find((candidate) => candidate.id === target.id) ?? target
      let nextStreaming = captureConfig.streaming
      const failures: GoLiveSetupFailure[] = []
      const sent = (target: StreamTargetSettings): boolean =>
        target.enabled && !excludedTargetIds.includes(target.id)
      for (const target of captureConfig.streaming.targets.filter(
        (target) => sent(target) && target.authMode === 'oauth'
      )) {
        setGoLivePhase({ kind: 'preparing', platform: target.platform })
        try {
          if (target.platform === 'youtube') {
            const unavailable = oauthUnavailableReason(target.platform)
            if (unavailable) {
              if (target.scheduledEventId) throw new Error(unavailable)
              // Known product state (feature-flagged off while Google review is
              // pending), not a setup failure: keep it off the go-live failure
              // toast and mark the destination inline instead.
              nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
                status: { state: 'warning', message: unavailable }
              })
              continue
            }
            // Plan 094 (G5): prepare would fail on the insert while YouTube's
            // quota is out. Refuse before spending anything and offer the
            // stream-key path; every other destination and recording proceed.
            const pausedUntil = youtubeQuotaPausedUntil(youtubeQuotaRef.current)
            if (pausedUntil) {
              throw new BackendRequestError(
                YOUTUBE_QUOTA_PAUSED_CODE,
                (await loadSessionRuntimeRecovery()).youtubeGoLivePausedMessage(pausedUntil)
              )
            }
            const scheduledAttemptId = target.scheduledEventId ? crypto.randomUUID() : undefined
            const prepared = target.scheduledEventId
              ? await (
                  await import('@/lib/scheduled-streams')
                ).scheduledTargetOperation<PreparedYouTubeBroadcast>(
                  client,
                  'prepareForGoLive',
                  target.scheduledEventId,
                  {
                    accountId: target.accountId,
                    confirmationFingerprint: confirmedPreflight?.destinations.find(
                      (destination) => destination.targetId === target.id
                    )?.scheduled?.fingerprint,
                    attemptId: scheduledAttemptId,
                    targetId: target.id,
                    video: coerceVideoToOrientation(
                      streamOutputVideoForTarget(
                        outputVideo,
                        outputStreaming,
                        outputTarget(target)
                      ),
                      target.outputOrientation ?? 'horizontal'
                    )
                  }
                )
              : await client.request<PreparedYouTubeBroadcast>('streamTargets.youtube.prepare', {
                  accountId: target.accountId,
                  // Per-destination key slot: two YouTube destinations on one
                  // channel each keep the key of their OWN broadcast.
                  targetId: target.id,
                  // The vertical-bound broadcast advertises the PORTRAIT profile —
                  // the same transposition the simulcast leg composes at.
                  video: coerceVideoToOrientation(
                    streamOutputVideoForTarget(outputVideo, outputStreaming, outputTarget(target)),
                    target.outputOrientation ?? 'horizontal'
                  )
                })
            const completionKey = JSON.stringify([prepared.accountId, prepared.broadcastId])
            youtubeCompletionInFlightByBroadcastRef.current.delete(completionKey)
            youtubeCompletedBroadcastResultsRef.current.delete(completionKey)
            nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
              scheduledAttemptId,
              ...(target.scheduledEventId
                ? {
                    scheduledEventTitle: prepared.title,
                    scheduledPrivacy: prepared.privacy,
                    scheduledStartUtc: prepared.scheduledStartTime
                  }
                : {}),
              accountId: prepared.accountId,
              accountLabel: prepared.accountLabel,
              serverUrl: prepared.serverUrl,
              streamKeySecretRef: prepared.streamKeySecretRef,
              streamKeyPresent: true,
              platformBroadcastId: prepared.broadcastId,
              platformStreamId: prepared.streamId,
              status: {
                state: 'ready',
                message: 'YouTube broadcast prepared.'
              }
            })
          } else if (target.platform === 'twitch') {
            const prepared = await client.request<PreparedTwitchBroadcast>(
              'streamTargets.twitch.prepare',
              {
                accountId: target.accountId
              }
            )
            nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
              accountId: prepared.accountId,
              accountLabel: prepared.accountLabel,
              serverUrl: prepared.serverUrl,
              streamKeySecretRef: prepared.streamKeySecretRef,
              streamKeyPresent: true,
              platformBroadcastId: undefined,
              platformStreamId: undefined,
              status: {
                state: 'ready',
                message: 'Twitch channel prepared.'
              }
            })
          } else if (target.platform === 'kick') {
            const prepared = await client.request<PreparedKickBroadcast>(
              'streamTargets.kick.prepare',
              {
                accountId: target.accountId
              }
            )
            nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
              accountId: prepared.accountId,
              accountLabel: prepared.accountLabel,
              serverUrl: prepared.serverUrl,
              streamKeySecretRef: prepared.streamKeySecretRef,
              streamKeyPresent: true,
              platformBroadcastId: undefined,
              platformStreamId: undefined,
              status: {
                state: 'ready',
                message: 'Kick channel prepared.'
              }
            })
          } else if (target.platform === 'x') {
            const scheduledAttemptId = target.scheduledEventId ? crypto.randomUUID() : undefined
            // A saved X broadcast already owns its ingest source: prepare reads
            // that source's key instead of creating a fresh session source.
            const prepared = target.scheduledEventId
              ? await (
                  await import('@/lib/scheduled-streams')
                ).scheduledTargetOperation<PreparedXStreamSource>(
                  client,
                  'prepareForGoLive',
                  target.scheduledEventId,
                  {
                    accountId: target.accountId,
                    confirmationFingerprint: confirmedPreflight?.destinations.find(
                      (destination) => destination.targetId === target.id
                    )?.scheduled?.fingerprint,
                    attemptId: scheduledAttemptId,
                    targetId: target.id,
                    video: coerceVideoToOrientation(
                      streamOutputVideoForTarget(
                        outputVideo,
                        outputStreaming,
                        outputTarget(target)
                      ),
                      target.outputOrientation ?? 'horizontal'
                    )
                  }
                )
              : await client.request<PreparedXStreamSource>('streamTargets.x.prepare', {
                  accountId: target.accountId
                })
            nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
              scheduledAttemptId,
              accountId: prepared.accountId,
              accountLabel: prepared.accountLabel,
              serverUrl: prepared.serverUrl,
              streamKeySecretRef: prepared.streamKeySecretRef,
              streamKeyPresent: true,
              platformBroadcastId: prepared.region,
              platformStreamId: prepared.sourceId,
              status: {
                state: 'ready',
                message: target.scheduledEventId
                  ? 'Saved X broadcast prepared.'
                  : prepared.isStreamActive
                    ? 'X source prepared; ingest is already active.'
                    : 'X source prepared.'
              }
            })
          }
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error)
          const quotaPaused = isYouTubeQuotaPausedError(error)
          failures.push({
            targetId: target.id,
            platform: target.platform,
            label: target.label,
            message,
            ...(quotaPaused ? { fallback: 'manual-rtmp' as const } : {})
          })
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            enabled: false,
            status: {
              // A paused API is not this destination failing: warning, not failed.
              state: quotaPaused ? 'warning' : 'failed',
              message
            }
          })
        }
      }

      // Manual-RTMP Twitch targets: the transport is a user-provided stream
      // key, but Helix channel updates work regardless of ingest path — push
      // title/category/language through the connected account. Best-effort:
      // a metadata failure must not block going live over the key.
      const twitchAccount = platformAccounts.find((item) => item.platform === 'twitch')
      for (const target of captureConfig.streaming.targets.filter(
        (target) => sent(target) && target.authMode !== 'oauth' && target.platform === 'twitch'
      )) {
        if (!twitchAccount) {
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'ready',
              message: 'Streaming over stream key. Connect Twitch to push title and category.'
            }
          })
          continue
        }
        try {
          const applied = await client.request<TwitchAppliedMetadata>(
            'streamTargets.twitch.applyMetadata',
            { accountId: twitchAccount.accountId }
          )
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'ready',
              message: `Twitch channel metadata updated ("${applied.title}").`
            }
          })
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error)
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'ready',
              message: `Streaming over stream key; channel metadata update failed: ${message}`
            }
          })
        }
      }

      // Manual-key Kick targets: same rule as Twitch. The public API sets the
      // title and category whatever the ingest path; best-effort.
      const kickAccount = platformAccounts.find((item) => item.platform === 'kick')
      for (const target of captureConfig.streaming.targets.filter(
        (target) => sent(target) && target.authMode !== 'oauth' && target.platform === 'kick'
      )) {
        if (!kickAccount) {
          continue
        }
        try {
          const applied = await client.request<KickAppliedMetadata>(
            'streamTargets.kick.applyMetadata',
            { accountId: kickAccount.accountId }
          )
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'ready',
              message: `Kick channel metadata updated ("${applied.title}").`
            }
          })
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error)
          nextStreaming = patchPreparedStreamTarget(nextStreaming, target.id, {
            status: {
              state: 'ready',
              message: `Streaming over stream key; channel metadata update failed: ${message}`
            }
          })
        }
      }

      setCaptureConfig((current) =>
        bridgeStreamingToLegacy({ ...current, streaming: nextStreaming })
      )
      await refreshPlatformAccountsForClient(client)
      // Keep saved preferences intact while carrying the exact profiles used
      // for provider preparation through to the media start. The saved
      // settings above keep a left-out destination on; the start sends
      // without it.
      const preparedStreaming = streamingWithoutTargets(
        {
          ...outputStreaming,
          targets: nextStreaming.targets.map((target) => ({
            ...target,
            outputPreset: outputTarget(target).outputPreset,
            outputBitrateKbps: outputTarget(target).outputBitrateKbps,
            outputOrientation: outputTarget(target).outputOrientation
          }))
        },
        excludedTargetIds
      )
      return {
        streaming: preparedStreaming,
        failures,
        readyLabels: readyStreamTargetLabels(preparedStreaming)
      }
    },
    [
      captureConfig.streaming,
      captureConfig.video,
      client,
      platformAccounts,
      refreshPlatformAccountsForClient,
      settlePreviousPlatformLifecycle
    ]
  )

  // A start asked from ⌘K, a hotkey or a remote while it cannot run (plan 174
  // S3.1): a refusal with its one fix, never an error, and never a mode of
  // the caller's own. The Studio buttons are disabled with the same reason.
  const refuseStart = useCallback((reason: string, intent: SessionStartIntent) => {
    if (intent.stream && !areEnabledStreamTargetsStartReady(captureConfigRef.current.streaming)) {
      toast.warning(GO_LIVE_NO_DESTINATION_TITLE, {
        id: 'go-live-no-destination',
        action: { label: OPEN_DESTINATIONS_LABEL, onClick: () => openWorkspaceTab('live') }
      })
      return
    }
    toast.warning(reason, { id: 'session-start-blocked' })
  }, [])

  const openGoLiveConfirmationRef = useRef<((intent: SessionStartIntent) => Promise<void>) | null>(
    null
  )
  // The Go Live dialog's preflight (plan 174 B-7), shared with an agent's
  // `go_live` (plan 209 S10, D13): the previous livestream settled, the start
  // gate, the output check, the draft saved and validated, the destinations
  // checked and the captions' readiness asked. The dialog opens on the
  // answer; a Go Live without the dialog decides on the same answer.
  // `streaming` is what this attempt sends and `draft` the details it goes
  // out with. Throws what the dialog reports as a refused Go Live.
  const runGoLivePreflight = useCallback(
    async (
      intent: SessionStartIntent,
      streaming: StreamingSettings,
      draft: StreamMetadataDraft | null
    ): Promise<GoLivePreflightRun> => {
      if (!client) return { kind: 'offline' }
      if (!isSessionActive && !(await settlePreviousPlatformLifecycle())) {
        return { kind: 'settling' }
      }
      const blockedReason = startBlockedReasonFor(intent)
      if (blockedReason) return { kind: 'refused', reason: blockedReason }
      setLastError(null)
      setGoLivePartialSetup(null)
      setSuppressCaptionsForSession(false)
      if (talkShowRoomOpenRef.current) {
        const outputProblem = talkShowOutputStartProblem(
          captureConfigRef.current,
          cloudStatusRef.current,
          intent,
          streaming
        )
        if (outputProblem) return { kind: 'refused', reason: outputProblem }
      }
      // Settle the output check before anything is prepared on a platform.
      const topology = await settleStreamOutputTopology(streaming)
      if (topology.reason) {
        throw new Error(topology.reason)
      }
      let savedDraft = draft
      if (draft) {
        const saved = await client.request<StreamMetadataDraft>(
          'streamTargets.metadata.update',
          draft
        )
        savedDraft = saved
        setStreamMetadataDraft(saved)
        const validation = await client.request<StreamMetadataValidation>(
          'streamTargets.metadata.validate',
          saved
        )
        setStreamMetadataValidation(validation)
      }
      let capabilities: AiCapabilities | null = null
      const [preflight] = await Promise.all([
        client.request<GoLivePreflight>('streamTargets.confirmation.validate', {
          scheduledEventIds: Object.fromEntries(
            streaming.targets
              .filter((t) => t.enabled && t.scheduledEventId)
              .map((t) => [t.id, t.scheduledEventId])
          ),
          streaming
        }),
        captureConfig.captions.enabled
          ? client
              .request<AiCapabilities>('ai.capabilities.get')
              .then((next) => {
                capabilities = next
                setAiCapabilities(next)
                setAiReadinessError(null)
              })
              .catch((error: unknown) => {
                setAiCapabilities(null)
                setAiReadinessError(error instanceof Error ? error.message : String(error))
              })
          : Promise.resolve()
      ])
      setGoLivePreflight(preflight)
      return { kind: 'ready', preflight, draft: savedDraft, capabilities }
    },
    [
      captureConfig.captions.enabled,
      client,
      isSessionActive,
      settlePreviousPlatformLifecycle,
      settleStreamOutputTopology,
      startBlockedReasonFor
    ]
  )
  const openGoLiveConfirmation = useCallback(
    (intent: SessionStartIntent): Promise<void> => {
      // One preflight at a time (B-7): a second click joins the first.
      const pending = openGoLiveConfirmationInFlightRef.current
      if (pending) {
        return pending
      }
      if (!client) {
        return Promise.resolve()
      }
      const preflightRun = (async (): Promise<void> => {
        try {
          // "Checking…" from the first click (B-7), before the first await.
          setGoLiveConfirmationPending(true)
          // Without what this attempt left out, as a recheck sends it: empty
          // on a first open, kept on an SRT reopen.
          const run = await runGoLivePreflight(
            intent,
            streamingWithoutTargets(captureConfig.streaming, goLiveExcludedTargetIdsRef.current),
            streamMetadataDraft
          )
          if (run.kind === 'refused') {
            if (!isSessionActive) {
              refuseStart(run.reason, intent)
            }
            return
          }
          if (run.kind !== 'ready') {
            return
          }
          dialogOpenRef.current = true
          setGoLiveConfirmationOpen(true)
        } catch (error) {
          // A preflight that fails is a refused Go Live (B-7): the same
          // persistent surface as a refused start, and Retry runs the
          // checks again.
          reportSessionStartFailure(
            error,
            () => {
              void openGoLiveConfirmationRef.current?.(intent)
            },
            'live'
          )
        } finally {
          setGoLiveConfirmationPending(false)
        }
      })()
      openGoLiveConfirmationInFlightRef.current = preflightRun
      const clearPreflightRun = () => {
        if (openGoLiveConfirmationInFlightRef.current === preflightRun) {
          openGoLiveConfirmationInFlightRef.current = null
        }
      }
      void preflightRun.then(clearPreflightRun, clearPreflightRun)
      return preflightRun
    },
    [
      captureConfig.streaming,
      client,
      isSessionActive,
      refuseStart,
      reportSessionStartFailure,
      runGoLivePreflight,
      streamMetadataDraft
    ]
  )
  openGoLiveConfirmationRef.current = openGoLiveConfirmation

  // Every start is an explicit intent (plan 174 S3.1, B-3): what it records
  // and whether it streams travel with the start, and the saved output mode
  // is never written. A Go Live in flight owns the transport: while its
  // preflight runs, its dialog is open, or a start is running, Record, Space,
  // the hotkeys, ⌘K and the remotes do nothing (B-14, the Phase 0 review).
  const startWithIntent = useCallback(
    async (intent: SessionStartIntent): Promise<boolean> => {
      if (
        goLiveConfirmationOpen ||
        shouldIgnoreGoLiveAction({
          goLiveConfirmationPending:
            goLiveConfirmationPending ||
            openGoLiveConfirmationInFlightRef.current !== null ||
            confirmGoLiveInFlightPromiseRef.current !== null,
          startRequestPending: startRequestPending || sessionStartInFlightRef.current !== null
        })
      ) {
        return false
      }
      if (intent.stream) {
        await openGoLiveConfirmation(intent)
        return false
      }
      const blockedReason = startBlockedReasonFor(intent)
      if (blockedReason) {
        refuseStart(blockedReason, intent)
        return false
      }
      // Plan 224 D10 (C-G6): Record while the room is open records in the
      // cloud; no local session starts (the backend refuses one anyway).
      if (talkShowRoomOpenRef.current) {
        if (!client) return false
        try {
          setStartRequestPending(true)
          const started = await client.requestTyped('cloud.recording.start')
          commitCloudStatus(started)
          return started.recording?.active === true
        } catch (error) {
          toastUserError(
            error,
            { action: 'start', object: 'the cloud recording' },
            { id: CLOUD_TOAST_ID }
          )
          return false
        } finally {
          setStartRequestPending(false)
        }
      }
      return runStartSession(undefined, undefined, intent)
    },
    [
      client,
      commitCloudStatus,
      goLiveConfirmationOpen,
      goLiveConfirmationPending,
      openGoLiveConfirmation,
      refuseStart,
      runStartSession,
      startBlockedReasonFor,
      startRequestPending
    ]
  )
  // The saved output mode, for the smoke harness's hook only.
  const startSession = useCallback(
    () =>
      startWithIntent(
        savedModeIntent({
          recordEnabled: captureConfig.recordEnabled,
          streamEnabled: captureConfig.streamEnabled
        })
      ),
    [captureConfig.recordEnabled, captureConfig.streamEnabled, startWithIntent]
  )
  const startRecording = useCallback(() => startWithIntent(RECORD_INTENT), [startWithIntent])
  // Go Live records too only when the Output page says so (D19).
  const startLivestream = useCallback(
    () => startWithIntent(livestreamIntent(captureConfig.recordEnabled)),
    [captureConfig.recordEnabled, startWithIntent]
  )
  // Plan 184 C5b: the Resume notice. The show is live on Videorc Cloud and the
  // runner holds every platform leg, so nothing is set up again: no dialog,
  // no preflight, no metadata update, no broadcast (a new YouTube broadcast
  // here split the live one and its VOD). The saved destinations go along as
  // rows only; the backend binds the start to the show (`cloud.show.resume`)
  // and feeds its ingest. Same guards as Go Live: busy, or blocked for a reason.
  const resumeCloudShow = useCallback(async (): Promise<boolean> => {
    if (
      goLiveConfirmationOpen ||
      shouldIgnoreGoLiveAction({
        goLiveConfirmationPending:
          goLiveConfirmationPending ||
          openGoLiveConfirmationInFlightRef.current !== null ||
          confirmGoLiveInFlightPromiseRef.current !== null,
        startRequestPending: startRequestPending || sessionStartInFlightRef.current !== null
      })
    ) {
      return false
    }
    const intent = livestreamIntent(captureConfig.recordEnabled)
    const blockedReason = startBlockedReasonFor(intent)
    if (blockedReason) {
      refuseStart(blockedReason, intent)
      return false
    }
    return runStartSession(
      captureConfig.streaming,
      undefined,
      intent,
      undefined,
      'cloud.show.resume'
    )
  }, [
    captureConfig.recordEnabled,
    captureConfig.streaming,
    goLiveConfirmationOpen,
    goLiveConfirmationPending,
    refuseStart,
    runStartSession,
    startBlockedReasonFor,
    startRequestPending
  ])
  // Plan 224 C-G4: the room from the renderer's side. The camera comes back
  // through the same path the Studio starts it with, once the backend
  // returned it (D6).
  const talkShowOutputs = useCallback((): CloudTestOutput[] => {
    const plan = talkShowOutputPlan(captureConfigRef.current)
    if (plan.problem) throw new Error(plan.problem)
    return plan.outputs
  }, [])
  const talkShowHostShape = useCallback(
    (): 'rounded' | 'circle' =>
      captureConfigRef.current.layout.cameraShape === 'circle' ? 'circle' : 'rounded',
    []
  )
  const talkShowCameraReturned = useCallback(() => {
    nativePreviewCameraKeyRef.current = null
    void ensureNativePreviewCamera()
  }, [ensureNativePreviewCamera])
  const talkShowError = useCallback((error: unknown, action: string) => {
    // `action` is the whole phrase ("join the room", "let the guest in").
    toastUserError(error, { action }, { id: CLOUD_TOAST_ID })
  }, [])
  // Plan 224 D6: the room borrows the camera, and the backend refuses Open
  // the room beside the Clips ring's buffer-only session (on by default, it
  // runs between sessions). The ring steps aside first, as for an
  // orientation change, and the reconcile keeps it off until the room has
  // closed (`roomHoldsCamera`).
  const talkShowClipsStepAside = useCallback(async (open: () => Promise<void>) => {
    roomOpenHoldRef.current = true
    try {
      if (sessionIsReplayOnly(recordingRef.current)) {
        await stopReplayBufferRef.current()
        await waitForRecordingIdle(recordingRef, 5_000)
      }
      await open()
    } finally {
      roomOpenHoldRef.current = false
      scheduleReplayReconcileRef.current()
    }
  }, [])
  const talkShowRoomPhase = cloudStatus?.room?.phase ?? 'closed'
  useEffect(() => {
    // The room opened elsewhere (a resume) or closed: the ring follows.
    scheduleReplayReconcileRef.current()
  }, [talkShowRoomPhase])
  const talkShowCameraId = captureConfig.sources.cameraId ?? null
  const talkShowMicrophoneId = captureConfig.sources.microphoneId ?? null
  const talkShowCameraSettings = useMemo(
    () => ({ layout: captureConfig.layout, background: activeSceneBackground }),
    [captureConfig.layout, activeSceneBackground]
  )
  const talkShowAvatar = useMemo(
    () => ({ persona: buddyPersona, snapshot: buddyOverlay, layout: overlayLayout.buddy }),
    [buddyPersona, buddyOverlay, overlayLayout.buddy]
  )
  const talkShowDeps = useMemo<TalkShowRoomControllerDeps>(
    () => ({
      client,
      cloudStatus,
      commitCloudStatus,
      stopOutput: (output) => stopOutputRef.current?.(output) ?? Promise.resolve(false),
      controlsRef: roomControlsRef,
      onMediaSnapshot: onRoomMediaSnapshot,
      onBackendMedia: onBackendRoomMedia,
      microphoneMuted: captureConfig.audio.microphoneMuted,
      microphoneAudio: captureConfig.audio,
      cameraOff: captureConfig.sources.cameraOff === true,
      cameraSettings: talkShowCameraSettings,
      avatar: talkShowAvatar,
      cameraId: talkShowCameraId,
      microphoneId: talkShowMicrophoneId,
      devices: deviceList.devices,
      outputs: talkShowOutputs,
      hostShape: talkShowHostShape,
      onCameraReturned: talkShowCameraReturned,
      onError: talkShowError,
      previewReplacedOverride: smokeTalkShowRoomOpen,
      clipsStepAside: talkShowClipsStepAside
    }),
    [
      client,
      cloudStatus,
      commitCloudStatus,
      deviceList.devices,
      smokeTalkShowRoomOpen,
      onRoomMediaSnapshot,
      onBackendRoomMedia,
      captureConfig.audio,
      captureConfig.sources.cameraOff,
      talkShowCameraId,
      talkShowCameraSettings,
      talkShowAvatar,
      talkShowCameraReturned,
      talkShowClipsStepAside,
      talkShowError,
      talkShowHostShape,
      talkShowMicrophoneId,
      talkShowOutputs
    ]
  )
  const cloudValue = useMemo<StudioCloudContextValue>(
    () => ({
      cloudStatus,
      endCloudShow,
      refreshCloudAllowance,
      resumeCloudShow,
      runCloudTest,
      setCloudSettings,
      talkShow: NO_TALK_SHOW
    }),
    [
      cloudStatus,
      endCloudShow,
      refreshCloudAllowance,
      resumeCloudShow,
      runCloudTest,
      setCloudSettings
    ]
  )

  const cancelGoLiveConfirmation = useCallback(() => {
    const decision = decideCancelGoLiveConfirmation({
      goLiveConfirmationPending,
      startRequestPending,
      partialSetup: goLivePartialSetup
    })
    if (decision.kind === 'ignore') {
      return
    }
    if (decision.cleanupStreaming) {
      void settlePreparedPlatformLifecycle(decision.cleanupStreaming)
    }
    setGoLivePartialSetup(null)
    setGoLiveConfirmationOpen(false)
    setSuppressCaptionsForSession(false)
    commitGoLiveExclusions([])
  }, [
    commitGoLiveExclusions,
    goLiveConfirmationPending,
    goLivePartialSetup,
    settlePreparedPlatformLifecycle,
    startRequestPending
  ])

  const confirmGoLiveRef = useRef<(() => Promise<void>) | null>(null)
  // The Go Live dialog's confirm (plan 174 S3.4), shared with an agent's
  // `go_live` (plan 209 S10, D13). The dialog calls it bare; a Go Live
  // without the dialog passes `headless` with what it decided (the
  // destinations left out, the draft, the preflight, captions), and reads
  // the outcome instead of the dialog's toasts, upsell and partial card.
  const runGoLiveConfirmation = useCallback(
    (
      headless?: HeadlessGoLiveConfirmation,
      dialogStartGate?: GoLiveStartGate
    ): Promise<GoLiveConfirmOutcome> => {
      const pendingConfirmation = confirmGoLiveInFlightPromiseRef.current
      if (pendingConfirmation) {
        return pendingConfirmation
      }
      if (!client || goLiveConfirmationPending || startRequestPending) {
        return Promise.resolve({ kind: 'ignored' })
      }
      const captionsReadiness = headless?.captionsReadiness ?? goLiveCaptionsReadiness
      if (!talkShowRoomOpenRef.current && captionsReadiness.blocksStart) {
        if (!headless) {
          toast.warning("Live captions aren't ready", {
            description: captionsReadiness.description
          })
        }
        return Promise.resolve({ kind: 'captions', description: captionsReadiness.description })
      }
      const draft = headless ? headless.draft : streamMetadataDraft
      const previousPreflight = headless ? headless.preflight : goLivePreflight

      const confirmationPromise = (async (): Promise<GoLiveConfirmOutcome> => {
        // What this attempt sends: the saved destinations minus the ones left
        // out of this livestream (plan 174 S3.4, B-8). Never written back.
        const excludedTargetIds = headless
          ? headless.excludedTargetIds
          : goLiveExcludedTargetIdsRef.current
        const goLiveStreaming = streamingWithoutTargets(captureConfig.streaming, excludedTargetIds)
        try {
          setLastError(null)
          setGoLiveConfirmationPending(true)
          setGoLivePhase({ kind: 'checking' })
          if (draft) {
            const saved = await client.request<StreamMetadataDraft>(
              'streamTargets.metadata.update',
              draft
            )
            setStreamMetadataDraft(saved)
            const validation = await client.request<StreamMetadataValidation>(
              'streamTargets.metadata.validate',
              saved
            )
            setStreamMetadataValidation(validation)
          }
          const preflight = await client.request<GoLivePreflight>(
            'streamTargets.confirmation.validate',
            {
              scheduledEventIds: Object.fromEntries(
                goLiveStreaming.targets
                  .filter((t) => t.enabled && t.scheduledEventId)
                  .map((t) => [t.id, t.scheduledEventId])
              ),
              streaming: goLiveStreaming
            }
          )
          const changedScheduledEvent = preflight.destinations.some(
            (destination) =>
              destination.scheduled &&
              previousPreflight?.destinations.find(
                (previous) => previous.targetId === destination.targetId
              )?.scheduled?.fingerprint !== destination.scheduled.fingerprint
          )
          if (changedScheduledEvent) {
            setGoLivePreflight(preflight)
            if (!headless) {
              toast.warning('The scheduled event changed', {
                description: 'Review its updated visibility and details, then confirm again.'
              })
            }
            return { kind: 'scheduled-changed', preflight }
          }
          setGoLivePreflight(preflight)
          const preflightDecision = decideGoLivePreflight(preflight)
          if (preflightDecision.kind === 'blocked') {
            const premiumIssue = premiumRequiredIssueMessage(preflight)
            // The dialog stays open on the fresh preflight, which says what to
            // fix; a toast repeating it was noise (plan 174 S3.4, B-18).
            if (premiumIssue && !headless) {
              void loadSessionRuntimeRecovery().then((runtime) =>
                runtime.showPremiumUpgrade(
                  'This Go Live setup is part of Videorc Premium',
                  premiumIssue
                )
              )
            }
            return { kind: 'blocked', preflight }
          }
          // Settled before anything is created on a platform, so a refused
          // start leaves no broadcast behind and a prepared one advertises the
          // profile this session will send.
          const sessionOutput = await settleStreamOutputTopology(
            goLiveStreaming,
            headless?.suppressCaptions
          )
          if (sessionOutput.reason) {
            throw new Error(sessionOutput.reason)
          }
          preparedGoLiveOutputRef.current = sessionOutput
          const setup = await prepareOauthTargetsForGoLive(
            preflight,
            sessionOutput,
            excludedTargetIds
          )
          const setupDecision = decidePreparedGoLiveSetup(setup)
          if (setupDecision.kind === 'no-ready-destinations') {
            throw new Error('No livestream destinations are ready after platform setup.')
          }
          if (setupDecision.kind === 'partial') {
            // The dialog lists what failed and offers the ready ones (B-18).
            if (!headless) setGoLivePartialSetup(setupDecision.setup)
            return { kind: 'partial', setup: setupDecision.setup }
          }
          // Plan 209 review fix 1: Stop agents during an agent's platform
          // setup ends it here; the caller cleans up what was prepared.
          if (headless?.cancelled?.()) {
            return { kind: 'cancelled', streaming: setupDecision.streaming }
          }
          setGoLivePhase({ kind: 'starting' })
          setGoLiveConfirmationOpen(false)
          const started = await runStartSession(
            setupDecision.streaming,
            sessionOutput,
            livestreamIntent(captureConfigRef.current.recordEnabled),
            headless?.suppressCaptions,
            undefined,
            headless ? headless.startGate : dialogStartGate
          )
          return { kind: 'started', started, streaming: setupDecision.streaming }
        } catch (error) {
          // A Go Live that dies BEFORE the start RPC (metadata, preflight, platform
          // setup) is just as silent as a refused start: same persistent surface.
          // The dialog stays open, so Retry re-runs the confirmation. A Go Live
          // without the dialog answers its caller instead.
          if (!headless) {
            reportSessionStartFailure(
              error,
              () => {
                void confirmGoLiveRef.current?.()
              },
              'live'
            )
          }
          return { kind: 'failed', error }
        } finally {
          setGoLiveConfirmationPending(false)
          setGoLivePhase(null)
        }
      })()
      confirmGoLiveInFlightPromiseRef.current = confirmationPromise
      const clearConfirmationPromise = () => {
        if (confirmGoLiveInFlightPromiseRef.current === confirmationPromise) {
          confirmGoLiveInFlightPromiseRef.current = null
        }
      }
      void confirmationPromise.then(clearConfirmationPromise, clearConfirmationPromise)
      return confirmationPromise
    },
    [
      captureConfig.streaming,
      client,
      goLiveConfirmationPending,
      goLivePreflight,
      goLiveCaptionsReadiness,
      prepareOauthTargetsForGoLive,
      reportSessionStartFailure,
      runStartSession,
      settleStreamOutputTopology,
      startRequestPending,
      streamMetadataDraft
    ]
  )
  const confirmGoLive = useCallback(
    // No await before the confirmation: it claims the Go Live lock in the click.
    async (goLiveAnyway = false): Promise<void> => {
      const gate = dialogSrtStartGate(goLiveAnyway)
      await runGoLiveConfirmation(undefined, gate)
      askAgainAfterSrtRefusal(gate)
    },
    [askAgainAfterSrtRefusal, dialogSrtStartGate, runGoLiveConfirmation]
  )
  confirmGoLiveRef.current = confirmGoLive

  // "Go live on {ready}" (B-18). A Go Live without the dialog passes the
  // setup its confirm returned (plan 209 S10, `allowPartial`); the dialog
  // reads the one it shows. Resolves whether the livestream started.
  const startOnReadyDestinations = useCallback(
    async (
      headless?: {
        setup: GoLivePartialSetup
        suppressCaptions: boolean
        startGate?: GoLiveStartGate
      },
      dialogStartGate?: GoLiveStartGate
    ): Promise<boolean> => {
      // A Go Live without the dialog decided on captions before its confirm.
      if (!talkShowRoomOpenRef.current && !headless && goLiveCaptionsReadiness.blocksStart) {
        toast.warning("Live captions aren't ready", {
          description: goLiveCaptionsReadiness.description
        })
        return false
      }
      const decision = decideContinueGoLiveWithReadyDestinations({
        goLiveConfirmationPending,
        startRequestPending,
        partialSetup: headless?.setup ?? goLivePartialSetup
      })
      if (decision.kind === 'ignore') {
        return false
      }

      try {
        setLastError(null)
        setGoLiveConfirmationPending(true)
        setGoLivePartialSetup(null)
        setGoLiveConfirmationOpen(false)
        return await runStartSession(
          decision.streaming,
          preparedGoLiveOutputRef.current,
          livestreamIntent(captureConfigRef.current.recordEnabled),
          headless?.suppressCaptions,
          undefined,
          headless ? headless.startGate : dialogStartGate
        )
      } catch (error) {
        reportError(error)
        return false
      } finally {
        setGoLiveConfirmationPending(false)
      }
    },
    [
      goLiveConfirmationPending,
      goLiveCaptionsReadiness,
      goLivePartialSetup,
      reportError,
      runStartSession,
      startRequestPending
    ]
  )
  const continueGoLiveWithReadyDestinations = useCallback(
    async (goLiveAnyway = false): Promise<void> => {
      const gate = dialogSrtStartGate(goLiveAnyway)
      // "Go live on {ready}" leaves out the destinations whose setup failed;
      // they are not in the list.
      const failed = goLivePartialSetup?.failures.map((failure) => failure.targetId) ?? []
      await startOnReadyDestinations(undefined, gate)
      askAgainAfterSrtRefusal(gate, [
        ...new Set([...goLiveExcludedTargetIdsRef.current, ...failed])
      ])
    },
    [askAgainAfterSrtRefusal, dialogSrtStartGate, goLivePartialSetup, startOnReadyDestinations]
  )

  const stopSession = useCallback(
    (output?: 'recording' | 'live'): Promise<boolean> => {
      const pendingStop = stopSessionInFlightPromiseRef.current
      if (pendingStop) {
        return output ? pendingStop.then(() => stopSession(output)) : pendingStop
      }
      if (!client) {
        return Promise.resolve(false)
      }

      const cloud = cloudStatusRef.current
      if (roomHoldsTheCamera(cloud?.room)) {
        if (output === 'recording' && !cloud?.recording?.active) return Promise.resolve(false)
        if (output === 'live' && !cloud?.room?.live) return Promise.resolve(false)
        if (!talkShowSessionRef.current || talkShowSessionRef.current.sessionId !== cloud?.show?.id)
          return Promise.resolve(false)
      }
      let claimedOwner: PlatformLifecycleOwner | null = null
      const stopPromise = (async (): Promise<boolean> => {
        try {
          setLastError(null)
          if (!(output === 'recording' && roomHoldsTheCamera(cloudStatusRef.current?.room)))
            platformLifecycleRun.current += 1
          setStopRequestPending(true)
          recordLatencyTrackerRef.current.markClick('stop', performance.now(), 'session-call')
          const stopRequestedAtMs = takeRecordClickEpochMs('stop')
          liveAudioProcessingSyncRef.current?.queue.stop()
          // Plan 224 D17 (C-G6): in a talk show, End livestream completes the
          // platforms' broadcasts as today and ends the runner's legs; the
          // room and the cloud recording stay. Stop recording stops the cloud
          // recording. Neither touches a local session: there is none.
          const talkSession = talkShowSessionRef.current
          if (talkSession) {
            // Plan 243 D7: handed off or taken over, the show goes on elsewhere.
            if (handedOffRef.current.includes(talkSession.sessionId)) return false
            if (talkSession.streamUrl && output !== 'recording') {
              // X must end while its feed is live. YouTube completes only
              // after the cloud confirms its legs stopped (plan 247 D4).
              const { endTalkShowLivestream, showTalkShowEndFailure } =
                await import('@/lib/talk-show-end')
              return endTalkShowLivestream(
                async () => {
                  const mutation = platformLifecycleMutationRef.current
                  if (mutation?.sessionId === talkSession.sessionId) {
                    const streaming = await mutation.promise
                    if (platformLifecycleOwnerRef.current?.sessionId === talkSession.sessionId)
                      platformLifecycleOwnerRef.current.streaming = streaming
                  }
                  if (handedOffRef.current.includes(talkSession.sessionId))
                    throw new Error('The show continues on another device.')
                  const owner = platformLifecycleOwnerRef.current
                  if (owner?.sessionId === talkSession.sessionId) {
                    owner.streaming = await endPreparedXBroadcasts(
                      owner.streaming,
                      owner.sessionId,
                      4000
                    )
                  }
                  const ended = await client.requestTyped('cloud.show.legs.end')
                  commitCloudStatus(ended)
                  if (ended.show?.id !== talkSession.sessionId || ended.room?.live !== false)
                    throw new Error('The cloud livestream has not stopped.')
                },
                (error) =>
                  showTalkShowEndFailure(error, async () => {
                    commitCloudStatus(await client.requestTyped('cloud.room.close'))
                    const owner = claimPlatformLifecycleOwner(talkSession.sessionId)
                    if (owner) await settleClaimedPlatformLifecycleOwner(owner)
                  }),
                () => claimPlatformLifecycleOwner(talkSession.sessionId),
                (owner) =>
                  settleClaimedPlatformLifecycleOwner(owner, (resolved) =>
                    completePreparedPlatformBroadcasts(resolved.streaming, resolved.sessionId, {
                      skipXCleanup: true
                    })
                  )
              )
            }
            try {
              const ended = await client.requestTyped('cloud.recording.stop')
              commitCloudStatus(ended)
              return ended.show?.id === talkSession.sessionId && ended.recording?.active === false
            } catch (error) {
              toastUserError(
                error,
                { action: 'stop', object: 'the cloud recording' },
                { id: CLOUD_TOAST_ID }
              )
              return false
            }
          }
          const pendingStart = sessionStartInFlightRef.current
          const currentSessionId = recordingRef.current.sessionId
          const currentOwner = currentSessionId
            ? platformLifecycleOwnerRef.current?.sessionId === currentSessionId
            : false
          if (pendingStart && !currentOwner) {
            // Before session.start replies there is no exact backend session ID
            // to claim. Join that bounded start flow; it installs ownership from
            // the response even though this Stop invalidated provider activation.
            await pendingStart.promise.catch(() => false)
          }
          claimedOwner = claimPlatformLifecycleOwner(recordingRef.current.sessionId)
          if (claimedOwner) {
            await settleClaimedPlatformLifecycleOwner(claimedOwner, async (resolvedOwner) => {
              // Docs order for a real Go Live: wait for a provider mutation,
              // END X while the feed is still up, THEN stop the encoder.
              const cleaned = await endPreparedXBroadcasts(
                resolvedOwner.streaming,
                resolvedOwner.sessionId,
                4000
              )
              const status = await client.requestTyped('session.stop', {
                requestedAtMs: stopRequestedAtMs
              })
              if (
                sessionStartLifecycleActiveRef.current &&
                status.sessionId &&
                (status.state === 'stopping' ||
                  status.state === 'idle' ||
                  status.state === 'failed')
              ) {
                sessionStartAuthoritativeStatusesRef.current.set(status.sessionId, status)
              }
              applyRecordingStatus(status)
              clearLiveChatForTerminalSession(status.sessionId ?? resolvedOwner.sessionId)
              return completePreparedPlatformBroadcasts(cleaned, resolvedOwner.sessionId, {
                skipXCleanup: true
              })
            })
            return true
          }

          const sessionId = recordingRef.current.sessionId
          const pendingSettlement =
            sessionId && platformLifecycleSettlementRef.current?.sessionId === sessionId
              ? platformLifecycleSettlementRef.current
              : null
          if (pendingSettlement) {
            await pendingSettlement.promise
            if (
              !isActiveRecordingState(recordingRef.current.state) &&
              cloudStatusRef.current?.room?.phase !== 'open'
            ) {
              clearLiveChatForTerminalSession(sessionId)
              return true
            }
          }
          if (
            !isActiveRecordingState(recordingRef.current.state) &&
            cloudStatusRef.current?.room?.phase !== 'open'
          ) {
            clearLiveChatForTerminalSession(sessionId)
            return true
          }
          const status = await client.requestTyped('session.stop', {
            requestedAtMs: stopRequestedAtMs
          })
          if (
            sessionStartLifecycleActiveRef.current &&
            status.sessionId &&
            (status.state === 'stopping' || status.state === 'idle' || status.state === 'failed')
          ) {
            sessionStartAuthoritativeStatusesRef.current.set(status.sessionId, status)
          }
          applyRecordingStatus(status)
          clearLiveChatForTerminalSession(status.sessionId ?? sessionId)
          return true
        } catch (error) {
          reportError(error)
          return false
        } finally {
          setStopRequestPending(false)
        }
      })()
      stopSessionInFlightPromiseRef.current = stopPromise
      const clearStopPromise = () => {
        if (stopSessionInFlightPromiseRef.current === stopPromise) {
          stopSessionInFlightPromiseRef.current = null
        }
      }
      void stopPromise.then(clearStopPromise, clearStopPromise)
      return stopPromise
    },
    [
      takeRecordClickEpochMs,
      applyRecordingStatus,
      commitCloudStatus,
      claimPlatformLifecycleOwner,
      clearLiveChatForTerminalSession,
      client,
      completePreparedPlatformBroadcasts,
      endPreparedXBroadcasts,
      reportError,
      settleClaimedPlatformLifecycleOwner
    ]
  )

  stopOutputRef.current = stopSession

  // Plan 174 S0.1 (D2): the one door to stopSession for every origin. A
  // recording stops at once. A livestream asks through the End livestream
  // dialog (the shell hosts it, so it works from every page), or, for a
  // global hotkey pressed with Videorc possibly in the background, arms a
  // second press within END_LIVESTREAM_ARM_WINDOW_MS. Stream Deck and phone
  // intents keep their contract and stop at once (smoke:remote-control pins
  // it).
  const requestStopSession = useCallback(
    (origin: SessionStopOrigin): Promise<boolean> => {
      const now = Date.now()
      const status = talkShowSessionRef.current ?? recordingRef.current
      const decision = stopDecision({
        origin,
        live: sessionIsLive(status),
        armedAt: endLivestreamArmedAtRef.current,
        now
      })
      if (decision === 'stop') {
        endLivestreamArmedAtRef.current = null
        toast.dismiss(END_LIVESTREAM_ARMED_TOAST_ID)
        return stopSession()
      }
      if (decision === 'arm') {
        endLivestreamArmedAtRef.current = now
        toast.message(END_LIVESTREAM_ARMED_TOAST, {
          id: END_LIVESTREAM_ARMED_TOAST_ID,
          duration: END_LIVESTREAM_ARM_WINDOW_MS
        })
        return Promise.resolve(false)
      }
      const streaming = captureConfigRef.current.streaming
      setStopConfirmation({
        origin,
        sessionId: status.sessionId ?? null,
        platforms: streaming.targets
          .filter((target) => target.enabled)
          .map((target) => target.label || target.platform),
        alsoRecords: status.state === 'recording'
      })
      return Promise.resolve(false)
    },
    [stopSession]
  )
  const confirmStopSession = useCallback(() => {
    const exit = stopConfirmation ? exitForStopOrigin(stopConfirmation.origin) : null
    setStopConfirmation(null)
    // The confirm click is the user's stop: arm the latency clock here, not
    // at the click that only opened the question.
    noteRecordClick('stop')
    const stopped = stopSession()
    if (exit) {
      // Plan 174 S3.1 (D2): the app was leaving. Now that the livestream is
      // ending, let it: main held the quit or the close for this answer.
      const leave = (): void => {
        void window.videorc?.exitApp?.(exit)
      }
      void stopped.then(leave, leave)
    }
  }, [noteRecordClick, stopConfirmation, stopSession])
  // Plan 243 C5: "Continue on another device" (or "Quit and keep it live").
  // The backend stops feeding through the hand-off stop and the show waits
  // for another device, so nothing here completes a broadcast (D7). A refusal
  // with the session still fed gives its owner back, and the app stays.
  const handOffStopSession = useCallback(() => {
    const exit = stopConfirmation ? exitForStopOrigin(stopConfirmation.origin) : null
    const cloud = cloudStatusRef.current
    const session = () => talkShowSessionRef.current ?? recordingRef.current
    const owner = latchHandOff([session().sessionId, cloud?.sessionId, cloud?.show?.id])
    setStopConfirmation(null)
    void loadCloudNotices().then((n) =>
      n.handOffCloudShow(client, exit, () => {
        if (cloudStatusRef.current?.stoppedBy || !sessionIsLive(session())) return
        handedOffRef.current = []
        platformLifecycleOwnerRef.current ??= owner
      })
    )
  }, [client, latchHandOff, stopConfirmation])
  // Main asks before a quit or a main-window close ends a livestream (plan
  // 174 S3.1, D2). Not live: nothing to protect, so the exit goes through at
  // once. Live: the End livestream question, with "Keep streaming" focused.
  const handleExitRequest = useEffectEvent((kind: AppExitKind) => {
    if (!sessionIsLive(talkShowSessionRef.current ?? recordingRef.current)) {
      void window.videorc?.exitApp?.(kind)
      return
    }
    void requestStopSession(kind === 'quit' ? 'quit' : 'close-window')
  })
  useEffect(() => window.videorc?.onExitRequest?.((kind) => handleExitRequest(kind)), [])
  const cancelStopSession = useCallback(() => {
    setStopConfirmation(null)
  }, [])

  useEffect(() => {
    type WindowsLiveAudioSmokeWindow = Window & {
      __videorcWindowsLiveAudioHarness?: (
        request: WindowsLiveAudioSmokeRequest
      ) => Promise<WindowsLiveAudioSmokeState>
    }
    const smokeWindow = window as WindowsLiveAudioSmokeWindow
    if (!runtimeInfo?.windowsLiveAudioSmokeMode) {
      delete smokeWindow.__videorcWindowsLiveAudioHarness
      return
    }

    const applyAudio = (microphoneGainDb: number, microphoneMuted: boolean): void => {
      const next = {
        ...captureConfigRef.current,
        audio: {
          ...captureConfigRef.current.audio,
          microphoneGainDb,
          microphoneMuted
        }
      }
      captureConfigRef.current = next
      setCaptureConfig(next)
    }
    const harness = async (
      request: WindowsLiveAudioSmokeRequest
    ): Promise<WindowsLiveAudioSmokeState> => {
      // Smoke-only code: loaded on first use so it never ships in the eager bundle.
      const smoke = await import('@/lib/windows-live-audio-smoke-harness')
      const snapshot = (): WindowsLiveAudioSmokeState =>
        smoke.windowsLiveAudioSmokeState({
          recording: recordingRef.current,
          lastError: lastErrorRef.current,
          captureConfig: captureConfigRef.current,
          telemetry: windowsLiveAudioSmokeTelemetryRef.current
        })
      switch (request.action) {
        case 'configure': {
          const next = smoke.configureWindowsLiveAudioSmokeCapture(
            captureConfigRef.current,
            deviceList.devices,
            request
          )
          // This action starts a new, controlled acceptance scenario after the
          // harness has independently proved the physical preview sources.
          // Do not carry an earlier renderer warning into its baseline; the
          // subsequent start action performs the authoritative readiness gate.
          lastErrorRef.current = null
          setLastError(null)
          windowsLiveAudioSmokeTelemetryRef.current = {
            requestedCount: 0,
            settledCount: 0,
            lastSettled: null
          }
          captureConfigRef.current = next
          setCaptureConfig(next)
          await new Promise<void>((resolveFrame) =>
            window.requestAnimationFrame(() => resolveFrame())
          )
          return snapshot()
        }
        case 'start':
          await startSession()
          return snapshot()
        case 'set-audio':
          applyAudio(request.microphoneGainDb, request.microphoneMuted)
          return snapshot()
        case 'rapid-burst':
          for (const update of smoke.WINDOWS_LIVE_AUDIO_SMOKE_BURST) {
            applyAudio(update.microphoneGainDb, update.microphoneMuted)
            await new Promise<void>((resolveDelay) => window.setTimeout(resolveDelay, 20))
          }
          return snapshot()
        case 'stop':
          await stopSession()
          return snapshot()
        case 'state':
          return snapshot()
      }
    }
    smokeWindow.__videorcWindowsLiveAudioHarness = harness
    return () => {
      if (smokeWindow.__videorcWindowsLiveAudioHarness === harness) {
        delete smokeWindow.__videorcWindowsLiveAudioHarness
      }
    }
  }, [deviceList.devices, runtimeInfo?.windowsLiveAudioSmokeMode, startSession, stopSession])

  useEffect(() => {
    type WindowsD3d11PreviewSmokeWindow = Window & {
      __videorcWindowsD3d11PreviewHarness?: (
        request: WindowsD3d11PreviewSmokeRequest
      ) => Promise<WindowsD3d11PreviewSmokeState>
    }
    const smokeWindow = window as WindowsD3d11PreviewSmokeWindow
    if (!runtimeInfo?.windowsD3d11PreviewSmokeMode) {
      delete smokeWindow.__videorcWindowsD3d11PreviewHarness
      return
    }

    const harness = async (
      request: WindowsD3d11PreviewSmokeRequest
    ): Promise<WindowsD3d11PreviewSmokeState> => {
      // Smoke-only code: loaded on first use so it never ships in the eager bundle.
      const smoke = await import('@/lib/windows-d3d11-preview-smoke-harness')
      if (request.action === 'configure') {
        const next = smoke.configureWindowsD3d11PreviewSmokeCapture(
          captureConfigRef.current,
          deviceList.devices,
          request
        )
        // The default camera scene refused every start before this; those
        // warnings are not part of the screen-only baseline.
        lastErrorRef.current = null
        setLastError(null)
        captureConfigRef.current = next
        setCaptureConfig(next)
        await new Promise<void>((resolveFrame) =>
          window.requestAnimationFrame(() => resolveFrame())
        )
      }
      return smoke.windowsD3d11PreviewSmokeState({
        recording: recordingRef.current,
        lastError: lastErrorRef.current,
        captureConfig: captureConfigRef.current
      })
    }
    smokeWindow.__videorcWindowsD3d11PreviewHarness = harness
    return () => {
      if (smokeWindow.__videorcWindowsD3d11PreviewHarness === harness) {
        delete smokeWindow.__videorcWindowsD3d11PreviewHarness
      }
    }
  }, [deviceList.devices, runtimeInfo?.windowsD3d11PreviewSmokeMode])

  const renameSession = useCallback(
    async (sessionId: string, title: string): Promise<void> => {
      if (!client) {
        throw offlineError()
      }
      await client.request('sessions.rename', { sessionId, title })
      await refreshSessions(client)
    },
    [client, refreshSessions]
  )

  // Delete is a durable two-phase operation. The backend first hides each row
  // and atomically renames identity-matched media to operation-owned quarantine
  // paths. Electron moves only those quarantine paths to the system Trash, and
  // an acknowledgement removes the row after every move succeeds. Replacements
  // at the original path can therefore never cross the backend-check/Electron-
  // use boundary and be trashed by mistake.
  const deleteSessions = useCallback(
    async (targets: readonly Pick<SessionSummary, 'id'>[]): Promise<void> => {
      if (!client) {
        throw offlineError()
      }
      const operations: SessionDeletionOperation[] = await client.requestTyped('sessions.delete', {
        sessionIds: targets.map((session) => session.id)
      })
      let failedCount = 0
      for (const operation of operations) {
        const result = await window.videorc?.trashSessionDeletion?.(operation.operationId)
        failedCount += result?.failedCount ?? operation.pathCount + operation.blockedPathCount
      }
      await Promise.all([refreshSessions(client), refreshNoiseCleanupJobs(client)])
      if (failedCount > 0) {
        throw new Error(
          `${plural(failedCount, "file couldn't", "files couldn't")} be moved to the ${trashName()}, so ${failedCount === 1 ? 'its recording was' : 'their recordings were'} kept.`
        )
      }
    },
    [client, refreshNoiseCleanupJobs, refreshSessions]
  )

  const duplicateSession = useCallback(
    async (sessionId: string): Promise<string | null> => {
      if (!client) {
        throw offlineError()
      }
      const result = await client.request<{ sessionId?: string } | null>('sessions.duplicate', {
        sessionId
      })
      await refreshSessions(client)
      return result?.sessionId ?? null
    },
    [client, refreshSessions]
  )

  const importRecording = useCallback(async (): Promise<string | null> => {
    if (!client) {
      throw offlineError()
    }
    const source = await window.videorc?.pickFile?.()
    if (!source) {
      return null
    }
    const outputDirectory = settings.outputDirectoryHandle
      ? await window.videorc?.authorizeOutputDirectory?.(settings.outputDirectoryHandle)
      : null
    if (settings.outputDirectoryHandle && !outputDirectory) {
      throw new UserFacingError(
        'The recordings folder you chose isn’t available. Choose it again in Output → Where recordings go.'
      )
    }
    // Blank means the platform default — the backend resolves and creates it,
    // exactly like recording does (Settings: "Blank uses the default").
    const result = await client.request<{ sessionId?: string } | null>('sessions.import', {
      sourceCapability: source.capabilityId,
      outputDirectoryCapability: outputDirectory?.capabilityId
    })
    await refreshSessions(client)
    return result?.sessionId ?? null
  }, [client, refreshSessions, settings.outputDirectoryHandle])

  const startNoiseCleanup = useCallback(
    async (sessionId: string): Promise<NoiseCleanupJob> => {
      if (!client) {
        throw offlineError()
      }
      const job = await client.requestTyped('noiseCleanup.start', { sessionId })
      setNoiseCleanupJobs((current) => upsertNoiseCleanupJob(current, job))
      return job
    },
    [client]
  )

  const cancelNoiseCleanup = useCallback(
    async (jobId: string): Promise<NoiseCleanupJob> => {
      if (!client) {
        throw offlineError()
      }
      const job = await client.requestTyped('noiseCleanup.cancel', { jobId })
      setNoiseCleanupJobs((current) => upsertNoiseCleanupJob(current, job))
      return job
    },
    [client]
  )

  const ensureSessionPoster = useCallback(
    async (sessionId: string): Promise<boolean> => {
      if (!client) {
        return false
      }
      try {
        const result = await client.request<{ available: boolean }>('sessions.poster', {
          sessionId
        })
        return result.available
      } catch {
        return false
      }
    },
    [client]
  )

  const remuxSession = useCallback(
    async (sessionId: string) => {
      if (!client) {
        return
      }

      try {
        setLastError(null)
        await client.request('session.remux_mp4', {
          sessionId
        })
        await Promise.all([refreshSessions(client), refreshNoiseCleanupJobs(client)])
        showMp4Ready(sessionId)
      } catch (error) {
        reportError(error, { action: 'export', object: 'the MP4' })
      }
    },
    [client, refreshNoiseCleanupJobs, refreshSessions, reportError]
  )
  remuxSessionRef.current = remuxSession

  // The one clip action (plan 181, the owner's redesign R4): the Stream
  // Manager's Clip, its key, ⌘K, a deck key, /clip and the spoken "clip
  // that" all land here. The backend saves the last seconds whenever the
  // ring holds frames and keeps a mark while a recording runs; with neither,
  // the toast says which switch to turn on.
  // Plan 199: `seconds` is 30 or 60; with none the request carries no
  // params, exactly as before, and saves 30 s.
  const markClip = useCallback(
    async (seconds?: ClipLength): Promise<ClipMarkedEvent | null> => {
      if (!client) {
        toastOffline({ action: 'save', object: 'the clip' })
        return null
      }
      const ring = replayStateRef.current
      if (
        cloudStatusRef.current?.room?.phase !== 'open' &&
        ring.state !== 'on' &&
        !isActiveRecordingState(recordingRef.current.state)
      ) {
        void import('@/lib/replay-buffer').then((replay) =>
          replay.showNothingToClip({
            state: ring.state,
            enabled: captureConfigRef.current.replayBuffer.enabled,
            blockedReason: replayBlockedReasonRef.current
          })
        )
        return null
      }
      try {
        return await client.request<ClipMarkedEvent>(
          'clip.mark',
          cloudStatusRef.current?.room?.phase === 'open'
            ? { seconds: seconds ?? 30, operationId: crypto.randomUUID() }
            : seconds && { seconds }
        )
      } catch (error) {
        reportError(error, { action: 'save', object: 'the clip' })
        return null
      }
    },
    [client, reportError]
  )

  // ── Replay buffer (plan 181) ────────────────────────────────────────
  // The backend owns the ring and hands over on Record/Go Live; the renderer
  // owns the switch and keeps the two in step with one pure decision
  // (lib/replay-buffer-reconcile) after every status event.
  const applyReplayState = useCallback((next: ReplayStateEvent) => {
    replayStateRef.current = next
    setReplayState(next)
  }, [])

  const scheduleReplayReconcile = useCallback((delayMs = 150): void => {
    if (replayReconcileTimerRef.current) clearTimeout(replayReconcileTimerRef.current)
    replayReconcileTimerRef.current = setTimeout(() => {
      replayReconcileTimerRef.current = null
      reconcileReplayBufferRef.current()
    }, delayMs)
  }, [])
  scheduleReplayReconcileRef.current = scheduleReplayReconcile

  // Plan 203 S2: a buffer-only session opens the scene's devices like a
  // recording does; on a never-asked Mac that was a cold OS prompt at launch.
  // First-run setup holds the preview back, so a start would find no frames
  // and say Clips couldn't start over setup: the ring waits for it too.
  // Plan 207 S2: a layout that shows a screen nobody has chosen (a fresh
  // profile without Screen Recording) waits the same way; the Clips row says
  // what Sources says. A chosen screen without frames still fails as today.
  // On Linux the portal placeholder is not a choice: the ring waits for this
  // run's share to be granted, and never opens the share dialog itself.
  // Closing setup starts the preview half a second later: the ring waits
  // until the screen preview names its source (REPLAY_WAITS_FOR_PREVIEW).
  const replayAutoPreviewStarts =
    nativePreviewSurfaceEnabled &&
    !runtimeInfo?.previewSmokeMode &&
    !runtimeInfo?.disableAutoPreview &&
    !runtimeInfo?.disableAutoSourcePreview
  const replayGrantWait =
    firstRunSetupOpen ||
    replayStartWaitsForGrant({
      mediaAccess,
      sources: captureConfig.sources,
      layoutPreset: captureConfig.layout.layoutPreset
    }) ||
    replayStartWaitsForScreen({
      sources: captureConfig.sources,
      layout: captureConfig.layout,
      portalShareGrantedSourceId,
      previewScreen: previewScreenStatus,
      previewStarts: replayAutoPreviewStarts
    }) ||
    // The previews the Studio opens itself (refreshPreview) must have a
    // frame first: a start before them is refused and, through the command
    // lane's fence, holds them back for its two-second wait. The backend
    // refuses the camera case early; the screen is the renderer's to wait for.
    replayStartWaitsForPreview({
      autoPreview: replayAutoPreviewStarts,
      sources: captureConfig.sources,
      layoutPreset: captureConfig.layout.layoutPreset,
      previewCamera: previewCameraStatus,
      previewScreen: previewScreenStatus
    })
  const startReplayBuffer = useCallback(async (): Promise<void> => {
    if (!client || replayStartInFlightRef.current || !replayArmedRef.current) return
    if (recordBlockedReason || replayGrantWait) {
      // Not yet: a source or a permission is missing. The switch stays on
      // and the ring starts once the reason clears (the effect below), so a
      // launch before Sources settle never turns clips off.
      return
    }
    // A scene change awaiting its proof has not reached the Studio's scene
    // yet, so a start now would commit the scene it is leaving. Its end
    // reconciles the ring again.
    if (layoutIntentAwaitingProofRef.current !== null) return
    replayStartInFlightRef.current = true
    replaySourcesMovedDuringStartRef.current = null
    let started = false
    let answered: () => void = () => undefined
    replayStartPromiseRef.current = new Promise<void>((resolve) => {
      answered = resolve
    })
    try {
      const replay = await import('@/lib/replay-buffer')
      const status = await replay.startBufferOnlySession({
        client,
        // The scene as applied (applyScene sets the ref at once), not this
        // render's: a scene change's proof re-arms the ring before React
        // renders the scene it left, and the start's scene would undo it.
        current: () => ({
          captureConfig: captureConfigRef.current,
          scene: transformSceneRef.current && {
            ...transformSceneRef.current,
            background: workingBackgroundRef.current ?? undefined
          },
          devices: deviceListRef.current.devices
        }),
        sceneEditMode,
        settings: settingsRef.current
      })
      replayFailedStartsRef.current = 0
      replayBlockedReasonRef.current = null
      setReplayBlockedReasonState(null)
      applyRecordingStatus(status)
      started = true
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error)
      if ((error as { code?: unknown } | null)?.code === REPLAY_SOFTWARE_ENCODER_REFUSAL) {
        // The default start on a software encoder path (the guard): no
        // retry, no toast; the Output page shows the switch off and why.
        replayArmedRef.current = false
        setReplayArmedState(false)
        replayBlockedReasonRef.current = message
        setReplayBlockedReasonState(message)
        return
      }
      if ((error as { code?: unknown } | null)?.code === REPLAY_SOURCES_NOT_READY) {
        // Not a failure: at launch the ring is asked for before the camera
        // preview starts. No strike and no toast; the camera's live edge
        // starts it (below). A camera that says live but sends no frame (a
        // blocked or dead one) is asked again on a backoff, then waited for:
        // its first frame starts the ring, and the bell says so once.
        const replay = await import('@/lib/replay-buffer')
        if (
          replay.takeSourcesNotReady(
            client,
            replayCameraWaitRef,
            replayWaitingForCameraRef,
            replayGaveUpToastedRef,
            previewCameraStatusRef,
            captureConfigRef,
            scheduleReplayReconcile
          )
        )
          return
        // A camera that reported failed, missing or denied brings no live
        // edge: the start counts as failed, and says so like any other.
      }
      replayFailedStartsRef.current += 1
      console.warn('[replay-buffer] start failed', error)
      const { REPLAY_START_RETRY_LIMIT, replayStartRetryDelayMs } =
        await import('@/lib/replay-buffer-reconcile')
      if (replayFailedStartsRef.current >= REPLAY_START_RETRY_LIMIT) {
        // Three failures in a row: stop trying for now (the switch stays
        // on; a source change or the next session's end tries again) and
        // say so once per launch.
        if (!replayGaveUpToastedRef.current) {
          replayGaveUpToastedRef.current = true
          void import('@/lib/replay-buffer').then((replay) =>
            replay.showClipsCouldNotStart(message)
          )
        }
      } else {
        scheduleReplayReconcile(replayStartRetryDelayMs(replayFailedStartsRef.current))
      }
    } finally {
      replayStartInFlightRef.current = false
      replayStartPromiseRef.current = null
      answered()
      const moved = replaySourcesMovedDuringStartRef.current
      replaySourcesMovedDuringStartRef.current = null
      if (started && moved !== null) restartReplayForSourcesRef.current(moved === 'visual')
    }
  }, [
    applyRecordingStatus,
    client,
    recordBlockedReason,
    replayGrantWait,
    sceneEditMode,
    scheduleReplayReconcile
  ])

  const stopReplayBuffer = useCallback(async (): Promise<void> => {
    if (!client || !sessionIsReplayOnly(recordingRef.current)) return
    replayStartInFlightRef.current = true
    try {
      const status = await client.requestTyped('session.stop', {})
      applyRecordingStatus(status)
    } catch (error) {
      reportError(error, { action: 'turn off', object: 'clips' })
    } finally {
      replayStartInFlightRef.current = false
    }
  }, [applyRecordingStatus, client, reportError])
  stopReplayBufferRef.current = stopReplayBuffer

  // The decision is a lazy chunk (the eager provider keeps the refs and the
  // events); every input is a ref, read after the import resolves.
  const reconcileReplayBuffer = useCallback(() => {
    void import('@/lib/replay-buffer-reconcile').then(
      ({ replayBufferReconcileAction, roomHoldsTheCamera }) => {
        const action = replayBufferReconcileAction({
          armed: replayArmedRef.current,
          replayState: replayStateRef.current.state,
          replayOnlyBuffer: replayStateRef.current.replayOnly === true,
          recordingState: recordingRef.current.state,
          recordingReplayOnly: sessionIsReplayOnly(recordingRef.current),
          startPending:
            sessionStartInFlightRef.current !== null || sessionStartLifecycleActiveRef.current,
          stopPending: stopSessionInFlightPromiseRef.current !== null,
          replayStartInFlight:
            replayStartInFlightRef.current ||
            // A scene change awaiting proof: its end reconciles again.
            layoutIntentAwaitingProofRef.current !== null ||
            replayReconcileHoldRef.current ||
            replaySceneReloadsRef.current > 0 ||
            performanceCheckHoldRef.current,
          failedStarts: replayFailedStartsRef.current,
          waitingForCamera: replayWaitingForCameraRef.current,
          roomHoldsCamera:
            roomOpenHoldRef.current || roomHoldsTheCamera(cloudStatusRef.current?.room)
        })
        if (action === 'start') void startReplayBuffer()
        else if (action === 'stop') void stopReplayBuffer()
        // 'give-up': three failed starts in a row; nothing until a source
        // change or a session's end resets the count (below).
      }
    )
  }, [startReplayBuffer, stopReplayBuffer])
  const reconcileReplayBufferRef = useRef(reconcileReplayBuffer)
  reconcileReplayBufferRef.current = reconcileReplayBuffer
  // The ring waits for Sources (a blocked start keeps the switch on): once
  // the record block clears, it tries again from a clean count.
  useEffect(() => {
    replayFailedStartsRef.current = 0
    replayWaitingForCameraRef.current = false
    rearmReplayAfterErrorRef.current()
    scheduleReplayReconcile()
  }, [recordBlockedReason, replayGrantWait, scheduleReplayReconcile])
  // A source change while only the buffer-only session runs is an idle
  // change: stop the ring (it restarts empty) and re-arm with the new
  // sources, including the microphone Linux cannot swap mid-session.
  const replayVisualSources = [
    captureConfig.sources.screenId,
    captureConfig.sources.windowId,
    captureConfig.sources.cameraId,
    captureConfig.sources.cameraOff === true ? 'camera-off' : '',
    captureConfig.sources.captureOff === true ? 'capture-off' : ''
  ].join('|')
  const replaySources = [
    replayVisualSources,
    captureConfig.sources.microphoneId,
    captureConfig.sources.microphoneOff === true ? 'microphone-off' : ''
  ].join('|')
  const replaySourcesRef = useRef(replaySources)
  const replayVisualSourcesRef = useRef(replayVisualSources)
  const reloadSceneFromCaptureConfigRef = useRef(reloadSceneFromCaptureConfig)
  reloadSceneFromCaptureConfigRef.current = reloadSceneFromCaptureConfig
  // The ring held the session, so the idle scene reload skipped a screen or
  // camera change, and the re-armed ring (150 ms) would overtake that reload
  // (250 ms) and start on the old scene: the look never confirms and Save
  // stays off. Stop the ring and load the scene first; the ring waits for
  // the load. Between two sessions (stopRing false) there is no ring to stop,
  // but its pending re-arm would overtake the reload the same way, and its
  // session would cancel it.
  const restartReplayForSources = useCallback(
    (visualChanged: boolean, stopRing = true): void => {
      if (visualChanged) replaySceneReloadsRef.current += 1
      void (stopRing ? stopReplayBuffer() : Promise.resolve())
        .then(async () => {
          if (!visualChanged || isActiveRecordingState(recordingRef.current.state)) return
          await reloadSceneFromCaptureConfigRef.current()
        })
        .catch((error) => {
          if (!isActiveRecordingState(recordingRef.current.state)) reportError(error)
        })
        .finally(() => {
          if (visualChanged) replaySceneReloadsRef.current -= 1
          scheduleReplayReconcile()
        })
    },
    [reportError, scheduleReplayReconcile, stopReplayBuffer]
  )
  restartReplayForSourcesRef.current = restartReplayForSources
  useEffect(() => {
    if (replaySourcesRef.current === replaySources) return
    replaySourcesRef.current = replaySources
    const visualChanged = replayVisualSourcesRef.current !== replayVisualSources
    replayVisualSourcesRef.current = replayVisualSources
    replayFailedStartsRef.current = 0
    replayWaitingForCameraRef.current = false
    replayCameraWaitRef.current = REPLAY_CAMERA_WAIT_NONE
    rearmReplayAfterErrorRef.current()
    void import('@/lib/replay-buffer-reconcile').then(({ replayBufferShouldRestartForSources }) => {
      if (
        replayBufferShouldRestartForSources({
          recordingReplayOnly: sessionIsReplayOnly(recordingRef.current),
          recordingState: recordingRef.current.state
        })
      ) {
        restartReplayForSources(visualChanged)
        return
      }
      if (replayStartInFlightRef.current) {
        // The ring's own start is in flight with the old sources (and its
        // idle reload skips the ring it starts): restart when it answers.
        replaySourcesMovedDuringStartRef.current =
          visualChanged || replaySourcesMovedDuringStartRef.current === 'visual'
            ? 'visual'
            : 'audio'
      } else if (
        visualChanged &&
        replayArmedRef.current &&
        !isActiveRecordingState(recordingRef.current.state)
      ) {
        restartReplayForSources(true, false)
        return
      }
      scheduleReplayReconcile()
    })
  }, [replaySources, replayVisualSources, restartReplayForSources, scheduleReplayReconcile])
  // Settings that shape the session restart a buffer-only ring: the Output
  // quality, the canvas orientation and a smoke's shorter ring (plan 199:
  // otherwise the ring is always the minute). A recording or livestream
  // keeps its shape (those pages lock meanwhile); the re-armed ring picks
  // the new one up.
  const replayShape = [
    captureConfig.video.width,
    captureConfig.video.height,
    captureConfig.video.fps,
    captureConfig.video.bitrateKbps,
    layoutPresetOrientation(captureConfig.layout.layoutPreset),
    captureConfig.replayBuffer.smokeRingSeconds
  ].join('|')
  const replayShapeRef = useRef(replayShape)
  useEffect(() => {
    if (replayShapeRef.current === replayShape) return
    replayShapeRef.current = replayShape
    if (sessionIsReplayOnly(recordingRef.current)) void stopReplayBuffer()
  }, [replayShape, stopReplayBuffer])

  // A layout without the camera it waited for (screen-only) can start now.
  const replayLayoutPreset = captureConfig.layout.layoutPreset
  useEffect(() => {
    if (!replayWaitingForCameraRef.current) return
    replayWaitingForCameraRef.current = false
    scheduleReplayReconcile()
  }, [replayLayoutPreset, scheduleReplayReconcile])

  // A ring that waits for the camera starts on its live edge. One that
  // stopped asking a silent camera starts on its first frame, which
  // lib/replay-buffer-camera-wait watches for on the camera's status events.
  const previewCameraState = previewCameraStatus.state
  useEffect(() => {
    if (!replayWaitingForCameraRef.current || previewCameraState !== 'live') return
    replayWaitingForCameraRef.current = false
    scheduleReplayReconcile()
  }, [previewCameraState, scheduleReplayReconcile])

  const setReplayArmed = useCallback(
    (armed: boolean): void => {
      replayArmedRef.current = armed
      replayDiedRef.current = false
      replayFailedStartsRef.current = 0
      replayWaitingForCameraRef.current = false
      replayCameraWaitRef.current = REPLAY_CAMERA_WAIT_NONE
      setReplayArmedState(armed)
      scheduleReplayReconcile(0)
    },
    [scheduleReplayReconcile]
  )
  setReplayArmedRef.current = setReplayArmed

  // A ring that died with its session stays off (the switch still on) until
  // the user's next move: a session that ends, a source change, the switch.
  const rearmReplayAfterError = useCallback((): void => {
    void import('@/lib/replay-buffer-reconcile').then(({ replayShouldRearmAfterError }) => {
      if (
        !replayShouldRearmAfterError({
          armed: replayArmedRef.current,
          died: replayDiedRef.current,
          switchOn: captureConfigRef.current.replayBuffer.enabled,
          blocked: replayBlockedReasonRef.current !== null
        })
      )
        return
      replayArmedRef.current = true
      replayDiedRef.current = false
      setReplayArmedState(true)
      scheduleReplayReconcile()
    })
  }, [scheduleReplayReconcile])
  rearmReplayAfterErrorRef.current = rearmReplayAfterError

  // The one switch (Output → Clips → Keep the last seconds): persisted as
  // the user's explicit choice, so a default the backend refused (the
  // software encoder guard) is overridden on purpose and never silently.
  const setReplayEnabled = useCallback(
    (enabled: boolean): void => {
      setCaptureConfig((current) => ({
        ...current,
        replayBuffer: { ...current.replayBuffer, enabled, explicit: true }
      }))
      captureConfigRef.current = {
        ...captureConfigRef.current,
        replayBuffer: { ...captureConfigRef.current.replayBuffer, enabled, explicit: true }
      }
      replayBlockedReasonRef.current = null
      setReplayBlockedReasonState(null)
      setReplayArmed(enabled)
    },
    [setCaptureConfig, setReplayArmed]
  )

  const replayBufferControls = useMemo<ReplayBufferControls>(
    () => ({
      state: replayState,
      armed: replayArmed,
      blockedReason: replayBlockedReason,
      waitReason: typeof replayGrantWait === 'string' ? replayGrantWait : null,
      setEnabled: setReplayEnabled
    }),
    [replayArmed, replayBlockedReason, replayGrantWait, replayState, setReplayEnabled]
  )

  const assessRecording = useCallback(
    async (sessionId: string): Promise<FileAssessment> => {
      if (!client) {
        throw offlineError()
      }
      return client.requestTyped('repair.assess_file', { sessionId })
    },
    [client]
  )

  const repairRecording = useCallback(
    async (sessionId: string): Promise<GateStatus> => {
      if (!client) {
        throw offlineError()
      }
      const result = await client.requestTyped('repair.repair_file', { sessionId })
      await Promise.all([refreshSessions(client), refreshNoiseCleanupJobs(client)])
      return result
    },
    [client, refreshNoiseCleanupJobs, refreshSessions]
  )

  const restoreRecording = useCallback(
    async (sessionId: string): Promise<boolean> => {
      if (!client) {
        throw offlineError()
      }
      const result = await client.requestTyped('repair.restore_file', { sessionId })
      if (result.restored) {
        await Promise.all([refreshSessions(client), refreshNoiseCleanupJobs(client)])
      }
      return result.restored
    },
    [client, refreshNoiseCleanupJobs, refreshSessions]
  )

  const patchVideo = useCallback((patch: Partial<VideoSettings>) => {
    markOutputChosenByUser()
    setCaptureConfig((current) => ({
      ...current,
      // The Studio mode owns the canvas orientation — a patch that would
      // contradict the active scene's orientation transposes width/height.
      video: coerceVideoToOrientation(
        { ...current.video, ...patch, preset: 'custom' },
        layoutPresetOrientation(current.layout.layoutPreset)
      )
    }))
  }, [])

  const applyVideoPreset = useCallback(
    (preset: VideoPreset, options: { kind?: 'recording' | 'streaming' } = {}) => {
      const video = videoPresets[preset]
      const gate = videoProfileEntitlementGate({
        entitlements,
        kind: options.kind ?? 'recording',
        video
      })
      if (!gate.allowed) {
        // Quality is free (plan 075): an over-limit profile is a pipeline
        // ceiling, so only a real Premium gate offers Premium (plan 174 D-13).
        if (gate.upgradeUrl) {
          void loadSessionRuntimeRecovery().then((runtime) =>
            runtime.showPremiumUpgrade('This quality is part of Videorc Premium', gate.reason)
          )
        } else {
          toast.warning("This quality isn't available", { description: gate.reason })
        }
        return
      }

      markOutputChosenByUser()
      setCaptureConfig((current) => ({
        ...current,
        video: coerceVideoToOrientation(video, layoutPresetOrientation(current.layout.layoutPreset))
      }))
    },
    [entitlements]
  )
  const applyVideoPresetRef = useRef(applyVideoPreset)
  applyVideoPresetRef.current = applyVideoPreset

  // Performance check. The backend owns the measurement; this only decides
  // when to ask for one and whether its verdict may move the output.
  const [encoderPreference, setEncoderPreferenceState] = useState<EncoderPreferenceState | null>(
    null
  )
  const [performanceCheckProgress, setPerformanceCheckProgress] =
    useState<PerformanceCheckProgress | null>(null)

  const commitPerformanceCheck = useCallback((next: PerformanceCheckState) => {
    setPerformanceCheck(next)
    if (!next.running) {
      setPerformanceCheckProgress(null)
    }
    // An install that never picked an output follows the measurement; anyone
    // who chose one only ever gets the suggestion in Recording → Output.
    if (
      next.running ||
      next.stale ||
      !next.result ||
      outputChosenByUser() ||
      isUntrustedPerformanceCheckResult(next.result)
    ) {
      return
    }
    const preset = autoApplyPreset(next.result)
    if (!preset) {
      return
    }
    setCaptureConfig((current) => {
      if (!isShippedDefaultOutput(current.video)) {
        return current
      }
      const video = coerceVideoToOrientation(
        videoPresets[preset],
        layoutPresetOrientation(current.layout.layoutPreset)
      )
      return current.video.width === video.width &&
        current.video.height === video.height &&
        current.video.fps === video.fps
        ? current
        : { ...current, video }
    })
  }, [])

  const releasePerformanceCheckHold = useCallback(() => {
    performanceCheckHoldRef.current = false
    scheduleReplayReconcile()
  }, [scheduleReplayReconcile])

  // The only way a check starts (plan 212 D1): first-run setup as it opens,
  // or "Check this computer" in Recording → Output, both through
  // `runPerformanceCheck`. Nothing starts one at launch or after an update;
  // a verdict is stale only when the machine or the measuring pipeline
  // changed (`stored_result_is_stale` in performance_check.rs).
  const requestPerformanceCheck = useCallback(async () => {
    if (!client || performanceCheckHoldRef.current) {
      return
    }
    const display = {
      width: window.screen.width * window.devicePixelRatio,
      height: window.screen.height * window.devicePixelRatio
    }
    // Plan 200 D4: the check counts the separate files' encoders when the
    // next take would write them.
    const separateFiles =
      separateSourceRecordingsForSession(captureConfigRef.current, runtimeInfo?.platform) !==
      undefined
    performanceCheckHoldRef.current = true
    try {
      if (sessionIsReplayOnly(recordingRef.current)) {
        await stopReplayBuffer()
        await waitForRecordingIdle(recordingRef, 5_000)
      }
      setPerformanceCheck(
        await client.requestTyped(
          'performance.check.run',
          performanceCheckCeiling(captureConfigRef.current.video, display, separateFiles)
        )
      )
    } catch (error) {
      releasePerformanceCheckHold()
      throw error
    }
  }, [client, releasePerformanceCheckHold, runtimeInfo?.platform, stopReplayBuffer])

  // "Check this computer": a refusal is said, never an unhandled rejection.
  const runPerformanceCheck = useCallback(
    () =>
      requestPerformanceCheck().catch((error: unknown) =>
        reportError(error, { action: 'check', object: 'this computer' })
      ),
    [reportError, requestPerformanceCheck]
  )

  useEffect(() => {
    if (!client || wsStatus !== 'connected') {
      return
    }
    const unsubscribers = [
      client.on('performance.check.progress', setPerformanceCheckProgress),
      client.on('performance.check.completed', (next) => {
        commitPerformanceCheck(next)
        if (performanceCheckHoldRef.current) releasePerformanceCheckHold()
        // News the interface does not already show: a chosen output this
        // computer measurably cannot hold. Said once per finished check.
        const chosen = captureConfigRef.current.video
        const tooHeavy = next.result && performanceCheckTooHeavyToast(chosen, next.result)
        if (tooHeavy) {
          withAppNotifications((app) =>
            app.publishOutputTooHeavy(tooHeavy, () =>
              applyVideoPresetRef.current?.(tooHeavy.preset)
            )
          )
        }
      })
    ]
    void client
      .requestTyped('performance.check.get')
      .then(commitPerformanceCheck)
      // An older backend has no such method; the Output panel just stays quiet.
      .catch(() => undefined)
    void client
      .requestTyped('encoder.preference.get')
      .then(setEncoderPreferenceState)
      .catch(() => undefined)
    return () => {
      unsubscribers.forEach((unsubscribe) => unsubscribe())
      // A lost connection never sends the completed event.
      if (performanceCheckHoldRef.current) releasePerformanceCheckHold()
    }
  }, [client, commitPerformanceCheck, releasePerformanceCheckHold, wsStatus])

  /**
   * Issue #1066: reads (no `compensation`) or saves a camera's low-light
   * compensation. The state and its retries live with the Sources camera row
   * (`use-camera-low-light.ts`, in the lazy Sources chunk).
   */
  const requestCameraLowLight = useCallback<CameraLowLightRequest>(
    ({ cameraId, compensation }) => {
      if (!client) return Promise.reject(offlineError())
      return compensation === undefined
        ? client.requestTyped('camera.lowLight.get', { cameraId })
        : client.requestTyped('camera.lowLight.set', { cameraId, compensation })
    },
    [client]
  )

  // Plan 090 C5: which encoder the Windows fallback path may use. A change
  // invalidates both things measured under the old choice: the output check
  // and this computer's performance result.
  const setEncoderPreference = useCallback(
    async (preference: WindowsH264EncoderPreference) => {
      if (!client) {
        return
      }
      setEncoderPreferenceState(await client.requestTyped('encoder.preference.set', { preference }))
      if (captureConfigRef.current.streamEnabled) {
        void refreshStreamOutputTopology().catch(() => undefined)
      }
      void client
        .requestTyped('performance.check.get')
        .then(commitPerformanceCheck)
        .catch(() => undefined)
    },
    [client, commitPerformanceCheck, refreshStreamOutputTopology]
  )

  const patchStreamingTarget = useCallback(
    (targetId: string, patch: Partial<StreamTargetSettings>) => {
      setCaptureConfig((current) =>
        bridgeStreamingToLegacy({
          ...current,
          streaming: streamingWithTargetPatch(current.streaming, targetId, patch)
        })
      )
    },
    []
  )

  // Asks the backend whether this Go Live can start as it stands: the saved
  // destinations (with an optional patch) minus the ones left out of this
  // attempt. The dialog shows the answer without reopening.
  const revalidateGoLive = useCallback(
    async (
      streaming: StreamingSettings,
      excludedTargetIds: readonly string[]
    ): Promise<GoLivePreflight | null> => {
      if (!client) {
        return null
      }
      const sent = streamingWithoutTargets(streaming, excludedTargetIds)
      try {
        const preflight = await client.request<GoLivePreflight>(
          'streamTargets.confirmation.validate',
          {
            streaming: sent,
            scheduledEventIds: Object.fromEntries(
              sent.targets
                .filter((t) => t.enabled && t.scheduledEventId)
                .map((t) => [t.id, t.scheduledEventId])
            )
          }
        )
        setGoLivePreflight(preflight)
        return preflight
      } catch (error) {
        reportError(error)
        return null
      }
    },
    [client, reportError]
  )

  // Resolves a Go Live blocker from inside the confirmation dialog (plan 174
  // S3.4, B-8). "Go live without {destination}" leaves it out of THIS
  // livestream only: the saved destination stays on, and the next Go Live
  // includes it again. "Add back" undoes that. Switching to the stream key is
  // a saved change, and the dialog says so.
  const resolveGoLiveBlocker = useCallback(
    async (targetId: string, resolution: 'exclude' | 'include' | 'manual-rtmp') => {
      if (resolution === 'manual-rtmp') {
        const patch: Partial<StreamTargetSettings> = { authMode: 'manual-rtmp' }
        const nextStreaming = streamingWithTargetPatch(
          captureConfigRef.current.streaming,
          targetId,
          patch
        )
        patchStreamingTarget(targetId, patch)
        await revalidateGoLive(nextStreaming, goLiveExcludedTargetIdsRef.current)
        return
      }
      const nextExcluded = updateGoLiveExclusions(
        goLiveExcludedTargetIdsRef.current,
        targetId,
        resolution === 'exclude'
      )
      commitGoLiveExclusions(nextExcluded)
      await revalidateGoLive(captureConfigRef.current.streaming, nextExcluded)
    },
    [commitGoLiveExclusions, patchStreamingTarget, revalidateGoLive]
  )

  const recheckGoLive = useCallback(async (): Promise<void> => {
    await revalidateGoLive(captureConfigRef.current.streaming, goLiveExcludedTargetIdsRef.current)
  }, [revalidateGoLive])

  const patchManualStreamKeyResult = useCallback(
    (targetId: string, result: StoreManualStreamKeyResult) => {
      setCaptureConfig((current) => applyStoredManualStreamKeyResult(current, targetId, result))
    },
    []
  )

  useEffect(() => {
    if (!client || wsStatus !== 'connected') {
      return
    }
    const candidates = legacyStreamKeyMigrationCandidates(captureConfig).filter(
      (candidate) => !legacyStreamKeyMigrationAttemptedRef.current.has(candidate.targetId)
    )
    if (candidates.length === 0) {
      return
    }

    void (async () => {
      for (const candidate of candidates) {
        legacyStreamKeyMigrationAttemptedRef.current.add(candidate.targetId)
        const label =
          captureConfigRef.current.streaming.targets.find((item) => item.id === candidate.targetId)
            ?.label ?? candidate.targetId
        try {
          const result = await client.request<StoreManualStreamKeyResult>(
            'streamTargets.manualKey.store',
            {
              targetId: candidate.targetId,
              streamKey: candidate.streamKey
            }
          )
          patchManualStreamKeyResult(candidate.targetId, result)
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error)
          setLastError(`Couldn't migrate saved ${label} stream key: ${message}`)
          void loadPlatformNotifications().then((source) =>
            source.publishStreamKeyMigration(label, candidate.targetId)
          )
        }
      }
    })()
  }, [captureConfig, client, patchManualStreamKeyResult, wsStatus])

  const saveManualStreamKey = useCallback(
    async (targetId: string, streamKey: string) => {
      if (!client) {
        toastOffline()
        return false
      }

      try {
        setLastError(null)
        const result = await client.request<StoreManualStreamKeyResult>(
          'streamTargets.manualKey.store',
          {
            targetId,
            streamKey
          }
        )
        // The destination row shows the saved key's hint, or Restore when it
        // was removed: the row is the confirmation (plan 174 S2.4, J2-11).
        patchManualStreamKeyResult(targetId, result)
        return true
      } catch (error) {
        reportError(error, { action: 'save', object: 'the stream key' })
        return false
      }
    },
    [client, patchManualStreamKeyResult, reportError]
  )

  // One-click recovery for an accidental paste-over or clear: swaps the saved
  // key with the archived previous one (so restore itself is undoable).
  const restorePreviousStreamKey = useCallback(
    async (targetId: string) => {
      if (!client) {
        toastOffline()
        return
      }

      try {
        setLastError(null)
        const result = await client.request<StoreManualStreamKeyResult>(
          'streamTargets.manualKey.restorePrevious',
          { targetId }
        )
        patchManualStreamKeyResult(targetId, result)
      } catch (error) {
        reportError(error, { action: 'restore', object: 'the previous stream key' })
      }
    },
    [client, patchManualStreamKeyResult, reportError]
  )

  // Keys saved before hints existed (or by older builds) have streamKeyPresent
  // without a hint; hydrate those from the backend so the UI can say WHICH key
  // is stored. Cosmetic — failures stay silent.
  useEffect(() => {
    if (!client || wsStatus !== 'connected') {
      return
    }
    const pending = captureConfig.streaming.targets.filter(
      (target) => target.streamKeyPresent && target.streamKeyHint === undefined
    )
    if (pending.length === 0) {
      return
    }
    let cancelled = false
    void (async () => {
      for (const target of pending) {
        try {
          const result = await client.request<StoreManualStreamKeyResult>(
            'streamTargets.manualKey.inspect',
            { targetId: target.id }
          )
          if (cancelled) {
            return
          }
          patchManualStreamKeyResult(target.id, result)
        } catch {
          return
        }
      }
    })()
    return () => {
      cancelled = true
    }
  }, [client, wsStatus, captureConfig.streaming.targets, patchManualStreamKeyResult])

  const canStart = !startBlockedReason
  const canStop =
    wsStatus === 'connected' &&
    ['recording', 'streaming', 'starting', 'stopping'].includes(
      talkShowSession?.state ?? recording.state
    ) &&
    !stopRequestPending
  // Plan 174 S3.1 (B-9): the reason behind a disabled transport button, the
  // record one first. It shows whether or not an error is on screen: the
  // last error never hides why a start cannot run.
  const visibleStartBlockedReason =
    !isActiveRecordingState(recording.state) && !startRequestPending && !stopRequestPending
      ? (recordBlockedReason ?? liveStreamBlockedReason)
      : null
  // The window picker never offers Notes, nor the Stream Manager while it is
  // hidden from stream (plan 215 C2).
  const visibleDeviceList = useMemo(
    () =>
      deviceListWithoutProtectedOverlayWindows(
        deviceList,
        notesWindow,
        streamManagerProtectedOverlayWindow(commentsWindow)
      ),
    [deviceList, notesWindow, commentsWindow]
  )
  const selectedCaptureDevice = findDevice(
    visibleDeviceList.devices,
    captureConfig.sources.screenId ?? captureConfig.sources.windowId
  )
  const selectedCamera = findDevice(visibleDeviceList.devices, captureConfig.sources.cameraId)
  const selectedMicrophone = findDevice(
    visibleDeviceList.devices,
    captureConfig.sources.microphoneId
  )
  const meterLevel = Math.round((audioMeter?.level ?? 0) * 100)
  const canSampleAudio = Boolean(wsStatus === 'connected' && selectedMicrophone && !isSessionActive)
  const canSampleAudioRef = useRef(canSampleAudio)
  const sampleAudioMeterRef = useRef(sampleAudioMeter)
  canSampleAudioRef.current = canSampleAudio
  sampleAudioMeterRef.current = sampleAudioMeter

  useEffect(() => {
    const pendingProof = pendingMicrophonePermissionProof
    if (!pendingProof || !client || wsStatus !== 'connected') {
      return
    }

    let cancelled = false
    let retryTimer: number | undefined
    const scheduleRetry = (): boolean => {
      if (cancelled || clientRef.current !== client || pendingProof.retry >= 2) return false
      retryTimer = window.setTimeout(() => {
        setPendingMicrophonePermissionProof((current) =>
          current === pendingProof && current ? { ...current, retry: current.retry + 1 } : current
        )
      }, 250)
      return true
    }
    void (async () => {
      try {
        const { runMicrophonePermissionProof } =
          await import('@/lib/system-permission-orchestration')
        const completed = await runMicrophonePermissionProof({
          client,
          proof: pendingProof,
          isCurrent: () =>
            !cancelled && clientRef.current === client && wsStatusRef.current === 'connected',
          setDeviceList,
          canSampleAudio: () => canSampleAudioRef.current,
          sampleAudioMeter: () => sampleAudioMeterRef.current()
        })
        if (completed && !cancelled) {
          setPendingMicrophonePermissionProof((current) =>
            current === pendingProof ? null : current
          )
        } else {
          scheduleRetry()
        }
      } catch (error) {
        if (!scheduleRetry() && !cancelled && clientRef.current === client) {
          reportError(error)
        }
      }
    })()

    return () => {
      cancelled = true
      if (retryTimer !== undefined) window.clearTimeout(retryTimer)
    }
  }, [
    canSampleAudio,
    client,
    pendingMicrophonePermissionProof,
    reportError,
    setDeviceList,
    wsStatus
  ])

  const handleSystemPermission = useCallback(
    async (pane: SystemPermissionPane): Promise<void> => {
      try {
        const { runSystemPermissionAction } = await import('@/lib/system-permission-orchestration')
        await runSystemPermissionAction({
          pane,
          getAccessContext: () => systemAccessContextRef.current,
          setPendingPane: setPendingPermissionPane,
          onGrantRestart: notePermissionRestart,
          platform: runtimeInfo?.platform,
          refreshMediaAccess,
          getDeviceList: () => deviceListRef.current,
          getAudioMeter: () => audioMeterRef.current,
          openSystemPermissionSettings,
          getClient: () => clientRef.current,
          getWsStatus: () => wsStatusRef.current,
          clearMicrophoneEvidence: () => {
            audioMeterSampleGenerationRef.current += 1
            audioMeterRef.current = null
            setAudioMeterLoading(false)
            setAudioMeter(null)
            setPendingMicrophonePermissionProof(null)
          },
          deferMicrophoneProof: (proof) =>
            setPendingMicrophonePermissionProof({ ...proof, retry: 0 }),
          setDeviceList,
          reportError
        })
      } catch (error) {
        reportError(error)
      }
    },
    [
      notePermissionRestart,
      openSystemPermissionSettings,
      refreshMediaAccess,
      setDeviceList,
      reportError,
      runtimeInfo?.platform
    ]
  )

  // Space lives on the Studio page (plan 174 S0.1, D1): StudioTab owns it, so
  // it never starts or ends a session from another page, a dialog, a slider or
  // a menu. This handler keeps the preview refresh and the scene nudges.
  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (
        event.repeat ||
        event.defaultPrevented ||
        isEditableTargetSafe(event.target) ||
        document.querySelector(
          '[data-videorc-stage-phase="dragging"], [data-videorc-stage-phase="pending"]'
        )
      ) {
        return
      }

      if (event.key.toLowerCase() === 'p') {
        event.preventDefault()
        void refreshPreview()
      }

      if (sceneEditMode && selectedSceneSourceId && !isSessionActive) {
        const large = event.shiftKey
        if (event.key === 'ArrowUp') {
          event.preventDefault()
          void nudgeSceneSource(selectedSceneSourceId, 0, -1, large)
          return
        }
        if (event.key === 'ArrowDown') {
          event.preventDefault()
          void nudgeSceneSource(selectedSceneSourceId, 0, 1, large)
          return
        }
        if (event.key === 'ArrowLeft') {
          event.preventDefault()
          void nudgeSceneSource(selectedSceneSourceId, -1, 0, large)
          return
        }
        if (event.key === 'ArrowRight') {
          event.preventDefault()
          void nudgeSceneSource(selectedSceneSourceId, 1, 0, large)
          return
        }
        if (event.key.toLowerCase() === 'r') {
          event.preventDefault()
          void resetSceneSource(selectedSceneSourceId)
        }
      }
    }

    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
  }, [
    isSessionActive,
    nudgeSceneSource,
    refreshPreview,
    resetSceneSource,
    sceneEditMode,
    selectedSceneSourceId
  ])

  const requestRemoteMicrophoneMute = useCallback(
    (mode: 'mute' | 'unmute' | 'toggle'): Promise<boolean> => {
      const recordingStatus = recordingRef.current
      const sessionActive = isActiveRecordingState(recordingStatus.state)
      const currentAudio = captureConfigRef.current.audio
      const commitRequestedMute = (microphoneMuted: boolean): void => {
        captureConfigRef.current = {
          ...captureConfigRef.current,
          audio: { ...captureConfigRef.current.audio, microphoneMuted }
        }
        setCaptureConfig((current) =>
          current.audio.microphoneMuted === microphoneMuted
            ? current
            : {
                ...current,
                audio: { ...current.audio, microphoneMuted }
              }
        )
      }

      if (roomHoldsTheCamera(cloudStatusRef.current?.room)) {
        const controls = roomControlsRef.current
        if (
          !controls ||
          controls.snapshot.state !== 'connected' ||
          controls.snapshot.identity !== `host:${cloudStatusRef.current?.show?.id}`
        )
          return Promise.resolve(false)
        return controls
          .setMicrophoneMode(mode)
          .then(() => {
            if (roomControlsRef.current !== controls) return false
            commitRequestedMute(controls.snapshot.local.micMuted)
            return true
          })
          .catch((error) => {
            toastUserError(error)
            return false
          })
      }
      if (!sessionActive) {
        const microphoneMuted = mode === 'toggle' ? !currentAudio.microphoneMuted : mode === 'mute'
        commitRequestedMute(microphoneMuted)
        return Promise.resolve(true)
      }

      const sessionId = recordingStatus.sessionId
      if (!sessionId) {
        return Promise.resolve(false)
      }
      const sync = liveAudioProcessingSyncRef.current
      const applied =
        sync?.sessionId === sessionId && sync.authoritative
          ? sync.lastApplied
          : liveAudioProcessingAppliedRef.current?.sessionId === sessionId
            ? liveAudioProcessingAppliedRef.current
            : liveAudioProcessingStartSnapshotRef.current?.sessionId === sessionId
              ? liveAudioProcessingStartSnapshotRef.current
              : null
      if (!applied) {
        return Promise.resolve(false)
      }
      const microphoneMuted = mode === 'toggle' ? !applied.microphoneMuted : mode === 'mute'
      if (
        sync?.sessionId === sessionId &&
        sync.disabled &&
        microphoneMuted !== applied.microphoneMuted
      ) {
        return Promise.resolve(false)
      }

      commitRequestedMute(microphoneMuted)
      if (
        microphoneMuted === applied.microphoneMuted &&
        !(sync?.sessionId === sessionId && sync.queue.hasOutstandingWork)
      ) {
        return Promise.resolve(true)
      }

      const settlement = new Promise<boolean>((resolve) => {
        liveMicrophoneSettlementWaitersRef.current.add({
          sessionId,
          microphoneMuted,
          resolve
        })
      })
      if (sync?.sessionId === sessionId) {
        sync.queue.enqueue({
          sessionId,
          microphoneGainDb: captureConfigRef.current.audio.microphoneGainDb,
          microphoneMuted
        })
      }
      return settlement
    },
    []
  )

  // ── Remote control (issue #143) ──────────────────────────────────────
  // Intents execute through the SAME handlers as the on-screen buttons —
  // no second session-start path, no validation bypass. Every intent is
  // acked so deck keys can show failure reasons. The executors live in
  // lib/studio-actions (plan 209 S5); per intent the Studio hands over its
  // latest render's handlers, state and refs, and studio-context.ts builds
  // the one context a deck key and (S6) an agent's tool call run against.
  const studioActionSource = (): StudioActionSource | null =>
    client && {
      runScreenPrivacy: privacy.runScreenPrivacy,
      client,
      recordingRef,
      outputFacts: outputSessionFacts(
        recordingRef.current,
        cloudStatusRef.current,
        wsStatusRef.current === 'connected',
        roomControlsRef.current?.snapshot
      ),
      stopOutput: (output) => stopSession(output),
      replayStateRef,
      recordBlockedReason,
      liveStreamBlockedReason,
      startRecording,
      startLivestream,
      requestStopSession,
      requestRemoteMicrophoneMute,
      systemAudioStatus,
      systemAudioShown,
      setSystemAudioEnabled,
      requestCameraPresetTransaction,
      switchToSceneWithLayout,
      screens,
      activateScreen,
      clearActiveScreen,
      openNotesWindow,
      openCommentsWindow,
      openPreviewWindow,
      liveChatMessages: liveChatSnapshot.messages,
      commentHighlightIntentRef,
      setCommentHighlightFailure,
      applyCommentHighlight,
      publishCommentHighlightState,
      bannerListRef,
      savedScenes: sceneLibrary.scenes,
      applySavedScene,
      applySavedSceneResult,
      // Plan 209 S10 (D13): the Go Live dialog's own preflight, gate and
      // confirm, for an agent's `go_live` (lib/go-live-headless).
      dialogOpenRef,
      goLiveConfirmationPending,
      startRequestPending,
      openGoLiveConfirmationInFlightRef,
      confirmGoLiveInFlightPromiseRef,
      sessionStartInFlightRef,
      goLiveCaptionOutputReadiness,
      setGoLiveConfirmationPending,
      setSuppressCaptionsForSession,
      runGoLivePreflight,
      revalidateGoLive,
      runGoLiveConfirmation,
      settlePreparedPlatformLifecycle,
      startOnReadyDestinations,
      // Plan 255 D15: the dialog's "Go live anyway?" for an SRT Camera with
      // no signal.
      srtInputRef: srtInputStateRef,
      sceneOnStream: () => storedScene(activeSavedSceneIdRef.current),
      goLiveMainScene: () => goLiveMainSceneRef.current,
      talkShowRoomOpenRef,
      captureConfigRef,
      deviceListRef,
      sourceSwitchReason,
      switchSourceDeviceLive,
      sourceSelectionStateRef,
      setCaptureConfig,
      captionsCommandPending,
      entitlements,
      captionsPlatformUnavailable,
      background: activeSceneBackground,
      applyLiveBackground,
      transformSceneRef,
      overlayLayoutRef,
      platform: runtimeInfo?.platform,
      wsStatusRef,
      layoutSwitchPending,
      savedScenePendingId,
      setOverlayLayout,
      updateBanner,
      applyLayoutPatch,
      setSceneSourceTransform,
      setSceneSourceVisible,
      cohostSettingsRef,
      cohostGate,
      aiConsent,
      setCohostSettings,
      streamMetadataDraft,
      setStreamMetadataDraft,
      setStreamMetadataValidation,
      platformAccounts,
      goLivePartialSetup,
      patchStreamingTarget,
      settings,
      theme: appTheme,
      setTheme: setAppTheme,
      patchVideo,
      setSettings,
      setReplayEnabled,
      virtualCamera,
      sessions,
      deleteSessions,
      refreshSessions,
      refreshNoiseCleanupJobs,
      noteRecordClick
    }

  studioActionSourceRef.current = studioActionSource

  // An effect event: stable identity for the one-time client subscription,
  // latest closure inside.
  const handleRemoteIntent = useEffectEvent(async (payload: unknown) => {
    const source = studioActionSource()
    if (!source) return
    // The envelope is `{intentId, intent: {kind}}`, not `{kind}`.
    const intentKind = remoteIntentKind(payload)
    if (intentKind === 'recordStart' || intentKind === 'streamStart') {
      noteRecordClick('start')
    } else if (intentKind === 'recordStop' || intentKind === 'streamStop') {
      noteRecordClick('stop')
    } else if (intentKind === 'recordToggle') {
      noteRecordClick(sessionOwnsTransport(recordingRef.current) ? 'stop' : 'start')
    }
    try {
      const actions = await import('@/lib/studio-actions')
      await actions.executeRemoteIntent(payload, actions.studioActionContext(source))
    } catch (error) {
      reportError(error)
    }
  })

  // Plan 209 S6: an agent's Studio tool call, through the same context as a
  // deck key. Resolves to the body of its `agent.intent.ack`.
  const handleAgentIntent = useEffectEvent(
    async (intent: AgentIntent, gone: boolean): Promise<AgentIntentOutcome> => {
      const source = gone ? undefined : studioActionSource()
      const actions = await import('@/lib/studio-actions')
      return actions.executeStudioAgentIntent(intent, source)
    }
  )

  // The state projection deck keys render (types in lib/remote-surface.ts).
  // Minimal by design and the ONLY payload remote sockets receive — never
  // widen it with tokens/paths/URLs.
  const activeSessionAppliedAudio =
    liveAudioProcessingApplied?.sessionId === recording.sessionId
      ? liveAudioProcessingApplied
      : null
  const activeSessionStartAudio = liveAudioProcessingStartSnapshotRef.current
  const activeSessionStartMicrophoneMuted =
    activeSessionStartAudio && activeSessionStartAudio.sessionId === recording.sessionId
      ? activeSessionStartAudio.microphoneMuted
      : null
  const outputFacts = outputSessionFacts(
    recording,
    cloudStatus,
    wsStatus === 'connected',
    roomMedia
  )
  const remoteSurfaceMicrophoneMuted =
    outputFacts.owner === 'cloud-room'
      ? (outputFacts.microphoneMuted ??
        roomMedia?.local.micMuted ??
        captureConfig.audio.microphoneMuted)
      : isActiveRecordingState(recording.state)
        ? activeSessionAppliedAudio
          ? activeSessionAppliedAudio.microphoneMuted
          : (activeSessionStartMicrophoneMuted ??
            remoteSurfaceValuesRef.current?.[4] ??
            captureConfig.audio.microphoneMuted)
        : captureConfig.audio.microphoneMuted
  const remoteOutputs =
    outputFacts.owner === 'cloud-room'
      ? { record: outputFacts.recording, stream: outputFacts.live }
      : remoteOutputIntent({
          sessionActive: isSessionActive,
          startIntent: activeStartIntent,
          status: recording,
          config: captureConfig,
          previous: remoteOutputsRef.current
        })
  useEffect(() => {
    remoteOutputsRef.current = isSessionActive
      ? { record: remoteOutputs.record, stream: remoteOutputs.stream }
      : null
  }, [isSessionActive, remoteOutputs.record, remoteOutputs.stream])
  const remoteSurfaceValues: RemoteSurfaceValues = [
    outputFacts.owner === 'cloud-room'
      ? outputFacts.live
        ? 'streaming'
        : outputFacts.recording
          ? 'recording'
          : 'idle'
      : recording.state,
    isSessionActive,
    remoteOutputs.record,
    remoteOutputs.stream,
    remoteSurfaceMicrophoneMuted,
    captureConfig.layout.layoutPreset,
    activeScreen?.id ?? null,
    notesWindow.open,
    commentsWindow.open,
    previewWindow.open,
    [...HORIZONTAL_LAYOUT_PRESETS, ...VERTICAL_LAYOUT_PRESETS],
    screens.map((screen) => ({ id: screen.id, name: screen.name })),
    systemAudioStatus,
    systemAudioShown,
    bannerList ?? NO_BANNERS,
    sceneLibrary.scenes,
    activeSavedSceneId,
    privacy.screenPrivacy.hidden,
    cohostSettings?.enabled === true,
    commentsWindow,
    {
      owner: outputFacts.owner,
      freshness: outputFacts.freshness,
      roomOpen: outputFacts.roomOpen,
      microphoneConfirmed:
        outputFacts.owner === 'cloud-room'
          ? outputFacts.microphoneMuted !== null
          : wsStatus === 'connected',
      cameraOff: outputFacts.cameraOff
    }
  ]
  // Latest-value hand-off (same render-body pattern as the ref mirrors
  // above): the publisher dedupes, debounces past the commit, republishes on
  // reconnect, and retries failures on its own timeline — no effect.
  remoteSurfaceValuesRef.current = remoteSurfaceValues
  remoteSurfacePublisherRef.current?.syncValues(remoteSurfaceValues)

  // Plan 209 S6: the agents' projection (lib/agent-surface.ts), handed over
  // the same way. Only references here: the publisher builds the allowlisted
  // surface after the commit, and only while Agents is on.
  const agentSurfaceInput: AgentSurfaceInput = {
    recordBlockedReason,
    liveStreamBlockedReason,
    layoutPreset: captureConfig.layout.layoutPreset,
    layoutPresets: remoteSurfaceValues[10],
    activeSavedSceneId,
    savedSceneModified,
    savedScenes: sceneLibrary.scenes,
    globalShortcuts: settings.globalShortcuts,
    platform: runtimeInfo?.platform,
    roomMedia:
      outputFacts.owner === 'cloud-room' && outputFacts.showId
        ? {
            showId: outputFacts.showId,
            confirmed: outputFacts.microphoneMuted !== null,
            microphoneMuted: outputFacts.microphoneMuted,
            cameraOff: outputFacts.cameraOff,
            microphoneAvailable: outputFacts.capabilities.microphone
          }
        : undefined,
    microphoneMuted: remoteSurfaceMicrophoneMuted,
    microphoneConfirmed:
      outputFacts.owner === 'cloud-room' ? outputFacts.microphoneMuted !== null : undefined,
    microphoneSyncOffsetMs: captureConfig.audio.microphoneSyncOffsetMs,
    microphoneSyncOffsetUserSet: captureConfig.audio.microphoneSyncOffsetUserSet === true,
    sources: captureConfig.sources,
    devices: deviceList.devices,
    systemAudioStatus,
    systemAudioShown,
    activeTakeoverId: activeScreen?.id ?? null,
    takeovers: screens,
    background: activeSceneBackground,
    captionsEnabled: captureConfig.captions.enabled,
    captionsStatus,
    cohostSettings,
    cohostState,
    streaming: captureConfig.streaming,
    streamMetadataDraft,
    windows: {
      notes: notesWindow.open,
      streamManager: commentsWindow.open,
      preview: previewWindow.open
    },
    cloudAiConsent: aiConsent,
    // Plan 209 S19: Buddy's planner reads it too while Buddy may act.
    buddyCanAct: cohostGate.allowed
  }
  agentSurfaceInputRef.current = agentSurfaceInput
  agentLinkRef.current?.sync(agentSurfaceInput)

  const remoteControlRequest = useCallback(
    async (method: string): Promise<RemoteControlStatus | null> => {
      if (!client) {
        return null
      }
      try {
        const status = await client.request<RemoteControlStatus>(method)
        // The backend also pushes remote.control.status; folding the response
        // in just makes the Settings switch update without waiting on it.
        setRemoteControlStatus(status)
        return status
      } catch (error) {
        reportError(error)
        return null
      }
    },
    [client, reportError]
  )
  const remoteLanRequest = useCallback(
    async (method: string, params?: unknown): Promise<RemoteLanStatus | null> => {
      if (!client) return null
      try {
        const status = await client.request<RemoteLanStatus>(method, params)
        setRemoteLanStatus(status)
        return status
      } catch (error) {
        reportError(error)
        return null
      }
    },
    [client, reportError]
  )
  const beginRemoteLanPairing = useCallback(
    async (address?: string): Promise<RemoteLanPairing | null> => {
      if (!client) return null
      try {
        return await client.request<RemoteLanPairing>(
          'remote.lan.pairing.begin',
          address ? { address } : {}
        )
      } catch (error) {
        reportError(error, { action: 'start', object: 'phone pairing' })
        return null
      }
    },
    [client, reportError]
  )
  const remoteControl = useMemo(
    () => ({
      status: remoteControlStatus,
      enable: () => remoteControlRequest('remote.control.enable'),
      disable: () => remoteControlRequest('remote.control.disable'),
      regenerate: () => remoteControlRequest('remote.control.regenerate'),
      phone: {
        status: remoteLanStatus,
        enable: () => remoteLanRequest('remote.lan.enable'),
        disable: () => remoteLanRequest('remote.lan.disable'),
        beginPairing: beginRemoteLanPairing,
        cancelPairing: () => remoteLanRequest('remote.lan.pairing.cancel'),
        revokeDevice: (id: string) => remoteLanRequest('remote.lan.devices.revoke', { id }),
        renameDevice: (id: string, name: string) =>
          remoteLanRequest('remote.lan.devices.rename', { id, name })
      }
    }),
    [
      beginRemoteLanPairing,
      remoteControlRequest,
      remoteControlStatus,
      remoteLanRequest,
      remoteLanStatus
    ]
  )

  // OS-global shortcuts (RC0): registration follows Settings via the
  // render-synced registrar (dedupes by value — only real changes cross the
  // IPC boundary); triggers run the same handlers as the buttons and the
  // remote intents, subscribed once in the client-setup effect.
  useEffect(() => {
    let disposed = false
    let registrar: GlobalShortcutsRegistrar | null = null
    void import('@/lib/global-shortcuts')
      .then(({ GlobalShortcutsRegistrar }) => {
        if (disposed) return
        registrar = new GlobalShortcutsRegistrar()
        globalShortcutsRegistrarRef.current = registrar
        registrar.sync(settingsRef.current.globalShortcuts ?? {})
      })
      .catch((error: unknown) => {
        if (!disposed) reportUnasked(error, { action: 'turn on', object: 'global shortcuts' })
      })
    return () => {
      disposed = true
      registrar?.dispose()
      if (globalShortcutsRegistrarRef.current === registrar) {
        globalShortcutsRegistrarRef.current = null
      }
    }
  }, [reportUnasked])
  globalShortcutsRegistrarRef.current?.sync(settings.globalShortcuts ?? {})
  const handleGlobalShortcut = useEffectEvent((action: GlobalShortcutAction) => {
    // Plan 203 S5: no global key records, goes live or switches a scene while
    // first-run setup is open.
    if (firstRunSetupOpen) return
    const context: GlobalShortcutContext = {
      toggleScreenHidden: privacy.toggleScreenHidden,
      scenes: sceneLibrary.scenes,
      switchScene: (sceneAction) => {
        const next = sceneAction.startsWith('scene:')
          ? sceneAction
          : nextEligibleScene({
              current:
                sceneShortcutRequestedRef.current ?? `scene:${activeSavedSceneIdRef.current}`,
              direction: sceneAction === 'layout-previous' ? -1 : 1,
              scenes: sceneLibrary.scenes,
              // Plan 231 D4: judged on every leg that is on, as a switch is.
              unavailableSceneIds: sceneLibrary.scenes
                .filter((scene) => {
                  const own = storedScene(scene.id)
                  const layouts = own
                    ? sceneLegLayouts(
                        own,
                        scene.visual.layout,
                        simulcastArmed(captureConfigRef.current)
                      )
                    : [scene.visual.layout]
                  return layouts.some(
                    (layout) =>
                      sceneSourceProblems(
                        { ...scene.visual, layout },
                        deviceListRef.current.devices
                      ).length > 0
                  )
                })
                .map((scene) => scene.id),
              appStates: savedSceneAppStates
            })
        if (!next) {
          toast.info('No other scene to switch to', { id: 'layout-shortcut-empty' })
          return
        }
        sceneShortcutRequestedRef.current = next
        if (layoutShortcutTimerRef.current) clearTimeout(layoutShortcutTimerRef.current)
        // Coalesce repeat bursts across the entire scene list.
        layoutShortcutTimerRef.current = setTimeout(() => {
          layoutShortcutTimerRef.current = null
          const apply = applySavedSceneResult(next.slice(6)).then((result) => {
            if (!result.ok && !result.superseded)
              toast.info(result.message ?? "That scene couldn't be applied", {
                id: 'scene-shortcut-refused'
              })
            return result.ok
          })
          void apply.then(() => {
            if (sceneShortcutRequestedRef.current === next) sceneShortcutRequestedRef.current = null
          })
        }, 70)
      },
      sessionActive:
        outputFacts.owner === 'cloud-room'
          ? outputFacts.recording || outputFacts.live
          : sessionOwnsTransport(recordingRef.current),
      recordingActive: outputFacts.owner === 'cloud-room' ? outputFacts.recording : undefined,
      liveActive: outputFacts.owner === 'cloud-room' ? outputFacts.live : undefined,
      stopRecording:
        outputFacts.owner === 'cloud-room' ? () => stopSession('recording') : undefined,
      startRecording,
      startLivestream,
      // A global hotkey may fire with Videorc in the background: while live it
      // arms, and a second press within the window ends the livestream (D2).
      stopSession: () => requestStopSession('global-hotkey'),
      toggleMicrophoneMute: () => {
        void requestRemoteMicrophoneMute('toggle')
      },
      markClip: (seconds) => {
        void markClip(seconds)
      },
      systemAudio: [systemAudioStatus, systemAudioShown],
      setSystemAudioEnabled
    }
    // Keep a walk synchronous: a canvas edit in the same turn cancels its timer.
    if (action === 'layout-next' || action === 'layout-previous')
      return context.switchScene?.(action)
    void import('@/lib/global-shortcuts')
      .then(({ executeGlobalShortcut }) => executeGlobalShortcut(action, context))
      .catch(reportError)
  })

  // Plan 215 A5 (D7): chat or Buddy waits on the Videorc sign-in. One
  // boolean, so the shell re-renders when it flips and never per message.
  const accountNeedsSignIn = useMemo(
    () =>
      account?.status !== 'signed-in' &&
      (liveChatSnapshot.providers.some((provider) => provider.read === 'needs-videorc-sign-in') ||
        cohostState?.reason === 'signed-out' ||
        cohostState?.reason === 'session-expired'),
    [account?.status, cohostState?.reason, liveChatSnapshot.providers]
  )
  const shellValue = useMemo<StudioShellContextValue>(
    () => ({
      wsStatus,
      backendConnected: Boolean(connection && wsStatus === 'connected'),
      recordingState: recording.state,
      runtimeInfo,
      entitlementTier: entitlements?.tier ?? null,
      accountNeedsSignIn,
      entitlementPlan: entitlements?.plan ?? null,
      previewWindowOpen: previewWindow.open,
      togglePreviewWindow,
      notesWindowOpen: notesWindow.open,
      openNotesWindow,
      closeNotesWindow,
      commentsWindowOpen: commentsWindow.open,
      openCommentsWindow,
      closeCommentsWindow,
      toggleCommentsWindow,
      toggleCaptionsWindow,
      // The question belongs to one session: a session that ended, or a later
      // one, never shows a stale answer sheet. In a talk show the session is
      // the room's (plan 224 C-G6), as `requestStopSession` asked it: the
      // local recording is idle there, and reading it hid End livestream's
      // question, so the click ended nothing (0.28.1).
      stopConfirmation:
        stopConfirmation !== null &&
        stopConfirmation.sessionId === ((talkShowSession ?? recording).sessionId ?? null) &&
        isActiveRecordingState((talkShowSession ?? recording).state)
          ? stopConfirmation
          : null,
      confirmStopSession,
      handOffStopSession,
      cancelStopSession,
      firstRunSetupOpen,
      setFirstRunSetupOpen
    }),
    [
      accountNeedsSignIn,
      cancelStopSession,
      firstRunSetupOpen,
      setFirstRunSetupOpen,
      closeCommentsWindow,
      closeNotesWindow,
      commentsWindow.open,
      confirmStopSession,
      connection,
      entitlements?.plan,
      entitlements?.tier,
      handOffStopSession,
      notesWindow.open,
      openCommentsWindow,
      openNotesWindow,
      previewWindow.open,
      recording.sessionId,
      recording.state,
      runtimeInfo,
      stopConfirmation,
      talkShowSession,
      toggleCommentsWindow,
      toggleCaptionsWindow,
      togglePreviewWindow,
      wsStatus
    ]
  )

  const diagnosticsValue = useMemo<StudioDiagnosticsContextValue>(
    () => ({
      captureRecoveryStatus,
      captureRecoveryRetryPending,
      diagnosticStats,
      healthEvents,
      logs,
      previewSurfaceStatus,
      recentStreamDrops: recentDrops,
      recordLatency,
      retryCaptureRecovery,
      streamHealth,
      watchdogAlerts,
      watchdogAct,
      client
    }),
    [
      captureRecoveryRetryPending,
      captureRecoveryStatus,
      diagnosticStats,
      healthEvents,
      logs,
      previewSurfaceStatus,
      recentDrops,
      recordLatency,
      retryCaptureRecovery,
      streamHealth,
      watchdogAlerts,
      watchdogAct,
      client
    ]
  )
  const chatNewCount = useChatNewCount(
    liveChatSnapshot,
    commentsWindow.open && commentsWindow.visible
  )
  const chatValue = useMemo<StudioChatContextValue>(
    () => ({ chatNewCount, cohostState, liveChatSnapshot }),
    [chatNewCount, cohostState, liveChatSnapshot]
  )
  const audioValue = useMemo<StudioAudioContextValue>(
    () => ({ audioMeter, audioMeterLoading, meterLevel }),
    [audioMeter, audioMeterLoading, meterLevel]
  )
  const captionsValue = useMemo<StudioCaptionsContextValue>(
    () => ({ captionLines }),
    [captionLines]
  )
  const bannersValue = useMemo<StudioBannersContextValue>(() => {
    const banners = bannerList ?? NO_BANNERS
    return {
      banners,
      bannersLoaded: bannerList !== null,
      bannersOffline: wsStatus !== 'connected',
      bannerImportPhase,
      bannerImportKind,
      htmlOverlayStatuses,
      // A deleted banner is never the selected one.
      selectedBannerId: banners.some((banner) => banner.id === selectedBannerId)
        ? selectedBannerId
        : null,
      selectBanner: setSelectedBannerId,
      importBanner,
      updateBanner,
      reorderBanners,
      deleteBanner,
      showBanner,
      hideBanner,
      toggleBanner
    }
  }, [
    bannerImportKind,
    bannerImportPhase,
    bannerList,
    deleteBanner,
    hideBanner,
    htmlOverlayStatuses,
    importBanner,
    reorderBanners,
    selectedBannerId,
    showBanner,
    toggleBanner,
    updateBanner,
    wsStatus
  ])
  const recordingStateValue = useMemo<StudioRecordingStateContextValue>(
    () => ({
      // Plan 224 C-G6: the room's recording or on-air state, when it has one.
      recording: talkShowSession
        ? {
            state: talkShowSession.state,
            sessionId: talkShowSession.sessionId,
            streamUrl: talkShowSession.streamUrl,
            startedAt: talkShowSession.startedAt
          }
        : {
            state: recording.state,
            sessionId: recording.sessionId,
            streamUrl: recording.streamUrl,
            startedAt: recording.startedAt,
            // Plan 181: the shell keeps Record and Go Live on a buffer-only session.
            ...(recording.replayOnly ? { replayOnly: true } : {})
          }
    }),
    [
      recording.replayOnly,
      recording.sessionId,
      recording.startedAt,
      recording.state,
      recording.streamUrl,
      talkShowSession
    ]
  )
  const recordingValue = useMemo<StudioRecordingContextValue>(
    () => ({ recording: talkShowSession ? { ...recording, ...talkShowSession } : recording }),
    [recording, talkShowSession]
  )
  const previewValue = useMemo<StudioPreviewContextValue>(
    () => ({
      previewLiveStatus,
      previewCameraStatus,
      previewCameraLowFrameRate,
      previewScreenStatus
    }),
    [previewCameraLowFrameRate, previewCameraStatus, previewLiveStatus, previewScreenStatus]
  )

  // Development smoke harness: delegates to the same public actions as the UI.
  // No parallel apply implementation or production exposure. Plan 231 S7
  // took saving the look on stream as a new scene out of the app (Add scene…
  // and Duplicate make scenes now); `save` and `canSave` keep that behaviour
  // here only, for the smokes and tests that build their scenes with it
  // (S11 moves the smokes to Add scene…). None of it ships.
  useEffect(() => {
    if (!import.meta.env.DEV) return
    const smokeWindow = window as Window & { __videorcSmokeScenePresets?: unknown }
    // The look on stream is settled: nothing is changing it.
    const canSave =
      !sceneLibrary.readOnly &&
      !visualTransactionPending &&
      layoutSwitchPending === null &&
      savedScenePendingId === null &&
      sourceDeviceSwitchPending === null &&
      !sceneGesturePending &&
      !sceneTransformPending &&
      !sceneVisibilityPending &&
      wsStatus === 'connected' &&
      scene !== null &&
      sameSceneVisual(workingVisual, confirmedVisualRef.current)
    /** The look on stream as a new scene at the end (or into `updateId`), put on stream. */
    const save = (name: string, updateId?: string): boolean => {
      if (!canSave || layoutIntentAwaitingProofRef.current !== null) return false
      const error = sceneNameError(name, storedScenes(), updateId)
      if (error) {
        toast.error(error)
        return false
      }
      const previous = storedScene(updateId)
      const now = new Date().toISOString()
      const audio = normalizeSceneAudio(workingAudio)
      const saved = sceneFromSaved(
        {
          id: previous?.id ?? crypto.randomUUID(),
          name: name.trim(),
          createdAt: previous?.createdAt ?? now,
          updatedAt: now,
          visual: normalizeSceneVisual(workingVisual),
          ...(audio ? { audio } : {})
        },
        previous ?? storedScene(activeSavedSceneIdRef.current) ?? storedScenes()[0]!
      )
      if (!(previous ? editScene(saved) : insertScenes([saved]))) return false
      activeSavedSceneIdRef.current = saved.id
      setWorkingOrigin('saved')
      setActiveSavedSceneId(saved.id)
      persistWorkingVisual(
        captureConfigRef.current.layout,
        captureConfigRef.current.sources,
        workingBackgroundRef.current,
        saved.id
      )
      return true
    }
    smokeWindow.__videorcSmokeScenePresets = {
      markerConsent: (consent: boolean) => value.setAiConsent(consent),
      state: () => ({
        canSave,
        scenes: value.savedScenes,
        activeId: value.activeSavedSceneId,
        pendingId: value.savedScenePendingId,
        pendingLayout: pendingLayoutEvidence(value.layoutSwitchPending),
        modified: value.savedSceneModified,
        visual: workingVisual,
        diagnostics: {
          wsStatus,
          // The first recording.status has landed: source picks are no longer
          // refused with "Checking the current session…".
          sourceStatusKnown,
          sceneShortcutRequested: sceneShortcutRequestedRef.current,
          sceneShortcutQueued: layoutShortcutTimerRef.current !== null,
          sceneResolveGeneration: savedSceneResolveGenerationRef.current,
          layoutIntentId: layoutIntentIdRef.current,
          layoutIntentAwaitingProof: layoutIntentAwaitingProofRef.current,
          confirmedSceneRevision: nativePreviewCommittedSceneRef.current?.sceneRevision ?? null,
          backendSceneRevision:
            nativePreviewCompositorLatestStatusRef.current?.sceneRevision ?? null,
          selectedDeviceAvailability: {
            camera:
              deviceList.devices.find((device) => device.id === captureConfig.sources.cameraId)
                ?.status ?? null,
            screen:
              deviceList.devices.find((device) => device.id === captureConfig.sources.screenId)
                ?.status ?? null,
            window:
              deviceList.devices.find((device) => device.id === captureConfig.sources.windowId)
                ?.status ?? null
          },
          hasScene: scene !== null,
          visualTransactionPending,
          sourceDeviceSwitchPending,
          sourceSelectionState,
          sourceSwitchReasons: {
            capture: sourceSwitchReason('capture'),
            camera: sourceSwitchReason('camera'),
            microphone: sourceSwitchReason('microphone')
          },
          allowCaptureNone,
          sceneGesturePending,
          sceneTransformPending,
          confirmedVisual: confirmedVisualRef.current
        },
        recording: recording.state,
        backgroundSlots: backgroundRegistry.slots.map(({ id, assetId }) => ({ id, assetId }))
      }),
      save,
      pickCameraOff: () =>
        value.switchSourceDeviceLive(
          'camera',
          buildCameraSources(
            captureConfigRef.current.sources,
            deviceListRef.current.devices,
            undefined
          )
        ),
      pickScreen: async (sourceId: string) => {
        const devices = deviceListRef.current.devices
        if (
          !devices.some(
            (device) =>
              device.id === sourceId &&
              device.status === 'available' &&
              (device.kind === 'screen' || device.kind === 'window')
          )
        )
          throw new Error('The requested smoke screen is unavailable.')
        await value.switchSourceDeviceLive(
          'capture',
          buildCaptureSources(captureConfigRef.current.sources, devices, sourceId)
        )
      },
      add: value.sceneLibraryActions.add,
      edit: value.sceneLibraryActions.edit,
      // The command server uses the OS shortcut handler, including slot resolution.
      shortcut: (action: GlobalShortcutAction) => handleGlobalShortcut(action),
      apply: value.applySavedScene,
      remove: value.deleteSavedScene,
      retrySourceStatus,
      // DEV fixture catalog only; these IDs are never native capture devices.
      roomFixtureDevices: () => {
        if (roomHoldsTheCamera(cloudStatusRef.current?.room))
          throw new Error('Seed fixtures before opening the room.')
        const fixtures: Device[] = [
          { id: 'parity-camera', name: 'Parity camera', kind: 'camera', status: 'available' },
          {
            id: roomNativeMicrophoneEnabled()
              ? 'microphone:coreaudio:4294967295'
              : 'parity-microphone',
            name: 'Parity microphone',
            kind: 'microphone',
            status: 'available'
          }
        ]
        if (roomNativeMicrophoneEnabled())
          fixtures.push({
            id: 'microphone:coreaudio:4294967294',
            name: 'Alternate parity microphone',
            kind: 'microphone',
            status: 'available'
          })
        // Seeded once, kept across every later device list (a camera lend
        // or display change re-lists devices mid-case).
        seedRoomFixtureDevices(fixtures)
        setDeviceList(deviceListRef.current)
        return fixtures
      },
      roomNativeMicrophone: (enabled?: boolean) => {
        if (enabled !== undefined) setRoomNativeMicrophoneEnabled(enabled)
        return {
          ...roomMicrophoneState.getSnapshot(),
          owners: [...roomMicrophoneResources(), ...roomPcmTestResources().owners]
        }
      },
      roomMicrophoneDisconnect: (mode?: 'disconnect' | 'starve' | 'resume') =>
        roomControlsRef.current?.disconnectMicrophoneFixture(mode),
      roomMicrophoneSelect: (id: string | null, name: string | null) => {
        refuseRealSmokeSources({ microphoneId: id, microphoneName: name })
        return switchSourceDeviceLive('microphone', {
          ...captureConfigRef.current.sources,
          microphoneId: id ?? undefined,
          microphoneName: name ?? undefined
        })
      },
      roomPcmTest: (enabled?: boolean) => {
        if (enabled !== undefined) setRoomPcmTestEnabled(enabled)
        return roomPcmTestResources()
      },
      roomFrameTest: (enabled?: boolean) => {
        if (enabled !== undefined) setRoomFrameTestEnabled(enabled)
        return roomFrameTestResources()
      },
      roomFrameEncodeObserver: (enabled?: boolean) => {
        if (enabled !== undefined) setRoomFrameEncodeObserver(enabled)
        return roomFrameEncodeObserverEnabled()
      },
      roomFrameResetSurface: () => resetRoomFrameSurfaces(),
      // S13b harness: the room camera off/on through the same control the UI uses.
      roomCameraOff: async (off: boolean) => {
        await roomControlsRef.current?.setCameraOff(off)
        return roomControlsRef.current?.snapshot.local.cameraOff ?? null
      },
      roomFrameReplace: async () => {
        const controls = roomControlsRef.current
        if (!controls) return false
        await controls.setCameraOff(true)
        await controls.setCameraOff(false)
        return true
      },
      roomCameraSenderStats: () => roomControlsRef.current?.cameraSenderStats() ?? null,
      // S13a harness: the authority bound from the SFU's publish answer.
      roomFrameAuthority: () => roomControlsRef.current?.snapshot.local.cameraFrame ?? null,
      roomHighlight: async (milestone = false) => {
        const message = liveChatSnapshotRef.current.messages.find(
          (m) => m.eventType === 'message' && !m.isDeleted
        )
        if (!message) throw new Error('No eligible fixture message')
        const state = await applyCommentHighlight(
          message,
          message.sessionId,
          ++commentHighlightIntentRef.current,
          {
            alwaysSet: true,
            ...(milestone
              ? {
                  milestone: {
                    messageId: message.id,
                    name: message.authorName,
                    platform: message.platform,
                    label: '10th stream'
                  }
                }
              : {})
          }
        )
        if (state) publishCommentHighlightState(state)
        return state
      },
      roomGraphics: (enabled?: boolean) => {
        if (enabled !== undefined) roomControlsRef.current?.setGraphicsEnabled(enabled)
        return roomControlsRef.current?.snapshot.graphics ?? null
      },
      roomAvatar: (enabled?: boolean) => {
        if (enabled !== undefined) roomControlsRef.current?.setAvatarEnabled(enabled)
        return roomControlsRef.current?.snapshot.avatar ?? null
      },
      roomAvatarMotion: () => roomControlsRef.current?.avatarMotionProbe?.() ?? null,
      roomAvatarGuests: (enabled?: boolean) => {
        if (enabled !== undefined) roomControlsRef.current?.setAvatarGuests(enabled)
        return roomControlsRef.current?.snapshot.avatar?.guests ?? null
      },
      // Plan 249 S12 acquisition: the per-room opt-in, the scene status, and
      // a preset by the same route as the gallery and hotkeys.
      roomScenes: (enabled?: boolean) => {
        if (enabled !== undefined) setRoomScenesEnabled(enabled)
        return { enabled: roomScenesOn(), status: roomControlsRef.current?.snapshot.scene ?? null }
      },
      roomScenePreset: (layoutPreset: LayoutPreset) =>
        requestCameraPresetTransactionRef.current({ layoutPreset }),
      roomSceneContent: () => roomControlsRef.current?.sceneContent ?? null,
      // Plan 249 S14: the capturer source the room shares, and a Follow switch.
      roomScreenSource: () => roomControlsRef.current?.screenSourceId ?? null,
      roomScreenWanted: () => roomScreenWantedRef.current,
      roomFollowApply: (id: string, preferWindowId?: string) =>
        applySavedSceneResultRef.current(id, undefined, { preferWindowId, origin: 'follow' }),
      // A whole saved scene (freeform boxes, guest roles) into the library,
      // then applied by id like a click; clear returns the room layouts.
      // Plan 231: stored as a v2 scene at the end, its other orientation's
      // layout taken from the scene on stream (D6).
      roomSceneSave: (scene: SavedScene) => {
        const template = storedScene(activeSavedSceneIdRef.current)
        return template ? value.sceneLibraryActions.add([sceneFromSaved(scene, template)]) : false
      },
      roomSceneClear: () => roomControlsRef.current?.commitScene(null),
      // The Scene editor's own actions (a Freeform drag, Show/Hide) and the
      // ⋯ → Guests in the room… save, while a scene is on the room program.
      roomSceneDrag: (sourceId: string, patch: SceneTransformPatch) =>
        value.setSceneSourceTransform(sourceId, patch),
      roomSceneVisible: (sourceId: string, visible: boolean) =>
        value.setSceneSourceVisible(sourceId, visible),
      roomSceneGuests: async (sceneId: string, placement: 'beside' | 'below' | 'over') => {
        const { sceneWithGuestRoles } = await import('@/lib/scene-guest-roles')
        const saved = value.savedScenes.find((entry) => entry.id === sceneId)
        return saved
          ? value.sceneLibraryActions.replace(
              sceneWithGuestRoles(saved, placement, new Date().toISOString())
            )
          : false
      },
      roomSceneAnimate: (on: boolean) =>
        setSettings((current) => ({ ...current, animateSceneChanges: on })),
      roomAudioRouting: (patch?: {
        system?: Parameters<typeof roomAudioRouting.system>[0]
        program?: Parameters<typeof roomAudioRouting.program>[0]
      }) => {
        if (patch?.system) roomAudioRouting.system(patch.system)
        if (patch?.program) roomAudioRouting.program(patch.program)
        return {
          ...roomAudioRouting.getSnapshot(),
          resources: roomSystemResources(),
          observations: takeRoomSystemObservations()
        }
      },
      roomSounds: (enabled?: boolean) => {
        if (enabled !== undefined) soundboard.setRoomAuxEnabled(enabled)
        return soundboard.getSnapshot().roomAux ?? null
      },
      roomPrivacyPixels: () => roomControlsRef.current?.screenPrivacyPixels() ?? null,
      roomPrivacy: () => roomControlsRef.current?.snapshot.screenPrivacy ?? null,
      roomScreenShare: () => roomControlsRef.current?.startScreenShare(),
      roomScreenStop: () => roomControlsRef.current?.stopScreenShare(),
      screenPrivacyCommand: privacy.runScreenPrivacy,
      roomScreenTrack: () => roomControlsRef.current?.snapshot.local.screen ?? null,
      outputFacts: () =>
        outputSessionFacts(
          recordingRef.current,
          cloudStatusRef.current,
          wsStatusRef.current === 'connected',
          roomControlsRef.current?.snapshot
        ),
      microphone: value.requestRemoteMicrophoneMute,
      camera: (cameraId: string | null) => {
        refuseRealSmokeSources({ cameraId })
        return switchSourceDeviceLive('camera', {
          ...captureConfigRef.current.sources,
          cameraId: cameraId ?? undefined,
          cameraOff: !cameraId
        })
      },
      background: value.applyBackgroundSlot,
      backgroundStyle: value.applyWorkingBackgroundStyle,
      removeBackground: (id: string) =>
        setBackgroundRegistry((current) => removeSlotAsset(current, id)),
      layout: value.applyCameraPreset,
      configure: (patch: Partial<CaptureConfig>) => {
        refuseRealSmokeSources(patch.sources as Record<string, unknown> | undefined)
        value.setCaptureConfig((current) => ({ ...current, ...patch }))
      },
      start: value.startSession,
      stop: value.stopSession,
      // Plan 212 S1: "Check this computer" the way the Output panel runs it
      // (Clips stopped first, re-armed after), so a smoke can read the
      // Preview while a real check runs. Errors reach the smoke.
      checkComputer: requestPerformanceCheck,
      confirmGoLive: value.confirmGoLive,
      cancelGoLive: value.cancelGoLiveConfirmation,
      setSettings: value.setSettings,
      patchTarget: value.patchStreamingTarget,
      streamingState: () => ({
        canStart: value.canStart,
        startBlockedReason: value.startBlockedReason,
        lastError: value.lastError,
        confirmationOpen: value.goLiveConfirmationOpen,
        pending: value.goLiveConfirmationPending,
        captureConfig: value.captureConfig,
        recording: recording,
        preflight: value.goLivePreflight
      })
    }
    return () => {
      delete smokeWindow.__videorcSmokeScenePresets
    }
  })

  const value = useMemo<StudioCoreContextValue>(
    () => ({
      ...privacy,
      roomScreenPrivacy: roomMedia?.screenPrivacy ?? backendScreenPrivacy(backendRoomMedia),
      connection,
      wsStatus,
      health,
      entitlements,
      noiseCleanupJobs,
      cleanCutJobs,
      account,
      aiCapabilities,
      aiQuota,
      aiReadinessError,
      aiReadinessLoading,
      signOutAccount,
      deviceList: visibleDeviceList,
      streamTargets,
      streamOutputTopologyPreflight,
      refreshStreamOutputTopology,
      streamSharedEncodeFallbackVideo,
      sessions,
      sessionsNextCursor,
      sessionsLoadingMore,
      sessionDetails,
      sessionDetailsLoading,
      sessionDetailError,
      screens,
      screensLoaded,
      activeScreen,
      platformAccounts,
      platformAccountValidations,
      oauthProviderCredentials,
      youtubeChannels,
      youtubeChannelsLoading,
      twitchCategories,
      twitchCategorySearchPending,
      kickCategories,
      kickCategorySearchPending,
      xLiveCategories,
      xLiveCategoriesStatus,
      xNativeCapability,
      xNativeCapabilityLoading,
      youtubeQuota,
      captionsStatus,
      captionsCommandPending,
      startCaptions,
      stopCaptions,
      captionsWindow,
      openCaptionsWindow,
      closeCaptionsWindow,
      toggleCaptionsWindow,
      commentsWindow,
      openCommentsWindow,
      closeCommentsWindow,
      toggleCommentsWindow,
      setCommentsWindowAlwaysOnTop,
      setCommentsWindowHiddenFromStream,
      openSessionCommentsWindow,
      highlightedCommentId,
      commentHighlightState,
      commentHighlightApplyingId,
      commentHighlightFailure,
      toggleCommentHighlight,
      cohostSettings,
      overlayLayout,
      setOverlayLayout,
      reportError,
      cohostGate,
      cohostActionPending,
      patchCohostSettings,
      setBuddyLive,
      buddyConsentRequested,
      answerBuddyConsent,
      markCohostQuestionAnswered,
      streamMetadataDraft,
      streamMetadataValidation,
      goLivePreflight,
      goLiveConfirmationOpen,
      goLiveConfirmationPending,
      goLivePartialSetup,
      goLiveCaptionsReadiness,
      continueGoLiveWithoutCaptions,
      goLiveExcludedTargetIds,
      goLiveMainScene,
      talkShowRoomOpen,
      goLivePhase,
      recheckGoLive,
      previewUrl,
      previewLoading,
      nativePreviewSurfaceEnabled,
      previewWindow,
      openPreviewWindow,
      closePreviewWindow,
      togglePreviewWindow,
      setPreviewWindowAlwaysOnTop,
      setPreviewWindowMode,
      notesWindow,
      openNotesWindow,
      closeNotesWindow,
      setNotesWindowAlwaysOnTop,
      scene,
      sourcePictureSizes,
      sceneEditMode,
      selectedSceneSourceId,
      setSceneEditMode,
      setSelectedSceneSourceId,
      mediaAccess,
      systemAccessContext,
      aiConsent,
      setAiConsent,
      startRequestPending,
      stopRequestPending,
      screenImportPending,
      screenImportPhase,
      pendingScreenImports,
      streamMetadataSavePending,
      supportBundleExportPending,
      remoteControl,
      settings,
      setSettings,
      captureConfig,
      setCaptureConfig,
      requestRemoteMicrophoneMute,
      patchLayout,
      applyLayoutPatch,
      applyCameraLook,
      applyCameraBackground,
      undoLayoutPatch,
      patchVideo,
      applyVideoPreset,
      performanceCheck,
      encoderPreference,
      setEncoderPreference,
      requestCameraLowLight,
      performanceCheckProgress,
      runPerformanceCheck,
      patchStreamingTarget,
      resolveGoLiveBlocker,
      saveManualStreamKey,
      restorePreviousStreamKey,
      patchStreamMetadataDraft,
      patchStreamTargetMetadataDraft,
      lastError,
      runtimeInfo,
      refreshBackend,
      refreshDevices,
      loadMoreSessions,
      loadSessionDetails,
      connectPlatformAccount,
      disconnectPlatformAccount,
      refreshYouTubeChannels,
      selectYouTubeChannel,
      searchTwitchCategories,
      searchKickCategories,
      loadXLiveCategories,
      updateXBroadcast,
      refreshXNativeCapability,
      authorizeXLive,
      saveStreamMetadataDraft,
      cancelGoLiveConfirmation,
      confirmGoLive,
      continueGoLiveWithReadyDestinations,
      sessionStartFailure,
      dismissSessionStartFailure,
      sessionRuntimeNotice,
      dismissSessionRuntimeNotice,
      retrySessionStart,
      importScreenImages,
      importDroppedScreenImages,
      renameScreen,
      deleteScreen,
      reorderScreen,
      activateScreen,
      clearActiveScreen,
      refreshPreview,
      reloadSceneFromCaptureConfig,
      resetSceneSource,
      nudgeSceneSource,
      setSceneSourceTransform,
      setSceneEditorDraft,
      clearSceneEditorDraft,
      applyCameraPreset,
      firstRunLookHold,
      applyFirstRunLook,
      savedScenes: sceneLibrary.scenes,
      savedSceneWindowApps: rememberedAppsRef.current,
      savedSceneAppStates,
      sceneLibraryActions,
      activeSavedSceneId,
      savedScenePendingId,
      savedSceneModified,
      sceneLibraryError: sceneLibrary.error,
      setSceneGesturePending,
      renameSavedScene: sceneLibrary.rename,
      deleteSavedScene,
      applySavedScene,
      applySavedSceneResult,
      applyBackgroundSlot,
      applyWorkingBackgroundStyle,
      applyLiveBackground,
      liveBackgroundStatus,
      sceneOnStream,
      layoutSwitchPending,
      sceneSwitchProgress,
      sourceDeviceSwitchPending,
      sourceSelectionState,
      sourceSwitchReason,
      allowCaptureNone,
      retrySourceStatus,
      switchSourceDeviceLive,
      setSceneSourceVisible,
      handleSystemPermission,
      openSystemPermissionSettings,
      revealPermissionTarget,
      scheduleHardwareAccelerationRetry,
      exportSupportBundle,
      syncNativePreviewSurfaceBounds,
      sampleAudioMeter,
      armWarmMicrophone,
      disarmWarmMicrophone,
      warmMicrophone,
      noteRecordClick,
      startSession,
      startRecording,
      startLivestream,
      stopSession,
      requestStopSession,
      remuxSession,
      ensureSessionPoster,
      renameSession,
      deleteSessions,
      duplicateSession,
      importRecording,
      startNoiseCleanup,
      cancelNoiseCleanup,
      sessionStorageTotals,
      markClip,
      assessRecording,
      repairRecording,
      restoreRecording,
      outputEnabled,
      streamReady,
      isSessionActive,
      acceptsLiveSceneEdits,
      audioBusActive: mixingSessionActive,
      systemAudioConfirmed,
      systemAudioJoining,
      systemAudioIssue,
      startBlockedReason,
      canStart,
      canStop,
      recordBlockedReason,
      liveStreamBlockedReason,
      visibleStartBlockedReason,
      sessionStartIntent: activeStartIntent,
      sessionStopOverrun: stopOverrun,
      selectedCaptureDevice,
      selectedCamera,
      selectedMicrophone,
      canSampleAudio
    }),
    [
      privacy,
      roomMedia,
      backendRoomMedia,
      connection,
      wsStatus,
      health,
      entitlements,
      noiseCleanupJobs,
      cleanCutJobs,
      account,
      aiCapabilities,
      aiQuota,
      aiReadinessError,
      aiReadinessLoading,
      signOutAccount,
      visibleDeviceList,
      streamTargets,
      streamOutputTopologyPreflight,
      refreshStreamOutputTopology,
      streamSharedEncodeFallbackVideo,
      sessions,
      sessionsNextCursor,
      sessionsLoadingMore,
      sessionDetails,
      sessionDetailsLoading,
      sessionDetailError,
      screens,
      screensLoaded,
      activeScreen,
      platformAccounts,
      platformAccountValidations,
      oauthProviderCredentials,
      youtubeChannels,
      youtubeChannelsLoading,
      twitchCategories,
      twitchCategorySearchPending,
      kickCategories,
      kickCategorySearchPending,
      xLiveCategories,
      xLiveCategoriesStatus,
      xNativeCapability,
      xNativeCapabilityLoading,
      youtubeQuota,
      captionsStatus,
      captionsCommandPending,
      startCaptions,
      stopCaptions,
      captionsWindow,
      openCaptionsWindow,
      closeCaptionsWindow,
      toggleCaptionsWindow,
      commentsWindow,
      openCommentsWindow,
      closeCommentsWindow,
      toggleCommentsWindow,
      setCommentsWindowAlwaysOnTop,
      setCommentsWindowHiddenFromStream,
      openSessionCommentsWindow,
      highlightedCommentId,
      commentHighlightState,
      commentHighlightApplyingId,
      commentHighlightFailure,
      toggleCommentHighlight,
      cohostSettings,
      overlayLayout,
      setOverlayLayout,
      reportError,
      cohostGate,
      cohostActionPending,
      patchCohostSettings,
      setBuddyLive,
      buddyConsentRequested,
      answerBuddyConsent,
      markCohostQuestionAnswered,
      streamMetadataDraft,
      streamMetadataValidation,
      goLivePreflight,
      goLiveConfirmationOpen,
      goLiveConfirmationPending,
      goLivePartialSetup,
      goLiveCaptionsReadiness,
      continueGoLiveWithoutCaptions,
      goLiveExcludedTargetIds,
      goLiveMainScene,
      talkShowRoomOpen,
      goLivePhase,
      recheckGoLive,
      previewUrl,
      previewLoading,
      nativePreviewSurfaceEnabled,
      previewWindow,
      openPreviewWindow,
      closePreviewWindow,
      togglePreviewWindow,
      setPreviewWindowAlwaysOnTop,
      setPreviewWindowMode,
      notesWindow,
      openNotesWindow,
      closeNotesWindow,
      setNotesWindowAlwaysOnTop,
      scene,
      sourcePictureSizes,
      sceneEditMode,
      selectedSceneSourceId,
      setSceneEditMode,
      setSelectedSceneSourceId,
      mediaAccess,
      systemAccessContext,
      aiConsent,
      setAiConsent,
      startRequestPending,
      stopRequestPending,
      screenImportPending,
      screenImportPhase,
      pendingScreenImports,
      streamMetadataSavePending,
      supportBundleExportPending,
      remoteControl,
      settings,
      setSettings,
      captureConfig,
      setCaptureConfig,
      requestRemoteMicrophoneMute,
      patchLayout,
      applyLayoutPatch,
      applyCameraLook,
      applyCameraBackground,
      undoLayoutPatch,
      patchVideo,
      applyVideoPreset,
      performanceCheck,
      encoderPreference,
      setEncoderPreference,
      requestCameraLowLight,
      performanceCheckProgress,
      runPerformanceCheck,
      patchStreamingTarget,
      resolveGoLiveBlocker,
      saveManualStreamKey,
      restorePreviousStreamKey,
      patchStreamMetadataDraft,
      patchStreamTargetMetadataDraft,
      lastError,
      runtimeInfo,
      refreshBackend,
      refreshDevices,
      loadMoreSessions,
      loadSessionDetails,
      connectPlatformAccount,
      disconnectPlatformAccount,
      refreshYouTubeChannels,
      selectYouTubeChannel,
      searchTwitchCategories,
      searchKickCategories,
      loadXLiveCategories,
      updateXBroadcast,
      refreshXNativeCapability,
      authorizeXLive,
      saveStreamMetadataDraft,
      cancelGoLiveConfirmation,
      confirmGoLive,
      continueGoLiveWithReadyDestinations,
      sessionStartFailure,
      dismissSessionStartFailure,
      sessionRuntimeNotice,
      dismissSessionRuntimeNotice,
      retrySessionStart,
      importScreenImages,
      importDroppedScreenImages,
      renameScreen,
      deleteScreen,
      reorderScreen,
      activateScreen,
      clearActiveScreen,
      refreshPreview,
      reloadSceneFromCaptureConfig,
      resetSceneSource,
      nudgeSceneSource,
      setSceneSourceTransform,
      setSceneEditorDraft,
      clearSceneEditorDraft,
      applyCameraPreset,
      firstRunLookHold,
      applyFirstRunLook,
      sceneLibrary.scenes,
      savedSceneAppStates,
      sceneLibraryActions,
      sceneLibrary.error,
      sceneLibrary.rename,
      activeSavedSceneId,
      savedScenePendingId,
      savedSceneModified,
      deleteSavedScene,
      applySavedScene,
      applySavedSceneResult,
      applyBackgroundSlot,
      applyWorkingBackgroundStyle,
      applyLiveBackground,
      liveBackgroundStatus,
      sceneOnStream,
      layoutSwitchPending,
      sceneSwitchProgress,
      sourceDeviceSwitchPending,
      sourceSelectionState,
      sourceSwitchReason,
      allowCaptureNone,
      retrySourceStatus,
      switchSourceDeviceLive,
      setSceneSourceVisible,
      handleSystemPermission,
      openSystemPermissionSettings,
      revealPermissionTarget,
      scheduleHardwareAccelerationRetry,
      exportSupportBundle,
      syncNativePreviewSurfaceBounds,
      sampleAudioMeter,
      armWarmMicrophone,
      disarmWarmMicrophone,
      warmMicrophone,
      noteRecordClick,
      startSession,
      startRecording,
      startLivestream,
      stopSession,
      requestStopSession,
      remuxSession,
      ensureSessionPoster,
      renameSession,
      deleteSessions,
      duplicateSession,
      importRecording,
      startNoiseCleanup,
      cancelNoiseCleanup,
      sessionStorageTotals,
      markClip,
      assessRecording,
      repairRecording,
      restoreRecording,
      outputEnabled,
      streamReady,
      isSessionActive,
      acceptsLiveSceneEdits,
      mixingSessionActive,
      systemAudioConfirmed,
      systemAudioJoining,
      systemAudioIssue,
      startBlockedReason,
      canStart,
      canStop,
      recordBlockedReason,
      liveStreamBlockedReason,
      visibleStartBlockedReason,
      activeStartIntent,
      stopOverrun,
      selectedCaptureDevice,
      selectedCamera,
      selectedMicrophone,
      canSampleAudio
    ]
  )

  return (
    <StudioShellContext.Provider value={shellValue}>
      <StudioBannersContext.Provider value={bannersValue}>
        <VirtualCameraContext.Provider value={virtualCamera}>
          <SrtInputContext.Provider value={srtInput}>
            <StudioContextProviders
              audio={audioValue}
              captions={captionsValue}
              chat={chatValue}
              cloud={cloudValue}
              core={value}
              talkShowDeps={talkShowDeps}
              diagnostics={diagnosticsValue}
              preview={previewValue}
              recording={recordingValue}
              recordingState={recordingStateValue}
              replay={replayBufferControls}
            >
              {children}
              {FollowFrontApp ? <FollowFrontApp {...followFrontAppHost} /> : null}
              {SrtInputHost ? (
                <SrtInputHost
                  client={client}
                  connectionState={wsStatus}
                  stateRef={srtInputStateRef}
                  onControls={setSrtInput}
                />
              ) : null}
            </StudioContextProviders>
          </SrtInputContext.Provider>
        </VirtualCameraContext.Provider>
      </StudioBannersContext.Provider>
    </StudioShellContext.Provider>
  )
}

function isEditableTargetSafe(target: EventTarget | null): boolean {
  return target instanceof HTMLElement
    ? Boolean(target.closest('input, textarea, select, button, [contenteditable="true"]'))
    : false
}

/** The file name in a macOS or a Windows path. */
function basename(path: string): string {
  return path.split(/[\\/]/).at(-1) ?? path
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms))
}
