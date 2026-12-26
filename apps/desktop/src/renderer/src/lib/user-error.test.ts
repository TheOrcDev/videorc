import { readFileSync } from 'node:fs'
import { join } from 'node:path'

import { beforeEach, describe, expect, it, vi } from 'vitest'

import { LINUX_KEYRING_SIGN_IN_REFUSAL } from '../../../shared/linux-keyring'

const toast = vi.hoisted(() => ({ error: vi.fn(), warning: vi.fn() }))
vi.mock('@/lib/toast', () => ({ toast }))

import { bannerActionContext } from './banners'
import { soundActionContext } from './sounds'
import { recentUserErrors, resetUserErrorLogForTests } from './user-error-log'
import {
  OFFLINE_REASON,
  OFFLINE_TOAST_ID,
  SECURE_STORAGE_REASON,
  UNKNOWN_REASON,
  UserFacingError,
  couldNotTitle,
  exportSpaceRefusal,
  offlineError,
  toastOffline,
  toastUserError,
  inlineUserError,
  userErrorMessage
} from './user-error'

// Plan 174 S2.4 (J2-7, J2-14): every failure says what failed and what to do.

const IMPORT = { action: 'import', object: 'the image' }

function backendError(code: string, message: string): Error {
  return Object.assign(new Error(message), { name: 'BackendRequestError', code })
}

