import { afterEach, describe, expect, it, vi } from 'vitest'

import type { Device, SourceSelection } from '../../../shared/backend'
import type { CaptureConfig } from './capture'
import {
  applyAudioSyncRecommendation,
  applyStoredManualStreamKeyResult,
  audioSyncCalibrationState,
  auxiliaryStreamOutputVideoSettings,
  buildCameraSources,
  buildCaptureSources,
  deviceDefaultsWithheld,
  buildMicrophoneSources,
  capturePickerDevices,
  coerceVideoToOrientation,
  defaultCaptureConfig,
  findRememberedSource,
  formatMeasuredAudioLag,
  hasSelectedCameraSource,
  hasSelectedScreenSource,
  HORIZONTAL_LAYOUT_PRESETS,
  isCapturePickerDevice,
  isNativeCaptureDevice,
  isPortalCaptureDevice,
  isPreviewFeedableScreenSourceId,
  isPreviewFeedableWindowSourceId,
  isScreenCaptureKitCaptureDevice,
  isSelectableCaptureDevice,
  layoutPresetMemoryPatch,
  layoutPresetNeedsCamera,
  layoutPresetNeedsScreen,
  layoutPresetOrientation,
  legacyStreamKeyMigrationCandidates,
  loadCaptureConfig,
  mergeSourceKind,
  microphonePickerDevices,
  normalizeAudioSettings,
  normalizeLayoutSettings,
  normalizeMicrophoneSyncOffsetMs,
  normalizeStreamingSettings,
  normalizeSystemAudioGainDb,
  normalizeVideoSettings,
  ORIENTATION_DEFAULT_PRESET,
  parseAudioSyncRecommendationJson,
  parseMicrophoneSyncOffsetInput,
  persistableCaptureConfig,
  PORTAL_MONITOR_SOURCE_ID,
  PORTAL_WINDOW_SOURCE_ID,
  preparedXCompletionTargets,
  preparedYouTubeCompletionTargets,
  previewDeviceRefreshSignature,
  reconcileSourceSelection,
  reconcileSourceSelectionForLayoutTransaction,
  resetAudioSyncCalibration,
  resolutionOptionsForOrientation,
  resolveProviderStreamOutputPlan,
  simulcastLegLayout,
  smokePreviewCompositorCaptureConfig,
  sourceSelectionChangeEvents,
  STORAGE_KEYS,
  STREAM_OUTPUT_GOP_SECONDS,
  streamOutputVideoForTarget,
  streamOutputVideoSettings,
  streamOutputVideosForTargets,
  streamVideoProfileValidationReason,
  VERTICAL_LAYOUT_PRESETS,
  verticalOrientationVideoPatch,
  verticalTwinVideo,
  videoPresets,
  videoProfileCompatibility,
  withoutRetiredSettings,
  sourceStandIn,
  wantedSourceSelection
} from './capture'
import { returningSourceChoices } from './source-return'
import { uiSettingsStorage } from './ui-settings-storage'

/** What the previous launch left in the UI settings store for the capture config. */
function seedStoredCaptureConfig(raw: string): void {
  uiSettingsStorage().setItem(STORAGE_KEYS.captureConfig, raw)
}

afterEach(() => {
  vi.unstubAllGlobals()
})

function captureConfigFixture(): CaptureConfig {
  return {
    ...defaultCaptureConfig,
    streaming: {
      ...defaultCaptureConfig.streaming,
      targets: defaultCaptureConfig.streaming.targets.map((target) => ({ ...target }))
    }
  }
}

