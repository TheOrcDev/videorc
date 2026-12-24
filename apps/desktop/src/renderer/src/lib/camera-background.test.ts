import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import type { CameraBackground, Device, LayoutSettings } from '../../../shared/backend'
import { validateBackendRpcParams } from '../../../shared/backend-rpc-contract'
import { validateElectronInvokeArgs } from '../../../shared/electron-ipc-contract'
import {
  CAMERA_BACKGROUND_MIGRATION_SETTLES,
  CAMERA_BACKGROUND_MIGRATION_VERSION,
  cameraBackgroundForRoom,
  savedCameraName,
  cameraBackgroundLayout,
  cameraOutputLayout,
  DEFAULT_CAMERA_BACKGROUND,
  moveCameraSettingsOnReconcile,
  normalizeCameraBackground,
  normalizeCameraBackgrounds,
  normalizeStoredCameraBackground,
  readCameraBackground,
  saveCameraBackground,
  withCameraAliasesResolved,
  type StoredCameraBackground
} from './camera-background'
import {
  migrateCameraBackgrounds,
  migratedSettings,
  type CameraBackgroundMigrationScene
} from './camera-background-migration'
import {
  defaultCaptureConfig,
  normalizeLayoutSettings,
  persistableCaptureConfig,
  reconcileSourceSelection,
  simulcastLegLayout,
  type SettingsState
} from './capture'
import { greenScreenColor } from './green-screen'
import { normalizeSceneVisual } from './scene-presets'
import { buildStartSessionParams } from './session-params'

type Fixture = {
  full: CameraBackground
  minimal: CameraBackground
  everyMode: CameraBackground[]
  rejectedEverywhere: unknown[]
  rejectedByContract: unknown[]
}

const fixture = JSON.parse(
  readFileSync(
    new URL('../../../../../../protocol-fixtures/camera-background.json', import.meta.url),
    'utf8'
  )
) as Fixture

const layout = defaultCaptureConfig.layout
const settings = (backgrounds: Record<string, CameraBackground>): SettingsState => ({
  outputDirectory: '',
  keepOriginalRecording: false,
  cameraBackgrounds: backgrounds
})

function applyLive(layout: LayoutSettings): unknown {
  return validateBackendRpcParams('scene.layout.apply_live', { intentId: 1, layout, sources: {} })
}

function previewUpdate(layout: LayoutSettings): unknown {
  return validateElectronInvokeArgs('preview-surface:update-scene', [
    { revision: 1, scene: null, layout, activeScreen: null }
  ])
}

describe('camera background wire shape (plan 258 S1)', () => {
  const wires = [
    fixture.full,
    fixture.minimal,
    ...fixture.everyMode.filter((b) => b.mode !== 'off')
  ]

  it('every field survives each mirror: contracts, normalization, storage and the output boundary', () => {
    expect(fixture.everyMode.map(({ mode }) => mode)).toEqual([
      'off',
      'blur',
      'image',
      'video',
      'cutout',
      'green',
      'blue'
    ])
    for (const background of wires) {
      // Normalization is the identity on a valid background.
      expect(normalizeCameraBackground(background)).toStrictEqual(background)
      // Storage: the settings are JSON in localStorage.
      const stored = JSON.parse(
        JSON.stringify(settings({ 'camera-a': background }))
      ) as SettingsState
      expect(normalizeCameraBackgrounds(stored.cameraBackgrounds)).toStrictEqual({
        'camera-a': background
      })
      // The output boundary puts it on the layout.
      const injected = cameraBackgroundLayout(layout, 'camera-a', stored.cameraBackgrounds, [])
      expect(injected.cameraBackground).toStrictEqual(background)
      expect(normalizeLayoutSettings(injected).cameraBackground).toStrictEqual(background)
      // Both strict contracts accept it unchanged.
      expect(applyLive(injected)).toStrictEqual({ intentId: 1, layout: injected, sources: {} })
      expect(previewUpdate(injected)).toStrictEqual([
        { revision: 1, scene: null, layout: injected, activeScreen: null }
      ])
    }
  })

  it('goes out at session start and on the vertical leg, and never into a scene or the capture config', () => {
    const config = {
      ...defaultCaptureConfig,
      sources: { ...defaultCaptureConfig.sources, cameraId: 'camera-a' }
    }
    const params = buildStartSessionParams({
      captureConfig: config,
      scene: null,
      settings: {
        ...settings({ 'camera-a': fixture.full }),
        cameraLooks: { 'camera-a': { brightness: 0.05, contrast: 1.1, saturation: 0.8 } }
      },
      devices: []
    })
    expect(params.layout.cameraBackground).toStrictEqual(fixture.full)
    expect(params.layout.cameraLook).toEqual({ brightness: 0.05, contrast: 1.1, saturation: 0.8 })
    const leg = simulcastLegLayout(
      { layouts: { vertical: { ...layout, layoutPreset: 'vertical-camera-bottom' } } },
      params.layout
    )
    expect(leg.cameraBackground).toStrictEqual(fixture.full)
    const effective = { ...config, layout: params.layout }
    expect(persistableCaptureConfig(effective).layout).not.toHaveProperty('cameraBackground')
    expect(
      normalizeSceneVisual({ layout: params.layout, sources: config.sources, background: null })
        .layout
    ).not.toHaveProperty('cameraBackground')
  })

  it('both strict contracts refuse every malformed background', () => {
    for (const cameraBackground of [...fixture.rejectedEverywhere, ...fixture.rejectedByContract]) {
      const bad = { ...layout, cameraBackground } as unknown as LayoutSettings
      expect(() => applyLive(bad), JSON.stringify(cameraBackground)).toThrow()
      expect(() => previewUpdate(bad), JSON.stringify(cameraBackground)).toThrow()
    }
  })

  it('a layout without one, from before plan 258, still passes both contracts', () => {
    expect(layout).not.toHaveProperty('cameraBackground')
    expect(applyLive(layout)).toStrictEqual({ intentId: 1, layout, sources: {} })
    expect(previewUpdate(layout)).toHaveLength(1)
  })
})

