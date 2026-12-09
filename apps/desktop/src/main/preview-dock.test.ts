import { describe, expect, it } from 'vitest'

import {
  DOCK_SLOT_MIN_VISIBLE_FRACTION,
  aspectFitRect,
  composeDockedScreenRect,
  decideDockVisibility,
  inWindowDockedRect,
  initialPreviewWindowMode,
  parseDockSlot,
  parseDockSlotReport,
  parsePreviewWindowMode,
  previewWindowClosePrefs,
  previewWindowExternalResizePolicy,
  usableDockSlotSize,
  type DockSlotReport,
  type DockVisibilityInput
} from './preview-dock'

const slot: DockSlotReport = {
  epoch: 3,
  slot: 'studio',
  x: 240,
  y: 96,
  width: 800,
  height: 450,
  visibleFraction: 1,
  mounted: true
}

const visibleInput: DockVisibilityInput = {
  slot,
  currentEpoch: 3,
  mainWindowVisible: true,
  mainWindowMinimized: false,
  mainWindowFullScreen: false,
  overlayOpen: false
}

describe('parsePreviewWindowMode', () => {
  it('reads an unknown IPC value as floating', () => {
    expect(parsePreviewWindowMode(undefined)).toBe('floating')
    expect(parsePreviewWindowMode(null)).toBe('floating')
    expect(parsePreviewWindowMode('attached')).toBe('floating')
  })

  it('accepts docked', () => {
    expect(parsePreviewWindowMode('docked')).toBe('docked')
  })
})

describe('initialPreviewWindowMode (plan 213 D5)', () => {
  const fresh = { scripted: false, existingInstall: false }
  const existing = { scripted: false, existingInstall: true }

  it('starts a fresh install stuck to the app', () => {
    expect(initialPreviewWindowMode(undefined, fresh)).toBe('docked')
  })

  it('keeps an existing install that never chose floating, as it was before the update', () => {
    expect(initialPreviewWindowMode(undefined, existing)).toBe('floating')
  })

  it('keeps a saved floating choice', () => {
    expect(initialPreviewWindowMode('floating', fresh)).toBe('floating')
  })

  it('keeps a saved docked choice, on an existing install too', () => {
    expect(initialPreviewWindowMode('docked', fresh)).toBe('docked')
    expect(initialPreviewWindowMode('docked', existing)).toBe('docked')
  })

  it('starts a scripted (smoke or probe) run floating unless a mode is saved', () => {
    expect(initialPreviewWindowMode(undefined, { scripted: true, existingInstall: false })).toBe(
      'floating'
    )
    expect(initialPreviewWindowMode('docked', { scripted: true, existingInstall: false })).toBe(
      'docked'
    )
  })

  it('treats an unknown saved value as no choice', () => {
    expect(initialPreviewWindowMode('attached', fresh)).toBe('docked')
    expect(initialPreviewWindowMode('attached', existing)).toBe('floating')
  })
})

describe('previewWindowExternalResizePolicy (plan 213 D4)', () => {
  it('keeps a window manager size on macOS and conforms the window elsewhere', () => {
    expect(previewWindowExternalResizePolicy('darwin')).toBe('fit-inside')
    expect(previewWindowExternalResizePolicy('win32')).toBe('conform-window')
    expect(previewWindowExternalResizePolicy('linux')).toBe('conform-window')
  })

  it('fits inside on Linux Wayland, however Electron spells or pads the switch', () => {
    expect(previewWindowExternalResizePolicy('linux', 'wayland')).toBe('fit-inside')
    expect(previewWindowExternalResizePolicy('linux', ' Wayland ')).toBe('fit-inside')
  })

  it('conforms on Linux X11, Linux without an Ozone switch, and Windows Wayland', () => {
    expect(previewWindowExternalResizePolicy('linux', 'x11')).toBe('conform-window')
    expect(previewWindowExternalResizePolicy('linux', '')).toBe('conform-window')
    expect(previewWindowExternalResizePolicy('win32', 'wayland')).toBe('conform-window')
  })

  it('fits inside on macOS regardless of the Ozone switch value', () => {
    expect(previewWindowExternalResizePolicy('darwin', '')).toBe('fit-inside')
    expect(previewWindowExternalResizePolicy('darwin', 'wayland')).toBe('fit-inside')
  })
})