describe('reconcileSourceSelection', () => {
  describe('withheld device defaults (smoke runs, incident 2026-12-09)', () => {
    const devices: Device[] = [
      { id: 'camera:built-in', name: 'MacBook Pro Camera', kind: 'camera', status: 'available' },
      {
        id: 'microphone:built-in',
        name: 'MacBook Pro Mic',
        kind: 'microphone',
        status: 'available'
      },
      { id: 'screen:1', name: 'Display', kind: 'screen', status: 'available' }
    ]

    it('takes no first camera or microphone, on a reconcile or a layout commit', () => {
      for (const reconcile of [
        reconcileSourceSelection,
        reconcileSourceSelectionForLayoutTransaction
      ]) {
        const next = reconcile({}, devices, { withholdDeviceDefaults: true })
        expect(next.cameraId).toBeUndefined()
        expect(next.microphoneId).toBeUndefined()
      }
    })

    it('still finds a pick the smoke made, and the product still defaults', () => {
      const picked = reconcileSourceSelection(
        { cameraId: 'camera:built-in', microphoneId: 'microphone:built-in' },
        devices,
        { withholdDeviceDefaults: true }
      )
      expect(picked.cameraId).toBe('camera:built-in')
      expect(picked.microphoneId).toBe('microphone:built-in')
      const product = reconcileSourceSelection({}, devices)
      expect(product.cameraId).toBe('camera:built-in')
      expect(product.microphoneId).toBe('microphone:built-in')
    })

    it('withholds in a dev build until main answers, and never in a packaged one', () => {
      expect(deviceDefaultsWithheld(null, true)).toBe(true)
      expect(deviceDefaultsWithheld(null, false)).toBe(false)
      expect(deviceDefaultsWithheld({ smokeDeviceDefaultsWithheld: true }, false)).toBe(true)
      expect(deviceDefaultsWithheld({ smokeDeviceDefaultsWithheld: false }, true)).toBe(false)
      expect(deviceDefaultsWithheld({}, true)).toBe(false)
    })
  })

  it('uses native preference order for a fresh profile and preserves an explicit camera', () => {
    const cameras: Device[] = [
      { id: 'builtin', name: 'Built-in', kind: 'camera', status: 'available' },
      { id: 'iphone', name: 'iPhone', kind: 'camera', status: 'available' }
    ]
    expect(reconcileSourceSelection({}, cameras).cameraId).toBe('builtin')
    expect(reconcileSourceSelection({ cameraId: 'iphone' }, cameras).cameraId).toBe('iphone')
    expect(reconcileSourceSelection({}, [...cameras].reverse()).cameraId).toBe('iphone')
  })

  describe('screen None (release test 146, plan 0002)', () => {
    // Linux: the only screen rows are the portal entries, and selecting one
    // asks the compositor for a share, so None must survive reconcile.
    const devices = [
      { id: 'screen:portal:monitor', name: 'Screen (portal)', kind: 'screen', status: 'available' },
      { id: 'window:portal:window', name: 'Window (portal)', kind: 'window', status: 'available' },
      { id: 'camera:1', name: 'FaceTime HD Camera', kind: 'camera', status: 'available' }
    ] as const satisfies Device[]

    it('keeps an explicit None through every device refresh and layout transaction', () => {
      const none = buildCaptureSources(
        { screenId: 'screen:portal:monitor', screenName: 'Screen (portal)', cameraId: 'camera:1' },
        [...devices],
        undefined
      )
      expect(none).toMatchObject({ screenId: undefined, windowId: undefined, captureOff: true })
      const once = reconcileSourceSelection(none, [...devices])
      expect(once.screenId).toBeUndefined()
      expect(once.windowId).toBeUndefined()
      expect(once.captureOff).toBe(true)
      expect(reconcileSourceSelection(once, [...devices])).toEqual(once)
      expect(reconcileSourceSelectionForLayoutTransaction(once, [...devices])).toEqual(once)
    })

    it('still picks the first screen when none was ever chosen', () => {
      const next = reconcileSourceSelection({ cameraId: 'camera:1' }, [...devices])
      expect(next.screenId).toBe('screen:portal:monitor')
      expect(next.captureOff).toBeUndefined()
    })

    it('choosing a screen or window clears None, and a stale None never hides a chosen one', () => {
      const none = buildCaptureSources({ cameraId: 'camera:1' }, [...devices], undefined)
      expect(buildCaptureSources(none, [...devices], 'window:portal:window')).toMatchObject({
        windowId: 'window:portal:window',
        captureOff: undefined
      })
      expect(
        reconcileSourceSelection({ screenId: 'screen:portal:monitor', captureOff: true }, [
          ...devices
        ])
      ).toMatchObject({ screenId: 'screen:portal:monitor', captureOff: undefined })
    })

    it('leaves the dev test pattern alone', () => {
      const next = reconcileSourceSelection({ testPattern: true, captureOff: true }, [...devices])
      expect(next).toMatchObject({ testPattern: true, screenId: undefined, windowId: undefined })
    })
  })

  describe('camera Off (plan 080 S4)', () => {
    const devices = [
      { id: 'screen:1', name: 'Display 1', kind: 'screen', status: 'available' },
      { id: 'camera:1', name: 'FaceTime HD Camera', kind: 'camera', status: 'available' },
      { id: 'camera:2', name: 'Cam Link 4K', kind: 'camera', status: 'available' }
    ] as const satisfies Device[]

    it('keeps an explicit Off through every device refresh', () => {
      const once = reconcileSourceSelection({ screenId: 'screen:1', cameraOff: true }, [...devices])
      expect(once.cameraId).toBeUndefined()
      expect(once.cameraOff).toBe(true)
      expect(reconcileSourceSelection(once, [...devices])).toEqual(once)
    })

    it('still picks the first camera when none was ever chosen', () => {
      const next = reconcileSourceSelection({ screenId: 'screen:1' }, [...devices])
      expect(next.cameraId).toBe('camera:1')
      expect(next.cameraOff).toBeUndefined()
    })

    it('drops a stale Off once a camera is set, and falls back if that camera vanished', () => {
      expect(
        reconcileSourceSelection({ cameraId: 'camera:2', cameraOff: true }, [...devices])
      ).toMatchObject({ cameraId: 'camera:2', cameraOff: undefined })
      expect(
        reconcileSourceSelection({ cameraId: 'camera:gone', cameraOff: true }, [...devices])
      ).toMatchObject({ cameraId: 'camera:1', cameraOff: undefined })
    })
  })

  // Plan 213 E1: a streamer's Continuity Camera dropped and Videorc kept the
  // fallback for good, because the substitute was written back into the saved
  // sources. The pick ("wanted") persists; a stand-in ("using") lives for the
  // session only.
  describe('a missing screen or camera never rewrites the pick (plan 213 E1)', () => {
    const display1: Device = {
      id: 'screen:screencapturekit:1',
      name: 'Display 1',
      kind: 'screen',
      status: 'available'
    }
    const display2: Device = {
      id: 'screen:screencapturekit:2',
      name: 'Display 2',
      kind: 'screen',
      status: 'available'
    }
    const keynote: Device = {
      id: 'window:screencapturekit:77',
      name: 'Keynote',
      kind: 'window',
      status: 'available'
    }
    const facetime: Device = {
      id: 'camera:1',
      name: 'FaceTime HD Camera',
      kind: 'camera',
      status: 'available'
    }
    const iphone: Device = {
      id: 'camera:iphone',
      name: 'iPhone',
      kind: 'camera',
      status: 'available'
    }

    function persisted(sources: SourceSelection): SourceSelection {
      return persistableCaptureConfig({ ...captureConfigFixture(), sources }).sources
    }

    describe('Continuity Camera names saved by 0.18.0', () => {
      it.each(['iPhone Camera', "Uroš's iPhone Camera"])(
        'restores %s by its old label when its id changes',
        (name) => {
          const camera = { ...iphone, name }
          const oldName = `${name} · iPhone camera`
          const picks: SourceSelection[] = [
            { cameraId: 'camera:old-iphone', cameraName: oldName },
            {
              cameraId: facetime.id,
              cameraName: facetime.name,
              wantedCameraId: 'camera:old-iphone',
              wantedCameraName: oldName
            }
          ]

          for (const pick of picks) {
            const next = reconcileSourceSelection(pick, [facetime, camera])
            expect(next).toMatchObject({ cameraId: camera.id, cameraName: name })
            expect(next.wantedCameraId).toBeUndefined()
            expect(next.wantedCameraName).toBeUndefined()
            expect(persisted(next)).toMatchObject({ cameraId: camera.id, cameraName: name })
          }
        }
      )

      it('keeps id matching ahead of the legacy name fallback', () => {
        const next = reconcileSourceSelection(
          { cameraId: facetime.id, cameraName: `${iphone.name} · iPhone camera` },
          [iphone, facetime]
        )
        expect(next).toMatchObject({ cameraId: facetime.id, cameraName: facetime.name })
      })

      it('keeps an exact name match ahead of the legacy name fallback', () => {
        const exact = { ...iphone, id: 'camera:exact', name: `${iphone.name} · iPhone camera` }
        expect(findRememberedSource('camera:old-iphone', exact.name, [iphone, exact])).toBe(exact)
      })

      it('does not strip the camera tag when matching another source kind', () => {
        expect(
          findRememberedSource(undefined, `${display1.name} · iPhone camera`, [display1])
        ).toBeUndefined()
      })
    })

    it('a missing camera gets a stand-in for the session, and the pick is what persists', () => {
      const pick: SourceSelection = {
        screenId: display1.id,
        screenName: display1.name,
        cameraId: iphone.id,
        cameraName: iphone.name
      }
      const next = reconcileSourceSelection(pick, [display1, facetime])

      // Red on the base: the fallback was saved as the choice.
      expect(persisted(next)).toMatchObject({ cameraId: iphone.id, cameraName: iphone.name })
      expect(persisted(next).wantedCameraId).toBeUndefined()
      expect(next).toMatchObject({
        cameraId: facetime.id,
        cameraName: facetime.name,
        wantedCameraId: iphone.id,
        wantedCameraName: iphone.name
      })
      // A second refresh with the same devices changes nothing.
      expect(reconcileSourceSelection(next, [display1, facetime])).toEqual(next)
    })

    it('the same for a screen, and for a window', () => {
      const screen = reconcileSourceSelection(
        { screenId: display2.id, screenName: display2.name },
        [display1, facetime]
      )
      expect(screen).toMatchObject({
        screenId: display1.id,
        screenName: display1.name,
        wantedScreenId: display2.id,
        wantedScreenName: display2.name
      })
      expect(persisted(screen)).toMatchObject({ screenId: display2.id, screenName: display2.name })

      const window = reconcileSourceSelection({ windowId: keynote.id, windowName: keynote.name }, [
        display1,
        facetime
      ])
      expect(window).toMatchObject({
        screenId: display1.id,
        windowId: undefined,
        wantedWindowId: keynote.id,
        wantedWindowName: keynote.name
      })
      expect(persisted(window)).toMatchObject({
        windowId: keynote.id,
        windowName: keynote.name,
        screenId: undefined
      })
      expect(persisted(window).wantedWindowId).toBeUndefined()
    })

    it('does not mistake a display with the same name for the wanted window', () => {
      const next = reconcileSourceSelection({ windowId: keynote.id, windowName: display1.name }, [
        display1
      ])
      expect(next.screenId).toBe(display1.id)
      expect(persisted(next)).toMatchObject({
        windowId: keynote.id,
        windowName: display1.name,
        screenId: undefined
      })
      expect(next.wantedWindowId).toBe(keynote.id)
    })

    it('a pick with no stand-in at all is still the pick', () => {
      const next = reconcileSourceSelection({ cameraId: iphone.id, cameraName: iphone.name }, [
        display1
      ])
      expect(next.cameraId).toBeUndefined()
      expect(next.wantedCameraId).toBe(iphone.id)
      expect(persisted(next)).toMatchObject({ cameraId: iphone.id, cameraName: iphone.name })
    })

    it('a pick that is back is used again at once, and the stand-in is forgotten (D6, idle)', () => {
      const standIn = reconcileSourceSelection({ cameraId: iphone.id, cameraName: iphone.name }, [
        display1,
        facetime
      ])
      const back = reconcileSourceSelection(standIn, [display1, facetime, iphone])
      expect(back).toMatchObject({ cameraId: iphone.id, cameraName: iphone.name })
      expect(back.wantedCameraId).toBeUndefined()
      expect(back.wantedCameraName).toBeUndefined()
      expect(sourceSelectionChangeEvents(standIn, back)).toEqual([
        {
          kind: 'automatic-source-fallback',
          sourceKind: 'camera',
          reason: 'wanted-restored',
          previousId: facetime.id,
          previousName: facetime.name,
          nextId: iphone.id,
          nextName: iphone.name
        }
      ])
    })

    it('during a session the wanted source waits for a click, even if its stand-in vanished', () => {
      const standIn = reconcileSourceSelection(
        {
          windowId: keynote.id,
          windowName: keynote.name,
          cameraId: iphone.id,
          cameraName: iphone.name
        },
        [display1, display2, facetime]
      )
      const held = reconcileSourceSelection(
        standIn,
        [display1, display2, facetime, iphone, keynote],
        {
          holdStandIns: true
        }
      )
      expect(held).toEqual(standIn)

      const replaced = reconcileSourceSelection(standIn, [display2, iphone], { holdStandIns: true })
      expect(replaced).toMatchObject({
        screenId: undefined,
        wantedWindowId: keynote.id,
        cameraId: undefined,
        wantedCameraId: iphone.id
      })
    })

    it('a new pick replaces the wish, through the builders and the merge', () => {
      const standIn = reconcileSourceSelection({ cameraId: iphone.id, cameraName: iphone.name }, [
        display1,
        facetime
      ])
      const picked = buildCameraSources(standIn, [facetime], facetime.id)
      expect(picked.wantedCameraId).toBeUndefined()
      expect(picked.wantedCameraName).toBeUndefined()
      expect(mergeSourceKind(standIn, picked, 'camera').wantedCameraId).toBeUndefined()

      const screenStandIn = reconcileSourceSelection(
        { windowId: keynote.id, windowName: keynote.name },
        [display1]
      )
      const pickedScreen = buildCaptureSources(screenStandIn, [display1], display1.id)
      expect(pickedScreen.wantedWindowId).toBeUndefined()
      expect(mergeSourceKind(screenStandIn, pickedScreen, 'capture').wantedWindowId).toBeUndefined()
    })

    it('an explicit Off or None is a pick too, with nothing wanted behind it', () => {
      const off = reconcileSourceSelection(
        buildCameraSources({ cameraId: iphone.id, cameraName: iphone.name }, [facetime], undefined),
        [display1, facetime]
      )
      expect(off).toMatchObject({ cameraId: undefined, cameraOff: true, wantedCameraId: undefined })
    })
  })

  // Plan 213 F1: macOS can hand a reconnected display a new id. Its UUID
  // stays, so the pick follows the display rather than the number.
  describe('a display is found by its UUID first (plan 213 F1)', () => {
    const builtIn: Device = {
      id: 'screen:screencapturekit:1',
      name: 'Built-in Retina Display · 3024 × 1964',
      displayUuid: '37D8832A-2D66-02CA-B9F7-8F30A301B230',
      kind: 'screen',
      status: 'available'
    }
    const lg: Device = {
      id: 'screen:screencapturekit:5',
      name: 'LG ULTRAWIDE · 3440 × 1440',
      displayUuid: 'E2D7A1C4-0B6F-4E3A-9C1D-5F8A2B7C9D10',
      kind: 'screen',
      status: 'available'
    }
    const lgBack: Device = { ...lg, id: 'screen:screencapturekit:9' }
    const dellOnLgId: Device = {
      id: lg.id,
      name: 'DELL U2720Q · 3840 × 2160',
      displayUuid: '0F1E2D3C-4B5A-6978-8796-A5B4C3D2E1F0',
      kind: 'screen',
      status: 'available'
    }

    function persisted(sources: SourceSelection): SourceSelection {
      return persistableCaptureConfig({ ...captureConfigFixture(), sources }).sources
    }

    it('a display back under a new id is the pick, and the id is rewritten silently', () => {
      const pick = buildCaptureSources({}, [builtIn, lg], lg.id)
      expect(pick).toMatchObject({ screenId: lg.id, screenUuid: lg.displayUuid })

      const next = reconcileSourceSelection(pick, [builtIn, lgBack])
      expect(next).toMatchObject({
        screenId: lgBack.id,
        screenName: lg.name,
        screenUuid: lg.displayUuid
      })
      expect(next.wantedScreenId).toBeUndefined()
      expect(next.wantedScreenUuid).toBeUndefined()
      expect(sourceSelectionChangeEvents(pick, next)).toEqual([])
      expect(persisted(next)).toMatchObject({ screenId: lgBack.id, screenUuid: lg.displayUuid })
    })

    it('its UUID wins over its old id, now on another display', () => {
      const pick = buildCaptureSources({}, [builtIn, lg], lg.id)
      expect(reconcileSourceSelection(pick, [builtIn, dellOnLgId, lgBack]).screenId).toBe(lgBack.id)

      // Gone, with its id on another display: a stand-in, and the pick waits.
      const standIn = reconcileSourceSelection(pick, [dellOnLgId, builtIn])
      expect(standIn).toMatchObject({
        screenId: dellOnLgId.id,
        screenName: dellOnLgId.name,
        screenUuid: dellOnLgId.displayUuid,
        wantedScreenId: lg.id,
        wantedScreenUuid: lg.displayUuid
      })
      expect(persisted(standIn)).toMatchObject({
        screenId: lg.id,
        screenName: lg.name,
        screenUuid: lg.displayUuid
      })
      expect(returningSourceChoices(standIn, [dellOnLgId, builtIn])).toEqual([])

      // Back under yet another id: the wish is met by its UUID.
      expect(returningSourceChoices(standIn, [dellOnLgId, builtIn, lgBack])).toEqual([
        { kind: 'capture', device: lgBack }
      ])
      const back = reconcileSourceSelection(standIn, [dellOnLgId, builtIn, lgBack])
      expect(back).toMatchObject({ screenId: lgBack.id, screenUuid: lg.displayUuid })
      expect(back.wantedScreenId).toBeUndefined()
      expect(back.wantedScreenUuid).toBeUndefined()
    })

    it('a pick saved before UUIDs is found by id, learns its UUID and new name, and is not a fallback', () => {
      const legacy: SourceSelection = { screenId: lg.id, screenName: 'Display 2' }
      const next = reconcileSourceSelection(legacy, [builtIn, lg])
      expect(next).toMatchObject({
        screenId: lg.id,
        screenName: lg.name,
        screenUuid: lg.displayUuid
      })
      expect(sourceSelectionChangeEvents(legacy, next)).toEqual([])
    })

    it('a UUID left without its display picks nothing', () => {
      const orphan = reconcileSourceSelection({ screenUuid: lg.displayUuid }, [builtIn, lgBack])
      expect(orphan.screenId).toBe(builtIn.id)
      expect(orphan.screenUuid).toBe(builtIn.displayUuid)
    })
  })

  describe('microphone None (plan 0027)', () => {
    const devices = [
      { id: 'screen:1', name: 'Display 1', kind: 'screen', status: 'available' },
      { id: 'mic:1', name: 'Built-in Microphone', kind: 'microphone', status: 'available' },
      { id: 'mic:2', name: 'USB Microphone', kind: 'microphone', status: 'available' }
    ] as const satisfies Device[]

    it('keeps an explicit None through every device refresh and layout transaction', () => {
      const none = buildMicrophoneSources(
        { screenId: 'screen:1', microphoneId: 'mic:1' },
        [...devices],
        undefined
      )
      const once = reconcileSourceSelection(none, [...devices])
      expect(once.microphoneId).toBeUndefined()
      expect(once.microphoneName).toBeUndefined()
      expect(once.microphoneOff).toBe(true)
      expect(reconcileSourceSelection(once, [...devices])).toEqual(once)
      expect(reconcileSourceSelectionForLayoutTransaction(once, [...devices])).toEqual(once)
    })

    it('still picks the first microphone when none was ever chosen', () => {
      const next = reconcileSourceSelection({ screenId: 'screen:1' }, [...devices])
      expect(next.microphoneId).toBe('mic:1')
      expect(next.microphoneOff).toBeUndefined()
    })

    it('drops a stale None once a microphone is set, and falls back if it vanished', () => {
      expect(
        reconcileSourceSelection({ microphoneId: 'mic:2', microphoneOff: true }, [...devices])
      ).toMatchObject({ microphoneId: 'mic:2', microphoneOff: undefined })
      expect(
        reconcileSourceSelection({ microphoneId: 'mic:gone', microphoneOff: true }, [...devices])
      ).toMatchObject({ microphoneId: 'mic:1', microphoneOff: undefined })
    })
  })

  it('keeps the dev synthetic source authoritative across later device refreshes', () => {
    const next = reconcileSourceSelection(
      {
        testPattern: true,
        cameraId: 'camera:1',
        cameraName: 'FaceTime HD Camera'
      },
      [
        {
          id: 'screen:screencapturekit:1',
          name: 'Display 1',
          kind: 'screen',
          status: 'available'
        },
        {
          id: 'camera:1',
          name: 'FaceTime HD Camera',
          kind: 'camera',
          status: 'available'
        }
      ]
    )

    expect(next).toMatchObject({
      testPattern: true,
      cameraId: 'camera:1',
      cameraName: 'FaceTime HD Camera'
    })
    expect(next.screenId).toBeUndefined()
    expect(next.screenName).toBeUndefined()
    expect(next.windowId).toBeUndefined()
    expect(next.windowName).toBeUndefined()
  })

  // The renderer mounts with an empty deviceList placeholder and the
  // reconcile effect fires before the backend's first devices.list answer.
  // Remembered selections must survive that pre-snapshot tick: clearing them
  // used to announce a missing source for devices that were actually present
  // one snapshot later (startup-toast bug, 2026-06-13).
  it('leaves remembered selections untouched before the first device snapshot', () => {
    const remembered: SourceSelection = {
      screenId: 'screen:1',
      screenName: 'Display 1',
      cameraId: 'camera:1',
      cameraName: 'FaceTime HD Camera',
      microphoneId: 'microphone:1',
      microphoneName: 'MacBook Pro Microphone'
    }

    const next = reconcileSourceSelection(remembered, [])

    expect(next).toEqual(remembered)
    expect(sourceSelectionChangeEvents(remembered, next)).toEqual([])
  })

  // F-013: with Screen Recording denied the only enumerable capture device is
  // the macOS login window; auto-selecting it made the backend abort inside
  // SCContentFilter (SkyLight assert) one second after a fresh launch.
  it('never auto-selects a window — a fresh profile with only windows stays unselected', () => {
    const devices: Device[] = [
      {
        id: 'window:screencapturekit:55',
        name: 'loginwindow',
        kind: 'window',
        status: 'available'
      }
    ]

    const next = reconcileSourceSelection({}, devices)

    expect(next.screenId).toBeUndefined()
    expect(next.windowId).toBeUndefined()
    expect(next.windowName).toBeUndefined()
  })

  // FX9 (0.9.8 sweep): a selected window vanishing from the next device
  // snapshot must still fall back to the default display. Plan 027 keeps the
  // explanation as diagnostics evidence instead of a startup warning.
  it('window vanishes → falls back to the default display and records diagnostics evidence', () => {
    const remembered: SourceSelection = {
      windowId: 'window:screencapturekit:42',
      windowName: 'cmux - ~/projects/videorc'
    }
    const devices: Device[] = [
      {
        id: 'screen:screencapturekit:1',
        name: 'Display 1',
        kind: 'screen',
        status: 'available'
      }
    ]

    const next = reconcileSourceSelection(remembered, devices)

    expect(next.screenId).toBe('screen:screencapturekit:1')
    expect(next.windowId).toBeUndefined()
    expect(sourceSelectionChangeEvents(remembered, next)).toEqual([
      {
        kind: 'automatic-source-fallback',
        sourceKind: 'capture',
        reason: 'unavailable-selected',
        previousId: 'window:screencapturekit:42',
        previousName: 'cmux - ~/projects/videorc',
        nextId: 'screen:screencapturekit:1',
        nextName: 'Display 1'
      }
    ])
  })

  it('drops even a REMEMBERED loginwindow selection (persisted by older builds)', () => {
    const remembered: SourceSelection = {
      windowId: 'window:screencapturekit:95728',
      windowName: 'loginwindow'
    }
    const devices: Device[] = [
      {
        id: 'window:screencapturekit:95728',
        name: 'loginwindow',
        kind: 'window',
        status: 'available'
      }
    ]

    const next = reconcileSourceSelection(remembered, devices)

    expect(next.windowId).toBeUndefined()
    expect(next.windowName).toBeUndefined()
    expect(next.screenId).toBeUndefined()
  })

  it('still honors an explicitly remembered window selection', () => {
    const remembered: SourceSelection = {
      windowId: 'window:screencapturekit:77',
      windowName: 'Keynote'
    }
    const devices: Device[] = [
      {
        id: 'window:screencapturekit:77',
        name: 'Keynote',
        kind: 'window',
        status: 'available'
      },
      {
        id: 'screen:screencapturekit:1',
        name: 'Display 1',
        kind: 'screen',
        status: 'available'
      }
    ]

    const next = reconcileSourceSelection(remembered, devices)

    expect(next.windowId).toBe('window:screencapturekit:77')
    expect(next.windowName).toBe('Keynote')
    expect(next.screenId).toBeUndefined()
  })

  it('migrates remembered avfoundation screen sources to native screen sources', () => {
    const remembered: SourceSelection = {
      screenId: 'screen:avfoundation:7',
      screenName: 'Capture screen 1'
    }
    const devices: Device[] = [
      {
        id: 'screen:screencapturekit:222',
        name: 'Display 2',
        kind: 'screen',
        status: 'available'
      },
      {
        id: 'screen:avfoundation:7',
        name: 'Capture screen 1',
        kind: 'screen',
        status: 'available'
      }
    ]

    const next = reconcileSourceSelection(remembered, devices)

    expect(next.screenId).toBe('screen:screencapturekit:222')
    expect(next.screenName).toBe('Display 2')
    expect(next.windowId).toBeUndefined()
  })

  it('revalidates a stale persisted Windows source immediately before a layout transaction', () => {
    const stale: SourceSelection = {
      screenId: 'screen:legacy-desktop:0',
      screenName: 'Old display'
    }
    const devices: Device[] = [
      {
        id: 'screen:dxgi:00000000000003f1:2',
        name: 'Display 1',
        kind: 'screen',
        status: 'available'
      }
    ]

    expect(reconcileSourceSelectionForLayoutTransaction(stale, devices)).toMatchObject({
      screenId: 'screen:dxgi:00000000000003f1:2',
      screenName: 'Display 1',
      windowId: undefined,
      windowName: undefined
    })
  })

  it('keeps a legacy avfoundation screen source as a recording fallback when no native capture source is available', () => {
    const remembered: SourceSelection = {
      screenId: 'screen:avfoundation:7',
      screenName: 'Capture screen 1'
    }
    const devices: Device[] = [
      {
        id: 'screen:avfoundation:7',
        name: 'Capture screen 1',
        kind: 'screen',
        status: 'available'
      }
    ]

    const next = reconcileSourceSelection(remembered, devices)

    expect(next.screenId).toBe('screen:avfoundation:7')
    expect(next.screenName).toBe('Capture screen 1')
    expect(next.windowId).toBeUndefined()
    expect(next.windowName).toBeUndefined()
    expect(sourceSelectionChangeEvents(remembered, next)).toEqual([])
  })

  it('selects the avfoundation screen fallback when ScreenCaptureKit only reports status rows', () => {
    const next = reconcileSourceSelection({}, [
      {
        id: 'screen:screencapturekit-timeout',
        name: 'Primary Display',
        kind: 'screen',
        status: 'unavailable'
      },
      {
        id: 'window:screencapturekit-missing',
        name: 'Window Capture',
        kind: 'window',
        status: 'unavailable'
      },
      {
        id: 'screen:avfoundation:7',
        name: 'Capture screen 1',
        kind: 'screen',
        status: 'available'
      }
    ])

    expect(next.screenId).toBe('screen:avfoundation:7')
    expect(next.screenName).toBe('Capture screen 1')
  })

  it('does not select permission placeholders as renderable capture sources', () => {
    const remembered: SourceSelection = {
      screenId: 'screen:avfoundation:7',
      screenName: 'Capture screen 1'
    }
    const devices: Device[] = [
      {
        id: 'screen:screencapturekit-permission',
        name: 'Primary Display',
        kind: 'screen',
        status: 'permission-required'
      },
      {
        id: 'window:screencapturekit-permission',
        name: 'Window Capture',
        kind: 'window',
        status: 'permission-required'
      }
    ]

    const next = reconcileSourceSelection(remembered, devices)

    expect(next.screenId).toBeUndefined()
    expect(next.screenName).toBeUndefined()
    expect(next.windowId).toBeUndefined()
    expect(next.windowName).toBeUndefined()
  })

  it('does not select avfoundation screen fallback while screen capture permission is blocked', () => {
    const remembered: SourceSelection = {
      screenId: 'screen:avfoundation:7',
      screenName: 'Capture screen 1'
    }
    const devices: Device[] = [
      {
        id: 'screen:screencapturekit-permission',
        name: 'Primary Display',
        kind: 'screen',
        status: 'permission-required'
      },
      {
        id: 'window:screencapturekit-permission',
        name: 'Window Capture',
        kind: 'window',
        status: 'permission-required'
      },
      {
        id: 'screen:avfoundation:7',
        name: 'Capture screen 1',
        kind: 'screen',
        status: 'permission-required'
      }
    ]

    const next = reconcileSourceSelection(remembered, devices)

    expect(next.screenId).toBeUndefined()
    expect(next.screenName).toBeUndefined()
    expect(next.windowId).toBeUndefined()
    expect(next.windowName).toBeUndefined()
  })
})

