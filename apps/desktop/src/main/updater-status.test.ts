import { describe, expect, it } from 'vitest'

import {
  BACKGROUND_RECHECK_INTERVAL_MS,
  clampPercent,
  isMissingUpdateFeedError,
  missingFeedStatusEvent,
  settleStatusAfterCheck,
  shouldAutoDownload,
  shouldBackgroundRecheck,
  updateReadyNotification,
  updateStatusFromEvent
} from './updater-status'

describe('isMissingUpdateFeedError', () => {
  it('treats an unpublished feed (no channel / 404 manifest) as benign', () => {
    // The exact shape electron-updater throws for a Windows client hitting a
    // macOS-only feed (the tester report).
    expect(
      isMissingUpdateFeedError(
        'Cannot find channel "latest.yml" update info: HttpError: 404 "method: GET url: https://www.videorc.com/api/updates/latest.yml"'
      )
    ).toBe(true)
    expect(isMissingUpdateFeedError('HttpError: 404 latest-mac.yml')).toBe(true)
    expect(isMissingUpdateFeedError('Cannot find channel')).toBe(true)
  })

  it('does not swallow real errors', () => {
    expect(isMissingUpdateFeedError('net::ERR_INTERNET_DISCONNECTED')).toBe(false)
    expect(isMissingUpdateFeedError('sha512 checksum mismatch')).toBe(false)
    // A 404 mid-download of a package is a real failure, not a missing manifest.
    expect(isMissingUpdateFeedError('HttpError: 404 Videorc-0.9.25-win-x64.exe')).toBe(false)
  })
})

// Plan 262 Q4: a rollback turns the feed off, and the feed answers 404. On
// macOS that used to settle as plain 'unsupported', which stopped every
// background re-check and told the streamer the build doesn't update itself.
describe('missingFeedStatusEvent', () => {
  it('reads a macOS 404 on latest-mac.yml as a feed turned off, and keeps checking', () => {
    expect(isMissingUpdateFeedError('HttpError: 404 latest-mac.yml')).toBe(true)
    const status = updateStatusFromEvent(missingFeedStatusEvent('darwin'))
    expect(status).toEqual({ phase: 'unsupported', reason: 'feed-unavailable' })
    expect(shouldBackgroundRecheck(status)).toBe(true)
  })

  it('keeps a Windows build on its unpublished-feed state', () => {
    const status = updateStatusFromEvent(missingFeedStatusEvent('win32'))
    expect(status).toEqual({ phase: 'unsupported', reason: 'windows-feed-unpublished' })
    expect(shouldBackgroundRecheck(status)).toBe(true)
  })
})