describe('camera background at the output boundary', () => {
  it('follows the selected camera, drops a previous camera’s, and leaves Off off the wire', () => {
    const backgrounds = {
      'camera-a': fixture.minimal,
      'camera-b': { ...fixture.minimal, mode: 'off' as const }
    }
    const withA = cameraBackgroundLayout(layout, 'camera-a', backgrounds, [])
    expect(withA.cameraBackground).toStrictEqual(fixture.minimal)
    expect(cameraBackgroundLayout(withA, 'camera-b', backgrounds, [])).not.toHaveProperty(
      'cameraBackground'
    )
    expect(cameraBackgroundLayout(withA, 'camera-c', backgrounds, [])).not.toHaveProperty(
      'cameraBackground'
    )
    expect(cameraBackgroundLayout(withA, undefined, backgrounds, [])).not.toHaveProperty(
      'cameraBackground'
    )
    expect(
      normalizeLayoutSettings({ ...layout, cameraBackground: backgrounds['camera-b'] })
    ).not.toHaveProperty('cameraBackground')
  })

  it('applies the look and the background together, each per camera', () => {
    const look = { brightness: 0.1, contrast: 1, saturation: 1 }
    const out = cameraOutputLayout(
      layout,
      'camera-a',
      {
        cameraLooks: { 'camera-a': look },
        cameraBackgrounds: { 'camera-a': fixture.full }
      },
      []
    )
    expect(out.cameraLook).toEqual(look)
    expect(out.cameraBackground).toStrictEqual(fixture.full)
    // Before the D4 migration has run, the scene's own key goes out as it was.
    expect(out.cameraChromaKeyEnabled).toBe(layout.cameraChromaKeyEnabled)
  })

  it('once migrated, the camera’s choice is what keys: one pick, never a key beside an effect', () => {
    const migrated = (backgrounds: Record<string, CameraBackground>) => ({
      cameraBackgrounds: backgrounds,
      cameraBackgroundMigration: CAMERA_BACKGROUND_MIGRATION_VERSION
    })
    const sceneKeyed = {
      ...layout,
      cameraChromaKeyEnabled: true,
      cameraChromaKeyColor: '#00FF00',
      cameraChromaKeySimilarityPct: 12,
      cameraChromaKeyEdges: { leftPct: 9, topPct: 0, rightPct: 0, bottomPct: 0 }
    }
    const edges = { leftPct: 3, topPct: 1, rightPct: 0, bottomPct: 0 }
    const blue: CameraBackground = {
      ...DEFAULT_CAMERA_BACKGROUND,
      mode: 'blue',
      key: { similarityPct: 44, smoothnessPct: 5, spillPct: 21, hideEdges: edges }
    }
    // Blue screen on the camera: the layout keys blue with the camera's tuning,
    // whatever the scene said, and goes out with the background.
    const keyed = cameraOutputLayout(sceneKeyed, 'camera-a', migrated({ 'camera-a': blue }), [])
    expect(keyed).toMatchObject({
      cameraChromaKeyEnabled: true,
      cameraChromaKeyColor: '#0000FF',
      cameraChromaKeySimilarityPct: 44,
      cameraChromaKeySmoothnessPct: 5,
      cameraChromaKeySpillPct: 21,
      cameraChromaKeyEdges: edges,
      cameraBackground: blue
    })
    // Without its own Hide edges the scene's are dropped, not kept.
    const green = { ...DEFAULT_CAMERA_BACKGROUND, mode: 'green' as const }
    const plainGreen = cameraOutputLayout(
      sceneKeyed,
      'camera-a',
      migrated({ 'camera-a': green }),
      []
    )
    expect(plainGreen.cameraChromaKeyColor).toBe('#00FF00')
    expect(plainGreen.cameraChromaKeySimilarityPct).toBe(40)
    expect(plainGreen).not.toHaveProperty('cameraChromaKeyEdges')
    // A blur, a picture, Off, another camera's pick or no camera: never a key.
    for (const [cameraId, backgrounds] of [
      ['camera-a', { 'camera-a': { ...DEFAULT_CAMERA_BACKGROUND, mode: 'blur' as const } }],
      [
        'camera-a',
        { 'camera-a': { ...DEFAULT_CAMERA_BACKGROUND, mode: 'image' as const, assetId: 'loft' } }
      ],
      ['camera-a', { 'camera-a': { ...blue, mode: 'off' as const } }],
      ['camera-b', { 'camera-a': blue }],
      [undefined, { 'camera-a': blue }]
    ] as const) {
      const out = cameraOutputLayout(sceneKeyed, cameraId, migrated(backgrounds), [])
      expect(out.cameraChromaKeyEnabled, JSON.stringify(backgrounds)).toBe(false)
      // Off touches only the switch: a rollback still reads the last tuning.
      expect(out.cameraChromaKeySimilarityPct).toBe(12)
    }
    // Strong blur reaches the vertical leg with the key off there too.
    const blurred = cameraOutputLayout(
      sceneKeyed,
      'camera-a',
      migrated({ 'camera-a': { ...DEFAULT_CAMERA_BACKGROUND, mode: 'blur' } }),
      []
    )
    const leg = simulcastLegLayout({ layouts: { vertical: sceneKeyed } }, blurred)
    expect(leg.cameraChromaKeyEnabled).toBe(false)
    expect(leg.cameraBackground?.mode).toBe('blur')
  })

  it('no layout the renderer commits can drop it: every commit takes it from the settings', () => {
    // S3's smoke put the background on the layout itself; any later renderer
    // commit (a scene switch, an edit, a room's idle commit) built from a
    // scene's layout, which never carries it, disarmed the effect. The
    // controls write the per-camera setting instead, and every output
    // boundary puts it back on.
    const strong = { ...DEFAULT_CAMERA_BACKGROUND, mode: 'blur' as const }
    const stored = {
      ...settings({ 'camera-a': strong }),
      cameraBackgroundMigration: CAMERA_BACKGROUND_MIGRATION_VERSION
    }
    const fromScene = {
      ...layout,
      layoutPreset: 'camera-only' as const,
      cameraSize: 'large' as const
    }
    expect(fromScene).not.toHaveProperty('cameraBackground')
    expect(cameraOutputLayout(fromScene, 'camera-a', stored, []).cameraBackground).toStrictEqual(
      strong
    )
    // A commit that carries a stale or foreign background gets the camera's.
    const stale = { ...fromScene, cameraBackground: { ...strong, mode: 'off' as const } }
    expect(cameraOutputLayout(stale, 'camera-a', stored, []).cameraBackground).toStrictEqual(strong)
    // Session start reads the same settings.
    expect(
      buildStartSessionParams({
        captureConfig: {
          ...defaultCaptureConfig,
          layout: fromScene,
          sources: { ...defaultCaptureConfig.sources, cameraId: 'camera-a' }
        },
        scene: null,
        settings: stored,
        devices: []
      }).layout.cameraBackground
    ).toStrictEqual(strong)
  })

  it('reads damaged storage as bounded, and an unknown pick as Off, never an effect', () => {
    expect(normalizeCameraBackground(undefined)).toBeUndefined()
    expect(normalizeCameraBackground([])).toBeUndefined()
    expect(normalizeCameraBackground({})).toStrictEqual(DEFAULT_CAMERA_BACKGROUND)
    expect(
      normalizeCameraBackground({
        mode: 'portrait',
        blurPct: 300,
        edges: 'fuzzy',
        assetId: '',
        key: { similarityPct: -4, smoothnessPct: 'x', spillPct: 12.6, hideEdges: { leftPct: 90 } }
      })
    ).toStrictEqual({
      mode: 'off',
      blurPct: 100,
      edges: 'balanced',
      key: {
        similarityPct: 0,
        smoothnessPct: 8,
        spillPct: 13,
        hideEdges: { leftPct: 25, topPct: 0, rightPct: 0, bottomPct: 0 }
      }
    })
    expect(normalizeCameraBackgrounds({ '': fixture.full, 'camera-a': 'blur' })).toBeUndefined()
  })
})