describe('microphone picker and fallback migration', () => {
  const nativeMicrophone: Device = {
    id: 'microphone:coreaudio:42',
    name: 'Shure MV7+',
    kind: 'microphone',
    status: 'available'
  }
  const avfoundationMicrophone: Device = {
    id: 'microphone:avfoundation:2',
    name: 'Shure MV7+',
    kind: 'microphone',
    status: 'available'
  }

  it('hides avfoundation microphone rows whenever a native row exists', () => {
    expect(microphonePickerDevices([avfoundationMicrophone, nativeMicrophone])).toEqual([
      nativeMicrophone
    ])
  })

  it('keeps avfoundation microphones only when they are the sole rows', () => {
    expect(microphonePickerDevices([avfoundationMicrophone])).toEqual([avfoundationMicrophone])
  })

  it('never defaults a fresh profile to an avfoundation fallback microphone', () => {
    // Older backends listed the avfoundation duplicate FIRST, which made
    // microphones[0] a broken "Fallback - X" default on fresh profiles.
    const next = reconcileSourceSelection({}, [avfoundationMicrophone, nativeMicrophone])

    expect(next.microphoneId).toBe('microphone:coreaudio:42')
    expect(next.microphoneName).toBe('Shure MV7+')
  })

  it('migrates a persisted fallback microphone selection to its native device', () => {
    const next = reconcileSourceSelection(
      {
        microphoneId: 'microphone:avfoundation:2',
        microphoneName: 'Fallback - Shure MV7+'
      },
      [nativeMicrophone]
    )

    expect(next.microphoneId).toBe('microphone:coreaudio:42')
    expect(next.microphoneName).toBe('Shure MV7+')
  })

  it('keeps a persisted avfoundation selection when no native input exists', () => {
    const next = reconcileSourceSelection(
      {
        microphoneId: 'microphone:avfoundation:2',
        microphoneName: 'Shure MV7+'
      },
      [avfoundationMicrophone]
    )

    expect(next.microphoneId).toBe('microphone:avfoundation:2')
    expect(next.microphoneName).toBe('Shure MV7+')
  })
})

describe('ScreenCaptureKit capture device filtering', () => {
  it('shows native status rows in the source picker but does not treat them as selectable native sources', () => {
    const permissionDisplay: Device = {
      id: 'screen:screencapturekit-permission',
      name: 'Primary Display',
      kind: 'screen',
      status: 'permission-required'
    }
    const permissionWindow: Device = {
      id: 'window:screencapturekit-permission',
      name: 'Window Capture',
      kind: 'window',
      status: 'permission-required'
    }
    const legacyDisplay: Device = {
      id: 'screen:avfoundation:7',
      name: 'Capture screen 1',
      kind: 'screen',
      status: 'available'
    }
    const blockedLegacyDisplay: Device = {
      id: 'screen:avfoundation:8',
      name: 'Capture screen 2',
      kind: 'screen',
      status: 'permission-required'
    }
    const nativeDisplay: Device = {
      id: 'screen:screencapturekit:222',
      name: 'Display 2',
      kind: 'screen',
      status: 'available'
    }
    const windowsDxgiDisplay: Device = {
      id: 'screen:dxgi:0000000000000001:0',
      name: 'Display 1',
      kind: 'screen',
      status: 'available'
    }
    const windowsGdigrabDisplay: Device = {
      id: 'screen:gdigrab:desktop',
      name: 'Desktop',
      kind: 'screen',
      status: 'available'
    }

    expect(isScreenCaptureKitCaptureDevice(permissionDisplay)).toBe(true)
    expect(isScreenCaptureKitCaptureDevice(permissionWindow)).toBe(true)
    expect(isScreenCaptureKitCaptureDevice(nativeDisplay)).toBe(true)
    expect(isScreenCaptureKitCaptureDevice(windowsDxgiDisplay)).toBe(true)
    expect(isScreenCaptureKitCaptureDevice(windowsGdigrabDisplay)).toBe(true)
    expect(isScreenCaptureKitCaptureDevice(legacyDisplay)).toBe(false)

    expect(isCapturePickerDevice(permissionDisplay)).toBe(true)
    expect(isCapturePickerDevice(permissionWindow)).toBe(true)
    expect(isCapturePickerDevice(nativeDisplay)).toBe(true)
    expect(isCapturePickerDevice(windowsDxgiDisplay)).toBe(true)
    expect(isCapturePickerDevice(windowsGdigrabDisplay)).toBe(true)
    expect(isCapturePickerDevice(legacyDisplay)).toBe(true)

    expect(isNativeCaptureDevice(permissionDisplay)).toBe(false)
    expect(isNativeCaptureDevice(permissionWindow)).toBe(false)
    expect(isNativeCaptureDevice(nativeDisplay)).toBe(true)
    expect(isNativeCaptureDevice(windowsDxgiDisplay)).toBe(true)
    expect(isNativeCaptureDevice(windowsGdigrabDisplay)).toBe(true)
    expect(isNativeCaptureDevice(legacyDisplay)).toBe(false)

    expect(isSelectableCaptureDevice(permissionDisplay)).toBe(false)
    expect(isSelectableCaptureDevice(permissionWindow)).toBe(false)
    expect(isSelectableCaptureDevice(nativeDisplay)).toBe(true)
    expect(isSelectableCaptureDevice(windowsDxgiDisplay)).toBe(true)
    expect(isSelectableCaptureDevice(windowsGdigrabDisplay)).toBe(true)
    expect(isSelectableCaptureDevice(legacyDisplay)).toBe(true)
    expect(isSelectableCaptureDevice(blockedLegacyDisplay)).toBe(false)
  })

  it('keeps legacy avfoundation rows visible when ScreenCaptureKit only reports status rows', () => {
    const permissionDisplay: Device = {
      id: 'screen:screencapturekit-permission',
      name: 'Primary Display',
      kind: 'screen',
      status: 'permission-required'
    }
    const permissionWindow: Device = {
      id: 'window:screencapturekit-permission',
      name: 'Window Capture',
      kind: 'window',
      status: 'permission-required'
    }
    const legacyDisplay: Device = {
      id: 'screen:avfoundation:7',
      name: 'Capture screen 1',
      kind: 'screen',
      status: 'available'
    }

    expect(capturePickerDevices([permissionDisplay, permissionWindow, legacyDisplay])).toEqual([
      permissionDisplay,
      permissionWindow,
      legacyDisplay
    ])
  })

  it('hides legacy avfoundation screen rows when native ScreenCaptureKit rows are available', () => {
    const nativeDisplay: Device = {
      id: 'screen:screencapturekit:222',
      name: 'Display 2',
      kind: 'screen',
      status: 'available'
    }
    const nativeWindow: Device = {
      id: 'window:screencapturekit:111',
      name: 'Editor',
      kind: 'window',
      status: 'available'
    }
    const legacyDisplay: Device = {
      id: 'screen:avfoundation:7',
      name: 'Capture screen 1',
      kind: 'screen',
      status: 'available'
    }

    expect(capturePickerDevices([nativeDisplay, nativeWindow, legacyDisplay])).toEqual([
      nativeDisplay,
      nativeWindow
    ])
  })

  it('uses avfoundation screen rows only when ScreenCaptureKit does not report any capture rows', () => {
    const legacyDisplay: Device = {
      id: 'screen:avfoundation:7',
      name: 'Capture screen 1',
      kind: 'screen',
      status: 'available'
    }
    const camera: Device = {
      id: 'camera:avfoundation-native:abc',
      name: 'FaceTime HD Camera',
      kind: 'camera',
      status: 'available'
    }

    expect(capturePickerDevices([camera, legacyDisplay])).toEqual([legacyDisplay])
  })

  it('lists Linux portal sources as picker and layout-feedable without treating them as native', () => {
    const portalMonitor: Device = {
      id: PORTAL_MONITOR_SOURCE_ID,
      name: 'Screen (portal)',
      kind: 'screen',
      status: 'available'
    }
    const portalWindow: Device = {
      id: PORTAL_WINDOW_SOURCE_ID,
      name: 'Window (portal)',
      kind: 'window',
      status: 'available'
    }
    const camera: Device = {
      id: 'camera:v4l2:0',
      name: 'Camera',
      kind: 'camera',
      status: 'available'
    }

    expect(isPortalCaptureDevice(portalMonitor)).toBe(true)
    expect(isPortalCaptureDevice(portalWindow)).toBe(true)
    expect(isScreenCaptureKitCaptureDevice(portalMonitor)).toBe(false)
    expect(isNativeCaptureDevice(portalMonitor)).toBe(false)
    expect(isNativeCaptureDevice(portalWindow)).toBe(false)
    expect(isCapturePickerDevice(portalMonitor)).toBe(true)
    expect(isCapturePickerDevice(portalWindow)).toBe(true)
    expect(isSelectableCaptureDevice(portalMonitor)).toBe(true)
    expect(isSelectableCaptureDevice(portalWindow)).toBe(true)
    expect(capturePickerDevices([camera, portalMonitor, portalWindow])).toEqual([
      portalMonitor,
      portalWindow
    ])
  })

  it('keeps a remembered Linux portal selection across device refresh', () => {
    const portalMonitor: Device = {
      id: PORTAL_MONITOR_SOURCE_ID,
      name: 'Screen (portal)',
      kind: 'screen',
      status: 'available'
    }
    const portalWindow: Device = {
      id: PORTAL_WINDOW_SOURCE_ID,
      name: 'Window (portal)',
      kind: 'window',
      status: 'available'
    }

    expect(
      reconcileSourceSelection(
        { screenId: PORTAL_MONITOR_SOURCE_ID, screenName: 'Screen (portal)' },
        [portalMonitor, portalWindow]
      )
    ).toMatchObject({
      screenId: PORTAL_MONITOR_SOURCE_ID,
      screenName: 'Screen (portal)',
      windowId: undefined
    })
    expect(
      reconcileSourceSelectionForLayoutTransaction(
        { windowId: PORTAL_WINDOW_SOURCE_ID, windowName: 'Window (portal)' },
        [portalMonitor, portalWindow]
      )
    ).toMatchObject({
      windowId: PORTAL_WINDOW_SOURCE_ID,
      windowName: 'Window (portal)',
      screenId: undefined
    })
  })
})