describe('updater status mapping', () => {
  it('maps each lifecycle event to its matching status', () => {
    expect(updateStatusFromEvent({ type: 'checking' })).toEqual({ phase: 'checking' })
    expect(updateStatusFromEvent({ type: 'available', version: '1.2.3' })).toEqual({
      phase: 'available',
      version: '1.2.3'
    })
    expect(updateStatusFromEvent({ type: 'not-available', currentVersion: '1.0.0' })).toEqual({
      phase: 'not-available',
      currentVersion: '1.0.0'
    })
    expect(updateStatusFromEvent({ type: 'downloaded', version: '1.2.3' })).toEqual({
      phase: 'downloaded',
      version: '1.2.3'
    })
    expect(updateStatusFromEvent({ type: 'error', message: 'nope' })).toEqual({
      phase: 'error',
      message: 'nope'
    })
    expect(updateStatusFromEvent({ type: 'unsupported' })).toEqual({ phase: 'unsupported' })
    expect(
      updateStatusFromEvent({ type: 'unsupported', reason: 'windows-feed-unpublished' })
    ).toEqual({ phase: 'unsupported', reason: 'windows-feed-unpublished' })
  })

  it('clamps and rounds download progress into 0–100', () => {
    expect(updateStatusFromEvent({ type: 'progress', percent: 42.7 })).toEqual({
      phase: 'downloading',
      percent: 43
    })
    expect(clampPercent(-5)).toBe(0)
    expect(clampPercent(150)).toBe(100)
    expect(clampPercent(Number.NaN)).toBe(0)
  })

  // Regression (0.9.12 era): the launch-time check was the ONLY check, so a
  // release shipped while the app was running never surfaced the sidebar chip —
  // the user had to relaunch or manually check in Settings. The background flow
  // must re-check periodically while the app stays open.
  it('re-checks periodically from settled states, never mid-flight or once staged', () => {
    expect(shouldBackgroundRecheck({ phase: 'idle' })).toBe(true)
    expect(shouldBackgroundRecheck({ phase: 'not-available', currentVersion: '1.0.0' })).toBe(true)
    expect(shouldBackgroundRecheck({ phase: 'error', message: 'offline' })).toBe(true)
    // 'available' with no download in flight means the background download
    // failed — a re-check retries it.
    expect(shouldBackgroundRecheck({ phase: 'available', version: '1.2.3' })).toBe(true)

    expect(shouldBackgroundRecheck({ phase: 'checking' })).toBe(false)
    expect(shouldBackgroundRecheck({ phase: 'downloading', percent: 40 })).toBe(false)
    expect(shouldBackgroundRecheck({ phase: 'downloaded', version: '1.2.3' })).toBe(false)
    // A build that really can't update itself (dev, unpackaged, no feed
    // config) never checks in the background.
    expect(shouldBackgroundRecheck({ phase: 'unsupported' })).toBe(false)
    expect(shouldBackgroundRecheck({ phase: 'unsupported', reason: 'feed-unavailable' })).toBe(true)
    // A Windows build with no feed yet keeps checking: signing in or a public
    // Alpha can open one while the app stays open.
    expect(
      shouldBackgroundRecheck({ phase: 'unsupported', reason: 'windows-feed-unpublished' })
    ).toBe(true)
    // Linux keeps asking videorc.com: after an offline launch, and for the
    // release after the one it already announces.
    expect(shouldBackgroundRecheck({ phase: 'unsupported', reason: 'linux-version-unknown' })).toBe(
      true
    )
    expect(shouldBackgroundRecheck({ phase: 'download-available', version: '1.2.3' })).toBe(true)

    expect(BACKGROUND_RECHECK_INTERVAL_MS).toBe(30 * 60 * 1000)
  })

  it('maps a Linux notice to its own phase, never a download', () => {
    expect(
      updateStatusFromEvent({ type: 'download-available', version: '0.15.0-alpha.1' })
    ).toEqual({ phase: 'download-available', version: '0.15.0-alpha.1' })
    expect(shouldAutoDownload({ phase: 'download-available', version: '0.15.0-alpha.1' })).toBe(
      false
    )
  })

  it('auto-downloads only when an update is available', () => {
    expect(shouldAutoDownload({ phase: 'available', version: '1.2.3' })).toBe(true)
    expect(shouldAutoDownload({ phase: 'not-available', currentVersion: '1.0.0' })).toBe(false)
    expect(shouldAutoDownload({ phase: 'idle' })).toBe(false)
    expect(shouldAutoDownload({ phase: 'downloaded', version: '1.2.3' })).toBe(false)
  })
})

describe('updateReadyNotification (plan 174 I-20)', () => {
  it('says the update is ready and that quitting installs it', () => {
    expect(updateReadyNotification('0.9.141', false)).toEqual({
      title: 'Videorc 0.9.141 is ready',
      body: 'Restart Videorc to finish updating, or it installs the next time you quit.'
    })
  })

  it('never shows an OS banner while a recording or a livestream runs', () => {
    expect(updateReadyNotification('0.9.141', true)).toBeNull()
  })
})

describe('settleStatusAfterCheck', () => {
  it('settles a check that resolved without an updater event as unsupported', () => {
    // electron-updater resolves null with no event for an AppImage run without APPIMAGE.
    expect(settleStatusAfterCheck({ phase: 'checking' })).toEqual({ phase: 'unsupported' })
  })

  it('keeps every status an updater event already set', () => {
    for (const status of [
      { phase: 'idle' },
      { phase: 'available', version: '1.2.3' },
      { phase: 'not-available', currentVersion: '1.2.2' },
      { phase: 'downloading', percent: 40 },
      { phase: 'downloaded', version: '1.2.3' },
      { phase: 'error', message: 'offline' },
      { phase: 'unsupported', reason: 'windows-feed-unpublished' }
    ] as const) {
      expect(settleStatusAfterCheck(status)).toBe(status)
    }
  })
})
