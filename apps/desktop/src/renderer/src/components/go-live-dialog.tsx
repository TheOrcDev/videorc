import { formatLocal, LOCAL_DATE_TIME, useLocalTime } from '@/lib/local-time'
import { CaptionsIcon, LivestreamIcon } from '@/components/icons'
import { useId, useRef, useState, type KeyboardEvent, type ReactElement } from 'react'

import { ConfirmDialog } from '@/components/confirm-dialog'
import { ListRow, GroupedList } from '@/components/list-row'
import { LockAlert } from '@/components/lock-alert'
import { PlatformGlyph } from '@/components/platform-glyph'
import { SectionLabel } from '@/components/section-label'
import { StatusBadge, type StatusTone } from '@/components/status-badge'
import { BroadcastInfoFields } from '@/components/streaming/broadcast-info-fields'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { DisabledReason } from '@/components/ui/disabled-reason'
import {
  Dialog,
  DialogBody,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog'
import { ShortcutKeys } from '@/components/ui/shortcut-keys'
import { useSrtInput } from '@/hooks/use-srt-input'
import { useStudioBanners, useStudioCore } from '@/hooks/use-studio'
import { simulcastArmed } from '@/lib/capture'
import { SRT_NO_SIGNAL_CONFIRM, goLiveSrtAskFacts } from '@/lib/srt-input-view'
import type {
  CommentsReadState,
  CommentsWriteState,
  GoLiveDestinationPreflight,
  StreamPlatform,
  StreamTargetSettings,
  StreamingSettings,
  VideoSettings
} from '@/lib/backend'
import { type EntitlementUiGate } from '@/lib/entitlement-ui'
import { lockAlertAction, unlockActionForGate } from '@/lib/lock-view'
import type { GoLiveCaptionsReadiness } from '@/lib/captions-preflight'
import { GO_LIVE_DIALOG_TITLE, goLiveConfirmLabel, goLiveOnReadyLabel } from '@/lib/go-live-copy'
import {
  goLiveConfirmGate,
  goLivePendingLabel,
  verticalLegUnsupported,
  type GoLiveDestinationView,
  type GoLivePhase
} from '@/lib/go-live-dialog-view'
import { streamingWithoutTargets } from '@/lib/go-live-exclusions'
import {
  effectiveInstantYouTubePrivacy,
  goLivePrivacyConfirmCopy,
  instantYouTubePrivacyPatch,
  nonPublicPrivacyLine,
  type NonPublicYouTubeDestination
} from '@/lib/go-live-privacy'
import {
  goLiveStepDownDescription,
  streamPerformanceAdvice as adviseStreamPerformance,
  type SoftwareStreamAdvice
} from '@/lib/go-live-output'
import { START_NOTICE_LABELS, overlayAndBannerStartNotices } from '@/lib/banner-start-notices'
import { formatVideoQuality } from '@/lib/format-video'
import { outputLabel } from '@/lib/performance-check'
import { isCommandKey, shortcutAriaKeys } from '@/lib/platform'
import { destinationLabel, platformLabel } from '@/lib/platform-copy'
import { beginVideorcSignIn } from '@/lib/videorc-web-links'
import { shortcutAccelerator } from '@/lib/shortcuts'
import { YOUTUBE_STREAM_KEY_LINK_LABEL, YOUTUBE_STREAM_KEY_URL } from '@/lib/youtube-quota-copy'

/** Why the primary waits: the dialog lists what blocks it above the button. */
const GO_LIVE_BLOCKED_REASON = 'Fix the items above, then go live.'

/** The note under a destination left out of this livestream (B-8). */
export const GO_LIVE_EXCLUDED_NOTE = 'Only for this livestream. Your destination stays on.'

/** Platforms whose destinations sign in, so a Reconnect can fix them.
 * Facebook joins with its connected Page (plan 206 S8). */
const SIGN_IN_PLATFORMS: ReadonlySet<StreamPlatform> = new Set(['youtube', 'twitch', 'kick', 'x'])

export type GoLiveResolution = 'exclude' | 'include' | 'manual-rtmp'

// The Go Live dialog (plan 174 S3.4): stream details, then the destinations
// as one grouped list, then one Alert per kind of callout (destructive for
// what blocks, warning for limits, default for advice). ⌘↵ goes live; the
// first focus is the title (or the primary); the pending primary names the
// phase. The dialog rides the studio state machine (no second one) through
// the props GoLiveDialogHost threads in.
/** Where the dialog goes on: the confirm, or "Go live on {ready}". */
type GoOnPath = 'confirm' | 'partial'

export function GoLiveConfirmationDialog({
  open,
  pending,
  phase = null,
  partialSetup,
  preflight,
  entitlementGate,
  draft,
  captionsReadiness,
  excludedTargets = [],
  platform,
  onPatchDraft,
  onCancel,
  onConfirm,
  onContinuePartial,
  onContinueWithoutCaptions,
  onResolveBlocker,
  onReconnect,
  onRecheck,
  throughCloud = false
}: {
  open: boolean
  pending: boolean
  /** Where a confirmed Go Live is, for the pending label. */
  phase?: GoLivePhase | null
  partialSetup: ReturnType<typeof useStudioCore>['goLivePartialSetup']
  preflight: ReturnType<typeof useStudioCore>['goLivePreflight']
  entitlementGate: EntitlementUiGate
  draft: ReturnType<typeof useStudioCore>['streamMetadataDraft']
  captionsReadiness: GoLiveCaptionsReadiness
  /** Saved destinations left out of this livestream only. */
  excludedTargets?: readonly StreamTargetSettings[]
  platform?: string
  onPatchDraft: ReturnType<typeof useStudioCore>['patchStreamMetadataDraft']
  onCancel: () => void
  /** `goLiveAnyway`: the streamer chose "Go live anyway" for the SRT
   * Camera's current no-signal facts. */
  onConfirm: (goLiveAnyway: boolean) => void
  onContinuePartial: (goLiveAnyway: boolean) => void
  onContinueWithoutCaptions: () => void
  onResolveBlocker: (targetId: string, resolution: GoLiveResolution) => void
  /** Signs the platform in again (opens the browser). */
  onReconnect?: (platform: StreamPlatform) => void
  /** Runs the check again, after a Reconnect. */
  onRecheck?: () => void
  /** Go Live goes through Videorc Cloud: its start says so (plan 184 C4). */
  throughCloud?: boolean
}): ReactElement {
  const {
    captureConfig,
    sceneOnStream,
    goLiveMainScene,
    talkShowRoomOpen,
    performanceCheck,
    streamOutputTopologyPreflight,
    streamSharedEncodeFallbackVideo,
    overlayLayout
  } = useStudioCore()
  const { banners } = useStudioBanners()
  const titleRef = useRef<HTMLInputElement>(null)
  const primaryRef = useRef<HTMLButtonElement>(null)
  const cancelRef = useRef<HTMLButtonElement>(null)
  // Destinations the streamer sent to sign in again: their row offers "Check
  // again" once they are back. Cleared when the dialog closes.
  const [reconnected, setReconnected] = useState<readonly string[]>([])
  // The privacy step is up: a YouTube destination goes live Unlisted or
  // Private, and the streamer has pressed Go live once.
  const [privacyConfirmOpen, setPrivacyConfirmOpen] = useState(false)
  // Plan 255 D15: the SRT Camera's ask is up for this path, and the facts
  // ("Go live anyway") the streamer accepted while the dialog is open.
  const [srtAskPath, setSrtAskPath] = useState<GoOnPath | null>(null)
  const [srtAccepted, setSrtAccepted] = useState<readonly string[]>([])
  const srtInput = useSrtInput()
  const [wasOpen, setWasOpen] = useState(open)
  if (open !== wasOpen) {
    setWasOpen(open)
    if (!open) {
      setReconnected([])
      setPrivacyConfirmOpen(false)
      setSrtAskPath(null)
      setSrtAccepted([])
    }
  }

  // The livestream this Go Live sends: the saved destinations minus the ones
  // left out of it (B-8). The advice below describes this one, so a left-out
  // vertical or Instagram destination is never mentioned.
  const excludedIds = excludedTargets.map((target) => target.id)
  const sentStreaming = streamingWithoutTargets(captureConfig.streaming, excludedIds)
  const sentCapture =
    sentStreaming === captureConfig.streaming
      ? captureConfig
      : { ...captureConfig, streaming: sentStreaming }
  const simulcast = simulcastArmed(sentCapture)
  const verticalUnsupported = verticalLegUnsupported(
    simulcast,
    streamOutputTopologyPreflight.state === 'ready'
      ? streamOutputTopologyPreflight.result.effectiveBridgeOutput
      : null
  )

  // D13 (plan 164): every overlay switch pair this session cannot honour,
  // said before start. The auxiliary leg is the topology's, never an
  // overlay's: the vertical leg when simulcast is armed, a split stream leg
  // when the output check proved one, else the one shared encode. Banners
  // that are showing count as one item, "Banners" (plan 186).
  const overlayNotices = overlayAndBannerStartNotices(
    {
      recordEnabled: captureConfig.recordEnabled,
      streamEnabled: true,
      auxLeg: simulcast
        ? 'vertical-simulcast'
        : captureConfig.recordEnabled &&
            !streamSharedEncodeFallbackVideo &&
            (streamOutputTopologyPreflight.state !== 'ready' ||
              streamOutputTopologyPreflight.result.outputRoles.includes('stream'))
          ? 'stream'
          : 'none'
    },
    overlayLayout,
    banners
  )
  // What the finished check and this computer's measurement say about the
  // stream as configured, before anything starts.
  const streamPerformanceAdvice =
    streamOutputTopologyPreflight.state === 'ready' && !simulcast
      ? adviseStreamPerformance({
          streamVideo: streamOutputTopologyPreflight.result.streamProfile,
          encodeBackend: streamOutputTopologyPreflight.result.effectiveEncodeBackend,
          streaming: sentStreaming,
          state: performanceCheck
        })
      : null
  // What the primary waits on, in one pure function an agent's `go_live`
  // shares (plan 209 S10), so a Go Live without this dialog refuses exactly
  // what the dialog holds back.
  const {
    sentTargets,
    hasScheduledTargets,
    hasInstantTargets,
    instantYouTube,
    view,
    entitlementBlocker,
    blocked,
    nonPublicYouTube
  } = goLiveConfirmGate({
    preflight,
    draft,
    sentStreaming,
    captionsReadiness,
    entitlementGate,
    verticalLegUnsupported: verticalUnsupported
  })
  const canConfirm = !pending && Boolean(preflight) && !blocked
  const canContinuePartial =
    !pending && !entitlementBlocker && !captionsReadiness.blocksStart && Boolean(partialSetup)
  const confirmAccelerator = shortcutAccelerator('go-live-confirm')
  // A YouTube destination going live Unlisted or Private asks once more
  // (owner report, 2026-11-12), naming it and its privacy. Public goes live.
  const privacyCopy = nonPublicYouTube.length ? goLivePrivacyConfirmCopy(nonPublicYouTube) : null
  const confirm = (): void => {
    if (!canConfirm) return
    if (privacyCopy) setPrivacyConfirmOpen(true)
    else goOn('confirm')
  }
  // Plan 255 D15: the one place the dialog goes on, after
  // every other step. The SRT Camera's ask wraps it: when the destinations
  // this path streams show the camera without a signal, and "Go live
  // anyway" was not accepted for these same facts while the dialog is open.
  // With the SRT input off or a signal, it goes on at once.
  // In an open talk show the cloud streams the Show stage, not this camera.
  const srtFacts = (path: GoOnPath): string | null =>
    talkShowRoomOpen
      ? null
      : goLiveSrtAskFacts(
          srtInput.state,
          path === 'partial' && partialSetup
            ? { ...sentCapture, streaming: partialSetup.streaming }
            : sentCapture,
          sceneOnStream ?? undefined,
          goLiveMainScene
        )
  const goOn = (path: GoOnPath, accepted: readonly string[] = srtAccepted): void => {
    const facts = srtFacts(path)
    if (facts !== null && !accepted.includes(facts)) {
      setSrtAskPath(path)
      return
    }
    setSrtAskPath(null)
    if (path === 'partial') onContinuePartial(facts !== null)
    else onConfirm(facts !== null)
  }
  // The signal came back while the ask was up. Back to the
  // dialog without going live; the next Go live goes straight through.
  if (srtAskPath !== null && srtFacts(srtAskPath) === null) setSrtAskPath(null)
  const goLiveAnyway = (): void => {
    if (!srtAskPath) return
    const facts = srtFacts(srtAskPath)
    const accepted = facts === null ? srtAccepted : [...srtAccepted, facts]
    setSrtAccepted(accepted)
    goOn(srtAskPath, accepted)
  }

  // ⌘↵ is the primary, wherever focus is in the dialog (B-14). While the
  // privacy step is up its keys are its own: ⌘↵ never answers it, and its
  // focused "Change privacy" takes a plain Enter.
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (event.key !== 'Enter' || !isCommandKey(event, platform)) return
    if (privacyConfirmOpen || srtAskPath) return
    event.preventDefault()
    if (event.repeat) return
    if (partialSetup) {
      if (canContinuePartial) goOn('partial')
    } else {
      confirm()
    }
  }

  // The first focus is the title, else the primary, never a button that
  // changes a destination (B-14): with all three disabled, focus stays put.
  const firstFocus = (): HTMLElement | false => {
    for (const element of [titleRef.current, primaryRef.current, cancelRef.current]) {
      if (element && !element.disabled) return element
    }
    return false
  }

  const reconnect = (destination: GoLiveDestinationPreflight): void => {
    onReconnect?.(destination.platform)
    setReconnected((current) =>
      current.includes(destination.targetId) ? current : [...current, destination.targetId]
    )
  }

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onCancel()}>
      <DialogContent
        className="gap-4"
        // Stable hooks for the live lab's CDP driver (plan 178 U6): the
        // dialog says whether a confirmed Go Live is still under way.
        data-pending={pending ? 'true' : 'false'}
        data-phase={phase?.kind}
        data-testid="go-live-dialog"
        size="xl"
        onKeyDown={onKeyDown}
        initialFocus={firstFocus}
      >
        <DialogHeader>
          <DialogTitle>{GO_LIVE_DIALOG_TITLE}</DialogTitle>
          <DialogDescription>
            Check your destinations and stream details before Videorc starts the livestream.
          </DialogDescription>
        </DialogHeader>

        <DialogBody>
          <div className="flex flex-col gap-5">
            {hasInstantTargets ? (
              <section
                aria-label="Stream details"
                className="flex flex-col gap-2"
                data-testid="go-live-details"
              >
                <SectionLabel as="h3">Stream details</SectionLabel>
                <BroadcastInfoFields
                  disabled={pending || !draft}
                  idPrefix="go-live"
                  privacyNote="Twitch, Kick and X are always public."
                  titleRef={titleRef}
                  titleRequired
                  value={{
                    title: draft?.title ?? '',
                    description: draft?.description ?? '',
                    // What YouTube gets: its customised override, else the
                    // draft's privacy, else Private (the backend's default).
                    privacy: instantYouTube ? effectiveInstantYouTubePrivacy(draft) : undefined
                  }}
                  onChange={(patch) =>
                    onPatchDraft({
                      ...(patch.title !== undefined ? { title: patch.title } : {}),
                      ...(patch.description !== undefined
                        ? { description: patch.description }
                        : {}),
                      ...(patch.privacy !== undefined
                        ? instantYouTubePrivacyPatch(draft, patch.privacy)
                        : {})
                    })
                  }
                />
              </section>
            ) : null}

            <section aria-label="Destinations" className="flex flex-col gap-2">
              <div className="flex items-center justify-between gap-3">
                <SectionLabel as="h3">Destinations</SectionLabel>
                {view.summary ? (
                  <StatusBadge
                    tone={view.destinationsReady ? 'good' : 'warn'}
                    value={view.summary}
                  />
                ) : null}
              </div>
              {hasScheduledTargets ? (
                <Alert>
                  <AlertDescription>
                    A scheduled event starts now, even if its time is earlier or later.
                    {hasInstantTargets
                      ? ' The stream details above go to the other destinations.'
                      : ''}
                  </AlertDescription>
                </Alert>
              ) : null}
              {view.destinations.length || excludedTargets.length ? (
                <GroupedList data-testid="go-live-destinations">
                  {view.destinations.map((row) => (
                    <GoLiveDestinationRow
                      key={row.destination.targetId}
                      nonPublic={nonPublicYouTube.find(
                        (entry) => entry.targetId === row.destination.targetId
                      )}
                      pending={pending}
                      reconnected={reconnected.includes(row.destination.targetId)}
                      scheduledFallback={sentTargets.find(
                        (target) => target.id === row.destination.targetId
                      )}
                      view={row}
                      onRecheck={onRecheck}
                      onReconnect={onReconnect ? reconnect : undefined}
                      onResolveBlocker={onResolveBlocker}
                    />
                  ))}
                  {excludedTargets.map((target) => (
                    <GoLiveExcludedRow
                      key={target.id}
                      pending={pending}
                      target={target}
                      onInclude={() => onResolveBlocker(target.id, 'include')}
                    />
                  ))}
                </GroupedList>
              ) : (
                <p className="text-sm text-muted-foreground">
                  No destination is on. Turn one on in Destinations → Setup.
                </p>
              )}
            </section>

            {captionsReadiness.kind !== 'disabled' ? (
              <GoLiveCaptionsStatus
                pending={pending}
                readiness={captionsReadiness}
                onContinueWithoutCaptions={onContinueWithoutCaptions}
              />
            ) : null}

            {entitlementBlocker ? (
              <LockAlert
                action={lockAlertAction(unlockActionForGate(entitlementBlocker))}
                reason={entitlementBlocker.reason}
              />
            ) : null}

            {view.generalErrors.length ? (
              <Alert data-testid="go-live-blockers" variant="destructive">
                <AlertTitle>Fix before going live</AlertTitle>
                <AlertDescription>
                  <ul className="grid gap-1">
                    {view.generalErrors.map((message) => (
                      <li key={message}>{message}</li>
                    ))}
                  </ul>
                </AlertDescription>
              </Alert>
            ) : null}

            {view.warnings.length ? (
              <Alert data-testid="go-live-limits" variant="warning">
                <AlertTitle>Chat limits</AlertTitle>
                <AlertDescription>
                  <ul className="grid gap-1">
                    {view.warnings.map((message) => (
                      <li key={message}>{message}</li>
                    ))}
                  </ul>
                </AlertDescription>
              </Alert>
            ) : null}

            {simulcast && !verticalUnsupported ? (
              <GoLiveSimulcastAdvisory streaming={sentStreaming} />
            ) : null}
            <GoLiveProducerReminder streaming={sentStreaming} />

            <GoLiveOutputAdvice
              advice={streamPerformanceAdvice}
              recordEnabled={captureConfig.recordEnabled}
              sharedVideo={streamSharedEncodeFallbackVideo}
            />

            {overlayNotices.length ? (
              <Alert data-videorc-go-live-overlay-notices="">
                <AlertTitle>Overlays this time</AlertTitle>
                <AlertDescription>
                  <ul className="grid gap-1">
                    {overlayNotices.map((notice) => (
                      <li
                        key={`${notice.item}:${notice.notice}`}
                        data-videorc-go-live-overlay-notice={notice.item}
                      >
                        <span className="font-medium text-foreground">
                          {START_NOTICE_LABELS[notice.item]}
                        </span>
                        {' · '}
                        {notice.notice}
                      </li>
                    ))}
                  </ul>
                </AlertDescription>
              </Alert>
            ) : null}

            {partialSetup ? (
              <Alert data-testid="go-live-partial-setup" variant="warning">
                <AlertTitle>Some destinations couldn&apos;t be set up</AlertTitle>
                <AlertDescription className="flex flex-col gap-2">
                  <ul className="grid gap-1.5">
                    {partialSetup.failures.map((failure) => (
                      <li key={failure.targetId} className="flex flex-col gap-1.5">
                        <span>
                          {platformLabel(failure.platform)}: {failure.label}. {failure.message}
                        </span>
                        {failure.fallback === 'manual-rtmp' ? (
                          // Plan 094 (G5): YouTube's API is paused, so the key path
                          // is the way to go live. The destination flips to its
                          // stream key, a saved change; the key itself comes
                          // from YouTube Studio.
                          <span className="flex flex-wrap items-center gap-2">
                            <Button
                              disabled={pending}
                              variant="outline"
                              onClick={() => onResolveBlocker(failure.targetId, 'manual-rtmp')}
                            >
                              Use stream key
                            </Button>
                            <Button
                              className="h-auto p-0 text-xs"
                              variant="link"
                              onClick={() => openExternalUrl(YOUTUBE_STREAM_KEY_URL)}
                            >
                              {YOUTUBE_STREAM_KEY_LINK_LABEL}
                            </Button>
                          </span>
                        ) : null}
                      </li>
                    ))}
                  </ul>
                  <p className="text-xs">Ready: {partialSetup.readyLabels.join(', ')}</p>
                </AlertDescription>
              </Alert>
            ) : null}
          </div>
        </DialogBody>

        <DialogFooter>
          <Button
            ref={cancelRef}
            data-testid="go-live-cancel"
            disabled={pending}
            variant="ghost"
            onClick={onCancel}
          >
            Cancel
          </Button>
          {partialSetup ? (
            <Button
              ref={primaryRef}
              aria-keyshortcuts={shortcutAriaKeys(confirmAccelerator, platform)}
              data-testid="go-live-continue-partial"
              disabled={!canContinuePartial}
              variant="go-live"
              onClick={() => goOn('partial')}
            >
              <LivestreamIcon data-icon="inline-start" weight="fill" />
              {pending
                ? goLivePendingLabel(phase, throughCloud)
                : goLiveOnReadyLabel(partialSetup.readyLabels)}
              {pending ? null : (
                <ShortcutKeys
                  accelerator={confirmAccelerator}
                  className="ml-1"
                  platform={platform}
                />
              )}
            </Button>
          ) : (
            // The primary always says what it does (D3); while something above
            // blocks it, the reason rides on hover and focus, never as its label.
            <DisabledReason reason={!pending && blocked ? GO_LIVE_BLOCKED_REASON : null}>
              <Button
                ref={primaryRef}
                aria-keyshortcuts={shortcutAriaKeys(confirmAccelerator, platform)}
                data-testid="go-live-confirm"
                disabled={!canConfirm}
                variant="go-live"
                onClick={confirm}
              >
                <LivestreamIcon data-icon="inline-start" weight="fill" />
                {pending
                  ? goLivePendingLabel(phase, throughCloud)
                  : goLiveConfirmLabel(preflight?.destinations.length ?? 0)}
                {pending ? null : (
                  <ShortcutKeys
                    accelerator={confirmAccelerator}
                    className="ml-1"
                    platform={platform}
                  />
                )}
              </Button>
            </DisabledReason>
          )}
        </DialogFooter>

        {privacyCopy ? (
          // Nested in the Go Live dialog, so Escape and "Change privacy" come
          // back to it. Its safe answer has focus, so Enter never skips it.
          <ConfirmDialog
            cancelLabel={privacyCopy.cancelLabel}
            confirmLabel={privacyCopy.confirmLabel}
            confirmVariant="default"
            description={privacyCopy.description}
            open={privacyConfirmOpen && canConfirm}
            testId="go-live-privacy"
            title={privacyCopy.title}
            onCancel={() => setPrivacyConfirmOpen(false)}
            onConfirm={() => {
              setPrivacyConfirmOpen(false)
              goOn('confirm')
            }}
          />
        ) : null}
        <ConfirmDialog
          cancelLabel={SRT_NO_SIGNAL_CONFIRM.cancelLabel}
          confirmLabel={SRT_NO_SIGNAL_CONFIRM.confirmLabel}
          confirmVariant="default"
          description={SRT_NO_SIGNAL_CONFIRM.description}
          open={srtAskPath !== null && (srtAskPath === 'partial' ? canContinuePartial : canConfirm)}
          testId="go-live-srt-no-signal"
          title={SRT_NO_SIGNAL_CONFIRM.title}
          onCancel={() => setSrtAskPath(null)}
          onConfirm={goLiveAnyway}
        >
          {/* A sender refused just now says why (D17's line), as context. */}
          {srtInput.state?.status.refusal ? (
            <p className="text-meta text-muted-foreground">{srtInput.state.status.detail}</p>
          ) : null}
        </ConfirmDialog>
      </DialogContent>
    </Dialog>
  )
}