describe('smokePreviewCompositorCaptureConfig', () => {
  const config: Pick<CaptureConfig, 'sources' | 'layout' | 'video'> = {
    sources: {
      screenId: 'screen:1',
      screenName: 'Display',
      windowId: 'window:1',
      windowName: 'App',
      cameraId: 'camera:1',
      cameraName: 'Camera',
      microphoneId: 'microphone:1',
      microphoneName: 'Microphone'
    },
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
      sourceTransformOverrides: {}
    },
    video: {
      preset: 'tutorial-1440p30',
      width: 2560,
      height: 1440,
      fps: 30,
      bitrateKbps: 8000
    }
  }

  it('uses renderable synthetic sources instead of stopped real preview sources', () => {
    expect(smokePreviewCompositorCaptureConfig(config)).toEqual({
      ...config,
      sources: {
        cameraId: 'camera:synthetic-preview-smoke',
        cameraName: 'Synthetic preview camera',
        microphoneId: 'microphone:1',
        microphoneName: 'Microphone',
        testPattern: true
      }
    })
  })

  it('does not add a synthetic camera to screen-only smoke layouts', () => {
    expect(
      smokePreviewCompositorCaptureConfig({
        ...config,
        layout: { ...config.layout, layoutPreset: 'screen-only' }
      }).sources
    ).toEqual({
      cameraId: undefined,
      cameraName: undefined,
      microphoneId: 'microphone:1',
      microphoneName: 'Microphone',
      testPattern: true
    })
  })

  it('adds a synthetic camera to camera-required smoke layouts', () => {
    expect(
      smokePreviewCompositorCaptureConfig({
        ...config,
        layout: { ...config.layout, layoutPreset: 'camera-only' }
      }).sources.cameraId
    ).toBe('camera:synthetic-preview-smoke')
    expect(
      smokePreviewCompositorCaptureConfig({
        ...config,
        layout: { ...config.layout, layoutPreset: 'side-by-side' }
      }).sources.cameraId
    ).toBe('camera:synthetic-preview-smoke')
  })

  it('adds a synthetic camera to screen-camera smoke layouts', () => {
    const config: Pick<CaptureConfig, 'sources' | 'layout' | 'video'> = {
      sources: {
        screenId: 'screen:1',
        screenName: 'Display',
        windowId: 'window:1',
        windowName: 'App',
        microphoneId: 'microphone:1',
        microphoneName: 'Microphone'
      },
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
        sourceTransformOverrides: {}
      },
      video: {
        preset: 'tutorial-1440p30',
        width: 2560,
        height: 1440,
        fps: 30,
        bitrateKbps: 8000
      }
    }

    expect(smokePreviewCompositorCaptureConfig(config)).toEqual({
      ...config,
      sources: {
        cameraId: 'camera:synthetic-preview-smoke',
        cameraName: 'Synthetic preview camera',
        microphoneId: 'microphone:1',
        microphoneName: 'Microphone',
        testPattern: true
      }
    })
  })
})

describe('layout preset source requirements', () => {
  it('matches the backend blockers for screen-backed presets', () => {
    expect(layoutPresetNeedsScreen('screen-camera')).toBe(true)
    expect(layoutPresetNeedsScreen('screen-only')).toBe(true)
    expect(layoutPresetNeedsScreen('side-by-side')).toBe(true)
    expect(layoutPresetNeedsScreen('vertical-camera-top')).toBe(true)
    expect(layoutPresetNeedsScreen('vertical-camera-bottom')).toBe(true)
    expect(layoutPresetNeedsScreen('vertical-split')).toBe(true)
    expect(layoutPresetNeedsScreen('vertical-screen-camera')).toBe(true)
    expect(layoutPresetNeedsScreen('vertical-screen-only')).toBe(true)
    expect(layoutPresetNeedsScreen('camera-only')).toBe(false)
    // The camera-only scenes are what makes each mode usable without a
    // screen — a camera-only creator must never see zero enabled scenes.
    expect(layoutPresetNeedsScreen('vertical-camera-only')).toBe(false)
  })

  it('matches the backend blockers for camera-required presets', () => {
    expect(layoutPresetNeedsCamera('camera-only')).toBe(true)
    expect(layoutPresetNeedsCamera('side-by-side')).toBe(true)
    expect(layoutPresetNeedsCamera('screen-camera')).toBe(true)
    expect(layoutPresetNeedsCamera('vertical-camera-top')).toBe(true)
    expect(layoutPresetNeedsCamera('vertical-camera-bottom')).toBe(true)
    expect(layoutPresetNeedsCamera('vertical-split')).toBe(true)
    expect(layoutPresetNeedsCamera('vertical-screen-camera')).toBe(true)
    expect(layoutPresetNeedsCamera('vertical-camera-only')).toBe(true)
    expect(layoutPresetNeedsCamera('screen-only')).toBe(false)
    expect(layoutPresetNeedsCamera('vertical-screen-only')).toBe(false)
  })

  it('classifies every preset into exactly one orientation class', () => {
    // The class drives the Studio mode, the canvas coupling, and the live
    // blocker — a misclassified preset breaks all three.
    for (const preset of HORIZONTAL_LAYOUT_PRESETS) {
      expect(layoutPresetOrientation(preset)).toBe('horizontal')
    }
    for (const preset of VERTICAL_LAYOUT_PRESETS) {
      expect(layoutPresetOrientation(preset)).toBe('vertical')
    }
  })

  it('treats native screen/window, avfoundation fallback, and test pattern as screen-capable for layouts', () => {
    expect(hasSelectedScreenSource({ screenId: 'screen:screencapturekit:1' })).toBe(true)
    expect(hasSelectedScreenSource({ screenId: 'screen:dxgi:0000000000000001:0' })).toBe(true)
    expect(hasSelectedScreenSource({ screenId: 'screen:gdigrab:desktop' })).toBe(true)
    expect(hasSelectedScreenSource({ windowId: 'window:screencapturekit:1' })).toBe(true)
    expect(hasSelectedScreenSource({ testPattern: true })).toBe(true)
    expect(hasSelectedScreenSource({ screenId: 'screen:avfoundation:7' })).toBe(true)
    expect(hasSelectedScreenSource({ cameraId: 'camera:1' })).toBe(false)
  })

  it('treats Linux portal monitor and window ids as screen-capable for layouts without calling them native', () => {
    expect(hasSelectedScreenSource({ screenId: PORTAL_MONITOR_SOURCE_ID })).toBe(true)
    expect(hasSelectedScreenSource({ windowId: PORTAL_WINDOW_SOURCE_ID })).toBe(true)
    expect(hasSelectedScreenSource({ screenId: 'screen:portal:0' })).toBe(false)
    expect(isPreviewFeedableScreenSourceId(PORTAL_MONITOR_SOURCE_ID)).toBe(true)
    expect(isPreviewFeedableWindowSourceId(PORTAL_WINDOW_SOURCE_ID)).toBe(true)
    expect(isPreviewFeedableScreenSourceId('screen:avfoundation:7')).toBe(false)
    expect(isPreviewFeedableScreenSourceId('screen:screencapturekit:1')).toBe(true)
    expect(
      isNativeCaptureDevice({
        id: PORTAL_MONITOR_SOURCE_ID,
        name: 'Screen (portal)',
        kind: 'screen',
        status: 'available'
      })
    ).toBe(false)
    expect(
      isNativeCaptureDevice({
        id: PORTAL_WINDOW_SOURCE_ID,
        name: 'Window (portal)',
        kind: 'window',
        status: 'available'
      })
    ).toBe(false)
  })

  it('requires a concrete camera id for camera layouts', () => {
    expect(hasSelectedCameraSource({ cameraId: 'camera:1' })).toBe(true)
    expect(hasSelectedCameraSource({ screenId: 'screen:1' })).toBe(false)
  })
})

describe('previewDeviceRefreshSignature', () => {
  it('changes when a selected device permission state changes without changing list length', () => {
    const camera: Device = {
      id: 'camera:avfoundation-native:abc',
      name: 'MacBook Pro Camera',
      kind: 'camera',
      status: 'permission-required'
    }
    const blocked: Device[] = [camera]
    const available: Device[] = [
      {
        ...camera,
        status: 'available'
      }
    ]

    expect(previewDeviceRefreshSignature(blocked)).not.toBe(
      previewDeviceRefreshSignature(available)
    )
  })
})

describe('normalizeMicrophoneSyncOffsetMs', () => {
  it('preserves exact measured millisecond offsets when the user has set one', () => {
    expect(normalizeMicrophoneSyncOffsetMs(-166)).toBe(-166)
    expect(
      normalizeAudioSettings({ microphoneSyncOffsetMs: -166, microphoneSyncOffsetUserSet: true })
        .microphoneSyncOffsetMs
    ).toBe(-166)
  })

  it('applies the structural default (0) until the user sets an offset', () => {
    // Alignment happens in the backend via the video epoch; this offset is a pure
    // manual trim. Stored non-user-set values (e.g. the old -750 calibration)
    // migrate back to 0 on load.
    expect(normalizeAudioSettings({ microphoneSyncOffsetMs: -750 }).microphoneSyncOffsetMs).toBe(0)
    expect(normalizeAudioSettings({}).microphoneSyncOffsetMs).toBe(0)
  })

  it('clamps to the backend-supported range', () => {
    expect(normalizeMicrophoneSyncOffsetMs(-1200)).toBe(-1000)
    expect(normalizeMicrophoneSyncOffsetMs(1200)).toBe(1000)
  })

  it('uses the provided fallback when the value is not numeric', () => {
    expect(normalizeMicrophoneSyncOffsetMs('nope', -120)).toBe(-120)
  })
})

describe('system audio settings (plan 069)', () => {
  it('defaults to Off at -6 dB', () => {
    expect(defaultCaptureConfig.audio.systemAudioEnabled).toBe(false)
    expect(defaultCaptureConfig.audio.systemAudioGainDb).toBe(-6)
  })

  it('loads a config stored before system audio existed as Off at -6 dB', () => {
    const legacy = normalizeAudioSettings({
      microphoneGainDb: 4,
      microphoneMuted: true,
      microphoneSyncOffsetMs: 0
    })
    expect(legacy).toStrictEqual({
      microphoneNoiseSuppression: 'off',
      microphoneGainDb: 4,
      microphoneMuted: true,
      microphoneSyncOffsetMs: 0,
      microphoneSyncOffsetUserSet: false,
      systemAudioEnabled: false,
      systemAudioGainDb: -6,
      systemAudioEchoGuard: true
    })
    expect(normalizeAudioSettings(undefined).systemAudioEnabled).toBe(false)
    expect(normalizeAudioSettings({ systemAudioEchoGuard: false }).systemAudioEchoGuard).toBe(false)
    expect(normalizeAudioSettings(null).systemAudioGainDb).toBe(-6)
  })

  it('treats anything but an explicit true as Off', () => {
    expect(normalizeAudioSettings({ systemAudioEnabled: true }).systemAudioEnabled).toBe(true)
    expect(normalizeAudioSettings({ systemAudioEnabled: false }).systemAudioEnabled).toBe(false)
    for (const junk of ['true', 1, null, {}]) {
      expect(normalizeAudioSettings({ systemAudioEnabled: junk }).systemAudioEnabled).toBe(false)
    }
  })

  it('clamps the level to -24..+12 dB and falls back to -6 for junk', () => {
    expect(normalizeAudioSettings({ systemAudioGainDb: -3 }).systemAudioGainDb).toBe(-3)
    expect(normalizeAudioSettings({ systemAudioGainDb: -60 }).systemAudioGainDb).toBe(-24)
    expect(normalizeAudioSettings({ systemAudioGainDb: 40 }).systemAudioGainDb).toBe(12)
    for (const junk of ['0', null, Number.NaN, Number.POSITIVE_INFINITY, true]) {
      expect(normalizeSystemAudioGainDb(junk)).toBe(-6)
    }
  })

  it('reads a stored config without system audio keys as Off', () => {
    seedStoredCaptureConfig(
      JSON.stringify({ audio: { microphoneGainDb: 2, microphoneMuted: false } })
    )
    expect(loadCaptureConfig().audio).toMatchObject({
      microphoneGainDb: 2,
      systemAudioEnabled: false,
      systemAudioGainDb: -6
    })
  })
})

describe('parseMicrophoneSyncOffsetInput', () => {
  it('keeps transient number-input drafts out of committed state', () => {
    expect(parseMicrophoneSyncOffsetInput('', -750)).toBeNull()
    expect(parseMicrophoneSyncOffsetInput('-', -750)).toBeNull()
    expect(parseMicrophoneSyncOffsetInput('+', -750)).toBeNull()
    expect(parseMicrophoneSyncOffsetInput('nope', -750)).toBeNull()
  })

  it('parses and clamps valid millisecond drafts', () => {
    expect(parseMicrophoneSyncOffsetInput('-735', -750)).toBe(-735)
    expect(parseMicrophoneSyncOffsetInput('1200', -750)).toBe(1000)
    expect(parseMicrophoneSyncOffsetInput('-1200', -750)).toBe(-1000)
  })
})