describe('userErrorMessage', () => {
  it('says why Open the room was refused, never the generic next step', () => {
    // 2026-11-15: the session refusal read "Try again. If it keeps happening…".
    const room = { action: 'open the room' }
    expect(
      userErrorMessage(
        backendError(
          'cloud-room-session-active',
          'Stop the recording or the livestream, then open the room.'
        ),
        room
      )
    ).toMatchObject({
      kind: 'known',
      tone: 'warning',
      title: "Couldn't open the room",
      description: 'Stop the recording or the livestream, then open the room.'
    })
    expect(userErrorMessage(backendError('cloud-show-live', 'already live'), room)).toMatchObject({
      kind: 'known',
      tone: 'warning',
      description: 'A show is live through Videorc Cloud. End it first.'
    })
  })

  // Plan 243 C5: the web's and the backend's hand-off refusals carry their
  // cause; only a feed that never arrived is a failure, the rest are refusals.
  it('names why continuing on another device was refused (plan 243)', () => {
    const resume = { action: 'continue', object: 'here' }
    const cases: [string, string, 'warning' | 'error'][] = [
      [
        'cloud-handoff-update',
        'Update Videorc on the other computer first, or end the stream and go live again.',
        'warning'
      ],
      ['cloud-handoff-unsupported', "This show can't continue on another device.", 'warning'],
      [
        'cloud-source-not-ready',
        "Videorc Cloud didn't get this computer's video in time. Try again.",
        'error'
      ],
      ['cloud-not-on-air', 'Your show is live from another device now.', 'warning'],
      ['cloud-nothing-to-resume', "Your show isn't live anymore.", 'warning'],
      // R2 A-M6: Go Live on a computer that holds a show another device is on.
      [
        'cloud-show-live-elsewhere',
        'Your show is live on another device. Use Continue here, or end it first.',
        'warning'
      ]
    ]
    for (const [code, description, tone] of cases) {
      expect(userErrorMessage(backendError(code, 'raw web text'), resume)).toMatchObject({
        kind: 'known',
        tone,
        title: "Couldn't continue here",
        description
      })
    }
  })

  it('turns an unknown failure into "Couldn\'t {action} {object}" and the one next step', () => {
    const copy = userErrorMessage(new Error('EACCES: permission denied, open /x.png'), IMPORT)
    expect(copy).toEqual({
      kind: 'unknown',
      title: "Couldn't import the image",
      description: UNKNOWN_REASON,
      text: `Couldn't import the image. ${UNKNOWN_REASON}`,
      tone: 'error',
      raw: 'EACCES: permission denied, open /x.png'
    })
    expect(UNKNOWN_REASON).toBe(
      'Try again. If it keeps happening, export a support bundle from Health.'
    )
  })

  it("strips Electron's IPC wrapper from the raw text", () => {
    const copy = userErrorMessage(
      new Error(
        "Error invoking remote method 'comments-window:moderate': Error: Videorc's engine isn't connected."
      ),
      { action: 'remove', object: 'the message' }
    )
    expect(copy.raw).toBe("Videorc's engine isn't connected.")
    expect(copy.kind).toBe('offline')
    expect(copy.text).not.toContain('invoking remote method')
  })

  it('names the missing keyring when protected persistence refuses', () => {
    const copy = userErrorMessage(
      new Error(
        "Error invoking remote method 'system:pick-directory': Error: Protected desktop persistence is unavailable."
      ),
      { action: 'use', object: 'that folder' }
    )
    expect(copy).toMatchObject({
      kind: 'known',
      title: "Couldn't use that folder",
      description: SECURE_STORAGE_REASON,
      tone: 'error'
    })
  })

  it("shows main's Linux keyring sign-in refusal as is (plan 257 S18)", () => {
    const copy = userErrorMessage(
      new Error(
        `Error invoking remote method 'account:begin-sign-in': Error: ${LINUX_KEYRING_SIGN_IN_REFUSAL}`
      ),
      { action: 'sign in' }
    )
    expect(copy).toMatchObject({
      kind: 'known',
      title: "Couldn't sign in",
      description: LINUX_KEYRING_SIGN_IN_REFUSAL,
      tone: 'error'
    })
    expect(LINUX_KEYRING_SIGN_IN_REFUSAL).toContain(
      'Enable Secret Service in KWallet, GNOME Keyring, or KeePassXC'
    )
  })

  it("keeps an MP4 export's disk-space refusal, which names the sizes and the next step", () => {
    const EXPORT = { action: 'export', object: 'the MP4' }
    for (const refusal of [
      'Not enough disk space to finish the MP4 (needs 541 MB, 148 MB free). Your recording is safe as MKV; free some space and use Export MP4.',
      'Not enough disk space to finish the MP4 (needs 19.0 GB, 2.1 GB free). Your recording is safe as MKV; free some space and use Export MP4.'
    ]) {
      expect(userErrorMessage(backendError('remux-failed', refusal), EXPORT)).toMatchObject({
        kind: 'known',
        title: "Couldn't export the MP4",
        description: refusal,
        tone: 'error'
      })
      expect(exportSpaceRefusal(refusal)).toBe(refusal)
    }
    // Only that sentence: another one that starts the same way stays generic.
    const other = 'Not enough disk space to finish the MP4 at /home/me/take.mkv'
    expect(userErrorMessage(backendError('remux-failed', other), EXPORT).description).toBe(
      UNKNOWN_REASON
    )
    expect(exportSpaceRefusal(other)).toBeNull()
    expect(exportSpaceRefusal(undefined)).toBeNull()
  })

  it("matches the sentence the engine's export check writes", () => {
    const source = readFileSync(
      join(__dirname, '../../../../../../crates/videorc-backend/src/disk_space.rs'),
      'utf8'
    )
    const body = source.slice(source.indexOf('pub fn export_space_message('))
    const template = /format!\(\s*"([^"]+)"/.exec(body)?.[1]
    expect(template).toBeDefined()
    const sizes = ['541 MB', '148 MB']
    const sentence = (template ?? '').replace(/\{\}/g, () => sizes.shift() ?? '')
    expect(exportSpaceRefusal(sentence)).toBe(sentence)
  })

  it('says Videorc is reconnecting for every offline shape, as a warning', () => {
    for (const error of [
      offlineError(),
      new Error(OFFLINE_REASON),
      new Error("Videorc's engine isn't connected."),
      new Error("Videorc's engine connection closed."),
      new Error("Videorc's engine is shut down."),
      new Error("Couldn't connect to Videorc's engine."),
      new Error('The "clip.mark" request timed out before it was sent.'),
      new Error('Couldn\'t send the "clip.mark" request: InvalidStateError')
    ]) {
      const copy = userErrorMessage(error, { action: 'mark', object: 'the clip' })
      expect(copy).toMatchObject({
        kind: 'offline',
        title: "Couldn't mark the clip",
        description: OFFLINE_REASON,
        tone: 'warning'
      })
    }
    expect(userErrorMessage(offlineError())).toMatchObject({
      title: 'Videorc is reconnecting',
      description: 'Try again in a moment.'
    })
  })

  it('maps known backend codes to their own sentence', () => {
    expect(
      userErrorMessage(
        backendError('clean-cut-mutation-blocked', 'This recording cannot be deleted while…'),
        { action: 'delete', object: 'the recording' }
      )
    ).toMatchObject({
      kind: 'known',
      description: 'Clean cut is still working on this recording. Try again when it finishes.',
      tone: 'warning'
    })
    expect(
      userErrorMessage(backendError('session-rename-invalid', 'Titles must be 1-120 characters.'))
        .description
    ).toBe('A title needs 1 to 120 characters.')
    expect(
      userErrorMessage(
        backendError(
          'request-outcome-unknown',
          'The "screens.activate" request timed out; its outcome is unknown.'
        )
      ).description
    ).toContain("didn't hear back")
    expect(
      userErrorMessage(new Error('The "x" request lost the socket; its outcome is unknown.')).kind
    ).toBe('known')
  })

  // Plan 216 A3 (D5): a switch that adds a source gave up on its first frame.
  it('names the source that never sent video when a scene switch gives up', () => {
    const SWITCH = { action: 'switch', object: 'the scene' }
    expect(
      userErrorMessage(
        backendError(
          'layout-camera-not-ready',
          'Live preview layout switch blocked after camera (15s) exceeded its source-start/readiness budget: camera session never delivered a frame.'
        ),
        SWITCH
      )
    ).toMatchObject({
      kind: 'known',
      title: "Couldn't switch the scene",
      description: "Your camera isn't sending video. Check it in Sources, then try again.",
      tone: 'error'
    })
    expect(
      userErrorMessage(backendError('layout-screen-not-ready', 'screen never delivered'), SWITCH)
        .description
    ).toBe("Your screen isn't sending video. Check it in Sources, then try again.")
    // A layout whose source is set to None or Off is a refusal with a next
    // step, never "try again" (a Windows tester on 0.20.4 got the generic
    // copy 28 times in a row).
    expect(
      userErrorMessage(
        backendError(
          'layout-screen-not-selected',
          'Layout preset SideBySide needs a screen or window, but none is selected. Pick one, then switch.'
        ),
        SWITCH
      )
    ).toMatchObject({
      kind: 'known',
      title: "Couldn't switch the scene",
      description:
        'This scene needs a screen or window. Pick one in Sources, or choose a camera-only scene.',
      tone: 'warning'
    })
    expect(
      userErrorMessage(backendError('layout-camera-not-selected', 'needs a camera'), SWITCH)
    ).toMatchObject({
      description:
        'This scene needs a camera. Turn one on in Sources, or choose a scene without a camera.',
      tone: 'warning'
    })
    // W132: a recording that keeps the picture it started with refuses a
    // change of scene, and a takeover it can't draw.
    expect(
      userErrorMessage(backendError('scene-change-refused', 'fixed picture'), SWITCH)
    ).toMatchObject({
      kind: 'known',
      description: "Changing the scene isn't available on this recording. Stop and record again.",
      tone: 'warning'
    })
    expect(
      userErrorMessage(backendError('takeover-refused', 'fixed picture'), SWITCH)
    ).toMatchObject({
      description: "Takeovers aren't available on this recording. Stop and record again.",
      tone: 'warning'
    })
    // The route's own code stays generic: that is the toast the streamer got
    // on 0.18.0, which named no cause.
    expect(
      userErrorMessage(backendError('layout-preview-failed', 'camera budget exceeded'), SWITCH)
        .description
    ).toBe(UNKNOWN_REASON)
  })

  it('keeps a renderer-written reason, and an unmapped code stays generic', () => {
    expect(
      userErrorMessage(new UserFacingError('The selected output folder is unavailable.'), IMPORT)
    ).toMatchObject({
      kind: 'known',
      tone: 'error',
      description: 'The selected output folder is unavailable.'
    })
    // A refusal the renderer recognized keeps its sentence, as a warning (plan 186).
    expect(
      userErrorMessage(
        new UserFacingError('Hide this banner before you delete it.', 'warning'),
        IMPORT
      )
    ).toMatchObject({
      kind: 'known',
      tone: 'warning',
      description: 'Hide this banner before you delete it.'
    })
    expect(
      userErrorMessage(backendError('session-duplicate-failed', 'io error: disk full'), IMPORT)
        .description
    ).toBe(UNKNOWN_REASON)
  })

  it('calls a cancel a cancel, and names Videorc when it knows no action', () => {
    expect(userErrorMessage(Object.assign(new Error('x'), { name: 'AbortError' })).kind).toBe(
      'canceled'
    )
    expect(couldNotTitle(undefined)).toBe('Videorc hit a problem')
    expect(couldNotTitle({ action: 'sign out' })).toBe("Couldn't sign out")
    expect(userErrorMessage('a thrown string').raw).toBe('a thrown string')
  })
})