/**
 * What this computer changes about the stream before it starts (plan 090):
 * a step-down to the output it can hold, a warning when nothing held, or the
 * recording matching the stream. Quiet when the saved settings go out as is.
 */
export function GoLiveOutputAdvice({
  advice,
  recordEnabled,
  sharedVideo
}: {
  advice: SoftwareStreamAdvice | null
  recordEnabled: boolean
  sharedVideo: VideoSettings | null
}): ReactElement | null {
  if (advice?.kind === 'below-floor') {
    return (
      <Alert variant="warning">
        <AlertTitle>This computer may not keep up</AlertTitle>
        <AlertDescription>
          Nothing held steady in its performance check, not even {outputLabel(advice.floor)}.
          Viewers will likely see a stuttering picture. Close other apps, or check again in Output.
        </AlertDescription>
      </Alert>
    )
  }
  if (advice?.kind === 'go-live-heavy') {
    return (
      <Alert data-videorc-go-live-output-advice="go-live-heavy" variant="warning">
        <AlertTitle>{outputLabel(advice.requested)} may stutter while live</AlertTitle>
        <AlertDescription>
          Going live takes about twice the work of a recording on this computer, and its performance
          check found no room for that. Viewers may see a stuttering picture.{' '}
          {outputLabel(advice.video)} holds steady.
        </AlertDescription>
      </Alert>
    )
  }
  if (advice?.kind === 'step-down') {
    return (
      <Alert data-videorc-go-live-output-advice={advice.reason}>
        <AlertTitle>Streaming at {outputLabel(advice.video)}</AlertTitle>
        <AlertDescription>
          {advice.reason === 'go-live-headroom' ? (
            <>
              {goLiveStepDownDescription(advice)}
              {recordEnabled ? ' The recording uses it too.' : ''}
            </>
          ) : (
            <>
              This computer can&apos;t encode {outputLabel(advice.requested)} in real time, so this
              session uses the largest output that held steady in its performance check
              {recordEnabled ? ', for the recording too' : ''}. Your saved settings stay as they
              are.
            </>
          )}
        </AlertDescription>
      </Alert>
    )
  }
  if (sharedVideo && recordEnabled) {
    return (
      <Alert>
        <AlertTitle>Recording will match the stream</AlertTitle>
        <AlertDescription>
          This computer can&apos;t encode a separate recording while streaming, so both use{' '}
          {formatVideoQuality(sharedVideo, { bitrate: true })} for this session.
        </AlertDescription>
      </Alert>
    )
  }
  return null
}