describe('audio sync calibration helpers', () => {
  it('parses stable measure-av-sync JSON reports', () => {
    const parsed = parseAudioSyncRecommendationJson(
      JSON.stringify({
        schemaVersion: 1,
        pass: true,
        medianOffsetMs: 46,
        currentMicrophoneSyncOffsetMs: -120,
        recommendedMicrophoneSyncOffsetMs: -166,
        targetMs: 100,
        pairCount: 31,
        failures: [],
        warnings: ['within target']
      })
    )

    expect(parsed).toEqual({
      ok: true,
      recommendation: {
        pass: true,
        medianOffsetMs: 46,
        currentMicrophoneSyncOffsetMs: -120,
        recommendedMicrophoneSyncOffsetMs: -166,
        targetMs: 100,
        pairCount: 31,
        failures: [],
        warnings: ['within target']
      }
    })
  })

  it('rejects unsupported or malformed measurement JSON', () => {
    expect(parseAudioSyncRecommendationJson('nope')).toMatchObject({ ok: false })
    expect(parseAudioSyncRecommendationJson('{}')).toEqual({
      ok: false,
      error: 'The measurement JSON needs schemaVersion 1.'
    })
  })

  it('formats measured lag direction for operators', () => {
    expect(formatMeasuredAudioLag(121.4)).toBe('Audio lags video by 121 ms')
    expect(formatMeasuredAudioLag(-80.2)).toBe('Audio leads video by 80 ms')
    expect(formatMeasuredAudioLag(0)).toBe('Audio is aligned at 0 ms')
    expect(formatMeasuredAudioLag(null)).toBe('Not measured yet')
  })

  it('explains unavailable recommendations without changing audio settings', () => {
    const audio = {
      ...defaultCaptureConfig.audio,
      microphoneGainDb: 3,
      microphoneMuted: true
    }
    const recommendation = {
      medianOffsetMs: null,
      recommendedMicrophoneSyncOffsetMs: null,
      pairCount: 0,
      pass: false
    }

    expect(audioSyncCalibrationState(recommendation, audio)).toMatchObject({
      status: 'unavailable',
      canApply: false,
      recommendedOffsetMs: null
    })
    expect(applyAudioSyncRecommendation(audio, recommendation)).toBe(audio)
  })

  it('applies measured recommendations while preserving other audio controls', () => {
    const audio = {
      ...defaultCaptureConfig.audio,
      microphoneGainDb: 4,
      microphoneMuted: true,
      microphoneSyncOffsetMs: -120,
      microphoneSyncOffsetUserSet: true
    }
    const recommendation = {
      medianOffsetMs: 46,
      currentMicrophoneSyncOffsetMs: -120,
      recommendedMicrophoneSyncOffsetMs: -166,
      targetMs: 100,
      pairCount: 31,
      pass: true
    }

    expect(audioSyncCalibrationState(recommendation, audio)).toMatchObject({
      status: 'optional',
      canApply: true,
      recommendedOffsetMs: -166
    })
    expect(applyAudioSyncRecommendation(audio, recommendation)).toEqual({
      ...audio,
      microphoneSyncOffsetMs: -166,
      microphoneSyncOffsetUserSet: true
    })
  })

  it('recommends target misses and clamps imported recommendations', () => {
    const audio = {
      ...defaultCaptureConfig.audio,
      microphoneSyncOffsetMs: -900,
      microphoneSyncOffsetUserSet: true
    }
    const recommendation = {
      medianOffsetMs: 300,
      currentMicrophoneSyncOffsetMs: -900,
      recommendedMicrophoneSyncOffsetMs: -1200,
      targetMs: 100,
      pairCount: 4,
      pass: false
    }

    expect(audioSyncCalibrationState(recommendation, audio)).toMatchObject({
      status: 'recommended',
      canApply: true,
      recommendedOffsetMs: -1000
    })
  })

  it('resets calibration back to the structural default', () => {
    const audio = {
      ...defaultCaptureConfig.audio,
      microphoneGainDb: -2,
      microphoneSyncOffsetMs: -166,
      microphoneSyncOffsetUserSet: true
    }

    expect(resetAudioSyncCalibration(audio)).toEqual({
      ...audio,
      microphoneSyncOffsetMs: 0,
      microphoneSyncOffsetUserSet: false
    })
  })
})

describe('videoPresets', () => {
  it('includes first-class 4K recording and platform-safe streaming presets', () => {
    expect(videoPresets['record-4k30']).toMatchObject({
      width: 3840,
      height: 2160,
      fps: 30,
      bitrateKbps: 30000
    })
    expect(videoPresets['record-4k60-experimental']).toMatchObject({
      width: 3840,
      height: 2160,
      fps: 60,
      bitrateKbps: 50000
    })
    expect(videoPresets['stream-safe-1080p30']).toMatchObject({
      width: 1920,
      height: 1080,
      fps: 30,
      bitrateKbps: 6000
    })
    expect(videoPresets['stream-safe-1080p60']).toMatchObject({
      width: 1920,
      height: 1080,
      fps: 60,
      bitrateKbps: 6000
    })
    expect(videoPresets['stream-youtube-1080p30']).toEqual({
      preset: 'stream-youtube-1080p30',
      width: 1920,
      height: 1080,
      fps: 30,
      bitrateKbps: 10000
    })
    expect(videoPresets['stream-youtube-1080p60']).toEqual({
      preset: 'stream-youtube-1080p60',
      width: 1920,
      height: 1080,
      fps: 60,
      bitrateKbps: 12000
    })
    expect(videoPresets['stream-youtube-4k30']).toMatchObject({
      width: 3840,
      height: 2160,
      fps: 30,
      bitrateKbps: 30000
    })
  })

  it('normalizes persisted first-class presets through the shared map', () => {
    expect(normalizeVideoSettings({ preset: 'record-4k30' })).toEqual(videoPresets['record-4k30'])
    expect(normalizeVideoSettings({ preset: 'stream-safe-1080p30' })).toEqual(
      videoPresets['stream-safe-1080p30']
    )
    expect(normalizeVideoSettings({ preset: 'stream-youtube-4k30' })).toEqual(
      videoPresets['stream-youtube-4k30']
    )
    expect(
      normalizeVideoSettings({
        preset: 'stream-youtube-1080p60',
        width: 1280,
        height: 720,
        fps: 24,
        bitrateKbps: 1000
      })
    ).toEqual(videoPresets['stream-youtube-1080p60'])
    const normalizedStreaming = normalizeStreamingSettings({
      defaultOutputPreset: 'stream-youtube-1080p30',
      defaultBitrateKbps: 1234,
      targets: [
        {
          id: 'youtube',
          platform: 'youtube',
          outputPreset: 'stream-youtube-1080p60',
          outputBitrateKbps: 2345
        }
      ]
    })
    expect(normalizedStreaming).toMatchObject({
      defaultOutputPreset: 'stream-youtube-1080p30',
      defaultBitrateKbps: 10000
    })
    expect(normalizedStreaming.targets[0]).toMatchObject({
      platform: 'youtube',
      outputPreset: 'stream-youtube-1080p60',
      outputBitrateKbps: 12000
    })
    expect(STREAM_OUTPUT_GOP_SECONDS).toBe(2)
  })
})

describe('videoProfileCompatibility', () => {
  it('resolves the stream output video from enabled streaming defaults', () => {
    const config = captureConfigFixture()
    config.video = videoPresets['record-4k30']
    config.streaming = {
      ...config.streaming,
      enabled: true,
      defaultOutputPreset: 'stream-safe-1080p30',
      defaultBitrateKbps: 4500
    }

    expect(streamOutputVideoSettings(config.video, config.streaming)).toEqual({
      ...videoPresets['stream-safe-1080p30'],
      bitrateKbps: 4500
    })
  })

  it('uses one provider-safe profile for mixed destinations without a proven split role', () => {
    const config = captureConfigFixture()
    config.video = videoPresets['record-4k30']
    config.streaming = {
      ...config.streaming,
      enabled: true,
      defaultOutputPreset: 'stream-youtube-4k30',
      defaultBitrateKbps: 30000,
      targets: config.streaming.targets.map((target) => ({
        ...target,
        enabled: target.id === 'youtube' || target.platform === 'twitch'
      }))
    }

    const outputs = streamOutputVideosForTargets(config.video, config.streaming)
    const youtube = outputs.find((output) => output.target?.id === 'youtube')
    const twitch = outputs.find((output) => output.target?.platform === 'twitch')

    expect(youtube?.video).toEqual(videoPresets['stream-safe-1080p30'])
    expect(twitch?.video).toEqual(videoPresets['stream-safe-1080p30'])
  })

  it('keeps exact higher-rate YouTube-only 1080p profiles', () => {
    for (const preset of ['stream-youtube-1080p30', 'stream-youtube-1080p60'] as const) {
      const config = captureConfigFixture()
      config.streaming = {
        ...config.streaming,
        enabled: true,
        defaultOutputPreset: preset,
        defaultBitrateKbps: 1234,
        targets: config.streaming.targets.map((target) => ({
          ...target,
          enabled: target.id === 'youtube'
        }))
      }

      const plan = resolveProviderStreamOutputPlan(config.video, config.streaming)
      expect(plan.streamVideo).toEqual(videoPresets[preset])
      expect(plan.targets).toHaveLength(1)
      expect(plan.targets[0].video).toEqual(videoPresets[preset])
      expect(plan.separateEncodedOutputRole).toBe(false)
    }
  })

  it('resolves a retained YouTube 10 Mbps default to a Basic-safe Twitch/X profile', () => {
    for (const platform of ['twitch', 'x'] as const) {
      const config = captureConfigFixture()
      config.streaming = {
        ...config.streaming,
        enabled: true,
        defaultOutputPreset: 'stream-youtube-1080p30',
        defaultBitrateKbps: 10000,
        enabledTargetIds: [platform],
        targets: config.streaming.targets.map((target) => ({
          ...target,
          enabled: target.platform === platform
        }))
      }

      const plan = resolveProviderStreamOutputPlan(config.video, config.streaming)
      expect(plan.streamVideo).toEqual(videoPresets['stream-safe-1080p30'])
      expect(plan.targets).toHaveLength(1)
      expect(plan.targets[0]).toMatchObject({
        target: { platform },
        video: videoPresets['stream-safe-1080p30']
      })
    }
  })

  it('uses higher YouTube rate in a mixed session only with a proven separate role', () => {
    const config = captureConfigFixture()
    config.video = videoPresets['stream-safe-1080p30']
    config.streaming = {
      ...config.streaming,
      enabled: true,
      defaultOutputPreset: 'stream-youtube-1080p30',
      defaultBitrateKbps: 10000,
      targets: config.streaming.targets.map((target) => ({
        ...target,
        enabled: target.id === 'youtube' || target.platform === 'twitch'
      }))
    }

    const shared = resolveProviderStreamOutputPlan(config.video, config.streaming, {
      recordEnabled: true,
      separateEncodedOutputRoleAvailable: false
    })
    expect(shared.separateEncodedOutputRole).toBe(false)
    expect(shared.targets.every(({ video }) => video.bitrateKbps <= 6000)).toBe(true)

    const split = resolveProviderStreamOutputPlan(config.video, config.streaming, {
      recordEnabled: true,
      separateEncodedOutputRoleAvailable: true
    })
    expect(split.separateEncodedOutputRole).toBe(true)
    expect(split.targets.find(({ target }) => target?.id === 'youtube')?.video).toEqual(
      videoPresets['stream-youtube-1080p30']
    )
    expect(split.targets.find(({ target }) => target?.platform === 'twitch')?.video).toEqual(
      videoPresets['stream-safe-1080p30']
    )
  })

  it('validates provider-only high rates and rejects unsupported 4K60', () => {
    expect(
      streamVideoProfileValidationReason(videoPresets['stream-youtube-1080p60'], 'youtube')
    ).toBeNull()
    expect(
      streamVideoProfileValidationReason(videoPresets['stream-youtube-1080p60'], 'twitch')
    ).toContain('only for YouTube')
    expect(
      streamVideoProfileValidationReason({
        preset: 'custom',
        width: 3840,
        height: 2160,
        fps: 60,
        bitrateKbps: 30000
      })
    ).toContain('exact YouTube 4K30')
  })

  it('lets an explicit target output override the platform default', () => {
    const config = captureConfigFixture()
    config.streaming = {
      ...config.streaming,
      enabled: true
    }
    const twitch = {
      ...config.streaming.targets.find((target) => target.platform === 'twitch')!,
      enabled: true,
      outputPreset: 'stream-safe-1080p60' as const,
      outputBitrateKbps: 5500
    }

    expect(streamOutputVideoForTarget(config.video, config.streaming, twitch)).toEqual({
      ...videoPresets['stream-safe-1080p60'],
      bitrateKbps: 5500
    })
  })

  it('uses the enabled Twitch 1080p override for a 4K-default auxiliary canvas', () => {
    const config = captureConfigFixture()
    config.video = videoPresets['record-4k30']
    config.streaming = {
      ...config.streaming,
      enabled: true,
      defaultOutputPreset: 'stream-youtube-4k30',
      defaultBitrateKbps: 30000,
      targets: config.streaming.targets.map((target) =>
        target.platform === 'twitch'
          ? {
              ...target,
              enabled: true,
              outputPreset: 'stream-safe-1080p30',
              outputBitrateKbps: 6000
            }
          : { ...target, enabled: target.id === 'youtube' }
      )
    }

    expect(streamOutputVideoSettings(config.video, config.streaming)).toEqual(
      videoPresets['stream-youtube-4k30']
    )
    expect(auxiliaryStreamOutputVideoSettings(config.video, config.streaming)).toEqual(
      videoPresets['stream-safe-1080p30']
    )
  })

  it('falls back to the recording canvas when enabled targets share its profile', () => {
    const config = captureConfigFixture()
    config.video = videoPresets['record-4k30']
    config.streaming = {
      ...config.streaming,
      enabled: true,
      defaultOutputPreset: 'stream-youtube-4k30',
      defaultBitrateKbps: 30000,
      targets: config.streaming.targets.map((target) => ({
        ...target,
        enabled: target.id === 'youtube'
      }))
    }

    expect(auxiliaryStreamOutputVideoSettings(config.video, config.streaming)).toEqual(config.video)
  })

  it('warns (never blocks) on 4K local recording while streaming — the reproduced freeze profile', () => {
    // docs/live-video-freeze-incident-plan.md: split-output 4K record + stream
    // drops recorded video to ~8fps. Warning only, until LVF2–LVF4 land.
    const config = captureConfigFixture()
    config.recordEnabled = true
    config.streamEnabled = true
    config.video = videoPresets['record-4k30']
    config.streaming = {
      ...config.streaming,
      enabled: true,
      defaultOutputPreset: 'stream-safe-1080p30',
      defaultBitrateKbps: 6000
    }

    const result = videoProfileCompatibility(config)
    expect(result.blockingReason).toBeNull()
    expect(result.warning).toMatch(/4K local recording while livestreaming/)
  })

  it('never blocks, and only the 4K record+stream profile warns', () => {
    // Guardrails stay removed (owner 2026-06-24) except the freeze-incident
    // warning above; everything else passes clean and the backend rejects
    // genuinely-unsupported combinations at runtime.
    const cleanCases: Parameters<typeof videoProfileCompatibility>[0][] = [
      { recordEnabled: false, streamEnabled: true, video: videoPresets['record-4k30'] },
      { recordEnabled: false, streamEnabled: true, video: videoPresets['stream-1080p60'] },
      {
        recordEnabled: true,
        streamEnabled: false,
        video: videoPresets['record-4k60-experimental']
      }
    ]
    for (const config of cleanCases) {
      expect(videoProfileCompatibility(config)).toEqual({ blockingReason: null, warning: null })
    }
    const warned = videoProfileCompatibility({
      recordEnabled: true,
      streamEnabled: true,
      video: videoPresets['record-4k30']
    })
    expect(warned.blockingReason).toBeNull()
    expect(warned.warning).not.toBeNull()
  })
})

