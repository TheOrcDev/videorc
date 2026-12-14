import { describe, expect, it, vi } from 'vitest'

import type { UiSettingsSetParams, UiSettingsValue } from '../shared/backend'
import {
  chosenFolderHandle,
  handedOverValue,
  RECORDINGS_FOLDER_KEY,
  RecordingsFolderHandoff,
  STUDIO_SETTINGS_KEY
} from './recordings-folder-handoff'

const HANDLE = 'directory:11111111-2222-4333-8444-555555555555'
const OTHER = 'directory:66666666-7777-4888-9999-aaaaaaaaaaaa'
const FOLDERS: Record<string, { path: string; displayName: string }> = {
  [HANDLE]: { path: '/Volumes/Media/Takes', displayName: 'Takes' },
  [OTHER]: { path: '/home/streamer/Videos/Streams', displayName: 'Streams' }
}

/** The Studio's settings as the renderer stores them: their JSON text. */
const studioSettings = (handle?: string): string =>
  JSON.stringify({
    outputDirectory: handle ? FOLDERS[handle]!.displayName : '',
    keepOriginalRecording: true,
    ...(handle ? { outputDirectoryHandle: handle } : {})
  })

function fakeStore(initial: Record<string, UiSettingsValue>) {
  const entries: Record<string, UiSettingsValue> = { ...initial }
  const writes: UiSettingsSetParams[] = []
  const warn = vi.fn()
  /** The engine is away: writes fail until it is back. */
  const engine = { away: false, reads: 0, readGate: null as Promise<void> | null }
  const handoff = new RecordingsFolderHandoff({
    read: async (keys) => {
      engine.reads += 1
      const snapshot = Object.fromEntries(
        keys.filter((key) => key in entries).map((key) => [key, entries[key]!])
      )
      if (engine.readGate) await engine.readGate
      return snapshot
    },
    write: async (params) => {
      if (engine.away) throw new Error('Videorc is reconnecting.')
      writes.push(params)
      for (const [key, value] of Object.entries(params.put ?? {})) entries[key] = value
      for (const key of params.delete ?? []) delete entries[key]
    },
    resolve: async (handleId) => {
      const folder = FOLDERS[handleId]
      if (!folder) throw new Error('Directory handle is unknown. Choose the folder again.')
      return folder
    },
    warn
  })
  /** A window saved the Studio's settings. */
  const save = (handle?: string) => {
    const value = studioSettings(handle)
    entries[STUDIO_SETTINGS_KEY] = value
    return handoff.changed({ revision: 1, put: { [STUDIO_SETTINGS_KEY]: value }, delete: [] })
  }
  return { entries, writes, warn, handoff, save, engine }
}

/** What the GPUI app's `StoredFolder::from_stored` parses. */
const gpuiReads = (value: UiSettingsValue | undefined) =>
  typeof value === 'string' ? JSON.parse(value) : value

