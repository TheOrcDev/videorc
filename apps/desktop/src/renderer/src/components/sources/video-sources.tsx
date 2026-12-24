import { CameraIcon, DisplayIcon } from '@/components/icons'
import type { ReactElement, ReactNode } from 'react'

import { GroupedList } from '@/components/list-row'
import { DevicePicker } from '@/components/device-picker'
import { PanelSection } from '@/components/panel-section'
import { SourceFacts, SourceItem } from '@/components/sources/source-item'
import { SrtCameraFields } from '@/components/sources/srt-camera-fields'
import { SourceSwitchStatus } from '@/components/studio/source-switch-status'
import { Alert, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Switch } from '@/components/ui/switch'
import { useCameraLowLight } from '@/hooks/use-camera-low-light'
import { useSrtInput } from '@/hooks/use-srt-input'
import { useStudioCore, useStudioDiagnostics, useStudioPreview } from '@/hooks/use-studio'
import type { Device, DeviceList, SourceSelection } from '@/lib/backend'
import { cameraFormatShortfall, cameraFormatShortfallMessage } from '@/lib/camera-format-shortfall'
import {
  buildCameraSources,
  buildCaptureSources,
  capturePickerDevices,
  isWindowsScreenSourceId,
  sourceStandIn
} from '@/lib/capture'
import { openScenes } from '@/lib/scene-add-request'
import { layoutShowsScreen } from '@/lib/scenes'
import { cameraFacts, screenFacts } from '@/lib/source-facts'
import { isSrtCameraId, srtCameraFacts, srtCameraSourceStatus } from '@/lib/srt-input-view'
import { screenShareLostStatus } from '@/lib/screen-share-recovery'
import { selectedDeviceStatus, videoSourceStatus, type SourceStatus } from '@/lib/source-status'
import { systemAccessRows } from '@/lib/system-access'

// Plan 173: the Sources page's Video column, Screen and Camera, each one
// SourceItem in one grouped list. What the column says about a source comes
// from the preview pipeline right now (status chip, facts line). A missing
// permission is the page's alert with its fix (plan 174 S3.8,
// `source-permission-alerts.tsx`); the screen picker stays locked while
// nothing can be captured at all.
//
// Plan 231 D2: every scene keeps its own screen, so the Screen picker here
// changes the screen of the scene on stream, and its row says so, with the
// way to Studio's Scenes section, the home of scenes (D8).

/** The scene the Screen picker changes: the one on stream. */
export interface ScreenScene {
  name: string
  /** Whether its layout draws the screen (Camera only doesn't). */
  showsScreen: boolean
}

/**
 * Sources → Screen's line (D2, D8): the scene on stream, whose screen the
 * picker changes. A scene whose layout draws no screen (Camera only) says so:
 * the capture still running under it (D18) isn't its screen.
 */
export function screenSceneLine(scene: ScreenScene): string {
  return scene.showsScreen
    ? `Shown by “${scene.name}”, the scene on stream. Each scene keeps its own screen.`
    : `“${scene.name}”, the scene on stream, shows no screen. Each scene keeps its own screen.`
}

export interface VideoSourcesViewProps {
  sessionActive: boolean
  discoveryPending: boolean
  screen: {
    devices: Device[]
    value?: string
    selectedName?: string
    /** The selected capture device from the whole list (the picker hides some). */
    selectedDevice?: Device
    allowNone: boolean
    disabled: boolean
    status: SourceStatus | null
    facts: string | null
    switchStatus?: ReactNode
    /** The scene on stream, whose screen this is (D2), or null before the library is read. */
    scene?: ScreenScene | null
    /** Studio's Scenes section, the home of scenes (D8). */
    onOpenScenes?: () => void
    onChange: (captureId: string | undefined) => void
  }
  camera: {
    devices: Device[]
    value?: string
    selectedName?: string
    disabled: boolean
    status: SourceStatus | null
    facts: string | null
    /** The format shortfall message (plan 024 S5): an Alert in place of the facts line. */
    shortfall: string | null
    switchStatus?: ReactNode
    onChange: (cameraId: string | undefined) => void
    /**
     * Issue #1066: the camera's low-light compensation, where Videorc can set
     * it (a Windows camera with the control); null hides the switch.
     */
    lowLight?: { checked: boolean; disabled: boolean; onChange: (on: boolean) => void } | null
    /** Plan 255: the SRT Camera's own settings; the row shows them only
     * while the SRT Camera is the picked camera. */
    srtFields?: ReactNode
  }
  /** Development builds only: the deterministic synthetic screen. */
  synthetic: { checked: boolean; disabled: boolean; onChange: (on: boolean) => void } | null
}