describe('aspectFitRect', () => {
  it('letterboxes a wide region, centred', () => {
    // A 720x272 video region (a 720x300 tile under a 28 pt strip) at 16:9.
    expect(aspectFitRect({ x: 0, y: 28, width: 720, height: 272 }, 16 / 9)).toEqual({
      x: 118,
      y: 28,
      width: 484,
      height: 272
    })
  })

  it('pillarboxes a tall region, centred', () => {
    expect(aspectFitRect({ x: 10, y: 20, width: 400, height: 600 }, 16 / 9)).toEqual({
      x: 10,
      y: 208,
      width: 400,
      height: 225
    })
  })

  it('fills a region already on the ratio', () => {
    expect(aspectFitRect({ x: 0, y: 0, width: 960, height: 540 }, 16 / 9)).toEqual({
      x: 0,
      y: 0,
      width: 960,
      height: 540
    })
  })

  it('never returns an empty rect and falls back to 16:9 for a bad ratio', () => {
    expect(aspectFitRect({ x: 0, y: 0, width: 0, height: 0 }, 0)).toEqual({
      x: 0,
      y: 0,
      width: 1,
      height: 1
    })
  })
})

describe('previewWindowClosePrefs', () => {
  const frame = { x: 276, y: 143, width: 960, height: 568 }

  it('remembers that the streamer closed the Preview', () => {
    expect(previewWindowClosePrefs(frame, false)).toEqual({ frame, open: false })
  })

  it('keeps the open state when quitting closes the window (E2E 2026-11-01)', () => {
    // Quit with the Preview open wrote `open: false`, so the next launch
    // never restored it although `restorePreviewWindowOnLaunch` opens a
    // Preview whose prefs are not `open: false`.
    expect(previewWindowClosePrefs(frame, true)).toEqual({ frame })
  })

  it('saves no frame it does not know', () => {
    expect(previewWindowClosePrefs(null, false)).toEqual({ open: false })
    expect(previewWindowClosePrefs(null, true)).toEqual({})
  })
})

describe('parseDockSlotReport', () => {
  it('round-trips a well-formed report', () => {
    expect(parseDockSlotReport({ ...slot })).toEqual(slot)
  })

  it('rejects non-objects and missing/non-finite numbers', () => {
    expect(parseDockSlotReport(null)).toBeNull()
    expect(parseDockSlotReport('rect')).toBeNull()
    expect(parseDockSlotReport({ ...slot, x: Number.NaN })).toBeNull()
    expect(parseDockSlotReport({ ...slot, epoch: undefined })).toBeNull()
    expect(parseDockSlotReport({ ...slot, width: Infinity })).toBeNull()
  })

  it('clamps dimensions and visibleFraction into range', () => {
    const parsed = parseDockSlotReport({ ...slot, width: -20, visibleFraction: 1.4 })
    expect(parsed).toMatchObject({ width: 0, visibleFraction: 1 })
    expect(parseDockSlotReport({ ...slot, visibleFraction: -0.1 })?.visibleFraction).toBe(0)
  })

  it('treats a missing mounted flag as unmounted', () => {
    expect(parseDockSlotReport({ ...slot, mounted: undefined })?.mounted).toBe(false)
  })

  it('accepts both DOM slots and rejects a missing or unknown slot', () => {
    expect(parseDockSlotReport({ ...slot, slot: 'scene' })?.slot).toBe('scene')
    expect(parseDockSlotReport({ ...slot, slot: 'studio' })?.slot).toBe('studio')
    // A report without a slot (a stale renderer) must not reach placement.
    expect(parseDockSlotReport({ ...slot, slot: undefined })).toBeNull()
    expect(parseDockSlotReport({ ...slot, slot: 'inspector' })).toBeNull()
    expect(parseDockSlotReport({ ...slot, slot: 1 })).toBeNull()
  })
})

describe('parseDockSlot', () => {
  it('maps only the two known slots', () => {
    expect(parseDockSlot('studio')).toBe('studio')
    expect(parseDockSlot('scene')).toBe('scene')
    expect(parseDockSlot('Scene')).toBeNull()
    expect(parseDockSlot(undefined)).toBeNull()
    expect(parseDockSlot(null)).toBeNull()
  })
})

describe('composeDockedScreenRect', () => {
  it('offsets the window-relative slot by the main content origin', () => {
    expect(composeDockedScreenRect(slot, { x: 100, y: 50, width: 1280, height: 800 })).toEqual({
      x: 340,
      y: 146,
      width: 800,
      height: 450
    })
  })

  it('rounds fractional CSS coordinates to whole pixels', () => {
    expect(
      composeDockedScreenRect(
        { x: 10.4, y: 7.6, width: 300.5, height: 168.9 },
        { x: 0.0, y: 25, width: 1180, height: 780 }
      )
    ).toEqual({ x: 10, y: 33, width: 301, height: 169 })
  })

  it('never produces a zero-sized frame', () => {
    const rect = composeDockedScreenRect(
      { x: 0, y: 0, width: 0.2, height: 0 },
      { x: 0, y: 0, width: 1180, height: 780 }
    )
    expect(rect.width).toBeGreaterThanOrEqual(1)
    expect(rect.height).toBeGreaterThanOrEqual(1)
  })
})