/**
 * Captions for this livestream: a quiet row when ready, advice when skipped
 * for this livestream, and a blocker with its one-livestream way out.
 */
export function GoLiveCaptionsStatus({
  readiness,
  pending,
  onContinueWithoutCaptions
}: {
  readiness: GoLiveCaptionsReadiness
  pending: boolean
  onContinueWithoutCaptions: () => void
}): ReactElement {
  if (readiness.kind === 'blocked') {
    return (
      <Alert data-testid="go-live-captions" variant="destructive">
        <AlertTitle>Captions can&apos;t start</AlertTitle>
        <AlertDescription className="flex flex-col items-start gap-2">
          <span>{readiness.description}</span>
          <Button
            data-testid="go-live-captions-skip"
            disabled={pending}
            variant="outline"
            onClick={onContinueWithoutCaptions}
          >
            Go live without captions
          </Button>
        </AlertDescription>
      </Alert>
    )
  }
  if (readiness.kind === 'skipped') {
    return (
      <Alert data-testid="go-live-captions">
        <AlertTitle>No captions this time</AlertTitle>
        <AlertDescription>{readiness.description}</AlertDescription>
      </Alert>
    )
  }
  return (
    <GroupedList data-testid="go-live-captions">
      <section className="flex flex-col">
        <ListRow
          className="h-auto min-h-10 py-1.5"
          icon={<CaptionsIcon className="size-4 text-muted-foreground" weight="duotone" />}
          title="Captions"
        >
          <StatusBadge tone={readiness.kind === 'ready' ? 'good' : 'neutral'} value="Ready" />
        </ListRow>
        <p className="pr-3 pb-3 pl-10.5 text-xs text-muted-foreground">{readiness.description}</p>
      </section>
    </GroupedList>
  )
}

