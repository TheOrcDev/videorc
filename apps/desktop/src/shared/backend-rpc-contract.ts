import {
  cloudClipsStatusSchema,
  cloudClipJobSchema,
  cloudClipJobsSchema,
  cloudClipsEnableSchema,
  type CloudClipsStatus,
  type CloudClipJob
} from './cloud-clips'
import {
  cloudMarkerCreateSchema,
  cloudMarkerParamsSchema,
  cloudMarkerSchema,
  cloudMarkerLookupSchema
} from './cloud-markers'
import { readGraphicsSource, type GraphicsSource } from './cloud-graphics'
import { parseManagedOutputProfile } from './cloud-output-profile'
import type {
  CloudArchiveView,
  CloudArchiveStart,
  CloudIsoAnswer,
  CloudIsoEnableParams,
  CloudIsoImportEvent,
  CloudIsoImportJournal,
  CloudIsoImportParams,
  CloudProgram,
  CloudOutputHealth,
  WatchdogAlert,
  WatchdogAlertDevicesView,
  WatchdogAlertsView,
  WatchdogSettings,
  WatchdogSettingsPatch,
  WatchdogSnoozeScope,
  AudienceSnapshot,
  AudioLevelsEvent,
  SessionSources,
  ScreenHideParams,
  ScreenPrivacy,
  VirtualCameraPlatformReportParams,
  VirtualCameraSetParams,
  CameraLowLightParams,
  CameraLowLightSetParams,
  CameraLowLightState,
  VirtualCameraStatus,
  SrtInputSetParams,
  SrtInputState,
  SourceSwitchParams,
  BackendHealth,
  ScheduledStreamEvent,
  ScheduledStreamOperation,
  ScheduledStreamMutation,
  ScheduledStreamCapabilities,
  ScheduledStreamCandidate,
  LocalOffsets,
  ScheduledTimeResolution,
  CaptureRecoveryStatus,
  CohostCommandChooseParams,
  CohostCommandParams,
  CohostFlagParams,
  CohostAuthorParams,
  CohostSayParams,
  CohostUtteranceParams,
  CohostPromiseParams,
  CohostRecapParams,
  CohostQuestionParams,
  ChatEmotesSettings,
  ChatEmotesSettingsPatch,
  YouTubeQuotaStatus,
  CohostAutoChat,
  CohostAvatarAccepted,
  CohostAvatarCreateParams,
  CohostAvatarDraft,
  CohostAvatarDraftStatus,
  CohostAvatarProgressEvent,
  CohostAvatarRedoParams,
  CohostAvatarRequestIdParams,
  CohostPersona,
  CohostPetImportParams,
  CohostPetReactAccepted,
  CohostPetReactParams,
  CohostPetRemoveParams,
  CohostPetRemoved,
  CohostSettings,
  CohostSettingsPatch,
  BuddyAvatar,
  BuddyMotionSettings,
  BuddyPetSummary,
  BuddyReactionTable,
  CohostLinkMade,
  CohostWelcomeBack,
  CommunityAccepted,
  CommunityAccount,
  CommunityExportResult,
  CommunityIdParams,
  CommunityImportResult,
  CommunityLinkEvent,
  CommunityLinkParams,
  CommunityListPage,
  CommunitySuggestionsPage,
  CommunityListParams,
  CommunityMemory,
  CommunityExportParams,
  CommunityImportParams,
  CommunityPerson,
  CommunityPersonIdParams,
  CommunityPersonParams,
  CommunityPersonRow,
  CommunitySettings,
  CommunitySuggestion,
  CommunitySuggestionParams,
  CommunitySummary,
  CommunityUnlinkParams,
  CommunityUnlinkResult,
  CommunityUpdateParams,
  ViewerArrival,
  MigrateHighlightAnchorParams,
  OverlayLayout,
  OverlayItemLayout,
  ChatOverlayCanvases,
  ChatOverlayInfo,
  SetChatOverlayParams,
  Banner,
  BannerHideParams,
  Sound,
  SoundboardSettingsParams,
  SoundboardState,
  SoundIdParams,
  SoundImportParams,
  SoundPlayResult,
  SoundPressResult,
  SoundReorderParams,
  SoundsPlayback,
  SoundStopParams,
  SoundUpdateParams,
  BannerIdParams,
  BannerImportHtmlParams,
  BannerImportImageParams,
  HtmlOverlayHostReportParams,
  HtmlOverlayStats,
  HtmlOverlayStatus,
  HtmlOverlayStatuses,
  HtmlOverlayTarget,
  HtmlOverlayTargets,
  BannerReorderParams,
  BannerUpdateParams,
  BuddyOverlaySnapshot,
  BuddyBubbleRenderParams,
  CaptionPreviewRenderParams,
  OverlayPng,
  OverlayTargetsInfo,
  SetBuddyOverlayParams,
  ClearBuddyOverlayParams,
  CloudSettingsPatch,
  CloudHandOffAnswer,
  CloudLegsEnd,
  CloudStatus,
  CloudControllerFacts,
  CloudPresentationAccepted,
  CloudPresentationRestore,
  CloudRoomLatencyReport,
  CloudTestParams,
  CloudGuestActParams,
  CloudGuestDecideParams,
  CloudRecordingDownload,
  CloudRecordingDownloadEvent,
  CloudRecordingDownloadParams,
  CloudRecordingItem,
  CloudRecordingsList,
  CloudRecordingRun,
  CloudRecordingStatus,
  CloudRoomOverlayEvent,
  CloudRoomPresentationEvent,
  RoomPresentationStatus,
  CloudRoomPresentationSetParams,
  CloudRoomAvatarSetParams,
  CloudRoomAvatarMotionParams,
  CloudRoomAvatarMotionResult,
  CloudRoomMediaSetParams,
  CloudRoomAuxSetParams,
  CloudRoomSceneCommitParams,
  CloudRoomClientReportParams,
  CloudRoomOpenParams,
  CloudRoomRequest,
  CloudRoomStatus,
  CloudRoomTokenAnswer,
  CloudStage,
  CloudTalkGoLiveParams,
  CohostStartParams,
  CohostState,
  CohostReportGetParams,
  CohostReportPayload,
  CohostReportSavedEvent,
  CohostSessionReport,
  ClipMark,
  ClipMarkParams,
  ClipMarkedEvent,
  ClipMoment,
  CleanCutGetResult,
  CleanCutJob,
  CleanCutJobDetail,
  CleanCutStartParams,
  CleanCutTranscript,
  CleanCutUpdateEdlParams,
  CompositorFrameReady,
  CompositorStatus,
  SceneEditorDraftAck,
  SceneEditorDraftParams,
  SceneEditorDraftStatus,
  ScreenSwitchStatus,
  DeviceList,
  ResolveAppWindowParams,
  ResolveAppWindowResult,
  AppPreviewsParams,
  ScenePicturesParams,
  ScenePicturesResult,
  AppPreviewsResult,
  DiagnosticStats,
  EntitlementsSnapshot,
  FileAssessment,
  GateStatus,
  LiveLayoutApplyStatus,
  MainOwnedPreviewSurfaceBoundsParams,
  ModerationOperation,
  ModerationOperationParams,
  ModerationRequestParams,
  NoiseCleanupJob,
  OAuthCallbackResult,
  OAuthCompleteParams,
  PreviewCameraStatus,
  PreviewLiveStatus,
  PreviewScreenStatus,
  PreviewSurfaceStatus,
  RecordingFinalizationEvent,
  RecordingStatus,
  Scene,
  SceneCommitStatus,
  SceneConfigParams,
  ServerEvent,
  ServerResponse,
  SessionAiArtifactsPage,
  SessionCommentsListParams,
  SessionCommentsHistory,
  SessionCommentsPage,
  SessionChatTotals,
  SessionDeletionOperation,
  SessionDetailListParams,
  SessionHealthEventsPage,
  SessionListPage,
  SessionListParams,
  SessionLogsPage,
  SessionStopParams,
  SessionStorageTotals,
  SessionViewersListParams,
  SessionViewersPage,
  StartSessionParams,
  PerformanceCheckProgress,
  PerformanceCheckRunParams,
  EncoderPreferenceSetParams,
  EncoderPreferenceState,
  MetricsJournalSetParams,
  MetricsJournalState,
  UsageStatsSetParams,
  UsageStatsState,
  StreamReportEmailSetParams,
  StreamReportEmailState,
  StreamReportSendResult,
  DiscordAnnounceSnapshot,
  DiscordAnnounceUpdateParams,
  AgentAcknowledged,
  AgentActivityEntry,
  AgentCreated,
  AgentIdParams,
  AgentIntentAckParams,
  AgentIntentEvent,
  AgentIntentCancelEvent,
  AgentsActivityListParams,
  AgentsActivityPage,
  AgentsCreateParams,
  AgentsStatus,
  AgentSummary,
  AgentSurfacePublishParams,
  DiscordLinksPreview,
  DiscordTargetsParams,
  DiscordTestParams,
  DiscordTestResult,
  DiscordWebhookRemoveParams,
  DiscordWebhookSaveParams,
  PerformanceCheckState,
  StreamOutputTopologyProbeParams,
  StreamOutputTopologyProbeResult,
  StreamPlatform,
  StreamTargetsSnapshot,
  UiSettingsChange,
  UiSettingsGetParams,
  UiSettingsSetParams,
  UiSettingsSnapshot,
  UiSettingsValue,
  VideorcAccountSnapshot,
  VideoSettings,
  LinuxDesktopCheck
} from './backend'
import type {
  SessionMarker,
  CreateMarkerParams,
  MarkerParams,
  RenameMarkerParams,
  ListMarkersParams,
  MarkerPage,
  MarkerLookup,
  MarkerChanged
} from './session-markers'
import {
  createMarkerParamsSchema,
  markerParamsSchema,
  renameMarkerParamsSchema,
  listMarkersParamsSchema,
  sessionMarkerSchema,
  markerPageSchema,
  markerLookupSchema,
  markerChangedSchema
} from './session-markers'
import { PRIVILEGED_PREVIEW_FIELDS } from './native-preview-bounds'
import { sessionChatIdentifierSchema, sessionChatTotalsSchema } from './session-chat-totals'
import { chatImageRoute } from './chat-avatar-bytes'
import { STREAM_PLATFORMS } from './stream-platforms'
import {
  BANNER_MAX_COUNT,
  BANNER_OPACITY_MAX,
  BANNER_OPACITY_MIN,
  HTML_OVERLAY_MAX_FPS,
  HTML_OVERLAY_MAX_TARGETS,
  CAMERA_BACKGROUND_EDGES,
  CAMERA_BACKGROUND_MODES,
  LAYOUT_PRESET_VALUES,
  SOUND_HOTKEYS,
  SOUND_LEVEL_DB_MAX,
  SOUND_LEVEL_DB_MIN,
  SOUND_MAX_COUNT,
  SOUND_MAX_DURATION_MS,
  SOUND_MAX_VOICES,
  SOUND_MODES,
  SOUND_NAME_MAX_CHARS,
  SOUND_VOLUME_DB_MAX,
  SOUND_VOLUME_DB_MIN,
  SOUNDBOARD_VOLUME_DB_MAX,
  SOUNDBOARD_VOLUME_DB_MIN,
  UI_SETTINGS_BATCH_MAX_BYTES,
  UI_SETTINGS_BATCH_MAX_KEYS,
  UI_SETTINGS_KEY_MAX_CHARS,
  UI_SETTINGS_VALUE_MAX_BYTES,
  UI_SETTINGS_WRITER_MAX_CHARS
} from './backend'
import { isBannerFileName } from './banner-assets'
import { parseCohostPetAnimatorEvent, type CohostPetAnimatorEvent } from './buddy-animator-public'
import {
  CHAT_COMMAND_DESCRIPTION_MAX_CHARS,
  CHAT_COMMAND_MAX_COUNT,
  CHAT_COMMAND_NAME_MAX_CHARS,
  CHAT_COMMAND_REPLY_MAX_CHARS,
  type ChatCommand,
  type ChatCommandIdParams,
  type ChatCommandPostParams,
  type ChatCommandPostResult,
  type ChatCommandReplyFailed,
  type ChatCommandSaveParams,
  type ChatCommandsListEnabledParams,
  type ChatCommandsState
} from './chat-commands'
import type { CohostActAnswer, CohostActParams } from './buddy-act'
import type { ProgramAudioSettings } from './program-audio-routing'
import { LIVE_BACKGROUND_IDS, type LiveBackgroundId } from './live-background-ids'
import { isSoundFileName, isSoundStarterSlug } from './sound-assets'
import { TWITCH_GIF_MODES } from './chat-gif'
import { isBuddyPackId, parseBuddyDraftPath } from './buddy-assets'
import {
  BUDDY_PET_CELL_MAX,
  BUDDY_PET_CELL_MIN,
  BUDDY_SLEEP_AFTER_MAX_SECONDS,
  BUDDY_SLEEP_AFTER_MIN_SECONDS,
  isBuddyReactionId
} from './buddy-pet'
// --- Buddy pets (plan 168, Phase F) ---
import type { CohostPetSaved } from './backend'
import {
  BUDDY_PET_NOTES_ASYMMETRIC_MAX,
  BUDDY_PET_NOTES_FEATURE_MAX_CHARS,
  BUDDY_PET_NOTES_ITEM_MAX_CHARS,
  BUDDY_PET_NOTES_LIST_MAX,
  BUDDY_PET_NOTES_PROPORTIONS_MAX_CHARS,
  BUDDY_PET_PACK_NAME_MAX_CHARS,
  BUDDY_PET_REFERENCE_UPLOAD_MAX_BYTES,
  BUDDY_PET_SHEET_KEYS,
  isBuddyCreationFileName,
  type CohostPetBuildIdParams,
  type CohostPetIdentityParams,
  type CohostPetSaveParams,
  type CohostPetSheetGenerateParams,
  type BuddyPetBuildProgressEvent,
  type BuddyPetCreationAccepted,
  type BuddyPetCreationStatus,
  type BuddyPetIdentityNotes,
  type BuddyPetIdentityReadEvent,
  type BuddyPetSheetGeneratedEvent
} from './buddy-pet-creator'
import { isBuddyUserPackId } from './buddy-assets'
// --- end Buddy pets (plan 168, Phase F) ---
// --- Buddy library (plan 170) ---
import { parseBuddyLibraryPoseUrl } from './buddy-assets'
import {
  BUDDY_LIBRARY_BUSY_KINDS,
  BUDDY_OFFICIAL_ALIVE_STATES,
  BUDDY_LIBRARY_CONTEXT_MAX_CHARS,
  BUDDY_LIBRARY_DESCRIPTION_MAX_CHARS,
  BUDDY_LIBRARY_ID_MAX_CHARS,
  BUDDY_LIBRARY_NAME_MAX_CHARS,
  BUDDY_LIBRARY_PERSONALITY_MAX_CHARS,
  BUDDY_LIBRARY_SYNC_REASONS,
  BUDDY_OFFICIAL_SLUGS,
  isBuddyLibraryId,
  isBuddyUserAvatarId,
  isOfficialBuddyId,
  type CohostLibraryAccepted,
  type CohostLibraryDeleteParams,
  type CohostLibrarySyncParams,
  type CohostLibraryUpdateParams,
  type CohostLibraryUseParams,
  type BuddyLibraryState,
  type BuddyOfficialId
} from './buddy-library'
// --- end Buddy library (plan 170) ---
import {
  arraySchema,
  boundedJsonValueSchema,
  booleanSchema,
  enumSchema,
  literalSchema,
  nullableSchema,
  numberSchema,
  objectSchema,
  optionalSchema,
  recordSchema,
  RuntimeSchemaError,
  runtimeSchema,
  stringSchema,
  tupleSchema,
  undefinedSchema,
  unionSchema,
  type RuntimeSchema
} from './runtime-schema'

export interface BackendRpcDefinition<TParams, TResult> {
  params: TParams
  result: TResult
}

type LayoutTransactionResult = LiveLayoutApplyStatus & {
  intentId: number
  compositorStatus: CompositorStatus
  presentationProven: boolean
}

/**
 * Compile-time method map for the capture/account/file operations where a
 * misspelled method, request drift, or response drift is most destructive.
 * Less critical methods can remain on BackendClient's compatible untyped
 * overload while they are migrated incrementally.
 */
export interface BackendRpcMethodMap {
  'session.sources.get': BackendRpcDefinition<{ sessionId: string }, SessionSources>
  'session.source.switch': BackendRpcDefinition<SourceSwitchParams, SessionSources>
  'scheduledStreams.resolveTime': BackendRpcDefinition<
    {
      localStart: string
      timeZone: string
      offsetChoice?: string | null
      plannedEndLocal?: string | null
    },
    ScheduledTimeResolution
  >
  'scheduledStreams.zoneOffsets': BackendRpcDefinition<
    { timeZones: string[]; atUtc?: string },
    { offsets: Record<string, number> }
  >
  'time.localOffsets': BackendRpcDefinition<
    { timeZone: string; fromUtc?: string; untilUtc?: string },
    LocalOffsets
  >
  'scheduledStreams.candidates': BackendRpcDefinition<
    { eventId: string },
    ScheduledStreamCandidate[]
  >

  'scheduledStreams.saveDraft': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.schedule': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.update': BackendRpcDefinition<ScheduledStreamMutation, ScheduledStreamOperation>
  'scheduledStreams.cancel': BackendRpcDefinition<ScheduledStreamMutation, ScheduledStreamOperation>
  'scheduledStreams.refresh': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.duplicate': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.recover': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.prepareForGoLive': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.releasePreparation': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.activate': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.complete': BackendRpcDefinition<
    ScheduledStreamMutation,
    ScheduledStreamOperation
  >
  'scheduledStreams.list': BackendRpcDefinition<Record<string, never>, ScheduledStreamEvent[]>
  'scheduledStreams.get': BackendRpcDefinition<{ eventId: string }, ScheduledStreamEvent>
  'scheduledStreams.operation': BackendRpcDefinition<
    { operationId: string },
    ScheduledStreamOperation | null
  >
  'scheduledStreams.capabilities': BackendRpcDefinition<
    Record<string, never>,
    ScheduledStreamCapabilities
  >

  'health.ping': BackendRpcDefinition<{ ffmpegPath?: string } | undefined, BackendHealth>
  'entitlements.get': BackendRpcDefinition<undefined, EntitlementsSnapshot>
  'entitlements.refresh': BackendRpcDefinition<undefined, EntitlementsSnapshot>
  'account.get': BackendRpcDefinition<undefined, VideorcAccountSnapshot>
  'account.refresh': BackendRpcDefinition<undefined, VideorcAccountSnapshot>
  'account.complete_sign_in': BackendRpcDefinition<
    { code: string; state: string; verifier: string; intentGeneration: number },
    VideorcAccountSnapshot
  >
  'account.sign_out': BackendRpcDefinition<undefined, VideorcAccountSnapshot>
  'platformAccounts.oauth.complete': BackendRpcDefinition<OAuthCompleteParams, OAuthCallbackResult>
  'sources.resolve_app_window': BackendRpcDefinition<ResolveAppWindowParams, ResolveAppWindowResult>
  // Plan 210 S4: Add scene…'s picker (plan 231 D6), only while it is open.
  'sources.app_previews': BackendRpcDefinition<AppPreviewsParams | undefined, AppPreviewsResult>
  'sources.scene_pictures': BackendRpcDefinition<ScenePicturesParams, ScenePicturesResult>
  'devices.list': BackendRpcDefinition<{ ffmpegPath?: string } | undefined, DeviceList>
  'recording.status': BackendRpcDefinition<undefined, RecordingStatus>
  'stream.output.topology.probe': BackendRpcDefinition<
    StreamOutputTopologyProbeParams,
    StreamOutputTopologyProbeResult
  >
  'performance.check.get': BackendRpcDefinition<undefined, PerformanceCheckState>
  'performance.check.run': BackendRpcDefinition<PerformanceCheckRunParams, PerformanceCheckState>
  'performance.check.cancel': BackendRpcDefinition<undefined, PerformanceCheckState>
  'encoder.preference.get': BackendRpcDefinition<undefined, EncoderPreferenceState>
  'encoder.preference.set': BackendRpcDefinition<EncoderPreferenceSetParams, EncoderPreferenceState>
  'diagnostics.metricsJournal.get': BackendRpcDefinition<undefined, MetricsJournalState>
  'diagnostics.metricsJournal.set': BackendRpcDefinition<
    MetricsJournalSetParams,
    MetricsJournalState
  >
  'usageStats.get': BackendRpcDefinition<undefined, UsageStatsState>
  'usageStats.set': BackendRpcDefinition<UsageStatsSetParams, UsageStatsState>
  'streamReport.email.get': BackendRpcDefinition<undefined, StreamReportEmailState>
  'streamReport.email.set': BackendRpcDefinition<StreamReportEmailSetParams, StreamReportEmailState>
  'streamReport.history.set': BackendRpcDefinition<
    StreamReportEmailSetParams,
    StreamReportEmailState
  >
  'streamReport.email.sendLast': BackendRpcDefinition<undefined, StreamReportSendResult>
  // --- Discord go-live announcement (plan 187) ---
  // --- Linux desktop setup (plan 257 S18) ---
  'diagnostics.linuxDesktop': BackendRpcDefinition<undefined, LinuxDesktopCheck>
  'graphicsCard.tryAgain': BackendRpcDefinition<undefined, { works: boolean }>
  'discord.announce.get': BackendRpcDefinition<undefined, DiscordAnnounceSnapshot>
  'discord.announce.update': BackendRpcDefinition<
    DiscordAnnounceUpdateParams,
    DiscordAnnounceSnapshot
  >
  'discord.webhook.save': BackendRpcDefinition<DiscordWebhookSaveParams, DiscordAnnounceSnapshot>
  'discord.webhook.remove': BackendRpcDefinition<
    DiscordWebhookRemoveParams,
    DiscordAnnounceSnapshot
  >
  'discord.webhook.sendTest': BackendRpcDefinition<DiscordTestParams, DiscordTestResult>
  'discord.links.preview': BackendRpcDefinition<DiscordTargetsParams, DiscordLinksPreview>
  'stream.targets.snapshot': BackendRpcDefinition<undefined, StreamTargetsSnapshot>
  'session.start': BackendRpcDefinition<StartSessionParams, RecordingStatus>
  'session.stop': BackendRpcDefinition<SessionStopParams | undefined, RecordingStatus>
  'scene.get': BackendRpcDefinition<undefined, Scene>
  'scene.load_from_capture_config': BackendRpcDefinition<SceneConfigParams, SceneCommitStatus>
  /** Plan 249 S12, renderer only: the native engine's scene for a room, never committed. */
  'cloud.scene.resolve': BackendRpcDefinition<SceneConfigParams, Scene>
  'scene.layout.apply_preview': BackendRpcDefinition<
    SceneConfigParams & { intentId: number; retainScreen?: true },
    LayoutTransactionResult
  >
  'scene.layout.apply_live': BackendRpcDefinition<
    SceneConfigParams & {
      intentId: number
      /** Keep an existing screen for retirement only; never start it. */
      retainScreen?: true
      /**
       * Plan 231 D4: the running vertical leg draws the selected screen while
       * the program draws none, so the commit needs it (starts or switches to
       * it, and keeps it). Live only: off air there is no leg.
       */
      verticalLegScreen?: true
      /** Target the vertical simulcast leg only (refused when none runs). */
      simulcastLeg?: boolean
    },
    LayoutTransactionResult
  >
  'compositor.status': BackendRpcDefinition<undefined, CompositorStatus>
  'scene.editor.draft.set': BackendRpcDefinition<SceneEditorDraftParams, SceneEditorDraftAck>
  'scene.editor.draft.clear': BackendRpcDefinition<undefined, SceneEditorDraftAck>
  'preview.live.status': BackendRpcDefinition<undefined, PreviewLiveStatus>
  'preview.surface.status': BackendRpcDefinition<undefined, PreviewSurfaceStatus>
  'preview.camera.status': BackendRpcDefinition<undefined, PreviewCameraStatus>
  'preview.screen.status': BackendRpcDefinition<undefined, PreviewScreenStatus>
  'capture.recovery.status': BackendRpcDefinition<undefined, CaptureRecoveryStatus>
  'capture.recovery.retry': BackendRpcDefinition<undefined, CaptureRecoveryStatus>
  'diagnostics.stats': BackendRpcDefinition<undefined, DiagnosticStats>
  'sessions.list': BackendRpcDefinition<SessionListParams, SessionListPage>
  'sessions.healthEvents.list': BackendRpcDefinition<
    SessionDetailListParams,
    SessionHealthEventsPage
  >
  'sessions.logs.list': BackendRpcDefinition<SessionDetailListParams, SessionLogsPage>
  'sessions.aiArtifacts.list': BackendRpcDefinition<SessionDetailListParams, SessionAiArtifactsPage>
  'sessions.storage': BackendRpcDefinition<undefined, SessionStorageTotals>
  'sessions.comments.list': BackendRpcDefinition<SessionCommentsListParams, SessionCommentsPage>
  // Plan 220 S1.6a: one session's History view from the backend.
  'sessions.comments.history': BackendRpcDefinition<{ sessionId: string }, SessionCommentsHistory>
  // Plan 220 S1.6a: an allowlisted chat image into the backend's cache; its
  // loopback route URL, or null when refused.
  'chatImages.cache': BackendRpcDefinition<{ url: string; kind?: 'avatar' | 'gif' }, string | null>
  'sessions.comments.totals': BackendRpcDefinition<{ sessionId: string }, SessionChatTotals | null>
  'sessions.viewers.list': BackendRpcDefinition<SessionViewersListParams, SessionViewersPage>
  'sessions.audience.get': BackendRpcDefinition<{ sessionId: string }, AudienceSnapshot | null>
  'stream.audience.snapshot': BackendRpcDefinition<undefined, AudienceSnapshot | null>
  'youtube.quota.status': BackendRpcDefinition<undefined, YouTubeQuotaStatus>
  'sessions.delete': BackendRpcDefinition<{ sessionIds: string[] }, SessionDeletionOperation[]>
  'sessions.delete.pending': BackendRpcDefinition<undefined, SessionDeletionOperation[]>
  'noiseCleanup.start': BackendRpcDefinition<{ sessionId: string }, NoiseCleanupJob>
  'noiseCleanup.cancel': BackendRpcDefinition<{ jobId: string }, NoiseCleanupJob>
  'noiseCleanup.list': BackendRpcDefinition<undefined, NoiseCleanupJob[]>
  'cleanCut.start': BackendRpcDefinition<CleanCutStartParams, CleanCutJob>
  'cleanCut.get': BackendRpcDefinition<{ sessionId: string }, CleanCutGetResult>
  'cleanCut.list': BackendRpcDefinition<undefined, CleanCutJob[]>
  'cleanCut.cancel': BackendRpcDefinition<{ jobId: string }, CleanCutJob>
  'cleanCut.updateEdl': BackendRpcDefinition<CleanCutUpdateEdlParams, CleanCutJobDetail>
  'cleanCut.render': BackendRpcDefinition<{ jobId: string }, CleanCutJob>
  'cleanCut.transcript': BackendRpcDefinition<{ jobId: string }, CleanCutTranscript>
  'repair.assess_file': BackendRpcDefinition<{ sessionId: string }, FileAssessment>
  'repair.repair_file': BackendRpcDefinition<
    { sessionId: string; expectAudio?: boolean; intendedFps?: number },
    GateStatus
  >
  'repair.restore_file': BackendRpcDefinition<{ sessionId: string }, { restored: boolean }>
  // --- Videorc Cloud (plan 184 C2 to C6) ---
  'cloud.status': BackendRpcDefinition<undefined, CloudStatus>
  'cloud.settings.set': BackendRpcDefinition<CloudSettingsPatch, CloudStatus>
  'cloud.allowance.refresh': BackendRpcDefinition<undefined, CloudStatus>
  /** Plan 222 U1: "Videorc Cloud is on" showed; never again for this account. */
  'cloud.announce.seen': BackendRpcDefinition<undefined, CloudStatus>
  /** C5: the same start as `session.start`, bound to the show that is live. */
  'cloud.show.resume': BackendRpcDefinition<StartSessionParams, RecordingStatus>
  'cloud.show.end': BackendRpcDefinition<undefined, CloudStatus>
  /** Plan 223 C3: Reconnect one destination of a cloud show (D8). */
  'cloud.show.reconnectDestination': BackendRpcDefinition<{ targetId: string }, CloudStatus>
  // --- Talk shows (plan 224 C-G1). Every answer is the secret-free status
  // but `cloud.room.token.refresh`, the renderer's alone. ---
  /** "Open the room" (D17): creates the talk show, lends the camera (D6). */
  'cloud.room.open': BackendRpcDefinition<CloudRoomOpenParams, CloudStatus>
  /** "Close the room": the show ends, the guests leave, the camera comes back. */
  'cloud.room.close': BackendRpcDefinition<undefined, CloudStatus>
  /** C-G8: after a relaunch, hold the room again (the renderer rejoins). */
  'cloud.room.resume': BackendRpcDefinition<undefined, CloudStatus>
  /** "New link" (D5). */
  'cloud.room.invite.rotate': BackendRpcDefinition<undefined, CloudStatus>
  /** "Let anyone with the link in backstage" (D4). */
  'cloud.room.door.set': BackendRpcDefinition<{ open: boolean }, CloudStatus>
  /** A fresh 10-minute host token; renderer role only, never logged. */
  'cloud.room.token.refresh': BackendRpcDefinition<undefined, CloudRoomTokenAnswer>
  /** Renderer-only bounded raster source for the explicitly enabled public output. */
  'cloud.graphics.snapshot': BackendRpcDefinition<
    {
      showId: string
      known?: string
      /** PH-05: hashes of the pictures held from the last answer; those come back without `png`. */
      held?: string[]
    },
    GraphicsSource
  >
  /**
   * Plan 249 S11: the room renderer asks for HTML overlay targets on the
   * room's canvases (a 30 s lease it renews) while a program page may draw
   * the HTML layer sheet. Never starts a capture run or recording.
   */
  'cloud.htmlLayers.want': BackendRpcDefinition<
    { showId: string; want: boolean },
    { want: boolean }
  >
  /** Renderer-only observation of an applied public avatar output. */
  'buddy.cloud.report': BackendRpcDefinition<
    { showId: string; stream: boolean; recording: boolean },
    { accepted: boolean }
  >
  /** Plan 249 S24: an output view a program page applied, kept for the next controller. */
  'cloud.presentation.accepted': BackendRpcDefinition<
    CloudPresentationAccepted,
    { queued: boolean }
  >
  /** Plan 253 S7: what the room renderer measured, for the show's record. */
  'cloud.room.latency.report': BackendRpcDefinition<CloudRoomLatencyReport, { kept: boolean }>
  /** Plan 249 S24: this controller's output flags and what it switched on. */
  'cloud.controller.desired': BackendRpcDefinition<
    {
      showId: string
      enabled?: Partial<Record<CloudControllerFacts['needsEnable'][number], boolean>>
      outputs?: Partial<
        Record<
          'avatar' | 'banners' | 'chat' | 'highlight',
          { stream?: boolean; recording?: boolean }
        >
      >
    },
    { queued: boolean }
  >
  /** Plan 249 S24: what the show kept, read back after this computer took it. */
  'cloud.presentation.restore': BackendRpcDefinition<{ showId: string }, CloudPresentationRestore>
  /** The renderer's own room connection, for the status copy. */
  'cloud.room.client.report': BackendRpcDefinition<CloudRoomClientReportParams, CloudStatus>
  'cloud.room.avatar.set': BackendRpcDefinition<CloudRoomAvatarSetParams, { held: boolean }>
  'cloud.room.microphone.set': BackendRpcDefinition<CloudRoomMediaSetParams, { held: boolean }>
  'cloud.room.camera.set': BackendRpcDefinition<CloudRoomMediaSetParams, { held: boolean }>
  'cloud.room.screen.set': BackendRpcDefinition<CloudRoomMediaSetParams, { held: boolean }>
  /** Plan 260 S1.8: whether the backend holds the room's host seat (its dev
   * switch); asked before the renderer starts a room client. */
  'cloud.room.owner': BackendRpcDefinition<undefined, { backend: boolean }>
  'cloud.room.routing.set': BackendRpcDefinition<ProgramAudioSettings, { held: boolean }>
  'cloud.room.aux.set': BackendRpcDefinition<CloudRoomAuxSetParams, { held: boolean }>
  /** Plan 260 S1.8d: the Program monitor takes the runner's return. */
  'cloud.room.monitor.set': BackendRpcDefinition<
    { enabled: boolean; listen?: boolean },
    { held: boolean }
  >
  /** Plan 260 S1.8c c5: this computer controls the show with its devices on. */
  'cloud.room.html.set': BackendRpcDefinition<{ enabled: boolean }, { held: boolean }>
  'cloud.room.avatar.motion': BackendRpcDefinition<
    CloudRoomAvatarMotionParams,
    CloudRoomAvatarMotionResult
  >
  /** The commit's generation (the scene entry's `revision`) and, for an
   * unchanged commit, the entry already reported for it. */
  'cloud.room.scene.commit': BackendRpcDefinition<
    CloudRoomSceneCommitParams,
    { held: boolean; generation?: number; status?: RoomPresentationStatus | null }
  >
  'cloud.room.presentation.set': BackendRpcDefinition<
    CloudRoomPresentationSetParams,
    { held: boolean }
  >
  'cloud.guest.decide': BackendRpcDefinition<CloudGuestDecideParams, CloudStatus>
  'cloud.guest.act': BackendRpcDefinition<CloudGuestActParams, CloudStatus>
  /** The whole stage in one frame (D8). */
  'cloud.stage.set': BackendRpcDefinition<CloudStage, CloudStatus>
  /** Record in a talk show (D10). */
  'cloud.recording.start': BackendRpcDefinition<undefined, CloudStatus>
  /**
   * `showId`, when given, holds the stop to that show, and `recordingRun` to
   * that one of its recordings (`CloudStatus.recording.run`, plan 265).
   */
  'cloud.recording.stop': BackendRpcDefinition<
    { showId?: string; recordingRun?: CloudRecordingRun } | undefined,
    CloudStatus
  >
  /** Plan 234 T3: the account's cloud recordings, without URLs. */
  'cloud.recordings.list': BackendRpcDefinition<undefined, CloudRecordingsList>
  'cloud.clips.status': BackendRpcDefinition<{ showId: string }, CloudClipsStatus>
  'cloud.clips.enable': BackendRpcDefinition<
    {
      showId: string
      consent: true
      orientation: 'h' | 'v'
      requestId: string
      outputDirectoryCapability?: string
      outputDirectory?: string
    },
    CloudClipsStatus
  >
  'cloud.clips.disable': BackendRpcDefinition<
    { showId: string; generation: string },
    CloudClipsStatus
  >
  'cloud.clips.save': BackendRpcDefinition<
    {
      showId: string
      generation: string
      markerId: string
      outputDirectoryCapability?: string
      outputDirectory?: string
      ffmpegPath?: string
    },
    CloudClipJob
  >
  'cloud.clips.jobs': BackendRpcDefinition<undefined, CloudClipJob[]>
  'cloud.clips.cancel': BackendRpcDefinition<{ id: string }, { ok: true }>
  'cloud.clips.discard': BackendRpcDefinition<{ id: string }, { ok: true }>
  'cloud.archive.availability': BackendRpcDefinition<
    { showId: string },
    { available: boolean; reason: string }
  >
  'cloud.archive.start': BackendRpcDefinition<CloudArchiveStart, CloudArchiveView>
  'cloud.archive.resume': BackendRpcDefinition<{ id: string }, CloudArchiveView>
  'cloud.archive.status': BackendRpcDefinition<undefined, CloudArchiveView[]>
  'cloud.archive.stop': BackendRpcDefinition<{ id: string }, { ok: true }>
  'cloud.archive.cancel': BackendRpcDefinition<{ id: string }, { ok: true }>
  'cloud.archive.discard': BackendRpcDefinition<{ id: string }, { ok: true }>
  /** Plan 249 S22: opt-in separate files (ISO) per person and source. */
  'cloud.iso.status': BackendRpcDefinition<{ showId: string }, CloudIsoAnswer>
  'cloud.iso.enable': BackendRpcDefinition<CloudIsoEnableParams, CloudIsoAnswer>
  'cloud.iso.disable': BackendRpcDefinition<{ showId: string }, CloudIsoAnswer>
  'cloud.iso.import': BackendRpcDefinition<CloudIsoImportParams, { jobId: string }>
  'cloud.iso.imports': BackendRpcDefinition<Record<string, never>, CloudIsoImportJournal[]>
  'cloud.iso.cancelImport': BackendRpcDefinition<{ jobId: string }, { ok: true }>

  /** Plan 234 T3: a managed recording (segments) as an MP4 on this computer. */
  'cloud.recordings.download': BackendRpcDefinition<
    CloudRecordingDownloadParams,
    CloudRecordingDownload
  >
  'cloud.recordings.downloads': BackendRpcDefinition<undefined, CloudRecordingDownloadEvent[]>
  'cloud.recordings.cancelDownload': BackendRpcDefinition<{ jobId: string }, { ok: true }>
  /** The Program monitor's feed (R-G5). */
  'cloud.return.set': BackendRpcDefinition<{ open: boolean }, CloudStatus>
  /** Go Live in a talk show (C-G6): the destinations go to the runner; no local leg. */
  'cloud.show.goLive': BackendRpcDefinition<CloudTalkGoLiveParams, CloudStatus>
  /**
   * End livestream in a talk show (D17): the legs end, the room stays.
   * `showId`, when given, holds it to that show (plan 265).
   */
  'cloud.show.legs.end': BackendRpcDefinition<{ showId?: string } | undefined, CloudLegsEnd>
  /**
   * Plan 243 C2: stop feeding the show and keep it live for another device
   * (D7). R2 A-M5: `confirmed` says whether videorc.com was told; the local
   * stop happened either way. Only a refusal that stopped nothing is an error.
   */
  'cloud.show.handOff': BackendRpcDefinition<undefined, CloudHandOffAnswer>
  /** Plan 243 D10: ask videorc.com for a live show now (at most once per 10 s). */
  'cloud.show.check': BackendRpcDefinition<undefined, { ok: true }>
  // --- The stream watchdog (plan 223) ---
  'watchdog.alerts.list': BackendRpcDefinition<undefined, WatchdogAlertsView>
  'watchdog.alert.acknowledge': BackendRpcDefinition<{ id: string }, WatchdogAlertsView>
  'watchdog.alert.snooze': BackendRpcDefinition<
    { id: string; scope: WatchdogSnoozeScope },
    WatchdogAlertsView
  >
  'watchdog.settings.get': BackendRpcDefinition<undefined, WatchdogSettings>
  'watchdog.settings.set': BackendRpcDefinition<WatchdogSettingsPatch, WatchdogSettings>
  /** The renderer relays main's `powerMonitor` idle time for `still-there`. */
  'watchdog.idle.report': BackendRpcDefinition<{ idleSeconds: number }, { ok: boolean }>
  /** Plan 223 D2: the phones that get alerts, from videorc.com. */
  'watchdog.phone.devices': BackendRpcDefinition<undefined, WatchdogAlertDevicesView>
  /** C6b: starts the 10-second test; progress and the result ride `cloud.state`. */
  'cloud.selftest.run': BackendRpcDefinition<CloudTestParams, CloudStatus>
  'cohost.status': BackendRpcDefinition<undefined, CohostState>
  'cohost.start': BackendRpcDefinition<CohostStartParams, CohostState>
  'cohost.stop': BackendRpcDefinition<undefined, CohostState>
  'cohost.question.answered': BackendRpcDefinition<CohostQuestionParams, CohostState>
  'cohost.question.dismiss': BackendRpcDefinition<CohostQuestionParams, CohostState>
  'cohost.question.restore': BackendRpcDefinition<CohostQuestionParams, CohostState>
  'cohost.flag.dismiss': BackendRpcDefinition<CohostFlagParams, CohostState>
  'cohost.promise.done': BackendRpcDefinition<CohostPromiseParams, CohostState>
  'cohost.promise.dismiss': BackendRpcDefinition<CohostPromiseParams, CohostState>
  'cohost.recap.dismiss': BackendRpcDefinition<CohostRecapParams, CohostState>
  'cohost.recap.draft': BackendRpcDefinition<CohostRecapParams, CohostState>
  'cohost.author.greeted': BackendRpcDefinition<CohostAuthorParams, CohostState>
  'cohost.utterance.approve': BackendRpcDefinition<CohostUtteranceParams, CohostState>
  'cohost.utterance.dismiss': BackendRpcDefinition<CohostUtteranceParams, CohostState>
  'cohost.utterance.say': BackendRpcDefinition<CohostSayParams, CohostState>
  'cohost.command.choose': BackendRpcDefinition<CohostCommandChooseParams, CohostState>
  'cohost.command.confirm': BackendRpcDefinition<CohostCommandParams, CohostState>
  'cohost.command.cancel': BackendRpcDefinition<CohostCommandParams, CohostState>
  // Plan 209 S20: `/buddy <words>`; answers at once, the result follows as
  // `cohost.act.result`.
  'cohost.act': BackendRpcDefinition<CohostActParams, CohostActAnswer>
  'cohost.settings.get': BackendRpcDefinition<undefined, CohostSettings>
  'cohost.settings.set': BackendRpcDefinition<CohostSettingsPatch, CohostSettings>
  // --- Overlay layout (plan 164) ---
  'overlays.layout.get': BackendRpcDefinition<undefined, OverlayLayout>
  'overlays.layout.set': BackendRpcDefinition<OverlayLayout, OverlayLayout>
  // --- UI settings store (plan 220 S1.4a) ---
  'ui.settings.get': BackendRpcDefinition<UiSettingsGetParams | undefined, UiSettingsSnapshot>
  'ui.settings.set': BackendRpcDefinition<UiSettingsSetParams, UiSettingsChange>
  // --- end UI settings store ---
  'overlays.layout.migrate_highlight_anchor': BackendRpcDefinition<
    MigrateHighlightAnchorParams,
    OverlayLayout
  >
  // --- end overlay layout (plan 164) ---
  // --- Chat on stream (plan 215 G) ---
  'chat.overlay.set': BackendRpcDefinition<SetChatOverlayParams, ChatOverlayInfo>
  'chat.overlay.clear': BackendRpcDefinition<undefined, ChatOverlayInfo>
  'chat.overlay.canvases': BackendRpcDefinition<undefined, ChatOverlayCanvases>
  // --- end chat on stream (plan 215 G) ---
  // --- Banners (plan 186) ---
  'banners.list': BackendRpcDefinition<undefined, Banner[]>
  'banners.importImage': BackendRpcDefinition<BannerImportImageParams, Banner>
  'banners.update': BackendRpcDefinition<BannerUpdateParams, Banner>
  'banners.reorder': BackendRpcDefinition<BannerReorderParams, Banner[]>
  /** The remaining list. */
  'banners.delete': BackendRpcDefinition<BannerIdParams, Banner[]>
  'banners.show': BackendRpcDefinition<BannerIdParams, Banner>
  /** No `id` hides every banner. */
  'banners.hide': BackendRpcDefinition<BannerHideParams, Banner[]>
  // --- end banners (plan 186) ---
  // --- HTML overlays (plan 232): a banner whose picture is a web page ---
  'banners.importHtml': BackendRpcDefinition<BannerImportHtmlParams, Banner>
  /** What main renders now. Main reads it once on connect, then follows the event. */
  'htmlOverlays.targets.get': BackendRpcDefinition<undefined, HtmlOverlayTargets>
  'htmlOverlays.status.get': BackendRpcDefinition<undefined, HtmlOverlayStatuses>
  'htmlOverlays.stats': BackendRpcDefinition<undefined, HtmlOverlayStats>
  /** Main only (the admin role): how a page it hosts stands. */
  'htmlOverlays.host.report': BackendRpcDefinition<HtmlOverlayHostReportParams, HtmlOverlayStatuses>
  // --- end HTML overlays (plan 232) ---
  // --- Soundboard (plan 189) ---
  // --- Hide screen (plan 210 S7) ---
  'screen.hide': BackendRpcDefinition<ScreenHideParams, ScreenPrivacy>
  'screen.show': BackendRpcDefinition<undefined, ScreenPrivacy>
  'screen.privacy.get': BackendRpcDefinition<undefined, ScreenPrivacy>
  // --- end Hide screen (plan 210 S7) ---
  // --- Videorc Camera (plan 214 A4) ---
  'virtualCamera.status': BackendRpcDefinition<undefined, VirtualCameraStatus>
  /** The switch is saved (D4); the answer is the status it earns now. */
  'virtualCamera.set': BackendRpcDefinition<VirtualCameraSetParams, VirtualCameraStatus>
  /** Admin socket only: main's report of the extension or the Windows setup step. */
  'virtualCamera.platform.report': BackendRpcDefinition<
    VirtualCameraPlatformReportParams,
    VirtualCameraStatus
  >
  // --- end Videorc Camera (plan 214 A4) ---
  // --- SRT Camera (plan 255) ---
  'srtInput.get': BackendRpcDefinition<undefined, SrtInputState>
  /** Saves the switch, port or Connection; the camera rebinds while it runs. */
  'srtInput.set': BackendRpcDefinition<SrtInputSetParams, SrtInputState>
  /** A new passphrase (D4): every sender must be given it again. */
  'srtInput.renewPassphrase': BackendRpcDefinition<undefined, SrtInputState>
  // --- end SRT Camera (plan 255) ---
  // --- Camera low-light compensation (issue #1066) ---
  'camera.lowLight.get': BackendRpcDefinition<CameraLowLightParams, CameraLowLightState>
  /** Saved per camera and written to the device now; open or not. */
  'camera.lowLight.set': BackendRpcDefinition<CameraLowLightSetParams, CameraLowLightState>
  'sounds.list': BackendRpcDefinition<undefined, SoundboardState>
  'sounds.import': BackendRpcDefinition<SoundImportParams, Sound>
  'sounds.update': BackendRpcDefinition<SoundUpdateParams, Sound>
  'sounds.reorder': BackendRpcDefinition<SoundReorderParams, Sound[]>
  /** The remaining sounds. */
  'sounds.delete': BackendRpcDefinition<SoundIdParams, Sound[]>
  'sounds.settings': BackendRpcDefinition<SoundboardSettingsParams, SoundboardState>
  /** Start (or restart) the sound: the pad already applied its mode. */
  'sounds.play': BackendRpcDefinition<SoundIdParams, SoundPlayResult>
  /** A key, remote or `/sound` press: the backend applies the sound's mode. */
  'sounds.press': BackendRpcDefinition<SoundIdParams, SoundPressResult>
  /** No `id` stops every sound. The voices still playing. */
  'sounds.stop': BackendRpcDefinition<SoundStopParams, SoundsPlayback>
  // --- end soundboard (plan 189) ---
  // --- Chat commands (plan 226): every mutation answers with the whole state ---
  'chatCommands.list': BackendRpcDefinition<undefined, ChatCommandsState>
  'chatCommands.save': BackendRpcDefinition<ChatCommandSaveParams, ChatCommandsState>
  'chatCommands.delete': BackendRpcDefinition<ChatCommandIdParams, ChatCommandsState>
  'chatCommands.setListEnabled': BackendRpcDefinition<
    ChatCommandsListEnabledParams,
    ChatCommandsState
  >
  /** The streamer's `!go` in the Stream Manager: the reply to every chat (D9). */
  'chatCommands.post': BackendRpcDefinition<ChatCommandPostParams, ChatCommandPostResult>
  // --- end chat commands (plan 226) ---
  // --- Buddy look (plan 169 D9) ---
  'cohost.avatar.create': BackendRpcDefinition<CohostAvatarCreateParams, CohostAvatarAccepted>
  'cohost.avatar.redo': BackendRpcDefinition<CohostAvatarRedoParams, CohostAvatarAccepted>
  'cohost.avatar.keep': BackendRpcDefinition<CohostAvatarRequestIdParams, CohostSettings>
  'cohost.avatar.discard': BackendRpcDefinition<
    CohostAvatarRequestIdParams,
    CohostAvatarDraftStatus
  >
  'cohost.avatar.draft.get': BackendRpcDefinition<undefined, CohostAvatarDraftStatus>
  // --- end Buddy look (plan 169 D9) ---
  // --- Buddy library (plan 170 D12, D13) ---
  'cohost.library.get': BackendRpcDefinition<undefined, BuddyLibraryState>
  'cohost.library.sync': BackendRpcDefinition<CohostLibrarySyncParams, CohostLibraryAccepted>
  'cohost.library.use': BackendRpcDefinition<CohostLibraryUseParams, CohostLibraryAccepted>
  'cohost.library.update': BackendRpcDefinition<CohostLibraryUpdateParams, CohostLibraryAccepted>
  'cohost.library.delete': BackendRpcDefinition<CohostLibraryDeleteParams, CohostLibraryAccepted>
  // Plan 172 D10: a Buddy made only on this computer joins the library.
  'cohost.library.saveToLibrary': BackendRpcDefinition<undefined, CohostLibraryAccepted>
  // --- end Buddy library (plan 170) ---
  // --- Buddy overlay (plan 164) ---
  'cohost.buddy.status': BackendRpcDefinition<undefined, BuddyOverlaySnapshot>
  'buddy.overlay.set': BackendRpcDefinition<SetBuddyOverlayParams, OverlayTargetsInfo>
  // --- end Buddy overlay (plan 164) ---
  // --- Drawings for the pages (plan 260 S1.2e) ---
  'captions.preview.render': BackendRpcDefinition<CaptionPreviewRenderParams, OverlayPng>
  'buddy.bubble.render': BackendRpcDefinition<BuddyBubbleRenderParams, OverlayPng>
  // --- end Drawings for the pages (plan 260 S1.2e) ---
  // --- Buddy pets (plan 168, Phase A) ---
  'cohost.pet.list': BackendRpcDefinition<undefined, BuddyPetSummary[]>
  'cohost.pet.import': BackendRpcDefinition<CohostPetImportParams, BuddyPetSummary>
  'cohost.pet.remove': BackendRpcDefinition<CohostPetRemoveParams, CohostPetRemoved>
  'cohost.pet.react': BackendRpcDefinition<CohostPetReactParams, CohostPetReactAccepted>
  // --- end Buddy pets (plan 168, Phase A) ---
  // --- Buddy pets (plan 168, Phase F) ---
  'cohost.pet.creation.start': BackendRpcDefinition<undefined, BuddyPetCreationStatus>
  'cohost.pet.creation.status': BackendRpcDefinition<undefined, BuddyPetCreationStatus>
  'cohost.pet.creation.cancel': BackendRpcDefinition<CohostPetBuildIdParams, BuddyPetCreationStatus>
  'cohost.pet.identity': BackendRpcDefinition<CohostPetIdentityParams, BuddyPetCreationAccepted>
  'cohost.pet.sheet.generate': BackendRpcDefinition<
    CohostPetSheetGenerateParams,
    BuddyPetCreationAccepted
  >
  'cohost.pet.build': BackendRpcDefinition<CohostPetBuildIdParams, BuddyPetCreationAccepted>
  'cohost.pet.save': BackendRpcDefinition<CohostPetSaveParams, CohostPetSaved>
  // --- end Buddy pets (plan 168, Phase F) ---
  // --- Buddy pets (plan 168, Phase B) ---
  'buddy.overlay.clear': BackendRpcDefinition<ClearBuddyOverlayParams, OverlayTargetsInfo>
  // --- end Buddy pets (plan 168, Phase B) ---
  'cohost.report.get': BackendRpcDefinition<CohostReportGetParams, CohostReportPayload>
  'cohost.report.latest': BackendRpcDefinition<undefined, CohostReportPayload | null>
  // --- Know your viewers (plan 225 A5) ---
  'cohost.community.summary': BackendRpcDefinition<undefined, CommunitySummary>
  'cohost.community.list': BackendRpcDefinition<CommunityListParams, CommunityListPage>
  'cohost.community.suggestions': BackendRpcDefinition<undefined, CommunitySuggestionsPage>
  'cohost.community.person': BackendRpcDefinition<CommunityPersonParams, CommunityPerson>
  'cohost.community.update': BackendRpcDefinition<CommunityUpdateParams, CommunityPerson>
  'cohost.community.link': BackendRpcDefinition<CommunityLinkParams, CommunityPerson>
  'cohost.community.unlink': BackendRpcDefinition<CommunityUnlinkParams, CommunityUnlinkResult>
  'cohost.community.suggestion.dismiss': BackendRpcDefinition<
    CommunitySuggestionParams,
    CommunityAccepted
  >
  'cohost.community.suggestion.accept': BackendRpcDefinition<
    CommunitySuggestionParams,
    CommunityPerson
  >
  'cohost.community.forget': BackendRpcDefinition<CommunityPersonIdParams, CommunityAccepted>
  'cohost.community.forgetAll': BackendRpcDefinition<undefined, CommunityAccepted>
  'cohost.community.memory.delete': BackendRpcDefinition<CommunityIdParams, CommunityAccepted>
  'cohost.community.wave': BackendRpcDefinition<CommunityPersonIdParams, CommunityAccepted>
  'cohost.community.export': BackendRpcDefinition<CommunityExportParams, CommunityExportResult>
  'cohost.community.import': BackendRpcDefinition<CommunityImportParams, CommunityImportResult>
  // --- end Know your viewers (plan 225) ---
  // --- Agents (plan 209 S2, S3): renderer and admin ---
  'agents.status': BackendRpcDefinition<undefined, AgentsStatus>
  'agents.enable': BackendRpcDefinition<undefined, AgentsStatus>
  'agents.disable': BackendRpcDefinition<undefined, AgentsStatus>
  /** The token is in the answer once; show it, never store it. */
  'agents.create': BackendRpcDefinition<AgentsCreateParams, AgentCreated>
  'agents.remove': BackendRpcDefinition<AgentIdParams, AgentsStatus>
  'agents.activity.list': BackendRpcDefinition<
    AgentsActivityListParams | undefined,
    AgentsActivityPage
  >
  /** Stop (D12): every agent is cut and Agents turns off. */
  'agents.stop': BackendRpcDefinition<undefined, AgentsStatus>
  /** Renderer-only, per socket: the Studio's socket runs agent intents, so
   * it receives `agent.intent` and counts as "the Studio is open". */
  'agent.intent.listen': BackendRpcDefinition<undefined, AgentAcknowledged>
  /** Renderer-only: the Studio's answer to an `agent.intent` event. */
  'agent.intent.ack': BackendRpcDefinition<AgentIntentAckParams, AgentAcknowledged>
  /** Renderer-only: the Studio's projection for the Look tools. */
  'agent.surface.publish': BackendRpcDefinition<AgentSurfacePublishParams, AgentAcknowledged>
  // --- end Agents (plan 209) ---
  'liveChat.emotes.get': BackendRpcDefinition<undefined, ChatEmotesSettings>
  'liveChat.emotes.set': BackendRpcDefinition<ChatEmotesSettingsPatch, ChatEmotesSettings>
  'liveChat.moderation.request': BackendRpcDefinition<ModerationRequestParams, ModerationOperation>
  'liveChat.moderation.confirm': BackendRpcDefinition<
    ModerationOperationParams,
    ModerationOperation
  >
  'liveChat.moderation.cancel': BackendRpcDefinition<ModerationOperationParams, ModerationOperation>
  'liveChat.moderationOperations.list': BackendRpcDefinition<
    { sessionId: string },
    ModerationOperation[]
  >
  'cloud.marker.create': BackendRpcDefinition<
    import('./cloud-markers').CloudMarkerCreate,
    import('./cloud-markers').CloudMarker
  >
  'cloud.markers.list': BackendRpcDefinition<
    { showId: string },
    { markers: import('./cloud-markers').CloudMarker[]; revision: number }
  >
  'cloud.marker.get': BackendRpcDefinition<
    { showId: string; markerId: string },
    | { status: 'found'; marker: import('./cloud-markers').CloudMarker }
    | { status: 'deleted' }
    | { status: 'absent' }
  >
  'cloud.marker.delete': BackendRpcDefinition<
    { showId: string; markerId: string },
    { deleted: true }
  >
  'cloud.marker.voice.configure': BackendRpcDefinition<
    { showId: string; consent: boolean },
    import('./backend').CohostListening
  >
  'cloud.speech.overlay': BackendRpcDefinition<
    import('./cloud-speech').CloudSpeechOverlay,
    import('./cloud-speech').CloudSpeechOverlayResult
  >
  'cloud.speech.transcript': BackendRpcDefinition<
    { showId: string },
    import('./cloud-speech').HostTranscriptCue[]
  >
  'cloud.speech.sync': BackendRpcDefinition<
    import('./cloud-speech').CloudSpeechSync,
    import('./cloud-speech').CloudSpeechStatus
  >
  'cloud.speech.audio': BackendRpcDefinition<
    import('./cloud-speech').CloudSpeechPcm,
    import('./cloud-speech').CloudSpeechStatus
  >
  'cloud.speech.guests.sync': BackendRpcDefinition<
    import('./cloud-speech').CloudSpeechGuestSync,
    import('./cloud-speech').CloudSpeechGuestStatus
  >
  'cloud.speech.guests.audio': BackendRpcDefinition<
    import('./cloud-speech').CloudSpeechGuestPcm,
    import('./cloud-speech').CloudSpeechGuestStatus
  >
  'captions.status.get': BackendRpcDefinition<undefined, import('./backend').CaptionsStatus>
  'session.marker.voice.configure': BackendRpcDefinition<
    { sessionId: string; consent: boolean },
    import('./backend').CohostListening
  >
  'session.marker.create': BackendRpcDefinition<CreateMarkerParams, SessionMarker>
  'session.markers.list': BackendRpcDefinition<ListMarkersParams, MarkerPage>
  'session.marker.get': BackendRpcDefinition<MarkerParams, MarkerLookup>
  'session.marker.rename': BackendRpcDefinition<RenameMarkerParams, SessionMarker>
  'session.marker.delete': BackendRpcDefinition<MarkerParams, MarkerChanged>
  // Plan 199: an optional `{ seconds?: 30 | 60 }`; none is today's 30 s.
  'clip.mark': BackendRpcDefinition<
    | (ClipMarkParams & { operationId?: string; requestId?: string; source?: 'manual' | 'remote' })
    | undefined,
    ClipMarkedEvent
  >
  'clip.marks.list': BackendRpcDefinition<{ sessionId: string }, ClipMark[]>
  // --- Replay buffer (plan 181) ---
  'replay.status': BackendRpcDefinition<undefined, import('./backend').ReplayStateEvent>
  'replay.save': BackendRpcDefinition<
    import('./backend').ReplaySaveParams | undefined,
    import('./backend').ReplaySaveAccepted
  >
  // --- end replay buffer (plan 181) ---
}

export type BackendRpcMethod = keyof BackendRpcMethodMap
export type BackendRpcParams<TMethod extends BackendRpcMethod> =
  BackendRpcMethodMap[TMethod]['params']
export type BackendRpcResult<TMethod extends BackendRpcMethod> =
  BackendRpcMethodMap[TMethod]['result']

export interface BackendEventMap {
  'liveChat.totals': SessionChatTotals
  'audio.levels': AudioLevelsEvent
  'scheduledStreams.changed': ScheduledStreamEvent
  'devices.changed': DeviceList
  'entitlements.updated': EntitlementsSnapshot
  // Plan 215 A5: the account as the backend holds it, and why it changed.
  'account.changed': import('./backend').AccountChangedEvent
  'noiseCleanup.status': NoiseCleanupJob
  'cleanCut.status': CleanCutJob
  'recording.finalization': RecordingFinalizationEvent
  'platformAccounts.oauth.callback': OAuthCallbackResult
  'recording.status': RecordingStatus
  'stream.targets': StreamTargetsSnapshot
  'scene.changed': Scene
  'compositor.status': CompositorStatus
  'preview.live.status': PreviewLiveStatus
  'preview.surface.status': PreviewSurfaceStatus
  'preview.camera.status': PreviewCameraStatus
  'preview.screen.status': PreviewScreenStatus
  'capture.recovery.status': CaptureRecoveryStatus
  'diagnostics.stats': DiagnosticStats
  'cohost.state': CohostState
  // Plan 209 S20: the final answer to a `cohost.act`.
  'cohost.act.result': CohostActAnswer
  /** The whole secret-free cloud status, on every change (plan 184). */
  'cloud.state': CloudStatus
  /** Plan 224: one per new "wants to join", for the Studio's alert. */
  'cloud.room.requests': CloudRoomRequest
  /** Plan 234 T3: an overlay for the host's renderer to send to the room. */
  'cloud.room.overlay': CloudRoomOverlayEvent
  'cloud.room.presentation': CloudRoomPresentationEvent
  'cloud.clip.job': CloudClipJob
  'cloud.recordings.download': CloudRecordingDownloadEvent
  /** Plan 249 S22: one file of a separate-files import job. */
  'cloud.iso.import': CloudIsoImportEvent
  /** Plan 223: the full alert list on every change. */
  'watchdog.alerts': WatchdogAlertsView
  'cohost.report.saved': CohostReportSavedEvent
  /** Plan 225: the community summary, after anything that changed it. */
  'cohost.community.changed': CommunitySummary
  // --- Overlay layout (plan 164) ---
  'overlays.layout': OverlayLayout
  // --- end overlay layout (plan 164) ---
  // --- UI settings store (plan 220 S1.4a): one batch, to every window ---
  'ui.settings.changed': UiSettingsChange
  // --- Banners (plan 186): the full list, to every window ---
  'banners.changed': Banner[]
  // --- HTML overlays (plan 232): what main renders, and where each stands ---
  'htmlOverlays.targets': HtmlOverlayTargets
  'htmlOverlays.status': HtmlOverlayStatuses
  // --- Soundboard (plan 189): the whole state and the playing voices, to every window ---
  'sounds.changed': SoundboardState
  // --- Chat commands (plan 226): the whole state, and replies that couldn't go out ---
  'chatCommands.changed': ChatCommandsState
  'chatCommands.replyFailed': ChatCommandReplyFailed
  // --- Hide screen (plan 210 S7): the state, on every hide and show ---
  'remote.state': { screenHidden: boolean; [key: string]: unknown }
  'screen.privacy.changed': ScreenPrivacy
  // --- Videorc Camera (plan 214 A4): the status, on every change ---
  'virtualCamera.changed': VirtualCameraStatus
  // --- SRT Camera (plan 255): the setting and the camera's status, on every change ---
  'srtInput.changed': SrtInputState
  'sounds.playback': SoundsPlayback
  // --- Buddy look (plan 169 D9) ---
  'cohost.avatar.progress': CohostAvatarProgressEvent
  'cohost.avatar.draft': CohostAvatarDraft
  // --- end Buddy look (plan 169 D9) ---
  // --- Buddy library (plan 170 D12) ---
  'cohost.library.changed': BuddyLibraryState
  // --- end Buddy library (plan 170) ---
  // --- Buddy overlay (plan 164) ---
  'cohost.buddy.state': BuddyOverlaySnapshot
  // --- end Buddy overlay (plan 164) ---
  // --- Buddy pets (plan 168, Phase F) ---
  'cohost.pet.identity.read': BuddyPetIdentityReadEvent
  'cohost.pet.sheet.generated': BuddyPetSheetGeneratedEvent
  'cohost.pet.build.progress': BuddyPetBuildProgressEvent
  /** Plan 249 S5: public animator inputs for a cloud output's animator twin. */
  'cohost.pet.animator': CohostPetAnimatorEvent
  // --- end Buddy pets (plan 168, Phase F) ---
  'cloud.marker.voice.status': { showId: string; listening: import('./backend').CohostListening }
  'cloud.marker.created': import('./cloud-markers').CloudMarker
  'captions.status': import('./backend').CaptionsStatus
  'session.marker.voice.status': {
    sessionId: string
    listening: import('./backend').CohostListening
  }
  'session.marker.voice.refused': { message: string }
  'session.marker.created': SessionMarker
  'session.marker.changed': MarkerChanged
  'clip.marked': ClipMarkedEvent
  // --- Replay buffer (plan 181) ---
  'replay.state': import('./backend').ReplayStateEvent
  'replay.saved': import('./backend').ReplaySavedEvent
  'replay.saveFailed': import('./backend').ReplaySaveFailedEvent
  // --- end replay buffer (plan 181) ---
  'performance.check.progress': PerformanceCheckProgress
  'performance.check.completed': PerformanceCheckState
  'liveChat.emotes': ChatEmotesSettings
  'liveChat.moderationOperation': ModerationOperation
  'youtube.quota': YouTubeQuotaStatus
  'discord.announce.changed': DiscordAnnounceSnapshot
  // --- Agents (plan 209): renderer sockets only ---
  'agents.status': AgentsStatus
  'agents.activity': AgentActivityEntry
  'agent.intent': AgentIntentEvent
  'agent.intent.cancel': AgentIntentCancelEvent
  // --- end Agents (plan 209) ---
}

export type BackendEvent = keyof BackendEventMap

type RuntimeBackendRpcContract = {
  params: RuntimeSchema<unknown>
  result: RuntimeSchema<unknown>
}

const boundedString = stringSchema({ minLength: 1, maxLength: 16_384 })
const boundedPath = stringSchema({ minLength: 1, maxLength: 32_768 })
const timestamp = stringSchema({ minLength: 1, maxLength: 128 })
// Minutes east of UTC; real zones span -12:00 to +14:00.
const utcOffsetMinutes = numberSchema({ integer: true, min: -1_080, max: 1_080 })
const optionalText = optionalSchema(stringSchema({ maxLength: 16_384 }))
const boundedBackendPayloadSchema = boundedJsonValueSchema()
const boundedBackendParamValueSchema = boundedJsonValueSchema({
  allowUndefinedObjectProperties: true
})
const boundedBackendParamsSchema = optionalSchema(boundedBackendParamValueSchema)
const MAX_BACKEND_WIRE_MESSAGE_CHARS = 16_000_000
// Plan 249 S24: a kept or accepted presentation carries base64 PNGs of up to
// 1 MiB each (the static stack's own limit), within the wire's total.
const presentationValueSchema = boundedJsonValueSchema({ maxStringLength: 1_100_000 })
const nonNegativeInteger = numberSchema({
  integer: true,
  min: 0,
  max: Number.MAX_SAFE_INTEGER
})
// Plan 253 S7: a reported duration, the latency contract's `NET_MAX_MS`.
const latencyReportMs = numberSchema({ integer: true, min: 0, max: 60_000 })
const positiveSafeInteger = numberSchema({
  integer: true,
  min: 1,
  max: Number.MAX_SAFE_INTEGER
})

function boundedSemanticValue(
  description: string,
  semanticSchema: RuntimeSchema<unknown>
): RuntimeSchema<unknown> {
  return runtimeSchema(description, (value, path) => {
    boundedBackendPayloadSchema.parse(value, path)
    semanticSchema.parse(value, path)
    return value
  })
}

const accountSchema = objectSchema(
  {
    status: enumSchema(['signed-out', 'signed-in']),
    username: optionalText,
    displayName: optionalText,
    email: optionalText,
    avatarUrl: optionalText
  },
  { allowUnknown: false }
) as RuntimeSchema<VideorcAccountSnapshot>

const toolStatusSchema = objectSchema(
  {
    path: boundedPath,
    available: booleanSchema,
    version: optionalText,
    message: optionalText
  },
  { allowUnknown: false }
)

const backendHealthSchema = objectSchema(
  {
    status: boundedString,
    version: boundedString,
    platform: boundedString,
    ffmpeg: toolStatusSchema,
    databasePath: boundedPath,
    secretStoreBackend: boundedString
  },
  { allowUnknown: false }
) as RuntimeSchema<BackendHealth>

const entitlementCapabilitySchema = objectSchema(
  {
    featureId: enumSchema([
      'local-recording',
      'livestreaming',
      'multistreaming',
      'cloud-ai',
      'noise-cleanup',
      'live-cohost'
    ]),
    state: enumSchema(['enabled', 'disabled', 'developer-override']),
    reason: optionalText
  },
  { allowUnknown: false }
)

const entitlementsSchema = objectSchema(
  {
    schemaVersion: nonNegativeInteger,
    tier: enumSchema(['basic', 'premium', 'developer']),
    // Plan 185 D2: the plan is a field beside the tier, never a tier value.
    plan: optionalSchema(enumSchema(['premium', 'max'])),
    source: enumSchema([
      'local-default',
      'env-override',
      'creem',
      'manual',
      'signed-cache',
      'future-license'
    ]),
    capabilities: arraySchema(entitlementCapabilitySchema, { maxLength: 32 }),
    limits: objectSchema(
      {
        recording: objectSchema(
          {
            maxWidth: numberSchema({ integer: true, min: 1, max: 65_536 }),
            maxHeight: numberSchema({ integer: true, min: 1, max: 65_536 }),
            maxFps: numberSchema({ integer: true, min: 1, max: 1000 }),
            maxBitrateKbps: optionalSchema(nonNegativeInteger)
          },
          { allowUnknown: false }
        ),
        streaming: objectSchema(
          {
            maxWidth: numberSchema({ integer: true, min: 1, max: 65_536 }),
            maxHeight: numberSchema({ integer: true, min: 1, max: 65_536 }),
            maxFps: numberSchema({ integer: true, min: 1, max: 1000 }),
            maxBitrateKbps: nonNegativeInteger,
            maxDestinations: numberSchema({ integer: true, min: 1, max: 1000 })
          },
          { allowUnknown: false }
        )
      },
      { allowUnknown: false }
    ),
    checkedAt: optionalSchema(timestamp),
    expiresAt: optionalSchema(timestamp)
  },
  { allowUnknown: false }
) as RuntimeSchema<EntitlementsSnapshot>

// Plan 210 S4: a small JPEG of an app's front window. 2 MB of base64 is far
// past a 320 px picture; anything else is not a picture the picker draws.
const appPreviewPictureSchema = runtimeSchema<string>('a JPEG data URL', (value, path) => {
  const url = stringSchema({ minLength: 1, maxLength: 2_000_000 }).parse(value, path)
  if (!url.startsWith('data:image/jpeg;base64,'))
    throw new RuntimeSchemaError(path, 'a JPEG data URL')
  return url
})

const scenePictureTargetSchema = unionSchema([
  objectSchema({ kind: literalSchema('app'), bundleId: boundedString }, { allowUnknown: false }),
  objectSchema({ kind: literalSchema('window'), windowId: boundedString }, { allowUnknown: false }),
  objectSchema({ kind: literalSchema('display'), screenId: boundedString }, { allowUnknown: false })
])
const scenePictureJpegSchema = runtimeSchema<string>('base64 JPEG bytes', (value, path) => {
  const jpeg = stringSchema({ minLength: 4, maxLength: 2_000_000 }).parse(value, path)
  if (!jpeg.startsWith('/9j/') || !/^[A-Za-z0-9+/]+={0,2}$/.test(jpeg) || jpeg.length % 4 !== 0)
    throw new RuntimeSchemaError(path, 'base64 JPEG bytes')
  return jpeg
})

const deviceSchema = objectSchema(
  {
    app: optionalSchema(
      objectSchema(
        {
          bundleId: boundedString,
          name: boundedString,
          pid: numberSchema({ integer: true, min: 0, max: 2_147_483_647 })
        },
        { allowUnknown: false }
      )
    ),
    windowTitle: optionalText,
    // Plan 213 F1: a display's UUID, its identity across reconnects.
    displayUuid: optionalText,
    // Plan 279 M1: a camera's alternate id across twin plug/unplug.
    alternateId: optionalText,
    // Plan 263 R3: cameras only, the computer's built-in camera.
    builtin: optionalSchema(booleanSchema),
    // Windows displays only: what an old position-based screen ID must mean.
    onlyKnownDisplay: optionalSchema(booleanSchema),
    id: boundedString,
    name: boundedString,
    kind: enumSchema(['screen', 'window', 'camera', 'microphone', 'system-audio']),
    status: enumSchema(['available', 'unavailable', 'permission-required']),
    detail: optionalText,
    width: optionalSchema(numberSchema({ integer: true, min: 0, max: 65_536 })),
    height: optionalSchema(numberSchema({ integer: true, min: 0, max: 65_536 }))
  },
  { allowUnknown: false }
)

const deviceListSchema = objectSchema(
  {
    devices: arraySchema(deviceSchema, { maxLength: 10_000 }),
    warnings: arraySchema(stringSchema({ maxLength: 16_384 }), { maxLength: 1000 })
  },
  { allowUnknown: false }
) as RuntimeSchema<DeviceList>

const recordingStatusSchema = objectSchema(
  {
    state: enumSchema(['idle', 'starting', 'recording', 'streaming', 'stopping', 'failed']),
    sessionId: optionalText,
    outputPath: optionalSchema(boundedPath),
    streamUrl: optionalText,
    startedAt: optionalSchema(timestamp),
    audioTracks: optionalSchema(arraySchema(boundedBackendPayloadSchema, { maxLength: 32 })),
    pipeline: optionalSchema(boundedBackendPayloadSchema),
    durationMs: optionalSchema(numberSchema({ min: 0 })),
    message: optionalText,
    replayOnly: optionalSchema(booleanSchema),
    // Plan 215 D1: the running session's word on live scene edits.
    acceptsLiveSceneEdits: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<RecordingStatus>

// --- Replay buffer (plan 181) ---
const replayParamsSchema = objectSchema(
  {
    seconds: numberSchema({ integer: true, min: 1, max: 3600 }),
    auto: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
)
const replayStateEventSchema = objectSchema(
  {
    state: enumSchema(['off', 'starting', 'on', 'error']),
    sessionId: optionalText,
    seconds: numberSchema({ integer: true, min: 0, max: 3600 }),
    bufferedSeconds: numberSchema({ min: 0 }),
    replayOnly: optionalSchema(booleanSchema),
    reason: optionalSchema(stringSchema({ maxLength: 2000 })),
    segmentFiles: optionalSchema(nonNegativeInteger)
  },
  { allowUnknown: false }
) as RuntimeSchema<import('./backend').ReplayStateEvent>
const replaySaveAcceptedSchema = objectSchema(
  {
    saveId: boundedString,
    sessionId: boundedString,
    queued: optionalSchema(booleanSchema),
    // Plan 199: the length this save takes, always present.
    seconds: numberSchema({ integer: true, min: 0, max: 3600 })
  },
  { allowUnknown: false }
) as RuntimeSchema<import('./backend').ReplaySaveAccepted>
// Plan 199: a press asks for 30 or 60 seconds, or names no length (today's
// 30 s). `clip.mark` and `replay.save` share the shape; absent params stay
// valid for every older caller.
const clipLengthSchema = unionSchema([literalSchema(30), literalSchema(60)])
const clipLengthParamsSchema = optionalSchema(
  objectSchema({ seconds: optionalSchema(clipLengthSchema) }, { allowUnknown: false })
)
const replaySavedEventSchema = objectSchema(
  {
    saveId: boundedString,
    sessionId: boundedString,
    replaySessionId: boundedString,
    path: boundedPath,
    seconds: numberSchema({ integer: true, min: 0, max: 3600 }),
    coveredSeconds: numberSchema({ min: 0 }),
    complete: booleanSchema,
    source: optionalSchema(enumSchema(['voice', 'manual']))
  },
  { allowUnknown: false }
) as RuntimeSchema<import('./backend').ReplaySavedEvent>
const replaySaveFailedEventSchema = objectSchema(
  {
    saveId: boundedString,
    sessionId: optionalText,
    reason: stringSchema({ minLength: 1, maxLength: 64 }),
    message: stringSchema({ minLength: 1, maxLength: 2000 })
  },
  { allowUnknown: false }
) as RuntimeSchema<import('./backend').ReplaySaveFailedEvent>
// --- end replay buffer (plan 181) ---

const videoSettingsSchema = objectSchema(
  {
    preset: enumSchema([
      'tutorial-540p30',
      'tutorial-720p30',
      'tutorial-1080p30',
      'tutorial-1440p30',
      'record-4k30',
      'record-4k60-experimental',
      'stream-safe-1080p30',
      'stream-safe-1080p60',
      'stream-youtube-1080p30',
      'stream-youtube-1080p60',
      'stream-youtube-4k30',
      'stream-1080p60',
      'vertical-1080x1920',
      'custom'
    ]),
    width: numberSchema({ integer: true, min: 1, max: 65_536 }),
    height: numberSchema({ integer: true, min: 1, max: 65_536 }),
    fps: numberSchema({ integer: true, min: 1, max: 1000 }),
    bitrateKbps: numberSchema({ integer: true, min: 1, max: 1_000_000 })
  },
  { allowUnknown: false }
) as RuntimeSchema<VideoSettings>

const streamOutputTopologyRoleSchema = enumSchema(['shared', 'recording', 'stream'])
const streamOutputBridgeSchema = enumSchema([
  'raw-yuv420p',
  'videotoolbox-h264-annex-b',
  'videotoolbox-h264-mpegts',
  'windows-media-foundation-h264-mpegts'
])
const compositorBackendSchema = enumSchema(['metal', 'd3d11', 'gles', 'cpu', 'cpu-fallback'])
const encodeBackendSchema = enumSchema([
  'software-x264',
  'hardware-videotoolbox',
  'hardware-vaapi',
  'hardware-media-foundation',
  'software-media-foundation',
  'software-open-h264',
  'hardware-qsv'
])
const windowsH264EncoderPreferenceSchema = enumSchema(['auto', 'quick-sync', 'software'])
const encoderPreferenceStateSchema = objectSchema({
  preference: windowsH264EncoderPreferenceSchema,
  quickSyncAvailable: booleanSchema,
  envOverride: booleanSchema
}) as RuntimeSchema<EncoderPreferenceState>
const encoderPreferenceSetParamsSchema = objectSchema(
  { preference: windowsH264EncoderPreferenceSchema },
  { allowUnknown: false }
) as RuntimeSchema<EncoderPreferenceSetParams>
const metricsJournalStateSchema = objectSchema({
  enabled: booleanSchema,
  setting: booleanSchema,
  envOverride: booleanSchema
}) as RuntimeSchema<MetricsJournalState>
const metricsJournalSetParamsSchema = objectSchema(
  { enabled: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<MetricsJournalSetParams>
const usageStatsStateSchema = objectSchema(
  { enabled: booleanSchema, envDisabled: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<UsageStatsState>
const usageStatsSetParamsSchema = objectSchema(
  { enabled: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<UsageStatsSetParams>
// Plan 237: the stream report email.
const streamReportEmailStateSchema = objectSchema(
  {
    signedIn: booleanSchema,
    email: optionalSchema(stringSchema({ maxLength: 320 })),
    enabled: nullableSchema(booleanSchema),
    history: optionalSchema(booleanSchema),
    envDisabled: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<StreamReportEmailState>
const streamReportEmailSetParamsSchema = objectSchema(
  { enabled: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<StreamReportEmailSetParams>
const streamReportSendResultSchema = objectSchema(
  {
    status: enumSchema([
      'sent',
      'already-sent',
      'disabled',
      'no-stream',
      'signed-out',
      'rate-limited',
      'unavailable',
      'failed'
    ]),
    email: optionalSchema(stringSchema({ maxLength: 320 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<StreamReportSendResult>
const streamOutputTopologyProbeStateSchema = enumSchema([
  'not-required',
  'passed',
  'rejected',
  'unsupported'
])

const streamOutputTopologyProbeParamsFields = objectSchema(
  {
    ffmpegPath: optionalSchema(boundedPath),
    streamProfile: videoSettingsSchema,
    recordingProfile: optionalSchema(videoSettingsSchema),
    outputRoles: arraySchema(streamOutputTopologyRoleSchema, { maxLength: 2 })
  },
  { allowUnknown: false }
)

const performanceCheckDimension = numberSchema({ integer: true, min: 16, max: 8192 })
const performanceCheckRunParamsSchema = objectSchema(
  {
    ceilingWidth: performanceCheckDimension,
    ceilingHeight: performanceCheckDimension,
    ceilingFps: numberSchema({ integer: true, min: 1, max: 240 }),
    separateSourceRecordings: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<PerformanceCheckRunParams>

const performanceCheckRungFields = {
  video: videoSettingsSchema,
  verdict: enumSchema(['passed', 'failed', 'skipped']),
  encodeBackend: optionalSchema(encodeBackendSchema),
  compositorBackend: optionalSchema(compositorBackendSchema),
  encoderSpeed: optionalSchema(numberSchema({ min: 0 })),
  deliveredFps: optionalSchema(numberSchema({ min: 0 })),
  drainAfterStopMs: optionalSchema(nonNegativeInteger),
  reasons: arraySchema(stringSchema({ maxLength: 64 }), { maxLength: 16 })
}

const performanceCheckRungSchema = objectSchema({
  ...performanceCheckRungFields,
  // #3117: the same rung on the D3D11 path, beside the CPU verdict.
  d3d11: optionalSchema(objectSchema(performanceCheckRungFields))
})

const performanceCheckStateSchema = objectSchema({
  lastRunNotRecorded: optionalSchema(enumSchema(['host-busy'])),
  running: booleanSchema,
  result: optionalSchema(
    objectSchema({
      capabilityKey: stringSchema({ maxLength: 128 }),
      checkedAt: stringSchema({ maxLength: 64 }),
      appVersion: stringSchema({ maxLength: 64 }),
      durationMs: nonNegativeInteger,
      recommended: videoSettingsSchema,
      belowFloor: booleanSchema,
      rungs: arraySchema(performanceCheckRungSchema, { maxLength: 16 })
    })
  ),
  stale: booleanSchema,
  owed: optionalSchema(enumSchema(['now', 'later']))
}) as RuntimeSchema<PerformanceCheckState>

const performanceCheckProgressSchema = objectSchema({
  rungIndex: nonNegativeInteger,
  rungCount: nonNegativeInteger,
  video: videoSettingsSchema
}) as RuntimeSchema<PerformanceCheckProgress>

const streamOutputTopologyProbeParamsSchema = runtimeSchema<StreamOutputTopologyProbeParams>(
  'a secret-free stream output topology probe',
  (value, path) => {
    const parsed = streamOutputTopologyProbeParamsFields.parse(
      value,
      path
    ) as StreamOutputTopologyProbeParams
    validateStreamOutputTopologyRoles(parsed, path, false)
    return parsed
  }
)

const streamOutputTopologyProbeResultFields = objectSchema(
  {
    capabilityKey: stringSchema({ minLength: 1, maxLength: 256 }),
    streamProfile: videoSettingsSchema,
    recordingProfile: optionalSchema(videoSettingsSchema),
    outputRoles: arraySchema(streamOutputTopologyRoleSchema, { maxLength: 2 }),
    requestedBridgeOutput: streamOutputBridgeSchema,
    effectiveBridgeOutput: streamOutputBridgeSchema,
    effectiveEncodeBackend: encodeBackendSchema,
    probeState: streamOutputTopologyProbeStateSchema,
    fallbackReason: optionalSchema(stringSchema({ minLength: 1, maxLength: 480 })),
    encoderSelectionReason: optionalSchema(stringSchema({ minLength: 1, maxLength: 480 }))
  },
  { allowUnknown: false }
)

const streamOutputTopologyProbeResultSchema = boundedSemanticValue(
  'a completed stream output topology probe',
  runtimeSchema<StreamOutputTopologyProbeResult>(
    'a completed stream output topology probe',
    (value, path) => {
      const parsed = streamOutputTopologyProbeResultFields.parse(
        value,
        path
      ) as StreamOutputTopologyProbeResult
      validateStreamOutputTopologyRoles(parsed, path, true)
      if (!/^stream-output-topology-v1:[0-9a-f]{64}$/.test(parsed.capabilityKey)) {
        throw new RuntimeSchemaError(`${path}.capabilityKey`, 'a versioned SHA-256 capability key')
      }
      const fallbackVerdict =
        parsed.probeState === 'rejected' || parsed.probeState === 'unsupported'
      if (fallbackVerdict && !parsed.fallbackReason) {
        throw new RuntimeSchemaError(
          `${path}.fallbackReason`,
          'a non-empty reason for a rejected or unsupported topology'
        )
      }
      if (!fallbackVerdict && parsed.fallbackReason !== undefined) {
        throw new RuntimeSchemaError(
          `${path}.fallbackReason`,
          'absent for a passed or not-required topology'
        )
      }
      if (parsed.requestedBridgeOutput !== parsed.effectiveBridgeOutput && !parsed.fallbackReason) {
        throw new RuntimeSchemaError(
          `${path}.fallbackReason`,
          'a non-empty reason when the effective bridge differs'
        )
      }
      return parsed
    }
  )
) as RuntimeSchema<StreamOutputTopologyProbeResult>

// Every StreamPlatform on the wire: TikTok, Instagram and Facebook's stream-key
// card are manual-key destinations, so they show up in stream target
// snapshots, OAuth callback results (refused, but typed) and co-host question
// provenance exactly like the OAuth platforms. Per-platform lists cap at
// STREAM_PLATFORMS.length, never a literal.
const streamPlatformSchema = enumSchema(STREAM_PLATFORMS) as RuntimeSchema<StreamPlatform>

// --- Discord go-live announcement (plan 187) ---
const DISCORD_MAX_TARGETS = 64
const DISCORD_MAX_WEBHOOKS = 10
const discordIdSchema = stringSchema({ minLength: 1, maxLength: 128 })
const discordShortText = stringSchema({ maxLength: 512 })
const discordPingSchema = enumSchema(['none', 'here', 'everyone'])
const discordPostAsSchema = unionSchema([
  objectSchema({ kind: literalSchema('automatic') }, { allowUnknown: false }),
  objectSchema(
    { kind: literalSchema('platform'), accountId: discordIdSchema },
    { allowUnknown: false }
  ),
  objectSchema({ kind: literalSchema('videorc') }, { allowUnknown: false }),
  objectSchema({ kind: literalSchema('webhook') }, { allowUnknown: false })
])
const discordLastPostSchema = objectSchema(
  {
    at: discordShortText,
    messageUrl: optionalSchema(discordShortText),
    state: enumSchema(['live', 'ended'])
  },
  { allowUnknown: false }
)
const discordAnnounceErrorSchema = objectSchema(
  {
    code: enumSchema(['webhook-deleted', 'unreachable', 'rejected']),
    at: discordShortText
  },
  { allowUnknown: false }
)
// One webhook: its Discord id and masked tail, never a URL or token.
const discordWebhookSnapshotSchema = objectSchema(
  {
    id: discordIdSchema,
    name: optionalSchema(discordShortText),
    hint: discordShortText,
    lastPost: optionalSchema(discordLastPostSchema),
    lastError: optionalSchema(discordAnnounceErrorSchema)
  },
  { allowUnknown: false }
)
// --- Linux desktop setup (plan 257 S18): strict, small, no paths ---
const linuxBusServiceStateSchema = enumSchema(['running', 'activatable', 'missing', 'unknown'])
const linuxDeviceCountSchema = numberSchema({ integer: true, min: 0, max: 4096 })
const linuxDesktopCheckSchema = objectSchema(
  {
    secretService: linuxBusServiceStateSchema,
    portal: objectSchema(
      {
        frontend: linuxBusServiceStateSchema,
        screenCastVersion: optionalSchema(numberSchema({ integer: true, min: 0, max: 1000 })),
        backends: arraySchema(stringSchema({ minLength: 1, maxLength: 64 }), { maxLength: 32 }),
        detail: optionalSchema(stringSchema({ maxLength: 1024 }))
      },
      { allowUnknown: false }
    ),
    groups: arraySchema(
      objectSchema(
        {
          name: stringSchema({ minLength: 1, maxLength: 32 }),
          exists: booleanSchema,
          member: booleanSchema,
          devices: linuxDeviceCountSchema,
          accessible: linuxDeviceCountSchema
        },
        { allowUnknown: false }
      ),
      { maxLength: 8 }
    ),
    currentDesktop: optionalSchema(stringSchema({ maxLength: 256 })),
    graphicsCardLockedOut: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<LinuxDesktopCheck>
const discordAnnounceSnapshotSchema = objectSchema(
  {
    webhooks: arraySchema(discordWebhookSnapshotSchema, { maxLength: DISCORD_MAX_WEBHOOKS }),
    enabled: booleanSchema,
    ping: discordPingSchema,
    branding: booleanSchema,
    postAs: discordPostAsSchema,
    excludedTargetIds: arraySchema(discordIdSchema, { maxLength: DISCORD_MAX_TARGETS }),
    linkOverrides: recordSchema(discordShortText, { maxKeys: DISCORD_MAX_TARGETS }),
    identities: arraySchema(
      objectSchema(
        {
          postAs: discordPostAsSchema,
          name: discordShortText,
          platform: optionalSchema(streamPlatformSchema),
          avatarUrl: optionalSchema(stringSchema({ maxLength: 4096 }))
        },
        { allowUnknown: false }
      ),
      { maxLength: 64 }
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<DiscordAnnounceSnapshot>
// --- Agents (plan 209): strict shapes, no nulls, no tokens past agents.create ---
const AGENT_NAME_MAX_CHARS = 40
const AGENT_TOOL_NAME_MAX_CHARS = 40
const AGENT_ACTIVITY_MAX_ROWS = 1000
const agentClientKindSchema = enumSchema([
  'claude-desktop',
  'claude-code',
  'cursor',
  'codex',
  'vs-code',
  'other'
])
const agentActivityOutcomeSchema = enumSchema(['ok', 'refused', 'failed', 'timeout'])
const agentIdSchema = stringSchema({ minLength: 1, maxLength: 128 })
const agentNameSchema = stringSchema({ minLength: 1, maxLength: AGENT_NAME_MAX_CHARS * 4 })
const agentToolNameSchema = stringSchema({ minLength: 1, maxLength: AGENT_TOOL_NAME_MAX_CHARS })
const agentLastActionSchema = objectSchema(
  { tool: agentToolNameSchema, at: timestamp, outcome: agentActivityOutcomeSchema },
  { allowUnknown: false }
)
const agentSummarySchema = objectSchema(
  {
    id: agentIdSchema,
    name: agentNameSchema,
    client: agentClientKindSchema,
    createdAt: timestamp,
    lastUsedAt: optionalSchema(timestamp),
    lastAction: optionalSchema(agentLastActionSchema),
    connected: booleanSchema,
    // Plan 266: the agent's tool sets, Ask-first switch and plan-209 grant.
    toolSets: optionalSchema(
      arraySchema(
        enumSchema([
          'look',
          'run-the-show',
          'arrange',
          'chat-and-sidekick',
          'go-live',
          'library',
          'setup',
          'cloud-room'
        ]),
        { maxLength: 8 }
      )
    ),
    askFirst: optionalSchema(booleanSchema),
    plan209Only: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<AgentSummary>
const agentsStatusSchema = objectSchema(
  {
    enabled: booleanSchema,
    port: optionalSchema(numberSchema({ integer: true, min: 1, max: 65_535 })),
    bindError: optionalSchema(stringSchema({ maxLength: 1024 })),
    bindErrorKind: optionalSchema(enumSchema(['ports-busy', 'other'])),
    discoveryPath: optionalSchema(boundedPath),
    agents: arraySchema(agentSummarySchema, { maxLength: 64 }),
    connectedCount: nonNegativeInteger,
    studioOpen: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<AgentsStatus>
const agentsCreateParamsSchema = objectSchema(
  { name: agentNameSchema, client: agentClientKindSchema },
  { allowUnknown: false }
) as RuntimeSchema<AgentsCreateParams>
const agentCreatedSchema = objectSchema(
  { agent: agentSummarySchema, token: stringSchema({ minLength: 1, maxLength: 256 }) },
  { allowUnknown: false }
) as RuntimeSchema<AgentCreated>
const agentIdParamsSchema = objectSchema(
  { id: agentIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<AgentIdParams>
const agentActivityEntrySchema = objectSchema(
  {
    id: agentIdSchema,
    at: timestamp,
    agentId: agentIdSchema,
    agentName: agentNameSchema,
    tool: agentToolNameSchema,
    summary: stringSchema({ maxLength: 512 }),
    outcome: agentActivityOutcomeSchema,
    message: optionalSchema(stringSchema({ maxLength: 2048 })),
    // Plan 209 S6 (D11): the filled notice of a successful onAir call, on
    // the `agents.activity` event only; stored rows never carry it.
    notice: optionalSchema(stringSchema({ minLength: 1, maxLength: 2048 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<AgentActivityEntry>
const agentsActivityListParamsSchema = objectSchema(
  {
    limit: optionalSchema(numberSchema({ integer: true, min: 1, max: AGENT_ACTIVITY_MAX_ROWS })),
    agentId: optionalSchema(agentIdSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<AgentsActivityListParams>
const agentsActivityPageSchema = objectSchema(
  { entries: arraySchema(agentActivityEntrySchema, { maxLength: AGENT_ACTIVITY_MAX_ROWS }) },
  { allowUnknown: false }
) as RuntimeSchema<AgentsActivityPage>
const agentIntentEventSchema = objectSchema(
  {
    intentId: agentIdSchema,
    agentId: agentIdSchema,
    agentName: agentNameSchema,
    tool: agentToolNameSchema,
    args: boundedBackendParamValueSchema,
    deadlineAt: optionalSchema(numberSchema({ integer: true, min: 0 })),
    generation: optionalSchema(numberSchema({ integer: true, min: 0 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<AgentIntentEvent>
const agentIntentCancelEventSchema = objectSchema(
  {
    generation: numberSchema({ integer: true, min: 0 }),
    agentId: optionalSchema(agentIdSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<AgentIntentCancelEvent>
const agentIntentAckParamsSchema = objectSchema(
  {
    intentId: agentIdSchema,
    ok: booleanSchema,
    message: optionalSchema(stringSchema({ maxLength: 2048 })),
    result: optionalSchema(boundedBackendParamValueSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<AgentIntentAckParams>
// Scene list entries: id/name, 1-based position, display key, screen words
// (shows) and onStream. The publisher and list_scenes catalog allowlist those
// fields; the bounded projection also carries the other Studio tool families.
const agentSurfacePublishParamsSchema = objectSchema(
  { surface: boundedBackendParamValueSchema },
  { allowUnknown: false }
) as RuntimeSchema<AgentSurfacePublishParams>
const agentAcknowledgedSchema = objectSchema(
  { ok: literalSchema(true) },
  { allowUnknown: false }
) as RuntimeSchema<AgentAcknowledged>
// --- end Agents (plan 209) ---

const discordAnnounceUpdateParamsSchema = objectSchema(
  {
    enabled: optionalSchema(booleanSchema),
    ping: optionalSchema(discordPingSchema),
    branding: optionalSchema(booleanSchema),
    postAs: optionalSchema(discordPostAsSchema),
    excludedTargetIds: optionalSchema(
      arraySchema(discordIdSchema, { maxLength: DISCORD_MAX_TARGETS })
    ),
    linkOverride: optionalSchema(
      objectSchema(
        { targetId: discordIdSchema, link: optionalSchema(discordShortText) },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<DiscordAnnounceUpdateParams>
const discordWebhookSaveParamsSchema = objectSchema(
  { url: stringSchema({ minLength: 1, maxLength: 2048 }) },
  { allowUnknown: false }
) as RuntimeSchema<DiscordWebhookSaveParams>
const discordWebhookRemoveParamsSchema = objectSchema(
  { webhookId: discordIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<DiscordWebhookRemoveParams>
const discordLinkTargetsSchema = arraySchema(
  objectSchema(
    {
      id: discordIdSchema,
      platform: streamPlatformSchema,
      label: discordShortText,
      authMode: enumSchema(['manual-rtmp', 'oauth']),
      accountId: optionalSchema(discordIdSchema),
      outputOrientation: optionalSchema(enumSchema(['horizontal', 'vertical'])),
      platformBroadcastId: optionalSchema(discordShortText)
    },
    { allowUnknown: false }
  ),
  { maxLength: DISCORD_MAX_TARGETS }
)
const discordTargetsParamsSchema = objectSchema(
  { targets: discordLinkTargetsSchema },
  { allowUnknown: false }
) as RuntimeSchema<DiscordTargetsParams>
const discordTestParamsSchema = objectSchema(
  { targets: discordLinkTargetsSchema, webhookId: discordIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<DiscordTestParams>
const discordLinksPreviewSchema = objectSchema(
  {
    links: arraySchema(
      objectSchema(
        {
          targetId: discordIdSchema,
          label: discordShortText,
          linkKind: enumSchema(['auto', 'typed', 'at-go-live', 'none']),
          link: optionalSchema(discordShortText),
          included: booleanSchema
        },
        { allowUnknown: false }
      ),
      { maxLength: DISCORD_MAX_TARGETS }
    ),
    sender: optionalSchema(
      objectSchema(
        { name: discordShortText, avatarUrl: optionalSchema(stringSchema({ maxLength: 4096 })) },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<DiscordLinksPreview>
const discordTestResultSchema = objectSchema(
  { messageUrl: optionalSchema(discordShortText) },
  { allowUnknown: false }
) as RuntimeSchema<DiscordTestResult>
// --- end Discord go-live announcement (plan 187) ---

/** The backend's loopback route for one cached chat image (plan 220 S1.6a). */
const chatImageRouteUrlSchema = runtimeSchema<string>('a backend chat image URL', (value, path) => {
  if (chatImageRoute(value) === null) {
    throw new RuntimeSchemaError(path, 'a backend chat image URL')
  }
  return value as string
})

const audienceSnapshotSchema = objectSchema(
  {
    sessionId: boundedString,
    platforms: arraySchema(
      objectSchema(
        {
          platform: streamPlatformSchema,
          metric: enumSchema(['followers', 'subscribers'] as const),
          capability: enumSchema([
            'pending',
            'available',
            'hidden',
            'needs-reconnect',
            'unavailable',
            'delta-only'
          ] as const),
          total: optionalSchema(numberSchema({ integer: true, min: 0 })),
          baseline: optionalSchema(numberSchema({ integer: true, min: 0 })),
          delta: optionalSchema(numberSchema({ integer: true })),
          at: optionalSchema(boundedString),
          message: optionalSchema(stringSchema({ maxLength: 2_000 })),
          subscribers: optionalSchema(numberSchema({ integer: true, min: 0 })),
          subscriberPoints: optionalSchema(numberSchema({ integer: true, min: 0 })),
          audienceScopes: optionalSchema(booleanSchema),
          bitsPointsScopes: optionalSchema(booleanSchema),
          namedFollowsSince: optionalSchema(nullableSchema(boundedString)),
          namedFollowsUntil: optionalSchema(nullableSchema(boundedString)),
          followerGains: optionalSchema(
            arraySchema(
              objectSchema(
                {
                  at: boundedString,
                  count: numberSchema({ integer: true, min: 1 })
                },
                { allowUnknown: false }
              ),
              { maxLength: 100 }
            )
          )
        },
        { allowUnknown: false }
      ),
      { maxLength: STREAM_PLATFORMS.length }
    ),
    updatedAt: boundedString
  },
  { allowUnknown: false }
) as RuntimeSchema<AudienceSnapshot>

const viewerSampleSchema = objectSchema(
  {
    sessionId: boundedString,
    platforms: arraySchema(
      objectSchema(
        { platform: streamPlatformSchema, count: numberSchema({ integer: true, min: 0 }) },
        { allowUnknown: false }
      ),
      { maxLength: STREAM_PLATFORMS.length }
    ),
    total: numberSchema({ integer: true, min: 0 }),
    at: boundedString
  },
  { allowUnknown: false }
)

const streamTargetRuntimeSchema = objectSchema(
  {
    targetId: boundedString,
    platform: streamPlatformSchema,
    label: boundedString,
    state: enumSchema([
      'not-configured',
      'ready',
      'connecting',
      'live',
      'warning',
      'reconnecting',
      'failed',
      'stopped'
    ]),
    message: optionalText,
    redactedUrl: optionalText,
    // Plan 218: fifo overflows on this leg (the connection could not carry
    // the stream to it); additive to `state`, absent until the first one.
    uplinkOverflows: optionalSchema(nonNegativeInteger),
    uplinkOverflowAt: optionalSchema(timestamp)
  },
  { allowUnknown: false }
)

const streamTargetsSnapshotSchema = boundedSemanticValue(
  'a secret-free authoritative stream-target snapshot',
  runtimeSchema<StreamTargetsSnapshot>(
    'a secret-free authoritative stream-target snapshot',
    (value, path) => {
      const parsed = objectSchema(
        {
          sessionId: boundedString,
          targets: arraySchema(streamTargetRuntimeSchema, { maxLength: 16 })
        },
        { allowUnknown: false }
      ).parse(value, path) as StreamTargetsSnapshot
      const targetIds = parsed.targets.map((target) => target.targetId)
      if (new Set(targetIds).size !== targetIds.length) {
        throw new RuntimeSchemaError(`${path}.targets`, 'unique targetId values')
      }
      return parsed
    }
  )
) as RuntimeSchema<StreamTargetsSnapshot>

function validateStreamOutputTopologyRoles(
  value: Pick<
    StreamOutputTopologyProbeParams,
    'streamProfile' | 'recordingProfile' | 'outputRoles'
  >,
  path: string,
  requireCanonicalSplitOrder: boolean
): void {
  const roles = value.outputRoles
  if (roles.length === 1 && roles[0] === 'shared') {
    if (
      value.recordingProfile &&
      !sameVideoOutputProfile(value.recordingProfile, value.streamProfile)
    ) {
      throw new RuntimeSchemaError(
        `${path}.recordingProfile`,
        'the same effective profile as streamProfile for a shared topology'
      )
    }
    return
  }

  const splitRoles =
    roles.length === 2 &&
    roles.includes('recording') &&
    roles.includes('stream') &&
    new Set(roles).size === 2
  if (
    !splitRoles ||
    (requireCanonicalSplitOrder && (roles[0] !== 'recording' || roles[1] !== 'stream'))
  ) {
    throw new RuntimeSchemaError(
      `${path}.outputRoles`,
      requireCanonicalSplitOrder
        ? '["shared"] or the canonical ["recording", "stream"] pair'
        : '["shared"] or one recording/stream pair'
    )
  }
  if (!value.recordingProfile) {
    throw new RuntimeSchemaError(`${path}.recordingProfile`, 'present for a split output topology')
  }
}

function sameVideoOutputProfile(left: VideoSettings, right: VideoSettings): boolean {
  return (
    left.width === right.width &&
    left.height === right.height &&
    left.fps === right.fps &&
    left.bitrateKbps === right.bitrateKbps
  )
}

const sourceSelectionSchema = objectSchema(
  {
    screenId: optionalText,
    screenName: optionalText,
    // Plan 213 F1: the chosen display's UUID. Renderer intent; the backend
    // ignores it.
    screenUuid: optionalText,
    windowId: optionalText,
    windowName: optionalText,
    captureOff: optionalSchema(booleanSchema),
    cameraId: optionalText,
    cameraName: optionalText,
    cameraOff: optionalSchema(booleanSchema),
    // Plan 213 E1: the pick behind a stand-in. Renderer intent, like the Off
    // flags; the backend ignores it.
    wantedScreenId: optionalText,
    wantedScreenName: optionalText,
    wantedScreenUuid: optionalText,
    wantedWindowId: optionalText,
    wantedWindowName: optionalText,
    wantedCameraId: optionalText,
    wantedCameraName: optionalText,
    microphoneId: optionalText,
    microphoneName: optionalText,
    microphoneOff: optionalSchema(booleanSchema),
    testPattern: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
)

// A freeform box; the screen's crop rides along when it has one (plan 213 G2).
const cropFraction = optionalSchema(numberSchema({ min: 0, max: 1 }))
const sourceTransformOverrideSchema = objectSchema(
  {
    x: numberSchema(),
    y: numberSchema(),
    width: numberSchema(),
    height: numberSchema(),
    cropLeft: cropFraction,
    cropTop: cropFraction,
    cropRight: cropFraction,
    cropBottom: cropFraction
  },
  { allowUnknown: false }
)

const cameraBackgroundSchema = objectSchema(
  {
    mode: enumSchema(CAMERA_BACKGROUND_MODES),
    blurPct: numberSchema({ integer: true, min: 0, max: 100 }),
    edges: enumSchema(CAMERA_BACKGROUND_EDGES),
    assetId: optionalSchema(stringSchema({ minLength: 1, maxLength: 256 })),
    key: optionalSchema(
      objectSchema(
        {
          similarityPct: numberSchema({ integer: true, min: 0, max: 100 }),
          smoothnessPct: numberSchema({ integer: true, min: 0, max: 100 }),
          spillPct: numberSchema({ integer: true, min: 0, max: 100 }),
          hideEdges: optionalSchema(
            objectSchema(
              {
                leftPct: numberSchema({ integer: true, min: 0, max: 25 }),
                topPct: numberSchema({ integer: true, min: 0, max: 25 }),
                rightPct: numberSchema({ integer: true, min: 0, max: 25 }),
                bottomPct: numberSchema({ integer: true, min: 0, max: 25 })
              },
              { allowUnknown: false }
            )
          )
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
)

const layoutSchema = objectSchema(
  {
    layoutPreset: enumSchema(LAYOUT_PRESET_VALUES),
    cameraTransformMode: enumSchema(['preset', 'custom']),
    cameraTransform: nullableSchema(boundedBackendParamValueSchema),
    cameraCorner: enumSchema(['top-left', 'top-right', 'bottom-left', 'bottom-right']),
    cameraSize: enumSchema(['small', 'medium', 'large']),
    cameraShape: enumSchema(['rectangle', 'rounded', 'circle']),
    cameraCornerRadiusPct: numberSchema({ min: 0, max: 100 }),
    cameraAspect: enumSchema(['source', 'square', 'portrait']),
    cameraLook: optionalSchema(
      objectSchema(
        {
          brightness: numberSchema({ min: -0.25, max: 0.25 }),
          contrast: numberSchema({ min: 0.5, max: 1.5 }),
          saturation: numberSchema({ min: 0, max: 2 })
        },
        { allowUnknown: false }
      )
    ),
    cameraBackground: optionalSchema(cameraBackgroundSchema),
    cameraChromaKeyEnabled: booleanSchema,
    cameraChromaKeyColor: stringSchema({ minLength: 1, maxLength: 16 }),
    cameraChromaKeySimilarityPct: numberSchema({ min: 0, max: 100 }),
    cameraChromaKeySmoothnessPct: numberSchema({ min: 0, max: 100 }),
    cameraChromaKeySpillPct: numberSchema({ min: 0, max: 100 }),
    cameraChromaKeyEdges: optionalSchema(
      objectSchema(
        {
          leftPct: numberSchema({ integer: true, min: 0, max: 25 }),
          topPct: numberSchema({ integer: true, min: 0, max: 25 }),
          rightPct: numberSchema({ integer: true, min: 0, max: 25 }),
          bottomPct: numberSchema({ integer: true, min: 0, max: 25 })
        },
        { allowUnknown: false }
      )
    ),
    cameraMargin: numberSchema({ min: 0 }),
    cameraFit: enumSchema(['fit', 'fill']),
    cameraMirror: booleanSchema,
    cameraZoom: numberSchema({ min: 0.01, max: 200 }),
    cameraOffsetX: numberSchema({ min: -100, max: 100 }),
    cameraOffsetY: numberSchema({ min: -100, max: 100 }),
    sideBySideSplit: enumSchema(['50-50', '60-40', '70-30']),
    sideBySideCameraSide: enumSchema(['left', 'right']),
    verticalScreenFraming: optionalSchema(enumSchema(['fill', 'fit'])),
    verticalCameraFraming: optionalSchema(enumSchema(['fill', 'fit'])),
    horizontalScreenFraming: optionalSchema(enumSchema(['fit', 'fill'])),
    arrangementMode: optionalSchema(enumSchema(['preset', 'freeform'])),
    sourceVisibility: optionalSchema(
      objectSchema(
        { camera: optionalSchema(booleanSchema), capture: optionalSchema(booleanSchema) },
        { allowUnknown: false }
      )
    ),
    sourceTransformOverrides: optionalSchema(
      recordSchema(sourceTransformOverrideSchema, { maxKeys: 16 })
    )
  },
  { allowUnknown: false }
)

const sceneConfigSchema = objectSchema(
  {
    sources: sourceSelectionSchema,
    layout: layoutSchema,
    video: optionalSchema(boundedBackendParamValueSchema),
    background: optionalSchema(boundedBackendParamValueSchema),
    protectedOverlayWindowIds: optionalSchema(
      arraySchema(numberSchema({ integer: true, min: 0 }), { maxLength: 16 })
    ),
    transitionMs: optionalSchema(numberSchema({ integer: true, min: 0, max: 1000 }))
  },
  { allowUnknown: false }
)

const layoutTransactionParamsSchema = runtimeSchema<unknown>(
  'a valid layout transaction',
  (value, path) => {
    if (typeof value !== 'object' || value === null || Array.isArray(value)) {
      return sceneConfigSchema.parse(value, path)
    }
    const { intentId, retainScreen, ...sceneConfig } = value as Record<string, unknown>
    optionalSchema(literalSchema(true)).parse(retainScreen, `${path}.retainScreen`)
    numberSchema({ integer: true, min: 1 }).parse(intentId, `${path}.intentId`)
    sceneConfigSchema.parse(sceneConfig, path)
    return value
  }
)

// apply_live alone may target the vertical simulcast leg; apply_preview keeps
// rejecting the key (there is no leg off-air).
const liveLayoutTransactionParamsSchema = runtimeSchema<unknown>(
  'a valid live layout transaction',
  (value, path) => {
    if (typeof value !== 'object' || value === null || Array.isArray(value)) {
      return layoutTransactionParamsSchema.parse(value, path)
    }
    const { simulcastLeg, verticalLegScreen, ...transaction } = value as Record<string, unknown>
    optionalSchema(booleanSchema).parse(simulcastLeg, `${path}.simulcastLeg`)
    optionalSchema(literalSchema(true)).parse(verticalLegScreen, `${path}.verticalLegScreen`)
    layoutTransactionParamsSchema.parse(transaction, path)
    return value
  }
)

const sceneSchema = objectSchema(
  {
    id: boundedString,
    name: boundedString,
    sources: arraySchema(boundedBackendPayloadSchema, { maxLength: 64 }),
    outputs: arraySchema(boundedBackendPayloadSchema, { maxLength: 16 }),
    background: optionalSchema(boundedBackendPayloadSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<Scene>

const canvasFraction = numberSchema({ min: -8, max: 8 })
const cameraTransformSchema = objectSchema(
  {
    x: canvasFraction,
    y: canvasFraction,
    width: canvasFraction,
    height: canvasFraction
  },
  { allowUnknown: false }
)
const editorChromeSchema = objectSchema(
  {
    selected: cameraTransformSchema,
    handles: booleanSchema,
    activeHandle: optionalSchema(enumSchema(['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw'])),
    guides: arraySchema(
      objectSchema(
        { axis: enumSchema(['x', 'y']), position: canvasFraction },
        { allowUnknown: false }
      ),
      { maxLength: 16 }
    ),
    scale: numberSchema({ min: 0, max: 64 }),
    // On-screen slot width in CSS px; the backend derives the real scale from it.
    slotCssWidth: optionalSchema(numberSchema({ min: 1, max: 100_000 }))
  },
  { allowUnknown: false }
)
const sceneEditorDraftParamsSchema = objectSchema(
  {
    sourceId: boundedString,
    // Absent = chrome-only (the idle selection holds the frame and handles).
    transform: optionalSchema(cameraTransformSchema),
    // An ⌥-drag crop's live crop (plan 213 G2); absent keeps the committed one.
    crop: optionalSchema(
      objectSchema(
        {
          cropLeft: numberSchema({ min: 0, max: 1 }),
          cropTop: numberSchema({ min: 0, max: 1 }),
          cropRight: numberSchema({ min: 0, max: 1 }),
          cropBottom: numberSchema({ min: 0, max: 1 })
        },
        { allowUnknown: false }
      )
    ),
    chrome: editorChromeSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<SceneEditorDraftParams>
const sceneEditorDraftStatusSchema = objectSchema(
  {
    sourceId: boundedString,
    transform: optionalSchema(cameraTransformSchema),
    releaseAtRevision: optionalSchema(numberSchema({ integer: true, min: 0 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<SceneEditorDraftStatus>
const sceneEditorDraftAckSchema = objectSchema(
  {
    active: booleanSchema,
    // Rust skips a None here; null is tolerated for defence in depth.
    editorDraft: optionalSchema(nullableSchema(sceneEditorDraftStatusSchema))
  },
  { allowUnknown: false }
) as RuntimeSchema<SceneEditorDraftAck>

// Plan 190: how the live background draws (Rust `LiveBackgroundStatus`). The
// ids come from the shared list, so a new background (plan 194) cannot be
// rejected here by omission.
const liveBackgroundStatusSchema = objectSchema(
  {
    id: enumSchema(LIVE_BACKGROUND_IDS as [LiveBackgroundId, ...LiveBackgroundId[]]),
    look: boundedString,
    rendering: enumSchema(['shader', 'half', 'still']),
    reason: optionalSchema(
      enumSchema([
        'forced',
        'legacy-graph',
        'cpu-fallback',
        'no-gpu',
        'software-gpu',
        'quarantined-node',
        'shader-compile-failed',
        'gpu-budget'
      ])
    ),
    p95Ms: optionalSchema(numberSchema({ min: 0 })),
    requestedLook: optionalText
  },
  { allowUnknown: false }
)

const screenSwitchStatusSchema = objectSchema(
  {
    mode: enumSchema(['in-place', 'restart']),
    reason: optionalText,
    sourceId: boundedString,
    generation: nonNegativeInteger,
    firstFrameMs: optionalSchema(nonNegativeInteger),
    updatedAt: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<ScreenSwitchStatus>

const compositorStatusSchema = objectSchema(
  {
    state: enumSchema(['stopped', 'starting', 'live', 'failed']),
    targetFps: numberSchema({ min: 0, max: 480 }),
    width: numberSchema({ integer: true, min: 0, max: 32_768 }),
    height: numberSchema({ integer: true, min: 0, max: 32_768 }),
    runId: optionalText,
    sceneRevision: optionalSchema(numberSchema({ integer: true, min: 0 })),
    frameSceneRevision: optionalSchema(numberSchema({ integer: true, min: 0 })),
    sceneId: optionalText,
    sceneLayout: optionalSchema(layoutSchema),
    activeScreenId: optionalText,
    sceneSources: arraySchema(boundedBackendPayloadSchema, { maxLength: 64 }),
    sources: arraySchema(boundedBackendPayloadSchema, { maxLength: 64 }),
    renderFps: optionalSchema(numberSchema({ min: 0, max: 1000 })),
    framesRendered: numberSchema({ integer: true, min: 0 }),
    repeatedFrames: numberSchema({ integer: true, min: 0 }),
    droppedFrames: numberSchema({ integer: true, min: 0 }),
    frameAgeMs: optionalSchema(numberSchema({ min: 0 })),
    frameTimeP95Ms: optionalSchema(numberSchema({ min: 0 })),
    metalTargetIosurfaceId: optionalSchema(numberSchema({ integer: true, min: 0 })),
    metalTargetWidth: optionalSchema(numberSchema({ integer: true, min: 0 })),
    metalTargetHeight: optionalSchema(numberSchema({ integer: true, min: 0 })),
    imageCache: optionalSchema(boundedBackendPayloadSchema),
    framePipeline: optionalSchema(boundedBackendPayloadSchema),
    editorDraft: optionalSchema(nullableSchema(sceneEditorDraftStatusSchema)),
    liveBackground: optionalSchema(liveBackgroundStatusSchema),
    screenSwitch: optionalSchema(screenSwitchStatusSchema),
    // Plan 212 S2: left off the wire when there is no hold.
    previewHold: optionalSchema(enumSchema(['performance-check', 'synthetic-refused'])),
    updatedAt: timestamp,
    message: optionalText
  },
  { allowUnknown: false }
) as RuntimeSchema<CompositorStatus>

const compositorFrameReadySchema = boundedSemanticValue(
  'a compositor frame-ready event',
  objectSchema(
    {
      targetFps: numberSchema({ min: 0, max: 1000 }),
      width: nonNegativeInteger,
      height: nonNegativeInteger,
      framesRendered: nonNegativeInteger,
      frameAgeMs: optionalSchema(nonNegativeInteger),
      heldTotalMs: optionalSchema(numberSchema({ integer: true, min: 0 })),
      updatedAt: timestamp
    },
    { allowUnknown: true }
  )
) as RuntimeSchema<CompositorFrameReady>

const previewLiveStatusSchema = objectSchema(
  {
    state: enumSchema(['connecting', 'live', 'reconnecting', 'unavailable']),
    source: enumSchema(['idle-preview', 'recording-session', 'unavailable']),
    transport: enumSchema([
      'native-surface',
      'd3d11-shared-texture',
      'electron-proof-surface',
      'latest-jpeg-polling',
      'mjpeg-stream',
      'cpu-shared-memory',
      'unavailable'
    ]),
    backing: enumSchema([
      'cametal-layer',
      'directcomposition-swapchain',
      'electron-browser-window',
      'gpui-image',
      'wl-shm-subsurface',
      'x11-shm-child-window',
      'none'
    ]),
    targetFps: optionalSchema(numberSchema({ min: 0, max: 1000 })),
    width: optionalSchema(nonNegativeInteger),
    height: optionalSchema(nonNegativeInteger),
    url: optionalText,
    message: optionalText
  },
  { allowUnknown: false }
) as RuntimeSchema<PreviewLiveStatus>

const rendererSafePreviewBoundsSchema = objectSchema(
  {
    screenX: numberSchema(),
    screenY: numberSchema(),
    width: numberSchema({ min: 0, max: 65_536 }),
    height: numberSchema({ min: 0, max: 65_536 }),
    scaleFactor: numberSchema({ min: 0.1, max: 16 }),
    screenHeight: optionalSchema(numberSchema({ min: 0, max: 65_536 })),
    clipX: optionalSchema(numberSchema()),
    clipY: optionalSchema(numberSchema()),
    clipWidth: optionalSchema(numberSchema({ min: 0, max: 65_536 })),
    clipHeight: optionalSchema(numberSchema({ min: 0, max: 65_536 })),
    visible: optionalSchema(booleanSchema),
    orderAboveWindowId: optionalSchema(numberSchema({ integer: true, min: 0 })),
    elevated: optionalSchema(booleanSchema),
    cornerRadius: optionalSchema(numberSchema({ min: 0, max: 256 })),
    hostX: optionalSchema(numberSchema()),
    hostY: optionalSchema(numberSchema()),
    hostHeight: optionalSchema(numberSchema({ min: 0, max: 65_536 }))
  },
  { allowUnknown: false }
)

const opaqueNativeWindowHandleSchema = runtimeSchema<string>(
  'a nonzero fixed-width 64-bit hexadecimal window handle',
  (value, path) => {
    const handle = stringSchema({ minLength: 18, maxLength: 18 }).parse(value, path)
    if (!/^0x[0-9a-f]{16}$/.test(handle) || handle === '0x0000000000000000') {
      throw new RuntimeSchemaError(path, 'a nonzero lowercase 0x-prefixed 64-bit handle')
    }
    return handle
  }
)

const previewPresenterPhysicalPlacementSchema = objectSchema(
  {
    screenX: numberSchema(),
    screenY: numberSchema(),
    width: numberSchema({ min: 0, max: 65_536 }),
    height: numberSchema({ min: 0, max: 65_536 }),
    clipX: optionalSchema(numberSchema()),
    clipY: optionalSchema(numberSchema()),
    clipWidth: optionalSchema(numberSchema({ min: 0, max: 65_536 })),
    clipHeight: optionalSchema(numberSchema({ min: 0, max: 65_536 }))
  },
  { allowUnknown: false }
)

const mainOwnedPreviewBoundsSchema = objectSchema(
  {
    screenX: numberSchema(),
    screenY: numberSchema(),
    width: numberSchema({ min: 0, max: 65_536 }),
    height: numberSchema({ min: 0, max: 65_536 }),
    scaleFactor: numberSchema({ min: 0.1, max: 16 }),
    screenHeight: optionalSchema(numberSchema({ min: 0, max: 65_536 })),
    clipX: optionalSchema(numberSchema()),
    clipY: optionalSchema(numberSchema()),
    clipWidth: optionalSchema(numberSchema({ min: 0, max: 65_536 })),
    clipHeight: optionalSchema(numberSchema({ min: 0, max: 65_536 })),
    visible: optionalSchema(booleanSchema),
    orderAboveWindowId: optionalSchema(numberSchema({ integer: true, min: 0 })),
    orderAboveWindowHandle: optionalSchema(opaqueNativeWindowHandleSchema),
    physicalPlacement: optionalSchema(previewPresenterPhysicalPlacementSchema),
    elevated: optionalSchema(booleanSchema),
    cornerRadius: optionalSchema(numberSchema({ min: 0, max: 256 })),
    hostX: optionalSchema(numberSchema()),
    hostY: optionalSchema(numberSchema()),
    hostHeight: optionalSchema(numberSchema({ min: 0, max: 65_536 }))
  },
  { allowUnknown: false }
)

const mainOwnedPreviewSurfaceBoundsParamsSchema = objectSchema(
  {
    bounds: mainOwnedPreviewBoundsSchema,
    generation: numberSchema({ integer: true, min: 1, max: Number.MAX_SAFE_INTEGER })
  },
  { allowUnknown: false }
) as RuntimeSchema<MainOwnedPreviewSurfaceBoundsParams>

/** Validate the privileged main-to-backend shape without registering a renderer-callable RPC. */
export function validateMainOwnedPreviewSurfaceBoundsParams(
  value: unknown
): MainOwnedPreviewSurfaceBoundsParams {
  return mainOwnedPreviewSurfaceBoundsParamsSchema.parse(
    value,
    'main.previewSurfaceBounds'
  ) as MainOwnedPreviewSurfaceBoundsParams
}

const windowsD3d11PresenterBoundsSchema = objectSchema(
  {
    x: numberSchema({ integer: true }),
    y: numberSchema({ integer: true }),
    width: nonNegativeInteger,
    height: nonNegativeInteger
  },
  { allowUnknown: false }
)

const windowsD3d11PresenterDiagnosticsSchema = objectSchema(
  {
    layered: booleanSchema,
    transparent: booleanSchema,
    noActivate: booleanSchema,
    excludedFromCapture: booleanSchema,
    windowActive: booleanSchema,
    windowFocused: booleanSchema,
    previewGeneration: optionalSchema(nonNegativeInteger),
    mediaGeneration: nonNegativeInteger,
    generationMatches: booleanSchema,
    ownerProcessMatches: booleanSchema,
    sameAdapter: booleanSchema,
    sourceLive: booleanSchema,
    firstPresentSucceeded: booleanSchema,
    successfulPresents: nonNegativeInteger,
    lastPresentedSequence: optionalSchema(nonNegativeInteger),
    presentedSceneRevision: optionalSchema(nonNegativeInteger),
    latestWinsDrops: nonNegativeInteger,
    hiddenDrops: nonNegativeInteger,
    busyDrops: nonNegativeInteger,
    staleFrameDrops: nonNegativeInteger,
    actualBounds: optionalSchema(windowsD3d11PresenterBoundsSchema),
    fallbackReason: optionalSchema(stringSchema({ minLength: 1, maxLength: 1024 }))
  },
  { allowUnknown: false }
)

const previewSurfaceStatusFieldsSchema = objectSchema(
  {
    state: enumSchema(['unavailable', 'starting', 'live', 'stopped', 'failed']),
    source: enumSchema(['synthetic', 'camera', 'screen', 'window']),
    transport: enumSchema([
      'native-surface',
      'd3d11-shared-texture',
      'electron-proof-surface',
      'latest-jpeg-polling',
      'mjpeg-stream',
      'cpu-shared-memory',
      'unavailable'
    ]),
    backing: enumSchema([
      'cametal-layer',
      'directcomposition-swapchain',
      'electron-browser-window',
      'gpui-image',
      'wl-shm-subsurface',
      'x11-shm-child-window',
      'none'
    ]),
    targetFps: numberSchema({ min: 0, max: 1000 }),
    width: nonNegativeInteger,
    height: nonNegativeInteger,
    framesRendered: nonNegativeInteger,
    droppedFrames: nonNegativeInteger,
    framePollingSuppressed: booleanSchema,
    sourcePixelsPresent: booleanSchema,
    pendingHostCommandCount: nonNegativeInteger,
    nativePreviewIosurfaceImportLiveCount: optionalSchema(nonNegativeInteger),
    nativePreviewIosurfaceImportPeakCount: optionalSchema(nonNegativeInteger),
    nativePreviewIosurfaceImportCeiling: optionalSchema(nonNegativeInteger),
    nativePreviewHostKind: optionalSchema(
      enumSchema([
        'in-process',
        'helper-process',
        'external-module',
        'proof-surface',
        'backend-d3d11-presenter'
      ])
    ),
    nativePreviewHostWindow: optionalSchema(enumSchema(['main', 'preview'])),
    bounds: optionalSchema(rendererSafePreviewBoundsSchema),
    windowsD3d11Presenter: optionalSchema(windowsD3d11PresenterDiagnosticsSchema),
    updatedAt: timestamp
  },
  { allowUnknown: true }
)

const previewSurfaceStatusSchema = boundedSemanticValue(
  'a renderer-safe native preview surface status',
  runtimeSchema<PreviewSurfaceStatus>(
    'a renderer-safe native preview surface status',
    (value, path) => {
      rejectPrivilegedPreviewIdentity(value, path)
      return previewSurfaceStatusFieldsSchema.parse(value, path) as PreviewSurfaceStatus
    }
  )
) as RuntimeSchema<PreviewSurfaceStatus>

function rejectPrivilegedPreviewIdentity(value: unknown, path: string): void {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    return
  }
  const record = value as Record<string, unknown>
  for (const field of PRIVILEGED_PREVIEW_FIELDS) {
    if (field in record) {
      throw new RuntimeSchemaError(`${path}.${field}`, 'absent from renderer-facing state')
    }
  }
  const bounds = record.bounds
  if (typeof bounds === 'object' && bounds !== null && !Array.isArray(bounds)) {
    const boundsRecord = bounds as Record<string, unknown>
    for (const field of PRIVILEGED_PREVIEW_FIELDS) {
      if (field in boundsRecord) {
        throw new RuntimeSchemaError(
          `${path}.bounds.${field}`,
          'absent from renderer-facing bounds'
        )
      }
    }
  }
  const presenter = record.windowsD3d11Presenter
  if (typeof presenter === 'object' && presenter !== null && !Array.isArray(presenter)) {
    for (const field of PRIVILEGED_PREVIEW_FIELDS) {
      if (field in presenter) {
        throw new RuntimeSchemaError(
          `${path}.windowsD3d11Presenter.${field}`,
          'absent from renderer-facing presenter diagnostics'
        )
      }
    }
  }
}

const previewCameraStatusSchema = boundedSemanticValue(
  'a preview camera status',
  objectSchema(
    {
      state: enumSchema([
        'starting',
        'live',
        'permission-needed',
        'device-missing',
        'disconnected',
        'failed'
      ]),
      targetFps: numberSchema({ min: 0, max: 1000 }),
      framesCaptured: nonNegativeInteger,
      droppedFrames: nonNegativeInteger,
      frameAgeMs: optionalSchema(nonNegativeInteger),
      noVideo: optionalSchema(booleanSchema),
      // Plan 258 S4: strict, so a renamed Rust field fails here, not in the Studio.
      systemEffect: optionalSchema(
        objectSchema({
          provider: enumSchema(['macos-video-effects', 'windows-studio-effects']),
          backgroundBlur: booleanSchema,
          backgroundReplacement: booleanSchema,
          studioLight: booleanSchema,
          turnedOffByVideorc: booleanSchema
        })
      ),
      // Plan 258 S3: strict, like systemEffect.
      cameraBackground: optionalSchema(
        objectSchema({
          mode: enumSchema(['off', 'blur', 'image', 'video', 'cutout', 'green', 'blue']),
          state: enumSchema(['running', 'cover', 'unavailable']),
          maskAgeMs: optionalSchema(nonNegativeInteger),
          segmentMsP95: optionalSchema(numberSchema({ min: 0 })),
          composeMsP95: optionalSchema(numberSchema({ min: 0 })),
          composeGpuMsP95: optionalSchema(numberSchema({ min: 0 })),
          processedFrames: nonNegativeInteger,
          coverFrames: nonNegativeInteger,
          coverForMs: optionalSchema(nonNegativeInteger),
          coverAfterMaskAgeMs: optionalSchema(nonNegativeInteger),
          message: optionalSchema(stringSchema({ maxLength: 2000 }))
        })
      ),
      updatedAt: timestamp
    },
    { allowUnknown: true }
  )
) as RuntimeSchema<PreviewCameraStatus>

const previewScreenStatusSchema = boundedSemanticValue(
  'a preview screen status',
  objectSchema(
    {
      state: enumSchema(['starting', 'live', 'permission-needed', 'source-missing', 'failed']),
      targetFps: numberSchema({ min: 0, max: 1000 }),
      framesCaptured: nonNegativeInteger,
      droppedFrames: nonNegativeInteger,
      frameAgeMs: optionalSchema(nonNegativeInteger),
      d3d11TextureAvailable: optionalSchema(booleanSchema),
      includeCursor: booleanSchema,
      excludeCurrentProcessWindows: booleanSchema,
      updatedAt: timestamp
    },
    { allowUnknown: true }
  )
) as RuntimeSchema<PreviewScreenStatus>

const windowsD3d11TextureRoleHoldSchema = objectSchema(
  {
    releases: nonNegativeInteger,
    meanMs: optionalSchema(numberSchema({ min: 0 })),
    maxMs: optionalSchema(numberSchema({ min: 0 }))
  },
  { allowUnknown: false }
)

const windowsD3d11TexturePoolPressureSchema = objectSchema(
  {
    bgraExhaustions: nonNegativeInteger,
    nv12Exhaustions: nonNegativeInteger,
    renderPressureSkips: nonNegativeInteger,
    holders: objectSchema(
      {
        writing: nonNegativeInteger,
        compositor: nonNegativeInteger,
        preview: nonNegativeInteger,
        record: nonNegativeInteger,
        stream: nonNegativeInteger,
        awaitingFence: nonNegativeInteger
      },
      { allowUnknown: false }
    ),
    holds: objectSchema(
      {
        compositor: windowsD3d11TextureRoleHoldSchema,
        preview: windowsD3d11TextureRoleHoldSchema,
        record: windowsD3d11TextureRoleHoldSchema,
        stream: windowsD3d11TextureRoleHoldSchema
      },
      { allowUnknown: false }
    )
  },
  { allowUnknown: false }
)

const windowsD3d11StageTimingSchema = objectSchema(
  {
    samples: nonNegativeInteger,
    p95Ms: numberSchema({ min: 0 }),
    maxMs: numberSchema({ min: 0 })
  },
  { allowUnknown: false }
)

const nonNegativeMs = numberSchema({ min: 0 })

const windowsD3d11MediaStageTimingsSchema = objectSchema(
  {
    loopBusy: windowsD3d11StageTimingSchema,
    capturePoll: windowsD3d11StageTimingSchema,
    compose: windowsD3d11StageTimingSchema,
    deviceLockWait: windowsD3d11StageTimingSchema,
    cameraUpload: windowsD3d11StageTimingSchema,
    imageUpload: windowsD3d11StageTimingSchema,
    previewPass: windowsD3d11StageTimingSchema,
    encodedPass: windowsD3d11StageTimingSchema,
    nv12Pass: windowsD3d11StageTimingSchema,
    fenceSignal: windowsD3d11StageTimingSchema,
    encoderQueueWait: windowsD3d11StageTimingSchema,
    encoderSubmit: windowsD3d11StageTimingSchema,
    encoderProcessInput: windowsD3d11StageTimingSchema,
    encoderPoll: windowsD3d11StageTimingSchema,
    encoderProcessOutput: windowsD3d11StageTimingSchema,
    encoderInputHold: windowsD3d11StageTimingSchema,
    encoderCreditRefusals: nonNegativeInteger,
    encoderCapacityRefusals: nonNegativeInteger,
    encoderMaxInFlight: nonNegativeInteger,
    encoderDroppedInputs: nonNegativeInteger,
    previewPresent: windowsD3d11StageTimingSchema,
    // #3113: absent from a backend built before the read-back was timed.
    previewReadback: optionalSchema(windowsD3d11StageTimingSchema),
    previewReadbackSubmit: optionalSchema(windowsD3d11StageTimingSchema),
    previewReadbackMap: optionalSchema(windowsD3d11StageTimingSchema),
    previewReadbackFrames: optionalSchema(nonNegativeInteger),
    previewReadbackStillDrawing: optionalSchema(nonNegativeInteger),
    previewReadbackStagingFull: optionalSchema(nonNegativeInteger),
    setupLoops: nonNegativeInteger,
    slowestLoop: objectSchema(
      {
        totalMs: nonNegativeMs,
        capturePollMs: nonNegativeMs,
        composeMs: nonNegativeMs,
        encoderSubmitMs: nonNegativeMs,
        previewPresentMs: nonNegativeMs,
        otherCommandMs: nonNegativeMs,
        commands: nonNegativeInteger
      },
      { allowUnknown: false }
    ),
    slowestCompose: objectSchema(
      {
        totalMs: nonNegativeMs,
        deviceLockWaitMs: nonNegativeMs,
        fenceRefreshMs: nonNegativeMs,
        cameraUploadMs: nonNegativeMs,
        imageUploadMs: nonNegativeMs,
        previewPassMs: nonNegativeMs,
        encodedPassMs: nonNegativeMs,
        nv12PassMs: nonNegativeMs,
        fenceSignalMs: nonNegativeMs
      },
      { allowUnknown: false }
    ),
    gpu: optionalSchema(
      objectSchema(
        {
          upload: windowsD3d11StageTimingSchema,
          previewPass: windowsD3d11StageTimingSchema,
          encodedPass: windowsD3d11StageTimingSchema,
          nv12Pass: windowsD3d11StageTimingSchema,
          total: windowsD3d11StageTimingSchema,
          completionLatency: windowsD3d11StageTimingSchema,
          disjoint: nonNegativeInteger,
          skipped: nonNegativeInteger
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
)

const windowsD3d11MediaDiagnosticsSchema = objectSchema(
  {
    state: enumSchema(['unavailable', 'probing', 'live', 'draining', 'fallback', 'failed']),
    requested: booleanSchema,
    required: booleanSchema,
    adapterLuid: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    captureAdapterLuid: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    compositorAdapterLuid: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    primaryEncoderAdapterLuid: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    auxiliaryEncoderAdapterLuid: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    generation: optionalSchema(nonNegativeInteger),
    captureBackend: optionalSchema(
      enumSchema([
        'desktop-duplication',
        'windows-graphics-capture-monitor',
        'legacy-ffmpeg',
        'preview-bgra-upload'
      ])
    ),
    cursorMode: optionalSchema(
      enumSchema(['embedded', 'separate', 'excluded-wgc', 'embedded-wgc', 'disabled-fallback'])
    ),
    captureRouteReason: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    cursorRequested: booleanSchema,
    cursorPixelsSource: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    cursorExclusionGuaranteed: booleanSchema,
    captureReadbackFrames: nonNegativeInteger,
    protectedContentMaskedFrames: nonNegativeInteger,
    textureImportFrames: nonNegativeInteger,
    cameraUploadFrames: nonNegativeInteger,
    repeatedCaptureFrames: optionalSchema(nonNegativeInteger),
    cursorShapeUploads: nonNegativeInteger,
    cursorCompositedFrames: nonNegativeInteger,
    compositorCpuFallbackFrames: nonNegativeInteger,
    nv12VideoProcessorFrames: optionalSchema(nonNegativeInteger),
    nv12ShaderFrames: optionalSchema(nonNegativeInteger),
    nv12ShaderReason: optionalSchema(stringSchema({ minLength: 1, maxLength: 64 })),
    previewPresents: nonNegativeInteger,
    previewDrops: nonNegativeInteger,
    previewBmpRequests: nonNegativeInteger,
    previewBmpBytes: nonNegativeInteger,
    messagePumpLagP95Ms: optionalSchema(numberSchema({ min: 0 })),
    messagePumpLagMaxMs: optionalSchema(numberSchema({ min: 0 })),
    mediaCommandLagP95Ms: optionalSchema(numberSchema({ min: 0 })),
    mediaCommandLagMaxMs: optionalSchema(numberSchema({ min: 0 })),
    maximumConsecutiveMessageBatch: nonNegativeInteger,
    maximumConsecutiveMediaBatch: nonNegativeInteger,
    encoderGpuSamples: nonNegativeInteger,
    encoderSystemMemorySamples: nonNegativeInteger,
    rawVideoCopiedFrames: nonNegativeInteger,
    texturePoolCapacity: nonNegativeInteger,
    texturePoolInUse: nonNegativeInteger,
    texturePoolPressureEvents: nonNegativeInteger,
    adapterMismatches: nonNegativeInteger,
    deviceResets: nonNegativeInteger,
    synchronizationTimeouts: nonNegativeInteger,
    staleGenerationCallbacks: nonNegativeInteger,
    renderTickOverruns: nonNegativeInteger,
    renderTickLagMaxMs: optionalSchema(numberSchema({ min: 0 })),
    renderComposeStageMaxMs: optionalSchema(numberSchema({ min: 0 })),
    texturePoolPressure: optionalSchema(windowsD3d11TexturePoolPressureSchema),
    mediaStageTimings: optionalSchema(windowsD3d11MediaStageTimingsSchema),
    fallbackReason: optionalSchema(stringSchema({ minLength: 1, maxLength: 16_384 }))
  },
  { allowUnknown: false }
)

const previewImagePollCountsSchema = objectSchema(
  {
    cameraPng: nonNegativeInteger,
    screenPng: nonNegativeInteger,
    productionPng: nonNegativeInteger,
    cameraBmp: nonNegativeInteger,
    screenBmp: nonNegativeInteger,
    liveJpeg: nonNegativeInteger,
    liveMjpeg: nonNegativeInteger
  },
  { allowUnknown: false }
)

const previewCameraDropReasonStatsSchema = objectSchema(
  {
    frameWasLate: nonNegativeInteger,
    outOfBuffers: nonNegativeInteger,
    discontinuity: nonNegativeInteger,
    unknown: nonNegativeInteger
  },
  { allowUnknown: false }
)

const previewScreenFrameStatusStatsSchema = objectSchema(
  {
    complete: nonNegativeInteger,
    idle: nonNegativeInteger,
    blank: nonNegativeInteger,
    suspended: nonNegativeInteger,
    started: nonNegativeInteger,
    stopped: nonNegativeInteger,
    unknown: nonNegativeInteger
  },
  { allowUnknown: false }
)

const previewSourceSurfaceBackingStatsSchema = objectSchema(
  {
    liveCount: nonNegativeInteger,
    peakCount: nonNegativeInteger,
    estimatedBytes: nonNegativeInteger,
    peakEstimatedBytes: nonNegativeInteger,
    oldestAgeMs: optionalSchema(nonNegativeInteger)
  },
  { allowUnknown: false }
)

const captureRecoveryPhaseSchema = enumSchema([
  'idle',
  'degraded',
  'restarting',
  'verifying',
  'recovered',
  'failed'
])
const captureRecoverySourceSchema = enumSchema(['camera', 'screen'])
const captureRecoveryStatusSchema = objectSchema(
  {
    revision: nonNegativeInteger,
    phase: captureRecoveryPhaseSchema,
    retryable: booleanSchema,
    attempts: nonNegativeInteger,
    stage: optionalSchema(enumSchema(['camera-delivery', 'screen-delivery', 'compositor-render'])),
    source: optionalSchema(captureRecoverySourceSchema),
    trigger: optionalSchema(enumSchema(['automatic', 'manual'])),
    sourceGeneration: optionalSchema(positiveSafeInteger),
    detectedAt: optionalSchema(timestamp),
    updatedAt: optionalSchema(timestamp),
    message: optionalSchema(stringSchema({ minLength: 1, maxLength: 16_384 })),
    lastError: optionalSchema(stringSchema({ minLength: 1, maxLength: 16_384 })),
    lastDurationMs: optionalSchema(numberSchema({ min: 0 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CaptureRecoveryStatus>

// Plan 218 S2: `degraded` holds while more than 10 % of the stream's frames
// were skipped before encode over the last 30 s (clears under 5 %).
const streamDeliveryStateSchema = objectSchema(
  {
    targetFps: nonNegativeInteger,
    deliveredFps: numberSchema({ min: 0 }),
    dropPercent: numberSchema({ min: 0, max: 100 }),
    windowSeconds: numberSchema({ min: 0 }),
    degraded: booleanSchema,
    degradedSince: optionalSchema(timestamp),
    bitrateKbps: optionalSchema(nonNegativeInteger),
    chosenBitrateKbps: optionalSchema(nonNegativeInteger),
    atFloor: booleanSchema,
    uplinkOverflows: nonNegativeInteger
  },
  { allowUnknown: false }
)

const diagnosticStatsSchema = boundedSemanticValue(
  'bounded diagnostic statistics',
  objectSchema(
    {
      skippedFrames: nonNegativeInteger,
      droppedFrames: nonNegativeInteger,
      compositorBackend: optionalSchema(compositorBackendSchema),
      compositorCpuFrames: optionalSchema(nonNegativeInteger),
      compositorCpuFallbackFrames: optionalSchema(nonNegativeInteger),
      compositorTicks: optionalSchema(nonNegativeInteger),
      compositorTickSkipped: optionalSchema(nonNegativeInteger),
      encoderBridgeFreshFrames: optionalSchema(nonNegativeInteger),
      encoderBridgeMfSubmittedFrames: optionalSchema(nonNegativeInteger),
      encoderBridgeMfInputCreditTimeouts: optionalSchema(nonNegativeInteger),
      // Nullable for defense in depth: serde emits null if the backend ever
      // regresses the skip_serializing_if on this Windows-only field.
      encoderBridgeMfInputCreditWaitP95Ms: optionalSchema(nullableSchema(numberSchema({ min: 0 }))),
      encoderBridgeOutputQueueHighWaterFrames: optionalSchema(nonNegativeInteger),
      encoderBridgeOutputQueueOldestFrameAgeMs: optionalSchema(nullableSchema(nonNegativeInteger)),
      encoderBridgeOutputQueueOldestFrameAgeHighWaterMs: optionalSchema(
        nullableSchema(nonNegativeInteger)
      ),
      encoderBridgeOutputLastProgressAgeMs: optionalSchema(nullableSchema(nonNegativeInteger)),
      encoderBridgeOutputPressureRecoveryEvents: optionalSchema(nonNegativeInteger),
      encoderBridgeOutputPreEncodeSkippedFrames: optionalSchema(nonNegativeInteger),
      encoderBridgeVideoToolboxPendingEncodeFrames: optionalSchema(nonNegativeInteger),
      encoderBridgeVideoToolboxPendingFifoFrames: optionalSchema(nonNegativeInteger),
      encoderBridgeEncodedAccessUnitDroppedFrames: optionalSchema(nonNegativeInteger),
      // Plan 218 S2: the live stream's delivery over a rolling 30 s window
      // (absent without a stream) and per-leg fifo overflow counts.
      streamDelivery: optionalSchema(streamDeliveryStateSchema),
      streamLegOverflows: optionalSchema(
        arraySchema(
          objectSchema(
            {
              targetId: boundedString,
              platform: streamPlatformSchema,
              label: boundedString,
              overflows: nonNegativeInteger
            },
            { allowUnknown: false }
          ),
          { maxLength: 16 }
        )
      ),
      streamDestinationCount: optionalSchema(nonNegativeInteger),
      streamDestinationPlatforms: optionalSchema(
        arraySchema(streamPlatformSchema, { maxLength: 16 })
      ),
      microphoneSyncOffsetMs: optionalSchema(numberSchema({ integer: true })),
      recordingMeasuredBitrateKbps: optionalSchema(numberSchema({ min: 0 })),
      recordingOutputTotalBytes: optionalSchema(nonNegativeInteger),
      encoderBridgeStreamVideoToolboxFifoWriteP95Ms: optionalSchema(numberSchema({ min: 0 })),
      encoderBridgeStreamQueueAgeP95Ms: optionalSchema(numberSchema({ min: 0 })),
      encoderBridgeStreamQueueDepthTrips: optionalSchema(nonNegativeInteger),
      encoderBridgeStreamQueueAgeTrips: optionalSchema(nonNegativeInteger),
      encoderBridgeStreamQueueLastTrip: optionalSchema(enumSchema(['depth', 'age'])),
      windowsD3d11Media: optionalSchema(windowsD3d11MediaDiagnosticsSchema),
      previewImagePollCounts: optionalSchema(previewImagePollCountsSchema),
      compositorSourceCaptureTextureReuses: nonNegativeInteger,
      compositorCameraSourceCaptureTextureReuses: nonNegativeInteger,
      compositorScreenSourceCaptureTextureReuses: nonNegativeInteger,
      compositorSourceTextureCacheFlushes: nonNegativeInteger,
      compositorMetalCachedCaptureSourceImportsLiveCount: optionalSchema(
        nullableSchema(nonNegativeInteger)
      ),
      compositorMetalCachedCaptureSourceImportsPeakCount: optionalSchema(
        nullableSchema(nonNegativeInteger)
      ),
      compositorMetalCachedCaptureSourceImportsCeiling: optionalSchema(
        nullableSchema(nonNegativeInteger)
      ),
      compositorMetalTargetRingSlotsLiveCount: optionalSchema(nullableSchema(nonNegativeInteger)),
      compositorMetalTargetRingSlotsPeakCount: optionalSchema(nullableSchema(nonNegativeInteger)),
      compositorMetalTargetRingSlotsCeiling: optionalSchema(nullableSchema(nonNegativeInteger)),
      encoderBridgeMetalTargetRefsInFlightLiveCount: optionalSchema(
        nullableSchema(nonNegativeInteger)
      ),
      encoderBridgeMetalTargetRefsInFlightPeakCount: optionalSchema(
        nullableSchema(nonNegativeInteger)
      ),
      encoderBridgeMetalTargetRefsInFlightCeiling: optionalSchema(
        nullableSchema(nonNegativeInteger)
      ),
      nativePreviewIosurfaceImportLiveCount: optionalSchema(nullableSchema(nonNegativeInteger)),
      nativePreviewIosurfaceImportPeakCount: optionalSchema(nullableSchema(nonNegativeInteger)),
      nativePreviewIosurfaceImportCeiling: optionalSchema(nullableSchema(nonNegativeInteger)),
      previewCameraCaptureCallbackCount: nonNegativeInteger,
      previewCameraDidDropCallbackCount: nonNegativeInteger,
      previewCameraFrameStorePublications: nonNegativeInteger,
      previewCameraCaptureCallbackAgeMs: optionalSchema(nonNegativeInteger),
      previewCameraLatestSequence: optionalSchema(nonNegativeInteger),
      previewCameraCapturePixelFormat: optionalSchema(
        stringSchema({ minLength: 1, maxLength: 16 })
      ),
      previewCameraDropReasons: previewCameraDropReasonStatsSchema,
      previewCameraSurfaceBacking: previewSourceSurfaceBackingStatsSchema,
      previewScreenCaptureCallbackCount: nonNegativeInteger,
      previewScreenFrameStorePublications: nonNegativeInteger,
      previewScreenCaptureCallbackAgeMs: optionalSchema(nonNegativeInteger),
      previewScreenLatestSequence: optionalSchema(nonNegativeInteger),
      previewScreenFrameStatuses: previewScreenFrameStatusStatsSchema,
      previewScreenSurfaceBacking: previewSourceSurfaceBackingStatsSchema,
      // Absent while the capture pipeline is healthy; nullable for defense in
      // depth against the serde-null trap (0.9.68 / 0.9.79 outage class).
      capturePipelineDegradedStage: optionalSchema(
        nullableSchema(stringSchema({ minLength: 1, maxLength: 64 }))
      ),
      captureRecoveryPhase: optionalSchema(nullableSchema(captureRecoveryPhaseSchema)),
      captureRecoverySource: optionalSchema(nullableSchema(captureRecoverySourceSchema)),
      captureRecoveryAttempts: optionalSchema(nullableSchema(nonNegativeInteger)),
      captureRecoveryLastError: optionalSchema(
        nullableSchema(stringSchema({ minLength: 1, maxLength: 16_384 }))
      ),
      captureRecoveryLastDurationMs: optionalSchema(nullableSchema(numberSchema({ min: 0 }))),
      // System audio (plan 069): absent while no system source is attached;
      // nullable for defense in depth against the serde-null trap.
      systemAudioLiveLevel: optionalSchema(nullableSchema(numberSchema({ min: 0, max: 1 }))),
      systemAudioLivePeakDb: optionalSchema(nullableSchema(numberSchema())),
      systemAudioCapturedFrames: optionalSchema(nullableSchema(nonNegativeInteger)),
      systemAudioActive: optionalSchema(nullableSchema(booleanSchema)),
      audioMixClippedSamples: optionalSchema(nullableSchema(nonNegativeInteger)),
      updatedAt: optionalSchema(timestamp)
    },
    { allowUnknown: true }
  )
) as RuntimeSchema<DiagnosticStats>

const layoutTransactionResultSchema = runtimeSchema<unknown>(
  'a committed layout transaction result',
  (value, path) => {
    if (typeof value !== 'object' || value === null || Array.isArray(value)) {
      throw new Error(`${path} must be a committed layout transaction result.`)
    }
    const record = value as Record<string, unknown>
    booleanSchema.parse(record.applied, `${path}.applied`)
    enumSchema(['idle', 'hot', 'warm']).parse(record.mode, `${path}.mode`)
    numberSchema({ integer: true, min: 0 }).parse(record.sceneRevision, `${path}.sceneRevision`)
    numberSchema({ integer: true, min: 1 }).parse(record.intentId, `${path}.intentId`)
    booleanSchema.parse(record.presentationProven, `${path}.presentationProven`)
    sceneSchema.parse(record.scene, `${path}.scene`)
    compositorStatusSchema.parse(record.compositorStatus, `${path}.compositorStatus`)
    optionalText.parse(record.message, `${path}.message`)
    return value
  }
)

const sceneCommitStatusSchema = boundedSemanticValue(
  'a committed scene result',
  objectSchema(
    {
      applied: booleanSchema,
      mode: enumSchema(['idle', 'hot', 'warm']),
      sceneRevision: nonNegativeInteger,
      scene: sceneSchema,
      compositorStatus: compositorStatusSchema,
      message: optionalText
    },
    { allowUnknown: false }
  )
)

const recordingFinalizationStateSchema = enumSchema(['none', 'finalizing', 'finalized', 'failed'])
const interruptionRecoverySchema = enumSchema(['recovered', 'failed'])

const recordingFinalizationEventSchema = boundedSemanticValue(
  'a recording finalization event',
  objectSchema(
    {
      sessionId: boundedString,
      state: recordingFinalizationStateSchema,
      progressPercent: optionalSchema(numberSchema({ min: 0, max: 100 })),
      mp4Path: optionalSchema(boundedPath),
      outputPath: optionalSchema(boundedPath),
      durationMs: optionalSchema(nonNegativeInteger),
      fileSizeBytes: optionalSchema(nonNegativeInteger),
      error: optionalSchema(stringSchema({ maxLength: 16_384 })),
      interruptionRecovery: optionalSchema(interruptionRecoverySchema),
      updatedAt: timestamp
    },
    { allowUnknown: false }
  )
) as RuntimeSchema<RecordingFinalizationEvent>

const sessionSummarySchema = boundedSemanticValue(
  'a session summary',
  objectSchema(
    {
      id: boundedString,
      title: stringSchema({ maxLength: 16_384 }),
      startedAt: timestamp,
      endedAt: optionalSchema(timestamp),
      status: boundedString,
      mode: boundedString,
      outputPath: optionalSchema(boundedPath),
      mp4Path: optionalSchema(boundedPath),
      streamPreset: optionalSchema(stringSchema({ maxLength: 1024 })),
      container: optionalSchema(enumSchema(['none', 'mkv', 'flv', 'tee'])),
      durationMs: optionalSchema(nonNegativeInteger),
      fileSizeBytes: optionalSchema(nonNegativeInteger),
      sceneLabel: optionalSchema(stringSchema({ maxLength: 1024 })),
      qualityStatus: optionalSchema(boundedBackendPayloadSchema),
      healthEventCount: nonNegativeInteger,
      sessionLogCount: nonNegativeInteger,
      aiArtifactCount: nonNegativeInteger,
      readyAiArtifactKinds: optionalSchema(
        arraySchema(
          enumSchema([
            'audio-extract',
            'transcript',
            'title-description',
            'summary',
            'chapters',
            'highlights',
            'social-posts',
            'smart-zoom',
            'noise-cleanup',
            'silence-removal',
            'health-assistant'
          ]),
          { maxLength: 11 }
        )
      ),
      commentCount: nonNegativeInteger,
      derivedFromSessionId: optionalSchema(boundedString),
      sourceTitle: optionalSchema(stringSchema({ maxLength: 16_384 })),
      processingKind: optionalSchema(literalSchema('noise-cleanup')),
      // Plan 119 S13: a Clean cut output row names its source and mode;
      // `processingKind` never carries a Clean cut value (decision 12).
      cleanCutOfSessionId: optionalSchema(boundedString),
      cleanCutMode: optionalSchema(enumSchema(['clean', 'condensed'])),
      finalizationState: optionalSchema(recordingFinalizationStateSchema),
      finalizationProgressPercent: optionalSchema(numberSchema({ min: 0, max: 100 })),
      finalizationError: optionalSchema(stringSchema({ maxLength: 16_384 })),
      // Plan 157: separate-source take membership.
      takeId: optionalSchema(boundedString),
      recordingRole: optionalSchema(enumSchema(['combined', 'screen', 'camera'])),
      sourceLabel: optionalSchema(boundedString),
      // A take that ended early, recovered as MP4 (or not).
      interruptionRecovery: optionalSchema(interruptionRecoverySchema),
      // W135: a separate file the computer couldn't keep up with.
      endedEarly: optionalSchema(
        objectSchema({ mainRecordingComplete: booleanSchema }, { allowUnknown: false })
      ),
      // W424: sound lost because the computer was too busy.
      soundMissingMs: optionalSchema(nonNegativeInteger),
      // W50: a voice take.
      voiceOnly: optionalSchema(booleanSchema)
    },
    { allowUnknown: false }
  )
)

const sessionListParamsSchema = objectSchema(
  {
    cursor: optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 })),
    limit: optionalSchema(numberSchema({ integer: true, min: 1, max: 200 }))
  },
  { allowUnknown: false }
)

const sessionDetailListParamsSchema = objectSchema(
  {
    sessionId: boundedString,
    cursor: optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 })),
    limit: optionalSchema(numberSchema({ integer: true, min: 1, max: 120 }))
  },
  { allowUnknown: false }
)

const healthEventSchema = objectSchema(
  {
    id: boundedString,
    sessionId: nullableSchema(boundedString),
    level: enumSchema(['info', 'warn', 'error']),
    code: boundedString,
    message: stringSchema({ maxLength: 16_384 }),
    permissionPane: nullableSchema(
      enumSchema(['privacy', 'screen-recording', 'camera', 'microphone'])
    ),
    createdAt: timestamp
  },
  { allowUnknown: false }
)

const sessionLogEntrySchema = objectSchema(
  {
    id: boundedString,
    sessionId: boundedString,
    level: enumSchema(['info', 'warn', 'error']),
    code: boundedString,
    message: stringSchema({ maxLength: 16_384 }),
    sourceId: nullableSchema(stringSchema({ maxLength: 16_384 })),
    permissionPane: nullableSchema(
      enumSchema(['privacy', 'screen-recording', 'camera', 'microphone'])
    ),
    createdAt: timestamp
  },
  { allowUnknown: false }
)

const aiArtifactSchema = objectSchema(
  {
    id: boundedString,
    sessionId: boundedString,
    kind: enumSchema([
      'audio-extract',
      'transcript',
      'title-description',
      'summary',
      'chapters',
      'highlights',
      'social-posts',
      'smart-zoom',
      'noise-cleanup',
      'silence-removal',
      'health-assistant'
    ]),
    status: enumSchema(['ready', 'pending-consent', 'failed']),
    content: boundedBackendPayloadSchema,
    filePath: nullableSchema(boundedPath),
    createdAt: timestamp
  },
  { allowUnknown: false }
)

const nextCursorSchema = optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 }))

const sessionDeletionOperationSchema: RuntimeSchema<SessionDeletionOperation> = objectSchema(
  {
    operationId: boundedString,
    sessionId: boundedString,
    pathCount: numberSchema({ integer: true, min: 0, max: 16 }),
    blockedPathCount: numberSchema({ integer: true, min: 0, max: 16 })
  },
  { allowUnknown: false }
)

const noiseCleanupJobFieldsSchema = objectSchema(
  {
    id: boundedString,
    sourceSessionId: boundedString,
    status: enumSchema(['queued', 'processing', 'validating', 'completed', 'failed', 'cancelled']),
    progressPercent: numberSchema({ integer: true, min: 0, max: 100 }),
    preset: literalSchema('speech-v1'),
    outputSessionId: optionalSchema(boundedString),
    outputPath: optionalSchema(boundedPath),
    errorCode: optionalText,
    errorMessage: optionalText,
    createdAt: timestamp,
    updatedAt: timestamp
  },
  { allowUnknown: false }
)
const noiseCleanupJobSchema = runtimeSchema<NoiseCleanupJob>(
  'a Noise Cleanup job',
  (value, path) => {
    const job = noiseCleanupJobFieldsSchema.parse(value, path) as NoiseCleanupJob
    if (job.status === 'completed' && (!job.outputSessionId || !job.outputPath)) {
      throw new Error(`${path} must identify the completed output session and path.`)
    }
    if (job.status === 'failed' && (!job.errorCode || !job.errorMessage)) {
      throw new Error(`${path} must include a stable failure code and message.`)
    }
    return job
  }
)

// --- Clean cut (plan 119 S12a/S12b); mirrors `CleanCut*` in protocol.rs -----
const cleanCutModeSchema = enumSchema(['clean', 'condensed'])
const cleanCutJobStateSchema = enumSchema([
  'queued',
  'transcribing',
  'analyzing',
  'ready',
  'rendering',
  'validating',
  'completed',
  'failed',
  'cancelled'
])
const cleanCutRemovalKindSchema = enumSchema([
  'head',
  'tail',
  'silence',
  'gap',
  'filler',
  'retake',
  'false_start',
  'condensed',
  'manual'
])
const cleanCutKindStatSchema = objectSchema(
  {
    kind: cleanCutRemovalKindSchema,
    count: nonNegativeInteger,
    ms: nonNegativeInteger
  },
  { allowUnknown: false }
)
const cleanCutKindStatsSchema = arraySchema(cleanCutKindStatSchema, { maxLength: 16 })
const cleanCutEdlSummarySchema = objectSchema(
  {
    durationMs: nonNegativeInteger,
    keptMs: nonNegativeInteger,
    removalCount: nonNegativeInteger,
    byKind: cleanCutKindStatsSchema
  },
  { allowUnknown: false }
)
const cleanCutJobFieldsSchema = objectSchema(
  {
    id: boundedString,
    sourceSessionId: boundedString,
    mode: cleanCutModeSchema,
    state: cleanCutJobStateSchema,
    step: optionalText,
    progress: numberSchema({ min: 0, max: 1 }),
    edlRevision: nonNegativeInteger,
    edlSummary: optionalSchema(cleanCutEdlSummarySchema),
    transcriptPath: optionalSchema(boundedPath),
    outputSessionId: optionalSchema(boundedString),
    errorCode: optionalText,
    errorMessage: optionalText,
    createdAt: timestamp,
    updatedAt: timestamp
  },
  { allowUnknown: false }
)
const cleanCutJobSchema = runtimeSchema<CleanCutJob>('a Clean cut job', (value, path) => {
  const job = cleanCutJobFieldsSchema.parse(value, path) as CleanCutJob
  if (job.state === 'failed' && (!job.errorCode || !job.errorMessage)) {
    throw new Error(`${path} must include a stable failure code and message.`)
  }
  if (job.state === 'ready' && !job.edlSummary) {
    throw new Error(`${path} must carry the cut list summary once ready.`)
  }
  return job
})
const cleanCutRemovalSchema = objectSchema(
  {
    id: boundedString,
    startMs: nonNegativeInteger,
    endMs: nonNegativeInteger,
    startFrame: nonNegativeInteger,
    endFrame: nonNegativeInteger,
    kind: cleanCutRemovalKindSchema,
    reason: stringSchema({ maxLength: 2_000 }),
    confidence: optionalSchema(numberSchema({ min: 0, max: 1 })),
    enabled: booleanSchema
  },
  { allowUnknown: false }
)
const cleanCutEdlSchema = objectSchema(
  {
    version: literalSchema(1),
    sourceIdentity: objectSchema(
      {
        path: boundedPath,
        sizeBytes: nonNegativeInteger,
        modifiedUnixMs: optionalSchema(numberSchema({ integer: true }))
      },
      { allowUnknown: false }
    ),
    frameRate: objectSchema(
      {
        num: numberSchema({ integer: true, min: 1 }),
        den: numberSchema({ integer: true, min: 1 })
      },
      { allowUnknown: false }
    ),
    durationMs: nonNegativeInteger,
    removals: arraySchema(cleanCutRemovalSchema, { maxLength: 100_000 }),
    stats: objectSchema(
      { byKind: cleanCutKindStatsSchema, keptMs: nonNegativeInteger },
      { allowUnknown: false }
    )
  },
  { allowUnknown: false }
)
const cleanCutCondensedKeepSchema = objectSchema(
  {
    startMs: nonNegativeInteger,
    endMs: nonNegativeInteger,
    title: stringSchema({ maxLength: 2_000 })
  },
  { allowUnknown: false }
)
const cleanCutJobDetailSchema = objectSchema(
  {
    job: cleanCutJobSchema,
    edl: optionalSchema(cleanCutEdlSchema),
    condensedKeeps: optionalSchema(arraySchema(cleanCutCondensedKeepSchema, { maxLength: 10_000 }))
  },
  { allowUnknown: false }
)
const cleanCutJobParamsSchema = objectSchema({ jobId: boundedString }, { allowUnknown: false })
const cleanCutTranscriptSchema = objectSchema(
  {
    jobId: boundedString,
    language: nullableSchema(stringSchema({ maxLength: 64 })),
    words: arraySchema(
      objectSchema(
        {
          text: stringSchema({ maxLength: 2_000 }),
          startMs: nonNegativeInteger,
          endMs: nonNegativeInteger,
          filler: optionalSchema(literalSchema(true))
        },
        { allowUnknown: false }
      ),
      { maxLength: 500_000 }
    ),
    segments: arraySchema(
      objectSchema(
        { id: boundedString, startMs: nonNegativeInteger, endMs: nonNegativeInteger },
        { allowUnknown: false }
      ),
      { maxLength: 25_000 }
    )
  },
  { allowUnknown: false }
)
const cleanCutGetResultSchema = objectSchema(
  {
    sessionId: boundedString,
    jobs: arraySchema(cleanCutJobDetailSchema, { maxLength: 8 })
  },
  { allowUnknown: false }
)
const cleanCutStartParamsSchema = objectSchema(
  {
    sessionId: boundedString,
    mode: cleanCutModeSchema,
    consentToUploadAudio: booleanSchema,
    targetDurationSeconds: optionalSchema(numberSchema({ integer: true, min: 120, max: 3_600 }))
  },
  { allowUnknown: false }
)
const cleanCutUpdateEdlParamsSchema = objectSchema(
  {
    jobId: boundedString,
    revision: nonNegativeInteger,
    removals: optionalSchema(
      arraySchema(
        objectSchema({ id: boundedString, enabled: booleanSchema }, { allowUnknown: false }),
        {
          maxLength: 100_000
        }
      )
    ),
    addManual: optionalSchema(
      arraySchema(
        objectSchema(
          { startMs: nonNegativeInteger, endMs: nonNegativeInteger },
          { allowUnknown: false }
        ),
        { maxLength: 10_000 }
      )
    ),
    removeManual: optionalSchema(arraySchema(boundedString, { maxLength: 10_000 }))
  },
  { allowUnknown: false }
)

const fileAssessmentSchema = boundedSemanticValue(
  'a file assessment',
  objectSchema(
    {
      path: boundedPath,
      verdict: enumSchema(['clean', 'repairable', 'needs-review']),
      issues: arraySchema(boundedBackendPayloadSchema, { maxLength: 1000 }),
      reasons: arraySchema(stringSchema({ maxLength: 16_384 }), { maxLength: 1000 }),
      repairable: booleanSchema,
      hasBackup: booleanSchema
    },
    { allowUnknown: false }
  )
)

const gateStatusSchema = boundedSemanticValue(
  'a repair gate status',
  runtimeSchema('a repair gate status', (value, path) => {
    if (typeof value !== 'object' || value === null || Array.isArray(value)) {
      throw new Error(`${path} must be a repair gate status.`)
    }
    const record = value as Record<string, unknown>
    enumSchema(['ready', 'repaired', 'not-hundred-percent', 'failed']).parse(
      record.status,
      `${path}.status`
    )
    boundedPath.parse(record.path, `${path}.path`)
    return value
  })
)

const sessionStartParamsSchema = objectSchema(
  {
    sources: sourceSelectionSchema,
    layout: layoutSchema,
    scene: optionalSchema(sceneSchema),
    output: objectSchema(
      {
        recordEnabled: booleanSchema,
        streamEnabled: booleanSchema,
        outputDirectoryCapability: optionalSchema(boundedString),
        keepOriginalMkv: optionalSchema(booleanSchema),
        separateSourceRecordings: optionalSchema(
          objectSchema(
            { enabled: booleanSchema, keepCombined: booleanSchema },
            { allowUnknown: false }
          )
        ),
        video: boundedBackendParamValueSchema,
        rtmp: boundedBackendParamValueSchema
      },
      { allowUnknown: false }
    ),
    audio: optionalSchema(boundedBackendParamValueSchema),
    streaming: optionalSchema(boundedBackendParamValueSchema),
    captions: optionalSchema(boundedBackendParamValueSchema),
    // Dual-orientation simulcast: the vertical leg's layout is validated with
    // the same strict layout schema as the primary.
    simulcast: optionalSchema(
      objectSchema(
        {
          layout: layoutSchema,
          scene: optionalSchema(sceneSchema),
          video: boundedBackendParamValueSchema
        },
        { allowUnknown: false }
      )
    ),
    requestedAtMs: optionalSchema(nonNegativeInteger),
    // The replay buffer (plan 181).
    replay: optionalSchema(replayParamsSchema)
  },
  { allowUnknown: false }
)

/** A room stop, held to a show when one is named. */
const roomStopParamsSchema = optionalSchema(
  objectSchema({ showId: optionalSchema(boundedString) }, { allowUnknown: false })
)

const cloudRecordingRunSchema = objectSchema(
  { backend: nonNegativeInteger, number: nonNegativeInteger },
  { allowUnknown: false }
) as RuntimeSchema<CloudRecordingRun>

/** A room's recording stop: also held to one of the show's recordings. */
const roomRecordingStopParamsSchema = optionalSchema(
  objectSchema(
    {
      showId: optionalSchema(boundedString),
      recordingRun: optionalSchema(cloudRecordingRunSchema)
    },
    { allowUnknown: false }
  )
)

const sessionStopParamsSchema = optionalSchema(
  objectSchema(
    {
      requestedAtMs: optionalSchema(nonNegativeInteger),
      expectedSessionId: optionalSchema(boundedString)
    },
    { allowUnknown: false }
  )
)

const undefinedOrFfmpegPathSchema = unionSchema([
  undefinedSchema,
  objectSchema({ ffmpegPath: optionalSchema(boundedPath) }, { allowUnknown: false })
])

const oauthStateSchema = stringSchema({ minLength: 8, maxLength: 2048 })
const oauthCompleteParamsSchema = objectSchema(
  {
    state: oauthStateSchema,
    code: optionalSchema(stringSchema({ maxLength: 8192 })),
    error: optionalSchema(stringSchema({ maxLength: 1024 })),
    errorDescription: optionalSchema(stringSchema({ maxLength: 16_384 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<OAuthCompleteParams>

const oauthCallbackResultFields = {
  status: enumSchema(['success', 'failed', 'expired', 'unknown-state']),
  codePresent: booleanSchema,
  error: optionalSchema(stringSchema({ maxLength: 1024 })),
  message: optionalSchema(stringSchema({ maxLength: 16_384 })),
  tokenStored: booleanSchema,
  accountConnected: booleanSchema,
  retryable: booleanSchema,
  receivedAt: timestamp,
  reason: optionalSchema(stringSchema({ maxLength: 64 })),
  retryAt: optionalSchema(timestamp)
}
const oauth2CallbackResultSchema = objectSchema(
  {
    ...oauthCallbackResultFields,
    platform: optionalSchema(streamPlatformSchema),
    state: oauthStateSchema
  },
  { allowUnknown: false }
)
const xOAuth1CallbackResultSchema = objectSchema(
  {
    ...oauthCallbackResultFields,
    platform: literalSchema('x'),
    // X live uses OAuth 1.0a's request-token/verifier pair rather than an
    // OAuth2 state value. Keep that exception exact to X instead of
    // weakening state validation for every provider event.
    state: literalSchema('')
  },
  { allowUnknown: false }
)
const oauthCallbackResultSchema = runtimeSchema<OAuthCallbackResult>(
  'an OAuth2 or X OAuth1 callback result',
  (value, path) => {
    const record =
      typeof value === 'object' && value !== null && !Array.isArray(value)
        ? (value as Record<string, unknown>)
        : null
    return record?.platform === 'x' && record.state === ''
      ? xOAuth1CallbackResultSchema.parse(value, path)
      : oauth2CallbackResultSchema.parse(value, path)
  }
)

const cohostToneSchema = enumSchema(['friendly', 'short', 'professional'])
const cohostNotesSchema = stringSchema({ maxLength: 4000 })
// The backend normalises rules to these caps before it stores or sends them.
const cohostRulesSchema = arraySchema(stringSchema({ maxLength: 120 }), { maxLength: 10 })
// Plan 164 S-A2: the persona and the automatic chat block. Both sides
// validate the same bounds; image paths and template ids are plain strings
// the backend checks for shape.
const cohostPersonaImagePathSchema = stringSchema({ minLength: 1, maxLength: 256 })
// --- Buddy pets (plan 168, Phase A) ---
// A pack id is a lowercase uuid (the persona's own), `bundled:<name>`, or a
// downloaded official pack `official:<slug>` (plan 172 D4).
const buddyPackIdSchema = runtimeSchema<string>(
  'a pack id (a uuid, bundled:<name> or official:<slug>)',
  (value, path) => {
    if (!isBuddyPackId(value)) {
      throw new RuntimeSchemaError(path, 'a pack id (a uuid, bundled:<name> or official:<slug>)')
    }
    return value
  }
)
const buddyAvatarSchema = unionSchema([
  objectSchema({ kind: literalSchema('still') }, { allowUnknown: false }),
  objectSchema({ kind: literalSchema('alive'), packId: buddyPackIdSchema }, { allowUnknown: false })
]) as RuntimeSchema<BuddyAvatar>
// A reaction id a persona may name: 1 to 40 of [a-z0-9-] (`none` included).
const buddyReactionIdSchema = runtimeSchema<string>(
  'a reaction id (1 to 40 lowercase letters, digits or dashes)',
  (value, path) => {
    if (!isBuddyReactionId(value)) {
      throw new RuntimeSchemaError(
        path,
        'a reaction id (1 to 40 lowercase letters, digits or dashes)'
      )
    }
    return value
  }
)
const buddyMotionSchema = objectSchema(
  {
    intensity: numberSchema({ min: 0, max: 1 }),
    sleepAfterSeconds: unionSchema([
      literalSchema(0),
      numberSchema({
        integer: true,
        min: BUDDY_SLEEP_AFTER_MIN_SECONDS,
        max: BUDDY_SLEEP_AFTER_MAX_SECONDS
      })
    ]),
    breathing: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyMotionSettings>
const buddyReactionTableSchema = objectSchema(
  {
    follow: optionalSchema(buddyReactionIdSchema),
    subscription: optionalSchema(buddyReactionIdSchema),
    gift: optionalSchema(buddyReactionIdSchema),
    tip: optionalSchema(buddyReactionIdSchema),
    raid: optionalSchema(buddyReactionIdSchema),
    'watch-streak': optionalSchema(buddyReactionIdSchema),
    redemption: optionalSchema(buddyReactionIdSchema),
    'destination-failed': optionalSchema(buddyReactionIdSchema),
    // Plan 225 D9: the arrival triggers.
    regular: optionalSchema(buddyReactionIdSchema),
    comeback: optionalSchema(buddyReactionIdSchema),
    milestone: optionalSchema(buddyReactionIdSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyReactionTable>
// --- end Buddy pets (plan 168, Phase A) ---
const cohostPersonaSchema = objectSchema(
  {
    id: stringSchema({ minLength: 1, maxLength: 128 }),
    name: stringSchema({ minLength: 1, maxLength: 24 }),
    personality: stringSchema({ maxLength: 1200 }),
    bubbleStyle: enumSchema(['speech', 'thought', 'shout']),
    images: objectSchema(
      {
        idle: optionalSchema(cohostPersonaImagePathSchema),
        talk: optionalSchema(cohostPersonaImagePathSchema),
        laugh: optionalSchema(cohostPersonaImagePathSchema),
        think: optionalSchema(cohostPersonaImagePathSchema)
      },
      { allowUnknown: false }
    ),
    source: enumSchema(['default', 'uploaded', 'generated']),
    // Plan 168 D2, D10, D14: the backend always sends these; a patch
    // carries the whole persona.
    avatar: buddyAvatarSchema,
    motion: buddyMotionSchema,
    reactions: buddyReactionTableSchema,
    // Plan 170 D12: the library avatar this Buddy is (a uuid or
    // `official:<slug>`); absent, never null. Kept a plain bounded string so a
    // saved link never fails the settings load.
    libraryAvatarId: optionalSchema(
      stringSchema({ minLength: 1, maxLength: BUDDY_LIBRARY_ID_MAX_CHARS })
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostPersona>
const cohostGreetingTemplateSchema = objectSchema(
  {
    id: stringSchema({ minLength: 1, maxLength: 128 }),
    kind: enumSchema([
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
    ]),
    platform: optionalSchema(enumSchema(['twitch', 'youtube', 'kick', 'x'])),
    text: stringSchema({ minLength: 1, maxLength: 200 }),
    state: enumSchema(['talk', 'laugh', 'think']),
    enabled: booleanSchema,
    // Plan 168 D14: absent, never null.
    reaction: optionalSchema(buddyReactionIdSchema)
  },
  { allowUnknown: false }
)
const cohostCooldownBehaviourSchema = objectSchema(
  {
    enabled: booleanSchema,
    cooldownSeconds: numberSchema({ integer: true, min: 1, max: 3600 })
  },
  { allowUnknown: false }
)
// Plan 192 S1.1: one welcome's line. `text` absent (never null, never empty)
// is the built-in line; `state` absent reads as talk.
const cohostWelcomeLineSchema = objectSchema(
  {
    enabled: booleanSchema,
    text: optionalSchema(stringSchema({ minLength: 1, maxLength: 200 })),
    state: optionalSchema(enumSchema(['talk', 'laugh', 'think'])),
    reaction: optionalSchema(buddyReactionIdSchema)
  },
  { allowUnknown: false }
)
const cohostAutoChatSchema = objectSchema(
  {
    // Plan 211 D3: how Buddy talks, the one truth. Rust always sends it
    // after normalization; optional here like `ai`, so a block from before
    // the field still validates (the backend then reads `mode` for it).
    // Absent, never null.
    talk: optionalSchema(enumSchema(['off', 'bubble', 'suggest'])),
    // Legacy (plan 211 D3): the projection older apps read. `auto` stays
    // accepted on the way in (an old block) and is read as Bubble; the
    // backend never writes it again.
    mode: enumSchema(['off', 'suggest', 'auto']),
    greetings: objectSchema(
      {
        enabled: booleanSchema,
        templates: arraySchema(cohostGreetingTemplateSchema, { maxLength: 60 }),
        // Plan 192 D3 and D2: Rust always sends both; an older backend sends
        // neither, so both stay optional (absent, never null).
        ai: optionalSchema(booleanSchema),
        welcomes: optionalSchema(
          objectSchema(
            {
              firstTime: cohostWelcomeLineSchema,
              returning: cohostWelcomeLineSchema,
              // Plan 225 D9: absent from an older backend, never null.
              regular: optionalSchema(cohostWelcomeLineSchema),
              comeback: optionalSchema(cohostWelcomeLineSchema),
              milestone: optionalSchema(cohostWelcomeLineSchema)
            },
            { allowUnknown: false }
          )
        )
      },
      { allowUnknown: false }
    ),
    answers: cohostCooldownBehaviourSchema,
    banter: cohostCooldownBehaviourSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostAutoChat>
// Plan 225: `cohostSettings.community`. Every field is present (serde
// defaults fill an older row); the threshold is 2 to 10.
const communitySettingsSchema = objectSchema(
  {
    enabled: booleanSchema,
    regularStreams: numberSchema({ integer: true, min: 2, max: 10 }),
    welcomeOnStream: booleanSchema,
    milestoneCards: booleanSchema,
    remember: booleanSchema,
    rememberOffered: booleanSchema,
    sync: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunitySettings>
const cohostSettingsSchema = objectSchema(
  {
    enabled: booleanSchema,
    tone: cohostToneSchema,
    notes: cohostNotesSchema,
    autoHighlight: booleanSchema,
    voiceHighlight: booleanSchema,
    rules: cohostRulesSchema,
    // Plan 068: Buddy hears the microphone while live.
    listen: booleanSchema,
    // Plan 140 S3: voice commands. The backend always sends both.
    wakeWordRequired: booleanSchema,
    removeConfirm: enumSchema(['confirm', 'countdown']),
    // Plan 164 S-A2: the backend always sends both.
    persona: cohostPersonaSchema,
    autoChat: cohostAutoChatSchema,
    // Plan 225: Rust always sends it; an older backend omits it (absent,
    // never null).
    community: optionalSchema(communitySettingsSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostSettings>
const cohostSettingsPatchSchema = objectSchema(
  {
    enabled: optionalSchema(booleanSchema),
    tone: optionalSchema(cohostToneSchema),
    notes: optionalSchema(cohostNotesSchema),
    autoHighlight: optionalSchema(booleanSchema),
    voiceHighlight: optionalSchema(booleanSchema),
    // The patch is what the streamer typed; the backend trims and caps it.
    rules: optionalSchema(arraySchema(stringSchema({ maxLength: 2000 }), { maxLength: 100 })),
    listen: optionalSchema(booleanSchema),
    wakeWordRequired: optionalSchema(booleanSchema),
    removeConfirm: optionalSchema(enumSchema(['confirm', 'countdown'])),
    persona: optionalSchema(cohostPersonaSchema),
    autoChat: optionalSchema(cohostAutoChatSchema),
    community: optionalSchema(communitySettingsSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostSettingsPatch>
// --- Buddy pets (plan 168, Phase A) ---
const buddyPetSummarySchema = objectSchema(
  {
    packId: buddyPackIdSchema,
    name: stringSchema({ minLength: 1, maxLength: 64 }),
    cellSize: numberSchema({ integer: true, min: 128, max: 1024 }),
    gazeCount: numberSchema({ integer: true, min: 1, max: 64 }),
    reactions: arraySchema(stringSchema({ minLength: 1, maxLength: 64 }), { maxLength: 64 }),
    source: enumSchema(['videorc-creator', 'page-pet-import', 'still']),
    hasTalk: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyPetSummary>
const cohostPetImportParamsSchema = objectSchema(
  { folderToken: stringSchema({ minLength: 1, maxLength: 256 }) },
  { allowUnknown: false }
) as RuntimeSchema<CohostPetImportParams>
const cohostPetRemoveParamsSchema = objectSchema(
  { packId: buddyPackIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<CohostPetRemoveParams>
const cohostPetRemovedSchema = objectSchema(
  { packId: buddyPackIdSchema, settings: cohostSettingsSchema },
  { allowUnknown: false }
) as RuntimeSchema<CohostPetRemoved>
const cohostPetReactionSchema = objectSchema(
  { reaction: stringSchema({ minLength: 1, maxLength: 64 }) },
  { allowUnknown: false }
)
// --- end Buddy pets (plan 168, Phase A) ---
// --- Buddy pets (plan 168, Phase F) ---
// A creation id is the web's build id: a lowercase uuid, a folder name.
const buddyBuildIdSchema = runtimeSchema<string>('a creation id (a uuid)', (value, path) => {
  if (!isBuddyUserPackId(value)) throw new RuntimeSchemaError(path, 'a creation id (a uuid)')
  return value
})
const buddyPetGazeRowSchema = enumSchema(['up2', 'up1', 'level', 'down1', 'down2'])
const buddyPetSheetKeySchema = enumSchema(BUDDY_PET_SHEET_KEYS)
const buddyPetSha256Schema = runtimeSchema<string>('a SHA-256 in hex', (value, path) => {
  if (typeof value !== 'string' || !/^[0-9a-f]{64}$/.test(value)) {
    throw new RuntimeSchemaError(path, 'a SHA-256 in hex')
  }
  return value
})
const buddyCreationFileSchema = runtimeSchema<string>(
  'a creation file (sources/<sheet>-v<n>.png)',
  (value, path) => {
    if (!isBuddyCreationFileName(value)) {
      throw new RuntimeSchemaError(path, 'a creation file (sources/<sheet>-v<n>.png)')
    }
    return value
  }
)
const buddyPetVersionSchema = numberSchema({ integer: true, min: 1, max: 9999 })
const buddyPetCountSchema = numberSchema({ integer: true, min: 0, max: 1000 })
const buddyPetNotesItemSchema = stringSchema({
  minLength: 1,
  maxLength: BUDDY_PET_NOTES_ITEM_MAX_CHARS
})
const buddyPetIdentityNotesSchema = objectSchema(
  {
    palette: arraySchema(buddyPetNotesItemSchema, { maxLength: BUDDY_PET_NOTES_LIST_MAX }),
    materials: arraySchema(buddyPetNotesItemSchema, { maxLength: BUDDY_PET_NOTES_LIST_MAX }),
    proportions: stringSchema({ minLength: 1, maxLength: BUDDY_PET_NOTES_PROPORTIONS_MAX_CHARS }),
    asymmetric: arraySchema(
      objectSchema(
        {
          feature: stringSchema({ minLength: 1, maxLength: BUDDY_PET_NOTES_FEATURE_MAX_CHARS }),
          side: enumSchema(['left', 'right'])
        },
        { allowUnknown: false }
      ),
      { maxLength: BUDDY_PET_NOTES_ASYMMETRIC_MAX }
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyPetIdentityNotes>
const buddyPetCreatorErrorSchema = objectSchema(
  { code: stringSchema({ minLength: 1, maxLength: 128 }), message: boundedString },
  { allowUnknown: false }
)
const buddyPetCreationSourceSchema = objectSchema(
  {
    sheet: stringSchema({ minLength: 1, maxLength: 40 }),
    version: buddyPetVersionSchema,
    file: buddyCreationFileSchema,
    sha256: buddyPetSha256Schema,
    opaque: booleanSchema,
    referenceVersion: optionalSchema(buddyPetVersionSchema),
    createdAt: timestamp
  },
  { allowUnknown: false }
)
const buddyPetBuildFailureSchema = objectSchema(
  {
    code: stringSchema({ minLength: 1, maxLength: 128 }),
    message: boundedString,
    sheet: optionalSchema(stringSchema({ minLength: 1, maxLength: 40 })),
    cell: optionalSchema(stringSchema({ minLength: 1, maxLength: 64 }))
  },
  { allowUnknown: false }
)
const buddyPetCreationSchema = objectSchema(
  {
    buildId: buddyBuildIdSchema,
    step: enumSchema(['reference', 'pilot', 'build', 'review']),
    createdAt: timestamp,
    expiresAt: timestamp,
    expired: booleanSchema,
    sheetsAllowed: buddyPetCountSchema,
    redosAllowed: buddyPetCountSchema,
    pilotsAllowed: buddyPetCountSchema,
    sheetsRemaining: buddyPetCountSchema,
    redosRemaining: buddyPetCountSchema,
    pilotsUsed: buddyPetCountSchema,
    reference: optionalSchema(buddyPetCreationSourceSchema),
    notes: optionalSchema(buddyPetIdentityNotesSchema),
    pilot: optionalSchema(buddyPetCreationSourceSchema),
    pilotAccepted: booleanSchema,
    sheets: arraySchema(buddyPetCreationSourceSchema, { maxLength: 8 }),
    build: optionalSchema(
      objectSchema(
        {
          state: enumSchema(['built', 'failed']),
          fresh: booleanSchema,
          finishedAt: timestamp,
          error: optionalSchema(buddyPetBuildFailureSchema)
        },
        { allowUnknown: false }
      )
    ),
    running: optionalSchema(
      objectSchema(
        {
          job: enumSchema(['start', 'identity', 'sheet', 'build', 'save']),
          sheet: optionalSchema(buddyPetSheetKeySchema)
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
)
const buddyPetCreationStatusSchema = objectSchema(
  { creation: nullableSchema(buddyPetCreationSchema) },
  { allowUnknown: false }
) as RuntimeSchema<BuddyPetCreationStatus>
const cohostPetBuildIdParamsSchema = objectSchema(
  { buildId: buddyBuildIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<CohostPetBuildIdParams>
const cohostPetIdentityParamsSchema = objectSchema(
  {
    buildId: buddyBuildIdSchema,
    reference: unionSchema([
      objectSchema({ kind: literalSchema('persona-idle') }, { allowUnknown: false }),
      objectSchema(
        {
          kind: literalSchema('upload'),
          imageBase64: stringSchema({
            minLength: 4,
            maxLength: Math.ceil(BUDDY_PET_REFERENCE_UPLOAD_MAX_BYTES / 3) * 4
          })
        },
        { allowUnknown: false }
      )
    ])
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostPetIdentityParams>
const cohostPetSheetGenerateParamsSchema = objectSchema(
  {
    buildId: buddyBuildIdSchema,
    kind: enumSchema(['pilot', 'gaze', 'reactions-a', 'reactions-b', 'extras']),
    row: optionalSchema(buddyPetGazeRowSchema),
    redo: booleanSchema,
    notes: optionalSchema(buddyPetIdentityNotesSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostPetSheetGenerateParams>
const cohostPetSaveParamsSchema = objectSchema(
  {
    buildId: buddyBuildIdSchema,
    name: stringSchema({ minLength: 1, maxLength: BUDDY_PET_PACK_NAME_MAX_CHARS })
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostPetSaveParams>
const buddyPetCreationAcceptedSchema = objectSchema(
  { buildId: buddyBuildIdSchema, sheet: optionalSchema(buddyPetSheetKeySchema) },
  { allowUnknown: false }
) as RuntimeSchema<BuddyPetCreationAccepted>
const cohostPetSavedSchema = objectSchema(
  { pack: buddyPetSummarySchema, settings: cohostSettingsSchema },
  { allowUnknown: false }
) as RuntimeSchema<CohostPetSaved>
const buddyPetIdentityReadEventSchema = objectSchema(
  {
    buildId: buddyBuildIdSchema,
    notes: optionalSchema(buddyPetIdentityNotesSchema),
    error: optionalSchema(buddyPetCreatorErrorSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyPetIdentityReadEvent>
const buddyPetSheetGeneratedEventSchema = objectSchema(
  {
    buildId: buddyBuildIdSchema,
    sheet: buddyPetSheetKeySchema,
    version: optionalSchema(buddyPetVersionSchema),
    opaque: booleanSchema,
    sheetsRemaining: optionalSchema(buddyPetCountSchema),
    redosRemaining: optionalSchema(buddyPetCountSchema),
    error: optionalSchema(buddyPetCreatorErrorSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyPetSheetGeneratedEvent>
const buddyPetBuildProgressEventSchema = objectSchema(
  {
    buildId: buddyBuildIdSchema,
    step: enumSchema(['reading', 'cutting', 'registering', 'packing', 'writing', 'done', 'failed']),
    sheet: optionalSchema(stringSchema({ minLength: 1, maxLength: 40 })),
    cell: optionalSchema(stringSchema({ minLength: 1, maxLength: 64 })),
    done: buddyPetCountSchema,
    total: buddyPetCountSchema,
    error: optionalSchema(boundedString),
    code: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyPetBuildProgressEvent>
// --- end Buddy pets (plan 168, Phase F) ---
// --- Overlay layout (plan 164) ---
const overlayRectSchema = objectSchema(
  {
    x: numberSchema({ min: 0, max: 1 }),
    y: numberSchema({ min: 0, max: 1 }),
    w: numberSchema({ min: 0, max: 1 }),
    h: numberSchema({ min: 0, max: 1 })
  },
  { allowUnknown: false }
)
const overlayItemLayoutSchema = objectSchema(
  {
    horizontal: overlayRectSchema,
    vertical: overlayRectSchema,
    showOnStream: booleanSchema,
    showInRecording: booleanSchema
  },
  { allowUnknown: false }
)
/** `OverlayLayout::default().chat` (plan 215 D5): the chat box top-left and
 * off for both outputs. Pinned to the renderer's `DEFAULT_OVERLAY_LAYOUT` and
 * the shared fixture by the contract test. */
export const DEFAULT_CHAT_OVERLAY_ITEM_LAYOUT: Readonly<OverlayItemLayout> = Object.freeze({
  horizontal: Object.freeze({ x: 0.0225, y: 0.04, w: 0.3, h: 0.44 }),
  vertical: Object.freeze({ x: 0.071111, y: 0.08, w: 0.8, h: 0.3 }),
  showOnStream: false,
  showInRecording: false
})
// A layout from before the chat box (plan 215 G) has no `chat`: it takes the
// default, as the stored row does through `#[serde(default)]`, and keeps its
// highlight, captions and Buddy placement. Present, it is exact.
const chatOverlayItemLayoutSchema = runtimeSchema<OverlayItemLayout>(
  `${overlayItemLayoutSchema.description} or undefined (the default chat box)`,
  (value, path) =>
    value === undefined
      ? {
          ...DEFAULT_CHAT_OVERLAY_ITEM_LAYOUT,
          horizontal: { ...DEFAULT_CHAT_OVERLAY_ITEM_LAYOUT.horizontal },
          vertical: { ...DEFAULT_CHAT_OVERLAY_ITEM_LAYOUT.vertical }
        }
      : overlayItemLayoutSchema.parse(value, path)
)
// The backend always serializes every item; the other three stay required.
const overlayLayoutSchema = objectSchema(
  {
    highlight: overlayItemLayoutSchema,
    captions: overlayItemLayoutSchema,
    buddy: overlayItemLayoutSchema,
    chat: chatOverlayItemLayoutSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<OverlayLayout>
const migrateHighlightAnchorParamsSchema = objectSchema(
  { anchor: enumSchema(['top-left', 'top-right', 'bottom-left', 'bottom-right']) },
  { allowUnknown: false }
) as RuntimeSchema<MigrateHighlightAnchorParams>
// --- end overlay layout (plan 164) ---

// --- UI settings store (plan 220 S1.4a) ---
// The limits mirror `ui_settings.rs`: the backend refuses the same batches,
// with the reason; this side refuses them before they are sent, and refuses
// a forged snapshot or event before it reaches a window's cache.
const uiSettingsKeySchema = runtimeSchema<string>('a UI setting key', (value, path) => {
  const key = stringSchema({ minLength: 1, maxLength: UI_SETTINGS_KEY_MAX_CHARS }).parse(
    value,
    path
  )
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f-\u009f]/.test(key)) {
    throw new RuntimeSchemaError(path, 'a UI setting key without control characters')
  }
  if (key.trim() !== key) {
    throw new RuntimeSchemaError(path, 'a UI setting key without surrounding whitespace')
  }
  return key
})
const uiSettingsBoundedJsonSchema = boundedJsonValueSchema({
  maxStringLength: UI_SETTINGS_VALUE_MAX_BYTES,
  maxTotalStringLength: UI_SETTINGS_BATCH_MAX_BYTES
})
const uiSettingsValueSchema = runtimeSchema<UiSettingsValue>(
  'a UI setting value (JSON, never null)',
  (value, path) => {
    if (value === null) {
      throw new RuntimeSchemaError(path, 'a UI setting value (JSON, never null)')
    }
    return uiSettingsBoundedJsonSchema.parse(value, path) as UiSettingsValue
  }
)
/** A record of settings whose keys are checked too (`recordSchema` checks values only). */
function uiSettingsEntriesSchema(maxKeys: number): RuntimeSchema<Record<string, UiSettingsValue>> {
  const values = recordSchema(uiSettingsValueSchema, { maxKeys })
  return runtimeSchema<Record<string, UiSettingsValue>>('UI settings entries', (value, path) => {
    const entries = values.parse(value, path)
    for (const key of Object.keys(entries)) uiSettingsKeySchema.parse(key, `${path}.${key}`)
    return entries
  })
}
const uiSettingsKeyListSchema = arraySchema(uiSettingsKeySchema, {
  maxLength: UI_SETTINGS_BATCH_MAX_KEYS
})
const uiSettingsRevisionSchema = numberSchema({ integer: true, min: 0 })
const uiSettingsWriterSchema = optionalSchema(
  stringSchema({ minLength: 1, maxLength: UI_SETTINGS_WRITER_MAX_CHARS })
)
export const uiSettingsGetParamsSchema = objectSchema(
  { keys: optionalSchema(uiSettingsKeyListSchema) },
  { allowUnknown: false }
) as RuntimeSchema<UiSettingsGetParams>
/** The whole store: more keys than one batch (every `videorc.sources.more.<id>`). */
export const uiSettingsSnapshotSchema = objectSchema(
  {
    entries: uiSettingsEntriesSchema(10_000),
    revision: uiSettingsRevisionSchema,
    localStorageMigrated: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<UiSettingsSnapshot>
export const uiSettingsSetParamsSchema = runtimeSchema<UiSettingsSetParams>(
  'a UI settings batch',
  (value, path) => {
    const batch = objectSchema(
      {
        put: optionalSchema(uiSettingsEntriesSchema(UI_SETTINGS_BATCH_MAX_KEYS)),
        delete: optionalSchema(uiSettingsKeyListSchema),
        ifAbsent: optionalSchema(booleanSchema),
        localStorageMigrated: optionalSchema(booleanSchema),
        unlessUpdatedAfter: optionalSchema(
          recordSchema(numberSchema({ integer: true, min: 0 }), {
            maxKeys: UI_SETTINGS_BATCH_MAX_KEYS
          })
        ),
        writer: uiSettingsWriterSchema
      },
      { allowUnknown: false }
    ).parse(value, path) as UiSettingsSetParams
    const put = batch.put ?? {}
    const deletes = batch.delete ?? []
    for (const key of Object.keys(batch.unlessUpdatedAfter ?? {})) {
      if (!(key in put) && !deletes.includes(key)) {
        throw new RuntimeSchemaError(
          `${path}.unlessUpdatedAfter`,
          `a write time only for a key the batch puts or deletes (${key})`
        )
      }
    }
    if (Object.keys(put).length + deletes.length > UI_SETTINGS_BATCH_MAX_KEYS) {
      throw new RuntimeSchemaError(
        path,
        `a UI settings batch naming at most ${UI_SETTINGS_BATCH_MAX_KEYS} keys`
      )
    }
    const seen = new Set<string>()
    for (const key of deletes) {
      if (key in put) {
        throw new RuntimeSchemaError(`${path}.delete`, `a key not also put (${key})`)
      }
      if (seen.has(key)) {
        throw new RuntimeSchemaError(`${path}.delete`, `each key once (${key})`)
      }
      seen.add(key)
    }
    return batch
  }
)
export const uiSettingsChangeSchema = objectSchema(
  {
    revision: uiSettingsRevisionSchema,
    put: uiSettingsEntriesSchema(UI_SETTINGS_BATCH_MAX_KEYS),
    delete: uiSettingsKeyListSchema,
    writer: uiSettingsWriterSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<UiSettingsChange>
// --- end UI settings store (plan 220 S1.4a) ---
// --- Chat on stream (plan 215 G) ---
// A 4 MB PNG cap on the Rust side: base64 of that is 5.6 M characters. The
// rects are the overlay layout's, optional like the highlight's.
const setChatOverlayParamsSchema = objectSchema(
  {
    // Plan 260 S1.2: the backend draws the box from the messages named (at
    // most five shown) for the canvas given; the PNG is the previous
    // release's path.
    pngBase64: optionalSchema(stringSchema({ minLength: 4, maxLength: 5_600_000 })),
    messageIds: optionalSchema(
      arraySchema(stringSchema({ minLength: 1, maxLength: 512 }), { maxLength: 50 })
    ),
    canvasWidth: optionalSchema(numberSchema({ integer: true, min: 1, max: 8192 })),
    canvasHeight: optionalSchema(numberSchema({ integer: true, min: 1, max: 8192 })),
    rect: optionalSchema(overlayRectSchema),
    verticalPngBase64: optionalSchema(stringSchema({ minLength: 4, maxLength: 5_600_000 })),
    verticalRect: optionalSchema(overlayRectSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<SetChatOverlayParams>
const chatOverlayInfoSchema = objectSchema(
  {
    active: booleanSchema,
    width: numberSchema({ integer: true, min: 0 }),
    height: numberSchema({ integer: true, min: 0 }),
    revision: numberSchema({ integer: true, min: 0 }),
    vertical: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<ChatOverlayInfo>
// A canvas is omitted, never null, when the session has no such leg (no
// session, or no portrait leg; `skip_serializing_if` on the Rust side).
const chatOverlayCanvasSchema = objectSchema(
  {
    width: numberSchema({ integer: true, min: 1 }),
    height: numberSchema({ integer: true, min: 1 })
  },
  { allowUnknown: false }
)
const chatOverlayCanvasesSchema = objectSchema(
  {
    horizontal: optionalSchema(chatOverlayCanvasSchema),
    vertical: optionalSchema(chatOverlayCanvasSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<ChatOverlayCanvases>
// --- end chat on stream (plan 215 G) ---
// --- Banners (plan 186) ---
// Exact: the pinned `banner` fixture. The only optional fields are the Phase 2
// timer, omitted when off (`skip_serializing_if`); a `null` is refused, the
// serde null trap. Ids are opaque tokens that also name the image files.
const bannerIdSchema = runtimeSchema<string>('a banner id', (value, path) => {
  if (typeof value !== 'string' || !/^[A-Za-z0-9_-]{1,128}$/.test(value)) {
    throw new RuntimeSchemaError(path, 'a banner id')
  }
  return value
})
const bannerFileNameSchema = runtimeSchema<string>('a banner file basename', (value, path) => {
  if (!isBannerFileName(value)) throw new RuntimeSchemaError(path, 'a banner file basename')
  return value
})
const bannerNameSchema = stringSchema({ minLength: 1, maxLength: 256 })
const bannerPixelSizeSchema = numberSchema({ integer: true, min: 1, max: 65_536 })
const bannerTimestampSchema = stringSchema({ minLength: 1, maxLength: 128 })
const bannerSchema = objectSchema(
  {
    id: bannerIdSchema,
    name: bannerNameSchema,
    // Plan 232: only an HTML overlay carries a kind; an image omits it.
    kind: optionalSchema(literalSchema('html')),
    imageFile: bannerFileNameSchema,
    thumbnailFile: bannerFileNameSchema,
    width: bannerPixelSizeSchema,
    height: bannerPixelSizeSchema,
    hasAlpha: booleanSchema,
    sortOrder: numberSchema({ integer: true }),
    shown: booleanSchema,
    horizontal: overlayRectSchema,
    vertical: overlayRectSchema,
    showOnStream: booleanSchema,
    showInRecording: booleanSchema,
    opacity: numberSchema({ min: 0, max: BANNER_OPACITY_MAX }),
    hideAfterSec: optionalSchema(numberSchema({ integer: true, min: 1, max: 86_400 })),
    repeatEveryMin: optionalSchema(numberSchema({ integer: true, min: 1, max: 1_440 })),
    createdAt: bannerTimestampSchema,
    updatedAt: bannerTimestampSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<Banner>
const bannerListSchema = arraySchema(bannerSchema, {
  maxLength: BANNER_MAX_COUNT
}) as RuntimeSchema<Banner[]>
const bannerImportImageParamsSchema = objectSchema(
  { sourceCapability: stringSchema({ minLength: 1, maxLength: 1024 }) },
  { allowUnknown: false }
) as RuntimeSchema<BannerImportImageParams>
const bannerUpdateParamsSchema = objectSchema(
  {
    id: bannerIdSchema,
    name: optionalSchema(bannerNameSchema),
    horizontal: optionalSchema(overlayRectSchema),
    vertical: optionalSchema(overlayRectSchema),
    showOnStream: optionalSchema(booleanSchema),
    showInRecording: optionalSchema(booleanSchema),
    opacity: optionalSchema(numberSchema({ min: BANNER_OPACITY_MIN, max: BANNER_OPACITY_MAX })),
    // `0` turns a timer off.
    hideAfterSec: optionalSchema(numberSchema({ integer: true, min: 0, max: 86_400 })),
    repeatEveryMin: optionalSchema(numberSchema({ integer: true, min: 0, max: 1_440 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<BannerUpdateParams>
const bannerReorderParamsSchema = objectSchema(
  { ids: arraySchema(bannerIdSchema, { maxLength: BANNER_MAX_COUNT }) },
  { allowUnknown: false }
) as RuntimeSchema<BannerReorderParams>
const bannerIdParamsSchema = objectSchema(
  { id: bannerIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<BannerIdParams>
const bannerHideParamsSchema = objectSchema(
  { id: optionalSchema(bannerIdSchema) },
  { allowUnknown: false }
) as RuntimeSchema<BannerHideParams>
// --- end banners (plan 186) ---

// --- HTML overlays (plan 232) ---
// Exact, like banners: optional fields are omitted when absent, never `null`.
const bannerImportHtmlParamsSchema = objectSchema(
  { sourceCapability: stringSchema({ minLength: 1, maxLength: 1024 }) },
  { allowUnknown: false }
) as RuntimeSchema<BannerImportHtmlParams>
const htmlOverlayFrameSideSchema = numberSchema({ integer: true, min: 1, max: 3840 })
const htmlOverlayTargetSchema = objectSchema(
  {
    id: bannerIdSchema,
    pageWidth: htmlOverlayFrameSideSchema,
    pageHeight: htmlOverlayFrameSideSchema,
    frameWidth: htmlOverlayFrameSideSchema,
    frameHeight: htmlOverlayFrameSideSchema,
    fps: numberSchema({ integer: true, min: 1, max: HTML_OVERLAY_MAX_FPS })
  },
  { allowUnknown: false }
) as RuntimeSchema<HtmlOverlayTarget>
const htmlOverlayTargetsSchema = objectSchema(
  { targets: arraySchema(htmlOverlayTargetSchema, { maxLength: HTML_OVERLAY_MAX_TARGETS }) },
  { allowUnknown: false }
) as RuntimeSchema<HtmlOverlayTargets>
const htmlOverlayCountSchema = numberSchema({ integer: true, min: 0 })
const htmlOverlayDetailSchema = stringSchema({ minLength: 1, maxLength: 1024 })
const htmlOverlayStatusSchema = objectSchema(
  {
    id: bannerIdSchema,
    state: enumSchema(['loading', 'live', 'failed', 'unavailable']),
    detail: optionalSchema(htmlOverlayDetailSchema),
    frameWidth: optionalSchema(htmlOverlayFrameSideSchema),
    frameHeight: optionalSchema(htmlOverlayFrameSideSchema),
    blockedRequests: optionalSchema(numberSchema({ integer: true, min: 1 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<HtmlOverlayStatus>
const htmlOverlayStatusesSchema = objectSchema(
  { overlays: arraySchema(htmlOverlayStatusSchema, { maxLength: BANNER_MAX_COUNT }) },
  { allowUnknown: false }
) as RuntimeSchema<HtmlOverlayStatuses>
const htmlOverlayStatsSchema = objectSchema(
  {
    framesReceived: htmlOverlayCountSchema,
    framesDropped: htmlOverlayCountSchema,
    bytesReceived: htmlOverlayCountSchema,
    convertMicros: htmlOverlayCountSchema,
    uploadsOpened: htmlOverlayCountSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<HtmlOverlayStats>
const htmlOverlayHostReportParamsSchema = objectSchema(
  {
    id: bannerIdSchema,
    state: enumSchema(['loading', 'live', 'failed']),
    detail: optionalSchema(htmlOverlayDetailSchema),
    blockedRequests: optionalSchema(htmlOverlayCountSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<HtmlOverlayHostReportParams>
// --- end HTML overlays (plan 232) ---

// --- Soundboard (plan 189) ---
// Exact: the pinned `sound` fixtures. Optional fields (`hotkey`, `starter`,
// `voiceId` on a press that stopped) are omitted when absent
// (`skip_serializing_if`); a `null` is refused, the serde null trap.
const soundIdSchema = runtimeSchema<string>('a sound id', (value, path) => {
  if (typeof value !== 'string' || !/^[A-Za-z0-9_-]{1,128}$/.test(value)) {
    throw new RuntimeSchemaError(path, 'a sound id')
  }
  return value
})
const soundFileNameSchema = runtimeSchema<string>('a sound file basename', (value, path) => {
  if (!isSoundFileName(value)) throw new RuntimeSchemaError(path, 'a sound file basename')
  return value
})
const soundStarterSlugSchema = runtimeSchema<string>('a starter sound slug', (value, path) => {
  if (!isSoundStarterSlug(value)) throw new RuntimeSchemaError(path, 'a starter sound slug')
  return value
})
const soundNameSchema = stringSchema({ minLength: 1, maxLength: SOUND_NAME_MAX_CHARS })
const soundHotkeySchema = enumSchema(SOUND_HOTKEYS)
const soundModeSchema = enumSchema(SOUND_MODES)
const soundVolumeDbSchema = numberSchema({
  integer: true,
  min: SOUND_VOLUME_DB_MIN,
  max: SOUND_VOLUME_DB_MAX
})
const soundboardVolumeDbSchema = numberSchema({
  integer: true,
  min: SOUNDBOARD_VOLUME_DB_MIN,
  max: SOUNDBOARD_VOLUME_DB_MAX
})
const soundTimestampSchema = stringSchema({ minLength: 1, maxLength: 128 })
const soundSchema = objectSchema(
  {
    id: soundIdSchema,
    name: soundNameSchema,
    file: soundFileNameSchema,
    durationMs: numberSchema({ integer: true, min: 1, max: SOUND_MAX_DURATION_MS }),
    loudnessLufs: numberSchema({ min: -120, max: 24 }),
    levelDb: numberSchema({ min: SOUND_LEVEL_DB_MIN, max: SOUND_LEVEL_DB_MAX }),
    volumeDb: soundVolumeDbSchema,
    mode: soundModeSchema,
    hotkey: optionalSchema(soundHotkeySchema),
    starter: optionalSchema(soundStarterSlugSchema),
    sortOrder: numberSchema({ integer: true }),
    createdAt: soundTimestampSchema,
    updatedAt: soundTimestampSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<Sound>
const soundListSchema = arraySchema(soundSchema, {
  maxLength: SOUND_MAX_COUNT
}) as RuntimeSchema<Sound[]>
// --- Chat commands (plan 226) ---
// Exact: the pinned `chatCommand` fixture; no optional fields go out, so a
// `null` anywhere is refused (the serde null trap). The limits count Unicode
// code points in both languages; `stringSchema` counts UTF-16 units, so its
// bounds are twice the code-point limits and the editor holds the real ones.
const chatCommandIdSchema = stringSchema({ minLength: 1, maxLength: 128 })
const chatCommandNameSchema = runtimeSchema<string>('a chat command name', (value, path) => {
  if (
    typeof value !== 'string' ||
    value.length > CHAT_COMMAND_NAME_MAX_CHARS ||
    !/^[a-z0-9_-]+$/.test(value)
  ) {
    throw new RuntimeSchemaError(path, 'a chat command name')
  }
  return value
})
const chatCommandSchema = objectSchema(
  {
    id: chatCommandIdSchema,
    name: chatCommandNameSchema,
    description: stringSchema({
      minLength: 1,
      maxLength: CHAT_COMMAND_DESCRIPTION_MAX_CHARS * 2
    }),
    reply: stringSchema({ minLength: 1, maxLength: CHAT_COMMAND_REPLY_MAX_CHARS * 2 }),
    enabled: booleanSchema,
    createdAt: timestamp,
    updatedAt: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<ChatCommand>
const chatCommandsStateSchema = objectSchema(
  {
    commands: arraySchema(chatCommandSchema, { maxLength: CHAT_COMMAND_MAX_COUNT }),
    listEnabled: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<ChatCommandsState>
// Params are what the editor sends before the backend normalizes and checks
// them, so they are bounded, not exact.
const chatCommandSaveParamsSchema = objectSchema(
  {
    id: optionalSchema(chatCommandIdSchema),
    name: stringSchema({ maxLength: 256 }),
    description: stringSchema({ maxLength: 1024 }),
    reply: stringSchema({ maxLength: 2048 }),
    enabled: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<ChatCommandSaveParams>
const chatCommandIdParamsSchema = objectSchema(
  { id: chatCommandIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<ChatCommandIdParams>
const chatCommandsListEnabledParamsSchema = objectSchema(
  { enabled: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<ChatCommandsListEnabledParams>
const chatCommandPostParamsSchema = objectSchema(
  {
    sessionId: stringSchema({ minLength: 1, maxLength: 256 }),
    name: stringSchema({ minLength: 1, maxLength: 256 })
  },
  { allowUnknown: false }
) as RuntimeSchema<ChatCommandPostParams>
const chatCommandPostResultSchema = objectSchema(
  {
    sent: numberSchema({ integer: true, min: 0, max: 1_000 }),
    failed: numberSchema({ integer: true, min: 0, max: 1_000 })
  },
  { allowUnknown: false }
) as RuntimeSchema<ChatCommandPostResult>
const chatCommandReplyFailedSchema = objectSchema(
  {
    sessionId: stringSchema({ minLength: 1, maxLength: 256 }),
    destinationId: stringSchema({ minLength: 1, maxLength: 512 }),
    platform: streamPlatformSchema,
    command: chatCommandNameSchema,
    reason: stringSchema({ minLength: 1, maxLength: 2000 })
  },
  { allowUnknown: false }
) as RuntimeSchema<ChatCommandReplyFailed>
// --- end chat commands (plan 226) ---
// --- Hide screen (plan 210 S7) ---
const screenPrivacyReasonSchema = enumSchema(['you', 'password-manager'])
const screenPrivacySchema = objectSchema(
  {
    generation: optionalSchema(numberSchema({ integer: true, min: 0 })),
    hidden: booleanSchema,
    since: optionalSchema(timestamp),
    reason: optionalSchema(screenPrivacyReasonSchema),
    unavailable: optionalSchema(stringSchema({ minLength: 1, maxLength: 512 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<ScreenPrivacy>
const screenHideParamsSchema = objectSchema(
  { reason: screenPrivacyReasonSchema },
  { allowUnknown: false }
) as RuntimeSchema<ScreenHideParams>
// --- end Hide screen (plan 210 S7) ---
// --- Videorc Camera (plan 214 A4) ---
const virtualCameraStateSchema = enumSchema([
  'off',
  'installing',
  'needs-approval',
  'needs-setup',
  'ready',
  'streaming',
  'unavailable'
])
const virtualCameraPlatformStepSchema = enumSchema([
  'installing',
  'needs-approval',
  'needs-reboot',
  'ready',
  'failed',
  'needs-setup',
  'setting-up',
  'unsupported'
])
const virtualCameraStatusSchema = objectSchema(
  {
    on: booleanSchema,
    available: booleanSchema,
    state: virtualCameraStateSchema,
    viewers: optionalSchema(numberSchema({ integer: true, min: 0 })),
    platformStep: optionalSchema(virtualCameraPlatformStepSchema),
    message: optionalSchema(stringSchema({ minLength: 1, maxLength: 1024 })),
    // Plan 249 S23: only while a room's Program preview owns the camera.
    source: optionalSchema(enumSchema(['room-program-preview', 'room-program-paused']))
  },
  { allowUnknown: false }
) as RuntimeSchema<VirtualCameraStatus>
const virtualCameraSetParamsSchema = objectSchema(
  { on: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<VirtualCameraSetParams>
// Plan 255: the SRT input setting and its camera's status.
const srtInputConnectionSchema = enumSchema(['cableOrThisComputer', 'wifi', 'internet'])
const srtInputPortSchema = numberSchema({ integer: true, min: 1024, max: 65535 })
const srtCameraStatusSchema = objectSchema(
  {
    listening: booleanSchema,
    signal: enumSchema(['waiting', 'receiving', 'holding', 'unsupportedCodec']),
    width: optionalSchema(numberSchema({ integer: true, min: 1 })),
    height: optionalSchema(numberSchema({ integer: true, min: 1 })),
    fps: optionalSchema(numberSchema({ min: 0 })),
    codec: optionalSchema(stringSchema({ minLength: 1, maxLength: 64 })),
    refusal: optionalSchema(enumSchema(['wrongPassphrase', 'secondSender'])),
    senderConnected: booleanSchema,
    senderSession: numberSchema({ integer: true, min: 0 }),
    framesDecoded: numberSchema({ integer: true, min: 0 }),
    detail: stringSchema({ maxLength: 256 })
  },
  { allowUnknown: false }
)
const srtInputStateSchema = objectSchema(
  {
    supported: booleanSchema,
    enabled: booleanSchema,
    port: srtInputPortSchema,
    connection: srtInputConnectionSchema,
    latencyMs: numberSchema({ integer: true, min: 0 }),
    passphrase: stringSchema({ maxLength: 79 }),
    cameraId: stringSchema({ minLength: 1, maxLength: 64 }),
    cameraName: stringSchema({ minLength: 1, maxLength: 64 }),
    status: srtCameraStatusSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<SrtInputState>
const srtInputSetParamsSchema = objectSchema(
  {
    enabled: optionalSchema(booleanSchema),
    port: optionalSchema(srtInputPortSchema),
    connection: optionalSchema(srtInputConnectionSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<SrtInputSetParams>
const cameraLowLightCameraIdSchema = stringSchema({ minLength: 1, maxLength: 1024 })
const cameraLowLightParamsSchema = objectSchema(
  { cameraId: cameraLowLightCameraIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<CameraLowLightParams>
const cameraLowLightSetParamsSchema = objectSchema(
  { cameraId: cameraLowLightCameraIdSchema, compensation: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<CameraLowLightSetParams>
const cameraLowLightStateSchema = objectSchema(
  { cameraId: cameraLowLightCameraIdSchema, supported: booleanSchema, compensation: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<CameraLowLightState>
const virtualCameraPlatformReportParamsSchema = objectSchema(
  {
    platformStep: virtualCameraPlatformStepSchema,
    message: optionalSchema(stringSchema({ minLength: 1, maxLength: 1024 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<VirtualCameraPlatformReportParams>
// --- end Videorc Camera (plan 214 A4) ---

const soundboardStateSchema = objectSchema(
  {
    sounds: soundListSchema,
    volumeDb: soundboardVolumeDbSchema,
    monitor: booleanSchema,
    startersSeeded: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<SoundboardState>
const soundImportParamsSchema = objectSchema(
  {
    sourceCapability: stringSchema({ minLength: 1, maxLength: 1024 }),
    starter: optionalSchema(
      objectSchema(
        {
          slug: soundStarterSlugSchema,
          name: soundNameSchema,
          hotkey: optionalSchema(soundHotkeySchema)
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<SoundImportParams>
const soundUpdateParamsSchema = objectSchema(
  {
    id: soundIdSchema,
    name: optionalSchema(soundNameSchema),
    volumeDb: optionalSchema(soundVolumeDbSchema),
    mode: optionalSchema(soundModeSchema),
    // `''` clears the key.
    hotkey: optionalSchema(enumSchema([...SOUND_HOTKEYS, ''] as const))
  },
  { allowUnknown: false }
) as RuntimeSchema<SoundUpdateParams>
const soundReorderParamsSchema = objectSchema(
  { ids: arraySchema(soundIdSchema, { maxLength: SOUND_MAX_COUNT }) },
  { allowUnknown: false }
) as RuntimeSchema<SoundReorderParams>
const soundIdParamsSchema = objectSchema(
  { id: soundIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<SoundIdParams>
const soundStopParamsSchema = objectSchema(
  { id: optionalSchema(soundIdSchema) },
  { allowUnknown: false }
) as RuntimeSchema<SoundStopParams>
const soundboardSettingsParamsSchema = objectSchema(
  {
    volumeDb: optionalSchema(soundboardVolumeDbSchema),
    monitor: optionalSchema(booleanSchema),
    startersSeeded: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<SoundboardSettingsParams>
const soundVoiceIdSchema = stringSchema({ minLength: 1, maxLength: 128 })
const soundPlayResultSchema = objectSchema(
  { voiceId: soundVoiceIdSchema, onAir: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<SoundPlayResult>
const soundPressResultSchema = objectSchema(
  { voiceId: optionalSchema(soundVoiceIdSchema), onAir: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<SoundPressResult>
const soundsPlaybackSchema = objectSchema(
  {
    voices: arraySchema(
      objectSchema(
        {
          voiceId: soundVoiceIdSchema,
          soundId: soundIdSchema,
          startedAtMs: numberSchema({ integer: true, min: 0 }),
          durationMs: numberSchema({ integer: true, min: 1, max: SOUND_MAX_DURATION_MS }),
          loop: booleanSchema,
          onAir: booleanSchema
        },
        { allowUnknown: false }
      ),
      { maxLength: SOUND_MAX_VOICES }
    ),
    sessionWithoutSounds: optionalSchema(literalSchema(true))
  },
  { allowUnknown: false }
) as RuntimeSchema<SoundsPlayback>
// --- end soundboard (plan 189) ---
// Plan 089: Settings → General → "Show 7TV emotes in chat".
const sevenTvStatusSchema = objectSchema(
  {
    state: enumSchema(['off', 'idle', 'loading', 'linked', 'notLinked', 'error']),
    setName: optionalSchema(stringSchema({ maxLength: 1000 })),
    emoteCount: optionalSchema(numberSchema({ integer: true, min: 0 })),
    globalCount: optionalSchema(numberSchema({ integer: true, min: 0 })),
    platforms: optionalSchema(arraySchema(streamPlatformSchema, { maxLength: 8 })),
    error: optionalSchema(stringSchema({ maxLength: 1000 }))
  },
  { allowUnknown: false }
)
// Plan 155: the GIF mode rides the same row; the backend always sends it.
const twitchGifModeSchema = enumSchema(TWITCH_GIF_MODES)
const chatEmotesSettingsSchema = objectSchema(
  { sevenTv: booleanSchema, sevenTvStatus: sevenTvStatusSchema, twitchGifs: twitchGifModeSchema },
  { allowUnknown: false }
) as RuntimeSchema<ChatEmotesSettings>
const chatEmotesSettingsPatchSchema = objectSchema(
  { sevenTv: optionalSchema(booleanSchema), twitchGifs: optionalSchema(twitchGifModeSchema) },
  { allowUnknown: false }
) as RuntimeSchema<ChatEmotesSettingsPatch>
// Plan 094: `pausedUntil` is absent, never null, when YouTube calls may run.
const youtubeQuotaBudgetSchema = objectSchema(
  {
    units: nonNegativeInteger,
    limit: nonNegativeInteger,
    step: enumSchema(['normal', 'shed-extras', 'shed-viewers', 'essentials-only'])
  },
  { allowUnknown: false }
)
const youtubeQuotaStatusSchema = objectSchema(
  { pausedUntil: optionalSchema(timestamp), budget: optionalSchema(youtubeQuotaBudgetSchema) },
  { allowUnknown: false }
) as RuntimeSchema<YouTubeQuotaStatus>
const cohostQuestionSchema = objectSchema(
  {
    id: boundedString,
    text: stringSchema({ maxLength: 2000 }),
    messageIds: arraySchema(boundedString, { maxLength: 500 }),
    askers: arraySchema(stringSchema({ maxLength: 512 }), { maxLength: 500 }),
    platforms: arraySchema(streamPlatformSchema, { maxLength: STREAM_PLATFORMS.length }),
    priority: enumSchema(['high', 'normal', 'low']),
    suggestedReply: stringSchema({ maxLength: 2000 }),
    fromNotes: booleanSchema,
    firstSeenAt: timestamp,
    updatedAt: timestamp,
    // Tick v3 (plan 068): omitted by the backend while false.
    onTopic: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
)
// Plan 068 D8: promises, the reminder and the recap. The trigger kind
// vocabulary may grow; an unknown one still validates (the engine already
// read it as `none`).
const cohostPromiseSchema = objectSchema(
  {
    id: boundedString,
    text: stringSchema({ maxLength: 160 }),
    trigger: objectSchema(
      {
        kind: stringSchema({ minLength: 1, maxLength: 32 }),
        value: optionalSchema(nonNegativeInteger)
      },
      { allowUnknown: false }
    ),
    firstSeenAt: timestamp
  },
  { allowUnknown: false }
)
const cohostPromiseReminderSchema = objectSchema(
  { promiseId: boundedString, text: stringSchema({ maxLength: 160 }), at: timestamp },
  { allowUnknown: false }
)
const cohostRecapSchema = objectSchema(
  { text: stringSchema({ maxLength: 140 }), at: timestamp, expiresAt: timestamp },
  { allowUnknown: false }
)
// --- Know your viewers (plan 225) ---
// Every optional field is absent, never null; every object is strict.
const viewerMilestoneSchema = objectSchema(
  {
    kind: enumSchema(['streams', 'row', 'anniversary']),
    value: numberSchema({ integer: true, min: 0, max: 100_000 })
  },
  { allowUnknown: false }
)
const viewerArrivalSchema = objectSchema(
  {
    streams: numberSchema({ integer: true, min: 0, max: 1_000_000 }),
    regular: booleanSchema,
    awayDays: optionalSchema(numberSchema({ integer: true, min: 0, max: 100_000 })),
    inARow: numberSchema({ integer: true, min: 0, max: 1_000_000 }),
    milestone: optionalSchema(viewerMilestoneSchema),
    platforms: optionalSchema(
      arraySchema(streamPlatformSchema, { maxLength: STREAM_PLATFORMS.length })
    ),
    since: optionalSchema(stringSchema({ minLength: 7, maxLength: 7 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<ViewerArrival>
const communityPersonStatusSchema = enumSchema(['normal', 'bot', 'forgotten'])
const communityAccountSchema = objectSchema(
  {
    accountKey: boundedString,
    platform: streamPlatformSchema,
    authorId: boundedString,
    name: stringSchema({ maxLength: 512 }),
    handle: optionalSchema(stringSchema({ minLength: 1, maxLength: 512 })),
    avatarUrl: optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 })),
    firstSeenAt: timestamp,
    lastSeenAt: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityAccount>
const communitySupportSchema = objectSchema(
  {
    bits: optionalSchema(nonNegativeInteger),
    kicks: optionalSchema(nonNegativeInteger),
    giftedSubs: optionalSchema(nonNegativeInteger),
    subMonths: optionalSchema(nonNegativeInteger),
    tips: optionalSchema(recordSchema(nonNegativeInteger))
  },
  { allowUnknown: false }
)
const communityMemorySchema = objectSchema(
  {
    id: boundedString,
    accountKey: boundedString,
    text: stringSchema({ minLength: 1, maxLength: 400 }),
    sessionId: optionalSchema(boundedString),
    createdAt: timestamp,
    updatedAt: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityMemory>
const communitySuggestionSchema = objectSchema(
  {
    accountA: communityAccountSchema,
    accountB: communityAccountSchema,
    reason: enumSchema(['name', 'link-cancelled']),
    createdAt: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunitySuggestion>
const communitySuggestionsPageSchema = objectSchema(
  { suggestions: arraySchema(communitySuggestionSchema, { maxLength: 500 }) },
  { allowUnknown: false }
) as RuntimeSchema<CommunitySuggestionsPage>
const communityLinkEventSchema = objectSchema(
  {
    id: boundedString,
    accountKey: boundedString,
    kind: enumSchema(['self', 'manual', 'split', 'suggestion-accepted']),
    at: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityLinkEvent>
const communityPersonSchema = objectSchema(
  {
    id: stringSchema({ maxLength: 128 }),
    name: stringSchema({ maxLength: 512 }),
    avatarUrl: optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 })),
    accounts: arraySchema(communityAccountSchema, { maxLength: 64 }),
    streams: nonNegativeInteger,
    messages: nonNegativeInteger,
    inARow: nonNegativeInteger,
    bestInARow: nonNegativeInteger,
    regular: booleanSchema,
    awayDays: optionalSchema(nonNegativeInteger),
    firstSeenAt: optionalSchema(timestamp),
    lastSeenAt: optionalSchema(timestamp),
    support: communitySupportSchema,
    milestones: optionalSchema(
      arraySchema(stringSchema({ minLength: 1, maxLength: 32 }), { maxLength: 64 })
    ),
    note: stringSchema({ maxLength: 300 }),
    status: communityPersonStatusSchema,
    memories: optionalSchema(arraySchema(communityMemorySchema, { maxLength: 64 })),
    suggestions: optionalSchema(arraySchema(communitySuggestionSchema, { maxLength: 64 })),
    linkEvents: optionalSchema(arraySchema(communityLinkEventSchema, { maxLength: 256 })),
    youtube: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityPerson>
const communityPersonRowSchema = objectSchema(
  {
    id: boundedString,
    name: stringSchema({ maxLength: 512 }),
    avatarUrl: optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 })),
    platforms: arraySchema(streamPlatformSchema, { maxLength: STREAM_PLATFORMS.length }),
    streams: nonNegativeInteger,
    regular: booleanSchema,
    lastSeenAt: optionalSchema(timestamp),
    status: communityPersonStatusSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityPersonRow>
const communityListParamsSchema = objectSchema(
  {
    query: optionalSchema(stringSchema({ maxLength: 200 })),
    filter: optionalSchema(enumSchema(['regulars', 'everyone', 'linked', 'bots'])),
    sort: optionalSchema(enumSchema(['streams', 'recent', 'name'])),
    cursor: optionalSchema(stringSchema({ minLength: 1, maxLength: 64 })),
    limit: optionalSchema(numberSchema({ integer: true, min: 1, max: 100 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityListParams>
const communityListPageSchema = objectSchema(
  {
    people: arraySchema(communityPersonRowSchema, { maxLength: 100 }),
    nextCursor: optionalSchema(stringSchema({ minLength: 1, maxLength: 64 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityListPage>
const communitySummarySchema = objectSchema(
  {
    people: nonNegativeInteger,
    regulars: nonNegativeInteger,
    streams: nonNegativeInteger,
    newRegularsThisWeek: nonNegativeInteger,
    linksPending: nonNegativeInteger,
    backfill: objectSchema(
      {
        state: enumSchema(['idle', 'running', 'done']),
        done: nonNegativeInteger,
        total: nonNegativeInteger
      },
      { allowUnknown: false }
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunitySummary>
const communityPersonParamsSchema = objectSchema(
  {
    personId: optionalSchema(boundedString),
    platform: optionalSchema(streamPlatformSchema),
    authorId: optionalSchema(boundedString),
    name: optionalSchema(stringSchema({ minLength: 1, maxLength: 512 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityPersonParams>
const communityUpdateParamsSchema = objectSchema(
  {
    personId: boundedString,
    note: optionalSchema(stringSchema({ maxLength: 2000 })),
    status: optionalSchema(enumSchema(['normal', 'bot']))
  },
  { allowUnknown: false }
) as RuntimeSchema<CommunityUpdateParams>
const communityLinkParamsSchema = objectSchema(
  { personId: boundedString, otherPersonId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CommunityLinkParams>
const communityUnlinkParamsSchema = objectSchema(
  { accountKey: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CommunityUnlinkParams>
const communityUnlinkResultSchema = objectSchema(
  { personId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CommunityUnlinkResult>
const communitySuggestionParamsSchema = objectSchema(
  { accountA: boundedString, accountB: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CommunitySuggestionParams>
const communityPersonIdParamsSchema = objectSchema(
  { personId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CommunityPersonIdParams>
const communityIdParamsSchema = objectSchema(
  { id: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CommunityIdParams>
// Plan 225 D12: Export… and Import… name a capability main issued, never a
// path (the backend refuses a raw one from the renderer).
const communityExportParamsSchema = objectSchema(
  { outputDirectoryCapability: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CommunityExportParams>
const communityImportParamsSchema = objectSchema(
  { sourceCapability: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CommunityImportParams>
const communityAcceptedSchema = objectSchema(
  { accepted: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<CommunityAccepted>
const communityExportResultSchema = objectSchema(
  { people: nonNegativeInteger, bytes: nonNegativeInteger, fileName: boundedPath },
  { allowUnknown: false }
) as RuntimeSchema<CommunityExportResult>
const communityImportResultSchema = objectSchema(
  { people: nonNegativeInteger, merged: nonNegativeInteger },
  { allowUnknown: false }
) as RuntimeSchema<CommunityImportResult>
const cohostWelcomeBackSchema = objectSchema(
  {
    personId: boundedString,
    authorKey: boundedString,
    name: stringSchema({ minLength: 1, maxLength: 512 }),
    platform: streamPlatformSchema,
    arrival: viewerArrivalSchema,
    firstSeenAt: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostWelcomeBack>
/** Exactly two items (the two sides of a link). */
function pairSchema<T>(item: RuntimeSchema<T>): RuntimeSchema<[T, T]> {
  return runtimeSchema<[T, T]>('a pair', (value, path) => {
    const items = arraySchema(item, { maxLength: 2 }).parse(value, path)
    if (items.length !== 2) {
      throw new RuntimeSchemaError(path, 'exactly two items')
    }
    return items as [T, T]
  })
}
const cohostLinkMadeSchema = objectSchema(
  {
    personId: boundedString,
    names: pairSchema(stringSchema({ minLength: 1, maxLength: 512 })),
    platforms: pairSchema(streamPlatformSchema),
    accountKey: boundedString,
    at: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostLinkMade>
// --- end Know your viewers (plan 225) ---
// Plan 068 D9: "Say hi" and the dead-air nudge.
const cohostSayHiSchema = objectSchema(
  {
    authorKey: boundedString,
    name: stringSchema({ minLength: 1, maxLength: 512 }),
    platform: streamPlatformSchema,
    firstSeenAt: timestamp
  },
  { allowUnknown: false }
)
const cohostDeadAirNudgeSchema = objectSchema(
  { key: boundedString, text: stringSchema({ minLength: 1, maxLength: 1024 }), at: timestamp },
  { allowUnknown: false }
)
// `unknown` is the backend's serde catch-all for a kind newer than this build;
// it must validate, or one new server kind would drop the whole state event.
const cohostFlagKindSchema = enumSchema([
  'toxicity',
  'spam',
  'self-promo',
  'personal-info',
  'hate',
  'harassment',
  'threat',
  'sexual',
  'scam',
  'self-harm',
  'spoiler',
  'impersonation',
  'rule',
  'unknown'
])
const unitInterval = numberSchema({ min: 0, max: 1 })
const cohostFlagSchema = objectSchema(
  {
    messageId: boundedString,
    kind: cohostFlagKindSchema,
    severity: enumSchema(['high', 'medium', 'low']),
    reason: stringSchema({ maxLength: 2000 }),
    at: timestamp,
    // Wire v2 extras: absent when the server sent none — the backend never
    // serializes them as null.
    confidence: optionalSchema(unitInterval),
    target: optionalSchema(enumSchema(['streamer', 'viewer', 'group'])),
    action: optionalSchema(enumSchema(['hide', 'timeout', 'ban'])),
    alsoKinds: optionalSchema(arraySchema(cohostFlagKindSchema, { maxLength: 16 })),
    rule: optionalSchema(stringSchema({ maxLength: 120 }))
  },
  { allowUnknown: false }
)
const cohostHighlightSchema = objectSchema(
  {
    messageId: boundedString,
    score: unitInterval,
    type: enumSchema(['question', 'joke', 'praise', 'insight', 'milestone', 'other'])
  },
  { allowUnknown: false }
)
const cohostAlertSchema = objectSchema(
  {
    kind: enumSchema(['audio', 'video', 'stream-health', 'game', 'other']),
    viewers: nonNegativeInteger,
    lastSeenAt: timestamp,
    active: booleanSchema
  },
  { allowUnknown: false }
)
const cohostMoodScoresSchema = objectSchema(
  { hype: unitInterval, tension: unitInterval, confusion: unitInterval },
  { allowUnknown: false }
)
// The source vocabulary will grow (plan 060 S3 adds `voice`); a source this
// build does not know must still validate, or the whole state event drops.
const cohostAutoHighlightSchema = objectSchema(
  {
    generation: nonNegativeInteger,
    messageId: boundedString,
    source: stringSchema({ minLength: 1, maxLength: 32 }),
    refresh: booleanSchema
  },
  { allowUnknown: false }
)
// Plan 060 S3: the spotlight and the voice-resolved questions. The resolve
// reason vocabulary may grow; an unknown one still validates.
const cohostSpotlightSchema = objectSchema(
  {
    messageId: boundedString,
    questionId: optionalSchema(boundedString),
    score: unitInterval,
    at: timestamp,
    expiresAt: timestamp
  },
  { allowUnknown: false }
)
const cohostRecentlyResolvedSchema = objectSchema(
  {
    question: cohostQuestionSchema,
    reason: stringSchema({ minLength: 1, maxLength: 32 }),
    resolvedAt: timestamp
  },
  { allowUnknown: false }
)
const cohostErrorDetailSchema = objectSchema(
  {
    code: stringSchema({ minLength: 1, maxLength: 128 }),
    message: stringSchema({ maxLength: 2000 }),
    status: nullableSchema(numberSchema({ integer: true, min: 100, max: 599 }))
  },
  { allowUnknown: false }
)
// Plan 068 D6: clip marks. Optional fields are omitted by the backend when
// absent (never null).
const clipMarkSourceSchema = enumSchema(['voice', 'manual'])
const clipMarkSchema = objectSchema(
  {
    id: boundedString,
    sessionId: boundedString,
    atSeconds: numberSchema({ min: 0, max: 1_000_000_000 }),
    source: clipMarkSourceSchema,
    phrase: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    createdAt: timestamp,
    // Plan 199 D8: the press's clip length; absent on older marks.
    lookbackSeconds: optionalSchema(numberSchema({ integer: true, min: 1, max: 3600 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<ClipMark>
// Plan 092 Phase C: a level reading in dBFS, kept within -120..+48 by the
// backend (a hot input with gain can pass full scale).
const audioLevelReadingSchema = objectSchema(
  {
    peakDb: numberSchema({ min: -120, max: 48 }),
    rmsDb: numberSchema({ min: -120, max: 48 })
  },
  { allowUnknown: false }
)

const audioLevelsEventSchema = objectSchema(
  {
    // Absent while the warm microphone stands by between sessions.
    sessionId: optionalSchema(boundedString),
    microphone: optionalSchema(audioLevelReadingSchema),
    systemAudio: optionalSchema(audioLevelReadingSchema),
    // Plan 189: the soundboard's sounds as mixed.
    sounds: optionalSchema(audioLevelReadingSchema),
    master: optionalSchema(audioLevelReadingSchema),
    masterClippedSamples: nonNegativeInteger,
    // Issue 1064: the silence watchdog's report, sent only while true.
    microphoneSilent: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<AudioLevelsEvent>

const nativeClipMarkedEventSchema = objectSchema(
  {
    sessionId: boundedString,
    atSeconds: numberSchema({ min: 0, max: 1_000_000_000 }),
    source: clipMarkSourceSchema,
    saved: booleanSchema,
    reason: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<ClipMarkedEvent>

/**
 * Every reason a cloud clip mark can carry (`cloud_markers::clip_event`); a
 * refused clip is `cloud-clip-interrupted` with its `detail` in words (L2).
 */
const CLOUD_CLIP_MARK_REASONS = [
  'cloud-marker-no-media',
  'cloud-clip-saved',
  'cloud-clip-queued',
  'cloud-clip-interrupted'
] as const
const clipMarkedEventSchema = unionSchema([
  nativeClipMarkedEventSchema,
  objectSchema(
    {
      showId: boundedString,
      markerId: boundedString,
      atSeconds: numberSchema({ min: 0, max: 1e9 }),
      source: clipMarkSourceSchema,
      saved: literalSchema(true),
      reason: enumSchema(CLOUD_CLIP_MARK_REASONS),
      detail: optionalSchema(stringSchema({ minLength: 1, maxLength: 200 }))
    },
    { allowUnknown: false }
  )
])
// Caption outage presentation uses the existing degraded state and the shared
// service-unavailable reason. Keep every wire field explicit: main rejects
// unknown keys on registered events, including during an outage.
const cloudSpeechStatusSchema = objectSchema(
  {
    uploadAllowed: booleanSchema,
    sourceId: nullableSchema(stringSchema({ maxLength: 160 })),
    reason: stringSchema({ maxLength: 128 }),
    productionQualified: literalSchema(false)
  },
  { allowUnknown: false }
)
const cloudSpeechGuestStatusSchema = objectSchema(
  {
    uploadAllowed: booleanSchema,
    captioning: booleanSchema,
    reason: stringSchema({ maxLength: 128 })
  },
  { allowUnknown: false }
)
const boundedSpeechPcmSchema = runtimeSchema('bounded nonempty speech PCM', (value, path) => {
  const samples = arraySchema(numberSchema({ min: -1, max: 1 }), { maxLength: 4800 }).parse(
    value,
    path
  )
  if (!samples.length) throw new RuntimeSchemaError(path, 'nonempty speech PCM')
  return samples
})
const cloudSpeechOverlayTargetSchema = objectSchema(
  {
    active: booleanSchema,
    width: nonNegativeInteger,
    height: nonNegativeInteger,
    revision: nonNegativeInteger,
    styleRevision: nonNegativeInteger
  },
  { allowUnknown: false }
)
const captionsStatusSchema = objectSchema(
  {
    state: enumSchema([
      'idle',
      'ready',
      'starting',
      'listening',
      'reconnecting',
      'degraded',
      'blocked',
      'error',
      'live'
    ]),
    desiredEnabled: optionalSchema(booleanSchema),
    transport: optionalSchema(enumSchema(['realtime', 'chunked'])),
    audioSource: optionalSchema(enumSchema(['microphone'])),
    audioFramesSeen: optionalSchema(nonNegativeInteger),
    droppedAudioFrames: optionalSchema(nonNegativeInteger),
    droppedAudioSeconds: optionalSchema(numberSchema({ min: 0 })),
    providerReady: optionalSchema(booleanSchema),
    // Includes service-unavailable; older servers may supply other safe codes.
    reasonCode: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    message: optionalSchema(stringSchema({ maxLength: 16_384 })),
    remainingSeconds: optionalSchema(nonNegativeInteger),
    sessionClientId: optionalSchema(boundedString)
  },
  { allowUnknown: false }
) as RuntimeSchema<import('./backend').CaptionsStatus>

// Plan 068: whether Buddy hears the streamer. Every optional field is omitted
// by the backend when absent (never null).
const cohostListeningSchema = objectSchema(
  {
    state: enumSchema(['off', 'starting', 'on', 'blocked']),
    reasonCode: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    message: optionalSchema(stringSchema({ maxLength: 2000 })),
    remainingSeconds: optionalSchema(nonNegativeInteger)
  },
  { allowUnknown: false }
)
// Plan 140 S3 (contract part B): the latest voice command. Closed: a status,
// kind or key this build does not know is refused instead of rendered.
const cohostCommandTargetSchema = objectSchema(
  {
    messageId: boundedString,
    authorName: stringSchema({ maxLength: 1000 }),
    platform: streamPlatformSchema,
    excerpt: stringSchema({ maxLength: 1000 })
  },
  { allowUnknown: false }
)
const cohostCommandSchema = objectSchema(
  {
    id: boundedString,
    heard: stringSchema({ maxLength: 1000 }),
    kind: enumSchema([
      'highlight',
      'clear',
      'remove',
      'confirm',
      'cancel',
      'unknown',
      'show-banner',
      'hide-banner',
      'hide-banners',
      'show-buddy',
      'hide-buddy',
      'greet',
      'act',
      'wave',
      'remember'
    ]),
    status: enumSchema([
      'done',
      'not-found',
      'ambiguous',
      'confirm',
      'refused',
      'unavailable',
      'cancelled',
      'expired'
    ]),
    message: stringSchema({ minLength: 1, maxLength: 2000 }),
    target: optionalSchema(cohostCommandTargetSchema),
    candidates: optionalSchema(arraySchema(cohostCommandTargetSchema, { maxLength: 3 })),
    operationId: optionalSchema(boundedString),
    reason: optionalSchema(stringSchema({ maxLength: 200 })),
    at: timestamp,
    expiresAt: optionalSchema(timestamp)
  },
  { allowUnknown: false }
)
const cohostSwitchStateSchema = enumSchema(['on', 'paused'])
// Plan 164 D7: what the Buddy said or proposes; closed shapes, kebab-case
// enums, optional fields absent (never null).
const cohostUtteranceStateSchema = enumSchema(['talk', 'laugh', 'think'])
const cohostUtteranceSchema = objectSchema(
  {
    id: boundedString,
    text: stringSchema({ minLength: 1, maxLength: 2000 }),
    state: cohostUtteranceStateSchema,
    trigger: objectSchema(
      {
        kind: enumSchema(['greeting', 'answer', 'banter', 'manual', 'community']),
        eventId: optionalSchema(boundedString),
        messageId: optionalSchema(boundedString)
      },
      { allowUnknown: false }
    ),
    destinationIds: arraySchema(boundedString, { maxLength: 16 }),
    status: enumSchema(['proposed', 'sent', 'dismissed', 'bubble-only', 'failed']),
    at: timestamp,
    expiresAt: optionalSchema(timestamp),
    // Plan 225 B6: absent on every line but a milestone welcome, never null.
    milestone: optionalSchema(
      objectSchema(
        {
          messageId: boundedString,
          name: stringSchema({ minLength: 1, maxLength: 512 }),
          avatarUrl: optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 })),
          platform: streamPlatformSchema,
          label: stringSchema({ minLength: 1, maxLength: 64 })
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
)
const cohostCommandAvailabilitySchema = objectSchema(
  { voiceCommands: cohostSwitchStateSchema, remove: cohostSwitchStateSchema },
  { allowUnknown: false }
)
const cohostStateSchema = objectSchema(
  {
    sessionId: nullableSchema(boundedString),
    status: enumSchema(['off', 'listening', 'paused', 'error']),
    reason: nullableSchema(
      enumSchema([
        'premium-required',
        'consent-required',
        'session-expired',
        'signed-out',
        'quota-exhausted',
        'server-unconfigured',
        'network',
        'gateway-error',
        'own-key'
      ])
    ),
    // Optional on the wire: a backend from before `detail` existed omits it.
    detail: optionalSchema(nullableSchema(cohostErrorDetailSchema)),
    questions: arraySchema(cohostQuestionSchema, { maxLength: 40 }),
    flags: arraySchema(cohostFlagSchema, { maxLength: 50 }),
    mood: nullableSchema(enumSchema(['hype', 'calm', 'tense', 'mixed'])),
    lastTickAt: nullableSchema(timestamp),
    tickSeq: nonNegativeInteger,
    partial: booleanSchema,
    // Presence fields (W1): optional on the wire so pre-presence backends
    // still validate; the current backend always sends them.
    tickInFlight: optionalSchema(booleanSchema),
    pendingMessages: optionalSchema(nonNegativeInteger),
    nextTickAt: optionalSchema(nullableSchema(timestamp)),
    retryAt: optionalSchema(nullableSchema(timestamp)),
    messagesSeen: optionalSchema(nonNegativeInteger),
    questionsTotal: optionalSchema(nonNegativeInteger),
    // Tick wire v2: omitted by the backend while empty.
    highlights: optionalSchema(arraySchema(cohostHighlightSchema, { maxLength: 5 })),
    alerts: optionalSchema(arraySchema(cohostAlertSchema, { maxLength: 8 })),
    moodScores: optionalSchema(cohostMoodScoresSchema),
    // Plan 060 S1: absent until the engine made an automatic command.
    autoHighlight: optionalSchema(cohostAutoHighlightSchema),
    // Plan 060 S3: absent while there is no spotlight / nothing resolved.
    spotlight: optionalSchema(cohostSpotlightSchema),
    recentlyResolved: optionalSchema(arraySchema(cohostRecentlyResolvedSchema, { maxLength: 3 })),
    // Plan 068: absent without a session or from a backend before the field.
    listening: optionalSchema(cohostListeningSchema),
    // Tick v3 (plan 068 D7/D8): all absent until the engine has them.
    topic: optionalSchema(stringSchema({ maxLength: 60 })),
    promises: optionalSchema(arraySchema(cohostPromiseSchema, { maxLength: 20 })),
    promiseReminder: optionalSchema(cohostPromiseReminderSchema),
    recap: optionalSchema(cohostRecapSchema),
    sayHi: optionalSchema(arraySchema(cohostSayHiSchema, { maxLength: 5 })),
    // Plan 225 D11, D4: both absent while empty (never null).
    welcomeBack: optionalSchema(arraySchema(cohostWelcomeBackSchema, { maxLength: 8 })),
    linkMade: optionalSchema(arraySchema(cohostLinkMadeSchema, { maxLength: 32 })),
    deadAirNudge: optionalSchema(cohostDeadAirNudgeSchema),
    // Plan 140 S3: absent until a command was heard / while both switches are on.
    command: optionalSchema(cohostCommandSchema),
    commandAvailability: optionalSchema(cohostCommandAvailabilitySchema),
    // Plan 164 D7: absent while empty / zero.
    utterances: optionalSchema(arraySchema(cohostUtteranceSchema, { maxLength: 20 })),
    autoChatSends: optionalSchema(nonNegativeInteger)
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostState>
const cohostStartParamsSchema = objectSchema(
  {
    sessionId: boundedString,
    consentToProcessChat: optionalSchema(booleanSchema),
    streamTitle: optionalSchema(nullableSchema(stringSchema({ maxLength: 1000 })))
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostStartParams>
const cohostQuestionParamsSchema = objectSchema(
  { sessionId: boundedString, questionId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostQuestionParams>
const cohostFlagParamsSchema = objectSchema(
  { sessionId: boundedString, messageId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostFlagParams>
// Chat moderation (plan 140 S4): closed shapes, kebab-case enums, optional
// fields absent (never null) when the backend has nothing to say.
// 'orcle-voice' is a saved wire value (plan 170 D22); never rename it.
// 'agent' (plan 209 S12) is the backend's own: an operation may carry it,
// a renderer request never asks for it.
const moderationSourceSchema = enumSchema(['manual', 'orcle-voice', 'agent'])
const moderationRequestSourceSchema = enumSchema(['manual', 'orcle-voice'])
const removeConfirmModeSchema = enumSchema(['confirm', 'countdown'])
const moderationOperationSchema = objectSchema(
  {
    operationId: boundedString,
    sessionId: boundedString,
    messageId: boundedString,
    platform: streamPlatformSchema,
    targetId: optionalSchema(boundedString),
    authorName: stringSchema({ maxLength: 1000 }),
    excerpt: stringSchema({ maxLength: 1000 }),
    source: moderationSourceSchema,
    reason: optionalSchema(stringSchema({ maxLength: 200 })),
    phase: enumSchema([
      'pending-confirm',
      'cancelled',
      'expired',
      'executing',
      'removed',
      'hidden-locally',
      'failed',
      'delivery-unknown'
    ]),
    confirmMode: removeConfirmModeSchema,
    requiresExplicitConfirm: booleanSchema,
    confirmBy: optionalSchema(timestamp),
    executeAt: optionalSchema(timestamp),
    outcome: optionalSchema(stringSchema({ maxLength: 2000 })),
    outcomeCode: optionalSchema(
      enumSchema([
        'removed',
        'missing-scope',
        'unsupported',
        'quota-paused',
        'too-old',
        'provider-error',
        'not-found'
      ])
    ),
    createdAt: timestamp,
    updatedAt: timestamp
  },
  { allowUnknown: false }
) as RuntimeSchema<ModerationOperation>
const moderationRequestParamsSchema = objectSchema(
  {
    operationId: boundedString,
    messageId: boundedString,
    source: moderationRequestSourceSchema,
    reason: optionalSchema(stringSchema({ maxLength: 200 })),
    confirmMode: optionalSchema(removeConfirmModeSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<ModerationRequestParams>
const moderationOperationParamsSchema = objectSchema(
  { operationId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<ModerationOperationParams>
const cohostPromiseParamsSchema = objectSchema(
  { sessionId: boundedString, promiseId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostPromiseParams>
const cohostRecapParamsSchema = objectSchema(
  { sessionId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostRecapParams>
const cohostAuthorParamsSchema = objectSchema(
  { sessionId: boundedString, authorKey: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostAuthorParams>
// Plan 164 S-D2 / D7: the Stream Manager's answers to a proposed card, and
// the Say box.
const cohostUtteranceParamsSchema = objectSchema(
  { sessionId: boundedString, utteranceId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostUtteranceParams>
const cohostSayParamsSchema = objectSchema(
  {
    sessionId: optionalSchema(boundedString),
    text: stringSchema({ minLength: 1, maxLength: 200 }),
    state: optionalSchema(cohostUtteranceStateSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostSayParams>
// Plan 140 S3: answers to the card the latest voice command opened.
const cohostCommandChooseParamsSchema = objectSchema(
  { commandId: boundedString, index: numberSchema({ integer: true, min: 0, max: 2 }) },
  { allowUnknown: false }
) as RuntimeSchema<CohostCommandChooseParams>
const cohostCommandParamsSchema = objectSchema(
  { commandId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostCommandParams>
// Plan 209 S20: `/buddy <words>` and Buddy's answer (`cohost.act`, then the
// final one as `cohost.act.result`).
const cohostActIdSchema = stringSchema({ minLength: 1, maxLength: 128 })
const cohostActParamsSchema = objectSchema(
  {
    actId: cohostActIdSchema,
    sentence: stringSchema({ minLength: 1, maxLength: 2000 }),
    consentToProcessChat: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostActParams>
const cohostActAnswerSchema = objectSchema(
  {
    actId: cohostActIdSchema,
    status: enumSchema(['working', 'done', 'refused', 'unavailable', 'not-found']),
    message: stringSchema({ minLength: 1, maxLength: 2000 })
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostActAnswer>

// Plan 119 S1: the Buddy report. The blocks always ride; every optional list
// is omitted by the backend while empty (never null). `version` is pinned:
// the backend reads any other stored version as unavailable, so a report on
// the wire is always this shape.
const cohostReportQuestionOutcomeSchema = enumSchema([
  'open',
  'answered-on-air',
  'replied',
  'marked-answered',
  'dismissed',
  'shown'
])
const cohostReportQuestionSchema = objectSchema(
  {
    id: boundedString,
    text: stringSchema({ maxLength: 2000 }),
    askers: optionalSchema(arraySchema(stringSchema({ maxLength: 512 }), { maxLength: 5 })),
    platforms: optionalSchema(
      arraySchema(streamPlatformSchema, { maxLength: STREAM_PLATFORMS.length })
    ),
    priority: enumSchema(['high', 'normal', 'low']),
    firstSeenAt: timestamp,
    outcome: cohostReportQuestionOutcomeSchema
  },
  { allowUnknown: false }
)
const cohostReportQuestionsSchema = objectSchema(
  {
    total: nonNegativeInteger,
    markedAnswered: nonNegativeInteger,
    dismissed: nonNegativeInteger,
    replied: nonNegativeInteger,
    answeredOnAir: nonNegativeInteger,
    restored: nonNegativeInteger,
    shownOnStream: nonNegativeInteger,
    items: optionalSchema(arraySchema(cohostReportQuestionSchema, { maxLength: 200 }))
  },
  { allowUnknown: false }
)
const cohostReportFlagsSchema = objectSchema(
  {
    raised: nonNegativeInteger,
    dismissed: nonNegativeInteger,
    byKind: optionalSchema(
      arraySchema(
        objectSchema(
          { kind: cohostFlagKindSchema, count: nonNegativeInteger },
          { allowUnknown: false }
        ),
        { maxLength: 16 }
      )
    ),
    bySeverity: optionalSchema(
      arraySchema(
        objectSchema(
          { severity: enumSchema(['high', 'medium', 'low']), count: nonNegativeInteger },
          { allowUnknown: false }
        ),
        { maxLength: 4 }
      )
    )
  },
  { allowUnknown: false }
)
const cohostReportPromisesSchema = objectSchema(
  {
    heard: nonNegativeInteger,
    kept: nonNegativeInteger,
    dismissed: nonNegativeInteger,
    reminded: nonNegativeInteger,
    open: optionalSchema(
      arraySchema(
        objectSchema(
          { text: stringSchema({ maxLength: 160 }), firstSeenAt: timestamp },
          { allowUnknown: false }
        ),
        { maxLength: 20 }
      )
    )
  },
  { allowUnknown: false }
)
const cohostReportGreetingsSchema = objectSchema(
  {
    firstTimers: nonNegativeInteger,
    firstTimersGreeted: nonNegativeInteger,
    byVoice: nonNegativeInteger,
    byChat: nonNegativeInteger,
    onStream: nonNegativeInteger,
    manual: nonNegativeInteger,
    // Plan 192 D7: why greetings weren't posted; each key absent while zero,
    // the block absent while all are.
    skipped: optionalSchema(
      objectSchema(
        {
          noLine: optionalSchema(nonNegativeInteger),
          modeOff: optionalSchema(nonNegativeInteger),
          stale: optionalSchema(nonNegativeInteger),
          deduped: optionalSchema(nonNegativeInteger),
          held: optionalSchema(nonNegativeInteger),
          destinationFailed: optionalSchema(nonNegativeInteger),
          youtubePaused: optionalSchema(nonNegativeInteger),
          // Plan 211 D9: Bubble mode with Buddy on no output.
          noBubble: optionalSchema(nonNegativeInteger)
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
)
const cohostReportAlertSchema = objectSchema(
  {
    kind: enumSchema(['audio', 'video', 'stream-health', 'game', 'other']),
    peakViewers: nonNegativeInteger,
    active: booleanSchema,
    firstSeenAt: timestamp
  },
  { allowUnknown: false }
)
const cohostReportRecapSchema = objectSchema(
  { offered: nonNegativeInteger, drafted: nonNegativeInteger, dismissed: nonNegativeInteger },
  { allowUnknown: false }
)
// Plan 140 S3: voice-command counts; absent when none was counted.
const cohostReportCommandsSchema = objectSchema(
  {
    highlighted: nonNegativeInteger,
    cleared: nonNegativeInteger,
    removed: nonNegativeInteger,
    hiddenLocally: nonNegativeInteger,
    cancelled: nonNegativeInteger,
    expired: nonNegativeInteger,
    failed: nonNegativeInteger,
    notFound: nonNegativeInteger
  },
  { allowUnknown: false }
)
// Plan 164 D10: what the Buddy posted as the streamer.
const cohostReportPostSchema = objectSchema(
  {
    id: boundedString,
    at: timestamp,
    trigger: enumSchema(['greeting', 'answer', 'banter', 'manual']),
    text: stringSchema({ maxLength: 2000 }),
    destinations: arraySchema(streamPlatformSchema, { maxLength: STREAM_PLATFORMS.length }),
    result: enumSchema(['sent', 'partial', 'failed']),
    // Plan 192 S2.2: greetings only; absent on other posts and older rows.
    source: optionalSchema(enumSchema(['ai', 'line']))
  },
  { allowUnknown: false }
)
// Plan 211 D11: what Buddy said in its bubble on stream, written when it showed.
const cohostReportSaidSchema = objectSchema(
  {
    id: boundedString,
    at: timestamp,
    trigger: enumSchema(['greeting', 'answer', 'banter', 'manual']),
    text: stringSchema({ maxLength: 2000 }),
    source: optionalSchema(enumSchema(['ai', 'line']))
  },
  { allowUnknown: false }
)
// Plan 225 D15: the report's Community block; every object strict, every
// optional field absent, never null.
const cohostReportCommunityPersonSchema = objectSchema(
  {
    name: stringSchema({ maxLength: 500 }),
    platform: streamPlatformSchema,
    platforms: optionalSchema(
      arraySchema(streamPlatformSchema, { maxLength: STREAM_PLATFORMS.length })
    ),
    streams: nonNegativeInteger
  },
  { allowUnknown: false }
)
const cohostReportCommunityMilestoneSchema = objectSchema(
  {
    name: stringSchema({ maxLength: 500 }),
    platform: streamPlatformSchema,
    milestone: viewerMilestoneSchema
  },
  { allowUnknown: false }
)
const cohostReportCommunitySchema = objectSchema(
  {
    regularsBack: nonNegativeInteger,
    regulars: optionalSchema(arraySchema(cohostReportCommunityPersonSchema, { maxLength: 10 })),
    newRegulars: nonNegativeInteger,
    comebacks: nonNegativeInteger,
    firstTimers: nonNegativeInteger,
    firstTimersStayed: nonNegativeInteger,
    milestones: optionalSchema(
      arraySchema(cohostReportCommunityMilestoneSchema, { maxLength: 20 })
    ),
    linksMade: nonNegativeInteger,
    memoriesLearned: nonNegativeInteger,
    optOuts: nonNegativeInteger,
    summary: optionalSchema(stringSchema({ maxLength: 280 }))
  },
  { allowUnknown: false }
)
const cohostSessionReportSchema = objectSchema(
  {
    version: literalSchema(1),
    sessionId: boundedString,
    startedAt: timestamp,
    endedAt: timestamp,
    segments: nonNegativeInteger,
    streamTitle: optionalSchema(stringSchema({ maxLength: 1000 })),
    messagesSeen: nonNegativeInteger,
    shownOnStream: nonNegativeInteger,
    questions: cohostReportQuestionsSchema,
    flags: cohostReportFlagsSchema,
    promises: cohostReportPromisesSchema,
    greetings: cohostReportGreetingsSchema,
    alerts: optionalSchema(arraySchema(cohostReportAlertSchema, { maxLength: 8 })),
    recap: cohostReportRecapSchema,
    commands: optionalSchema(cohostReportCommandsSchema),
    posts: optionalSchema(arraySchema(cohostReportPostSchema, { maxLength: 200 })),
    said: optionalSchema(arraySchema(cohostReportSaidSchema, { maxLength: 200 })),
    community: optionalSchema(cohostReportCommunitySchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostSessionReport>
// A moment of the session: a clip mark or a chat peak, snapped to the
// captions. `source` is omitted by an older backend (never null).
const clipMomentSchema = objectSchema(
  {
    startMs: nonNegativeInteger,
    endMs: nonNegativeInteger,
    reason: stringSchema({ minLength: 1, maxLength: 500 }),
    excerpt: stringSchema({ maxLength: 2000 }),
    source: optionalSchema(enumSchema(['voice', 'manual', 'chat']))
  },
  { allowUnknown: false }
) as RuntimeSchema<ClipMoment>
const cohostReportChatSchema = objectSchema(
  {
    messages: nonNegativeInteger,
    byPlatform: arraySchema(
      objectSchema(
        { platform: streamPlatformSchema, messages: nonNegativeInteger },
        { allowUnknown: false }
      ),
      { maxLength: STREAM_PLATFORMS.length }
    )
  },
  { allowUnknown: false }
)
const cohostReportPayloadSchema = objectSchema(
  {
    sessionId: boundedString,
    report: nullableSchema(cohostSessionReportSchema),
    moments: arraySchema(clipMomentSchema, { maxLength: 10_000 }),
    chat: cohostReportChatSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostReportPayload>
const cohostReportGetParamsSchema = objectSchema(
  { sessionId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostReportGetParams>
const cohostReportSavedEventSchema = objectSchema(
  { sessionId: boundedString },
  { allowUnknown: false }
) as RuntimeSchema<CohostReportSavedEvent>
// --- Buddy library (plan 170 D12, D13) ---
// A user avatar id is the web's lowercase uuid; a library id is one of those
// or a known `official:<slug>` (the backend drops slugs it does not know).
const buddyUserAvatarIdSchema = runtimeSchema<string>(
  'a library avatar id (a uuid)',
  (value, path) => {
    if (!isBuddyUserAvatarId(value)) {
      throw new RuntimeSchemaError(path, 'a library avatar id (a uuid)')
    }
    return value
  }
)
const buddyLibraryIdSchema = runtimeSchema<string>(
  'a library id (a uuid or official:<slug>)',
  (value, path) => {
    if (!isBuddyLibraryId(value)) {
      throw new RuntimeSchemaError(path, 'a library id (a uuid or official:<slug>)')
    }
    return value
  }
)
const buddyOfficialIdSchema = runtimeSchema<BuddyOfficialId>(
  'an official id (official:<slug>)',
  (value, path) => {
    if (!isOfficialBuddyId(value)) {
      throw new RuntimeSchemaError(path, 'an official id (official:<slug>)')
    }
    return value
  }
)
// A cached picture: `videorc-asset://buddy/library/<uuid>/<state>-<8 hex>.png`.
const buddyLibraryPoseUrlSchema = runtimeSchema<string>(
  'a cached library picture URL',
  (value, path) => {
    if (!parseBuddyLibraryPoseUrl(value)) {
      throw new RuntimeSchemaError(path, 'a cached library picture URL')
    }
    return value as string
  }
)
const buddyLibraryNameSchema = stringSchema({
  minLength: 1,
  maxLength: BUDDY_LIBRARY_NAME_MAX_CHARS
})
const buddyLibraryPersonalitySchema = stringSchema({
  maxLength: BUDDY_LIBRARY_PERSONALITY_MAX_CHARS
})
const buddyLibraryContextSchema = stringSchema({ maxLength: BUDDY_LIBRARY_CONTEXT_MAX_CHARS })
const buddyLibraryEntrySchema = objectSchema(
  {
    id: buddyUserAvatarIdSchema,
    name: buddyLibraryNameSchema,
    description: stringSchema({ maxLength: BUDDY_LIBRARY_DESCRIPTION_MAX_CHARS }),
    personality: buddyLibraryPersonalitySchema,
    context: buddyLibraryContextSchema,
    createdAt: timestamp,
    updatedAt: timestamp,
    poses: objectSchema(
      {
        idle: nullableSchema(buddyLibraryPoseUrlSchema),
        talk: nullableSchema(buddyLibraryPoseUrlSchema),
        laugh: nullableSchema(buddyLibraryPoseUrlSchema),
        think: nullableSchema(buddyLibraryPoseUrlSchema)
      },
      { allowUnknown: false }
    ),
    // Plan 172 D9: the Buddy's alive pack (a uuid), or null.
    alive: nullableSchema(
      objectSchema(
        {
          packId: runtimeSchema<string>('a pack id (a uuid)', (value, path) => {
            if (!isBuddyUserPackId(value)) {
              throw new RuntimeSchemaError(path, 'a pack id (a uuid)')
            }
            return value
          }),
          cellSize: numberSchema({
            integer: true,
            min: BUDDY_PET_CELL_MIN,
            max: BUDDY_PET_CELL_MAX
          })
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
)
const buddyLibraryStateSchema = objectSchema(
  {
    signedIn: booleanSchema,
    official: arraySchema(
      objectSchema(
        {
          id: buddyOfficialIdSchema,
          slug: enumSchema(BUDDY_OFFICIAL_SLUGS),
          name: buddyLibraryNameSchema,
          kind: stringSchema({ minLength: 1, maxLength: 40 }),
          tagline: stringSchema({ maxLength: 200 }),
          personality: buddyLibraryPersonalitySchema,
          // Plan 172 D4, D12: where its alive pack is on this computer.
          alive: enumSchema(BUDDY_OFFICIAL_ALIVE_STATES)
        },
        { allowUnknown: false }
      ),
      { maxLength: 64 }
    ),
    mine: nullableSchema(arraySchema(buddyLibraryEntrySchema, { maxLength: 1000 })),
    activeAvatarId: nullableSchema(buddyLibraryIdSchema),
    serverActiveAvatarId: nullableSchema(buddyLibraryIdSchema),
    limit: numberSchema({ integer: true, min: 0, max: 10_000 }),
    busy: nullableSchema(
      objectSchema(
        {
          kind: enumSchema(BUDDY_LIBRARY_BUSY_KINDS),
          avatarId: optionalSchema(buddyLibraryIdSchema)
        },
        { allowUnknown: false }
      )
    ),
    error: optionalSchema(
      objectSchema({ code: boundedString, message: boundedString }, { allowUnknown: false })
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyLibraryState>
const cohostLibrarySyncParamsSchema = objectSchema(
  { reason: enumSchema(BUDDY_LIBRARY_SYNC_REASONS) },
  { allowUnknown: false }
) as RuntimeSchema<CohostLibrarySyncParams>
const cohostLibraryUseParamsSchema = objectSchema(
  { avatarId: buddyLibraryIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<CohostLibraryUseParams>
const cohostLibraryUpdateFieldsSchema = objectSchema(
  {
    avatarId: buddyUserAvatarIdSchema,
    name: optionalSchema(buddyLibraryNameSchema),
    personality: optionalSchema(buddyLibraryPersonalitySchema),
    context: optionalSchema(buddyLibraryContextSchema)
  },
  { allowUnknown: false }
)
// The web's PATCH needs at least one field.
const cohostLibraryUpdateParamsSchema = runtimeSchema<CohostLibraryUpdateParams>(
  'a library update (an avatar id and at least one of name, personality, context)',
  (value, path) => {
    const parsed = cohostLibraryUpdateFieldsSchema.parse(value, path)
    if (
      parsed.name === undefined &&
      parsed.personality === undefined &&
      parsed.context === undefined
    ) {
      throw new RuntimeSchemaError(path, 'a library update with at least one field')
    }
    return parsed as CohostLibraryUpdateParams
  }
)
const cohostLibraryDeleteParamsSchema = objectSchema(
  { avatarId: buddyUserAvatarIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<CohostLibraryDeleteParams>
const cohostLibraryAcceptedSchema = objectSchema(
  { accepted: literalSchema(true) },
  { allowUnknown: false }
) as RuntimeSchema<CohostLibraryAccepted>
// --- end Buddy library (plan 170) ---
// Plan 169 D9: the Buddy look, accepted at once and answered by events.
const cohostAvatarStateSchema = enumSchema(['idle', 'talk', 'laugh', 'think'])
const cohostAvatarRequestIdSchema = runtimeSchema<string>(
  'a look request id (a uuid)',
  (value, path) => {
    if (!isBuddyUserPackId(value)) {
      throw new RuntimeSchemaError(path, 'a look request id (a uuid)')
    }
    return value
  }
)
const cohostAvatarDraftPathSchema = runtimeSchema<string>(
  'a draft picture path (<personaId>/drafts/<requestId>/<state>.png)',
  (value, path) => {
    if (!parseBuddyDraftPath(value)) {
      throw new RuntimeSchemaError(
        path,
        'a draft picture path (<personaId>/drafts/<requestId>/<state>.png)'
      )
    }
    return value as string
  }
)
const cohostAvatarErrorDetailSchema = objectSchema(
  { code: boundedString, message: boundedString },
  { allowUnknown: false }
)
const cohostAvatarCreateParamsSchema = objectSchema(
  {
    description: optionalSchema(stringSchema({ minLength: 1, maxLength: 600 })),
    // 3 MB decoded (the backend's cap, under Vercel's 4.5 MB request body)
    // is about 4.2 M base64 characters.
    inspirationBase64: optionalSchema(stringSchema({ minLength: 1, maxLength: 4_200_000 })),
    // Plan 170 D13: the library avatar's name, personality and "About you".
    name: optionalSchema(stringSchema({ minLength: 1, maxLength: BUDDY_LIBRARY_NAME_MAX_CHARS })),
    personality: optionalSchema(stringSchema({ maxLength: BUDDY_LIBRARY_PERSONALITY_MAX_CHARS })),
    context: optionalSchema(stringSchema({ maxLength: BUDDY_LIBRARY_CONTEXT_MAX_CHARS }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostAvatarCreateParams>
const cohostAvatarRedoParamsSchema = objectSchema(
  {
    requestId: cohostAvatarRequestIdSchema,
    state: enumSchema(['talk', 'laugh', 'think'])
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostAvatarRedoParams>
const cohostAvatarRequestIdParamsSchema = objectSchema(
  { requestId: cohostAvatarRequestIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<CohostAvatarRequestIdParams>
const cohostAvatarAcceptedSchema = objectSchema(
  { requestId: cohostAvatarRequestIdSchema },
  { allowUnknown: false }
) as RuntimeSchema<CohostAvatarAccepted>
const cohostAvatarProgressEventSchema = objectSchema(
  {
    requestId: cohostAvatarRequestIdSchema,
    state: cohostAvatarStateSchema,
    phase: enumSchema(['working', 'done', 'failed']),
    path: optionalSchema(cohostAvatarDraftPathSchema),
    error: optionalSchema(cohostAvatarErrorDetailSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostAvatarProgressEvent>
const cohostAvatarDraftSchema = objectSchema(
  {
    requestId: cohostAvatarRequestIdSchema,
    images: objectSchema(
      {
        idle: optionalSchema(cohostAvatarDraftPathSchema),
        talk: optionalSchema(cohostAvatarDraftPathSchema),
        laugh: optionalSchema(cohostAvatarDraftPathSchema),
        think: optionalSchema(cohostAvatarDraftPathSchema)
      },
      { allowUnknown: false }
    ),
    failed: objectSchema(
      {
        idle: optionalSchema(cohostAvatarErrorDetailSchema),
        talk: optionalSchema(cohostAvatarErrorDetailSchema),
        laugh: optionalSchema(cohostAvatarErrorDetailSchema),
        think: optionalSchema(cohostAvatarErrorDetailSchema)
      },
      { allowUnknown: false }
    ),
    // Plan 170 D13: the library avatar the draft already is.
    libraryAvatarId: optionalSchema(buddyUserAvatarIdSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostAvatarDraft>
const cohostAvatarDraftStatusSchema = objectSchema(
  {
    draft: optionalSchema(cohostAvatarDraftSchema),
    running: optionalSchema(
      objectSchema(
        {
          requestId: cohostAvatarRequestIdSchema,
          kind: enumSchema(['create', 'redo']),
          state: optionalSchema(cohostAvatarStateSchema)
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CohostAvatarDraftStatus>
// --- Buddy overlay (plan 164) ---
const buddyBubbleSchema = objectSchema(
  { text: stringSchema({ minLength: 1, maxLength: 200 }), until: timestamp },
  { allowUnknown: false }
)
const buddyOverlaySnapshotSchema = objectSchema(
  {
    personaId: boundedString,
    state: cohostAvatarStateSchema,
    bubble: nullableSchema(buddyBubbleSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyOverlaySnapshot>
const overlayTargetInfoSchema = objectSchema(
  {
    active: booleanSchema,
    width: numberSchema({ integer: true, min: 0 }),
    height: numberSchema({ integer: true, min: 0 }),
    revision: numberSchema({ integer: true, min: 0 }),
    styleRevision: numberSchema({ integer: true, min: 0 })
  },
  { allowUnknown: false }
)
const overlayTargetsInfoSchema = objectSchema(
  { active: booleanSchema, primary: overlayTargetInfoSchema, auxiliary: overlayTargetInfoSchema },
  { allowUnknown: false }
) as RuntimeSchema<OverlayTargetsInfo>
// Plan 260 S1.2d: the backend draws the bubble from the line that is up
// (`text`, at most the Sidekick's 200 characters plus the ellipsis), its style
// and the target's canvas (the backend's 8K bound). The PNG (a 4 MB cap on the
// Rust side: base64 of that is 5.6 M characters) is the previous release's
// path.
const setBuddyOverlayParamsSchema = objectSchema(
  {
    target: enumSchema(['primary', 'auxiliary']),
    text: optionalSchema(stringSchema({ minLength: 1, maxLength: 1000 })),
    style: optionalSchema(enumSchema(['speech', 'thought', 'shout'])),
    canvasWidth: optionalSchema(numberSchema({ integer: true, min: 1, max: 8192 })),
    canvasHeight: optionalSchema(numberSchema({ integer: true, min: 1, max: 8192 })),
    pngBase64: optionalSchema(stringSchema({ minLength: 4, maxLength: 5_600_000 })),
    rect: overlayRectSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<SetBuddyOverlayParams>
// --- end Buddy overlay (plan 164) ---
// --- Drawings for the pages (plan 260 S1.2e) ---
// The backend's 4K bound for a page's sample (the Buddy page's zoomed sample
// and stream demo draw on a 4K canvas). A PNG of that is far under the wire's
// 16 M characters.
const pageSampleSideSchema = numberSchema({ integer: true, min: 1, max: 4096 })
const overlayPngSchema = objectSchema(
  {
    pngBase64: stringSchema({ minLength: 4, maxLength: 12_000_000 }),
    width: pageSampleSideSchema,
    height: pageSampleSideSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<OverlayPng>
const captionPreviewRenderParamsSchema = objectSchema(
  {
    text: stringSchema({ maxLength: 2000 }),
    canvasWidth: numberSchema({ integer: true, min: 2, max: 4096 }),
    canvasHeight: numberSchema({ integer: true, min: 2, max: 4096 }),
    position: enumSchema(['top', 'bottom']),
    textSize: enumSchema(['s', 'm', 'l']),
    styleId: optionalSchema(enumSchema(['classic', 'glass', 'lower-third', 'high-contrast']))
  },
  { allowUnknown: false }
) as RuntimeSchema<CaptionPreviewRenderParams>
const buddyBubbleRenderParamsSchema = objectSchema(
  {
    text: stringSchema({ minLength: 1, maxLength: 1000 }),
    style: enumSchema(['speech', 'thought', 'shout']),
    canvasWidth: pageSampleSideSchema,
    canvasHeight: pageSampleSideSchema,
    rect: overlayRectSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<BuddyBubbleRenderParams>
// --- end Drawings for the pages (plan 260 S1.2e) ---
// --- Buddy pets (plan 168, Phase B) ---
const clearBuddyOverlayParamsSchema = objectSchema(
  { target: optionalSchema(enumSchema(['primary', 'auxiliary'])) },
  { allowUnknown: false }
) as RuntimeSchema<ClearBuddyOverlayParams>
// --- end Buddy pets (plan 168, Phase B) ---

const scheduledMutationSchema = objectSchema(
  {
    confirmationFingerprint: optionalSchema(boundedString),
    operationId: boundedString,
    eventId: boundedString,
    expectedRevision: numberSchema({ integer: true, min: 0 }),
    metadata: optionalSchema(boundedBackendPayloadSchema),
    accountId: optionalSchema(boundedString),
    candidateId: optionalSchema(boundedString),
    candidateKind: optionalSchema(enumSchema(['broadcast', 'ingest'])),
    attemptId: optionalSchema(boundedString),
    targetId: optionalSchema(boundedString),
    video: optionalSchema(boundedBackendPayloadSchema),
    sessionId: optionalSchema(boundedString),
    // Provider of a brand-new draft; YouTube when absent.
    provider: optionalSchema(enumSchema(['youtube', 'x']))
  },
  { allowUnknown: false }
)

const sessionSourceKindSchema = enumSchema(['capture', 'camera', 'microphone'])
const sourceSwitchOperationSchema = objectSchema(
  {
    requestId: boundedString,
    kind: sessionSourceKindSchema,
    deviceId: nullableSchema(boundedString),
    stage: enumSchema([
      'admitted',
      'preparing',
      'restoring',
      'committing',
      'applied',
      'failed',
      'cancelled'
    ]),
    reason: nullableSchema(stringSchema({ maxLength: 16384 })),
    previousSource: enumSchema(['preserved', 'restored', 'unavailable']),
    outputObserved: booleanSchema,
    outputSuperseded: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
)
const sessionSourcesSchema = objectSchema(
  {
    sessionId: boundedString,
    sourceRevision: nonNegativeInteger,
    outputProcessId: nullableSchema(nonNegativeInteger),
    confirmed: objectSchema(
      {
        screenId: nullableSchema(boundedString),
        windowId: nullableSchema(boundedString),
        cameraId: nullableSchema(boundedString),
        microphoneId: nullableSchema(boundedString),
        testPattern: booleanSchema
      },
      { allowUnknown: false }
    ),
    health: arraySchema(
      objectSchema(
        {
          kind: sessionSourceKindSchema,
          deviceId: nullableSchema(boundedString),
          health: enumSchema(['none', 'starting', 'ready', 'unavailable', 'unknown'])
        },
        { allowUnknown: false }
      ),
      { maxLength: 3 }
    ),
    pending: nullableSchema(sourceSwitchOperationSchema),
    lastOperation: nullableSchema(sourceSwitchOperationSchema),
    capabilities: arraySchema(
      objectSchema(
        {
          kind: sessionSourceKindSchema,
          supported: booleanSchema,
          allowsNone: optionalSchema(booleanSchema),
          reason: nullableSchema(stringSchema({ maxLength: 16384 }))
        },
        { allowUnknown: false }
      ),
      { maxLength: 3 }
    ),
    audio: nullableSchema(
      objectSchema(
        {
          sampleCursor: nonNegativeInteger,
          generation: nonNegativeInteger,
          deviceId: nullableSchema(boundedString),
          deviceName: stringSchema({ maxLength: 16384 }),
          selectedInput: booleanSchema,
          counters: objectSchema(
            {
              capturedFrames: nonNegativeInteger,
              generatedFrames: nonNegativeInteger,
              discardedFrames: nonNegativeInteger,
              droppedFrames: nonNegativeInteger
            },
            { allowUnknown: false }
          ),
          lastCommit: nullableSchema(
            objectSchema(
              {
                sessionId: boundedString,
                requestId: boundedString,
                generation: nonNegativeInteger,
                cutoverSample: nonNegativeInteger,
                deviceId: nullableSchema(boundedString),
                outputObserved: booleanSchema
              },
              { allowUnknown: false }
            )
          )
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
)

// --- Videorc Cloud (plan 184) ------------------------------------------------
// `CloudStatus` is secret-free by construction (no url, token or key). Phases
// and the fallback reason are closed here because the backend and this
// renderer ship together; the runner's own strings never reach the renderer
// unmapped (cloud_show.rs maps them).

const cloudAllowanceSchema = objectSchema(
  {
    enabled: booleanSchema,
    secondsPerMonth: nonNegativeInteger,
    secondsUsed: nonNegativeInteger,
    overageSeconds: nonNegativeInteger,
    resetAt: optionalSchema(timestamp),
    talkShows: booleanSchema,
    guestsOnStage: optionalSchema(nonNegativeInteger),
    roomSize: optionalSchema(nonNegativeInteger),
    recordingRetentionDays: optionalSchema(nonNegativeInteger)
  },
  { allowUnknown: false }
)

const cloudProgramSchema = objectSchema(
  {
    audioRmsDb: optionalSchema(numberSchema({ min: -200, max: 48 })),
    audioSilentSeconds: optionalSchema(nonNegativeInteger),
    blackSeconds: optionalSchema(nonNegativeInteger),
    frozenSeconds: optionalSchema(nonNegativeInteger),
    avSkewMs: optionalSchema(numberSchema({ min: -100_000, max: 100_000 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudProgram>

// Plan 249 S26: open strings, as Rust keeps them: a web one release ahead
// never breaks `cloud.state`; the renderer reads an unknown value as Unknown.
const cloudOutputHealthWord = stringSchema({ minLength: 1, maxLength: 32 })
const cloudOutputHealthSchema = objectSchema(
  {
    output: cloudOutputHealthWord,
    orientation: cloudOutputHealthWord,
    egress: cloudOutputHealthWord,
    alsoRecords: optionalSchema(booleanSchema),
    page: cloudOutputHealthWord,
    pageAgeSeconds: optionalSchema(nonNegativeInteger),
    joined: booleanSchema,
    audio: cloudOutputHealthWord,
    program: optionalSchema(cloudProgramSchema),
    stageKey: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    faults: optionalSchema(
      objectSchema(
        {
          asset: optionalSchema(nonNegativeInteger),
          drop: optionalSchema(nonNegativeInteger)
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudOutputHealth>

// --- The stream watchdog (plan 223) ---
const WATCHDOG_CHECKS = [
  'mic-muted',
  'mic-silent',
  'no-voice',
  'program-silent',
  'picture-black',
  'picture-stopped',
  'destination-down',
  'platform-health',
  'bitrate-floor',
  'av-drift',
  'chat-says',
  'brb-long',
  'still-there',
  'program-unreported',
  'contribution-missing'
] as const
const watchdogAlertSchema = objectSchema(
  {
    id: boundedString,
    check: enumSchema(WATCHDOG_CHECKS),
    severity: enumSchema(['critical', 'warning', 'notice']),
    state: enumSchema(['open', 'acknowledged', 'snoozed']),
    since: timestamp,
    lastRepeatAt: optionalSchema(timestamp),
    title: stringSchema({ minLength: 1, maxLength: 200 }),
    detail: stringSchema({ maxLength: 2000 }),
    source: enumSchema(['desktop', 'cloud', 'platform']),
    platform: optionalSchema(stringSchema({ minLength: 1, maxLength: 64 })),
    targetId: optionalSchema(stringSchema({ minLength: 1, maxLength: 256 })),
    fixes: optionalSchema(
      arraySchema(
        objectSchema(
          {
            kind: enumSchema([
              'unmute',
              'end-takeover',
              'switch-scene',
              'open-audio',
              'open-health',
              'open-livestream',
              'reconnect-destination',
              'open-platform-dashboard',
              'show-brb'
            ]),
            label: stringSchema({ minLength: 1, maxLength: 120 }),
            url: optionalSchema(stringSchema({ minLength: 1, maxLength: 2048 }))
          },
          { allowUnknown: false }
        ),
        { maxLength: 4 }
      )
    ),
    snoozedUntil: optionalSchema(timestamp),
    meantTo: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<WatchdogAlert>
const watchdogAlertsViewSchema = objectSchema(
  {
    sessionId: optionalSchema(boundedString),
    alerts: arraySchema(watchdogAlertSchema, { maxLength: 64 }),
    withdrawn: optionalSchema(arraySchema(boundedString, { maxLength: 64 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<WatchdogAlertsView>
const watchdogCheckSettingSchema = objectSchema({ enabled: booleanSchema }, { allowUnknown: false })
const watchdogSettingsSchema = objectSchema(
  {
    checks: recordSchema(watchdogCheckSettingSchema, { maxKeys: 32 }),
    micMutedAfterSeconds: nonNegativeInteger,
    systemNotifications: booleanSchema,
    phonePush: booleanSchema,
    aiChatRead: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<WatchdogSettings>
const watchdogSettingsPatchSchema = objectSchema(
  {
    checks: optionalSchema(recordSchema(watchdogCheckSettingSchema, { maxKeys: 32 })),
    micMutedAfterSeconds: optionalSchema(nonNegativeInteger),
    systemNotifications: optionalSchema(booleanSchema),
    phonePush: optionalSchema(booleanSchema),
    aiChatRead: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<WatchdogSettingsPatch>
const watchdogAlertDevicesSchema = objectSchema(
  {
    devices: arraySchema(
      objectSchema(
        {
          id: boundedString,
          label: optionalSchema(stringSchema({ maxLength: 200 })),
          createdAt: optionalSchema(timestamp),
          lastOkAt: optionalSchema(timestamp)
        },
        { allowUnknown: false }
      ),
      { maxLength: 32 }
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<WatchdogAlertDevicesView>

// --- Talk shows (plan 224): the room, the recording and their params ---
const cloudRoomRequestSchema = objectSchema(
  {
    requestId: boundedString,
    name: stringSchema({ maxLength: 64 }),
    askedAt: stringSchema({ maxLength: 64 }),
    device: enumSchema(['phone', 'computer'])
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomRequest>
const cloudRoomGuestSchema = objectSchema(
  {
    guestId: boundedString,
    name: stringSchema({ maxLength: 64 }),
    joinedAt: stringSchema({ maxLength: 64 }),
    muted: booleanSchema,
    screenShareAllowed: booleanSchema
  },
  { allowUnknown: false }
)
const cloudRoomParticipantSchema = objectSchema(
  {
    identity: boundedString,
    name: stringSchema({ maxLength: 64 }),
    role: enumSchema(['host', 'guest']),
    onStage: booleanSchema,
    video: booleanSchema,
    audio: booleanSchema,
    muted: booleanSchema,
    screen: booleanSchema,
    quality: enumSchema(['excellent', 'good', 'poor', 'lost']),
    sinceMs: nonNegativeInteger,
    away: booleanSchema
  },
  { allowUnknown: false }
)
const cloudStageSchema = objectSchema(
  {
    layout: enumSchema(['solo', 'side-by-side', 'screen-people', 'spotlight']),
    onStage: arraySchema(boundedString, { maxLength: 8 }),
    spotlight: optionalSchema(boundedString),
    screen: optionalSchema(boundedString),
    // Plan 251: absent, or the two screens of the two-screens layout.
    screens: optionalSchema(arraySchema(boundedString, { maxLength: 2 })),
    hostShape: optionalSchema(enumSchema(['rounded', 'circle']))
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudStage>
const cloudRoomStatusSchema = objectSchema(
  {
    phase: enumSchema(['closed', 'opening', 'open', 'closing']),
    inviteUrl: optionalSchema(stringSchema({ minLength: 1, maxLength: 2048 })),
    inviteExpiresAt: optionalSchema(timestamp),
    doorOpen: booleanSchema,
    title: optionalSchema(stringSchema({ maxLength: 200 })),
    platforms: optionalSchema(arraySchema(stringSchema({ maxLength: 32 }), { maxLength: 16 })),
    requests: optionalSchema(arraySchema(cloudRoomRequestSchema, { maxLength: 64 })),
    guests: optionalSchema(arraySchema(cloudRoomGuestSchema, { maxLength: 64 })),
    declinedCount: nonNegativeInteger,
    participants: optionalSchema(arraySchema(cloudRoomParticipantSchema, { maxLength: 64 })),
    stage: cloudStageSchema,
    hostAway: booleanSchema,
    connected: booleanSchema,
    limits: optionalSchema(
      objectSchema(
        {
          guestsOnStage: nonNegativeInteger,
          roomSize: nonNegativeInteger,
          recordingRetentionDays: nonNegativeInteger
        },
        { allowUnknown: false }
      )
    ),
    client: enumSchema(['idle', 'connecting', 'connected', 'reconnecting', 'disconnected']),
    returnEnabled: booleanSchema,
    stageSet: booleanSchema,
    shown: optionalSchema(
      objectSchema(
        {
          onStage: arraySchema(boundedString, { maxLength: 8 }),
          screen: optionalSchema(boundedString),
          // Plan 251: both screens the page draws.
          screens: optionalSchema(arraySchema(boundedString, { maxLength: 2 })),
          // Plain bounded strings: a value a newer page adds never fails the
          // status; the renderer drops what it does not know (plan 249 S6).
          layout: optionalSchema(boundedString),
          stageKey: optionalSchema(boundedString),
          at: optionalSchema(boundedString),
          // Plan 253 S7: the backend bounds it the same (`APPLY_MS_MAX`).
          applyMs: optionalSchema(numberSchema({ integer: true, min: 0, max: 86_400_000 }))
        },
        { allowUnknown: false }
      )
    ),
    live: booleanSchema,
    liveSince: optionalSchema(timestamp),
    message: optionalText
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomStatus>
const cloudRecordingStatusSchema = objectSchema(
  {
    active: booleanSchema,
    since: optionalSchema(timestamp),
    seconds: nonNegativeInteger,
    bytes: nonNegativeInteger,
    // The node runner says "h", the managed web "horizontal" (wire contract).
    orientations: optionalSchema(arraySchema(stringSchema({ maxLength: 10 }), { maxLength: 4 })),
    problem: optionalSchema(stringSchema({ maxLength: 200 })),
    run: optionalSchema(cloudRecordingRunSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRecordingStatus>
const cloudRoomTokenAnswerSchema = objectSchema(
  {
    hostToken: stringSchema({ minLength: 1, maxLength: 8192 }),
    url: stringSchema({ minLength: 1, maxLength: 2048 }),
    identity: boundedString,
    showId: boundedString
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomTokenAnswer>

const okTrueSchema = objectSchema({ ok: literalSchema(true) }, { allowUnknown: false })
// Plan 243: the device on air, without its id (the backend computes `thisDevice`).
const CONTROLLER_ENABLES = ['sounds', 'system', 'html', 'camera', 'microphone', 'screen'] as const
const cloudControllerFactsSchema = objectSchema(
  {
    controllerEpoch: nonNegativeInteger,
    takenOverFrom: optionalSchema(enumSchema(['this-device', 'another-device'])),
    needsEnable: arraySchema(enumSchema([...CONTROLLER_ENABLES]), { maxLength: 6 }),
    restoredViews: nonNegativeInteger,
    cleared: arraySchema(stringSchema({ maxLength: 32 }), { maxLength: 8 }),
    lost: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
)

const cloudOnAirSchema = objectSchema(
  {
    name: optionalSchema(stringSchema({ minLength: 1, maxLength: 128 })),
    kind: enumSchema(['computer', 'phone', 'browser']),
    source: enumSchema(['feed', 'camera', 'host']),
    waiting: booleanSchema,
    thisDevice: booleanSchema,
    since: timestamp
  },
  { allowUnknown: false }
)

// Plan 249 S16: the server-owned live interval and the provider settlement
// facts. The backend has sent both since S16; without them here the strict
// schema refused every `cloud.status` and `cloud.state` of a show that had
// gone live, so a relaunched Studio never saw its room open (no rejoin, no
// room token). The settlement values stay open strings, as in the backend
// (`CloudProviderSettlement`): a runner one release ahead must not blank the
// whole status.
const cloudLiveIntervalSchema = objectSchema(
  {
    id: boundedString,
    requestedAt: timestamp,
    liveSince: optionalSchema(timestamp),
    endRequestedAt: optionalSchema(timestamp),
    endedAt: optionalSchema(timestamp)
  },
  { allowUnknown: false }
)
const cloudSettlementWord = stringSchema({ minLength: 1, maxLength: 64 })
const cloudProviderSettlementSchema = objectSchema(
  {
    destinationId: boundedString,
    provider: cloudSettlementWord,
    state: cloudSettlementWord,
    attempts: nonNegativeInteger,
    terminalReason: optionalSchema(stringSchema({ maxLength: 512 })),
    reason: optionalSchema(stringSchema({ maxLength: 512 })),
    order: optionalSchema(cloudSettlementWord),
    outputStopped: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
)

const cloudStatusSchema = objectSchema(
  {
    liveInterval: optionalSchema(cloudLiveIntervalSchema),
    providerLifecycle: optionalSchema(
      arraySchema(cloudProviderSettlementSchema, { maxLength: 32 })
    ),
    phase: enumSchema(['off', 'connecting', 'live', 'hold', 'resuming', 'ending', 'failed']),
    entitled: booleanSchema,
    plan: optionalSchema(enumSchema(['premium', 'max'])),
    settings: objectSchema(
      {
        enabled: booleanSchema,
        holdMaxSeconds: nonNegativeInteger,
        holdMaxChoices: arraySchema(nonNegativeInteger, { maxLength: 8 }),
        holdImageScreenId: optionalSchema(boundedString)
      },
      { allowUnknown: false }
    ),
    allowance: optionalSchema(cloudAllowanceSchema),
    show: optionalSchema(
      objectSchema(
        {
          id: boundedString,
          nodeId: stringSchema({ maxLength: 128 }),
          createdAt: optionalSchema(timestamp),
          expiresAt: optionalSchema(timestamp),
          resumable: booleanSchema,
          kind: optionalSchema(enumSchema(['solo', 'talk', 'test'])),
          // Plan 249 S17: what each cloud output really sends.
          outputProfile: optionalSchema(
            runtimeSchema('a managed output profile', (value, path) => {
              const profile = parseManagedOutputProfile(value)
              if (!profile) throw new RuntimeSchemaError(path, 'a managed output profile')
              return profile
            })
          )
        },
        { allowUnknown: false }
      )
    ),
    sessionId: optionalSchema(boundedString),
    connected: booleanSchema,
    hold: optionalSchema(
      objectSchema(
        {
          active: booleanSchema,
          since: optionalSchema(timestamp),
          reason: optionalSchema(stringSchema({ maxLength: 64 })),
          remainingSeconds: optionalSchema(nonNegativeInteger)
        },
        { allowUnknown: false }
      )
    ),
    feeds: optionalSchema(
      arraySchema(
        objectSchema(
          {
            orientation: stringSchema({ maxLength: 32 }),
            connected: booleanSchema,
            kbps: optionalSchema(nonNegativeInteger)
          },
          { allowUnknown: false }
        ),
        { maxLength: 4 }
      )
    ),
    legs: optionalSchema(arraySchema(streamTargetRuntimeSchema, { maxLength: 16 })),
    liveSeconds: optionalSchema(nonNegativeInteger),
    fallback: optionalSchema(
      objectSchema(
        {
          reason: enumSchema([
            'cloud-disabled',
            'cloud-full',
            'cloud-hours-used-up',
            'cloud-node-unreachable',
            'cloud-show-limit',
            'not-entitled',
            'cloud-quality',
            'cloud-unchecked',
            'cloud-guest-hours-used-up',
            'cloud-rooms-unavailable'
          ]),
          at: timestamp,
          sessionId: boundedString,
          message: optionalText
        },
        { allowUnknown: false }
      )
    ),
    endReason: optionalSchema(stringSchema({ maxLength: 128 })),
    message: optionalText,
    directFallbackAvailable: booleanSchema,
    test: optionalSchema(
      objectSchema(
        {
          phase: enumSchema(['creating', 'connecting', 'pushing', 'ending', 'done']),
          startedAt: timestamp,
          result: optionalSchema(
            objectSchema(
              {
                ok: booleanSchema,
                reason: optionalSchema(
                  enumSchema([
                    'cant-reach',
                    'off',
                    'full',
                    'not-entitled',
                    'no-hours',
                    'limit',
                    'show-live',
                    'certificate',
                    'no-feed',
                    'too-slow',
                    'failed'
                  ])
                ),
                message: optionalText,
                timeToLiveMs: optionalSchema(nonNegativeInteger),
                uploads: optionalSchema(
                  arraySchema(
                    objectSchema(
                      {
                        orientation: stringSchema({ maxLength: 32 }),
                        targetKbps: nonNegativeInteger,
                        measuredKbps: optionalSchema(nonNegativeInteger)
                      },
                      { allowUnknown: false }
                    ),
                    { maxLength: 4 }
                  )
                ),
                resetAt: optionalSchema(timestamp),
                // Plan 222 O5: where the test landed and how fast.
                nodeId: optionalSchema(stringSchema({ maxLength: 128 })),
                region: optionalSchema(stringSchema({ maxLength: 32 })),
                handshakeMs: optionalSchema(nonNegativeInteger)
              },
              { allowUnknown: false }
            )
          )
        },
        { allowUnknown: false }
      )
    ),
    restart: optionalSchema(
      objectSchema({ at: timestamp, destinationsResent: booleanSchema }, { allowUnknown: false })
    ),
    // Plan 222 U5: a show past the month's hours says how far (never cut, D18).
    allowancePast: optionalSchema(
      objectSchema({ seconds: nonNegativeInteger }, { allowUnknown: false })
    ),
    // Plan 223 C3: the runner's program block, every field optional.
    program: optionalSchema(cloudProgramSchema),
    // Plan 249 S26: each program output's health, layer by layer.
    outputHealth: optionalSchema(arraySchema(cloudOutputHealthSchema, { maxLength: 4 })),
    // Plan 222 U1: "Videorc Cloud is on" is due for this account (true or absent).
    announce: optionalSchema(booleanSchema),
    // Plan 224: the room and the cloud recording, on a talk show.
    room: optionalSchema(cloudRoomStatusSchema),
    recording: optionalSchema(cloudRecordingStatusSchema),
    // Plan 253 S7: the web's command times on a managed talk show.
    commandTimes: optionalSchema(
      objectSchema(
        { lastMs: nonNegativeInteger, slowestMs: nonNegativeInteger },
        { allowUnknown: false }
      )
    ),
    // Plan 243: who is on air, and why a stop of this computer was no end (D7).
    onAir: optionalSchema(cloudOnAirSchema),
    stoppedBy: optionalSchema(enumSchema(['hand-off', 'taken-over'])),
    // Plan 249 S24: this computer as the show's controller.
    controller: optionalSchema(cloudControllerFactsSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudStatus>

/** The cloud status, with the show End livestream ended beside its fields. */
const cloudLegsEndSchema = runtimeSchema<CloudLegsEnd>('a cloud status', (value, path) => {
  if (typeof value !== 'object' || value === null) return cloudStatusSchema.parse(value, path)
  const { endedShowId, ...status } = value as Record<string, unknown>
  const ended = optionalSchema(boundedString).parse(endedShowId, `${path}.endedShowId`)
  return {
    ...cloudStatusSchema.parse(status, path),
    ...(ended === undefined ? {} : { endedShowId: ended })
  }
})

const cloudSettingsPatchSchema = objectSchema(
  {
    enabled: optionalSchema(booleanSchema),
    holdMaxSeconds: optionalSchema(nonNegativeInteger),
    holdImageScreenId: optionalSchema(nullableSchema(boundedString))
  },
  { allowUnknown: false }
)

const cloudTestParamsSchema = objectSchema(
  {
    outputs: arraySchema(
      objectSchema(
        {
          orientation: enumSchema(['horizontal', 'vertical']),
          width: nonNegativeInteger,
          height: nonNegativeInteger,
          fps: nonNegativeInteger,
          videoKbps: nonNegativeInteger
        },
        { allowUnknown: false }
      ),
      { maxLength: 2 }
    ),
    ffmpegPath: optionalSchema(boundedString)
  },
  { allowUnknown: false }
)

const cloudTestOutputSchema = objectSchema(
  {
    orientation: enumSchema(['horizontal', 'vertical']),
    width: nonNegativeInteger,
    height: nonNegativeInteger,
    fps: nonNegativeInteger,
    videoKbps: nonNegativeInteger
  },
  { allowUnknown: false }
)
const cloudRoomOpenParamsSchema = objectSchema(
  {
    outputs: arraySchema(cloudTestOutputSchema, { maxLength: 2 }),
    title: optionalSchema(stringSchema({ maxLength: 80 })),
    platforms: optionalSchema(arraySchema(stringSchema({ maxLength: 32 }), { maxLength: 16 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomOpenParams>
const cloudGuestDecideParamsSchema = objectSchema(
  { requestId: boundedString, decision: enumSchema(['let-in', 'decline']) },
  { allowUnknown: false }
) as RuntimeSchema<CloudGuestDecideParams>
const cloudGuestActParamsSchema = objectSchema(
  {
    guestId: boundedString,
    action: enumSchema([
      'mute',
      'unmute',
      'remove',
      'ban',
      'rename',
      'allow-screen-share',
      'disallow-screen-share'
    ]),
    name: optionalSchema(stringSchema({ minLength: 1, maxLength: 32 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudGuestActParams>
const cloudRoomClientReportParamsSchema = objectSchema(
  {
    state: enumSchema(['idle', 'connecting', 'connected', 'reconnecting', 'disconnected']),
    detail: optionalSchema(stringSchema({ maxLength: 200 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomClientReportParams>
const cloudTalkGoLiveParamsSchema = objectSchema(
  { streaming: boundedBackendParamValueSchema },
  { allowUnknown: false }
) as RuntimeSchema<CloudTalkGoLiveParams>
const cloudOpenFlagSchema = objectSchema({ open: booleanSchema }, { allowUnknown: false })
// Plan 234 T3: the overlay hand-off. Small by contract: the bytes are never
// in the event (`imageId` names them on the backend's HTTP server).
const cloudOverlaySlotSchema = enumSchema(['card', 'takeover', 'hold'])
const cloudOverlayOrientationSchema = enumSchema(['h', 'v'])
// Plan 260 S1.8b: the presentation topics' delivery, from the backend's room
// host. At most a few program pages observe one view.
const roomPresentationStatusSchema = objectSchema(
  {
    enabled: booleanSchema,
    state: enumSchema(['off', 'preview', 'waiting', 'applied', 'failed']),
    reason: nullableSchema(stringSchema({ maxLength: 512 })),
    revision: numberSchema({ integer: true, min: 0 }),
    observed: recordSchema(
      objectSchema(
        {
          revision: numberSchema({ integer: true, min: 0 }),
          output: enumSchema(['stream', 'recording']),
          orientation: enumSchema(['h', 'v'])
        },
        { allowUnknown: false }
      ),
      { maxKeys: 32 }
    ),
    guests: optionalSchema(
      objectSchema(
        {
          enabled: booleanSchema,
          capable: numberSchema({ integer: true, min: 0 }),
          applied: numberSchema({ integer: true, min: 0 })
        },
        { allowUnknown: false }
      )
    ),
    background: optionalSchema(
      objectSchema(
        {
          wanted: objectSchema(
            { h: stringSchema({ maxLength: 16 }), v: stringSchema({ maxLength: 16 }) },
            { allowUnknown: false }
          ),
          drawn: recordSchema(boundedJsonValueSchema({ maxDepth: 3, maxNodes: 16 }), {
            maxKeys: 32
          }),
          unsupported: numberSchema({ integer: true, min: 0 })
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
)
const cloudRoomPresentationSetParamsSchema = objectSchema(
  { graphics: optionalSchema(booleanSchema), avatar: optionalSchema(booleanSchema) },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomPresentationSetParams>
const cloudRoomPresentationSetResultSchema = objectSchema(
  { held: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<{ held: boolean }>
// Plan 260 S1.8b: the avatar and scene content the Studio builds, for the
// backend's room to deliver. The content is bounded JSON here; the program
// pages parse every snapshot they are sent. A scene's pictures are a few,
// of at most 4 MB each.
const roomContentSchema = boundedJsonValueSchema({
  maxDepth: 12,
  maxNodes: 20_000,
  maxStringLength: 6_000_000,
  maxTotalStringLength: 24_000_000
})
const cloudRoomAvatarSetParamsSchema = objectSchema(
  {
    content: roomContentSchema,
    guests: optionalSchema(booleanSchema)
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomAvatarSetParams>
// Plan 260 S1.8c: the room microphone bridge's settings (its own bounds).
const cloudRoomMicrophoneSetParamsSchema = objectSchema(
  {
    microphone: nullableSchema(
      objectSchema(
        {
          deviceId: stringSchema({ minLength: 1, maxLength: 512 }),
          gainDb: numberSchema({ min: -24, max: 24 }),
          muted: booleanSchema,
          noise: enumSchema(['off', 'rnnoise']),
          offsetMs: numberSchema({ integer: true, min: 0, max: 1000 })
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomMediaSetParams>
// Plan 260 S1.8c c5: whether the backend's room may publish the HTML sheet.
const cloudRoomHtmlSetParamsSchema = objectSchema(
  { enabled: booleanSchema },
  { allowUnknown: false }
) as RuntimeSchema<{ enabled: boolean }>
// Plan 260 S1.8c c4d: room sounds and the room's system audio.
const cloudRoomAuxSetParamsSchema = objectSchema(
  {
    sounds: booleanSchema,
    system: objectSchema(
      {
        enabled: booleanSchema,
        gainDb: numberSchema({ min: -24, max: 12 }),
        muted: booleanSchema
      },
      { allowUnknown: false }
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomAuxSetParams>
// Plan 260 S1.8c c4c: what the program page plays of the host's speech and
// auxiliary audio (`ProgramAudioSettings`), for the backend's room to route.
const programGain = numberSchema({ min: 0, max: 1 })
const cloudRoomRoutingSetParamsSchema = objectSchema(
  {
    speechGain: programGain,
    auxiliaryGain: programGain,
    speechMuted: booleanSchema,
    auxiliaryMuted: booleanSchema
  },
  { allowUnknown: false }
) as RuntimeSchema<ProgramAudioSettings>
// Plan 260 S1.8c: the screen the room shares, by its native source id.
const cloudRoomScreenSetParamsSchema = objectSchema(
  {
    screen: nullableSchema(
      objectSchema(
        {
          // The backend refuses an id that names no screen or window.
          sourceId: stringSchema({ minLength: 1, maxLength: 512 })
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomMediaSetParams>
// Plan 260 S1.8c: the camera the Studio has on (its effects are the scene
// layout's, already the backend's).
const cloudRoomCameraSetParamsSchema = objectSchema(
  {
    camera: nullableSchema(
      objectSchema(
        { deviceId: stringSchema({ minLength: 1, maxLength: 512 }) },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomMediaSetParams>
// One motion message, at most 16 KiB on the wire (AVATAR_MOTION_MAX_BYTES).
const cloudRoomAvatarMotionParamsSchema = objectSchema(
  {
    message: boundedJsonValueSchema({
      maxDepth: 8,
      maxNodes: 2_000,
      maxStringLength: 4_096,
      maxTotalStringLength: 16_384
    })
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomAvatarMotionParams>
const cloudRoomAvatarMotionResultSchema = objectSchema(
  {
    held: booleanSchema,
    targets: arraySchema(stringSchema({ maxLength: 160 }), { maxLength: 32 })
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomAvatarMotionResult>
const cloudSceneAssetSchema = objectSchema(
  {
    hash: stringSchema({ minLength: 64, maxLength: 64 }),
    mime: enumSchema(['image/png', 'image/jpeg', 'image/webp']),
    width: numberSchema({ integer: true, min: 1, max: 8192 }),
    height: numberSchema({ integer: true, min: 1, max: 8192 }),
    base64: stringSchema({ minLength: 4, maxLength: 5_600_000 })
  },
  { allowUnknown: false }
)
const cloudRoomSceneCommitParamsSchema = objectSchema(
  {
    content: roomContentSchema,
    assets: arraySchema(cloudSceneAssetSchema, { maxLength: 4 })
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomSceneCommitParams>
const cloudRoomPresentationEventSchema = objectSchema(
  {
    showId: boundedString,
    graphics: optionalSchema(roomPresentationStatusSchema),
    avatar: optionalSchema(roomPresentationStatusSchema),
    scene: optionalSchema(roomPresentationStatusSchema),
    media: optionalSchema(
      objectSchema(
        {
          camera: booleanSchema,
          microphone: booleanSchema,
          screen: optionalSchema(
            objectSchema(
              {
                sourceId: stringSchema({ minLength: 1, maxLength: 512 }),
                epoch: stringSchema({ minLength: 1, maxLength: 64 }),
                generation: nonNegativeInteger,
                hidden: booleanSchema,
                published: booleanSchema,
                sourceBlockedAt: nullableSchema(nonNegativeInteger),
                status: enumSchema(['visible', 'hiding', 'observed', 'unconfirmed', 'paused']),
                observations: recordSchema(nonNegativeInteger, { maxKeys: 256 }),
                reason: optionalSchema(stringSchema({ maxLength: 512 }))
              },
              { allowUnknown: false }
            )
          ),
          people: optionalSchema(
            arraySchema(
              objectSchema(
                {
                  identity: stringSchema({ minLength: 1, maxLength: 256 }),
                  name: stringSchema({ maxLength: 256 }),
                  camera: booleanSchema,
                  screen: booleanSchema,
                  audio: booleanSchema,
                  micMuted: booleanSchema,
                  cameraOff: booleanSchema,
                  speaking: booleanSchema,
                  quality: enumSchema(['excellent', 'good', 'poor', 'lost'])
                },
                { allowUnknown: false }
              ),
              { maxLength: 64 }
            )
          ),
          monitor: optionalSchema(
            objectSchema({ video: booleanSchema, audio: booleanSchema }, { allowUnknown: false })
          ),
          aux: optionalSchema(
            objectSchema(
              {
                enabled: booleanSchema,
                state: enumSchema(['off', 'blocked', 'queued', 'published']),
                reason: nullableSchema(stringSchema({ maxLength: 512 })),
                trackSid: nullableSchema(stringSchema({ minLength: 1, maxLength: 128 })),
                observed: recordSchema(nonNegativeInteger, { maxKeys: 256 }),
                systemState: enumSchema(['off', 'opening', 'capturing', 'blocked']),
                systemReason: nullableSchema(stringSchema({ maxLength: 512 })),
                systemDisarmed: optionalSchema(booleanSchema)
              },
              { allowUnknown: false }
            )
          )
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRoomPresentationEvent>
const cloudRoomOverlayEventSchema = unionSchema([
  objectSchema(
    {
      op: literalSchema('set'),
      showId: stringSchema({ minLength: 1, maxLength: 64 }),
      slot: cloudOverlaySlotSchema,
      orientation: cloudOverlayOrientationSchema,
      rect: objectSchema(
        {
          x: numberSchema({ min: 0, max: 1.0001 }),
          y: numberSchema({ min: 0, max: 1.0001 }),
          w: numberSchema({ min: 0, max: 1.0001 }),
          h: numberSchema({ min: 0, max: 1.0001 })
        },
        { allowUnknown: false }
      ),
      ttlSeconds: optionalSchema(numberSchema({ integer: true, min: 1, max: 86_400 })),
      mimeType: enumSchema(['image/png', 'image/jpeg', 'image/webp']),
      imageId: stringSchema({ minLength: 1, maxLength: 64 })
    },
    { allowUnknown: false }
  ),
  objectSchema(
    {
      op: literalSchema('clear'),
      showId: stringSchema({ minLength: 1, maxLength: 64 }),
      slot: cloudOverlaySlotSchema,
      orientation: cloudOverlayOrientationSchema
    },
    { allowUnknown: false }
  )
]) as RuntimeSchema<CloudRoomOverlayEvent>
// Plan 234 T3: cloud recordings. No URL is part of either shape.
const cloudRecordingItemSchema = objectSchema(
  {
    associationKnown: optionalSchema(booleanSchema),
    takeId: optionalSchema(stringSchema({ maxLength: 128 })),
    liveIntervalIds: optionalSchema(
      arraySchema(stringSchema({ minLength: 1, maxLength: 128 }), { maxLength: 2000 })
    ),
    availability: optionalSchema(stringSchema({ maxLength: 32 })),
    localSessionId: optionalSchema(stringSchema({ maxLength: 256 })),
    id: stringSchema({ minLength: 1, maxLength: 128 }),
    showId: stringSchema({ maxLength: 64 }),
    orientation: stringSchema({ maxLength: 16 }),
    startedAt: stringSchema({ maxLength: 64 }),
    expiresAt: stringSchema({ maxLength: 64 }),
    seconds: numberSchema({ min: 0 }),
    bytes: numberSchema({ min: 0 }),
    format: optionalSchema(stringSchema({ maxLength: 32 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRecordingItem>
const cloudArchiveViewSchema = objectSchema(
  {
    id: boundedString,
    showId: boundedString,
    state: enumSchema([
      'waiting',
      'copying',
      'finalizing',
      'interrupted',
      'partial',
      'corrupt',
      'cancelled',
      'complete'
    ]),
    reason: boundedString,
    bytes: nonNegativeInteger,
    segments: nonNegativeInteger,
    localSessionId: nullableSchema(boundedString)
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudArchiveView>
const cloudArchiveStartSchema = objectSchema(
  {
    consent: literalSchema(true),
    showId: boundedString,
    orientation: enumSchema(['h', 'v']),
    outputDirectoryCapability: optionalSchema(boundedString),
    outputDirectory: optionalSchema(boundedPath),
    ffmpegPath: optionalSchema(boundedPath)
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudArchiveStart>
const cloudArchiveIdSchema = objectSchema({ id: boundedString }, { allowUnknown: false })
const cloudRecordingsListSchema = objectSchema(
  { recordings: arraySchema(cloudRecordingItemSchema, { maxLength: 2000 }) },
  { allowUnknown: false }
) as RuntimeSchema<CloudRecordingsList>
const cloudRecordingDownloadParamsSchema = objectSchema(
  {
    id: stringSchema({ minLength: 1, maxLength: 128 }),
    outputDirectoryCapability: optionalSchema(boundedString),
    outputDirectory: optionalSchema(boundedPath),
    ffmpegPath: optionalSchema(boundedPath)
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRecordingDownloadParams>
const cloudRecordingDownloadSchema = objectSchema(
  { jobId: stringSchema({ minLength: 1, maxLength: 128 }) },
  { allowUnknown: false }
) as RuntimeSchema<CloudRecordingDownload>

const cloudRecordingDownloadEventSchema = objectSchema(
  {
    localSessionId: optionalSchema(stringSchema({ maxLength: 256 })),
    jobId: stringSchema({ minLength: 1, maxLength: 128 }),
    recordingId: stringSchema({ minLength: 1, maxLength: 128 }),
    state: enumSchema(['running', 'done', 'failed', 'cancelled']),
    doneSegments: optionalSchema(nonNegativeInteger),
    totalSegments: optionalSchema(nonNegativeInteger),
    path: optionalSchema(boundedPath),
    error: optionalSchema(stringSchema({ maxLength: 4096 }))
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudRecordingDownloadEvent>

// Plan 249 S22: separate files (ISO). docs/cloud/249-s22-contract.md §5. The
// manifest is bounded JSON here (the backend re-validates it, and the renderer
// parses it with `parseIsoManifest` where it is read), so the strict parser
// stays out of the eager bundle. Everything else is closed.
const cloudIsoShowParamsSchema = objectSchema(
  { showId: stringSchema({ minLength: 1, maxLength: 64 }) },
  { allowUnknown: false }
)
const cloudIsoAvailabilitySchema = objectSchema(
  {
    enabled: booleanSchema,
    productionQualified: booleanSchema,
    provider: optionalSchema(
      objectSchema(
        {
          adapter: stringSchema({ maxLength: 128 }),
          sdkSupport: stringSchema({ maxLength: 128 }),
          facts: recordSchema(
            unionSchema([
              stringSchema({ maxLength: 512 }),
              numberSchema({ min: 0 }),
              booleanSchema
            ]),
            { maxKeys: 32 }
          )
        },
        { allowUnknown: false }
      )
    ),
    unmet: optionalSchema(recordSchema(stringSchema({ maxLength: 128 }), { maxKeys: 32 }))
  },
  { allowUnknown: false }
)
const cloudIsoAnswerSchema = objectSchema(
  {
    availability: cloudIsoAvailabilitySchema,
    iso: nullableSchema(
      objectSchema(
        {
          request: nullableSchema(
            objectSchema(
              {
                atMs: positiveSafeInteger,
                consentVersion: literalSchema('iso-consent-v1'),
                maxActiveEntries: positiveSafeInteger,
                maxMinutes: positiveSafeInteger,
                costCeilingMicros: nonNegativeInteger,
                retentionDays: positiveSafeInteger
              },
              { allowUnknown: false }
            )
          ),
          lastRefusal: nullableSchema(
            objectSchema(
              {
                reason: stringSchema({ minLength: 1, maxLength: 40 }),
                atMs: positiveSafeInteger,
                takeId: nullableSchema(stringSchema({ minLength: 1, maxLength: 32 }))
              },
              { allowUnknown: false }
            )
          ),
          guestConsent: arraySchema(
            objectSchema(
              {
                identity: stringSchema({ minLength: 1, maxLength: 160 }),
                atMs: positiveSafeInteger
              },
              { allowUnknown: false }
            ),
            { maxLength: 16 }
          ),
          takes: arraySchema(
            objectSchema(
              {
                manifest: boundedJsonValueSchema({
                  maxDepth: 8,
                  maxNodes: 4_000,
                  maxStringLength: 1_024
                }),
                programRecordingId: stringSchema({ minLength: 1, maxLength: 128 })
              },
              { allowUnknown: false }
            ),
            { maxLength: 8 }
          )
        },
        { allowUnknown: false }
      )
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudIsoAnswer>
const cloudIsoEnableParamsSchema = objectSchema(
  {
    showId: stringSchema({ minLength: 1, maxLength: 64 }),
    consent: literalSchema(true),
    // The web's ISO_LIMITS: 12 files at once, 180 minutes, a $5 ceiling.
    maxActiveEntries: numberSchema({ integer: true, min: 1, max: 12 }),
    maxMinutes: numberSchema({ integer: true, min: 1, max: 180 }),
    costCeilingMicros: numberSchema({ integer: true, min: 0, max: 5_000_000 })
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudIsoEnableParams>
const cloudIsoImportParamsSchema = objectSchema(
  {
    showId: stringSchema({ minLength: 1, maxLength: 64 }),
    takeId: stringSchema({ minLength: 1, maxLength: 64 }),
    outputDirectoryCapability: optionalSchema(boundedString),
    outputDirectory: optionalSchema(boundedPath),
    ffmpegPath: optionalSchema(boundedPath)
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudIsoImportParams>
const cloudIsoImportStateSchema = enumSchema([
  'pending',
  'downloading',
  'complete',
  'failed',
  'expired'
])
const cloudIsoEntryIdSchema = stringSchema({ minLength: 1, maxLength: 256 })
const cloudIsoImportJournalSchema = objectSchema(
  {
    showId: stringSchema({ minLength: 1, maxLength: 64 }),
    takeId: stringSchema({ minLength: 1, maxLength: 64 }),
    programRecordingId: stringSchema({ minLength: 1, maxLength: 128 }),
    records: arraySchema(
      objectSchema(
        {
          entryId: cloudIsoEntryIdSchema,
          objectKey: stringSchema({ minLength: 1, maxLength: 512 }),
          expectedBytes: nullableSchema(nonNegativeInteger),
          state: cloudIsoImportStateSchema,
          attempts: nonNegativeInteger,
          localFileName: stringSchema({ minLength: 1, maxLength: 1_024 }),
          bytes: nullableSchema(nonNegativeInteger),
          error: nullableSchema(stringSchema({ maxLength: 4_096 }))
        },
        { allowUnknown: false }
      ),
      { maxLength: 48 }
    )
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudIsoImportJournal>
const cloudIsoImportEventSchema = objectSchema(
  {
    jobId: stringSchema({ minLength: 1, maxLength: 128 }),
    showId: stringSchema({ minLength: 1, maxLength: 64 }),
    takeId: stringSchema({ minLength: 1, maxLength: 64 }),
    entryId: nullableSchema(cloudIsoEntryIdSchema),
    state: cloudIsoImportStateSchema,
    // A Rust `Option` may arrive as null or be skipped: both are read.
    bytes: optionalSchema(nullableSchema(nonNegativeInteger)),
    error: optionalSchema(nullableSchema(stringSchema({ maxLength: 4_096 }))),
    localSessionId: optionalSchema(nullableSchema(stringSchema({ maxLength: 256 })))
  },
  { allowUnknown: false }
) as RuntimeSchema<CloudIsoImportEvent>

const runtimeContracts = {
  'session.sources.get': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: sessionSourcesSchema
  },
  'session.source.switch': {
    params: objectSchema(
      {
        sessionId: boundedString,
        requestId: boundedString,
        expectedSourceRevision: nonNegativeInteger,
        kind: sessionSourceKindSchema,
        deviceId: nullableSchema(boundedString),
        protectedOverlayWindowIds: optionalSchema(
          arraySchema(nonNegativeInteger, { maxLength: 128 })
        ),
        camera: optionalSchema(
          objectSchema(
            { background: optionalSchema(cameraBackgroundSchema) },
            { allowUnknown: false }
          )
        )
      },
      { allowUnknown: false }
    ),
    result: sessionSourcesSchema
  },
  'scheduledStreams.resolveTime': {
    params: objectSchema(
      {
        localStart: boundedString,
        timeZone: boundedString,
        offsetChoice: optionalSchema(nullableSchema(enumSchema(['earlier', 'later']))),
        plannedEndLocal: optionalSchema(nullableSchema(boundedString))
      },
      { allowUnknown: false }
    ),
    result: objectSchema(
      {
        startUtc: nullableSchema(timestamp),
        startOffsetMinutes: nullableSchema(utcOffsetMinutes),
        repeatedHourOffsets: nullableSchema(tupleSchema([utcOffsetMinutes, utcOffsetMinutes])),
        plannedEndUtc: nullableSchema(timestamp),
        plannedEndOffsetMinutes: nullableSchema(utcOffsetMinutes)
      },
      { allowUnknown: false }
    )
  },
  'scheduledStreams.zoneOffsets': {
    params: objectSchema(
      {
        timeZones: arraySchema(boundedString, { maxLength: 1_000 }),
        atUtc: optionalSchema(timestamp)
      },
      { allowUnknown: false }
    ),
    result: objectSchema(
      { offsets: recordSchema(utcOffsetMinutes, { maxKeys: 1_000 }) },
      { allowUnknown: false }
    )
  },
  'time.localOffsets': {
    params: objectSchema(
      {
        timeZone: boundedString,
        fromUtc: optionalSchema(timestamp),
        untilUtc: optionalSchema(timestamp)
      },
      { allowUnknown: false }
    ),
    result: objectSchema(
      {
        timeZone: boundedString,
        fromMs: numberSchema({ integer: true }),
        untilMs: numberSchema({ integer: true }),
        spans: arraySchema(
          objectSchema(
            { fromMs: numberSchema({ integer: true }), offsetMinutes: utcOffsetMinutes },
            { allowUnknown: false }
          ),
          { maxLength: 256 }
        )
      },
      { allowUnknown: false }
    )
  },
  'scheduledStreams.candidates': {
    params: objectSchema({ eventId: boundedString }, { allowUnknown: false }),
    result: arraySchema(
      objectSchema(
        {
          candidateKind: enumSchema(['broadcast', 'ingest']),
          id: boundedString,
          snippet: objectSchema(
            { title: boundedString, scheduledStartTime: nullableSchema(boundedString) },
            { allowUnknown: false }
          ),
          profile: objectSchema(
            { resolution: nullableSchema(boundedString), frameRate: nullableSchema(boundedString) },
            { allowUnknown: false }
          )
        },
        { allowUnknown: false }
      ),
      { maxLength: 1000 }
    )
  },

  'scheduledStreams.saveDraft': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.schedule': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.update': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.cancel': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.refresh': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.duplicate': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.recover': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.prepareForGoLive': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.releasePreparation': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.activate': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.complete': {
    params: scheduledMutationSchema,
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.list': {
    params: objectSchema({}, { allowUnknown: false }),
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.get': {
    params: objectSchema({ eventId: boundedString }, { allowUnknown: false }),
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.operation': {
    params: objectSchema({ operationId: boundedString }, { allowUnknown: false }),
    result: boundedBackendPayloadSchema
  },
  'scheduledStreams.capabilities': {
    params: objectSchema({}, { allowUnknown: false }),
    result: boundedBackendPayloadSchema
  },

  'health.ping': { params: undefinedOrFfmpegPathSchema, result: backendHealthSchema },
  'entitlements.get': { params: undefinedSchema, result: entitlementsSchema },
  'entitlements.refresh': { params: undefinedSchema, result: entitlementsSchema },
  'account.get': { params: undefinedSchema, result: accountSchema },
  'account.refresh': { params: undefinedSchema, result: accountSchema },
  'account.complete_sign_in': {
    params: objectSchema(
      {
        code: stringSchema({ minLength: 16, maxLength: 16_384 }),
        state: stringSchema({ minLength: 16, maxLength: 512 }),
        verifier: stringSchema({ minLength: 43, maxLength: 128 }),
        intentGeneration: numberSchema({ integer: true, min: 1, max: Number.MAX_SAFE_INTEGER })
      },
      { allowUnknown: false }
    ),
    result: accountSchema
  },
  'account.sign_out': { params: undefinedSchema, result: accountSchema },
  'platformAccounts.oauth.complete': {
    params: oauthCompleteParamsSchema,
    result: oauthCallbackResultSchema
  },
  'sources.resolve_app_window': {
    params: objectSchema(
      {
        bundleId: stringSchema({ minLength: 1, maxLength: 16_384 }),
        preferWindowId: optionalText,
        minWidth: optionalSchema(numberSchema({ integer: true, min: 0, max: 65_536 })),
        minHeight: optionalSchema(numberSchema({ integer: true, min: 0, max: 65_536 }))
      },
      { allowUnknown: false }
    ),
    result: unionSchema([
      objectSchema(
        {
          ok: literalSchema(true),
          windowId: boundedString,
          title: stringSchema({ maxLength: 16_384 }),
          width: nonNegativeInteger,
          height: nonNegativeInteger
        },
        { allowUnknown: false }
      ),
      objectSchema(
        { ok: literalSchema(false), reason: enumSchema(['not-running', 'no-window', 'minimized']) },
        { allowUnknown: false }
      )
    ])
  },
  'sources.app_previews': {
    params: optionalSchema(
      objectSchema(
        { maxWidth: optionalSchema(numberSchema({ integer: true, min: 32, max: 1_920 })) },
        { allowUnknown: false }
      )
    ),
    result: objectSchema(
      {
        apps: arraySchema(
          objectSchema(
            {
              bundleId: boundedString,
              name: boundedString,
              pid: numberSchema({ integer: true, min: 0, max: 2_147_483_647 }),
              windowCount: nonNegativeInteger,
              frontWindowId: optionalSchema(boundedString),
              frontWindowTitle: optionalText,
              picture: optionalSchema(appPreviewPictureSchema),
              width: optionalSchema(nonNegativeInteger),
              height: optionalSchema(nonNegativeInteger)
            },
            { allowUnknown: false }
          ),
          { maxLength: 512 }
        )
      },
      { allowUnknown: false }
    )
  },
  'sources.scene_pictures': {
    params: objectSchema(
      {
        targets: arraySchema(scenePictureTargetSchema, { maxLength: 512 }),
        maxWidth: optionalSchema(numberSchema({ integer: true, min: 32, max: 1_920 }))
      },
      { allowUnknown: false }
    ),
    result: objectSchema(
      {
        pictures: arraySchema(
          unionSchema([
            objectSchema(
              { target: scenePictureTargetSchema, jpegBase64: scenePictureJpegSchema },
              { allowUnknown: false }
            ),
            objectSchema(
              {
                target: scenePictureTargetSchema,
                unavailable: enumSchema([
                  'hidden',
                  'unsupported',
                  'source-unavailable',
                  'screenshot-unavailable'
                ])
              },
              { allowUnknown: false }
            )
          ]),
          { maxLength: 512 }
        ),
        elapsedMs: numberSchema({ min: 0 }),
        hidden: optionalSchema(literalSchema(true)),
        unsupported: optionalSchema(literalSchema(true))
      },
      { allowUnknown: false }
    )
  },
  'devices.list': { params: undefinedOrFfmpegPathSchema, result: deviceListSchema },
  'recording.status': { params: undefinedSchema, result: recordingStatusSchema },
  'stream.output.topology.probe': {
    params: streamOutputTopologyProbeParamsSchema,
    result: streamOutputTopologyProbeResultSchema
  },
  'performance.check.get': { params: undefinedSchema, result: performanceCheckStateSchema },
  'performance.check.run': {
    params: performanceCheckRunParamsSchema,
    result: performanceCheckStateSchema
  },
  'performance.check.cancel': { params: undefinedSchema, result: performanceCheckStateSchema },
  'encoder.preference.get': { params: undefinedSchema, result: encoderPreferenceStateSchema },
  'encoder.preference.set': {
    params: encoderPreferenceSetParamsSchema,
    result: encoderPreferenceStateSchema
  },
  'diagnostics.metricsJournal.get': {
    params: undefinedSchema,
    result: metricsJournalStateSchema
  },
  'diagnostics.metricsJournal.set': {
    params: metricsJournalSetParamsSchema,
    result: metricsJournalStateSchema
  },
  'usageStats.get': { params: undefinedSchema, result: usageStatsStateSchema },
  'usageStats.set': { params: usageStatsSetParamsSchema, result: usageStatsStateSchema },
  'streamReport.email.get': { params: undefinedSchema, result: streamReportEmailStateSchema },
  'streamReport.email.set': {
    params: streamReportEmailSetParamsSchema,
    result: streamReportEmailStateSchema
  },
  'streamReport.history.set': {
    params: streamReportEmailSetParamsSchema,
    result: streamReportEmailStateSchema
  },
  'streamReport.email.sendLast': {
    params: undefinedSchema,
    result: streamReportSendResultSchema
  },
  'diagnostics.linuxDesktop': { params: undefinedSchema, result: linuxDesktopCheckSchema },
  'graphicsCard.tryAgain': {
    params: undefinedSchema,
    result: objectSchema({ works: booleanSchema }, { allowUnknown: false })
  },
  'discord.announce.get': { params: undefinedSchema, result: discordAnnounceSnapshotSchema },
  'discord.announce.update': {
    params: discordAnnounceUpdateParamsSchema,
    result: discordAnnounceSnapshotSchema
  },
  'discord.webhook.save': {
    params: discordWebhookSaveParamsSchema,
    result: discordAnnounceSnapshotSchema
  },
  'discord.webhook.remove': {
    params: discordWebhookRemoveParamsSchema,
    result: discordAnnounceSnapshotSchema
  },
  'discord.webhook.sendTest': {
    params: discordTestParamsSchema,
    result: discordTestResultSchema
  },
  'discord.links.preview': {
    params: discordTargetsParamsSchema,
    result: discordLinksPreviewSchema
  },
  'stream.targets.snapshot': {
    params: undefinedSchema,
    result: streamTargetsSnapshotSchema
  },
  'session.start': { params: sessionStartParamsSchema, result: recordingStatusSchema },
  'session.stop': { params: sessionStopParamsSchema, result: recordingStatusSchema },
  'scene.get': { params: undefinedSchema, result: sceneSchema },
  'scene.load_from_capture_config': {
    params: sceneConfigSchema,
    result: sceneCommitStatusSchema
  },
  'cloud.scene.resolve': { params: sceneConfigSchema, result: sceneSchema },
  'scene.layout.apply_preview': {
    params: layoutTransactionParamsSchema,
    result: layoutTransactionResultSchema
  },
  'scene.layout.apply_live': {
    params: liveLayoutTransactionParamsSchema,
    result: layoutTransactionResultSchema
  },
  'compositor.status': { params: undefinedSchema, result: compositorStatusSchema },
  'scene.editor.draft.set': {
    params: sceneEditorDraftParamsSchema,
    result: sceneEditorDraftAckSchema
  },
  'scene.editor.draft.clear': { params: undefinedSchema, result: sceneEditorDraftAckSchema },
  'preview.live.status': { params: undefinedSchema, result: previewLiveStatusSchema },
  'preview.surface.status': { params: undefinedSchema, result: previewSurfaceStatusSchema },
  'preview.camera.status': { params: undefinedSchema, result: previewCameraStatusSchema },
  'preview.screen.status': { params: undefinedSchema, result: previewScreenStatusSchema },
  'capture.recovery.status': { params: undefinedSchema, result: captureRecoveryStatusSchema },
  'capture.recovery.retry': { params: undefinedSchema, result: captureRecoveryStatusSchema },
  'diagnostics.stats': { params: undefinedSchema, result: diagnosticStatsSchema },
  'sessions.list': {
    params: sessionListParamsSchema,
    result: objectSchema(
      {
        items: arraySchema(sessionSummarySchema, { maxLength: 200 }),
        nextCursor: nextCursorSchema
      },
      { allowUnknown: false }
    )
  },
  'sessions.healthEvents.list': {
    params: sessionDetailListParamsSchema,
    result: objectSchema(
      {
        events: arraySchema(healthEventSchema, { maxLength: 120 }),
        nextCursor: nextCursorSchema
      },
      { allowUnknown: false }
    )
  },
  'sessions.logs.list': {
    params: sessionDetailListParamsSchema,
    result: objectSchema(
      {
        entries: arraySchema(sessionLogEntrySchema, { maxLength: 120 }),
        nextCursor: nextCursorSchema
      },
      { allowUnknown: false }
    )
  },
  'sessions.aiArtifacts.list': {
    params: sessionDetailListParamsSchema,
    result: objectSchema(
      {
        artifacts: arraySchema(aiArtifactSchema, { maxLength: 120 }),
        nextCursor: nextCursorSchema
      },
      { allowUnknown: false }
    )
  },
  'sessions.storage': {
    params: undefinedSchema,
    result: objectSchema(
      {
        count: numberSchema({ integer: true, min: 0 }),
        totalBytes: numberSchema({ integer: true, min: 0 })
      },
      { allowUnknown: false }
    )
  },
  'sessions.comments.totals': {
    params: objectSchema({ sessionId: sessionChatIdentifierSchema }, { allowUnknown: false }),
    result: nullableSchema(sessionChatTotalsSchema)
  },
  'sessions.comments.history': {
    params: objectSchema({ sessionId: sessionChatIdentifierSchema }, { allowUnknown: false }),
    result: objectSchema(
      {
        sessionId: sessionChatIdentifierSchema,
        messages: arraySchema(boundedBackendPayloadSchema, { maxLength: 2000 }),
        latestSendOperation: optionalSchema(boundedBackendPayloadSchema),
        viewers: arraySchema(viewerSampleSchema, { maxLength: 1440 }),
        audience: nullableSchema(audienceSnapshotSchema),
        chatTotals: nullableSchema(sessionChatTotalsSchema)
      },
      { allowUnknown: false }
    )
  },
  'chatImages.cache': {
    params: objectSchema(
      {
        url: stringSchema({ minLength: 1, maxLength: 2048 }),
        kind: optionalSchema(enumSchema(['avatar', 'gif'] as const))
      },
      { allowUnknown: false }
    ),
    result: nullableSchema(chatImageRouteUrlSchema)
  },
  'sessions.comments.list': {
    params: objectSchema(
      {
        sessionId: boundedString,
        cursor: optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 })),
        limit: optionalSchema(numberSchema({ integer: true, min: 1, max: 1000 }))
      },
      { allowUnknown: false }
    ),
    result: objectSchema(
      {
        messages: arraySchema(boundedBackendPayloadSchema, { maxLength: 1000 }),
        nextCursor: optionalSchema(stringSchema({ minLength: 1, maxLength: 4096 }))
      },
      { allowUnknown: false }
    )
  },
  'youtube.quota.status': { params: undefinedSchema, result: youtubeQuotaStatusSchema },
  'sessions.audience.get': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: nullableSchema(audienceSnapshotSchema)
  },
  'stream.audience.snapshot': {
    params: undefinedSchema,
    result: nullableSchema(audienceSnapshotSchema)
  },
  'sessions.viewers.list': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: objectSchema(
      { samples: arraySchema(viewerSampleSchema, { maxLength: 1440 }) },
      { allowUnknown: false }
    )
  },
  'sessions.delete': {
    params: objectSchema(
      {
        sessionIds: arraySchema(boundedString, { maxLength: 500 })
      },
      { allowUnknown: false }
    ),
    result: arraySchema(sessionDeletionOperationSchema, { maxLength: 500 })
  },
  'sessions.delete.pending': {
    params: undefinedSchema,
    result: arraySchema(sessionDeletionOperationSchema, { maxLength: 500 })
  },
  'noiseCleanup.start': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: noiseCleanupJobSchema
  },
  'noiseCleanup.cancel': {
    params: objectSchema({ jobId: boundedString }, { allowUnknown: false }),
    result: noiseCleanupJobSchema
  },
  'noiseCleanup.list': {
    params: undefinedSchema,
    result: arraySchema(noiseCleanupJobSchema, { maxLength: 1000 })
  },
  'cleanCut.start': {
    params: cleanCutStartParamsSchema,
    result: cleanCutJobSchema
  },
  'cleanCut.get': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: cleanCutGetResultSchema
  },
  'cleanCut.list': {
    params: undefinedSchema,
    result: arraySchema(cleanCutJobSchema, { maxLength: 1000 })
  },
  'cleanCut.cancel': {
    params: objectSchema({ jobId: boundedString }, { allowUnknown: false }),
    result: cleanCutJobSchema
  },
  'cleanCut.updateEdl': {
    params: cleanCutUpdateEdlParamsSchema,
    result: cleanCutJobDetailSchema
  },
  'cleanCut.render': {
    params: cleanCutJobParamsSchema,
    result: cleanCutJobSchema
  },
  'cleanCut.transcript': {
    params: cleanCutJobParamsSchema,
    result: cleanCutTranscriptSchema
  },
  'repair.assess_file': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: fileAssessmentSchema
  },
  'repair.repair_file': {
    params: objectSchema(
      {
        sessionId: boundedString,
        expectAudio: optionalSchema(booleanSchema),
        intendedFps: optionalSchema(numberSchema({ min: 1, max: 480 }))
      },
      { allowUnknown: false }
    ),
    result: gateStatusSchema
  },
  'repair.restore_file': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: objectSchema({ restored: booleanSchema }, { allowUnknown: false })
  },
  'cloud.status': { params: undefinedSchema, result: cloudStatusSchema },
  'cloud.settings.set': { params: cloudSettingsPatchSchema, result: cloudStatusSchema },
  'cloud.allowance.refresh': { params: undefinedSchema, result: cloudStatusSchema },
  'cloud.announce.seen': { params: undefinedSchema, result: cloudStatusSchema },
  'cloud.show.resume': { params: sessionStartParamsSchema, result: recordingStatusSchema },
  'cloud.show.end': { params: undefinedSchema, result: cloudStatusSchema },
  'cloud.show.reconnectDestination': {
    params: objectSchema({ targetId: boundedString }, { allowUnknown: false }),
    result: cloudStatusSchema
  },
  // --- Talk shows (plan 224 C-G1) ---
  'cloud.room.open': { params: cloudRoomOpenParamsSchema, result: cloudStatusSchema },
  'cloud.room.close': { params: undefinedSchema, result: cloudStatusSchema },
  'cloud.room.resume': { params: undefinedSchema, result: cloudStatusSchema },
  'cloud.room.invite.rotate': { params: undefinedSchema, result: cloudStatusSchema },
  'cloud.room.door.set': { params: cloudOpenFlagSchema, result: cloudStatusSchema },
  'cloud.room.token.refresh': { params: undefinedSchema, result: cloudRoomTokenAnswerSchema },
  'cloud.graphics.snapshot': {
    params: objectSchema(
      {
        showId: stringSchema({ minLength: 1, maxLength: 128 }),
        known: optionalSchema(stringSchema({ maxLength: 64 })),
        held: optionalSchema(
          arraySchema(stringSchema({ minLength: 64, maxLength: 64 }), { maxLength: 32 })
        )
      },
      { allowUnknown: false }
    ),
    result: runtimeSchema('a bounded public graphics snapshot', (value, path) => {
      const result = readGraphicsSource(value)
      if (!result) throw new RuntimeSchemaError(path, 'a public graphics snapshot')
      return result
    })
  },
  'cloud.htmlLayers.want': {
    params: objectSchema(
      { showId: stringSchema({ minLength: 1, maxLength: 128 }), want: booleanSchema },
      { allowUnknown: false }
    ),
    result: objectSchema({ want: booleanSchema }, { allowUnknown: false })
  },
  'buddy.cloud.report': {
    params: objectSchema(
      {
        showId: stringSchema({ minLength: 1, maxLength: 128 }),
        stream: booleanSchema,
        recording: booleanSchema
      },
      { allowUnknown: false }
    ),
    result: objectSchema({ accepted: booleanSchema }, { allowUnknown: false })
  },
  'cloud.presentation.accepted': {
    params: objectSchema(
      {
        showId: stringSchema({ minLength: 1, maxLength: 128 }),
        topic: enumSchema(['avatar', 'static']),
        output: enumSchema(['stream', 'recording']),
        orientation: enumSchema(['h', 'v']),
        publisherSid: stringSchema({ minLength: 4, maxLength: 80 }),
        revision: nonNegativeInteger,
        layers: arraySchema(presentationValueSchema, { maxLength: 8 })
      },
      { allowUnknown: false }
    ) as RuntimeSchema<CloudPresentationAccepted>,
    result: objectSchema({ queued: booleanSchema }, { allowUnknown: false })
  },
  'cloud.room.latency.report': {
    params: objectSchema(
      {
        showId: stringSchema({ minLength: 1, maxLength: 128 }),
        hostRttMs: optionalSchema(latencyReportMs),
        people: arraySchema(
          objectSchema(
            {
              identity: stringSchema({ minLength: 1, maxLength: 128 }),
              name: optionalSchema(stringSchema({ maxLength: 200 })),
              ms: latencyReportMs,
              partial: booleanSchema,
              toGuestMs: optionalSchema(latencyReportMs),
              fromGuestMs: optionalSchema(latencyReportMs),
              videoToGuestMs: optionalSchema(latencyReportMs),
              videoFromGuestMs: optionalSchema(latencyReportMs)
            },
            { allowUnknown: false }
          ),
          { maxLength: 16 }
        ),
        program: optionalSchema(
          objectSchema(
            { ms: latencyReportMs, audioMs: optionalSchema(latencyReportMs) },
            { allowUnknown: false }
          )
        )
      },
      { allowUnknown: false }
    ) as RuntimeSchema<CloudRoomLatencyReport>,
    result: objectSchema({ kept: booleanSchema }, { allowUnknown: false })
  },
  'cloud.controller.desired': {
    params: objectSchema(
      {
        showId: stringSchema({ minLength: 1, maxLength: 128 }),
        enabled: optionalSchema(boundedBackendPayloadSchema),
        outputs: optionalSchema(boundedBackendPayloadSchema)
      },
      { allowUnknown: false }
    ) as RuntimeSchema<BackendRpcParams<'cloud.controller.desired'>>,
    result: objectSchema({ queued: booleanSchema }, { allowUnknown: false })
  },
  'cloud.presentation.restore': {
    params: objectSchema(
      { showId: stringSchema({ minLength: 1, maxLength: 128 }) },
      { allowUnknown: false }
    ),
    result: presentationValueSchema as RuntimeSchema<CloudPresentationRestore>
  },
  'cloud.room.avatar.set': {
    params: cloudRoomAvatarSetParamsSchema,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.microphone.set': {
    params: cloudRoomMicrophoneSetParamsSchema,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.camera.set': {
    params: cloudRoomCameraSetParamsSchema,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.screen.set': {
    params: cloudRoomScreenSetParamsSchema,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.owner': {
    params: undefinedSchema,
    result: objectSchema({ backend: booleanSchema }, { allowUnknown: false }) as RuntimeSchema<{
      backend: boolean
    }>
  },
  'cloud.room.routing.set': {
    params: cloudRoomRoutingSetParamsSchema,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.aux.set': {
    params: cloudRoomAuxSetParamsSchema,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.html.set': {
    params: cloudRoomHtmlSetParamsSchema,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.monitor.set': {
    params: objectSchema(
      { enabled: booleanSchema, listen: optionalSchema(booleanSchema) },
      { allowUnknown: false }
    ) as RuntimeSchema<{ enabled: boolean; listen?: boolean }>,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.avatar.motion': {
    params: cloudRoomAvatarMotionParamsSchema,
    result: cloudRoomAvatarMotionResultSchema
  },
  'cloud.room.scene.commit': {
    params: cloudRoomSceneCommitParamsSchema,
    result: objectSchema(
      {
        held: booleanSchema,
        generation: optionalSchema(nonNegativeInteger),
        status: optionalSchema(nullableSchema(roomPresentationStatusSchema))
      },
      { allowUnknown: false }
    ) as RuntimeSchema<{
      held: boolean
      generation?: number
      status?: RoomPresentationStatus | null
    }>
  },
  'cloud.room.presentation.set': {
    params: cloudRoomPresentationSetParamsSchema,
    result: cloudRoomPresentationSetResultSchema
  },
  'cloud.room.client.report': {
    params: cloudRoomClientReportParamsSchema,
    result: cloudStatusSchema
  },
  'cloud.guest.decide': { params: cloudGuestDecideParamsSchema, result: cloudStatusSchema },
  'cloud.guest.act': { params: cloudGuestActParamsSchema, result: cloudStatusSchema },
  'cloud.stage.set': { params: cloudStageSchema, result: cloudStatusSchema },
  'cloud.recording.start': { params: undefinedSchema, result: cloudStatusSchema },
  'cloud.recording.stop': { params: roomRecordingStopParamsSchema, result: cloudStatusSchema },
  'cloud.recordings.list': { params: undefinedSchema, result: cloudRecordingsListSchema },
  'cloud.clips.status': {
    params: objectSchema({ showId: boundedString }, { allowUnknown: false }),
    result: cloudClipsStatusSchema
  },
  'cloud.clips.enable': { params: cloudClipsEnableSchema, result: cloudClipsStatusSchema },
  'cloud.clips.disable': {
    params: objectSchema(
      { showId: boundedString, generation: boundedString },
      { allowUnknown: false }
    ),
    result: cloudClipsStatusSchema
  },
  'cloud.clips.save': {
    params: objectSchema(
      {
        showId: boundedString,
        generation: boundedString,
        markerId: boundedString,
        outputDirectoryCapability: optionalSchema(boundedString),
        outputDirectory: optionalSchema(boundedString),
        ffmpegPath: optionalSchema(boundedString)
      },
      { allowUnknown: false }
    ),
    result: cloudClipJobSchema
  },
  'cloud.clips.jobs': { params: undefinedSchema, result: cloudClipJobsSchema },
  'cloud.clips.cancel': { params: cloudArchiveIdSchema, result: okTrueSchema },
  'cloud.clips.discard': { params: cloudArchiveIdSchema, result: okTrueSchema },
  'cloud.archive.availability': {
    params: objectSchema({ showId: boundedString }, { allowUnknown: false }),
    result: objectSchema(
      { available: booleanSchema, reason: boundedString },
      { allowUnknown: false }
    )
  },
  'cloud.archive.start': { params: cloudArchiveStartSchema, result: cloudArchiveViewSchema },
  'cloud.archive.resume': { params: cloudArchiveIdSchema, result: cloudArchiveViewSchema },
  'cloud.archive.status': {
    params: undefinedSchema,
    result: arraySchema(cloudArchiveViewSchema, { maxLength: 16 })
  },
  'cloud.archive.stop': {
    params: cloudArchiveIdSchema,
    result: objectSchema({ ok: literalSchema(true) }, { allowUnknown: false })
  },
  'cloud.archive.cancel': {
    params: cloudArchiveIdSchema,
    result: objectSchema({ ok: literalSchema(true) }, { allowUnknown: false })
  },
  'cloud.archive.discard': {
    params: cloudArchiveIdSchema,
    result: objectSchema({ ok: literalSchema(true) }, { allowUnknown: false })
  },
  'cloud.iso.status': { params: cloudIsoShowParamsSchema, result: cloudIsoAnswerSchema },
  'cloud.iso.enable': { params: cloudIsoEnableParamsSchema, result: cloudIsoAnswerSchema },
  'cloud.iso.disable': { params: cloudIsoShowParamsSchema, result: cloudIsoAnswerSchema },
  'cloud.iso.import': {
    params: cloudIsoImportParamsSchema,
    result: objectSchema(
      { jobId: stringSchema({ minLength: 1, maxLength: 128 }) },
      { allowUnknown: false }
    )
  },
  'cloud.iso.imports': {
    params: objectSchema({}, { allowUnknown: false }),
    result: arraySchema(cloudIsoImportJournalSchema, { maxLength: 64 })
  },
  'cloud.iso.cancelImport': {
    params: objectSchema(
      { jobId: stringSchema({ minLength: 1, maxLength: 128 }) },
      { allowUnknown: false }
    ),
    result: okTrueSchema
  },

  'cloud.recordings.download': {
    params: cloudRecordingDownloadParamsSchema,
    result: cloudRecordingDownloadSchema
  },
  'cloud.recordings.downloads': {
    params: undefinedSchema,
    result: arraySchema(cloudRecordingDownloadEventSchema)
  },
  'cloud.recordings.cancelDownload': {
    params: objectSchema(
      { jobId: stringSchema({ minLength: 1, maxLength: 128 }) },
      { allowUnknown: false }
    ),
    result: okTrueSchema
  },
  'cloud.return.set': { params: cloudOpenFlagSchema, result: cloudStatusSchema },
  'cloud.show.goLive': { params: cloudTalkGoLiveParamsSchema, result: cloudStatusSchema },
  'cloud.show.legs.end': { params: roomStopParamsSchema, result: cloudLegsEndSchema },
  'cloud.show.handOff': {
    params: undefinedSchema,
    result: objectSchema(
      { ok: literalSchema(true), confirmed: booleanSchema },
      { allowUnknown: false }
    ) as RuntimeSchema<CloudHandOffAnswer>
  },
  'cloud.show.check': { params: undefinedSchema, result: okTrueSchema },
  // --- The stream watchdog (plan 223) ---
  'watchdog.alerts.list': { params: undefinedSchema, result: watchdogAlertsViewSchema },
  'watchdog.alert.acknowledge': {
    params: objectSchema({ id: boundedString }, { allowUnknown: false }),
    result: watchdogAlertsViewSchema
  },
  'watchdog.alert.snooze': {
    params: objectSchema(
      { id: boundedString, scope: enumSchema(['ten-minutes', 'stream']) },
      { allowUnknown: false }
    ),
    result: watchdogAlertsViewSchema
  },
  'watchdog.settings.get': { params: undefinedSchema, result: watchdogSettingsSchema },
  'watchdog.settings.set': { params: watchdogSettingsPatchSchema, result: watchdogSettingsSchema },
  'watchdog.idle.report': {
    params: objectSchema({ idleSeconds: nonNegativeInteger }, { allowUnknown: false }),
    result: objectSchema({ ok: booleanSchema }, { allowUnknown: false })
  },
  'watchdog.phone.devices': { params: undefinedSchema, result: watchdogAlertDevicesSchema },
  'cloud.selftest.run': { params: cloudTestParamsSchema, result: cloudStatusSchema },
  'cohost.status': { params: undefinedSchema, result: cohostStateSchema },
  'cohost.start': { params: cohostStartParamsSchema, result: cohostStateSchema },
  'cohost.stop': { params: undefinedSchema, result: cohostStateSchema },
  'cohost.question.answered': { params: cohostQuestionParamsSchema, result: cohostStateSchema },
  'cohost.question.dismiss': { params: cohostQuestionParamsSchema, result: cohostStateSchema },
  'cohost.question.restore': { params: cohostQuestionParamsSchema, result: cohostStateSchema },
  'cohost.flag.dismiss': { params: cohostFlagParamsSchema, result: cohostStateSchema },
  'cohost.promise.done': { params: cohostPromiseParamsSchema, result: cohostStateSchema },
  'cohost.promise.dismiss': { params: cohostPromiseParamsSchema, result: cohostStateSchema },
  'cohost.recap.dismiss': { params: cohostRecapParamsSchema, result: cohostStateSchema },
  'cohost.recap.draft': { params: cohostRecapParamsSchema, result: cohostStateSchema },
  'cohost.author.greeted': { params: cohostAuthorParamsSchema, result: cohostStateSchema },
  'cohost.utterance.approve': { params: cohostUtteranceParamsSchema, result: cohostStateSchema },
  'cohost.utterance.dismiss': { params: cohostUtteranceParamsSchema, result: cohostStateSchema },
  'cohost.utterance.say': { params: cohostSayParamsSchema, result: cohostStateSchema },
  'cohost.command.choose': { params: cohostCommandChooseParamsSchema, result: cohostStateSchema },
  'cohost.command.confirm': { params: cohostCommandParamsSchema, result: cohostStateSchema },
  'cohost.command.cancel': { params: cohostCommandParamsSchema, result: cohostStateSchema },
  'cohost.act': { params: cohostActParamsSchema, result: cohostActAnswerSchema },
  'cohost.settings.get': { params: undefinedSchema, result: cohostSettingsSchema },
  'cohost.settings.set': { params: cohostSettingsPatchSchema, result: cohostSettingsSchema },
  // --- Overlay layout (plan 164) ---
  'overlays.layout.get': { params: undefinedSchema, result: overlayLayoutSchema },
  'overlays.layout.set': { params: overlayLayoutSchema, result: overlayLayoutSchema },
  // --- UI settings store (plan 220 S1.4a) ---
  'ui.settings.get': {
    params: optionalSchema(uiSettingsGetParamsSchema),
    result: uiSettingsSnapshotSchema
  },
  'ui.settings.set': { params: uiSettingsSetParamsSchema, result: uiSettingsChangeSchema },
  // --- end UI settings store ---
  'overlays.layout.migrate_highlight_anchor': {
    params: migrateHighlightAnchorParamsSchema,
    result: overlayLayoutSchema
  },
  // --- end overlay layout (plan 164) ---
  // --- Chat on stream (plan 215 G) ---
  'chat.overlay.set': { params: setChatOverlayParamsSchema, result: chatOverlayInfoSchema },
  'chat.overlay.clear': { params: undefinedSchema, result: chatOverlayInfoSchema },
  'chat.overlay.canvases': { params: undefinedSchema, result: chatOverlayCanvasesSchema },
  // --- end chat on stream (plan 215 G) ---
  // --- Banners (plan 186) ---
  'banners.list': { params: undefinedSchema, result: bannerListSchema },
  'banners.importImage': { params: bannerImportImageParamsSchema, result: bannerSchema },
  'banners.update': { params: bannerUpdateParamsSchema, result: bannerSchema },
  'banners.reorder': { params: bannerReorderParamsSchema, result: bannerListSchema },
  'banners.delete': { params: bannerIdParamsSchema, result: bannerListSchema },
  'banners.show': { params: bannerIdParamsSchema, result: bannerSchema },
  'banners.hide': { params: bannerHideParamsSchema, result: bannerListSchema },
  // --- HTML overlays (plan 232) ---
  'banners.importHtml': { params: bannerImportHtmlParamsSchema, result: bannerSchema },
  'htmlOverlays.targets.get': { params: undefinedSchema, result: htmlOverlayTargetsSchema },
  'htmlOverlays.status.get': { params: undefinedSchema, result: htmlOverlayStatusesSchema },
  'htmlOverlays.stats': { params: undefinedSchema, result: htmlOverlayStatsSchema },
  'htmlOverlays.host.report': {
    params: htmlOverlayHostReportParamsSchema,
    result: htmlOverlayStatusesSchema
  },
  // --- end HTML overlays (plan 232) ---
  // --- end banners (plan 186) ---
  // --- Soundboard (plan 189) ---
  // --- Hide screen (plan 210 S7) ---
  'screen.hide': { params: screenHideParamsSchema, result: screenPrivacySchema },
  'screen.show': { params: undefinedSchema, result: screenPrivacySchema },
  'screen.privacy.get': { params: undefinedSchema, result: screenPrivacySchema },
  // --- end Hide screen (plan 210 S7) ---
  // --- Videorc Camera (plan 214 A4) ---
  'virtualCamera.status': { params: undefinedSchema, result: virtualCameraStatusSchema },
  'virtualCamera.set': { params: virtualCameraSetParamsSchema, result: virtualCameraStatusSchema },
  'srtInput.get': { params: undefinedSchema, result: srtInputStateSchema },
  'srtInput.set': { params: srtInputSetParamsSchema, result: srtInputStateSchema },
  'srtInput.renewPassphrase': { params: undefinedSchema, result: srtInputStateSchema },
  'virtualCamera.platform.report': {
    params: virtualCameraPlatformReportParamsSchema,
    result: virtualCameraStatusSchema
  },
  // --- end Videorc Camera (plan 214 A4) ---
  'camera.lowLight.get': { params: cameraLowLightParamsSchema, result: cameraLowLightStateSchema },
  'camera.lowLight.set': {
    params: cameraLowLightSetParamsSchema,
    result: cameraLowLightStateSchema
  },
  'sounds.list': { params: undefinedSchema, result: soundboardStateSchema },
  'sounds.import': { params: soundImportParamsSchema, result: soundSchema },
  'sounds.update': { params: soundUpdateParamsSchema, result: soundSchema },
  'sounds.reorder': { params: soundReorderParamsSchema, result: soundListSchema },
  'sounds.delete': { params: soundIdParamsSchema, result: soundListSchema },
  'sounds.settings': { params: soundboardSettingsParamsSchema, result: soundboardStateSchema },
  'sounds.play': { params: soundIdParamsSchema, result: soundPlayResultSchema },
  'sounds.press': { params: soundIdParamsSchema, result: soundPressResultSchema },
  'sounds.stop': { params: soundStopParamsSchema, result: soundsPlaybackSchema },
  // --- end soundboard (plan 189) ---
  // --- Chat commands (plan 226) ---
  'chatCommands.list': { params: undefinedSchema, result: chatCommandsStateSchema },
  'chatCommands.save': { params: chatCommandSaveParamsSchema, result: chatCommandsStateSchema },
  'chatCommands.delete': { params: chatCommandIdParamsSchema, result: chatCommandsStateSchema },
  'chatCommands.setListEnabled': {
    params: chatCommandsListEnabledParamsSchema,
    result: chatCommandsStateSchema
  },
  'chatCommands.post': { params: chatCommandPostParamsSchema, result: chatCommandPostResultSchema },
  // --- end chat commands (plan 226) ---
  // --- Buddy look (plan 169 D9) ---
  'cohost.avatar.create': {
    params: cohostAvatarCreateParamsSchema,
    result: cohostAvatarAcceptedSchema
  },
  'cohost.avatar.redo': {
    params: cohostAvatarRedoParamsSchema,
    result: cohostAvatarAcceptedSchema
  },
  'cohost.avatar.keep': { params: cohostAvatarRequestIdParamsSchema, result: cohostSettingsSchema },
  'cohost.avatar.discard': {
    params: cohostAvatarRequestIdParamsSchema,
    result: cohostAvatarDraftStatusSchema
  },
  'cohost.avatar.draft.get': { params: undefinedSchema, result: cohostAvatarDraftStatusSchema },
  // --- end Buddy look (plan 169 D9) ---
  // --- Buddy library (plan 170 D12, D13) ---
  'cohost.library.get': { params: undefinedSchema, result: buddyLibraryStateSchema },
  'cohost.library.sync': {
    params: cohostLibrarySyncParamsSchema,
    result: cohostLibraryAcceptedSchema
  },
  'cohost.library.use': {
    params: cohostLibraryUseParamsSchema,
    result: cohostLibraryAcceptedSchema
  },
  'cohost.library.update': {
    params: cohostLibraryUpdateParamsSchema,
    result: cohostLibraryAcceptedSchema
  },
  'cohost.library.delete': {
    params: cohostLibraryDeleteParamsSchema,
    result: cohostLibraryAcceptedSchema
  },
  'cohost.library.saveToLibrary': {
    params: undefinedSchema,
    result: cohostLibraryAcceptedSchema
  },
  // --- end Buddy library (plan 170) ---
  // --- Buddy overlay (plan 164) ---
  'cohost.buddy.status': { params: undefinedSchema, result: buddyOverlaySnapshotSchema },
  'buddy.overlay.set': { params: setBuddyOverlayParamsSchema, result: overlayTargetsInfoSchema },
  // --- end Buddy overlay (plan 164) ---
  // --- Drawings for the pages (plan 260 S1.2e) ---
  'captions.preview.render': {
    params: captionPreviewRenderParamsSchema,
    result: overlayPngSchema
  },
  'buddy.bubble.render': { params: buddyBubbleRenderParamsSchema, result: overlayPngSchema },
  // --- end Drawings for the pages (plan 260 S1.2e) ---
  // --- Buddy pets (plan 168, Phase A) ---
  'cohost.pet.list': {
    params: undefinedSchema,
    result: arraySchema(buddyPetSummarySchema, { maxLength: 256 })
  },
  'cohost.pet.import': { params: cohostPetImportParamsSchema, result: buddyPetSummarySchema },
  'cohost.pet.remove': { params: cohostPetRemoveParamsSchema, result: cohostPetRemovedSchema },
  'cohost.pet.react': {
    params: cohostPetReactionSchema as RuntimeSchema<CohostPetReactParams>,
    result: cohostPetReactionSchema as RuntimeSchema<CohostPetReactAccepted>
  },
  // --- end Buddy pets (plan 168, Phase A) ---
  // --- Buddy pets (plan 168, Phase F) ---
  'cohost.pet.creation.start': { params: undefinedSchema, result: buddyPetCreationStatusSchema },
  'cohost.pet.creation.status': { params: undefinedSchema, result: buddyPetCreationStatusSchema },
  'cohost.pet.creation.cancel': {
    params: cohostPetBuildIdParamsSchema,
    result: buddyPetCreationStatusSchema
  },
  'cohost.pet.identity': {
    params: cohostPetIdentityParamsSchema,
    result: buddyPetCreationAcceptedSchema
  },
  'cohost.pet.sheet.generate': {
    params: cohostPetSheetGenerateParamsSchema,
    result: buddyPetCreationAcceptedSchema
  },
  'cohost.pet.build': {
    params: cohostPetBuildIdParamsSchema,
    result: buddyPetCreationAcceptedSchema
  },
  'cohost.pet.save': { params: cohostPetSaveParamsSchema, result: cohostPetSavedSchema },
  // --- end Buddy pets (plan 168, Phase F) ---
  // --- Buddy pets (plan 168, Phase B) ---
  'buddy.overlay.clear': {
    params: clearBuddyOverlayParamsSchema,
    result: overlayTargetsInfoSchema
  },
  // --- end Buddy pets (plan 168, Phase B) ---
  'liveChat.emotes.get': { params: undefinedSchema, result: chatEmotesSettingsSchema },
  'liveChat.emotes.set': {
    params: chatEmotesSettingsPatchSchema,
    result: chatEmotesSettingsSchema
  },
  'liveChat.moderation.request': {
    params: moderationRequestParamsSchema,
    result: moderationOperationSchema
  },
  'liveChat.moderation.confirm': {
    params: moderationOperationParamsSchema,
    result: moderationOperationSchema
  },
  'liveChat.moderation.cancel': {
    params: moderationOperationParamsSchema,
    result: moderationOperationSchema
  },
  'liveChat.moderationOperations.list': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: arraySchema(moderationOperationSchema, { maxLength: 200 })
  },
  'cloud.marker.create': { params: cloudMarkerCreateSchema, result: cloudMarkerSchema },
  'cloud.markers.list': {
    params: objectSchema({ showId: boundedString }, { allowUnknown: false }),
    result: objectSchema(
      {
        markers: arraySchema(cloudMarkerSchema, { maxLength: 2000 }),
        revision: nonNegativeInteger
      },
      { allowUnknown: false }
    )
  },
  'cloud.marker.get': { params: cloudMarkerParamsSchema, result: cloudMarkerLookupSchema },
  'cloud.marker.delete': {
    params: cloudMarkerParamsSchema,
    result: objectSchema({ deleted: literalSchema(true) }, { allowUnknown: false })
  },
  'cloud.marker.voice.configure': {
    params: objectSchema(
      { showId: boundedString, consent: booleanSchema },
      { allowUnknown: false }
    ),
    result: cohostListeningSchema
  },
  'cloud.speech.overlay': {
    params: objectSchema(
      {
        sessionClientId: stringSchema({ minLength: 1, maxLength: 160 }),
        expiresAt: numberSchema({ integer: true, min: 1, max: Number.MAX_SAFE_INTEGER }),
        stream: booleanSchema,
        recording: booleanSchema,
        frame: objectSchema(
          {
            pngBase64: stringSchema({ minLength: 4, maxLength: 1024 * 1024 }),
            position: enumSchema(['top', 'bottom']),
            rect: optionalSchema(overlayRectSchema),
            target: enumSchema(['primary', 'auxiliary']),
            styleRevision: nonNegativeInteger
          },
          { allowUnknown: false }
        )
      },
      { allowUnknown: false }
    ),
    result: objectSchema(
      {
        active: booleanSchema,
        primary: cloudSpeechOverlayTargetSchema,
        auxiliary: cloudSpeechOverlayTargetSchema
      },
      { allowUnknown: false }
    )
  },
  'cloud.speech.transcript': {
    params: objectSchema(
      { showId: stringSchema({ minLength: 1, maxLength: 160 }) },
      { allowUnknown: false }
    ),
    result: arraySchema(
      objectSchema(
        {
          sourceId: boundedString,
          speechSessionId: boundedString,
          seq: nonNegativeInteger,
          offsetSeconds: numberSchema({ min: 0 }),
          durationSeconds: numberSchema({ min: 0 }),
          text: boundedString,
          clockBasis: literalSchema('processed-host-source'),
          clock: objectSchema(
            {
              basis: literalSchema('show-created-at-wall-estimate'),
              showCreatedAt: nullableSchema(boundedString),
              sourceObservedAt: boundedString,
              showOffsetSeconds: nullableSchema(numberSchema({ min: 0 })),
              uncertaintyMs: literalSchema(null)
            },
            { allowUnknown: false }
          )
        },
        { allowUnknown: false }
      ),
      { maxLength: 1000 }
    )
  },
  'cloud.speech.sync': {
    params: objectSchema(
      {
        showId: stringSchema({ minLength: 1, maxLength: 160 }),
        sourceId: stringSchema({ minLength: 1, maxLength: 160 }),
        generation: numberSchema({ integer: true, min: 1, max: Number.MAX_SAFE_INTEGER }),
        published: booleanSchema,
        muted: booleanSchema
      },
      { allowUnknown: false }
    ),
    result: cloudSpeechStatusSchema
  },
  'cloud.speech.audio': {
    params: objectSchema(
      {
        sourceId: stringSchema({ minLength: 1, maxLength: 160 }),
        sequence: numberSchema({ integer: true, min: 1, max: Number.MAX_SAFE_INTEGER }),
        sampleRate: numberSchema({ integer: true, min: 16000, max: 48000 }),
        samples: runtimeSchema('bounded nonempty host PCM', (value, path) => {
          const samples = arraySchema(numberSchema({ min: -1, max: 1 }), { maxLength: 4800 }).parse(
            value,
            path
          )
          if (!samples.length) throw new RuntimeSchemaError(path, 'nonempty host PCM')
          return samples
        })
      },
      { allowUnknown: false }
    ),
    result: cloudSpeechStatusSchema
  },
  'cloud.speech.guests.sync': {
    params: objectSchema(
      {
        showId: stringSchema({ minLength: 1, maxLength: 160 }),
        sourceId: stringSchema({ minLength: 1, maxLength: 160 }),
        generation: numberSchema({ integer: true, min: 1, max: Number.MAX_SAFE_INTEGER }),
        guests: numberSchema({ integer: true, min: 0, max: 16 })
      },
      { allowUnknown: false }
    ),
    result: cloudSpeechGuestStatusSchema
  },
  'cloud.speech.guests.audio': {
    params: objectSchema(
      {
        sourceId: stringSchema({ minLength: 1, maxLength: 160 }),
        sequence: numberSchema({ integer: true, min: 1, max: Number.MAX_SAFE_INTEGER }),
        sampleRate: numberSchema({ integer: true, min: 16000, max: 48000 }),
        samples: boundedSpeechPcmSchema
      },
      { allowUnknown: false }
    ),
    result: cloudSpeechGuestStatusSchema
  },
  'captions.status.get': { params: undefinedSchema, result: captionsStatusSchema },
  'session.marker.voice.configure': {
    params: objectSchema(
      { sessionId: boundedString, consent: booleanSchema },
      { allowUnknown: false }
    ),
    result: cohostListeningSchema
  },
  'session.marker.create': { params: createMarkerParamsSchema, result: sessionMarkerSchema },
  'session.markers.list': { params: listMarkersParamsSchema, result: markerPageSchema },
  'session.marker.get': { params: markerParamsSchema, result: markerLookupSchema },
  'session.marker.rename': { params: renameMarkerParamsSchema, result: sessionMarkerSchema },
  'session.marker.delete': { params: markerParamsSchema, result: markerChangedSchema },
  'clip.mark': {
    params: optionalSchema(
      nullableSchema(
        objectSchema(
          {
            seconds: optionalSchema(unionSchema([literalSchema(30), literalSchema(60)])),
            operationId: optionalSchema(stringSchema({ minLength: 36, maxLength: 36 })),
            requestId: optionalSchema(stringSchema({ minLength: 1, maxLength: 160 })),
            source: optionalSchema(enumSchema(['manual', 'remote']))
          },
          { allowUnknown: false }
        )
      )
    ),
    result: clipMarkedEventSchema
  },
  'clip.marks.list': {
    params: objectSchema({ sessionId: boundedString }, { allowUnknown: false }),
    result: arraySchema(clipMarkSchema, { maxLength: 10_000 })
  },
  // --- Replay buffer (plan 181) ---
  'replay.status': { params: undefinedSchema, result: replayStateEventSchema },
  'replay.save': { params: clipLengthParamsSchema, result: replaySaveAcceptedSchema },
  // --- end replay buffer (plan 181) ---
  'cohost.report.get': { params: cohostReportGetParamsSchema, result: cohostReportPayloadSchema },
  'cohost.report.latest': {
    params: undefinedSchema,
    result: nullableSchema(cohostReportPayloadSchema)
  },
  // --- Know your viewers (plan 225 A5) ---
  'cohost.community.summary': { params: undefinedSchema, result: communitySummarySchema },
  'cohost.community.list': { params: communityListParamsSchema, result: communityListPageSchema },
  'cohost.community.suggestions': {
    params: undefinedSchema,
    result: communitySuggestionsPageSchema
  },
  'cohost.community.person': { params: communityPersonParamsSchema, result: communityPersonSchema },
  'cohost.community.update': { params: communityUpdateParamsSchema, result: communityPersonSchema },
  'cohost.community.link': { params: communityLinkParamsSchema, result: communityPersonSchema },
  'cohost.community.unlink': {
    params: communityUnlinkParamsSchema,
    result: communityUnlinkResultSchema
  },
  'cohost.community.suggestion.dismiss': {
    params: communitySuggestionParamsSchema,
    result: communityAcceptedSchema
  },
  'cohost.community.suggestion.accept': {
    params: communitySuggestionParamsSchema,
    result: communityPersonSchema
  },
  'cohost.community.forget': {
    params: communityPersonIdParamsSchema,
    result: communityAcceptedSchema
  },
  'cohost.community.forgetAll': { params: undefinedSchema, result: communityAcceptedSchema },
  'cohost.community.memory.delete': {
    params: communityIdParamsSchema,
    result: communityAcceptedSchema
  },
  'cohost.community.wave': {
    params: communityPersonIdParamsSchema,
    result: communityAcceptedSchema
  },
  'cohost.community.export': {
    params: communityExportParamsSchema,
    result: communityExportResultSchema
  },
  'cohost.community.import': {
    params: communityImportParamsSchema,
    result: communityImportResultSchema
  },
  // --- end Know your viewers (plan 225) ---
  // --- Agents (plan 209 S2, S3) ---
  'agents.status': { params: undefinedSchema, result: agentsStatusSchema },
  'agents.enable': { params: undefinedSchema, result: agentsStatusSchema },
  'agents.disable': { params: undefinedSchema, result: agentsStatusSchema },
  'agents.create': { params: agentsCreateParamsSchema, result: agentCreatedSchema },
  'agents.remove': { params: agentIdParamsSchema, result: agentsStatusSchema },
  'agents.activity.list': {
    params: optionalSchema(agentsActivityListParamsSchema),
    result: agentsActivityPageSchema
  },
  'agents.stop': { params: undefinedSchema, result: agentsStatusSchema },
  'agent.intent.listen': { params: undefinedSchema, result: agentAcknowledgedSchema },
  'agent.intent.ack': { params: agentIntentAckParamsSchema, result: agentAcknowledgedSchema },
  'agent.surface.publish': {
    params: agentSurfacePublishParamsSchema,
    result: agentAcknowledgedSchema
  }
  // --- end Agents (plan 209) ---
} satisfies Record<BackendRpcMethod, RuntimeBackendRpcContract>

export function isTypedBackendRpcMethod(method: string): method is BackendRpcMethod {
  return method in runtimeContracts
}

export function validateBackendRpcParams(method: string, params: unknown): unknown {
  const contract = runtimeContracts[method as keyof typeof runtimeContracts] as
    | RuntimeBackendRpcContract
    | undefined
  return (contract?.params ?? boundedBackendParamsSchema).parse(params, `backend.${method}.params`)
}

export function validateBackendRpcResult(method: string, result: unknown): unknown {
  const contract = runtimeContracts[method as keyof typeof runtimeContracts] as
    | RuntimeBackendRpcContract
    | undefined
  return (contract?.result ?? boundedBackendPayloadSchema).parse(result, `backend.${method}.result`)
}

/** Runtime-validated method names, exported for protocol coverage tests. */
export const runtimeValidatedBackendRpcMethods = Object.freeze(
  Object.keys(runtimeContracts) as BackendRpcMethod[]
)

const runtimeEventSchemas = {
  'audio.levels': audioLevelsEventSchema,
  'scheduledStreams.changed': boundedBackendPayloadSchema,
  'devices.changed': deviceListSchema,
  'entitlements.updated': entitlementsSchema,
  // Plan 215 A5: the account as the backend holds it, and why it changed.
  'account.changed': objectSchema(
    {
      account: accountSchema,
      reason: enumSchema(['signed-in', 'signed-out', 'session-expired'])
    },
    { allowUnknown: false }
  ),
  'noiseCleanup.status': noiseCleanupJobSchema,
  'cleanCut.status': cleanCutJobSchema,
  'recording.finalization': recordingFinalizationEventSchema,
  'platformAccounts.oauth.callback': oauthCallbackResultSchema,
  'recording.status': recordingStatusSchema,
  'stream.targets': streamTargetsSnapshotSchema,
  'scene.changed': sceneSchema,
  'compositor.status': compositorStatusSchema,
  'preview.live.status': previewLiveStatusSchema,
  'preview.surface.status': previewSurfaceStatusSchema,
  'preview.camera.status': previewCameraStatusSchema,
  'preview.screen.status': previewScreenStatusSchema,
  'capture.recovery.status': captureRecoveryStatusSchema,
  'diagnostics.stats': diagnosticStatsSchema,
  'cohost.state': cohostStateSchema,
  'cohost.act.result': cohostActAnswerSchema,
  'cloud.state': cloudStatusSchema,
  'cloud.room.requests': cloudRoomRequestSchema,
  'cloud.room.overlay': cloudRoomOverlayEventSchema,
  'cloud.room.presentation': cloudRoomPresentationEventSchema,
  'cloud.clip.job': cloudClipJobSchema,
  'cloud.recordings.download': cloudRecordingDownloadEventSchema,
  'cloud.iso.import': cloudIsoImportEventSchema,
  'watchdog.alerts': watchdogAlertsViewSchema,
  'cohost.report.saved': cohostReportSavedEventSchema,
  'cohost.community.changed': communitySummarySchema,
  // --- Overlay layout (plan 164) ---
  'overlays.layout': overlayLayoutSchema,
  // --- end overlay layout (plan 164) ---
  // --- UI settings store (plan 220 S1.4a) ---
  'ui.settings.changed': uiSettingsChangeSchema,
  // --- end UI settings store ---
  'banners.changed': bannerListSchema,
  'htmlOverlays.targets': htmlOverlayTargetsSchema,
  'htmlOverlays.status': htmlOverlayStatusesSchema,
  'sounds.changed': soundboardStateSchema,
  'chatCommands.changed': chatCommandsStateSchema,
  'chatCommands.replyFailed': chatCommandReplyFailedSchema,
  'screen.privacy.changed': screenPrivacySchema,
  'virtualCamera.changed': virtualCameraStatusSchema,
  'srtInput.changed': srtInputStateSchema,
  'remote.state': runtimeSchema<BackendEventMap['remote.state']>('remote state', (value, path) => {
    objectSchema({ screenHidden: booleanSchema }, { allowUnknown: true }).parse(value, path)
    return value as BackendEventMap['remote.state']
  }),
  'sounds.playback': soundsPlaybackSchema,
  // --- Buddy look (plan 169 D9) ---
  'cohost.avatar.progress': cohostAvatarProgressEventSchema,
  'cohost.avatar.draft': cohostAvatarDraftSchema,
  // --- end Buddy look (plan 169 D9) ---
  // --- Buddy library (plan 170 D12) ---
  'cohost.library.changed': buddyLibraryStateSchema,
  // --- end Buddy library (plan 170) ---
  // --- Buddy overlay (plan 164) ---
  'cohost.buddy.state': buddyOverlaySnapshotSchema,
  // --- end Buddy overlay (plan 164) ---
  // --- Buddy pets (plan 168, Phase F) ---
  'cohost.pet.identity.read': buddyPetIdentityReadEventSchema,
  'cohost.pet.sheet.generated': buddyPetSheetGeneratedEventSchema,
  'cohost.pet.build.progress': buddyPetBuildProgressEventSchema,
  'cohost.pet.animator': runtimeSchema<CohostPetAnimatorEvent>(
    'a public avatar animator event',
    (value, path) => {
      const parsed = parseCohostPetAnimatorEvent(value)
      if (!parsed) throw new RuntimeSchemaError(path, 'a public avatar animator event')
      return parsed
    }
  ),
  // --- end Buddy pets (plan 168, Phase F) ---
  'cloud.marker.voice.status': objectSchema(
    { showId: stringSchema(), listening: cohostListeningSchema },
    { allowUnknown: false }
  ),
  'cloud.marker.created': cloudMarkerSchema,
  'captions.status': captionsStatusSchema,
  'session.marker.voice.status': objectSchema(
    { sessionId: boundedString, listening: cohostListeningSchema },
    { allowUnknown: false }
  ),
  'session.marker.voice.refused': objectSchema(
    { message: stringSchema({ maxLength: 2000 }) },
    { allowUnknown: false }
  ),
  'session.marker.created': sessionMarkerSchema,
  'session.marker.changed': markerChangedSchema,
  'clip.marked': clipMarkedEventSchema,
  // --- Replay buffer (plan 181) ---
  'replay.state': replayStateEventSchema,
  'replay.saved': replaySavedEventSchema,
  'replay.saveFailed': replaySaveFailedEventSchema,
  // --- end replay buffer (plan 181) ---
  'performance.check.progress': performanceCheckProgressSchema,
  'performance.check.completed': performanceCheckStateSchema,
  'liveChat.emotes': chatEmotesSettingsSchema,
  'liveChat.moderationOperation': moderationOperationSchema,
  'youtube.quota': youtubeQuotaStatusSchema,
  'liveChat.totals': sessionChatTotalsSchema,
  'discord.announce.changed': discordAnnounceSnapshotSchema,
  // --- Agents (plan 209) ---
  'agents.status': agentsStatusSchema,
  'agents.activity': agentActivityEntrySchema,
  'agent.intent': agentIntentEventSchema,
  'agent.intent.cancel': agentIntentCancelEventSchema
  // --- end Agents (plan 209) ---
} satisfies Record<BackendEvent, RuntimeSchema<unknown>>

export function validateBackendEventPayload(event: string, payload: unknown): unknown {
  const schema = runtimeEventSchemas[event as keyof typeof runtimeEventSchemas] as
    | RuntimeSchema<unknown>
    | undefined
  return (schema ?? boundedBackendPayloadSchema).parse(payload, `backend.event.${event}`)
}

export function validateCompositorFrameReadyPayload(payload: unknown): CompositorFrameReady {
  return compositorFrameReadySchema.parse(payload, 'backend.event.preview.frameReady')
}

/** Parse the websocket envelope before any `in` checks or payload dispatch. */
export function parseBackendWireMessage(raw: string): ServerResponse | ServerEvent {
  if (typeof raw !== 'string' || raw.length > MAX_BACKEND_WIRE_MESSAGE_CHARS) {
    throw new Error('Backend sent an oversized websocket message.')
  }
  let value: unknown
  try {
    value = JSON.parse(raw)
  } catch {
    throw new Error('Backend sent invalid JSON.')
  }
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new Error('Backend sent an invalid websocket envelope.')
  }
  const record = value as Record<string, unknown>
  if ('id' in record) {
    const id = boundedString.parse(record.id, 'backend.response.id')
    const ok = booleanSchema.parse(record.ok, 'backend.response.ok')
    if (ok) {
      assertExactEnvelopeFields(record, ['id', 'ok', 'payload'], 'backend.response')
      return { id, ok, payload: record.payload }
    }
    assertExactEnvelopeFields(record, ['id', 'ok', 'error'], 'backend.response')
    const error = objectSchema(
      {
        code: stringSchema({ minLength: 1, maxLength: 1024 }),
        message: stringSchema({ minLength: 1, maxLength: 16_384 })
      },
      { allowUnknown: false }
    ).parse(record.error, 'backend.response.error')
    return { id, ok, error }
  }
  assertExactEnvelopeFields(record, ['event', 'payload'], 'backend.event')
  const event = boundedString.parse(record.event, 'backend.event.name')
  return { event, payload: record.payload }
}

function assertExactEnvelopeFields(
  record: Record<string, unknown>,
  expectedFields: readonly string[],
  path: string
): void {
  const expected = new Set(expectedFields)
  for (const field of Object.keys(record)) {
    if (!expected.has(field)) {
      throw new Error(`${path}.${field} must be a known field.`)
    }
  }
  for (const field of expectedFields) {
    if (!Object.hasOwn(record, field)) {
      throw new Error(`${path}.${field} is required.`)
    }
  }
}

// Support bundle camera story (plan 213 H5). Camera type and transport are in
// Device.detail. cameraConnections is a bundle-only history, never an event.
export const cameraSelectionDiagnosticsSchema = objectSchema({
  wantedCameraId: optionalSchema(stringSchema()),
  wantedCameraName: optionalSchema(stringSchema()),
  usedCameraId: optionalSchema(stringSchema()),
  deviceUniqueId: optionalSchema(stringSchema()),
  state: enumSchema([
    'starting',
    'live',
    'permission-needed',
    'device-missing',
    'disconnected',
    'failed'
  ])
})
export const cameraConnectionHistoryEntrySchema = objectSchema({
  deviceType: stringSchema(),
  transport: numberSchema({ integer: true }),
  uniqueId: stringSchema(),
  alternateUniqueId: optionalSchema(stringSchema()),
  name: stringSchema(),
  connected: booleanSchema,
  timestamp
})

// Support bundle account section (plan 215 A6): the account the app shows,
// the session token on disk, and whether the secrets store read at all.
// Booleans only, never the token or the identity; bundle-only, never an event.
export const supportBundleAccountSchema = objectSchema(
  {
    signedIn: booleanSchema,
    tokenPresent: booleanSchema,
    storeReadable: booleanSchema,
    storeError: optionalText
  },
  { allowUnknown: false }
)
