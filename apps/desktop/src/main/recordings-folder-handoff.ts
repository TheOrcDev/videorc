// The recordings folder crosses over to the GPUI app (plan 262 B1).
//
// Electron keeps the folder a streamer chose as a handle in the Studio's
// settings (`videorc.settings`'s `outputDirectoryHandle`), and the handle's
// path in `output-directory-authority.json` under `safeStorage`, which the
// GPUI app can't read. The GPUI app reads the folder as a plain path from the
// backend's UI settings store under `videorc.recordingsFolder`
// (`crates/videorc-app-core/src/studio/recordings_folder.rs`). Main hands its
// choice over to that key: at every backend connection (launch and engine
// restarts) and whenever a window changes the Studio's settings, so the
// folder is already in place when the GPUI app opens the same profile.
//
// Only a known change to "no folder" (Use default, or the agent's
// `recordingFolder: "default"`, heard as a change or found by a reconnect
// after this run handed a folder over) removes the key; a launch without a
// folder leaves it alone, so a folder chosen in the GPUI app survives a
// rollback (the GPUI app clears Electron's folder whenever it writes its own).

import type { UiSettingsChange, UiSettingsSetParams, UiSettingsValue } from '../shared/backend'

/** The GPUI app's key (`keys::RECORDINGS_FOLDER`). */
export const RECORDINGS_FOLDER_KEY = 'videorc.recordingsFolder'
/** The Studio's settings (`lib/capture.ts` `STORAGE_KEYS.settings`). */
export const STUDIO_SETTINGS_KEY = 'videorc.settings'

/** What the GPUI app's `StoredFolder` reads: an absolute path and its name. */
export type HandedOverFolder = { path: string; displayName: string }

export interface RecordingsFolderHandoffDeps {
  /** `ui.settings.get` for these keys. */
  read(keys: string[]): Promise<Record<string, UiSettingsValue>>
  /** `ui.settings.set`. */
  write(params: UiSettingsSetParams): Promise<unknown>
  /** The handle's remembered folder, whether or not it is there right now. */
  resolve(handleId: string): Promise<HandedOverFolder>
  warn(message: string): void
}

/** The chosen folder's handle in the Studio's stored settings, or null for the default folder. */
export function chosenFolderHandle(stored: UiSettingsValue | undefined): string | null {
  let settings: unknown = stored
  if (typeof stored === 'string') {
    try {
      settings = JSON.parse(stored)
    } catch {
      return null
    }
  }
  if (!settings || typeof settings !== 'object' || Array.isArray(settings)) return null
  const handle = (settings as { outputDirectoryHandle?: unknown }).outputDirectoryHandle
  return typeof handle === 'string' && handle.length > 0 ? handle : null
}

/** The value the GPUI app reads: its JSON text in a string, as the store keeps every value. */
export function handedOverValue(folder: HandedOverFolder): string {
  return JSON.stringify({ path: folder.path, displayName: folder.displayName })
}

export class RecordingsFolderHandoff {
  /**
   * The choice the store is known to hold under the key: a handle handed
   * over, null once "no folder" was handed over (or found at launch),
   * undefined until the first read. It changes only after the store took the
   * write, so a write that failed is made again by the next sync.
   */
  private handed: string | null | undefined = undefined
  /** One queue for sync and changes: each reads and writes after the one before. */
  private queue: Promise<void> = Promise.resolve()

  constructor(private readonly deps: RecordingsFolderHandoffDeps) {}

  /**
   * A backend connection (launch, engine restart), once main hears
   * `ui.settings.changed`: hand the chosen folder over. A Use default that
   * landed while main was not listening removes the key it handed over.
   */
  sync(): Promise<void> {
    return this.enqueue(async () => {
      const entries = await this.deps.read([STUDIO_SETTINGS_KEY, RECORDINGS_FOLDER_KEY])
      const handle = chosenFolderHandle(entries[STUDIO_SETTINGS_KEY])
      if (handle) {
        if (await this.put(handle, entries[RECORDINGS_FOLDER_KEY])) this.handed = handle
        return
      }
      if (this.handed && RECORDINGS_FOLDER_KEY in entries) {
        await this.deps.write({ delete: [RECORDINGS_FOLDER_KEY] })
      }
      this.handed = null
    })
  }

  /** A batch landed in the store: follow a changed choice. */
  changed(change: UiSettingsChange): Promise<void> {
    const put = Object.prototype.hasOwnProperty.call(change.put, STUDIO_SETTINGS_KEY)
    if (!put && !change.delete.includes(STUDIO_SETTINGS_KEY)) return Promise.resolve()
    const handle = put ? chosenFolderHandle(change.put[STUDIO_SETTINGS_KEY]) : null
    return this.enqueue(async () => {
      const previous = this.handed
      if (handle === previous) return
      if (handle) {
        if (await this.put(handle, undefined)) this.handed = handle
        return
      }
      if (previous) await this.deps.write({ delete: [RECORDINGS_FOLDER_KEY] })
      this.handed = null
    })
  }

  /** True once the store holds the handle's folder. */
  private async put(handle: string, current: UiSettingsValue | undefined): Promise<boolean> {
    let folder: HandedOverFolder
    try {
      folder = await this.deps.resolve(handle)
    } catch (error) {
      this.deps.warn(
        `[recordings-folder] the chosen folder was not handed over: ${error instanceof Error ? error.message : String(error)}`
      )
      return false
    }
    const value = handedOverValue(folder)
    if (current !== value) await this.deps.write({ put: { [RECORDINGS_FOLDER_KEY]: value } })
    return true
  }

  private enqueue(step: () => Promise<void>): Promise<void> {
    const next = this.queue.then(step).catch((error: unknown) => {
      this.deps.warn(
        `[recordings-folder] the hand-over failed: ${error instanceof Error ? error.message : String(error)}`
      )
    })
    this.queue = next
    return next
  }
}