describe('persistable capture settings', () => {
  it('keeps live microphone gain and mute as next-session defaults', () => {
    const config = captureConfigFixture()
    config.audio = {
      ...config.audio,
      microphoneGainDb: 6,
      microphoneMuted: true
    }

    expect(persistableCaptureConfig(config).audio).toMatchObject({
      microphoneGainDb: 6,
      microphoneMuted: true
    })
  })
})

describe('prepared YouTube completion targets', () => {
  const streamingWithPreparedYouTube = (
    status: 'ready' | 'connecting' | 'live' | 'warning' | 'failed' | 'stopped' | undefined,
    enabled = true
  ) => ({
    ...defaultCaptureConfig.streaming,
    targets: defaultCaptureConfig.streaming.targets.map((target) =>
      target.id === 'youtube'
        ? {
            ...target,
            enabled,
            authMode: 'oauth' as const,
            platformBroadcastId: 'broadcast-1',
            platformStreamId: 'stream-1',
            ...(status ? { status: { state: status } } : { status: undefined })
          }
        : target
    )
  })

  it.each(['ready', 'connecting', 'live', 'warning', 'failed', undefined] as const)(
    'includes a prepared broadcast in %s state',
    (status) => {
      expect(preparedYouTubeCompletionTargets(streamingWithPreparedYouTube(status))).toHaveLength(1)
    }
  )

  it('includes disabled prepared broadcasts but excludes already stopped broadcasts', () => {
    expect(
      preparedYouTubeCompletionTargets(streamingWithPreparedYouTube('connecting', false))
    ).toHaveLength(1)
    expect(
      preparedYouTubeCompletionTargets(streamingWithPreparedYouTube('stopped', false))
    ).toHaveLength(0)
  })
})

describe('prepared X completion targets', () => {
  const streamingWithPreparedX = (
    state: 'ready' | 'connecting' | 'live' | 'warning',
    options: { enabled?: boolean; redactedUrl?: string } = {}
  ) => ({
    ...defaultCaptureConfig.streaming,
    targets: defaultCaptureConfig.streaming.targets.map((target) =>
      target.platform === 'x'
        ? {
            ...target,
            enabled: options.enabled ?? true,
            authMode: 'oauth' as const,
            platformBroadcastId: 'x-identifier-1',
            platformStreamId: 'x-media-key-1',
            status: {
              state,
              ...(options.redactedUrl ? { redactedUrl: options.redactedUrl } : {})
            }
          }
        : target
    )
  })

  it('includes live X broadcasts even after the destination is disabled', () => {
    expect(
      preparedXCompletionTargets(streamingWithPreparedX('live', { enabled: false }))
    ).toHaveLength(1)
  })

  it('keeps legacy published-warning cleanup when a share URL proves publish returned', () => {
    expect(
      preparedXCompletionTargets(
        streamingWithPreparedX('warning', { redactedUrl: 'https://x.com/i/broadcasts/actual' })
      )
    ).toHaveLength(1)
    expect(preparedXCompletionTargets(streamingWithPreparedX('warning'))).toHaveLength(0)
  })

  it.each(['ready', 'connecting'] as const)(
    'does not mistake a prepared %s region identifier for a broadcast ID',
    (state) => {
      expect(preparedXCompletionTargets(streamingWithPreparedX(state))).toHaveLength(0)
    }
  )
})

describe('legacy stream key migration', () => {
  it('detects legacy top-level stream keys that need backend storage', () => {
    const config = captureConfigFixture()
    config.rtmpPreset = 'twitch'
    config.streamKey = ' fixture-top-level-key '

    expect(legacyStreamKeyMigrationCandidates(config)).toEqual([
      { targetId: 'twitch', streamKey: 'fixture-top-level-key' }
    ])
  })

  it('detects per-target plaintext keys that do not already have secret refs', () => {
    const config = captureConfigFixture()
    config.streaming.targets = config.streaming.targets.map((target) =>
      target.id === 'youtube'
        ? { ...target, streamKey: ' fixture-youtube-key ', streamKeyPresent: true }
        : target
    )

    expect(legacyStreamKeyMigrationCandidates(config)).toEqual([
      { targetId: 'youtube', streamKey: 'fixture-youtube-key' }
    ])
  })

  it('clears plaintext keys from persisted config after backend store succeeds', () => {
    const config = captureConfigFixture()
    config.rtmpPreset = 'youtube'
    config.streamKey = 'fixture-legacy-key'
    config.streaming.enabled = true
    config.streaming.targets = config.streaming.targets.map((target) =>
      target.id === 'youtube'
        ? {
            ...target,
            enabled: true,
            streamKey: 'fixture-legacy-key',
            streamKeyPresent: true
          }
        : target
    )

    const migrated = applyStoredManualStreamKeyResult(config, 'youtube', {
      streamKeySecretRef: 'stream-target:youtube:manual-stream-key',
      streamKeyPresent: true,
      streamKeyHint: '****-key',
      previousStreamKeyPresent: false
    })
    const persisted = persistableCaptureConfig(migrated)
    const youtube = persisted.streaming.targets.find((target) => target.id === 'youtube')

    expect(migrated.streamKey).toBe('')
    expect(youtube?.streamKey).toBe('')
    expect(persisted.streamKey).toBe('')
    expect(JSON.stringify(persisted)).not.toContain('fixture-legacy-key')
  })

  it('does not persist the dev synthetic diagnostic source', () => {
    const config = captureConfigFixture()
    config.sources = {
      ...config.sources,
      screenId: 'screen:screencapturekit:1',
      screenName: 'Display 1',
      testPattern: true
    }

    expect(persistableCaptureConfig(config).sources).toMatchObject({
      screenId: 'screen:screencapturekit:1',
      screenName: 'Display 1'
    })
    expect(persistableCaptureConfig(config).sources.testPattern).toBeUndefined()
  })

  it('heals old persisted configs that still contain the synthetic diagnostic source', () => {
    seedStoredCaptureConfig(
      JSON.stringify({
        sources: {
          screenId: 'screen:screencapturekit:1',
          screenName: 'Display 1',
          testPattern: true
        }
      })
    )

    expect(loadCaptureConfig().sources).toMatchObject({
      screenId: 'screen:screencapturekit:1',
      screenName: 'Display 1',
      testPattern: false
    })
  })

  it('keeps per-mode scene memory across reloads and heals cross-class values', () => {
    seedStoredCaptureConfig(
      JSON.stringify({
        lastHorizontalPreset: 'side-by-side',
        lastVerticalPreset: 'vertical-split'
      })
    )
    expect(loadCaptureConfig()).toMatchObject({
      lastHorizontalPreset: 'side-by-side',
      lastVerticalPreset: 'vertical-split'
    })

    // A cross-class or junk memory would strand the mode toggle — reset it.
    seedStoredCaptureConfig(
      JSON.stringify({
        lastHorizontalPreset: 'vertical-split',
        lastVerticalPreset: 'diagonal'
      })
    )
    expect(loadCaptureConfig()).toMatchObject({
      lastHorizontalPreset: 'screen-camera',
      lastVerticalPreset: 'vertical-camera-top'
    })
  })
})

describe('per-mode scene memory and the mode toggle', () => {
  it('remembers a committed preset in its own mode slot only', () => {
    expect(layoutPresetMemoryPatch('side-by-side')).toEqual({
      lastHorizontalPreset: 'side-by-side'
    })
    expect(layoutPresetMemoryPatch('vertical-screen-camera')).toEqual({
      lastVerticalPreset: 'vertical-screen-camera'
    })
  })

  it('the toggle names each orientation by its default layout, never the memory (plan 231 D4)', () => {
    // The scene on stream goes on in its own layout there; the preset only
    // names the orientation, and the remembered presets steer nothing.
    expect(ORIENTATION_DEFAULT_PRESET).toEqual({
      horizontal: 'screen-camera',
      vertical: 'vertical-camera-top'
    })
    for (const orientation of ['horizontal', 'vertical'] as const)
      expect(layoutPresetOrientation(ORIENTATION_DEFAULT_PRESET[orientation])).toBe(orientation)
  })
})

describe('buildCaptureSources / buildCameraSources / buildMicrophoneSources', () => {
  const captureDevices: Device[] = [
    { id: 'screen:1', name: 'Display 1', kind: 'screen', status: 'available' },
    { id: 'window:1', name: 'Notes', kind: 'window', status: 'available' }
  ]
  const cameras: Device[] = [
    { id: 'cam:1', name: 'FaceTime HD', kind: 'camera', status: 'available' }
  ]
  const microphones: Device[] = [
    { id: 'mic:1', name: 'MacBook Mic', kind: 'microphone', status: 'available' }
  ]

  it('selects a screen and clears any window selection', () => {
    const next = buildCaptureSources(
      { windowId: 'window:9', testPattern: true },
      captureDevices,
      'screen:1'
    )
    expect(next.screenId).toBe('screen:1')
    expect(next.screenName).toBe('Display 1')
    expect(next.windowId).toBeUndefined()
    expect(next.testPattern).toBe(false)
  })

  it('selects a window and clears any screen selection', () => {
    const next = buildCaptureSources({ screenId: 'screen:1' }, captureDevices, 'window:1')
    expect(next.windowId).toBe('window:1')
    expect(next.windowName).toBe('Notes')
    expect(next.screenId).toBeUndefined()
  })

  it('clears the capture source for an unknown id', () => {
    const next = buildCaptureSources({ screenId: 'screen:1' }, captureDevices, undefined)
    expect(next.screenId).toBeUndefined()
    expect(next.windowId).toBeUndefined()
  })

  it('sets camera id + name, preserving other sources', () => {
    const next = buildCameraSources({ screenId: 'screen:1' }, cameras, 'cam:1')
    expect(next.cameraId).toBe('cam:1')
    expect(next.cameraName).toBe('FaceTime HD')
    expect(next.screenId).toBe('screen:1')
  })

  // Plan 080 S4: the Camera row's Off is a choice, not an empty slot.
  it('records an explicit camera Off and clears it when a camera is picked', () => {
    const off = buildCameraSources({ screenId: 'screen:1', cameraId: 'cam:1' }, cameras, undefined)
    expect(off).toMatchObject({ screenId: 'screen:1', cameraOff: true })
    expect(off.cameraId).toBeUndefined()
    expect(off.cameraName).toBeUndefined()
    const on = buildCameraSources(off, cameras, 'cam:1')
    expect(on).toMatchObject({ cameraId: 'cam:1', cameraName: 'FaceTime HD' })
    expect(on.cameraOff).toBeUndefined()
  })

  it('sets microphone id + name and records an explicit None for undefined', () => {
    const set = buildMicrophoneSources({}, microphones, 'mic:1')
    expect(set.microphoneId).toBe('mic:1')
    expect(set.microphoneName).toBe('MacBook Mic')
    expect(set.microphoneOff).toBeUndefined()
    const cleared = buildMicrophoneSources({ microphoneId: 'mic:1' }, microphones, undefined)
    expect(cleared.microphoneId).toBeUndefined()
    expect(cleared.microphoneName).toBeUndefined()
    expect(cleared.microphoneOff).toBe(true)
    expect(buildMicrophoneSources(cleared, microphones, 'mic:1').microphoneOff).toBeUndefined()
  })
})

describe('mergeSourceKind', () => {
  const stale: SourceSelection = {
    screenId: 'screen:1',
    screenName: 'Old Screen',
    cameraId: 'cam:old',
    cameraName: 'Old Cam',
    microphoneId: 'mic:1',
    microphoneName: 'Old Mic'
  }
  const latest: SourceSelection = {
    screenId: 'screen:2',
    screenName: 'Confirmed Screen',
    cameraId: 'cam:new',
    cameraName: 'Confirmed Cam',
    microphoneId: 'mic:1',
    microphoneName: 'Old Mic'
  }

  it('applies only the picked kind onto the latest selection', () => {
    const picked = { ...stale, microphoneId: 'mic:2', microphoneName: 'New Mic' }
    expect(mergeSourceKind(latest, picked, 'microphone')).toEqual({
      ...latest,
      microphoneId: 'mic:2',
      microphoneName: 'New Mic'
    })
    const camera = { ...stale, cameraId: undefined, cameraName: undefined, cameraOff: true }
    expect(mergeSourceKind(latest, camera, 'camera')).toEqual({
      ...latest,
      cameraId: undefined,
      cameraName: undefined,
      cameraOff: true
    })
  })

  it('moves the whole capture identity together', () => {
    const picked: SourceSelection = {
      ...stale,
      screenId: undefined,
      screenName: undefined,
      windowId: 'window:9',
      windowName: 'Editor',
      testPattern: false
    }
    expect(mergeSourceKind({ ...latest, testPattern: true }, picked, 'capture')).toEqual({
      ...latest,
      screenId: undefined,
      screenName: undefined,
      windowId: 'window:9',
      windowName: 'Editor',
      testPattern: false
    })
  })
})