function keyedLayout(
  color: string,
  tuning: Partial<LayoutSettings> = {}
): CameraBackgroundMigrationScene['layouts']['horizontal'] {
  return {
    ...layout,
    cameraChromaKeyEnabled: true,
    cameraChromaKeyColor: color,
    cameraChromaKeySimilarityPct: 35,
    cameraChromaKeySmoothnessPct: 6,
    cameraChromaKeySpillPct: 20,
    ...tuning
  }
}

function scene(
  id: string,
  horizontal: CameraBackgroundMigrationScene['layouts']['horizontal'] = layout,
  vertical: CameraBackgroundMigrationScene['layouts']['vertical'] = layout
): CameraBackgroundMigrationScene {
  return { id, layouts: { horizontal, vertical } }
}

function migrate(
  scenes: CameraBackgroundMigrationScene[],
  onStreamId: string | null,
  options: {
    cameraId?: string
    devices?: readonly Device[]
    cameraBackgrounds?: Record<string, StoredCameraBackground>
    version?: number
    settle?: boolean
  } = {}
): ReturnType<typeof migrateCameraBackgrounds> {
  return migrateCameraBackgrounds({
    cameraBackgrounds: options.cameraBackgrounds,
    cameraBackgroundMigration: options.version,
    cameraId: 'cameraId' in options ? options.cameraId : 'camera-a',
    devices: options.devices ?? [],
    scenes,
    onStreamId,
    // The tables below pin the rule run by run; the default (it settles, S5)
    // has its own test.
    settle: options.settle ?? false
  })
}