function openExternalUrl(url: string): void {
  const opener = window.videorc?.openOAuthUrl
  if (opener) {
    void opener(url)
    return
  }

  window.open(url, '_blank', 'noopener,noreferrer')
}

/**
 * One destination (plan 174 S3.4, B-12 and D-7): the platform tile, its
 * name, the account (or "Stream key") as context, one status chip; under it
 * the scheduled event, what it needs, its chat, and its fixes. "Go live
 * without {name}" is for this livestream only (B-8); "Use stream key" (S2.2's
 * one name for that fix) is a saved change; "Reconnect {platform}…" signs in
 * again, then "Check again" asks the backend once more.
 */
export function GoLiveDestinationRow({
  view,
  pending,
  nonPublic,
  reconnected = false,
  scheduledFallback,
  onResolveBlocker,
  onReconnect,
  onRecheck
}: {
  view: GoLiveDestinationView
  pending: boolean
  /** This YouTube destination goes live Unlisted or Private. */
  nonPublic?: NonPublicYouTubeDestination
  /** The streamer was sent to sign in again: offer "Check again". */
  reconnected?: boolean
  /** The saved target, for a scheduled event the preflight didn't echo. */
  scheduledFallback?: StreamTargetSettings
  onResolveBlocker: (targetId: string, resolution: GoLiveResolution) => void
  onReconnect?: (destination: GoLiveDestinationPreflight) => void
  onRecheck?: () => void
}): ReactElement {
  useLocalTime()
  const { destination, ready, problem } = view
  const titleId = useId()
  const oauth = destination.authMode === 'oauth'
  const scheduledTitle = destination.scheduled?.title ?? scheduledFallback?.scheduledEventTitle
  const scheduledStart = destination.scheduled?.startUtc ?? scheduledFallback?.scheduledStartUtc
  // X broadcasts carry no visibility; only YouTube shows one.
  const scheduledPrivacy =
    destination.platform === 'youtube'
      ? (destination.scheduled?.privacy ?? scheduledFallback?.scheduledPrivacy)
      : undefined
  const scheduled =
    destination.scheduled || scheduledFallback?.scheduledEventId
      ? [
          scheduledTitle ? `Scheduled: ${scheduledTitle}` : 'Scheduled event',
          scheduledPrivacy ? capitalize(scheduledPrivacy) : undefined,
          scheduledStart ? formatLocal(Date.parse(scheduledStart), LOCAL_DATE_TIME) : undefined
        ]
          .filter(Boolean)
          .join(' · ')
      : null
  const canSignIn = oauth && SIGN_IN_PLATFORMS.has(destination.platform)

  return (
    <section
      aria-labelledby={titleId}
      className="flex flex-col"
      data-ready={ready}
      data-slot="go-live-destination"
      data-target-id={destination.targetId}
      data-testid="go-live-destination"
    >
      <ListRow
        className="h-auto min-h-10 py-1.5"
        // How it connects, in the Destinations page's words: the account it
        // signs in with, or its stream key (plan 174 S2.2, D-7).
        context={oauth ? (destination.accountLabel ?? 'Sign in') : 'Stream key'}
        icon={<PlatformGlyph platform={destination.platform} />}
        title={<span id={titleId}>{destinationLabel(destination.label)}</span>}
      >
        <StatusBadge tone={ready ? 'good' : 'warn'} value={ready ? 'Ready' : 'Needs attention'} />
      </ListRow>
      <div
        className="flex min-w-0 flex-col gap-2 pr-3 pb-3 pl-13"
        data-slot="go-live-destination-body"
      >
        {scheduled ? <p className="text-xs text-muted-foreground">{scheduled}</p> : null}
        {/* A scheduled row already names its event's privacy above. */}
        {nonPublic && !nonPublic.scheduled ? (
          <p className="text-xs text-muted-foreground" data-slot="go-live-destination-privacy">
            {nonPublicPrivacyLine(nonPublic.privacy)}
          </p>
        ) : null}
        {!ready && problem ? <p className="text-xs text-foreground">{problem}</p> : null}
        <GoLiveCommentsStatus
          message={destination.chatMessage}
          read={destination.chatRead}
          write={destination.chatWrite}
          onSignInToVideorc={beginVideorcSignIn}
        />
        {!ready ? (
          <div className="flex flex-wrap gap-2">
            {canSignIn && onReconnect ? (
              reconnected && onRecheck ? (
                <Button disabled={pending} variant="outline" onClick={onRecheck}>
                  Check again
                </Button>
              ) : (
                <Button
                  disabled={pending}
                  variant="outline"
                  onClick={() => onReconnect(destination)}
                >
                  {destination.accountLabel ? 'Reconnect' : 'Connect'}{' '}
                  {platformLabel(destination.platform)}…
                </Button>
              )
            ) : null}
            {oauth ? (
              <Button
                disabled={pending}
                variant="outline"
                onClick={() => onResolveBlocker(destination.targetId, 'manual-rtmp')}
              >
                Use stream key
              </Button>
            ) : null}
            <Button
              data-testid="go-live-destination-exclude"
              disabled={pending}
              variant="outline"
              onClick={() => onResolveBlocker(destination.targetId, 'exclude')}
            >
              Go live without {destinationLabel(destination.label)}
            </Button>
          </div>
        ) : null}
      </div>
    </section>
  )
}