// Plan 216 A5: every shown error leaves a record for the support bundle.
describe('the support bundle ring', () => {
  beforeEach(() => resetUserErrorLogForTests())

  it('records a toast and an inline line with the raw text, never a cancel', () => {
    toastUserError(backendError('layout-camera-not-ready', 'camera never sent (0 frames)'), {
      action: 'switch',
      object: 'the scene'
    })
    inlineUserError(new Error('EACCES /Users/me/x.png'), { action: 'import', object: 'the image' })
    toastUserError(Object.assign(new Error('gone'), { name: 'AbortError' }), IMPORT)
    expect(recentUserErrors()).toMatchObject([
      {
        action: 'switch',
        object: 'the scene',
        code: 'layout-camera-not-ready',
        kind: 'known',
        title: "Couldn't switch the scene",
        raw: 'camera never sent (0 frames)'
      },
      { action: 'import', object: 'the image', kind: 'unknown', raw: 'EACCES /Users/me/x.png' }
    ])
  })
})

describe('toastUserError', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.spyOn(console, 'warn').mockImplementation(() => undefined)
  })

  it('toasts the copy by meaning and logs the raw text', () => {
    toastUserError(new Error('ENOSPC'), IMPORT, { id: 'import' })
    expect(toast.error).toHaveBeenCalledWith("Couldn't import the image", {
      id: 'import',
      description: UNKNOWN_REASON
    })
    expect(console.warn).toHaveBeenCalledWith("[user-error] Couldn't import the image:", 'ENOSPC')
    toastOffline({ action: 'check', object: 'the microphone' })
    expect(toast.warning).toHaveBeenCalledWith("Couldn't check the microphone", {
      id: OFFLINE_TOAST_ID,
      description: OFFLINE_REASON
    })
  })

  it('stays quiet for a cancel', () => {
    toastUserError(Object.assign(new Error('x'), { name: 'AbortError' }), IMPORT)
    expect(toast.error).not.toHaveBeenCalled()
    expect(toast.warning).not.toHaveBeenCalled()
  })
})