/** The Video column from props, so the tests render it without the studio. */
export function VideoSourcesView({
  sessionActive,
  discoveryPending,
  screen,
  camera,
  synthetic
}: VideoSourcesViewProps): ReactElement {
  return (
    <PanelSection
      description={
        sessionActive
          ? 'What people see. A new source takes over once it sends fresh frames.'
          : 'What people see.'
      }
      title="Video"
    >
      <GroupedList>
        <SourceItem
          disabled={screen.disabled}
          icon={DisplayIcon}
          id="screen"
          status={screen.status}
          title="Screen"
        >
          <DevicePicker
            description={screen.switchStatus}
            devices={screen.devices}
            disabled={screen.disabled}
            discoveryPending={discoveryPending}
            groupByKind
            kind="capture"
            label="Screen / window"
            labelHidden
            noneLabel={screen.allowNone ? 'None' : undefined}
            searchable
            selectedDevice={screen.selectedDevice}
            selectedName={screen.selectedName}
            statusInTrigger={false}
            value={screen.value}
            onChange={screen.onChange}
          />
          {screen.facts ? <SourceFacts>{screen.facts}</SourceFacts> : null}
          {/* Whose screen this is (D2), and the way to scenes' home (D8):
              the action keeps the line's end, however the words wrap. A real
              button, never a text link (owner, 2026-11-27). */}
          {screen.scene ? (
            <p
              className="flex items-baseline justify-between gap-3 text-xs text-muted-foreground"
              data-slot="screen-scene"
            >
              <span className="min-w-0">{screenSceneLine(screen.scene)}</span>
              {screen.onOpenScenes ? (
                <Button
                  className="shrink-0 text-foreground"
                  size="xs"
                  variant="outline"
                  onClick={screen.onOpenScenes}
                >
                  Open Scenes
                </Button>
              ) : null}
            </p>
          ) : null}
          {synthetic ? (
            <div className="flex items-center justify-between gap-3">
              <span className="flex min-w-0 flex-col">
                <span className="text-xs font-medium text-foreground">
                  Synthetic diagnostic source
                </span>
                <span className="text-xs text-muted-foreground">
                  Development only. A frame-number and timecode screen for regression tests.
                </span>
              </span>
              <Switch
                aria-label="Synthetic diagnostic source"
                checked={synthetic.checked}
                data-videorc-synthetic-source-toggle
                disabled={synthetic.disabled}
                size="sm"
                onCheckedChange={synthetic.onChange}
              />
            </div>
          ) : null}
        </SourceItem>
        <SourceItem
          disabled={camera.disabled}
          icon={CameraIcon}
          id="camera"
          status={camera.status}
          title="Camera"
        >
          <DevicePicker
            description={camera.switchStatus}
            devices={camera.devices}
            disabled={camera.disabled}
            discoveryPending={discoveryPending}
            kind="camera"
            label="Camera"
            labelHidden
            noneLabel="Off"
            selectedName={camera.selectedName}
            statusInTrigger={false}
            value={camera.value}
            onChange={camera.onChange}
          />
          {/* Q024 S5: a capture camera (a Cam Link mirroring 4K@25 PAL) whose
              only format can't meet the requested rate used to fall back
              silently; the mismatch replaces the facts line. */}
          {camera.shortfall ? (
            <Alert data-videorc-camera-shortfall="" variant="warning">
              <AlertTitle>{camera.shortfall}</AlertTitle>
            </Alert>
          ) : camera.facts ? (
            <SourceFacts>{camera.facts}</SourceFacts>
          ) : null}
          {camera.lowLight ? (
            <div className="flex items-center justify-between gap-3">
              <span className="flex min-w-0 flex-col">
                <span className="text-xs font-medium text-foreground">Low-light compensation</span>
                <span className="text-xs text-muted-foreground">
                  Brightens a dark picture, but the camera may drop to half its frame rate.
                </span>
              </span>
              <Switch
                aria-label="Low-light compensation"
                checked={camera.lowLight.checked}
                data-videorc-camera-low-light-toggle
                disabled={camera.lowLight.disabled}
                size="sm"
                onCheckedChange={camera.lowLight.onChange}
              />
            </div>
          ) : null}
          {isSrtCameraId(camera.value) ? camera.srtFields : null}
        </SourceItem>
      </GroupedList>
    </PanelSection>
  )
}