/** A destination left out of this livestream (B-8): it stays on in Destinations. */
export function GoLiveExcludedRow({
  target,
  pending,
  onInclude
}: {
  target: StreamTargetSettings
  pending: boolean
  onInclude: () => void
}): ReactElement {
  const titleId = useId()
  return (
    <section
      aria-labelledby={titleId}
      className="flex flex-col"
      data-slot="go-live-excluded"
      data-target-id={target.id}
      data-testid="go-live-excluded"
    >
      <ListRow
        className="h-auto min-h-10 py-1.5"
        context={target.authMode === 'oauth' ? (target.accountLabel ?? 'Sign in') : 'Stream key'}
        icon={<PlatformGlyph platform={target.platform} />}
        title={<span id={titleId}>{target.label}</span>}
      >
        <StatusBadge tone="neutral" value="Left out" />
      </ListRow>
      <div className="flex min-w-0 flex-wrap items-center gap-2 pr-3 pb-3 pl-13">
        <p className="min-w-0 flex-1 text-xs text-muted-foreground">{GO_LIVE_EXCLUDED_NOTE}</p>
        <Button
          data-testid="go-live-include"
          disabled={pending}
          variant="outline"
          onClick={onInclude}
        >
          Add back
        </Button>
      </div>
    </section>
  )
}