describe('the recordings folder hand-over to the GPUI app (plan 262 B1)', () => {
  it('writes the chosen folder as a plain path at launch', async () => {
    const store = fakeStore({ [STUDIO_SETTINGS_KEY]: studioSettings(HANDLE) })
    await store.handoff.sync()
    expect(gpuiReads(store.entries[RECORDINGS_FOLDER_KEY])).toEqual({
      path: '/Volumes/Media/Takes',
      displayName: 'Takes'
    })
    await store.handoff.sync()
    expect(store.writes).toHaveLength(1)
  })

  it('leaves the key alone at a launch without a chosen folder', async () => {
    const gpuiChoice = handedOverValue({ path: '/srv/gpui', displayName: 'gpui' })
    const store = fakeStore({
      [STUDIO_SETTINGS_KEY]: studioSettings(),
      [RECORDINGS_FOLDER_KEY]: gpuiChoice
    })
    await store.handoff.sync()
    expect(store.writes).toEqual([])
    expect(store.entries[RECORDINGS_FOLDER_KEY]).toBe(gpuiChoice)
  })

  it('follows a new choice and Use default', async () => {
    const store = fakeStore({ [STUDIO_SETTINGS_KEY]: studioSettings(HANDLE) })
    await store.handoff.sync()
    await store.save(OTHER)
    expect(gpuiReads(store.entries[RECORDINGS_FOLDER_KEY])).toEqual(FOLDERS[OTHER])
    await store.save()
    expect(store.entries[RECORDINGS_FOLDER_KEY]).toBeUndefined()
    expect(store.writes.at(-1)).toEqual({ delete: [RECORDINGS_FOLDER_KEY] })
  })

  it('ignores batches that do not change the choice', async () => {
    const store = fakeStore({ [STUDIO_SETTINGS_KEY]: studioSettings(HANDLE) })
    await store.handoff.sync()
    await store.save(HANDLE)
    await store.handoff.changed({ revision: 2, put: { 'videorc.theme': '"dark"' }, delete: [] })
    await store.handoff.changed({
      revision: 3,
      put: { [RECORDINGS_FOLDER_KEY]: handedOverValue(FOLDERS[HANDLE]!) },
      delete: []
    })
    expect(store.writes).toHaveLength(1)
  })

  it('a choice saved before the first read is still handed over', async () => {
    const store = fakeStore({})
    await store.save(HANDLE)
    expect(gpuiReads(store.entries[RECORDINGS_FOLDER_KEY])).toEqual(FOLDERS[HANDLE])
  })

  it('keeps going when the handle cannot be resolved, and says why', async () => {
    const store = fakeStore({
      [STUDIO_SETTINGS_KEY]: studioSettings(HANDLE).replace(
        HANDLE,
        'directory:00000000-0000-4000-8000-000000000000'
      )
    })
    await store.handoff.sync()
    expect(store.writes).toEqual([])
    expect(store.warn).toHaveBeenCalledWith(expect.stringMatching(/not handed over: .*unknown/))
    await store.save(HANDLE)
    expect(gpuiReads(store.entries[RECORDINGS_FOLDER_KEY])).toEqual(FOLDERS[HANDLE])
  })

  it('a write that failed is made again at the next reconnect', async () => {
    const store = fakeStore({ [STUDIO_SETTINGS_KEY]: studioSettings(HANDLE) })
    await store.handoff.sync()

    // A new folder while the engine is away: the put fails.
    store.engine.away = true
    await store.save(OTHER)
    expect(store.warn).toHaveBeenCalledWith(expect.stringMatching(/hand-over failed/))
    expect(gpuiReads(store.entries[RECORDINGS_FOLDER_KEY])).toEqual(FOLDERS[HANDLE])
    store.engine.away = false
    await store.handoff.sync()
    expect(gpuiReads(store.entries[RECORDINGS_FOLDER_KEY])).toEqual(FOLDERS[OTHER])

    // Use default while the engine is away: the delete fails, then lands.
    store.engine.away = true
    await store.save()
    expect(store.entries[RECORDINGS_FOLDER_KEY]).toBeDefined()
    store.engine.away = false
    await store.handoff.sync()
    expect(store.entries[RECORDINGS_FOLDER_KEY]).toBeUndefined()
  })

  it('a Use default main never heard is found by the reconnect', async () => {
    const store = fakeStore({ [STUDIO_SETTINGS_KEY]: studioSettings(HANDLE) })
    await store.handoff.sync()
    // The engine restarted; the renderer saved Use default before main
    // listened again, so no change reached the hand-over.
    store.entries[STUDIO_SETTINGS_KEY] = studioSettings()
    await store.handoff.sync()
    expect(store.entries[RECORDINGS_FOLDER_KEY]).toBeUndefined()
    expect(store.writes.at(-1)).toEqual({ delete: [RECORDINGS_FOLDER_KEY] })
  })

  it('a Use default heard while a sync is reading still removes the key', async () => {
    const store = fakeStore({ [STUDIO_SETTINGS_KEY]: studioSettings(HANDLE) })
    let release!: () => void
    store.engine.readGate = new Promise((resolve) => (release = resolve))
    // The sync read the store with the folder still chosen; Use default lands
    // before its answer arrives.
    const syncing = store.handoff.sync()
    await vi.waitFor(() => expect(store.engine.reads).toBe(1))
    const useDefault = store.save()
    release()
    await Promise.all([syncing, useDefault])
    expect(store.entries[RECORDINGS_FOLDER_KEY]).toBeUndefined()
    expect(store.writes.map((write) => Object.keys(write))).toEqual([['put'], ['delete']])
  })

  it('reads the handle from the stored text or a JSON value, and nothing else', () => {
    expect(chosenFolderHandle(studioSettings(HANDLE))).toBe(HANDLE)
    expect(chosenFolderHandle({ outputDirectoryHandle: HANDLE })).toBe(HANDLE)
    expect(chosenFolderHandle(studioSettings())).toBeNull()
    expect(chosenFolderHandle(JSON.stringify({ outputDirectoryHandle: '' }))).toBeNull()
    expect(chosenFolderHandle('not json')).toBeNull()
    expect(chosenFolderHandle(undefined)).toBeNull()
    expect(chosenFolderHandle(['x'])).toBeNull()
  })
})
