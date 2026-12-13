import type {
  CameraShape,
  EffectiveSceneBackground,
  LayoutPreset,
  LayoutSettings,
  SceneSource
} from './backend'

/** Keep the proof surface's background stage identical to Rust scene geometry. */
export function previewProofBackgroundStageMargin(
  background: Pick<EffectiveSceneBackground, 'visibilityPercent'> | null | undefined
): number {
  if (!background) return 0
  return Math.min(0.2, Math.max(0, background.visibilityPercent / 200))
}

// Mirrors Rust `scene_geometry::vertical_fill_preset`: every vertical scene's
// regions are short-form bands that are always FILLED (cover), never
// letterboxed.
const VERTICAL_FILL_PRESETS: readonly LayoutPreset[] = [
  'vertical-camera-top',
  'vertical-camera-bottom',
  'vertical-split',
  'vertical-screen-camera',
  'vertical-screen-only',
  'vertical-camera-only'
]

// Band cameras and the full-canvas vertical camera ignore the user's Fit —
// a contained camera letterboxes its region. Only the vertical screen+camera
// inset bubble keeps the Fit choice (like its horizontal twin).
const VERTICAL_FILLED_CAMERA_PRESETS: readonly LayoutPreset[] = [
  'vertical-camera-top',
  'vertical-camera-bottom',
  'vertical-split',
  'vertical-camera-only'
]

/**
 * Geometry policy used before the backend compositor has published its
 * authoritative per-source status. Keep this aligned with Rust
 * `scene_geometry::{scene_source_fit,camera_mask}`.
 */
export function previewProofLayerFit(
  source: SceneSource,
  layout: LayoutSettings
): 'contain' | 'cover' {
  if (source.kind === 'camera') {
    // The vertical camera-only scene's own Framing (portrait camera plan,
    // Slice 2; Rust `scene_source_fit`): Fit contains the whole camera
    // picture unless a zoom frames a crop.
    if (layout.layoutPreset === 'vertical-camera-only' && layout.verticalCameraFraming === 'fit') {
      return layout.cameraZoom <= 100 ? 'contain' : 'cover'
    }
    if (VERTICAL_FILLED_CAMERA_PRESETS.includes(layout.layoutPreset)) {
      return 'cover'
    }
    return layout.cameraFit === 'fit' && layout.cameraZoom <= 100 ? 'contain' : 'cover'
  }
  const vertical = VERTICAL_FILL_PRESETS.includes(layout.layoutPreset)
  // A vertical scene's Fit shows the whole screen; a landscape scene's Fill
  // (plan 213 G3) fills its frame like side by side always does.
  if (vertical && layout.verticalScreenFraming === 'fit') return 'contain'
  return layout.layoutPreset === 'side-by-side' ||
    vertical ||
    layout.horizontalScreenFraming === 'fill'
    ? 'cover'
    : 'contain'
}

/**
 * The camera mask the render paths actually draw: the inset scenes
 * (screen-camera and its vertical twin) shape the bubble in Preset mode, and
 * so does Freeform — once the user drags the camera out of a preset it is
 * their own bubble everywhere, not just on the two inset presets it happened
 * to start from. Every other preset keeps the camera rectangular in Preset
 * mode. Mirrors Rust `camera_mask` — every surface that DEPICTS the camera
 * (proof surface, scene-editing stage) must use this, or the editor shows a
 * circle the recording won't have.
 */
export function effectiveCameraMaskShape(layout: LayoutSettings): CameraShape {
  const isInsetPreset =
    layout.layoutPreset === 'screen-camera' || layout.layoutPreset === 'vertical-screen-camera'
  return isInsetPreset || layout.arrangementMode === 'freeform' ? layout.cameraShape : 'rectangle'
}

export function previewProofLayerShape(
  source: SceneSource,
  layout: LayoutSettings
): CameraShape | undefined {
  if (source.kind !== 'camera') {
    return undefined
  }
  return effectiveCameraMaskShape(layout)
}