const READ_TONE: Record<CommentsReadState, StatusTone> = {
  ready: 'good',
  connecting: 'neutral',
  'waiting-for-broadcast-context': 'neutral',
  ended: 'neutral',
  failed: 'error',
  unavailable: 'neutral',
  'needs-sign-in': 'neutral',
  // Plan 215 A2: the relay waits on the Videorc account; attention, not a failure.
  'needs-videorc-sign-in': 'warn'
}

const WRITE_TONE: Record<CommentsWriteState, StatusTone> = {
  ready: 'good',
  'missing-scope': 'warn',
  'read-only': 'neutral',
  failed: 'error',
  unavailable: 'neutral'
}

/**
 * What chat can do on a destination: read, send, and why not. When the
 * relay waits on the Videorc sign-in (plan 215 A2), Sign in is the fix and
 * sits right here: the stream itself still goes live.
 */
export function GoLiveCommentsStatus({
  read,
  write,
  message,
  onSignInToVideorc
}: {
  read: CommentsReadState
  write: CommentsWriteState
  message: string
  onSignInToVideorc?: () => void
}): ReactElement {
  return (
    <div className="flex flex-col gap-1.5">
      <div aria-label="Chat read and send status" className="flex flex-wrap gap-1.5" role="group">
        <StatusBadge label="Read" tone={READ_TONE[read]} value={commentsReadLabel(read)} />
        <StatusBadge label="Send" tone={WRITE_TONE[write]} value={commentsWriteLabel(write)} />
      </div>
      {message ? <p className="text-xs text-muted-foreground">{message}</p> : null}
      {read === 'needs-videorc-sign-in' && onSignInToVideorc ? (
        <div className="flex flex-wrap gap-2">
          <Button type="button" variant="outline" onClick={onSignInToVideorc}>
            Sign in to Videorc
          </Button>
        </div>
      ) : null}
    </div>
  )
}