/**
 * What a missing permission means for the Video column: the screen picker
 * locks while nothing can be captured, and the camera's chip says it needs
 * permission. The page's alerts (`source-permission-alerts.tsx`) read it too.
 */
export function videoPermissionState({
  systemAccessContext,
  deviceList,
  platform,
  mediaAccess
}: {
  systemAccessContext?: import('@/lib/system-access').SystemAccessContext
  deviceList: DeviceList
  platform: Parameters<typeof systemAccessRows>[0]['platform']
  mediaAccess: Parameters<typeof systemAccessRows>[0]['mediaAccess']
}): {
  screenPermissionRequired: boolean
  screenLocked: boolean
  cameraPermissionRequired: boolean
} {
  const captureDevices = capturePickerDevices(deviceList.devices)
  const cameraAccess = systemAccessRows({
    ...systemAccessContext,
    deviceList,
    audioMeter: null,
    platform,
    mediaAccess
  }).find((row) => row.id === 'camera')
  return {
    // Screen Recording: any capture device waiting on it raises the alert (as
    // before); the picker locks only when nothing can be captured at all.
    screenPermissionRequired: captureDevices.some(
      (device) => device.status === 'permission-required'
    ),
    screenLocked:
      captureDevices.length > 0 &&
      captureDevices.every((device) => device.status === 'permission-required'),
    // The camera picker never locks (plan 174 S3.8): choosing a camera is
    // one way the system asks, Off must stay reachable, and the alert for a
    // chosen camera carries the fix.
    cameraPermissionRequired:
      !cameraAccess?.checking &&
      (cameraAccess?.state === 'first-use' ||
        cameraAccess?.state === 'not-granted' ||
        cameraAccess?.state === 'waiting')
  }
}