describe('inWindowDockedRect', () => {
  const content = { x: 0, y: 29, width: 1896, height: 1001 }

  it('places the surface at a slot that has a rect', () => {
    expect(inWindowDockedRect(slot, content, { width: 640, height: 360 })).toEqual(
      composeDockedScreenRect(slot, content)
    )
  })

  // The backend sizes the idle program from these bounds: off Studio a 1x1
  // rect made the program (and get_picture) a single pixel.
  it('keeps the remembered size when the slot unmounts or never reported', () => {
    const unmounted = { ...slot, x: 0, y: 0, width: 0, height: 0, mounted: false }
    const remembered = { width: 800, height: 450 }
    expect(inWindowDockedRect(unmounted, content, remembered)).toEqual({
      x: 0,
      y: 29,
      width: 800,
      height: 450
    })
    expect(inWindowDockedRect(null, content, remembered)).toEqual({
      x: 0,
      y: 29,
      width: 800,
      height: 450
    })
  })

  it('falls to 1x1 only when no size is known at all', () => {
    expect(inWindowDockedRect(null, content, null)).toEqual({ x: 0, y: 29, width: 1, height: 1 })
  })
})

describe('usableDockSlotSize', () => {
  it('reads the size of a mounted slot with a rect', () => {
    expect(usableDockSlotSize(slot)).toEqual({ width: 800, height: 450 })
  })

  it('has none for no report, an unmounted slot or a collapsed rect', () => {
    expect(usableDockSlotSize(null)).toBeNull()
    expect(usableDockSlotSize({ ...slot, mounted: false })).toBeNull()
    expect(usableDockSlotSize({ ...slot, width: 0 })).toBeNull()
    expect(usableDockSlotSize({ ...slot, height: 0.4 })).toBeNull()
  })
})

describe('decideDockVisibility', () => {
  it('shows a mounted, fully visible slot with a current epoch', () => {
    expect(decideDockVisibility(visibleInput)).toEqual({ visible: true, hiddenReason: null })
  })

  it('rejects stale-epoch reports (the glue attempt race)', () => {
    // A report measured before a redock must not resurface the old placement.
    expect(decideDockVisibility({ ...visibleInput, currentEpoch: 4 })).toEqual({
      visible: false,
      hiddenReason: 'no-slot-report'
    })
  })

  it('hides with no-slot-report until the renderer answers a dock engage', () => {
    expect(decideDockVisibility({ ...visibleInput, slot: null }).hiddenReason).toBe(
      'no-slot-report'
    )
  })

  it('hides when the slot unmounts (tab switch)', () => {
    expect(
      decideDockVisibility({ ...visibleInput, slot: { ...slot, mounted: false } }).hiddenReason
    ).toBe('slot-unmounted')
  })

  it('hides instead of clipping when scrolled below the visibility floor', () => {
    expect(
      decideDockVisibility({
        ...visibleInput,
        slot: { ...slot, visibleFraction: DOCK_SLOT_MIN_VISIBLE_FRACTION - 0.01 }
      }).hiddenReason
    ).toBe('scrolled-away')
    expect(
      decideDockVisibility({
        ...visibleInput,
        slot: { ...slot, visibleFraction: DOCK_SLOT_MIN_VISIBLE_FRACTION }
      }).visible
    ).toBe(true)
  })

  it('hides for zero-area slots', () => {
    expect(
      decideDockVisibility({ ...visibleInput, slot: { ...slot, height: 0 } }).hiddenReason
    ).toBe('scrolled-away')
  })

  it('hides while a blocking overlay is open', () => {
    expect(decideDockVisibility({ ...visibleInput, overlayOpen: true }).hiddenReason).toBe(
      'overlay-open'
    )
  })

  it('hides with the main window (hidden or minimized), outranking slot reasons', () => {
    expect(
      decideDockVisibility({ ...visibleInput, mainWindowVisible: false, slot: null }).hiddenReason
    ).toBe('main-window-hidden')
    expect(decideDockVisibility({ ...visibleInput, mainWindowMinimized: true }).hiddenReason).toBe(
      'main-window-hidden'
    )
  })

  it('hides in fullscreen with its own reason when the surface is a child window', () => {
    expect(decideDockVisibility({ ...visibleInput, mainWindowFullScreen: true }).hiddenReason).toBe(
      'main-window-fullscreen'
    )
  })

  it('keeps showing in fullscreen when the surface is drawn inside the main window', () => {
    // Plan 213 D3: the layer is part of the window, so fullscreen takes it along.
    expect(
      decideDockVisibility({
        ...visibleInput,
        mainWindowFullScreen: true,
        surfaceInsideMainWindow: true
      })
    ).toEqual({ visible: true, hiddenReason: null })
    expect(
      decideDockVisibility({
        ...visibleInput,
        mainWindowFullScreen: true,
        surfaceInsideMainWindow: true,
        overlayOpen: true
      }).hiddenReason
    ).toBe('overlay-open')
  })
})