describe('D4 migration: the scenes’ key moves to the camera', () => {
  it('with no keyed scene, the camera keeps Off: nothing to write, or settled with nothing moved', () => {
    expect(migrate([scene('a'), scene('b')], 'a')).toBeNull()
    expect(migrate([scene('a'), scene('b')], 'a', { settle: true })).toStrictEqual({
      cameraBackgrounds: undefined,
      cameraBackgroundMigration: CAMERA_BACKGROUND_MIGRATION_VERSION
    })
    // With no camera selected either.
    expect(migrate([scene('a')], 'a', { cameraId: undefined })).toBeNull()
  })

  it('takes the key and its tuning from the scene on stream when it keys', () => {
    const edges = { leftPct: 4, topPct: 0, rightPct: 2, bottomPct: 0 }
    const result = migrate(
      [
        scene('first', keyedLayout('#0000FF')),
        scene(
          'live',
          keyedLayout('#00FF00', { cameraChromaKeySimilarityPct: 51, cameraChromaKeyEdges: edges })
        )
      ],
      'live'
    )
    expect(result?.cameraBackgrounds?.['camera-a']).toStrictEqual({
      ...DEFAULT_CAMERA_BACKGROUND,
      mode: 'green',
      key: { similarityPct: 51, smoothnessPct: 6, spillPct: 20, hideEdges: edges }
    })
    // Not settled on a run told not to: the camera keeps following the scenes.
    expect(result?.cameraBackgroundMigration).toBeUndefined()
  })

  it('takes the first keyed scene when the scene on stream does not key', () => {
    const result = migrate(
      [
        scene('live'),
        scene('plain'),
        scene('second', keyedLayout('#00ff00')),
        scene('third', keyedLayout('#0000FF'))
      ],
      'live'
    )
    expect(result?.cameraBackgrounds?.['camera-a']).toStrictEqual({
      ...DEFAULT_CAMERA_BACKGROUND,
      mode: 'green',
      key: { similarityPct: 35, smoothnessPct: 6, spillPct: 20 }
    })
    // A scene keyed only in its 9:16 layout counts too.
    expect(
      migrate([scene('live'), scene('vertical', layout, keyedLayout('#0000FF'))], 'live')
        ?.cameraBackgrounds?.['camera-a']?.mode
    ).toBe('blue')
  })

  it('keeps both colours: green stays Green screen, blue becomes Blue screen', () => {
    for (const [color, mode] of [
      ['#00FF00', 'green'],
      ['#00ff00', 'green'],
      ['#0000FF', 'blue'],
      ['#0000ff', 'blue'],
      ['#FF00FF', 'green']
    ] as const) {
      expect(
        migrate([scene('live', keyedLayout(color))], 'live')?.cameraBackgrounds?.['camera-a']?.mode,
        color
      ).toBe(mode)
      // The same rule as the Studio's green-screen control.
      expect(greenScreenColor({ cameraChromaKeyColor: color })).toBe(mode)
    }
  })

  it('waits for a camera, keeps other cameras and never replaces an effect', () => {
    const keyed = [scene('live', keyedLayout('#0000FF'))]
    expect(migrate(keyed, 'live', { cameraId: undefined })).toBeNull()
    expect(migrate(keyed, 'live', { cameraId: undefined, settle: true })).toBeNull()
    const other = { ...fixture.minimal, mode: 'cutout' as const }
    const result = migrate(keyed, 'live', {
      cameraBackgrounds: {
        'camera-b': other,
        'camera-a': { ...fixture.minimal, mode: 'off', blurPct: 30 }
      }
    })
    expect(result?.cameraBackgrounds).toStrictEqual({
      'camera-b': other,
      'camera-a': {
        ...fixture.minimal,
        blurPct: 30,
        mode: 'blue',
        key: { similarityPct: 35, smoothnessPct: 6, spillPct: 20 }
      }
    })
    // The blur picked for the camera (S3 onwards) is never swapped for a key.
    const blurred = { 'camera-a': fixture.minimal }
    expect(migrate(keyed, 'live', { cameraBackgrounds: blurred })).toBeNull()
    expect(migrate(keyed, 'live', { cameraBackgrounds: blurred, settle: true })).toStrictEqual({
      cameraBackgrounds: blurred,
      cameraBackgroundMigration: CAMERA_BACKGROUND_MIGRATION_VERSION
    })
  })

  it('settles by default since S5: one run moves the keys as they are and stores the version', () => {
    // S5 made the camera's choice what renders, so the migration settles.
    expect(CAMERA_BACKGROUND_MIGRATION_SETTLES).toBe(true)
    const camera = 'camera-a'
    const keyed = [scene('live', keyedLayout('#0000FF', { cameraChromaKeySpillPct: 33 }))]
    const first = migrateCameraBackgrounds({
      cameraBackgrounds: undefined,
      cameraBackgroundMigration: undefined,
      cameraId: camera,
      devices: [],
      scenes: keyed,
      onStreamId: 'live'
    })
    expect(first).toStrictEqual({
      cameraBackgrounds: {
        [camera]: {
          ...DEFAULT_CAMERA_BACKGROUND,
          mode: 'blue',
          key: { similarityPct: 35, smoothnessPct: 6, spillPct: 33 }
        }
      },
      cameraBackgroundMigration: CAMERA_BACKGROUND_MIGRATION_VERSION
    })
    // Settled: a scene keyed differently afterwards never reaches the camera,
    // and a picked blur is never touched again.
    for (const scenes of [
      [scene('live', keyedLayout('#00FF00'))],
      [scene('live')],
      [scene('other', keyedLayout('#00FF00'))]
    ])
      expect(
        migrateCameraBackgrounds({
          cameraBackgrounds: { [camera]: { ...fixture.minimal, mode: 'blur' } },
          cameraBackgroundMigration: first?.cameraBackgroundMigration,
          cameraId: camera,
          devices: [],
          scenes,
          onStreamId: 'live'
        })
      ).toBeNull()
    // With no keyed scene it settles with nothing moved; with a keyed scene
    // and no camera it waits (nothing stored, so the key isn't lost).
    expect(
      migrateCameraBackgrounds({
        cameraBackgrounds: undefined,
        cameraBackgroundMigration: undefined,
        cameraId: undefined,
        devices: [],
        scenes: [scene('live')],
        onStreamId: 'live'
      })
    ).toStrictEqual({
      cameraBackgrounds: undefined,
      cameraBackgroundMigration: CAMERA_BACKGROUND_MIGRATION_VERSION
    })
    expect(
      migrateCameraBackgrounds({
        cameraBackgrounds: undefined,
        cameraBackgroundMigration: undefined,
        cameraId: undefined,
        devices: [],
        scenes: keyed,
        onStreamId: 'live'
      })
    ).toBeNull()
  })

  it('follows the scenes on runs that do not settle, then never runs again once it has', () => {
    const camera = 'camera-a'
    // A camera chosen with no keyed scene, then a key turned on later: it moves.
    expect(migrate([scene('live')], 'live')).toBeNull()
    const keyedLater = migrate([scene('live', keyedLayout('#00FF00'))], 'live')
    const green = keyedLater?.cameraBackgrounds?.[camera]
    expect(green?.mode).toBe('green')
    // The same scenes again: nothing to write (no settings churn).
    expect(
      migrate([scene('live', keyedLayout('#00FF00'))], 'live', {
        cameraBackgrounds: keyedLater?.cameraBackgrounds
      })
    ).toBeNull()
    // The key turned off in every scene: the camera's screen goes Off, tuning kept.
    expect(
      migrate([scene('live')], 'live', { cameraBackgrounds: { [camera]: green! } })
        ?.cameraBackgrounds
    ).toStrictEqual({ [camera]: { ...green!, mode: 'off', coversIds: [camera] } })
    // Settling stores the version; after that nothing moves.
    const settled = migrate([scene('live', keyedLayout('#0000FF'))], 'live', { settle: true })
    expect(settled?.cameraBackgroundMigration).toBe(CAMERA_BACKGROUND_MIGRATION_VERSION)
    expect(
      migrate([scene('live', keyedLayout('#00FF00'))], 'live', {
        cameraBackgrounds: settled?.cameraBackgrounds,
        version: settled?.cameraBackgroundMigration
      })
    ).toBeNull()
  })

  it('hands use-studio the settings with the migration merged, the same object when settled', () => {
    const base: SettingsState = { outputDirectory: '', keepOriginalRecording: false }
    const merged = migratedSettings(
      base,
      'camera-a',
      [],
      [scene('live', keyedLayout('#0000FF'))],
      'live'
    )
    expect(merged).toMatchObject({
      ...base,
      cameraBackgroundMigration: CAMERA_BACKGROUND_MIGRATION_VERSION
    })
    expect(merged.cameraBackgrounds?.['camera-a']?.mode).toBe('blue')
    expect(migratedSettings(merged, 'camera-a', [], [scene('live')], 'live')).toBe(merged)
  })
})

