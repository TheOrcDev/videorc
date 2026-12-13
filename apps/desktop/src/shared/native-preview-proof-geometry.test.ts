import { describe, expect, it } from 'vitest'

import type { LayoutSettings, SceneSource } from './backend'
import {
  effectiveCameraMaskShape,
  previewProofBackgroundStageMargin,
  previewProofLayerFit,
  previewProofLayerShape
} from './native-preview-proof-geometry'

const camera = { kind: 'camera' } as SceneSource
const screen = { kind: 'screen' } as SceneSource

function layout(overrides: Partial<LayoutSettings> = {}): LayoutSettings {
  return {
    layoutPreset: 'screen-camera',
    cameraTransformMode: 'preset',
    cameraTransform: null,
    cameraCorner: 'bottom-right',
    cameraSize: 'medium',
    cameraShape: 'rounded',
    cameraCornerRadiusPct: 12,
    cameraAspect: 'source',
    cameraChromaKeyEnabled: false,
    cameraChromaKeyColor: '#00FF00',
    cameraChromaKeySimilarityPct: 40,
    cameraChromaKeySmoothnessPct: 8,
    cameraChromaKeySpillPct: 10,
    cameraMargin: 32,
    cameraFit: 'fit',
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
    ...overrides
  }
}

describe('Windows proof-surface geometry', () => {
  it('matches Rust visibilityPercent background stage margins', () => {
    expect(previewProofBackgroundStageMargin(undefined)).toBe(0)
    expect(previewProofBackgroundStageMargin({ visibilityPercent: 0 })).toBe(0)
    expect(previewProofBackgroundStageMargin({ visibilityPercent: 20 })).toBe(0.1)
    expect(previewProofBackgroundStageMargin({ visibilityPercent: 40 })).toBe(0.2)
    expect(previewProofBackgroundStageMargin({ visibilityPercent: 100 })).toBe(0.2)
  })

  it('matches Rust camera fit policy when zoom turns fit into cover', () => {
    expect(previewProofLayerFit(camera, layout())).toBe('contain')
    expect(previewProofLayerFit(camera, layout({ cameraZoom: 101 }))).toBe('cover')
    expect(previewProofLayerFit(camera, layout({ cameraFit: 'fill' }))).toBe('cover')
  })

  it('ignores camera Fit for band and full-canvas vertical cameras like Rust', () => {
    // Vertical filled cameras COVER even with Fit set — a contained camera
    // letterboxes its region (the vertical fill law). The inset bubble keeps
    // the user's Fit like its horizontal twin.
    for (const layoutPreset of [
      'vertical-camera-top',
      'vertical-camera-bottom',
      'vertical-split',
      'vertical-camera-only'
    ] as const) {
      expect(previewProofLayerFit(camera, layout({ layoutPreset }))).toBe('cover')
    }
    expect(previewProofLayerFit(camera, layout({ layoutPreset: 'vertical-screen-camera' }))).toBe(
      'contain'
    )
  })

  it("follows the vertical camera-only scene's own Framing like Rust (portrait camera plan)", () => {
    const verticalCamera = (overrides: Partial<LayoutSettings>) =>
      previewProofLayerFit(camera, layout({ layoutPreset: 'vertical-camera-only', ...overrides }))
    // Fill (no key) covers, and the old ignored cameraFit: 'fit' stays ignored.
    expect(verticalCamera({ cameraFit: 'fit' })).toBe('cover')
    expect(verticalCamera({ cameraFit: 'fill', verticalCameraFraming: 'fill' })).toBe('cover')
    // Fit contains the whole picture, unless a zoom frames a crop.
    expect(verticalCamera({ cameraFit: 'fill', verticalCameraFraming: 'fit' })).toBe('contain')
    expect(verticalCamera({ verticalCameraFraming: 'fit', cameraZoom: 101 })).toBe('cover')
    // The bands keep covering, and the screen is untouched.
    for (const layoutPreset of ['vertical-camera-top', 'vertical-split'] as const)
      expect(
        previewProofLayerFit(camera, layout({ layoutPreset, verticalCameraFraming: 'fit' }))
      ).toBe('cover')
    expect(
      previewProofLayerFit(
        screen,
        layout({ layoutPreset: 'vertical-camera-only', verticalCameraFraming: 'fit' })
      )
    ).toBe('cover')
  })

  it('covers side-by-side and every vertical screen region', () => {
    expect(previewProofLayerFit(screen, layout({ layoutPreset: 'screen-only' }))).toBe('contain')
    expect(previewProofLayerFit(screen, layout({ layoutPreset: 'side-by-side' }))).toBe('cover')
    // Vertical regions are always FILLED (cover) — the fill-crop law shipped
    // in #97; a containing proof layer would flash letterboxed before the
    // compositor publishes its authoritative fit.
    for (const layoutPreset of [
      'vertical-camera-top',
      'vertical-camera-bottom',
      'vertical-split',
      'vertical-screen-camera',
      'vertical-screen-only',
      'vertical-camera-only'
    ] as const) {
      expect(previewProofLayerFit(screen, layout({ layoutPreset }))).toBe('cover')
    }
  })

  it("follows the screen framing like Rust's scene_source_fit (plan 213 G3)", () => {
    // Landscape Fill covers the screen scenes; their default Fit contains.
    for (const layoutPreset of ['screen-camera', 'screen-only'] as const) {
      expect(previewProofLayerFit(screen, layout({ layoutPreset }))).toBe('contain')
      expect(
        previewProofLayerFit(screen, layout({ layoutPreset, horizontalScreenFraming: 'fill' }))
      ).toBe('cover')
    }
    // A vertical scene reads its own framing: Fit shows the whole screen.
    expect(
      previewProofLayerFit(
        screen,
        layout({
          layoutPreset: 'vertical-screen-only',
          verticalScreenFraming: 'fit',
          horizontalScreenFraming: 'fill'
        })
      )
    ).toBe('contain')
  })

  it('preserves rounded and circle masks only for the inset scene overlays', () => {
    expect(previewProofLayerShape(camera, layout({ cameraShape: 'rounded' }))).toBe('rounded')
    expect(previewProofLayerShape(camera, layout({ cameraShape: 'circle' }))).toBe('circle')
    expect(previewProofLayerShape(camera, layout({ layoutPreset: 'vertical-screen-camera' }))).toBe(
      'rounded'
    )
    expect(previewProofLayerShape(camera, layout({ layoutPreset: 'camera-only' }))).toBe(
      'rectangle'
    )
    expect(previewProofLayerShape(camera, layout({ layoutPreset: 'vertical-camera-top' }))).toBe(
      'rectangle'
    )
    expect(previewProofLayerShape(screen, layout())).toBeUndefined()
    // The scene-editing stage depicts the same policy through this helper —
    // a circle in the editor that records as a rectangle is a WYSIWYG lie.
    expect(effectiveCameraMaskShape(layout({ cameraShape: 'circle' }))).toBe('circle')
    expect(effectiveCameraMaskShape(layout({ layoutPreset: 'side-by-side' }))).toBe('rectangle')
  })

  it('applies the shape in Freeform for any preset, but not Preset side-by-side', () => {
    // Freeform is the user-owned bubble everywhere: once the camera is
    // dragged out of a preset, the mask shape applies regardless of which
    // preset it was entered from. Preset mode keeps the existing rule.
    expect(
      effectiveCameraMaskShape(layout({ layoutPreset: 'side-by-side', arrangementMode: 'preset' }))
    ).toBe('rectangle')
    expect(
      effectiveCameraMaskShape(
        layout({ layoutPreset: 'side-by-side', arrangementMode: 'freeform' })
      )
    ).toBe('rounded')
    expect(
      effectiveCameraMaskShape(
        layout({
          layoutPreset: 'camera-only',
          arrangementMode: 'freeform',
          cameraShape: 'circle'
        })
      )
    ).toBe('circle')
    expect(
      previewProofLayerShape(
        camera,
        layout({ layoutPreset: 'side-by-side', arrangementMode: 'freeform', cameraShape: 'circle' })
      )
    ).toBe('circle')
  })
})