/** The Video column, wired to the studio. */
export function VideoSources(): ReactElement {
  const {
    deviceList,
    captureConfig,
    setCaptureConfig,
    isSessionActive,
    layoutSwitchPending,
    sourceDeviceSwitchPending,
    switchSourceDeviceLive,
    sourceSwitchReason,
    allowCaptureNone,
    runtimeInfo,
    mediaAccess,
    systemAccessContext,
    wsStatus,
    requestCameraLowLight,
    savedScenes,
    activeSavedSceneId
  } = useStudioCore()
  const { previewCameraStatus, previewCameraLowFrameRate, previewScreenStatus } = useStudioPreview()
  const { diagnosticStats } = useStudioDiagnostics()
  const sources = captureConfig.sources
  const captureDevices = capturePickerDevices(deviceList.devices)
  const cameras = deviceList.devices.filter((device) => device.kind === 'camera')
  // Plan 213 E1: the picker shows what is in use; with nothing standing in,
  // it shows the pick itself as the device that is gone.
  const cameraStandIn = sourceStandIn(sources, 'camera', deviceList.devices)
  const captureStandIn = sourceStandIn(sources, 'capture', deviceList.devices)
  const selectedCameraId = sources.cameraId ?? sources.wantedCameraId
  const selectedCaptureId =
    sources.screenId ?? sources.windowId ?? sources.wantedWindowId ?? sources.wantedScreenId

  const { screenLocked, cameraPermissionRequired: anyCameraPermissionRequired } =
    videoPermissionState({
      systemAccessContext,
      deviceList,
      platform: runtimeInfo?.platform,
      mediaAccess
    })
  // Plan 255: the SRT Camera is a network stream; it needs no camera grant,
  // and its facts line is its status (D17).
  const srtInput = useSrtInput()
  const srtCameraSelected = isSrtCameraId(selectedCameraId)
  const cameraPermissionRequired = anyCameraPermissionRequired && !srtCameraSelected

  const shortfall = sources.cameraId ? cameraFormatShortfall(diagnosticStats) : null
  const {
    state: cameraLowLight,
    pending: cameraLowLightPending,
    setCompensation: setCameraLowLight
  } = useCameraLowLight({
    cameraId: sources.cameraId,
    connected: wsStatus === 'connected',
    request: requestCameraLowLight
  })
  // Issue #1066: only the answer for the camera in use counts.
  const lowLight =
    sources.cameraId && cameraLowLight?.cameraId === sources.cameraId && cameraLowLight.supported
      ? cameraLowLight
      : null

  // D2: the Screen pick below changes this scene's screen.
  const sceneOnStream = savedScenes.find((scene) => scene.id === activeSavedSceneId)

  const switchCapture = (captureId: string | undefined): void => {
    const next: SourceSelection = buildCaptureSources(sources, captureDevices, captureId)
    void switchSourceDeviceLive('capture', next)
  }
  const switchCamera = (cameraId: string | undefined): void => {
    void switchSourceDeviceLive('camera', buildCameraSources(sources, cameras, cameraId))
  }

  // Plan 255: the SRT Camera's pacer keeps its pipeline busy, so its badge
  // follows the SRT signal instead (live QA, 2026-11-15).
  const cameraPipelineStatus = videoSourceStatus({
    kind: 'camera',
    selected: Boolean(selectedCameraId),
    switching: sourceDeviceSwitchPending === 'camera',
    device: cameraPermissionRequired
      ? 'permission-required'
      : selectedDeviceStatus(deviceList.devices, selectedCameraId),
    preview: previewCameraStatus,
    // The camera in use: a stand-in is the one that may send nothing.
    name: sources.cameraName,
    standIn: cameraStandIn,
    lowFrameRate: previewCameraLowFrameRate,
    lowLightCompensation: lowLight?.compensation
  })

  return (
    <VideoSourcesView
      camera={{
        devices: cameras,
        value: selectedCameraId,
        selectedName: sources.cameraName ?? sources.wantedCameraName,
        disabled: Boolean(sourceSwitchReason('camera') || layoutSwitchPending),
        status: srtCameraSelected
          ? srtCameraSourceStatus(srtInput.state, cameraPipelineStatus)
          : cameraPipelineStatus,
        // Facts describe the selected source only (the synthetic screen and a
        // camera turned Off leave the picker saying None or Off).
        facts: srtCameraSelected
          ? srtCameraFacts(srtInput.state)
          : sources.cameraId
            ? cameraFacts(previewCameraStatus)
            : null,
        shortfall: shortfall ? cameraFormatShortfallMessage(shortfall) : null,
        switchStatus: <SourceSwitchStatus kind="camera" />,
        onChange: switchCamera,
        lowLight: lowLight
          ? {
              checked: lowLight.compensation,
              disabled: wsStatus !== 'connected' || cameraLowLightPending,
              onChange: (on) => void setCameraLowLight(on)
            }
          : null,
        srtFields: <SrtCameraFields />
      }}
      discoveryPending={wsStatus !== 'connected'}
      screen={{
        devices: captureDevices,
        value: selectedCaptureId,
        selectedName:
          sources.screenName ??
          sources.windowName ??
          sources.wantedWindowName ??
          sources.wantedScreenName,
        selectedDevice: deviceList.devices.find((device) => device.id === selectedCaptureId),
        allowNone: allowCaptureNone,
        disabled: screenLocked || Boolean(sourceSwitchReason('capture') || layoutSwitchPending),
        status:
          screenShareLostStatus({
            selected: Boolean(selectedCaptureId),
            switching: sourceDeviceSwitchPending === 'capture',
            preview: previewScreenStatus
          }) ??
          videoSourceStatus({
            kind: 'screen',
            selected: Boolean(selectedCaptureId),
            switching: sourceDeviceSwitchPending === 'capture',
            // The whole list, not the picker's: a selected legacy capture row the
            // picker hides is still connected.
            device: selectedDeviceStatus(deviceList.devices, selectedCaptureId),
            preview: previewScreenStatus,
            standIn: captureStandIn,
            windowsScreen: isWindowsScreenSourceId(selectedCaptureId)
          }),
        facts: selectedCaptureId ? screenFacts(previewScreenStatus) : null,
        switchStatus: <SourceSwitchStatus kind="capture" />,
        scene: sceneOnStream
          ? {
              name: sceneOnStream.name,
              showsScreen: layoutShowsScreen(sceneOnStream.visual.layout)
            }
          : null,
        onOpenScenes: openScenes,
        onChange: switchCapture
      }}
      sessionActive={isSessionActive}
      synthetic={
        import.meta.env.DEV
          ? {
              checked: sources.testPattern === true,
              disabled: isSessionActive,
              onChange: (testPattern) =>
                setCaptureConfig((current) => ({
                  ...current,
                  sources: testPattern
                    ? {
                        ...current.sources,
                        screenId: undefined,
                        screenName: undefined,
                        screenUuid: undefined,
                        windowId: undefined,
                        windowName: undefined,
                        testPattern
                      }
                    : { ...current.sources, testPattern }
                }))
            }
          : null
      }
    />
  )
}