describe('plan 279 M1 twin camera background and look continuity', () => {
  const LEG = 'camera:windows-dshow:5553422043616d657261'
  const T1 = 'camera:windows-dshow:5553422043616d657261~1111111111111111'
  const T2 = 'camera:windows-dshow:5553422043616d657261~2222222222222222'
  const LIN_BY_ID = 'camera:linux-v4l2:2f6465762f76346c2f62792d69642f7573622d63616d'
  const LIN_BY_PATH_1 = 'camera:linux-v4l2:2f6465762f76346c2f62792d706174682f7063692d7573622d303a32'
  const LIN_BY_PATH_2 = 'camera:linux-v4l2:2f6465762f76346c2f62792d706174682f7063692d7573622d303a33'
  const blur: CameraBackground = { mode: 'blur', blurPct: 60, edges: 'balanced' }
  const off: CameraBackground = { mode: 'off', blurPct: 60, edges: 'balanced' }
  const look = { brightness: 0.2, contrast: 1.1, saturation: 0.9 }
  const layout: LayoutSettings = { ...defaultCaptureConfig.layout, layoutPreset: 'camera-only' }
  const cam = (id: string, name: string, alternateId?: string): Device => ({
    id,
    name,
    kind: 'camera',
    status: 'available',
    ...(alternateId ? { alternateId } : {})
  })

  it('keeps stored metadata only in normalizeStoredCameraBackground and strips it on plain/read/output', () => {
    const raw = {
      mode: 'off',
      blurPct: 70,
      edges: 'balanced',
      cameraName: 'USB Camera',
      coversIds: ['id-b', 'id-a', '', 'id-a']
    }
    const plain = normalizeCameraBackground(raw)
    expect(plain).toStrictEqual({ mode: 'off', blurPct: 70, edges: 'balanced' })
    expect(plain).not.toHaveProperty('cameraName')
    expect(plain).not.toHaveProperty('coversIds')

    expect(normalizeStoredCameraBackground(raw)).toStrictEqual({
      mode: 'off',
      blurPct: 70,
      edges: 'balanced',
      cameraName: 'USB Camera',
      coversIds: ['id-a', 'id-b']
    })
    expect(
      normalizeStoredCameraBackground({
        mode: 'off',
        blurPct: 70,
        edges: 'balanced',
        coversIds: []
      })
    ).toStrictEqual({
      mode: 'off',
      blurPct: 70,
      edges: 'balanced',
      coversIds: []
    })
    expect(normalizeCameraBackgrounds({ 'cam-1': raw })).toStrictEqual({
      'cam-1': {
        mode: 'off',
        blurPct: 70,
        edges: 'balanced',
        cameraName: 'USB Camera',
        coversIds: ['id-a', 'id-b']
      }
    })
  })

  it('distinguishes effect, covered-off, and nothing-saved, and sends blur on twin switch in an open room', () => {
    const twinDevices = [cam(T1, 'USB Camera (1)', LEG), cam(T2, 'USB Camera (2)')]

    // Pre-M1 Off under LEG covers only {LEG}, not {T1, LEG}: Read must answer nothing-saved.
    const legacyOff: Record<string, StoredCameraBackground> = { [LEG]: off }
    expect(readCameraBackground(T1, twinDevices, legacyOff)).toStrictEqual({
      kind: 'nothing-saved'
    })

    // Twin 1 has a blur saved; Twin 2 has nothing saved.
    const savedBlur = saveCameraBackground(legacyOff, twinDevices, T1, blur)
    expect(savedBlur).toBeDefined()
    for (const id of [T1, LEG, T2]) {
      const resolved = readCameraBackground(id, twinDevices, savedBlur)
      expect(resolved).toStrictEqual({ kind: 'effect', background: blur })
      if (resolved.kind === 'effect') {
        expect(Object.keys(resolved.background).sort()).toEqual(['blurPct', 'edges', 'mode'])
      }
    }

    // Open room camera switch: switching to Twin 2 (nothing saved under T2) tells
    // the room "blur" (plain, stripped of metadata), never null.
    const forRoom = cameraBackgroundForRoom(T2, twinDevices, savedBlur)
    expect(forRoom).toStrictEqual(blur)
    expect(forRoom).not.toHaveProperty('cameraName')
    expect(forRoom).not.toHaveProperty('coversIds')

    // Turning Off on Twin 2 covers {T2, LEG}; Twin 2 reads covered-off and Twin 1 stays blurred.
    const savedT2Off = saveCameraBackground(savedBlur, twinDevices, T2, off)
    expect(readCameraBackground(T2, twinDevices, savedT2Off)).toStrictEqual({
      kind: 'covered-off',
      background: off
    })
    expect(readCameraBackground(T1, twinDevices, savedT2Off)).toStrictEqual({
      kind: 'effect',
      background: blur
    })
    expect(cameraBackgroundForRoom(T2, twinDevices, savedT2Off)).toStrictEqual(off)
  })

  it('knows a camera that is not listed by the name saved with it', () => {
    // Ids that hold no name, as on a Mac.
    const [desk, moved] = ['camera:avfoundation:one', 'camera:avfoundation:two']
    const saved = saveCameraBackground({}, [cam(desk, 'Desk (1)')], desk, blur)
    const sources = { cameraId: moved, cameraName: 'Desk (2)' }
    const read = (name?: string) => cameraBackgroundForRoom(moved, [], saved, name)
    expect(read()).toBeNull()
    expect(read(savedCameraName(moved, sources))).toStrictEqual(blur)
    const wanted = { cameraId: LEG, wantedCameraId: moved, wantedCameraName: 'Desk (2)' }
    expect(read(savedCameraName(moved, wanted))).toStrictEqual(blur)
    expect(savedCameraName(desk, sources)).toBeUndefined()
  })

  it('keeps blur and look across twin id changes, startup with both twins, and Linux port swaps', () => {
    for (const [saved, now, twin2, nowName] of [
      [LEG, T1, T2, 'USB Camera (1)'],
      [T1, LEG, T2, 'USB Camera'],
      [LIN_BY_ID, LIN_BY_PATH_1, LIN_BY_PATH_2, 'USB Camera (1) · USB 1-2'],
      [LIN_BY_PATH_1, LIN_BY_ID, LIN_BY_PATH_2, 'USB Camera']
    ] as const) {
      const beforeDevices = [cam(saved, 'USB Camera')]
      const bgs = saveCameraBackground({ [now]: off }, beforeDevices, saved, blur)
      const devices = [cam(now, nowName, saved), cam(twin2, 'USB Camera (2)')]
      const moved = moveCameraSettingsOnReconcile(
        {
          cameraBackgrounds: bgs,
          cameraLooks: { [saved]: look },
          cameraBackgroundMigration: 1
        },
        { cameraId: saved, cameraName: 'USB Camera' },
        { cameraId: now, cameraName: nowName },
        devices
      )
      expect(moved).not.toBeNull()
      const outNow = cameraOutputLayout(layout, now, moved!, devices)
      expect(outNow.cameraBackground?.mode).toBe('blur')
      expect(outNow.cameraLook?.brightness).toBe(0.2)
      expect(() => applyLive(outNow)).not.toThrow()
      expect(() => previewUpdate(outNow)).not.toThrow()

      const resolved = withCameraAliasesResolved(moved!, devices)
      expect(cameraOutputLayout(layout, saved, resolved, devices).cameraBackground?.mode).toBe(
        'blur'
      )
      // Fail-closed rule: twin 2 starts with the identical camera's blur, but never its look.
      expect(cameraOutputLayout(layout, twin2, resolved, devices).cameraBackground?.mode).toBe(
        'blur'
      )
      expect(cameraOutputLayout(layout, twin2, resolved, devices).cameraLook).toBeUndefined()
    }

    // Linux mid-show: camera runs under port id with blur while by-id holds an
    // old Off; twin unplugs so camera is listed as by-id with alt = port.
    const c920 = 'camera:linux-v4l2:2f6465762f76346c2f62792d69642f63393230'
    const brio = 'camera:linux-v4l2:2f6465762f76346c2f62792d69642f6272696f'
    const c920Device = [cam(c920, 'Logitech C920', LIN_BY_PATH_1)]
    const brioDevice = [cam(brio, 'BRIO', LIN_BY_PATH_1)]
    const midShowSettings = {
      cameraBackgrounds: {
        [c920]: { ...off, coversIds: [c920] },
        [LIN_BY_PATH_1]: { ...blur, cameraName: 'Logitech C920' }
      },
      cameraBackgroundMigration: 1
    }
    expect(
      cameraOutputLayout(layout, LIN_BY_PATH_1, midShowSettings, c920Device).cameraBackground?.mode
    ).toBe('blur')
    expect(
      cameraOutputLayout(layout, c920, midShowSettings, c920Device).cameraBackground?.mode
    ).toBe('blur')

    // BRIO without a look does not inherit a look saved under its Linux USB port.
    const resolvedLook = withCameraAliasesResolved(
      { cameraLooks: { [LIN_BY_PATH_1]: look } },
      brioDevice
    )
    expect(cameraOutputLayout(layout, brio, resolvedLook, brioDevice).cameraLook).toBeUndefined()
  })

  it('keeps a name-matched blur on an unplugged camera during a mid-show layout change', () => {
    const portA = 'camera:avfoundation-native:0x1100000012345678'
    const portB = 'camera:avfoundation-native:0x1200000012345678'
    const saved = saveCameraBackground(undefined, [cam(portA, 'USB Camera')], portA, blur)
    const stored = { cameraBackgrounds: saved, cameraBackgroundMigration: 1 }

    // Moved to port B (new id): blur comes from the name match.
    expect(
      cameraOutputLayout(layout, portB, stored, [cam(portB, 'USB Camera')], 'USB Camera')
        .cameraBackground
    ).toStrictEqual(blur)
    // Unplugged during a show (empty device list): saved sources.cameraName keeps blur.
    expect(
      cameraOutputLayout(layout, portB, stored, [], 'USB Camera').cameraBackground
    ).toStrictEqual(blur)
    // When the camera IS listed, the device's own name overrides a stale cameraName.
    expect(
      cameraOutputLayout(layout, portB, stored, [cam(portB, 'Logitech BRIO')], 'USB Camera')
        .cameraBackground
    ).toBeUndefined()
  })

  it('keeps the name of a blur picked while the camera is unplugged', () => {
    const portA = 'camera:avfoundation-native:0x11'
    const portB = 'camera:avfoundation-native:0x12'
    const listed = saveCameraBackground(undefined, [cam(portA, 'USB Camera')], portA, blur)
    for (const before of [undefined, listed]) {
      const saved = saveCameraBackground(before, [], portA, blur, 'USB Camera')
      // Plugged back into another port: a new id, so only the name finds it.
      expect(
        readCameraBackground(portB, [cam(portB, 'USB Camera')], saved, 'USB Camera')
      ).toStrictEqual({ kind: 'effect', background: blur })
    }
  })

  it('never spreads green or blue screens across identical cameras', () => {
    for (const [one, two] of [
      [
        'camera:windows-dshow:43616d~1111111111111111',
        'camera:windows-dshow:43616d~2222222222222222'
      ],
      ['camera:avfoundation-native:01', 'camera:avfoundation-native:02']
    ] as const) {
      const devices = [cam(one, 'Cam (1)'), cam(two, 'Cam (2)')]
      for (const screen of ['green', 'blue'] as const) {
        const saved = saveCameraBackground(undefined, devices, two, {
          ...DEFAULT_CAMERA_BACKGROUND,
          mode: screen
        })
        expect(saved?.['camera:windows-dshow:43616d']).toBeUndefined()
        expect(readCameraBackground(one, devices, saved)).toStrictEqual({ kind: 'nothing-saved' })
        expect(readCameraBackground(two, devices, saved)).toMatchObject({
          kind: 'effect',
          background: { mode: screen }
        })

        // Twin 1 explicitly set to Off; Twin 2 sets green/blue -> Twin 1 stays covered-off.
        const offFirst = saveCameraBackground(undefined, devices, one, off)
        const afterTwo = saveCameraBackground(offFirst, devices, two, {
          ...DEFAULT_CAMERA_BACKGROUND,
          mode: screen
        })
        expect(readCameraBackground(one, devices, afterTwo).kind).toBe('covered-off')
        expect(readCameraBackground(two, devices, afterTwo)).toMatchObject({
          kind: 'effect',
          background: { mode: screen }
        })

        // Picking green/blue on Twin 1 itself clears Twin 1's own Off so it takes effect.
        const onOne = saveCameraBackground(offFirst, devices, one, {
          ...DEFAULT_CAMERA_BACKGROUND,
          mode: screen
        })
        expect(readCameraBackground(one, devices, onOne)).toMatchObject({
          kind: 'effect',
          background: { mode: screen }
        })
      }
    }
  })

  it('exhaustive BFS: two identical cameras never go out plain after a blur unless covered by Off', () => {
    const LIN_BY_ID_X = 'camera:linux-v4l2:2f6465762f76346c2f62792d69642f6272696f'
    type Os = 'win' | 'lin'
    type Cam = 'A' | 'B' | 'X'
    type Mode = 'blur' | 'off'
    type HistoryEntry = { ids: string[]; mode: Mode; cam: Cam }
    type State = {
      at: number[]
      solo: Cam | null
      seen: Array<[Cam, string]>
      useId: string | null
      useName: string | null
      useCam: Cam | null
      show: boolean
      saved: Record<string, StoredCameraBackground> | undefined
      hist: HistoryEntry[]
    }

    const loneId = (os: Os, c: Cam): string =>
      c === 'X' ? LIN_BY_ID_X : os === 'win' ? LEG : LIN_BY_ID
    const modelName = (c: Cam): string => (c === 'X' ? 'Logitech BRIO' : 'USB Camera')
    const portId = (os: Os, p: number): string =>
      os === 'win' ? (p === 1 ? T1 : T2) : p === 1 ? LIN_BY_PATH_1 : LIN_BY_PATH_2

    const listing = (
      os: Os,
      cams: readonly Cam[],
      at: readonly number[],
      solo: Cam | null,
      seen: ReadonlyArray<[Cam, string]>
    ): Array<{ device: Device; cam: Cam }> => {
      const twinsPresent = cams.filter((c, i) => at[i] !== 0 && c !== 'X').length
      const out: Array<{ device: Device; cam: Cam }> = []
      let twinIdx = 0
      for (let i = 0; i < cams.length; i++) {
        const c = cams[i]!
        const p = at[i]!
        if (!p) continue
        const pid = portId(os, p)
        if (c !== 'X' && twinsPresent === 2) {
          twinIdx += 1
          const alt = solo === c ? loneId(os, c) : undefined
          const name =
            os === 'lin'
              ? `${modelName(c)} (${twinIdx}) · USB 1-${p + 1}`
              : `${modelName(c)} (${twinIdx})`
          out.push({ device: cam(pid, name, alt), cam: c })
        } else {
          const alt =
            os === 'lin' || seen.some(([sc, sid]) => sc === c && sid === pid) ? pid : undefined
          out.push({ device: cam(loneId(os, c), modelName(c), alt), cam: c })
        }
      }
      return out
    }

    const matchCam = (u: string, devs: ReadonlyArray<{ device: Device; cam: Cam }>) => {
      const exact = devs.find((d) => d.device.id === u)
      if (exact) return exact
      const byAlt = devs.filter((d) => d.device.alternateId === u)
      return byAlt.length === 1 ? byAlt[0] : undefined
    }

    const idsOf = (
      os: Os,
      u: string,
      devs: ReadonlyArray<{ device: Device; cam: Cam }>
    ): string[] => {
      const set = new Set<string>([u])
      const matched = matchCam(u, devs)
      if (matched) {
        set.add(matched.device.id)
        if (matched.device.alternateId) set.add(matched.device.alternateId)
      }
      if (os === 'win') {
        for (const id of [...set]) {
          const tilde = id.indexOf('~')
          if (tilde > 0) set.add(id.slice(0, tilde))
        }
      }
      return [...set].sort()
    }

    const stateKey = (s: State): string => {
      const savedEntries = s.saved
        ? Object.keys(s.saved)
            .sort()
            .map((k) => {
              const e = s.saved![k]!
              return [k, e.mode, e.cameraName ?? null, e.coversIds ?? null]
            })
        : null
      return JSON.stringify([s.at, s.solo, s.seen, s.useId, s.useCam, s.show, savedEntries, s.hist])
    }

    // Depth 7 catches deliberate rule breaks ("any Off counts", "no match by name")
    // in under a second; 8 is the maximum (at 9 the model reaches a case the app
    // cannot tell apart: Off pressed on an identical camera in the same place).
    const depth = Number(process.env.VIDEORC_BLUR_BFS_DEPTH ?? 7)

    for (const [os, cams] of [
      ['win', ['A', 'B'] as readonly Cam[]],
      ['lin', ['A', 'B', 'X'] as readonly Cam[]]
    ] as const) {
      const settle = (
        at: number[],
        soloIn: Cam | null,
        seenIn: ReadonlyArray<[Cam, string]>,
        useIdIn: string | null,
        useNameIn: string | null,
        useCamIn: Cam | null,
        show: boolean,
        saved: Record<string, StoredCameraBackground> | undefined,
        hist: HistoryEntry[]
      ): State => {
        const devs = listing(os, cams, at, soloIn, seenIn)
        const seenMap = new Map<string, [Cam, string]>()
        for (const pair of seenIn) seenMap.set(`${pair[0]}:${pair[1]}`, pair)
        for (const { device, cam: c } of devs) {
          if (device.id === portId(os, 1) || device.id === portId(os, 2)) {
            seenMap.set(`${c}:${device.id}`, [c, device.id])
          }
        }
        const seen = [...seenMap.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([, v]) => v)
        const lone = devs.find((d) => d.device.id === loneId(os, 'A'))
        let solo = lone ? lone.cam : soloIn
        if (solo && !at[cams.indexOf(solo)]) solo = null

        let useId = useIdIn
        let useName = useNameIn
        let useCam = useCamIn
        if (useId && !show) {
          const next = reconcileSourceSelection(
            { cameraId: useId, cameraName: useName ?? undefined, captureOff: true },
            devs.map((d) => d.device)
          )
          useId = next.cameraId || null
          useName = next.cameraName || null
          useCam = useId ? (matchCam(useId, devs)?.cam ?? null) : null
        }
        return { at, solo, seen, useId, useName, useCam, show, saved, hist }
      }

      const start: State = {
        at: cams.map(() => 0),
        solo: null,
        seen: [],
        useId: null,
        useName: null,
        useCam: null,
        show: false,
        saved: undefined,
        hist: []
      }
      let frontier: Array<{ state: State; path: string[] }> = [{ state: start, path: [] }]
      const known = new Set<string>([stateKey(start)])
      let transitions = 0

      for (let step = 0; step < depth; step++) {
        const nextFrontier: Array<{ state: State; path: string[] }> = []
        for (const { state: s, path } of frontier) {
          const devs = listing(os, cams, s.at, s.solo, s.seen)
          const devList = devs.map((d) => d.device)
          const candidates: Array<{ name: string; next: State }> = []

          for (let k = 0; k < cams.length; k++) {
            const c = cams[k]!
            if (s.at[k]) {
              const nextAt = [...s.at]
              nextAt[k] = 0
              candidates.push({
                name: `unplug ${c}`,
                next: settle(
                  nextAt,
                  s.solo,
                  s.seen,
                  s.useId,
                  s.useName,
                  s.useCam,
                  s.show,
                  s.saved,
                  s.hist
                )
              })
            } else {
              for (const p of [1, 2]) {
                if (!s.at.includes(p)) {
                  const nextAt = [...s.at]
                  nextAt[k] = p
                  candidates.push({
                    name: `plug ${c} in port ${p}`,
                    next: settle(
                      nextAt,
                      s.solo,
                      s.seen,
                      s.useId,
                      s.useName,
                      s.useCam,
                      s.show,
                      s.saved,
                      s.hist
                    )
                  })
                }
              }
            }
          }

          candidates.push({
            name: 'restart',
            next: settle([...s.at], null, [], s.useId, s.useName, s.useCam, false, s.saved, s.hist)
          })

          if (s.useId && matchCam(s.useId, devs)) {
            candidates.push({
              name: s.show ? 'end show' : 'start show',
              next: settle(
                [...s.at],
                s.solo,
                s.seen,
                s.useId,
                s.useName,
                s.useCam,
                !s.show,
                s.saved,
                s.hist
              )
            })
          }

          if (!s.show) {
            for (const { device, cam: c } of devs) {
              if (s.useId !== device.id) {
                candidates.push({
                  name: `pick ${device.id} (${c})`,
                  next: { ...s, useId: device.id, useName: device.name, useCam: c }
                })
              }
            }
          }

          if (s.useId) {
            const useCam = matchCam(s.useId, devs)?.cam ?? (s.show ? s.useCam : null)
            if (useCam) {
              const curIds = idsOf(os, s.useId, devs)
              for (const [mode, choice] of [
                ['blur', blur],
                ['off', off]
              ] as const) {
                const nextSaved = saveCameraBackground(
                  s.saved,
                  devList,
                  s.useId,
                  choice,
                  s.useName ?? undefined
                )
                const nextHist = [
                  ...s.hist.filter(
                    (h) =>
                      !(
                        h.mode === mode &&
                        h.cam === useCam &&
                        JSON.stringify(h.ids) === JSON.stringify(curIds)
                      )
                  ),
                  { ids: curIds, mode, cam: useCam }
                ]
                candidates.push({
                  name: mode,
                  next: { ...s, saved: nextSaved, hist: nextHist }
                })
              }
            }
          }

          for (const { name, next: t } of candidates) {
            transitions += 1
            if (t.useId) {
              const tDevs = listing(os, cams, t.at, t.solo, t.seen)
              // Check while listed, AND during a show even while the camera in
              // use is unplugged (layout change mid-show).
              const activeCam = matchCam(t.useId, tDevs)?.cam ?? (t.show ? t.useCam : null)
              if (activeCam) {
                const tDevList = tDevs.map((d) => d.device)
                const resolved = readCameraBackground(
                  t.useId,
                  tDevList,
                  t.saved,
                  t.useName ?? undefined
                )

                if (resolved.kind !== 'nothing-saved') {
                  expect(resolved.background).not.toHaveProperty('cameraName')
                  expect(resolved.background).not.toHaveProperty('coversIds')
                }

                const out = cameraOutputLayout(
                  layout,
                  t.useId,
                  { cameraBackgrounds: t.saved, cameraBackgroundMigration: 1 },
                  tDevList,
                  t.useName ?? undefined
                )
                const outIsBlur = out.cameraBackground !== undefined
                expect(outIsBlur).toBe(resolved.kind === 'effect')
                if (outIsBlur) {
                  expect(() => applyLive(out)).not.toThrow()
                }

                if (name === 'off') {
                  expect(resolved.kind).toBe('covered-off')
                  expect(outIsBlur).toBe(false)
                }

                if (!outIsBlur) {
                  const curS = new Set(idsOf(os, t.useId, tDevs))
                  const mine = t.hist.filter((h) => h.cam === activeCam)
                  const same = t.hist.filter((h) => {
                    const hs = new Set(h.ids)
                    return [...curS].every((id) => hs.has(id))
                  })
                  const sameLastWasOff = same.at(-1)?.mode === 'off'
                  const lastMine = mine.at(-1)
                  if (lastMine?.mode === 'blur' && !sameLastWasOff) {
                    const bSet = new Set(lastMine.ids)
                    const idx = t.hist.indexOf(lastMine)
                    const sharedBs = [...curS].filter((id) => bSet.has(id))
                    const otherOffSameId =
                      sharedBs.length > 0 &&
                      t.hist.slice(idx + 1).some((h) => {
                        if (h.mode !== 'off') return false
                        const s2 = new Set(h.ids)
                        return (
                          [...curS].some((id) => s2.has(id)) && sharedBs.every((id) => s2.has(id))
                        )
                      })
                    expect(
                      otherOffSameId,
                      `${os} privacy violation after blur at ${[...path, name].join(' > ')}`
                    ).toBe(true)
                  }
                  for (let idx = 0; idx < t.hist.length; idx++) {
                    const h = t.hist[idx]!
                    if (h.mode !== 'blur' || modelName(h.cam) !== modelName(activeCam)) continue
                    const bSet = new Set(h.ids)
                    const shared = [...curS].filter((id) => bSet.has(id))
                    if (!shared.length) continue
                    const coveredByLaterOff = t.hist.slice(idx + 1).some((h2) => {
                      if (h2.mode !== 'off') return false
                      const s2 = new Set(h2.ids)
                      return [...curS].some((id) => s2.has(id)) && shared.every((id) => s2.has(id))
                    })
                    expect(
                      coveredByLaterOff,
                      `${os} privacy violation on shared twin id at ${[...path, name].join(' > ')}`
                    ).toBe(true)
                  }
                }
              }
            }

            const key = stateKey(t)
            if (!known.has(key)) {
              known.add(key)
              nextFrontier.push({ state: t, path: [...path, name] })
            }
          }
        }
        frontier = nextFrontier
      }
      expect(transitions).toBeGreaterThan(100)
    }
  })
})