function commentsReadLabel(state: CommentsReadState): string {
  switch (state) {
    case 'ready':
      return 'Ready'
    case 'connecting':
      return 'Connecting'
    case 'waiting-for-broadcast-context':
      return 'After publish'
    case 'ended':
      return 'Ended'
    case 'failed':
      return 'Failed'
    case 'unavailable':
      return 'Unavailable'
    case 'needs-sign-in':
      return 'Needs Sign in'
    case 'needs-videorc-sign-in':
      return 'Needs Videorc sign-in'
  }
}

function commentsWriteLabel(state: CommentsWriteState): string {
  switch (state) {
    case 'ready':
      return 'Ready'
    case 'missing-scope':
      return 'Reconnect to send'
    case 'read-only':
      return 'Read-only'
    case 'failed':
      return 'Failed'
    case 'unavailable':
      return 'Unavailable'
  }
}

function capitalize(word: string): string {
  return word.charAt(0).toUpperCase() + word.slice(1)
}

// Dual-orientation sessions double the encode count and the upstream
// bandwidth: advice, never a block (per-target dropped-frame status is the
// honest live signal). `streaming` is what this Go Live sends (left-out
// destinations already off).
function GoLiveSimulcastAdvisory({ streaming }: { streaming: StreamingSettings }): ReactElement {
  const enabled = streaming.targets.filter(
    (target) => target.enabled && streaming.enabledTargetIds.includes(target.id)
  )
  const totalKbps = enabled.reduce(
    (sum, target) => sum + (target.outputBitrateKbps ?? streaming.defaultBitrateKbps),
    0
  )
  const mbps = Math.max(1, Math.round(totalKbps / 1000))
  return (
    <Alert>
      <AlertTitle>Streaming both orientations</AlertTitle>
      <AlertDescription>
        The horizontal scene streams to your landscape destinations while the saved vertical scene
        streams to the vertical ones, about {mbps} Mbps upstream across all legs.
      </AlertDescription>
    </Alert>
  )
}

