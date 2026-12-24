import { describe, expect, it } from 'vitest'

import {
  standInLine,
  microphoneStatus,
  selectedDeviceStatus,
  systemAudioStatus,
  unknownDeviceWarnings,
  videoSourceStatus
} from '@/lib/source-status'
import { SCREEN_SHARE_DIALOG_PENDING_MESSAGE } from '@/lib/state-labels'
import { takeoverMicrophoneStatus } from '@/lib/takeover-microphone'

// Plan 173: one status vocabulary for the four Sources rows.

describe('selectedDeviceStatus', () => {
  const devices = [
    { id: 'cam-a', status: 'available' as const },
    { id: 'cam-b', status: 'unavailable' as const }
  ]

  it('is undefined with nothing selected, missing when the id is not listed', () => {
    expect(selectedDeviceStatus(devices, undefined)).toBeUndefined()
    expect(selectedDeviceStatus(devices, 'cam-z')).toBe('missing')
    expect(selectedDeviceStatus(devices, 'cam-b')).toBe('unavailable')
    expect(selectedDeviceStatus(devices, 'cam-a')).toBe('available')
  })
})

describe('videoSourceStatus', () => {
  const base = { kind: 'camera' as const, selected: true, switching: false }

  it('says Switching while a live switch is in flight, even with nothing selected', () => {
    expect(videoSourceStatus({ ...base, selected: false, switching: true })).toEqual({
      label: 'Switching',
      tone: 'warn'
    })
  })

  it('shows no chip with nothing selected: the picker says None or Off', () => {
    expect(videoSourceStatus({ ...base, selected: false, preview: { state: 'live' } })).toBeNull()
  })

  it('says Live for a delivering source', () => {
    expect(videoSourceStatus({ ...base, preview: { state: 'live', frameAgeMs: 40 } })).toEqual({
      label: 'Receiving',
      tone: 'good'
    })
  })

  it('names a camera that is on but sends no video (plan 216 D2)', () => {
    const silent = { state: 'live' as const, noVideo: true }
    expect(videoSourceStatus({ ...base, preview: silent, name: 'MacBook Pro Camera' })).toEqual({
      label: 'No video',
      tone: 'warn',
      hint: "MacBook Pro Camera isn't sending video. Close other apps that use it, or choose another camera."
    })
    // A stand-in that sends nothing keeps the line with the fix.
    expect(
      videoSourceStatus({
        ...base,
        preview: silent,
        name: 'MacBook Pro Camera',
        standIn: {
          kind: 'camera',
          wantedName: 'iPhone',
          usingName: 'MacBook Pro Camera',
          available: false
        }
      })?.hint
    ).toMatch(/^MacBook Pro Camera isn't sending video\./)
    expect(videoSourceStatus({ ...base, preview: silent })?.hint).toMatch(
      /^Your camera isn't sending video\./
    )
    // Starting up is not silence, and only a camera can be silent this way.
    expect(videoSourceStatus({ ...base, preview: { state: 'live' } })?.label).toBe('Receiving')
    expect(videoSourceStatus({ ...base, kind: 'screen', preview: silent })?.label).toBe('Receiving')
  })

  it('reports a stale camera, never a stale screen', () => {
    expect(videoSourceStatus({ ...base, preview: { state: 'live', frameAgeMs: 4200 } })).toEqual({
      label: 'Stale 4s',
      tone: 'warn',
      hint: 'No fresh frames. Choose it again to restart it.'
    })
    expect(
      videoSourceStatus({ ...base, kind: 'screen', preview: { state: 'live', frameAgeMs: 60000 } })
    ).toEqual({ label: 'Receiving', tone: 'good' })
  })

  it('says a camera stuck at a low frame rate instead of Receiving (issue #1066)', () => {
    const lowFrameRate = { fps: 14.68, expectedFps: 30 }
    const preview = { state: 'live' as const, frameAgeMs: 60 }
    expect(videoSourceStatus({ ...base, preview, name: 'C920', lowFrameRate })).toEqual({
      label: 'Low frame rate',
      tone: 'warn',
      hint: 'C920 is sending 15 of 30 fps. More light usually helps.'
    })
    // Sending nothing and stale frames are worse news, and keep their chips.
    expect(
      videoSourceStatus({ ...base, preview: { ...preview, noVideo: true }, lowFrameRate })?.label
    ).toBe('No video')
    expect(
      videoSourceStatus({ ...base, preview: { state: 'live', frameAgeMs: 4200 }, lowFrameRate })
        ?.label
    ).toBe('Stale 4s')
    expect(videoSourceStatus({ ...base, preview, lowFrameRate: null })?.label).toBe('Receiving')
    expect(videoSourceStatus({ ...base, kind: 'screen', preview, lowFrameRate })?.label).toBe(
      'Receiving'
    )
  })

  it('trusts a live preview over a lagging device list', () => {
    expect(videoSourceStatus({ ...base, device: 'missing', preview: { state: 'live' } })).toEqual({
      label: 'Receiving',
      tone: 'good'
    })
  })

  it('says Needs permission from either the preview or the device list, leaving the fix to the page alert', () => {
    expect(
      videoSourceStatus({ ...base, preview: { state: 'permission-needed', message: 'Grant it.' } })
    ).toEqual({ label: 'Needs permission', tone: 'warn' })
    expect(videoSourceStatus({ ...base, device: 'permission-required' })?.label).toBe(
      'Needs permission'
    )
  })

  it('says Not found when the device list lost the source, where the old chip said nothing', () => {
    expect(videoSourceStatus({ ...base, device: 'missing' })).toEqual({
      label: 'Not found',
      tone: 'warn',
      hint: "It isn't connected. Reconnect it, or choose another."
    })
    expect(videoSourceStatus({ ...base, kind: 'screen', device: 'missing' })).toEqual({
      label: 'Not found',
      tone: 'warn',
      hint: 'That screen or window is gone. Choose another.'
    })
    // A Windows monitor reads as it does on Studio.
    expect(
      videoSourceStatus({ ...base, kind: 'screen', device: 'missing', windowsScreen: true })
    ).toEqual({
      label: 'Not found',
      tone: 'warn',
      hint: "Your screen isn't connected. Reconnect it or choose another."
    })
    expect(videoSourceStatus({ ...base, device: 'unavailable' })?.label).toBe('Not found')
  })

  it("never reads the preview's idle state as Not found (found by eye, 2026-10-10)", () => {
    // The backend's idle screen status is `source-missing`, and the camera's is
    // `device-missing`: a connected display whose preview is not running.
    expect(
      videoSourceStatus({
        ...base,
        kind: 'screen',
        device: 'available',
        preview: { state: 'source-missing' }
      })
    ).toBeNull()
    expect(
      videoSourceStatus({ ...base, device: 'available', preview: { state: 'device-missing' } })
    ).toBeNull()
  })

  it('says who a Linux share dialog is waiting on (plan 0010)', () => {
    expect(
      videoSourceStatus({
        ...base,
        kind: 'screen',
        preview: { state: 'starting', message: SCREEN_SHARE_DIALOG_PENDING_MESSAGE }
      })
    ).toEqual({
      label: 'Waiting for you',
      tone: 'warn',
      hint: 'Choose a screen in the share dialog. It may be behind this window.'
    })
    expect(
      videoSourceStatus({
        ...base,
        preview: { state: 'starting', message: 'Starting screen capture.' }
      })
    ).toEqual({ label: 'Starting', tone: 'warn' })
  })

  it('says Starting, then Failed with a retry hint, never the raw backend message', () => {
    expect(videoSourceStatus({ ...base, preview: { state: 'starting' } })).toEqual({
      label: 'Starting',
      tone: 'warn'
    })
    expect(videoSourceStatus({ ...base, preview: { state: 'failed', message: 'Busy.' } })).toEqual({
      label: 'Failed',
      tone: 'error',
      hint: "Couldn't start it. Choose it again to retry."
    })
  })

  it('shows no chip before the preview reports', () => {
    expect(videoSourceStatus({ ...base, device: 'available' })).toBeNull()
  })
})

describe('microphoneStatus', () => {
  const base = { selected: true, switching: false, muted: false, sessionActive: false }

  it('says nothing for a working idle microphone: its meter moves', () => {
    expect(microphoneStatus({ ...base, device: 'available' })).toBeNull()
  })

  it('says Live during a session and Muted while muted', () => {
    expect(microphoneStatus({ ...base, sessionActive: true })).toEqual({
      label: 'Receiving',
      tone: 'good'
    })
    expect(microphoneStatus({ ...base, sessionActive: true, muted: true })).toEqual({
      label: 'Muted',
      tone: 'neutral'
    })
  })

  it('puts Switching, permission and a missing device ahead of mute', () => {
    expect(microphoneStatus({ ...base, muted: true, switching: true })?.label).toBe('Switching')
    expect(microphoneStatus({ ...base, muted: true, device: 'permission-required' })?.label).toBe(
      'Needs permission'
    )
    expect(microphoneStatus({ ...base, muted: true, device: 'missing' })?.label).toBe('Not found')
  })

  // Live show 2026-11-20: the takeover muted the host and nothing said so.
  it('says Muted for takeover, with when it ends, while a takeover holds the voice', () => {
    expect(
      microphoneStatus({
        ...base,
        sessionActive: true,
        takeover: takeoverMicrophoneStatus('stream')
      })
    ).toEqual({
      label: 'Muted for takeover',
      tone: 'neutral',
      hint: "Your audience can't hear you until the takeover ends. Guests in the room still can."
    })
    expect(
      microphoneStatus({ ...base, muted: true, takeover: takeoverMicrophoneStatus('microphone') })
    ).toEqual({
      label: 'Muted for takeover',
      tone: 'neutral',
      hint: 'Your microphone comes back on when the takeover ends.'
    })
    expect(
      microphoneStatus({ ...base, takeover: takeoverMicrophoneStatus('stream'), device: 'missing' })
        ?.label
    ).toBe('Not found')
    expect(microphoneStatus({ ...base, muted: true, takeover: null })?.label).toBe('Muted')
  })

  it('shows no chip with no microphone selected', () => {
    expect(microphoneStatus({ ...base, selected: false, muted: true })).toBeNull()
  })

  // Issue 1064: the bus reads digital silence from the session microphone.
  it('says Silent, never Receiving, while the backend reports the session microphone silent', () => {
    expect(microphoneStatus({ ...base, sessionActive: true, silent: true })).toEqual({
      label: 'Silent',
      tone: 'warn'
    })
    // The mute is the user's: it wins over the watchdog's word.
    expect(microphoneStatus({ ...base, sessionActive: true, silent: true, muted: true })).toEqual({
      label: 'Muted',
      tone: 'neutral'
    })
    expect(microphoneStatus({ ...base, sessionActive: true, silent: false })?.label).toBe(
      'Receiving'
    )
  })
})

describe('systemAudioStatus', () => {
  const off = {
    permissionRequired: false,
    checked: false,
    pending: null,
    issue: null,
    meter: false
  }

  it('shows no chip while off: the switch says it', () => {
    expect(systemAudioStatus(off, false)).toBeNull()
  })

  it('says On outside a session and Live once a session mixes it', () => {
    expect(systemAudioStatus({ ...off, checked: true }, false)).toEqual({
      label: 'On',
      tone: 'neutral'
    })
    expect(systemAudioStatus({ ...off, checked: true, meter: true }, true)).toEqual({
      label: 'Receiving',
      tone: 'good'
    })
  })

  it('names the pending direction, a pause by the echo guard and other stops', () => {
    expect(systemAudioStatus({ ...off, checked: true, pending: 'on' }, true)?.label).toBe(
      'Turning on…'
    )
    expect(systemAudioStatus({ ...off, pending: 'off' }, true)?.label).toBe('Turning off…')
    // The row's own issue alert says what happened, so the chip has no hint.
    expect(systemAudioStatus({ ...off, checked: true, issue: 'echo' }, true)).toEqual({
      label: 'Paused',
      tone: 'warn'
    })
    expect(systemAudioStatus({ ...off, checked: true, issue: 'lost' }, true)?.label).toBe('Stopped')
  })

  it('says Needs permission without Screen Recording, and points at the page alert', () => {
    expect(systemAudioStatus({ ...off, permissionRequired: true }, false)).toEqual({
      label: 'Needs permission',
      tone: 'warn',
      hint: 'Uses the Screen Recording permission. Turn it on above.'
    })
  })
})

describe('unknownDeviceWarnings', () => {
  const warnings = [
    'Camera permission has not been granted yet. Open Camera privacy settings if preview shows black frames.',
    'macOS Screen Recording permission is not granted for /x/videorc-backend. Grant Screen Recording permission to this capture helper, then quit and relaunch Videorc.',
    'AVFoundation did not return cameras. Camera permission may be missing.',
    'MediaFoundation camera discovery failed: busy'
  ]

  it('drops every permission warning: the curated alerts own those (C-8)', () => {
    expect(unknownDeviceWarnings(warnings)).toEqual([warnings[3]])
    expect(unknownDeviceWarnings([])).toEqual([])
  })
})

describe('missing choices', () => {
  it('explains the substitute while idle too', () => {
    const standIn = {
      kind: 'camera' as const,
      wantedName: 'iPhone',
      usingName: 'FaceTime HD Camera'
    }
    expect(standInLine(standIn)).toBe("iPhone isn't connected · using FaceTime HD Camera")
    expect(
      videoSourceStatus({ kind: 'camera', selected: true, switching: false, standIn })
    ).toMatchObject({ hint: standInLine(standIn) })
    expect(standInLine({ ...standIn, available: true })).toBe(
      'iPhone is back · using FaceTime HD Camera'
    )
    expect(standInLine({ kind: 'window', wantedName: 'Keynote' })).toBe("Keynote isn't open")
  })
})

it('names a disconnected camera immediately, before the inventory refresh', () => {
  expect(
    videoSourceStatus({
      kind: 'camera',
      selected: true,
      switching: false,
      device: 'available',
      preview: { state: 'disconnected', message: 'iPhone disconnected', frameAgeMs: 100 }
    })
  ).toEqual({ label: 'Disconnected', tone: 'warn', hint: 'iPhone disconnected' })
})