describe('inlineUserError', () => {
  beforeEach(() => {
    vi.spyOn(console, 'warn').mockImplementation(() => undefined)
  })

  it('returns the one line and never the raw path', () => {
    const raw = 'EACCES: permission denied, open /Users/streamer/Sidekick'
    const text = inlineUserError(new Error(raw), IMPORT, 'buddy-look')
    expect(text).toBe(`Couldn't import the image. ${UNKNOWN_REASON}`)
    expect(text).not.toContain('/Users/streamer')
    expect(console.warn).toHaveBeenCalledWith("[buddy-look] Couldn't import the image:", raw)
  })
})

// Plan 195 S4: a slow Record start or a long poster holds the liveControl
// lane, and a command that waits past its queue age is dropped. A live
// control the streamer pressed names itself; only a caller that passes no
// action gets "Videorc hit a problem", so background reads never toast.
describe('a live control a busy lane dropped (plan 195 S4)', () => {
  const BUSY = "Videorc was busy and didn't do it. Try again in a moment."
  const BUSY_CODES = ['command-expired-before-dispatch', 'command-lane-full', 'command-not-applied']
  const busy = (code = 'command-expired-before-dispatch'): Error =>
    backendError(code, 'The command expired while awaiting its reconciliation fence.')

  beforeEach(() => {
    vi.clearAllMocks()
    vi.spyOn(console, 'warn').mockImplementation(() => undefined)
  })

  it.each([
    [bannerActionContext('show'), "Couldn't show the banner"],
    [bannerActionContext('hide'), "Couldn't hide the banner"],
    [bannerActionContext('hideAll'), "Couldn't hide the banners"],
    [soundActionContext('play'), "Couldn't play the sound"],
    [soundActionContext('press'), "Couldn't play the sound"],
    [soundActionContext('stop'), "Couldn't stop the sound"],
    [soundActionContext('stopAll'), "Couldn't stop the sounds"],
    [{ action: 'start', object: 'live captions' }, "Couldn't start live captions"],
    [{ action: 'show', object: 'the takeover' }, "Couldn't show the takeover"],
    [{ action: 'take off', object: 'the takeover' }, "Couldn't take off the takeover"],
    [{ action: 'restart', object: 'capture' }, "Couldn't restart capture"],
    [{ action: 'show', object: 'the message on stream' }, "Couldn't show the message on stream"]
  ])('names %j: "%s"', (context, title) => {
    for (const code of BUSY_CODES) {
      expect(userErrorMessage(busy(code), context)).toMatchObject({
        kind: 'known',
        title,
        description: BUSY,
        text: `${title}. ${BUSY}`,
        tone: 'warning'
      })
    }
    toastUserError(busy(), context, { id: 'live-control' })
    expect(toast.warning).toHaveBeenCalledWith(title, { id: 'live-control', description: BUSY })
    expect(toast.error).not.toHaveBeenCalled()
  })

  it('says "Videorc hit a problem" only when the caller names no action', () => {
    expect(userErrorMessage(busy())).toMatchObject({
      title: 'Videorc hit a problem',
      description: BUSY,
      tone: 'warning'
    })
  })
})