// Facebook (with a stream key) and Instagram publish from their Live
// Producer, not from Videorc, so the step belongs AT Go Live time. Any
// orientation (plan 206): it used to sit in the both-orientations advice,
// which a horizontal-only Facebook session never shows.
const LIVE_PRODUCER_STEPS: ReadonlyArray<{ platform: StreamPlatform; step: string }> = [
  {
    platform: 'facebook',
    step: 'Facebook: once Videorc starts sending, press “Go live” in Facebook Live Producer to publish the stream.'
  },
  {
    platform: 'instagram',
    step: 'Instagram: once Videorc starts sending, press “Go live” in Instagram Live Producer to publish the stream to your profile.'
  }
]

function GoLiveProducerReminder({
  streaming
}: {
  streaming: StreamingSettings
}): ReactElement | null {
  const steps = LIVE_PRODUCER_STEPS.filter(({ platform }) =>
    streaming.targets.some(
      (target) =>
        target.platform === platform &&
        target.authMode === 'manual-rtmp' &&
        target.enabled &&
        streaming.enabledTargetIds.includes(target.id)
    )
  )
  if (!steps.length) return null
  return (
    <Alert data-testid="go-live-producer-reminder">
      <AlertTitle>Publish in Live Producer</AlertTitle>
      <AlertDescription className="flex flex-col gap-1">
        {steps.map(({ platform, step }) => (
          <span key={platform}>{step}</span>
        ))}
      </AlertDescription>
    </Alert>
  )
}