describe('normalizeCaptionsCaptureSettings', () => {
  it('defaults, validates, and migrates the pre-R1 boolean', async () => {
    const { normalizeCaptionsCaptureSettings } = await import('./capture')
    expect(normalizeCaptionsCaptureSettings(undefined)).toEqual({
      enabled: false,
      burnTarget: 'stream',
      styleId: 'classic',
      language: 'auto',
      styleRevision: 0,
      position: 'bottom',
      textSize: 'm'
    })
    // Pre-R1 config: burnInEnabled true meant the stream leg.
    expect(normalizeCaptionsCaptureSettings({ burnInEnabled: true })).toEqual({
      enabled: false,
      burnTarget: 'stream',
      styleId: 'glass',
      language: 'auto',
      styleRevision: 0,
      position: 'bottom',
      textSize: 'm'
    })
    // One switch (2026-11-20): nothing saved keeps captions off the stream.
    expect(normalizeCaptionsCaptureSettings({ burnInEnabled: false })).toEqual({
      enabled: false,
      burnTarget: 'stream',
      styleId: 'glass',
      language: 'auto',
      styleRevision: 0,
      position: 'bottom',
      textSize: 'm'
    })
    // A saved recording copy keeps the recording, now beside the stream;
    // junk falls back to the live stream only.
    expect(
      normalizeCaptionsCaptureSettings({
        burnTarget: 'recording',
        burnInEnabled: true,
        position: 'top',
        textSize: 'l'
      })
    ).toEqual({
      enabled: false,
      burnTarget: 'both',
      styleId: 'glass',
      language: 'auto',
      styleRevision: 0,
      position: 'top',
      textSize: 'l'
    })
    expect(normalizeCaptionsCaptureSettings({ burnTarget: 'sideways' as never })).toEqual({
      enabled: false,
      burnTarget: 'stream',
      styleId: 'glass',
      language: 'auto',
      styleRevision: 0,
      position: 'bottom',
      textSize: 'm'
    })
  })

  it('keeps valid consent, language, style, and monotonic revision values', async () => {
    const { normalizeCaptionsCaptureSettings } = await import('./capture')
    expect(
      normalizeCaptionsCaptureSettings({
        enabled: true,
        burnTarget: 'both',
        styleId: 'high-contrast',
        language: ' es ',
        styleRevision: 7,
        position: 'top',
        textSize: 's'
      })
    ).toEqual({
      enabled: true,
      burnTarget: 'both',
      styleId: 'high-contrast',
      language: 'es',
      styleRevision: 7,
      position: 'top',
      textSize: 's'
    })
  })
})

// Owner, 2026-11-20: "If we turn on live captions, we turn on live
// captions." Until then a scene's captions switches set the saved target, so
// Live captions on could sit beside `off` (scene hid captions) or
// `recording` (scene kept them off the stream). The old flag is read once and
// dropped: Live captions on always means the live stream.
describe('the one-switch migration of the saved caption target', () => {
  it('turns every saved target into stream or both, keeping a recording copy', async () => {
    const { captionsOutputsFromSaved } = await import('./capture')
    expect(captionsOutputsFromSaved('off')).toBe('stream')
    expect(captionsOutputsFromSaved('stream')).toBe('stream')
    expect(captionsOutputsFromSaved('recording')).toBe('both')
    expect(captionsOutputsFromSaved('both')).toBe('both')
    expect(captionsOutputsFromSaved(undefined)).toBe('stream')
    expect(captionsOutputsFromSaved(42)).toBe('stream')
  })

  it('puts captions on the stream for a streamer whose scene hid them', async () => {
    const { normalizeCaptionsCaptureSettings } = await import('./capture')
    const hidden = normalizeCaptionsCaptureSettings({ enabled: true, burnTarget: 'off' })
    expect(hidden).toMatchObject({ enabled: true, burnTarget: 'stream' })
    const recordingOnly = normalizeCaptionsCaptureSettings({
      enabled: true,
      burnTarget: 'recording'
    })
    expect(recordingOnly).toMatchObject({ enabled: true, burnTarget: 'both' })
    // Idempotent: a second load changes nothing.
    expect(normalizeCaptionsCaptureSettings(hidden)).toEqual(hidden)
    expect(normalizeCaptionsCaptureSettings(recordingOnly)).toEqual(recordingOnly)
  })

  it('never turns captions on by itself: consent stays as saved', async () => {
    const { normalizeCaptionsCaptureSettings } = await import('./capture')
    expect(normalizeCaptionsCaptureSettings({ burnTarget: 'both' }).enabled).toBe(false)
  })
})

describe('freeform arrangement (plan phase 4)', () => {
  it('defaults legacy layouts to the preset arrangement with no overrides', () => {
    const layout = normalizeLayoutSettings({
      layoutPreset: 'screen-camera',
      cameraCorner: 'bottom-right',
      cameraSize: 'medium',
      cameraShape: 'rectangle',
      cameraMargin: 32
    })

    expect(layout.arrangementMode).toBe('preset')
    expect(layout.sourceTransformOverrides).toEqual({})
  })

  it('keeps freeform and its well-formed overrides across a persistence round-trip', () => {
    const persisted = persistableCaptureConfig({
      ...defaultCaptureConfig,
      layout: {
        ...defaultCaptureConfig.layout,
        arrangementMode: 'freeform',
        sourceTransformOverrides: {
          'source:base': { x: 0.05, y: 0.1, width: 0.6, height: 0.6 },
          'source:camera': { x: 0.7, y: 0.2, width: 0.25, height: 0.5 }
        }
      }
    })
    // The exact stored round-trip: serialize, parse, normalize.
    const layout = normalizeLayoutSettings(
      (JSON.parse(JSON.stringify(persisted)) as CaptureConfig).layout
    )

    expect(layout.arrangementMode).toBe('freeform')
    expect(layout.sourceTransformOverrides).toEqual({
      'source:base': { x: 0.05, y: 0.1, width: 0.6, height: 0.6 },
      'source:camera': { x: 0.7, y: 0.2, width: 0.25, height: 0.5 }
    })
  })

  it('drops malformed overrides instead of poisoning the scene commit', () => {
    const layout = normalizeLayoutSettings({
      arrangementMode: 'freeform',
      sourceTransformOverrides: {
        'source:base': { x: 0.1, y: 0.1, width: 0.5, height: 0.5 },
        'source:camera': { x: 'wide', y: 0.2, width: 0.25 },
        '': { x: 0, y: 0, width: 1, height: 1 }
      }
    } as unknown as Partial<CaptureConfig['layout']>)

    expect(layout.sourceTransformOverrides).toEqual({
      'source:base': { x: 0.1, y: 0.1, width: 0.5, height: 0.5 }
    })
  })

  it("keeps a screen's crop on its box and clamps it like the backend (plan 213 G2)", () => {
    const layout = normalizeLayoutSettings({
      arrangementMode: 'freeform',
      sourceTransformOverrides: {
        'source:base': {
          x: 0.1,
          y: 0.1,
          width: 0.5,
          height: 0.5,
          cropLeft: 0.25,
          cropTop: 0,
          cropRight: 1.5,
          cropBottom: 'lots'
        }
      }
    } as unknown as Partial<CaptureConfig['layout']>)

    expect(layout.sourceTransformOverrides).toEqual({
      'source:base': { x: 0.1, y: 0.1, width: 0.5, height: 0.5, cropLeft: 0.25, cropRight: 0.95 }
    })
  })

  it('reads the landscape screen framing, Fit unless Fill was chosen (plan 213 G3)', () => {
    expect(normalizeLayoutSettings({}).horizontalScreenFraming).toBe('fit')
    expect(
      normalizeLayoutSettings({ horizontalScreenFraming: 'fill' }).horizontalScreenFraming
    ).toBe('fill')
    expect(
      normalizeLayoutSettings({ horizontalScreenFraming: 'stretch' } as unknown as Partial<
        CaptureConfig['layout']
      >).horizontalScreenFraming
    ).toBe('fit')
  })

  it('keeps the vertical camera framing only while Fit (portrait camera plan)', () => {
    // A layout saved before the key existed reads as Fill: no key at all, and
    // an old ignored cameraFit: 'fit' stays as it was.
    const legacy = normalizeLayoutSettings({
      layoutPreset: 'vertical-camera-only',
      cameraFit: 'fit'
    })
    expect(legacy).not.toHaveProperty('verticalCameraFraming')
    expect(legacy.cameraFit).toBe('fit')
    // A GPUI-saved scene keeps its Fit through Electron.
    expect(
      normalizeLayoutSettings({
        layoutPreset: 'vertical-camera-only',
        verticalCameraFraming: 'fit'
      }).verticalCameraFraming
    ).toBe('fit')
    for (const junk of ['fill', 'stretch', null, 1])
      expect(
        normalizeLayoutSettings({ verticalCameraFraming: junk } as unknown as Partial<
          CaptureConfig['layout']
        >)
      ).not.toHaveProperty('verticalCameraFraming')
  })

  it('rejects junk arrangement modes back to preset', () => {
    expect(
      normalizeLayoutSettings({ arrangementMode: 'chaotic' } as unknown as Partial<
        CaptureConfig['layout']
      >).arrangementMode
    ).toBe('preset')
    expect(
      normalizeLayoutSettings({ sourceTransformOverrides: ['nope'] } as unknown as Partial<
        CaptureConfig['layout']
      >).sourceTransformOverrides
    ).toEqual({})
  })

  it('the simulcast leg never inherits freeform from the program, only from its scene', () => {
    const freeform = {
      arrangementMode: 'freeform' as const,
      sourceTransformOverrides: {
        'source:base': { x: 0.05, y: 0.1, width: 0.6, height: 0.6 }
      }
    }
    const vertical = {
      ...defaultCaptureConfig.layout,
      layoutPreset: 'vertical-camera-top' as const
    }
    const leg = simulcastLegLayout(
      { layouts: { vertical } },
      { ...defaultCaptureConfig.layout, ...freeform }
    )
    expect(leg.arrangementMode).toBe('preset')
    expect(leg.sourceTransformOverrides).toEqual({})
    // A scene arranged by hand in a 9:16 studio streams that arrangement.
    const arranged = simulcastLegLayout(
      { layouts: { vertical: { ...vertical, ...freeform } } },
      defaultCaptureConfig.layout
    )
    expect(arranged.arrangementMode).toBe('freeform')
    expect(arranged.sourceTransformOverrides).toEqual(freeform.sourceTransformOverrides)
  })
})

describe('camera shape and aspect (2026-07-06)', () => {
  it('defaults new fields for configs persisted before they existed', () => {
    const layout = normalizeLayoutSettings({
      layoutPreset: 'screen-camera',
      cameraCorner: 'bottom-right',
      cameraSize: 'medium',
      cameraShape: 'rectangle',
      cameraMargin: 32
    })

    expect(layout.cameraCornerRadiusPct).toBe(12)
    expect(layout.cameraAspect).toBe('source')
  })

  it('keeps valid persisted values and clamps the radius', () => {
    const layout = normalizeLayoutSettings({
      layoutPreset: 'screen-camera',
      cameraShape: 'rounded',
      cameraCornerRadiusPct: 900,
      cameraAspect: 'portrait'
    })

    expect(layout.cameraShape).toBe('rounded')
    expect(layout.cameraCornerRadiusPct).toBe(50)
    expect(layout.cameraAspect).toBe('portrait')
  })

  it('rejects junk shape/aspect values back to defaults', () => {
    const layout = normalizeLayoutSettings({ cameraShape: 'triangle', cameraAspect: 'ultrawide' })

    expect(layout.cameraShape).toBe('rectangle')
    expect(layout.cameraAspect).toBe('source')
  })

  it('migrates the dev-era vertical preset to its renamed variant', () => {
    // 'vertical' never shipped, but dev configs persisted it before the
    // orientation-mode split — mirror the backend serde alias.
    expect(normalizeLayoutSettings({ layoutPreset: 'vertical' }).layoutPreset).toBe(
      'vertical-camera-top'
    )
    expect(normalizeLayoutSettings({ layoutPreset: 'diagonal' }).layoutPreset).toBe(
      defaultCaptureConfig.layout.layoutPreset
    )
  })

  it("reads the GPUI app's several cameras as the one this app has", () => {
    // Plan 279: both apps share a profile. An unknown field or layout is
    // refused on its way to the backend, so no scene and no recording starts.
    for (const [stored, shown] of [
      ['dual-split', 'camera-only'],
      ['camera-pip', 'camera-only'],
      ['vertical-dual-split', 'vertical-camera-only'],
      ['vertical-camera-pip', 'vertical-camera-only']
    ]) {
      const layout = normalizeLayoutSettings({
        layoutPreset: stored,
        cameraOptions: { 'camera:2': { mirror: true } },
        cameraCloseUp: { zoomPct: 160, offsetX: 56, offsetY: 0 }
      })
      expect(layout.layoutPreset).toBe(shown)
      expect(layout).not.toHaveProperty('cameraOptions')
      expect(layout).not.toHaveProperty('cameraCloseUp')
    }
    seedStoredCaptureConfig(
      JSON.stringify({
        sources: {
          cameraId: 'camera:1',
          cameras: [{ id: 'camera:2' }],
          cameraCloseUp: 'camera:1'
        },
        layout: { layoutPreset: 'dual-split' },
        lastHorizontalPreset: 'dual-split'
      })
    )
    const config = loadCaptureConfig()
    expect(config.sources.cameraId).toBe('camera:1')
    expect(config.sources).not.toHaveProperty('cameras')
    expect(config.sources).not.toHaveProperty('cameraCloseUp')
    expect(config.layout.layoutPreset).toBe('camera-only')
    expect(config.lastHorizontalPreset).toBe(defaultCaptureConfig.lastHorizontalPreset)
  })
})

describe('verticalTwinVideo', () => {
  it('maps 1080p30 to the named vertical profile', () => {
    expect(verticalTwinVideo(videoPresets['tutorial-1080p30'])).toBe(
      videoPresets['vertical-1080x1920']
    )
    expect(verticalTwinVideo(videoPresets['stream-safe-1080p30'])).toBe(
      videoPresets['vertical-1080x1920']
    )
  })

  it('keeps every other chosen size and fps, turned on its side', () => {
    const twin = (preset: keyof typeof videoPresets) => {
      const { width, height, fps, bitrateKbps } = verticalTwinVideo(videoPresets[preset])
      return { width, height, fps, bitrateKbps }
    }
    expect(twin('tutorial-540p30')).toEqual({ width: 540, height: 960, fps: 30, bitrateKbps: 2500 })
    expect(twin('tutorial-720p30')).toEqual({
      width: 720,
      height: 1280,
      fps: 30,
      bitrateKbps: 4000
    })
    expect(twin('tutorial-1440p30')).toEqual({
      width: 1440,
      height: 2560,
      fps: 30,
      bitrateKbps: 8000
    })
    expect(twin('record-4k30')).toEqual({ width: 2160, height: 3840, fps: 30, bitrateKbps: 30000 })
    expect(twin('stream-safe-1080p60')).toEqual({
      width: 1080,
      height: 1920,
      fps: 60,
      bitrateKbps: 6000
    })
    const floor = { ...videoPresets.custom, width: 640, height: 360, fps: 24 }
    expect(verticalTwinVideo(floor)).toEqual({ ...floor, width: 360, height: 640 })
    expect(verticalTwinVideo(videoPresets['tutorial-720p30']).preset).toBe('custom')
  })
})

describe('vertical orientation video coupling', () => {
  const landscape = videoPresets['record-4k30']
  const vertical = videoPresets['vertical-1080x1920']

  it('entering vertical mode applies the portrait twin and remembers the landscape canvas', () => {
    const patch = verticalOrientationVideoPatch(
      'screen-camera',
      'vertical-camera-top',
      landscape,
      null
    )
    expect(patch).toEqual({
      video: { ...landscape, preset: 'custom', width: 2160, height: 3840 },
      verticalRestoreVideo: landscape
    })
  })

  it('720p30 enters vertical mode at 720x1280 and comes back at 1280x720 (retest 152)', () => {
    const chosen = videoPresets['tutorial-720p30']
    const entered = verticalOrientationVideoPatch(
      'screen-camera',
      'vertical-camera-top',
      chosen,
      null
    )
    expect(entered).toEqual({
      video: { ...chosen, preset: 'custom', width: 720, height: 1280 },
      verticalRestoreVideo: chosen
    })
    const left = verticalOrientationVideoPatch(
      'vertical-camera-top',
      'screen-camera',
      entered!.video,
      entered!.verticalRestoreVideo
    )
    expect(left).toEqual({ video: chosen, verticalRestoreVideo: null })
  })

  it('entering vertical mode keeps a canvas the user already made portrait', () => {
    const customPortrait = { ...landscape, preset: 'custom' as const, width: 1440, height: 2560 }
    expect(
      verticalOrientationVideoPatch('screen-only', 'vertical-screen-camera', customPortrait, null)
    ).toBeNull()
  })

  it('leaving vertical mode restores exactly the remembered landscape canvas once', () => {
    const patch = verticalOrientationVideoPatch(
      'vertical-camera-top',
      'screen-camera',
      vertical,
      landscape
    )
    expect(patch).toEqual({ video: landscape, verticalRestoreVideo: null })
  })

  it('leaving vertical mode falls back to the default landscape profile with nothing remembered', () => {
    const patch = verticalOrientationVideoPatch('vertical-split', 'side-by-side', vertical, null)
    expect(patch).toEqual({ video: defaultCaptureConfig.video, verticalRestoreVideo: null })
  })

  it('leaving vertical mode never clobbers a canvas the user already made landscape', () => {
    const patch = verticalOrientationVideoPatch(
      'vertical-camera-top',
      'screen-camera',
      landscape,
      vertical
    )
    expect(patch).toEqual({ video: landscape, verticalRestoreVideo: null })
  })

  it('is inert for same-orientation transitions', () => {
    expect(
      verticalOrientationVideoPatch('screen-camera', 'side-by-side', landscape, null)
    ).toBeNull()
    // Scene switches WITHIN vertical mode must never touch the canvas — this
    // is what keeps them live-safe during a running session.
    expect(
      verticalOrientationVideoPatch('vertical-camera-top', 'vertical-split', vertical, landscape)
    ).toBeNull()
    expect(
      verticalOrientationVideoPatch(
        'vertical-screen-camera',
        'vertical-screen-only',
        vertical,
        landscape
      )
    ).toBeNull()
  })
})

describe('canvas orientation lock (the Studio mode owns the orientation)', () => {
  const landscape2k = { ...videoPresets['tutorial-1440p30'] }

  it('transposes a landscape canvas entering a vertical scene and marks it Custom', () => {
    expect(coerceVideoToOrientation(landscape2k, 'vertical')).toEqual({
      ...landscape2k,
      preset: 'custom',
      width: 1440,
      height: 2560
    })
  })

  it('transposes a portrait canvas under a horizontal scene', () => {
    const portrait = { ...videoPresets['vertical-1080x1920'] }
    expect(coerceVideoToOrientation(portrait, 'horizontal')).toEqual({
      ...portrait,
      preset: 'custom',
      width: 1920,
      height: 1080
    })
  })

  it('keeps a matching canvas untouched, preset included', () => {
    expect(coerceVideoToOrientation(landscape2k, 'horizontal')).toBe(landscape2k)
    const portrait = videoPresets['vertical-1080x1920']
    expect(coerceVideoToOrientation(portrait, 'vertical')).toBe(portrait)
    // Square canvases belong to neither orientation — never touched.
    const square = { ...landscape2k, preset: 'custom' as const, width: 1080, height: 1080 }
    expect(coerceVideoToOrientation(square, 'vertical')).toBe(square)
    expect(coerceVideoToOrientation(square, 'horizontal')).toBe(square)
  })

  it('offers only same-orientation one-click resolutions per mode', () => {
    for (const option of resolutionOptionsForOrientation('vertical')) {
      expect(option.height).toBeGreaterThan(option.width)
    }
    for (const option of resolutionOptionsForOrientation('horizontal')) {
      expect(option.width).toBeGreaterThan(option.height)
    }
    // The vertical list is the transposed twin of the landscape list, so the
    // quality ladder is identical in both modes.
    expect(
      resolutionOptionsForOrientation('vertical').map(({ width, height }) => [height, width])
    ).toEqual(
      resolutionOptionsForOrientation('horizontal').map(({ width, height }) => [width, height])
    )
  })

  it('normalizes a persisted landscape canvas under a vertical scene on load', () => {
    // A pre-lock build could persist exactly the owner-screenshot state:
    // vertical-split scene with a landscape 2K canvas.
    seedStoredCaptureConfig(
      JSON.stringify({
        layout: { layoutPreset: 'vertical-split' },
        video: { preset: 'custom', width: 2560, height: 1440, fps: 30, bitrateKbps: 8000 }
      })
    )
    expect(loadCaptureConfig().video).toMatchObject({
      preset: 'custom',
      width: 1440,
      height: 2560
    })

    // And the remembered landscape profile can never be portrait.
    seedStoredCaptureConfig(
      JSON.stringify({
        layout: { layoutPreset: 'vertical-split' },
        video: { preset: 'custom', width: 1080, height: 1920, fps: 30, bitrateKbps: 9000 },
        verticalRestoreVideo: {
          preset: 'custom',
          width: 1080,
          height: 1920,
          fps: 30,
          bitrateKbps: 9000
        }
      })
    )
    expect(loadCaptureConfig().verticalRestoreVideo).toMatchObject({
      width: 1920,
      height: 1080
    })
  })
})

describe('microphone noise suppression settings', () => {
  it('keeps old and invalid settings Off and preserves explicit RNNoise', () => {
    for (const value of [
      undefined,
      null,
      {},
      { microphoneNoiseSuppression: true },
      { microphoneNoiseSuppression: 'other' }
    ]) {
      expect(normalizeAudioSettings(value).microphoneNoiseSuppression).toBe('off')
    }
    expect(
      normalizeAudioSettings({ microphoneNoiseSuppression: 'rnnoise' }).microphoneNoiseSuppression
    ).toBe('rnnoise')
  })
})

describe('videoProfileCompatibility on Windows (issue #1062)', () => {
  it("blocks an output outside the encoder bridge envelope, in the backend's words", () => {
    const config = captureConfigFixture()
    config.video = videoPresets['record-4k60-experimental']
    config.recordEnabled = true
    config.streamEnabled = false
    expect(videoProfileCompatibility(config, 'win32')).toEqual({
      blockingReason:
        "4K at 60 fps isn't supported on Windows yet. Choose 4K at 30 fps or 1440p at 60 fps.",
      warning: null
    })
    expect(videoProfileCompatibility(config, 'darwin')).toEqual({
      blockingReason: null,
      warning: null
    })
    expect(videoProfileCompatibility(config)).toEqual({ blockingReason: null, warning: null })
  })

  it('leaves a livestream to the Go Live sheet, and the 4K freeze warning as it was', () => {
    const config = captureConfigFixture()
    config.video = videoPresets['record-4k60-experimental']
    config.recordEnabled = true
    config.streamEnabled = true
    config.streaming = {
      ...config.streaming,
      enabled: true,
      defaultOutputPreset: 'stream-safe-1080p60',
      defaultBitrateKbps: 6000,
      targets: config.streaming.targets.map((target, index) => ({
        ...target,
        enabled: index === 0
      }))
    }
    const result = videoProfileCompatibility(config, 'win32')
    expect(result.blockingReason).toBeNull()
    expect(result.warning).toMatch(/4K local recording while livestreaming/)
  })
})

describe('retired settings keys', () => {
  it('drops "Quiet while recording or live" on read, and keeps everything else', () => {
    expect(
      withoutRetiredSettings({
        quietWhileLive: false,
        studioChat: true,
        keepOriginalRecording: false
      })
    ).toEqual({ studioChat: true, keepOriginalRecording: false })
    expect(withoutRetiredSettings({ studioChat: true })).toEqual({ studioChat: true })
  })
})

it('loads legacy Retro LCD settings without losing other preferences', () => {
  const stored = JSON.parse(
    '{"retroLcdStudio":true,"studioChat":true,"keepOriginalRecording":false}'
  )
  expect(withoutRetiredSettings(stored)).toEqual({ studioChat: true, keepOriginalRecording: false })
  expect(JSON.stringify(withoutRetiredSettings(stored))).not.toContain('retroLcdStudio')
})

describe('a Windows screen is one monitor, never a position (0.39.14)', () => {
  const LEFT = 'screen:dxgi:monitor:00112233445566778899aabbccddeeff'
  const RIGHT = 'screen:dxgi:monitor:ffeeddccbbaa99887766554433221100'
  const OLD_FIRST = 'screen:dxgi:0000000000012d99:0'
  const screen = (id: string, name: string, more: Partial<Device> = {}): Device => ({
    id,
    name,
    kind: 'screen',
    status: 'available',
    ...more
  })

  it('an unplugged monitor is missing, and no other screen stands in for it', () => {
    // The monitor left is listed first now, under the name the other one had.
    const rest = [screen(RIGHT, 'Display 1')]
    const next = reconcileSourceSelection({ screenId: LEFT, screenName: 'Display 1' }, rest)
    expect(next.screenId).toBeUndefined()
    expect(next.wantedScreenId).toBe(LEFT)
    expect(sourceStandIn(next, 'capture', rest)).toEqual({
      kind: 'screen',
      wantedName: 'Display 1',
      usingName: undefined,
      available: false
    })
    expect(wantedSourceSelection(next)).toMatchObject({ screenId: LEFT })

    // A scene switch during a recording changes nothing about that.
    const held = reconcileSourceSelection(next, rest, { holdStandIns: true })
    expect(held.screenId).toBeUndefined()
    expect(held.wantedScreenId).toBe(LEFT)

    // Back: it is used again, in a recording too, for nothing stood in for it.
    for (const holdStandIns of [false, true]) {
      const back = reconcileSourceSelection(next, [screen(LEFT, 'Display 1'), ...rest], {
        holdStandIns
      })
      expect(back.screenId).toBe(LEFT)
      expect(back.wantedScreenId).toBeUndefined()
    }
  })

  it('reordered and identical monitors keep the chosen one', () => {
    const reordered = [screen(RIGHT, 'Acme 27'), screen(LEFT, 'Acme 27')]
    const pick = { screenId: LEFT, screenName: 'Acme 27' }
    expect(reconcileSourceSelection(pick, reordered).screenId).toBe(LEFT)
    // The twin has the same name. A name is no monitor.
    expect(reconcileSourceSelection(pick, reordered.slice(0, 1)).screenId).toBeUndefined()
  })

  it('an old position is translated once, or asked for again', () => {
    const old = { screenId: OLD_FIRST, screenName: 'Display 1' }
    const only = screen(RIGHT, 'Acme 27', { onlyKnownDisplay: true })
    expect(reconcileSourceSelection(old, [only])).toMatchObject({
      screenId: RIGHT,
      screenName: 'Acme 27',
      wantedScreenId: undefined
    })
    // A new ID is one monitor: never translated to the only one here.
    expect(reconcileSourceSelection({ screenId: LEFT }, [only]).screenId).toBeUndefined()

    for (const list of [
      [screen(RIGHT, 'Display 1')],
      [screen(LEFT, 'Display 1'), screen(RIGHT, 'Display 2')]
    ]) {
      const next = reconcileSourceSelection(old, list)
      expect(next.screenId).toBeUndefined()
      expect(next.wantedScreenId).toBe(OLD_FIRST)
      expect(sourceStandIn(next, 'capture', list)?.pickAgain).toBe(true)
    }
  })
})
