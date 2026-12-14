import { withGlobalShortcut } from './global-shortcut-bindings'
import { GLOBAL_SHORTCUT_ACTIONS } from './global-shortcuts'
import { readFileSync } from 'node:fs'

import { describe, expect, expectTypeOf, it } from 'vitest'

import type { BackendConnection, VideorcApi } from './backend'
import {
  COMMENT_HIGHLIGHT_ANCHORS,
  DEFAULT_COMMENT_HIGHLIGHT_ANCHOR,
  normalizeCommentHighlightAnchor
} from './backend'
import { CHAT_AVATAR_MAX_BYTES } from './chat-avatar-bytes'
import { CommentsCommandBroker } from '../main/comments-command-broker'
import { roleCanInvokeChannel } from './renderer-security-policy'
import {
  MAX_NOTES_TEXT_LENGTH,
  boundedPassthroughElectronEventChannels,
  boundedPassthroughElectronInvokeChannels,
  electronEventRuntimeClassificationComplete,
  electronEventChannels,
  electronInvokeRuntimeClassificationComplete,
  electronInvokeApiMethods,
  isElectronInvokeChannel,
  runtimeValidatedElectronEventChannels,
  runtimeValidatedElectronInvokeChannels,
  validateElectronEventPayload,
  validateElectronInvokeArgs,
  validateElectronInvokeResult,
  type ElectronEventChannelInvariant,
  type ElectronInvokeArgs,
  type ElectronInvokeMappingInvariant,
  type ElectronInvokeResult
} from './electron-ipc-contract'
import { SCREEN_IMAGE_BATCH_MAX } from './screen-image-files'

describe('Electron IPC contract', () => {
  it('maps every renderer-facing invoke channel to a real async API method', () => {
    expectTypeOf<ElectronInvokeMappingInvariant>().toEqualTypeOf<true>()
    // 127: plan 164 S-A3 adds the Buddy avatar store pair (import, remove).
    // 128: plan 164 S-C2 adds the Buddy image bytes read for the overlay raster.
    // 129: plan 168 S-A2 adds buddy-pets:read (pet pack files for the preview).
    // 130: plan 168 S-A3 adds buddy-pets:import-folder (Import pack…).
    // 131: plan 168 S-F5 adds buddy-pets:read-creation (the creator's sheets).
    // 124: plan 155 adds chat-gifs:cache and the GIF mode relay (push, get).
    // 121: plan 152 adds marker request/reply and capture context get/push.
    // 117: plan 151 added chat:open-link.
    // 125: plan 156 added the Activity auto-show switch channel (116: plan
    // 140 S6 part B added the Buddy command answer pair; part A
    // the chat removal relay pair; S5 the Stream
    // Manager's reconnect-scopes channel; plan 119 the in-app player's
    // media:grant-session; plan 095 the highlight card's avatars:read; plan 071
    // the Stream Manager Show who followed channel; plan 068 the mark-clip
    // relay pair; plan 062 the shortcut recorder arm; plan 055 the dashboard
    // push and get; plan 050 retired glass:wallpaper:get).
    // 130: plan 169 D10 retired buddy-assets:import-image (no per-state uploads).
    // 133: plan 174 S3.14a adds comments-window:open-buddy-tab (the Buddy
    // pane's behaviour chips open Buddy → Chat in the main window).
    // 132: plan 174 S3.1 adds app:exit (the renderer's answer to a quit or
    // close asked while on air).
    // 131: plan 174 S3.18 adds resource:reveal-support-bundle (Show in Finder).
    // 134: plan 186 adds banners:pick-image (Assets → Banners → Import image…).
    // 138: plan 186 S7 adds the Stream Manager's banner list (get, push) and
    // its show or hide relay pair.
    // 141: plan 189 adds sounds:pick-files and the starter list and files.
    // 145: plan 189 S9 adds the Stream Manager's soundboard (get, push) and
    // its pad relay pair.
    // 148: plan 203 S2 adds the in-place screen request, the grant re-check
    // and Reopen Videorc (system:request-screen-access,
    // system:recheck-permission-grants, app:relaunch-for-permission).
    // 149: plan 203 S5 adds app:workspace-shown (the launch Preview waits
    // for first-run setup).
    // 150: plan 209 S7 adds agents:bridge (the agent bridge's path for
    // Settings → Remote → Agents, and the Linux copy on Connect).
    // 152: plan 209 S20 adds the Stream Manager's `/buddy` relay pair.
    // 153: plan 209 S22 adds agents:add-to-app ("Add to …" in Connect).
    // 155: plan 210 S9 adds foreground window watch and self bundle ids.
    // 156: plan 210 S5 adds app icons for New scene… (S4 fills main's side).
    // 157: plan 213 J1 adds comments-window:open-destination ("Use Sign in"
    // opens the destination in the main window).
    // 158: plan 215 C1 adds comments-window:set-hidden-from-stream (the
    // Stream Manager's Hide from stream switch).
    // 159: plan 214 E adds virtual-camera:action (Videorc Camera's System
    // Settings, removal and setup).
    // 160: plan 215 A3 adds comments-window:sign-in-videorc ("Sign in to
    // Videorc" on a chat row; the main window starts the sign-in).
    // 163: plan 223 adds watchdog:notify (the system notification),
    // watchdog:idle (the idle time for still-there) and
    // comments-window:watchdog-fix (a fix pressed in the Stream Manager's
    // alert card, relayed to the Studio).
    // 165: plan 225 C2 adds comments-window:community and its result push
    // (the person card's calls, relayed to the Studio).
    // 167: plan 225 D12 adds the Community Export… folder and Import… file
    // pickers (capabilities, never paths).
    // 169: plan 224 C-G4 adds the talk-show display sources and the media
    // grant (talk-show:display-sources, talk-show:media-grant).
    // 176: plan 226 S4 adds the Stream Manager's chat commands (get, push),
    // its `!go` relay pair, the failed replies (get, push) and ⋯ Chat commands….
    // The merged API includes community, Stream Manager screen actions and HTML banners.
    // 180: plan 234 adds resource:reveal-cloud-download (the Library's Show
    // in Finder for a downloaded cloud recording, by its job id).
    // 182: plan 244 (#704) adds screens:authorize-dropped-images (images
    // dropped on Takeovers) and screens:release-images (a stopped batch hands
    // back its unused capabilities), and makes the takeover picker multi-select.
    // 184: plan 249 S7a adds the bounded main-only PCM transport and resource inspection.
    // 193: plan 249 S13a adds the main-only camera-role frame fixture and its inspection.
    // S13b adds the main-only processed camera, its inspection and fixture events;
    // S8 adds main-only system PCM and its observed resource inspection.
    // 198: plan 249 S23 adds the main-only room program camera (available,
    // open, frame, close and inspection).
    // 202: plan 250 S8 adds the Stream Manager's bell: the notification list
    // (get, push), the pop-up offered to the Stream Manager, and the relay of
    // what is pressed there (comments-window:notification-act).
    // 204: plan 260 S1.4 (plan 220 S1.4a) adds ui-settings:get and ui-settings:set
    // (the UI settings store for the windows without a backend socket).
    expect(Object.keys(electronInvokeApiMethods)).toHaveLength(204)
    expect(new Set(Object.values(electronInvokeApiMethods)).size).toBe(204)
    expectTypeOf<ElectronInvokeArgs<'resource:trash-session-deletion'>>().toEqualTypeOf<
      Parameters<VideorcApi['trashSessionDeletion']>
    >()
    expectTypeOf<
      ElectronInvokeResult<'backend:get-connection'>
    >().toEqualTypeOf<BackendConnection | null>()
  })

  it('keeps the preload invoke and event surface exactly aligned with the maps', () => {
    expectTypeOf<ElectronEventChannelInvariant>().toEqualTypeOf<true>()
    const preload = readFileSync(new URL('../preload/index.ts', import.meta.url), 'utf8')
    const invoked = [...preload.matchAll(/\binvoke\(\s*'([^']+)'/g)].map((match) => match[1]).sort()
    const subscribed = [...preload.matchAll(/\bsubscribe\('([^']+)'/g)]
      .map((match) => match[1])
      .sort()

    expect(invoked).toEqual(Object.keys(electronInvokeApiMethods).sort())
    expect(subscribed).toEqual([...electronEventChannels].sort())
    expect([...runtimeValidatedElectronInvokeChannels].sort()).toEqual(
      Object.keys(electronInvokeApiMethods).sort()
    )
    expect([...runtimeValidatedElectronEventChannels].sort()).toEqual(
      [...electronEventChannels].sort()
    )
    expect(electronInvokeRuntimeClassificationComplete).toEqual({})
    expect(electronEventRuntimeClassificationComplete).toEqual({})
    expect(boundedPassthroughElectronInvokeChannels.length).toBeGreaterThan(0)
    expect(boundedPassthroughElectronEventChannels.length).toBeGreaterThan(0)
  })

  it('refuses undeclared channels before dispatch', () => {
    expect(isElectronInvokeChannel('system:open-path')).toBe(false)
    expect(isElectronInvokeChannel('resource:open-session')).toBe(true)
    expect(isElectronInvokeChannel('shell:exec')).toBe(false)
    expect(isElectronInvokeChannel('toString')).toBe(false)
    expect(() => validateElectronInvokeArgs('shell:exec', ['calc.exe'])).toThrow(
      'Electron IPC channel is not declared'
    )
  })

  it('takes only a known app and an agent token for Add to … (plan 209 S22)', () => {
    const token = `vrc_agent_${'ab12'.repeat(16)}`
    expect(validateElectronInvokeArgs('agents:add-to-app', ['codex', token])).toEqual([
      'codex',
      token
    ])
    // Other has no config file, and nothing but a token's shape crosses.
    expect(() => validateElectronInvokeArgs('agents:add-to-app', ['other', token])).toThrow()
    expect(() =>
      validateElectronInvokeArgs('agents:add-to-app', ['cursor', 'vrc_agent_short'])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('agents:add-to-app', ['cursor', token, '/tmp/evil'])
    ).toThrow()
    expect(
      validateElectronInvokeResult('agents:add-to-app', { added: true, message: 'Added.' })
    ).toEqual({ added: true, message: 'Added.' })
    expect(() =>
      validateElectronInvokeResult('agents:add-to-app', { added: true, message: 'x', path: '/' })
    ).toThrow()
  })

  it('takes one named Videorc Camera action and answers ok with an optional sentence (plan 214 E)', () => {
    for (const action of ['open-approval-settings', 'remove', 'set-up', 'load-module']) {
      expect(validateElectronInvokeArgs('virtual-camera:action', [action])).toEqual([action])
    }
    expect(() => validateElectronInvokeArgs('virtual-camera:action', ['install'])).toThrow()
    expect(() => validateElectronInvokeArgs('virtual-camera:action', [])).toThrow()
    expect(() =>
      validateElectronInvokeArgs('virtual-camera:action', ['remove', '/Applications'])
    ).toThrow()
    expect(validateElectronInvokeResult('virtual-camera:action', { ok: true })).toEqual({
      ok: true
    })
    expect(
      validateElectronInvokeResult('virtual-camera:action', {
        ok: false,
        message: 'Not available on this computer.'
      })
    ).toEqual({ ok: false, message: 'Not available on this computer.' })
    expect(() =>
      validateElectronInvokeResult('virtual-camera:action', { ok: true, message: '' })
    ).toThrow()
    expect(() =>
      validateElectronInvokeResult('virtual-camera:action', { ok: true, path: '/tmp' })
    ).toThrow()
  })

  it('validates account authorization URLs and callback identifiers', () => {
    expect(validateElectronInvokeArgs('account:refresh', [])).toEqual([])
    expect(
      validateElectronInvokeResult('account:refresh', {
        outcome: 'refreshed',
        snapshot: {
          status: 'signed-in',
          username: 'orc',
          avatarUrl: 'https://example.com/avatar.png'
        }
      })
    ).toEqual({
      outcome: 'refreshed',
      snapshot: {
        status: 'signed-in',
        username: 'orc',
        avatarUrl: 'https://example.com/avatar.png'
      }
    })
    expect(validateElectronInvokeResult('account:refresh', { outcome: 'deferred' })).toEqual({
      outcome: 'deferred'
    })
    expect(() =>
      validateElectronInvokeResult('account:refresh', {
        outcome: 'refreshed',
        snapshot: { status: 'signed-in', adminToken: 'must-not-cross-ipc' }
      })
    ).toThrow('account:refresh.result')
    // A bare snapshot (the pre-073 wire shape) and a deferral carrying data
    // are both rejected rather than guessed at.
    expect(() =>
      validateElectronInvokeResult('account:refresh', { status: 'signed-in', username: 'orc' })
    ).toThrow('account:refresh.result')
    expect(() =>
      validateElectronInvokeResult('account:refresh', {
        outcome: 'deferred',
        snapshot: { status: 'signed-out' }
      })
    ).toThrow('account:refresh.result')
    expect(
      validateElectronInvokeArgs('account:begin-sign-in', [
        'https://www.videorc.com/desktop/authorize/v2?state=abc'
      ])
    ).toHaveLength(1)
    expect(() =>
      validateElectronInvokeArgs('account:begin-sign-in', ['javascript:alert(1)'])
    ).toThrow('allowed URL')
    expect(() =>
      validateElectronInvokeArgs('account:begin-sign-in', ['https://www.videorc.com/account'])
    ).toThrow('desktop authorization URL')
    expect(() =>
      validateElectronInvokeArgs('account:begin-sign-in', [
        'https://www.videorc.com/desktop/authorize'
      ])
    ).toThrow('desktop authorization URL')
    expect(() =>
      validateElectronInvokeArgs('account:begin-sign-in', [
        'https://attacker.example/desktop/authorize/v2'
      ])
    ).toThrow('desktop authorization URL')
    expect(() =>
      validateElectronInvokeArgs('account:begin-sign-in', [
        'https://user:password@www.videorc.com/desktop/authorize/v2'
      ])
    ).toThrow('allowed URL')
    expect(() => validateElectronInvokeArgs('account:callback-ack', [''])).toThrow(
      'at least 1 characters'
    )
  })

  it('opens only http and https chat links, without credentials (plan 151)', () => {
    expect(validateElectronInvokeArgs('chat:open-link', ['https://videorc.com/download'])).toEqual([
      'https://videorc.com/download'
    ])
    expect(validateElectronInvokeArgs('chat:open-link', ['http://example.com'])).toEqual([
      'http://example.com'
    ])
    for (const url of [
      'javascript:alert(1)',
      'file:///etc/passwd',
      'https://user:pass@videorc.com',
      `https://videorc.com/${'a'.repeat(3000)}`,
      42
    ]) {
      expect(() => validateElectronInvokeArgs('chat:open-link', [url])).toThrow()
    }
    expect(() => validateElectronInvokeArgs('chat:open-link', [])).toThrow()
  })

  it('caches only https GIF assets from allowlisted hosts, unmodified (plan 155)', () => {
    const url = 'https://media2.giphy.com/media/aUovxH8Vf9qDu/giphy.gif?cid=x'
    expect(validateElectronInvokeArgs('chat-gifs:cache', [url])).toEqual([url])
    for (const refused of [
      'http://media2.giphy.com/media/a/giphy.gif',
      'https://cdn.7tv.app/emote/x/2x.webp',
      'https://giphy.com.evil.example/a.gif',
      'https://user:pass@i.giphy.com/a.gif',
      `https://i.giphy.com/${'a'.repeat(3000)}`,
      42
    ]) {
      expect(() => validateElectronInvokeArgs('chat-gifs:cache', [refused])).toThrow()
    }
    expect(() => validateElectronInvokeArgs('chat-gifs:cache', [])).toThrow()
    // The result is null or the backend's chat image route, never a remote URL.
    expect(validateElectronInvokeResult('chat-gifs:cache', null)).toBeNull()
    const local = `http://127.0.0.1:4321/chat-images/${'0'.repeat(32)}.gif?key=${'a'.repeat(32)}`
    expect(validateElectronInvokeResult('chat-gifs:cache', local)).toBe(local)
    expect(() => validateElectronInvokeResult('chat-gifs:cache', url)).toThrow()
    expect(() =>
      validateElectronInvokeResult('chat-gifs:cache', 'videorc-asset://avatar/../x.gif')
    ).toThrow()
    expect(() =>
      validateElectronInvokeResult(
        'chat-gifs:cache',
        `http://127.0.0.1:4321/chat-images/../x.gif?key=${'a'.repeat(32)}`
      )
    ).toThrow()
  })

  it('relays the GIF display mode as one of three words (plan 155, D6)', () => {
    for (const mode of ['animated', 'still', 'off']) {
      expect(validateElectronInvokeArgs('chat-gifs:push-mode', [mode])).toEqual([mode])
      expect(validateElectronInvokeResult('chat-gifs:get-mode', mode)).toBe(mode)
      expect(validateElectronEventPayload('chat-gifs:mode', mode)).toBe(mode)
    }
    expect(() => validateElectronInvokeArgs('chat-gifs:push-mode', ['paused'])).toThrow()
    expect(() => validateElectronInvokeArgs('chat-gifs:push-mode', [true])).toThrow()
    expect(() => validateElectronInvokeResult('chat-gifs:get-mode', null)).toThrow()
    expect(() => validateElectronEventPayload('chat-gifs:mode', { mode: 'off' })).toThrow()
    expect(validateElectronInvokeArgs('chat-gifs:get-mode', [])).toEqual([])
  })

  it('exactly validates provider OAuth callback queue results', () => {
    const callback = {
      id: 'A'.repeat(43),
      url: 'videorc://oauth/callback?state=provider-state&code=opaque',
      state: 'provider-state',
      receivedAtMs: 123
    }

    expect(validateElectronInvokeResult('oauth:callbacks-list', [callback])).toEqual([callback])
    expect(validateElectronInvokeResult('oauth:callback-ack', true)).toBe(true)
    expect(validateElectronInvokeResult('oauth:callback-ack', false)).toBe(false)
    expect(() => validateElectronInvokeResult('oauth:callback-ack', 'yes')).toThrow(
      'oauth:callback-ack.result'
    )

    for (const malformed of [
      { ...callback, id: 'too-short' },
      { ...callback, state: 'different-state' },
      { ...callback, url: 'https://attacker.example/callback?state=provider-state&code=opaque' },
      { ...callback, receivedAtMs: -1 },
      { ...callback, unexpected: true }
    ]) {
      expect(() => validateElectronInvokeResult('oauth:callbacks-list', [malformed])).toThrow()
    }
    expect(() =>
      validateElectronInvokeResult(
        'oauth:callbacks-list',
        Array.from({ length: 33 }, () => callback)
      )
    ).toThrow('at most 32 items')
  })

  it('rejects non-finite native preview geometry and unbounded file batches', () => {
    const bounds = {
      screenX: 0,
      screenY: 0,
      width: 1280,
      height: 720,
      scaleFactor: 2,
      orderAboveWindowId: 42,
      elevated: false
    }
    expect(validateElectronInvokeArgs('preview-surface:create', [bounds, 3])).toEqual([bounds, 3])
    expect(() =>
      validateElectronInvokeArgs('preview-surface:create', [{ ...bounds, width: Number.NaN }, 3])
    ).toThrow('finite number')
    expect(() =>
      validateElectronInvokeArgs('preview-surface:create', [
        { ...bounds, orderAboveWindowHandle: '0x0000000000000001' },
        3
      ])
    ).toThrow('orderAboveWindowHandle')
    expect(() =>
      validateElectronInvokeArgs('resource:trash-session-deletion', ['x'.repeat(1025)])
    ).toThrow('at most 1024')
  })

  it('carries dropped takeover images as a bounded list of paths', () => {
    expectTypeOf<ElectronInvokeArgs<'screens:authorize-dropped-images'>>().toEqualTypeOf<
      [paths: string[]]
    >()
    const paths = ['/Users/me/a.png', '/Users/me/b.webp']
    expect(validateElectronInvokeArgs('screens:authorize-dropped-images', [paths])).toEqual([paths])
    expect(() => validateElectronInvokeArgs('screens:authorize-dropped-images', [['']])).toThrow()
    expect(() =>
      validateElectronInvokeArgs('screens:authorize-dropped-images', [
        Array.from({ length: SCREEN_IMAGE_BATCH_MAX + 1 }, (_, index) => `/tmp/${index}.png`)
      ])
    ).toThrow(`at most ${SCREEN_IMAGE_BATCH_MAX} items`)
  })

  it('hands back a stopped batch as a bounded list of capability ids', () => {
    expectTypeOf<ElectronInvokeArgs<'screens:release-images'>>().toEqualTypeOf<
      [capabilityIds: string[]]
    >()
    const ids = ['resource:a', 'resource:b']
    expect(validateElectronInvokeArgs('screens:release-images', [ids])).toEqual([ids])
    expect(() => validateElectronInvokeArgs('screens:release-images', [['']])).toThrow()
    expect(() =>
      validateElectronInvokeArgs('screens:release-images', [
        Array.from({ length: SCREEN_IMAGE_BATCH_MAX + 1 }, (_, index) => `resource:${index}`)
      ])
    ).toThrow(`at most ${SCREEN_IMAGE_BATCH_MAX} items`)
  })

  it('validates the docked-preview slot report at runtime, including the slot enum', () => {
    const report = {
      epoch: 3,
      slot: 'scene',
      x: 240,
      y: 96,
      width: 800,
      height: 450,
      visibleFraction: 1,
      mounted: true
    }
    // The slot must SURVIVE the boundary: a TypeScript-only field would be
    // dropped by a structural passthrough and the Scene canvas would never
    // become the live surface.
    expect(validateElectronInvokeArgs('preview-window:report-dock-slot', [report])).toEqual([
      report
    ])
    expect(
      validateElectronInvokeArgs('preview-window:report-dock-slot', [{ ...report, slot: 'studio' }])
    ).toEqual([{ ...report, slot: 'studio' }])
    expect(() =>
      validateElectronInvokeArgs('preview-window:report-dock-slot', [
        { ...report, slot: 'inspector' }
      ])
    ).toThrow('one of studio, scene')
    expect(() =>
      validateElectronInvokeArgs('preview-window:report-dock-slot', [
        { ...report, slot: undefined }
      ])
    ).toThrow('one of studio, scene')
    expect(() =>
      validateElectronInvokeArgs('preview-window:report-dock-slot', [{ ...report, x: Number.NaN }])
    ).toThrow('finite number')
    expect(() =>
      validateElectronInvokeArgs('preview-window:report-dock-slot', [
        { ...report, visibleFraction: 1.5 }
      ])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('preview-window:report-dock-slot', [{ ...report, screenX: 12 }])
    ).toThrow('screenX')
  })

  it('accepts only the four highlight corners over IPC and normalises everything else', () => {
    for (const anchor of COMMENT_HIGHLIGHT_ANCHORS) {
      expect(validateElectronInvokeArgs('comments-window:set-highlight-anchor', [anchor])).toEqual([
        anchor
      ])
      expect(normalizeCommentHighlightAnchor(anchor)).toBe(anchor)
    }
    // The old top/bottom vocabulary and free-form values never reach main.
    for (const forged of ['top', 'bottom', 'center', '', 7, null]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:set-highlight-anchor', [forged])
      ).toThrow()
    }
    expect(() => validateElectronInvokeArgs('comments-window:set-highlight-anchor', [])).toThrow()
    // A prefs file written before the setting existed has no value at all.
    expect(DEFAULT_COMMENT_HIGHLIGHT_ANCHOR).toBe('bottom-left')
    for (const stale of [undefined, null, 'top', 'TOP-LEFT', 3, {}]) {
      expect(normalizeCommentHighlightAnchor(stale)).toBe(DEFAULT_COMMENT_HIGHLIGHT_ANCHOR)
    }
  })

  it('accepts only a boolean for the Activity auto-show switch (plan 156)', () => {
    for (const on of [true, false]) {
      expect(validateElectronInvokeArgs('comments-window:set-auto-show-activity', [on])).toEqual([
        on
      ])
    }
    for (const forged of ['yes', 'true', 1, 0, null, {}]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:set-auto-show-activity', [forged])
      ).toThrow()
    }
    expect(() => validateElectronInvokeArgs('comments-window:set-auto-show-activity', [])).toThrow()
  })

  it('lets the Stream Manager Screen key name two display ids and nothing else (plan 230)', () => {
    const request = { presentingScreen: '1', monitorScreen: '2' }
    expect(validateElectronInvokeArgs('comments-window:swap-screen', [request])).toEqual([request])
    for (const forged of [
      null,
      'screen',
      {},
      { presentingScreen: '1' },
      { presentingScreen: '', monitorScreen: '2' },
      { presentingScreen: '1', monitorScreen: 2 },
      { presentingScreen: 'x'.repeat(33), monitorScreen: '2' },
      { presentingScreen: '1', monitorScreen: '2', frame: { x: 0 } }
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:swap-screen', [forged])).toThrow()
    }
  })

  it('lets the hold of the same key carry nothing (plan 230)', () => {
    expect(validateElectronInvokeArgs('comments-window:front-or-close', [])).toEqual([])
    for (const forged of [[null], [{}], ['close']]) {
      expect(() => validateElectronInvokeArgs('comments-window:front-or-close', forged)).toThrow()
    }
  })

  it('lets the Stream Manager name a platform to reconnect, never the scopes (plan 140)', () => {
    for (const platform of ['twitch', 'kick']) {
      const command = { requestId: 'reconnect-1', platform }
      expect(validateElectronInvokeArgs('comments-window:reconnect-scopes', [command])).toEqual([
        command
      ])
    }
    // YouTube never needs it and X authorizes elsewhere; free-form values,
    // a missing request id, and a smuggled scope list never reach main.
    for (const forged of [
      { requestId: 'r', platform: 'youtube' },
      { requestId: 'r', platform: 'x' },
      { requestId: 'r', platform: 'Twitch' },
      { requestId: 'r', platform: '' },
      { requestId: '', platform: 'twitch' },
      { platform: 'twitch' },
      { requestId: 'r', platform: 'twitch', optionalScopes: ['moderator:manage:banned_users'] },
      'twitch',
      null
    ]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:reconnect-scopes', [forged])
      ).toThrow()
    }
    expect(() => validateElectronInvokeArgs('comments-window:reconnect-scopes', [])).toThrow()
    expect(validateElectronInvokeResult('comments-window:reconnect-scopes', true)).toBe(true)
    expect(() =>
      validateElectronInvokeResult('comments-window:reconnect-scopes', 'opened')
    ).toThrow()
  })

  it('lets the Stream Manager name one destination to open, nothing else (plan 213 J1)', () => {
    const command = { requestId: 'open-1', targetId: 'x-manual' }
    expect(validateElectronInvokeArgs('comments-window:open-destination', [command])).toEqual([
      command
    ])
    for (const forged of [
      { requestId: 'r', targetId: '' },
      { requestId: 'r', targetId: 'x'.repeat(129) },
      { requestId: '', targetId: 'x-manual' },
      { targetId: 'x-manual' },
      { requestId: 'r', targetId: 'x-manual', authMode: 'oauth' },
      'x-manual',
      null
    ]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:open-destination', [forged])
      ).toThrow()
    }
    expect(validateElectronInvokeResult('comments-window:open-destination', true)).toBe(true)
    expect(validateElectronEventPayload('livestream:open-destination', { targetId: 'x' })).toEqual({
      targetId: 'x'
    })
    expect(() =>
      validateElectronEventPayload('livestream:open-destination', { targetId: 'x', view: 'setup' })
    ).toThrow()
  })

  it('lets the Stream Manager ask for the Videorc sign-in with nothing but its request id (plan 215 A3)', () => {
    const command = { requestId: 'sign-in-1' }
    expect(validateElectronInvokeArgs('comments-window:sign-in-videorc', [command])).toEqual([
      command
    ])
    for (const forged of [
      { requestId: '' },
      { requestId: 'r', authorizeUrl: 'https://evil.example/authorize' },
      { requestId: 'r', targetId: 'x' },
      {},
      'sign-in',
      null
    ]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:sign-in-videorc', [forged])
      ).toThrow()
    }
    expect(validateElectronInvokeResult('comments-window:sign-in-videorc', true)).toBe(true)
    expect(() =>
      validateElectronInvokeResult('comments-window:sign-in-videorc', 'started')
    ).toThrow()
    // The ask to the main window carries nothing: the shell owns the sign-in.
    expect(validateElectronEventPayload('account:sign-in-request', undefined)).toBeUndefined()
    expect(() =>
      validateElectronEventPayload('account:sign-in-request', { authorizeUrl: 'https://x.y' })
    ).toThrow()
  })

  it('relays one manual removal or one card answer, never a source (plan 140, S6)', () => {
    const operationId = '6f1c2e9a-3b7d-4c51-9e2f-0a1b2c3d4e5f'
    const remove = {
      requestId: 'r-1',
      sessionId: 'session-1',
      action: 'remove',
      operationId,
      messageId: 'session-1:twitch:default:m-1'
    }
    const confirm = { requestId: 'r-2', sessionId: 'session-1', action: 'confirm', operationId }
    const cancel = { requestId: 'r-3', sessionId: 'session-1', action: 'cancel', operationId }
    for (const command of [remove, confirm, cancel]) {
      expect(validateElectronInvokeArgs('comments-window:moderation', [command])).toEqual([command])
      expect(validateElectronEventPayload('comments-window:moderation-request', command)).toEqual(
        command
      )
    }
    // The window never picks the source, a countdown, a reason, or a bulk
    // target, and the id must be a UUID the backend can bind.
    for (const forged of [
      { ...remove, source: 'orcle-voice' },
      { ...remove, confirmMode: 'countdown' },
      { ...remove, reason: 'toxic' },
      { ...remove, messageId: '' },
      { ...remove, operationId: 'not-a-uuid' },
      { ...remove, action: 'ban' },
      { ...confirm, messageId: 'session-1:twitch:default:m-1' },
      { ...cancel, sessionId: '' },
      { requestId: 'r-4', action: 'remove', operationId, messageId: 'm' },
      null
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:moderation', [forged])).toThrow()
      expect(() =>
        validateElectronEventPayload('comments-window:moderation-request', forged)
      ).toThrow()
    }

    const operation = {
      operationId,
      sessionId: 'session-1',
      messageId: 'session-1:twitch:default:m-1',
      platform: 'twitch',
      authorName: 'coders_x',
      excerpt: 'this stream is trash',
      source: 'manual',
      phase: 'removed',
      confirmMode: 'confirm',
      requiresExplicitConfirm: false,
      outcome: 'Removed from Twitch.',
      outcomeCode: 'removed',
      createdAt: '2026-10-04T12:00:00Z',
      updatedAt: '2026-10-04T12:00:01Z',
      // A newer optional field passes through whole.
      laterField: 'kept'
    }
    expect(validateElectronInvokeResult('comments-window:moderation', operation)).toEqual(operation)
    expect(() =>
      validateElectronInvokeResult('comments-window:moderation', { ...operation, phase: 'gone' })
    ).toThrow()
    const resolution = { requestId: 'r-1', ok: true, value: operation }
    expect(
      validateElectronInvokeArgs('comments-window:moderation-result-push', [resolution])
    ).toEqual([resolution])
    expect(
      validateElectronInvokeArgs('comments-window:moderation-result-push', [
        { requestId: 'r-1', ok: false, error: 'At most 10 messages can be removed per minute.' }
      ])
    ).toHaveLength(1)
    expect(() =>
      validateElectronInvokeArgs('comments-window:moderation-result-push', [
        { ...resolution, extra: true }
      ])
    ).toThrow()
    expect(validateElectronInvokeResult('comments-window:moderation-result-push', true)).toBe(true)
  })

  it('relays one answer to a Sidekick command by id, nothing more (plan 140, S6 part B)', () => {
    const choose = {
      requestId: 'r-1',
      sessionId: 'session-1',
      action: 'choose',
      commandId: 'cmd-1',
      index: 2
    }
    const confirm = {
      requestId: 'r-2',
      sessionId: 'session-1',
      action: 'confirm',
      commandId: 'cmd-1'
    }
    const cancel = {
      requestId: 'r-3',
      sessionId: 'session-1',
      action: 'cancel',
      commandId: 'cmd-1'
    }
    for (const command of [choose, confirm, cancel]) {
      expect(validateElectronInvokeArgs('comments-window:cohost-command', [command])).toEqual([
        command
      ])
      expect(
        validateElectronEventPayload('comments-window:cohost-command-request', command)
      ).toEqual(command)
    }
    for (const forged of [
      { ...choose, index: 3 },
      { ...choose, index: -1 },
      { ...choose, index: 1.5 },
      { ...confirm, index: 0 },
      { ...cancel, commandId: '' },
      { ...cancel, action: 'remove' },
      { ...confirm, messageId: 'm-1' },
      { requestId: 'r-4', action: 'cancel', commandId: 'cmd-1' },
      null
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:cohost-command', [forged])).toThrow()
      expect(() =>
        validateElectronEventPayload('comments-window:cohost-command-request', forged)
      ).toThrow()
    }
    expect(
      validateElectronInvokeArgs('comments-window:cohost-command-result-push', [
        { requestId: 'r-1', ok: false, error: 'No such command waits for that answer.' }
      ])
    ).toHaveLength(1)
    expect(() =>
      validateElectronInvokeArgs('comments-window:cohost-command-result-push', [
        { requestId: 'r-1', ok: true, extra: 1 }
      ])
    ).toThrow()
  })

  it('carries a bounded list of removals in a live comments view only (plan 140, S6)', () => {
    const operation = {
      operationId: '6f1c2e9a-3b7d-4c51-9e2f-0a1b2c3d4e5f',
      sessionId: 's',
      messageId: 's:twitch:default:m-1',
      platform: 'twitch',
      authorName: 'coders_x',
      excerpt: 'spam',
      source: 'orcle-voice',
      phase: 'pending-confirm',
      confirmMode: 'confirm',
      requiresExplicitConfirm: true,
      confirmBy: '2026-10-04T12:00:20Z',
      createdAt: '2026-10-04T12:00:00Z',
      updatedAt: '2026-10-04T12:00:00Z'
    }
    const view = {
      mode: { kind: 'live' },
      snapshot: { sessionId: 's', providers: [], messages: [], unreadCount: 0, updatedAt: 'now' },
      moderationOperations: [operation]
    }
    expect(validateElectronInvokeArgs('comments-window:push-snapshot', [view])).toEqual([view])
    expect(validateElectronEventPayload('comments-window:snapshot', view)).toEqual(view)
    expect(validateElectronInvokeResult('comments-window:get-snapshot', view)).toEqual(view)
    for (const malformed of [
      { ...view, moderationOperations: Array.from({ length: 101 }, () => operation) },
      { ...view, moderationOperations: [{ ...operation, phase: 'unknown' }] },
      { ...view, moderationOperations: [{ ...operation, operationId: '' }] },
      { ...view, moderationOperations: operation },
      {
        ...view,
        mode: { kind: 'history', sessionId: 's', title: 'Stream', startedAt: 'then' }
      }
    ]) {
      expect(() => validateElectronEventPayload('comments-window:snapshot', malformed)).toThrow()
    }
  })

  it('semantically validates native host, scene, and compositor IPC', () => {
    const bounds = {
      screenX: 0,
      screenY: 0,
      width: 1280,
      height: 720,
      scaleFactor: 2,
      cornerRadius: 18
    }
    const layout = {
      layoutPreset: 'screen-camera',
      cameraTransformMode: 'preset',
      cameraTransform: null,
      cameraCorner: 'bottom-right',
      cameraSize: 'medium',
      cameraShape: 'rounded',
      cameraCornerRadiusPct: 10,
      cameraAspect: 'source',
      cameraChromaKeyEnabled: false,
      cameraChromaKeyColor: '#00FF00',
      cameraChromaKeySimilarityPct: 40,
      cameraChromaKeySmoothnessPct: 8,
      cameraChromaKeySpillPct: 10,
      cameraMargin: 24,
      cameraFit: 'fill',
      cameraMirror: true,
      cameraZoom: 1,
      cameraOffsetX: 0,
      cameraOffsetY: 0,
      sideBySideSplit: '50-50',
      sideBySideCameraSide: 'right',
      verticalScreenFraming: 'fill',
      horizontalScreenFraming: 'fit',
      sourceVisibility: { camera: false, capture: true }
    }
    const compositor = {
      state: 'live',
      targetFps: 30,
      width: 1920,
      height: 1080,
      sceneSources: [],
      sources: [
        {
          kind: 'screen',
          state: 'live',
          sourceId: 'screen:1',
          sequence: 42,
          width: 1920,
          height: 1080,
          sourceFps: 30,
          frameAgeMs: 12
        }
      ],
      framesRendered: 42,
      repeatedFrames: 0,
      droppedFrames: 0,
      updatedAt: '2026-07-12T00:00:00.000Z'
    }
    const surfaceStatus = {
      state: 'live',
      source: 'screen',
      transport: 'native-surface',
      backing: 'cametal-layer',
      targetFps: 30,
      width: 1280,
      height: 720,
      framesRendered: 42,
      droppedFrames: 0,
      framePollingSuppressed: true,
      sourcePixelsPresent: true,
      pendingHostCommandCount: 0,
      bounds,
      updatedAt: '2026-07-12T00:00:00.000Z'
    }

    for (const channel of [
      'preview-surface:apply-host-commands',
      'preview-surface:update-scene',
      'preview-surface:update-compositor'
    ] as const) {
      expect(boundedPassthroughElectronInvokeChannels).not.toContain(channel)
    }

    expect(
      validateElectronInvokeArgs('preview-surface:apply-host-commands', [
        [{ kind: 'create', bounds }, { kind: 'update-bounds', bounds }, { kind: 'destroy' }],
        7
      ])
    ).toHaveLength(2)
    expect(() =>
      validateElectronInvokeArgs('preview-surface:apply-host-commands', [[{ kind: 'create' }], 7])
    ).toThrow('preview bounds for create')
    expect(() =>
      validateElectronInvokeArgs('preview-surface:apply-host-commands', [
        [{ kind: 'destroy' }],
        Number.MAX_SAFE_INTEGER + 1
      ])
    ).toThrow('safe integer')

    expect(
      validateElectronInvokeArgs('preview-surface:update-scene', [
        { revision: 4, scene: null, layout, activeScreen: null }
      ])
    ).toHaveLength(1)
    expect(() =>
      validateElectronInvokeArgs('preview-surface:update-scene', [
        {
          revision: 4,
          scene: null,
          layout: { ...layout, layoutPreset: 'attacker-controlled' }
        }
      ])
    ).toThrow('one of screen-camera')
    // Portrait camera plan, Slice 2: the vertical camera-only scene's Framing
    // crosses this preload too, so a GPUI-saved scene still validates.
    expect(
      validateElectronInvokeArgs('preview-surface:update-scene', [
        {
          revision: 4,
          scene: null,
          layout: { ...layout, layoutPreset: 'vertical-camera-only', verticalCameraFraming: 'fit' },
          activeScreen: null
        }
      ])
    ).toHaveLength(1)
    expect(() =>
      validateElectronInvokeArgs('preview-surface:update-scene', [
        { revision: 4, scene: null, layout: { ...layout, verticalCameraFraming: 'stretch' } }
      ])
    ).toThrow()
    // Plan 227 B: Hide edges cross this preload too, whole percents 0–25.
    const cameraChromaKeyEdges = { leftPct: 3, topPct: 0, rightPct: 0, bottomPct: 25 }
    expect(
      validateElectronInvokeArgs('preview-surface:update-scene', [
        {
          revision: 4,
          scene: null,
          layout: { ...layout, cameraChromaKeyEdges },
          activeScreen: null
        }
      ])
    ).toHaveLength(1)
    expect(() =>
      validateElectronInvokeArgs('preview-surface:update-scene', [
        {
          revision: 4,
          scene: null,
          layout: { ...layout, cameraChromaKeyEdges: { ...cameraChromaKeyEdges, bottomPct: 40 } }
        }
      ])
    ).toThrow()

    for (const sourceVisibility of [
      null,
      { camera: 'false' },
      { capture: 0 },
      { microphone: false }
    ]) {
      expect(() =>
        validateElectronInvokeArgs('preview-surface:update-scene', [
          { revision: 4, scene: null, layout: { ...layout, sourceVisibility }, activeScreen: null }
        ])
      ).toThrow('sourceVisibility')
    }

    expect(validateElectronInvokeArgs('preview-surface:update-compositor', [compositor])).toEqual([
      compositor
    ])
    expect(
      validateElectronInvokeArgs('preview-surface:set-frame-polling-suppressed', [true, 7, true])
    ).toEqual([true, 7, true])
    expect(() =>
      validateElectronInvokeArgs('preview-surface:set-frame-polling-suppressed', [true, true])
    ).toThrow('set-frame-polling-suppressed.args')
    expect(() =>
      validateElectronInvokeArgs('preview-surface:update-compositor', [
        { ...compositor, state: 'attacker-controlled' }
      ])
    ).toThrow('one of stopped')
    expect(() =>
      validateElectronInvokeArgs('preview-surface:update-compositor', [
        {
          ...compositor,
          sources: [{ kind: 'screen', state: 'live', sequence: Number.MAX_SAFE_INTEGER + 1 }]
        }
      ])
    ).toThrow('safe integer')
    expect(
      validateElectronInvokeResult('preview-surface:update-compositor', surfaceStatus)
    ).toEqual(surfaceStatus)
    expect(
      validateElectronInvokeResult('preview-surface:set-frame-polling-suppressed', surfaceStatus)
    ).toEqual(surfaceStatus)
    expect(
      validateElectronInvokeResult('preview-surface:drain-host-commands', surfaceStatus)
    ).toEqual(surfaceStatus)
    const d3d11SurfaceStatus = {
      ...surfaceStatus,
      transport: 'd3d11-shared-texture',
      backing: 'directcomposition-swapchain',
      nativePreviewHostKind: 'backend-d3d11-presenter'
    }
    expect(validateElectronInvokeResult('preview-surface:status', d3d11SurfaceStatus)).toEqual(
      d3d11SurfaceStatus
    )
    for (const invalid of [
      { ...surfaceStatus, bounds: { ...bounds, cornerRadius: -1 } },
      { ...surfaceStatus, bounds: { ...bounds, cornerRadius: 257 } }
    ]) {
      expect(() => validateElectronInvokeResult('preview-surface:status', invalid)).toThrow()
      expect(() =>
        validateElectronInvokeResult('preview-surface:drain-host-commands', invalid)
      ).toThrow()
    }
    for (const leaked of [
      { ...d3d11SurfaceStatus, nativeWindowHandle: '0x0000000000000001' },
      { ...d3d11SurfaceStatus, processId: 42 },
      { ...d3d11SurfaceStatus, sharedTextureHandle: '0x0000000000000002' },
      {
        ...d3d11SurfaceStatus,
        bounds: { ...bounds, orderAboveWindowHandle: '0x0000000000000001' }
      },
      {
        ...d3d11SurfaceStatus,
        windowsD3d11Presenter: {
          resourceHandle: '0x0000000000000003'
        }
      }
    ]) {
      expect(() => validateElectronInvokeResult('preview-surface:status', leaked)).toThrow(
        /renderer-facing/
      )
    }
    expect(() =>
      validateElectronInvokeResult('preview-surface:set-frame-polling-suppressed', true)
    ).toThrow('set-frame-polling-suppressed.result')
    expect(() =>
      validateElectronInvokeResult('preview-surface:update-compositor', {
        ...surfaceStatus,
        transport: 'remote-webview'
      })
    ).toThrow('one of native-surface')
  })

  it('validates security-sensitive main-to-renderer event payloads', () => {
    const callback = {
      id: 'callback-1',
      url: 'videorc://account/callback?code=opaque',
      state: '0123456789abcdef0123456789abcdef',
      intentGeneration: 7,
      receivedAtMs: 123,
      expiresAtMs: 456
    }
    expect(validateElectronEventPayload('account:callback', callback)).toEqual(callback)
    expect(() =>
      validateElectronEventPayload('account:callback', { ...callback, state: 'too-short' })
    ).toThrow('at least 32 characters')
    expect(() =>
      validateElectronEventPayload('account:callback', { ...callback, expiresAtMs: 122 })
    ).toThrow('callback deadline after receipt')
    expect(() =>
      validateElectronEventPayload('account:callback', { ...callback, intentGeneration: 0 })
    ).toThrow('positive safe integer')
    expect(() =>
      validateElectronEventPayload('backend:connection', {
        host: 'attacker.example',
        port: 443,
        token: '0123456789abcdef'
      })
    ).toThrow('one of 127.0.0.1')
    expect(
      validateElectronEventPayload('oauth:callback-url', {
        id: 'A'.repeat(43),
        url: 'videorc://oauth/callback?state=provider-state&code=opaque',
        state: 'provider-state',
        receivedAtMs: 123
      })
    ).toMatchObject({ state: 'provider-state' })
    expect(() =>
      validateElectronEventPayload('oauth:callback-url', {
        id: 'A'.repeat(43),
        url: 'videorc://oauth/callback?state=x&code=opaque',
        state: 'x',
        receivedAtMs: 123
      })
    ).toThrow('complete provider OAuth callback URL')
    expect(() => validateElectronEventPayload('shortcut:navigate', 'F12')).toThrow('one of 1, 2, 3')
    // Plan 174 S3.1 (D2): the exit question and its answer are one of two words.
    expect(validateElectronEventPayload('app:exit-request', 'quit')).toBe('quit')
    expect(() => validateElectronEventPayload('app:exit-request', 'restart')).toThrow(
      'one of quit, close'
    )
    expect(validateElectronInvokeArgs('app:exit', ['close'])).toEqual(['close'])
    expect(() => validateElectronInvokeArgs('app:exit', ['kill'])).toThrow('one of quit, close')
  })

  it('bounds every fallback contract and Notes persistence payload', () => {
    let nested: unknown = 'leaf'
    for (let depth = 0; depth < 18; depth += 1) nested = { nested }

    expect(() => validateElectronInvokeArgs('app:set-native-theme', [nested])).toThrow(
      'bounded structured-clone value'
    )
    expect(() =>
      validateElectronEventPayload('backend:log', {
        level: 'info',
        message: 'test',
        timestamp: '2026-07-12T00:00:00.000Z',
        invalid: Number.NaN
      })
    ).toThrow('finite number')
    expect(() =>
      validateElectronInvokeArgs('notes-window:save-document', [
        { text: 'x'.repeat(MAX_NOTES_TEXT_LENGTH + 1) }
      ])
    ).toThrow(`at most ${MAX_NOTES_TEXT_LENGTH} characters`)
  })
})

describe('cached chat image bytes IPC (plan 095)', () => {
  it('returns null or bounded bytes, never another structured-clone value', () => {
    const localUrl = `http://127.0.0.1:4321/chat-images/0123456789abcdef0123456789abcdef.png?key=${'a'.repeat(32)}`
    expect(validateElectronInvokeArgs('avatars:read', [localUrl])).toEqual([localUrl])
    expect(() => validateElectronInvokeArgs('avatars:read', [''])).toThrow()
    expect(validateElectronInvokeResult('avatars:read', null)).toBeNull()
    const bytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47])
    expect(validateElectronInvokeResult('avatars:read', bytes)).toBe(bytes)
    expect(() => validateElectronInvokeResult('avatars:read', new Uint8Array(0))).toThrow(
      'image bytes'
    )
    expect(() =>
      validateElectronInvokeResult('avatars:read', new Uint8Array(CHAT_AVATAR_MAX_BYTES + 1))
    ).toThrow('image bytes')
    expect(() => validateElectronInvokeResult('avatars:read', 'cG5n')).toThrow('image bytes')
    expect(() => validateElectronInvokeResult('avatars:read', { length: 4 })).toThrow('image bytes')
    expect(() => validateElectronInvokeResult('avatars:read', [0x89, 0x50])).toThrow('image bytes')
  })
})

describe('shortcut recorder IPC', () => {
  it('arms with a boolean and forwards only the physical key and modifier flags', () => {
    expect(validateElectronInvokeArgs('shortcut-recorder:set-armed', [true])).toEqual([true])
    expect(() => validateElectronInvokeArgs('shortcut-recorder:set-armed', ['yes'])).toThrow()
    const key = {
      type: 'keyDown',
      code: 'KeyM',
      meta: true,
      control: false,
      alt: false,
      shift: true
    }
    expect(validateElectronEventPayload('shortcut-recorder:key', key)).toEqual(key)
    expect(() =>
      validateElectronEventPayload('shortcut-recorder:key', { ...key, key: 'm' })
    ).toThrow()
    expect(() =>
      validateElectronEventPayload('shortcut-recorder:key', { ...key, type: 'char' })
    ).toThrow()
    expect(validateElectronEventPayload('shortcut-recorder:disarmed', undefined)).toBeUndefined()
  })
})

describe('global scene shortcut IPC', () => {
  it('accepts every canonical action and rejects unknown payloads', () => {
    for (const action of GLOBAL_SHORTCUT_ACTIONS)
      expect(validateElectronEventPayload('global-shortcuts:triggered', action)).toBe(action)
    expect(() =>
      validateElectronEventPayload('global-shortcuts:triggered', 'layout:unknown')
    ).toThrow()
    expect(() =>
      validateElectronEventPayload('global-shortcuts:triggered', 'layout:camera-only')
    ).toThrow()
    for (const sceneSlots of [{ 0: 'F13' }, { 10: 'F13' }, { '01': 'F13' }, { 1: 123 }, []])
      expect(() => validateElectronInvokeArgs('global-shortcuts:set', [{ sceneSlots }])).toThrow()
    expect(() =>
      validateElectronInvokeArgs('global-shortcuts:set', [{ sceneSlots: { 1: '', 9: 'F13' } }])
    ).not.toThrow()
    expect(() =>
      validateElectronInvokeArgs('global-shortcuts:set', [{ layouts: { unknown: 'Control+1' } }])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('global-shortcuts:set', [{ layoutNext: 123 }])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('global-shortcuts:set', [
        { layoutNext: 'Control+Alt+N', layouts: { 'camera-only': 'Control+Alt+C' } }
      ])
    ).not.toThrow()
  })

  it('admits every single-action binding the Settings recorder can write', () => {
    // A hand-kept key list once missed clipMark (plan 068), which rejected the
    // whole config and dropped every global shortcut with it.
    for (const action of GLOBAL_SHORTCUT_ACTIONS) {
      expect(() =>
        validateElectronInvokeArgs('global-shortcuts:set', [
          withGlobalShortcut({}, action, 'Control+Alt+S')
        ])
      ).not.toThrow()
    }
    expect(() =>
      validateElectronInvokeArgs('global-shortcuts:set', [{ systemAudioToggle: 'Control+Alt+S' }])
    ).not.toThrow()
    expect(() =>
      validateElectronInvokeArgs('global-shortcuts:set', [{ systemAudioMute: 'Control+Alt+S' }])
    ).toThrow()
  })
})

describe('comments delivery IPC metadata', () => {
  const delivery = { ownerId: 'provider-current', generation: 1, sequence: 0, entries: [] }
  const view = {
    mode: { kind: 'live' },
    snapshot: { providers: [], messages: [], unreadCount: 0, updatedAt: 'now', delivery }
  }
  it('preserves adoption, clear and snapshot metadata through invoke/result/event mirrors', () => {
    for (const kind of ['adopt', 'clear']) {
      const delta = {
        kind,
        deliveryBoundary: { ownerId: delivery.ownerId, generation: delivery.generation },
        updatedAt: 'now'
      }
      expect(validateElectronInvokeArgs('comments-window:push-delta', [delta])).toEqual([delta])
      expect(validateElectronEventPayload('comments-window:delta', delta)).toEqual(delta)
    }
    expect(validateElectronInvokeArgs('comments-window:push-snapshot', [view])).toEqual([view])
    expect(validateElectronInvokeResult('comments-window:get-snapshot', view)).toEqual(view)
    expect(validateElectronEventPayload('comments-window:snapshot', view)).toEqual(view)
  })
  // Plan 191: the main renderer discards both push results, so main resolves
  // them to nothing; a view cost a full validation walk and clone per message.
  it('resolves both chat push channels to nothing (plan 191)', () => {
    expectTypeOf<ElectronInvokeResult<'comments-window:push-snapshot'>>().toEqualTypeOf<void>()
    expectTypeOf<ElectronInvokeResult<'comments-window:push-delta'>>().toEqualTypeOf<void>()
    const mainSource = readFileSync(new URL('../main/index.ts', import.meta.url), 'utf8')
    const pushChannels = ['comments-window:push-snapshot', 'comments-window:push-delta'] as const
    for (const channel of pushChannels) {
      expect(validateElectronInvokeResult(channel, undefined)).toBeUndefined()
      expect(() => validateElectronInvokeResult(channel, view)).toThrow('result must be undefined')
      const handler =
        mainSource.split(`secureIpcHandle('${channel}',`)[1]?.split('secureIpcHandle(')[0] ?? ''
      expect(handler).toContain('event.sender.id !== mainWindow.webContents.id')
      // `return undefined` only: no path hands a value back.
      expect(handler).not.toMatch(/\breturn[ \t]+(?!undefined\b)[^\s;]/)
    }
  })
  it.each([
    null,
    { ...delivery, ownerId: '' },
    { ...delivery, generation: NaN },
    { ...delivery, sequence: Infinity },
    { ...delivery, entries: Array(2001).fill(null) },
    { ...delivery, source: null },
    { ...delivery, secret: 'never allowed' }
  ])('rejects invalid delivery evidence at all snapshot boundaries', (invalid) => {
    const malformed = { ...view, snapshot: { ...view.snapshot, delivery: invalid } }
    expect(() => validateElectronInvokeArgs('comments-window:push-snapshot', [malformed])).toThrow()
    expect(() => validateElectronInvokeResult('comments-window:get-snapshot', malformed)).toThrow()
    expect(() => validateElectronEventPayload('comments-window:snapshot', malformed)).toThrow()
  })
  it('rejects malformed control boundaries and keeps the existing global payload limit', () => {
    for (const boundary of [
      null,
      { ownerId: 'owner', generation: -1 },
      { ownerId: 'owner', generation: 0, sequence: 0 }
    ]) {
      const delta = { kind: 'adopt', deliveryBoundary: boundary, updatedAt: 'now' }
      expect(() => validateElectronInvokeArgs('comments-window:push-delta', [delta])).toThrow()
      expect(() => validateElectronEventPayload('comments-window:delta', delta)).toThrow()
    }
    const huge = { ...view, nested: Array.from({ length: 10_000 }, () => Array(11).fill(1)) }
    expect(() => validateElectronInvokeArgs('comments-window:push-snapshot', [huge])).toThrow()
  })
})

it('accepts representative full retained rows plus a reduced 2,000-entry journal within unchanged IPC limits', () => {
  const messages = Array.from({ length: 2000 }, (_, index) => ({
    id: `s:twitch:${index}`,
    providerMessageId: String(index),
    sessionId: 's',
    platform: 'twitch',
    authorName: 'Viewer',
    authorId: `viewer-${index}`,
    authorBadges: ['subscriber'],
    authorRoles: ['subscriber'],
    publishedAt: '2026-10-03T00:00:00Z',
    receivedAt: '2026-10-03T00:00:00Z',
    messageText: 'Hello @orc',
    fragments: [{ type: 'text', text: 'Hello @orc' }],
    eventType: 'paid',
    isDeleted: false,
    details: { kind: 'super-chat', amountMicros: 1_000_000, currency: 'USD', amountDisplay: '$1' }
  }))
  const entries = messages.map((message, index) => ({
    sequence: index + 1,
    message: {
      id: message.id,
      platform: message.platform,
      authorName: message.authorName,
      messageText: message.messageText,
      eventType: message.eventType,
      isDeleted: false,
      activity: true
    }
  }))
  const view = {
    mode: { kind: 'live' },
    snapshot: {
      sessionId: 's',
      providers: [],
      messages,
      unreadCount: 0,
      updatedAt: 'now',
      delivery: { ownerId: 'owner', generation: 0, sequence: 2000, entries }
    }
  }
  expect(validateElectronInvokeArgs('comments-window:push-snapshot', [view])).toEqual([view])
  expect(validateElectronEventPayload('comments-window:snapshot', view)).toEqual(view)
})

it('preserves and validates queue-loss revisions through delivery IPC mirrors', () => {
  const view = {
    mode: { kind: 'live' },
    snapshot: {
      providers: [],
      messages: [],
      unreadCount: 0,
      updatedAt: 'now',
      delivery: { ownerId: 'owner', generation: 0, sequence: 0, entries: [], lossRevision: 1 }
    }
  }
  expect(validateElectronInvokeArgs('comments-window:push-snapshot', [view])).toEqual([view])
  expect(validateElectronInvokeResult('comments-window:get-snapshot', view)).toEqual(view)
  expect(validateElectronEventPayload('comments-window:snapshot', view)).toEqual(view)
  for (const lossRevision of [NaN, Infinity, -1, Number.MAX_SAFE_INTEGER + 1])
    expect(() =>
      validateElectronEventPayload('comments-window:snapshot', {
        ...view,
        snapshot: { ...view.snapshot, delivery: { ...view.snapshot.delivery, lossRevision } }
      })
    ).toThrow()
})

describe('community file pickers IPC (plan 225 D12)', () => {
  it('take no arguments and return null or exactly one capability of their kind', () => {
    expect(electronInvokeApiMethods['community:pick-export-directory']).toBe(
      'pickCommunityExportDirectory'
    )
    expect(electronInvokeApiMethods['community:pick-import-file']).toBe('pickCommunityImportFile')
    for (const channel of [
      'community:pick-export-directory',
      'community:pick-import-file'
    ] as const) {
      expect(isElectronInvokeChannel(channel)).toBe(true)
      expect(boundedPassthroughElectronInvokeChannels).not.toContain(channel)
      expect(validateElectronInvokeArgs(channel, [])).toEqual([])
      expect(() => validateElectronInvokeArgs(channel, ['/tmp/community.json'])).toThrow()
      expect(validateElectronInvokeResult(channel, null)).toBeNull()
    }
    const folder = { capabilityId: 'cap-1', kind: 'output-directory', displayName: 'Exports' }
    expect(validateElectronInvokeResult('community:pick-export-directory', folder)).toStrictEqual(
      folder
    )
    expect(() =>
      validateElectronInvokeResult('community:pick-export-directory', {
        ...folder,
        kind: 'input-file'
      })
    ).toThrow()
    expect(() =>
      validateElectronInvokeResult('community:pick-export-directory', {
        ...folder,
        path: '/tmp/exports'
      })
    ).toThrow()
    const file = { capabilityId: 'cap-2', kind: 'input-file', displayName: 'community.json' }
    expect(validateElectronInvokeResult('community:pick-import-file', file)).toStrictEqual(file)
    expect(() =>
      validateElectronInvokeResult('community:pick-import-file', {
        ...file,
        kind: 'output-directory'
      })
    ).toThrow()
    expect(() =>
      validateElectronInvokeResult('community:pick-import-file', {
        ...file,
        path: '/tmp/community.json'
      })
    ).toThrow()
  })
})

describe('HTML overlay picker IPC (plan 232)', () => {
  it('takes no arguments and returns null, a file capability or a folder capability', () => {
    expect(isElectronInvokeChannel('banners:pick-html')).toBe(true)
    expect(electronInvokeApiMethods['banners:pick-html']).toBe('pickBannerHtml')
    expect(boundedPassthroughElectronInvokeChannels).not.toContain('banners:pick-html')
    expectTypeOf<ElectronInvokeResult<'banners:pick-html'>>().toEqualTypeOf<
      Awaited<ReturnType<VideorcApi['pickBannerHtml']>>
    >()
    expect(validateElectronInvokeArgs('banners:pick-html', [])).toEqual([])
    // The renderer never names a path: main's own dialog does.
    expect(() => validateElectronInvokeArgs('banners:pick-html', ['/tmp/overlay'])).toThrow()

    const file = { capabilityId: 'cap-1', kind: 'input-file', displayName: 'badge.html' }
    const folder = { capabilityId: 'cap-2', kind: 'input-directory', displayName: 'Badge' }
    expect(validateElectronInvokeResult('banners:pick-html', null)).toBeNull()
    expect(validateElectronInvokeResult('banners:pick-html', file)).toStrictEqual(file)
    expect(validateElectronInvokeResult('banners:pick-html', folder)).toStrictEqual(folder)
    expect(() =>
      validateElectronInvokeResult('banners:pick-html', { ...folder, kind: 'output-directory' })
    ).toThrow()
    // Never a path beside the capability.
    expect(() =>
      validateElectronInvokeResult('banners:pick-html', { ...folder, path: '/tmp/overlay' })
    ).toThrow()
  })
})

describe('banner image picker IPC (plan 186)', () => {
  it('takes no arguments and returns null or exactly one input-file capability', () => {
    expect(isElectronInvokeChannel('banners:pick-image')).toBe(true)
    expect(electronInvokeApiMethods['banners:pick-image']).toBe('pickBannerImage')
    expect(boundedPassthroughElectronInvokeChannels).not.toContain('banners:pick-image')
    expectTypeOf<ElectronInvokeResult<'banners:pick-image'>>().toEqualTypeOf<
      Awaited<ReturnType<VideorcApi['pickBannerImage']>>
    >()
    expect(validateElectronInvokeArgs('banners:pick-image', [])).toEqual([])
    expect(() => validateElectronInvokeArgs('banners:pick-image', ['/tmp/x.png'])).toThrow()

    const selection = { capabilityId: 'cap-1', kind: 'input-file', displayName: 'sponsor.png' }
    expect(validateElectronInvokeResult('banners:pick-image', null)).toBeNull()
    expect(validateElectronInvokeResult('banners:pick-image', selection)).toStrictEqual(selection)
    expect(() =>
      validateElectronInvokeResult('banners:pick-image', { ...selection, kind: 'output-directory' })
    ).toThrow()
    expect(() =>
      validateElectronInvokeResult('banners:pick-image', { ...selection, path: '/tmp/x.png' })
    ).toThrow()
    expect(() =>
      validateElectronInvokeResult('banners:pick-image', { ...selection, capabilityId: '' })
    ).toThrow()
  })
})

describe('Stream Manager banner IPC (plan 186 S7)', () => {
  const sponsor = { id: 'sponsor', name: 'Sponsor', shown: false }

  it('pushes a read-only id, name and shown list from Studio, never an image or a path', () => {
    expect(validateElectronInvokeArgs('comments-window:banners-push', [[sponsor]])).toEqual([
      [sponsor]
    ])
    expect(validateElectronInvokeArgs('comments-window:banners-push', [null])).toEqual([null])
    expect(validateElectronInvokeResult('comments-window:banners-get', [sponsor])).toEqual([
      sponsor
    ])
    expect(validateElectronEventPayload('comments-window:banners', [sponsor])).toEqual([sponsor])
    for (const forged of [
      [{ ...sponsor, imageFile: 'sponsor.png' }],
      [{ ...sponsor, path: '/Users/me/Banners/sponsor.png' }],
      [{ id: 'sponsor', name: 'Sponsor' }],
      { banners: [sponsor] }
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:banners-push', [forged])).toThrow()
      expect(() => validateElectronEventPayload('comments-window:banners', forged)).toThrow()
      expect(() => validateElectronInvokeResult('comments-window:banners-get', forged)).toThrow()
    }
    expect(() => validateElectronInvokeArgs('comments-window:banners-get', [true])).toThrow()
    expect(() =>
      validateElectronInvokeArgs('comments-window:banners-push', [[{ ...sponsor, id: '../x' }]])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('comments-window:banners-push', [[{ ...sponsor, name: '' }]])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('comments-window:banners-push', [
        Array.from({ length: 25 }, () => sponsor)
      ])
    ).toThrow()
  })

  it('accepts one explicit show, hide or hide-all, and answers done or the sentence why not', () => {
    for (const command of [
      { requestId: 'r1', action: 'show', id: 'sponsor' },
      { requestId: 'r2', action: 'hide', id: 'sponsor' },
      { requestId: 'r3', action: 'hideAll' }
    ]) {
      expect(validateElectronInvokeArgs('comments-window:banner', [command])).toEqual([command])
    }
    for (const command of [
      { requestId: 'r1', action: 'toggle', id: 'sponsor' },
      { requestId: 'r1', action: 'show' },
      { requestId: 'r1', action: 'hideAll', id: 'sponsor' },
      { requestId: '', action: 'hideAll' },
      { requestId: 'r1', action: 'show', id: 'sponsor', path: '/tmp/a.png' },
      { requestId: 'r1', action: 'show', id: 'a/b' }
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:banner', [command])).toThrow()
    }
    const refused = {
      requestId: 'r1',
      ok: false,
      error: 'Four banners are showing. Hide one first.'
    }
    for (const resolution of [{ requestId: 'r1', ok: true, value: true }, refused]) {
      expect(
        validateElectronInvokeArgs('comments-window:banner-result-push', [resolution])
      ).toEqual([resolution])
    }
    for (const resolution of [
      { requestId: 'r1', ok: true },
      { requestId: 'r1', ok: false },
      { requestId: 'r1', ok: false, error: '' },
      { requestId: 'r1', ok: true, value: true, error: 'x' }
    ]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:banner-result-push', [resolution])
      ).toThrow()
    }
  })

  it('lets the Stream Manager read and ask, and only Studio push and answer', () => {
    expect(roleCanInvokeChannel('comments', 'comments-window:banners-get')).toBe(true)
    expect(roleCanInvokeChannel('comments', 'comments-window:banner')).toBe(true)
    expect(roleCanInvokeChannel('comments', 'comments-window:banners-push')).toBe(false)
    expect(roleCanInvokeChannel('comments', 'comments-window:banner-result-push')).toBe(false)
    expect(roleCanInvokeChannel('main', 'comments-window:banners-push')).toBe(true)
    expect(roleCanInvokeChannel('main', 'comments-window:banner-result-push')).toBe(true)
    for (const role of ['notes', 'captions'] as const) {
      expect(roleCanInvokeChannel(role, 'comments-window:banner')).toBe(false)
      expect(roleCanInvokeChannel(role, 'comments-window:banners-get')).toBe(false)
    }
  })

  it('relays a show or hide to Studio and its answer back, through every validated hop', async () => {
    const broker = new CommentsCommandBroker(1_000)
    const studio: unknown[] = []
    // Stream Manager → main: the invoke's arguments.
    const ask = (command: unknown): Promise<unknown> => {
      const [validated] = validateElectronInvokeArgs('comments-window:banner', [command])
      // main → Studio: the event the main renderer receives.
      return broker
        .request<true>(validated.requestId, () => {
          studio.push(validateElectronEventPayload('comments-window:banner-request', validated))
          return true
        })
        .then((result) => validateElectronInvokeResult('comments-window:banner', result))
    }
    // Studio → main: the answer.
    const answer = (resolution: unknown): boolean => {
      const [validated] = validateElectronInvokeArgs('comments-window:banner-result-push', [
        resolution
      ])
      return broker.resolve(validated)
    }

    const shown = ask({ requestId: 'r-show', action: 'show', id: 'sponsor' })
    expect(studio).toEqual([{ requestId: 'r-show', action: 'show', id: 'sponsor' }])
    expect(answer({ requestId: 'r-show', ok: true, value: true })).toBe(true)
    await expect(shown).resolves.toBe(true)

    const refused = ask({ requestId: 'r-all', action: 'hideAll' })
    expect(studio.at(-1)).toEqual({ requestId: 'r-all', action: 'hideAll' })
    expect(
      answer({ requestId: 'r-all', ok: false, error: 'Four banners are showing. Hide one first.' })
    ).toBe(true)
    await expect(refused).rejects.toThrow('Four banners are showing. Hide one first.')

    // Nothing but an explicit action by id crosses, either way.
    for (const forged of [
      { requestId: 'r-1', action: 'toggle', id: 'sponsor' },
      { requestId: 'r-1', action: 'show', id: 'sponsor', imageFile: 'sponsor.png' },
      { requestId: 'r-1', action: 'show' }
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:banner', [forged])).toThrow()
      expect(() => validateElectronEventPayload('comments-window:banner-request', forged)).toThrow()
    }
    expect(() =>
      validateElectronInvokeArgs('comments-window:banner-result-push', [
        { requestId: 'r-1', ok: true, value: { id: 'sponsor', imageFile: 'sponsor.png' } }
      ])
    ).toThrow()
    expect(() => validateElectronInvokeResult('comments-window:banner', false)).toThrow()
    expect(broker.pendingCount).toBe(0)
  })
})

describe('soundboard file IPC (plan 189)', () => {
  const selection = { capabilityId: 'cap-1', kind: 'input-file', displayName: 'airhorn.wav' }

  it('picks several sound files as input-file capabilities, none on cancel, never a path', () => {
    expect(electronInvokeApiMethods['sounds:pick-files']).toBe('pickSoundFiles')
    expect(boundedPassthroughElectronInvokeChannels).not.toContain('sounds:pick-files')
    expectTypeOf<ElectronInvokeResult<'sounds:pick-files'>>().toEqualTypeOf<
      Awaited<ReturnType<VideorcApi['pickSoundFiles']>>
    >()
    expect(validateElectronInvokeArgs('sounds:pick-files', [])).toEqual([])
    expect(() => validateElectronInvokeArgs('sounds:pick-files', ['/tmp/a.wav'])).toThrow()
    const none = { selections: [], leftOut: [] }
    expect(validateElectronInvokeResult('sounds:pick-files', none)).toEqual(none)
    const two = { selections: [selection, selection], leftOut: [] }
    expect(validateElectronInvokeResult('sounds:pick-files', two)).toEqual(two)
    // Release test 147, plan 0006: a file main couldn't open comes back by name.
    const gone = {
      selections: [selection],
      leftOut: [{ displayName: 'gone.wav', reason: "Videorc couldn't open this file." }]
    }
    expect(validateElectronInvokeResult('sounds:pick-files', gone)).toEqual(gone)
    for (const forged of [
      null,
      [],
      [selection],
      { selections: [{ ...selection, path: '/tmp/a.wav' }], leftOut: [] },
      { selections: [{ ...selection, kind: 'output-directory' }], leftOut: [] },
      { selections: Array.from({ length: 25 }, () => selection), leftOut: [] },
      { selections: [], leftOut: [{ displayName: 'a.wav', reason: 'x', path: '/tmp/a.wav' }] },
      { selections: [], leftOut: [{ displayName: 'a.wav', reason: '' }] },
      { selections: [], leftOut: [], extra: true }
    ]) {
      expect(() => validateElectronInvokeResult('sounds:pick-files', forged)).toThrow()
    }
  })

  it('lists the starter sounds by slug, name and key, and hands files only as capabilities', () => {
    const airhorn = { slug: 'airhorn', name: 'Airhorn', hotkey: '1' }
    const crickets = { slug: 'crickets', name: 'Crickets' }
    expect(validateElectronInvokeArgs('sounds:starter-list', [])).toEqual([])
    expect(validateElectronInvokeResult('sounds:starter-list', [airhorn, crickets])).toEqual([
      airhorn,
      crickets
    ])
    expect(validateElectronInvokeArgs('sounds:starter-files', [undefined])).toEqual([undefined])
    expect(
      validateElectronInvokeArgs('sounds:starter-files', [['airhorn', 'sad-trombone']])
    ).toEqual([['airhorn', 'sad-trombone']])
    const file = { ...airhorn, selection }
    expect(validateElectronInvokeResult('sounds:starter-files', [file])).toEqual([file])
    for (const forged of [
      [{ ...airhorn, file: 'airhorn.ogg' }],
      [{ ...airhorn, path: '/Applications/Videorc.app/airhorn.ogg' }],
      [{ ...airhorn, hotkey: '0' }],
      [{ ...airhorn, slug: '../airhorn' }]
    ]) {
      expect(() => validateElectronInvokeResult('sounds:starter-list', forged)).toThrow()
    }
    for (const forged of [
      [{ ...airhorn }],
      [{ ...file, selection: { ...selection, path: '/tmp/airhorn.ogg' } }],
      [{ ...file, path: '/tmp/airhorn.ogg' }]
    ]) {
      expect(() => validateElectronInvokeResult('sounds:starter-files', forged)).toThrow()
    }
    for (const forged of [[['../etc']], [['Airhorn']], ['airhorn'], []]) {
      expect(() => validateElectronInvokeArgs('sounds:starter-files', forged)).toThrow()
    }
    for (const channel of [
      'sounds:pick-files',
      'sounds:starter-list',
      'sounds:starter-files'
    ] as const) {
      expect(roleCanInvokeChannel('main', channel)).toBe(true)
      for (const role of ['comments', 'notes', 'captions'] as const) {
        expect(roleCanInvokeChannel(role, channel)).toBe(false)
      }
    }
  })
})

describe('Stream Manager soundboard IPC (plan 189 S9)', () => {
  const board = {
    sounds: [
      { id: 'airhorn', name: 'Airhorn', mode: 'oneShot' },
      { id: 'drumroll', name: 'Drumroll', mode: 'hold' }
    ],
    voices: [{ soundId: 'airhorn', startedAtMs: 1_792_746_000_123, durationMs: 1610, loop: false }]
  }

  it('pushes a read-only board from Studio, never a file, a path or a voice id', () => {
    expect(validateElectronInvokeArgs('comments-window:sounds-push', [board])).toEqual([board])
    expect(validateElectronInvokeArgs('comments-window:sounds-push', [null])).toEqual([null])
    expect(validateElectronInvokeResult('comments-window:sounds-get', board)).toEqual(board)
    expect(validateElectronEventPayload('comments-window:sounds', board)).toEqual(board)
    for (const forged of [
      { ...board, sounds: [{ ...board.sounds[0], file: 'airhorn.wav' }] },
      { ...board, sounds: [{ ...board.sounds[0], path: '/Users/me/Sounds/airhorn.wav' }] },
      { ...board, voices: [{ ...board.voices[0], voiceId: 'v-1' }] },
      { ...board, sounds: [{ ...board.sounds[0], mode: 'one-shot' }] },
      { ...board, sounds: [{ ...board.sounds[0], id: '../x' }] },
      { ...board, sounds: [{ ...board.sounds[0], name: '' }] },
      { sounds: board.sounds },
      board.sounds
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:sounds-push', [forged])).toThrow()
      expect(() => validateElectronEventPayload('comments-window:sounds', forged)).toThrow()
      expect(() => validateElectronInvokeResult('comments-window:sounds-get', forged)).toThrow()
    }
    expect(() =>
      validateElectronInvokeArgs('comments-window:sounds-push', [
        { ...board, sounds: Array.from({ length: 25 }, () => board.sounds[0]) }
      ])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('comments-window:sounds-push', [
        { ...board, voices: Array.from({ length: 9 }, () => board.voices[0]) }
      ])
    ).toThrow()
  })

  it('accepts one play, stop, press or stop-all by id, and answers done or the sentence why not', () => {
    for (const command of [
      { requestId: 'r1', action: 'play', id: 'airhorn' },
      { requestId: 'r2', action: 'stop', id: 'airhorn' },
      { requestId: 'r3', action: 'press', id: 'airhorn' },
      { requestId: 'r4', action: 'stopAll' }
    ]) {
      expect(validateElectronInvokeArgs('comments-window:sound', [command])).toEqual([command])
      expect(validateElectronEventPayload('comments-window:sound-request', command)).toEqual(
        command
      )
    }
    for (const command of [
      { requestId: 'r1', action: 'toggle', id: 'airhorn' },
      { requestId: 'r1', action: 'play' },
      { requestId: 'r1', action: 'stopAll', id: 'airhorn' },
      { requestId: '', action: 'stopAll' },
      { requestId: 'r1', action: 'play', id: 'airhorn', file: 'airhorn.wav' },
      { requestId: 'r1', action: 'play', id: 'a/b' }
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:sound', [command])).toThrow()
    }
    const refused = { requestId: 'r1', ok: false, error: "That sound isn't available anymore." }
    for (const resolution of [{ requestId: 'r1', ok: true, value: true }, refused]) {
      expect(validateElectronInvokeArgs('comments-window:sound-result-push', [resolution])).toEqual(
        [resolution]
      )
    }
    for (const resolution of [
      { requestId: 'r1', ok: true },
      { requestId: 'r1', ok: false, error: '' },
      { requestId: 'r1', ok: true, value: true, error: 'x' }
    ]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:sound-result-push', [resolution])
      ).toThrow()
    }
    expect(() => validateElectronInvokeResult('comments-window:sound', false)).toThrow()
  })

  it('lets the Stream Manager read and ask, and only Studio push and answer', () => {
    expect(roleCanInvokeChannel('comments', 'comments-window:sounds-get')).toBe(true)
    expect(roleCanInvokeChannel('comments', 'comments-window:sound')).toBe(true)
    expect(roleCanInvokeChannel('comments', 'comments-window:sounds-push')).toBe(false)
    expect(roleCanInvokeChannel('comments', 'comments-window:sound-result-push')).toBe(false)
    expect(roleCanInvokeChannel('main', 'comments-window:sounds-push')).toBe(true)
    expect(roleCanInvokeChannel('main', 'comments-window:sound-result-push')).toBe(true)
    for (const role of ['notes', 'captions'] as const) {
      expect(roleCanInvokeChannel(role, 'comments-window:sound')).toBe(false)
      expect(roleCanInvokeChannel(role, 'comments-window:sounds-get')).toBe(false)
    }
  })

  it('relays a pad press to Studio and its answer back, through every validated hop', async () => {
    const broker = new CommentsCommandBroker(1_000)
    const studio: unknown[] = []
    const ask = (command: unknown): Promise<unknown> => {
      const [validated] = validateElectronInvokeArgs('comments-window:sound', [command])
      return broker
        .request<true>(validated.requestId, () => {
          studio.push(validateElectronEventPayload('comments-window:sound-request', validated))
          return true
        })
        .then((result) => validateElectronInvokeResult('comments-window:sound', result))
    }
    const answer = (resolution: unknown): boolean => {
      const [validated] = validateElectronInvokeArgs('comments-window:sound-result-push', [
        resolution
      ])
      return broker.resolve(validated)
    }

    const played = ask({ requestId: 'r-play', action: 'play', id: 'airhorn' })
    expect(studio).toEqual([{ requestId: 'r-play', action: 'play', id: 'airhorn' }])
    expect(answer({ requestId: 'r-play', ok: true, value: true })).toBe(true)
    await expect(played).resolves.toBe(true)

    const refused = ask({ requestId: 'r-press', action: 'press', id: 'gone' })
    expect(
      answer({ requestId: 'r-press', ok: false, error: "That sound isn't available anymore." })
    ).toBe(true)
    await expect(refused).rejects.toThrow("That sound isn't available anymore.")
    expect(broker.pendingCount).toBe(0)
  })
})

describe('Stream Manager chat commands IPC (plan 226 S4)', () => {
  const summary = {
    commands: [
      { name: 'faq', description: 'most asked question' },
      { name: 'go', description: "why I'm learning Go" }
    ],
    listEnabled: true
  }
  const failure = {
    sessionId: 'live-1',
    destinationId: 'youtube-main',
    platform: 'youtube',
    command: 'go',
    reason: 'reconnect YouTube to allow chat posts.'
  }

  it('pushes the enabled commands from Studio, names and descriptions only, never a reply', () => {
    expect(electronInvokeApiMethods['comments-window:chat-commands-get']).toBe(
      'getCommentsChatCommands'
    )
    expect(validateElectronInvokeArgs('comments-window:chat-commands-push', [summary])).toEqual([
      summary
    ])
    expect(validateElectronInvokeArgs('comments-window:chat-commands-push', [null])).toEqual([null])
    expect(validateElectronInvokeResult('comments-window:chat-commands-get', summary)).toEqual(
      summary
    )
    expect(validateElectronEventPayload('comments-window:chat-commands', summary)).toEqual(summary)
    for (const forged of [
      { ...summary, commands: [{ ...summary.commands[0], reply: 'Read the pinned post.' }] },
      { ...summary, commands: [{ ...summary.commands[0], id: 'id-faq' }] },
      { ...summary, commands: [{ ...summary.commands[0], name: 'FAQ' }] },
      { ...summary, commands: [{ ...summary.commands[0], name: '!faq' }] },
      { ...summary, commands: [{ ...summary.commands[0], name: 'x'.repeat(25) }] },
      { ...summary, commands: [{ ...summary.commands[0], description: '' }] },
      { commands: summary.commands },
      summary.commands
    ]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:chat-commands-push', [forged])
      ).toThrow()
      expect(() => validateElectronEventPayload('comments-window:chat-commands', forged)).toThrow()
      expect(() =>
        validateElectronInvokeResult('comments-window:chat-commands-get', forged)
      ).toThrow()
    }
    expect(() =>
      validateElectronInvokeArgs('comments-window:chat-commands-push', [
        { ...summary, commands: Array.from({ length: 101 }, () => summary.commands[0]) }
      ])
    ).toThrow()
  })

  it('relays one `!name` for a live session, and answers the counts or the sentence why not', () => {
    const command = { requestId: 'r1', sessionId: 'live-1', name: 'go' }
    expect(validateElectronInvokeArgs('comments-window:chat-command', [command])).toEqual([command])
    expect(validateElectronEventPayload('comments-window:chat-command-request', command)).toEqual(
      command
    )
    for (const forged of [
      { ...command, name: 'GO' },
      { ...command, name: '!go' },
      { ...command, name: '' },
      { ...command, sessionId: '' },
      { ...command, requestId: '' },
      { ...command, reply: 'Because.' },
      { requestId: 'r1', name: 'go' }
    ]) {
      expect(() => validateElectronInvokeArgs('comments-window:chat-command', [forged])).toThrow()
    }
    const counts = { sent: 2, failed: 1 }
    expect(validateElectronInvokeResult('comments-window:chat-command', counts)).toEqual(counts)
    expect(() =>
      validateElectronInvokeResult('comments-window:chat-command', { sent: -1, failed: 0 })
    ).toThrow()
    const refused = { requestId: 'r1', ok: false, error: "Couldn't post the !go reply." }
    for (const resolution of [{ requestId: 'r1', ok: true, value: counts }, refused]) {
      expect(
        validateElectronInvokeArgs('comments-window:chat-command-result-push', [resolution])
      ).toEqual([resolution])
    }
    for (const resolution of [
      { requestId: 'r1', ok: true },
      { requestId: 'r1', ok: true, value: true },
      { requestId: 'r1', ok: false, error: '' },
      { requestId: 'r1', ok: true, value: counts, error: 'x' }
    ]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:chat-command-result-push', [resolution])
      ).toThrow()
    }
  })

  it('carries a bounded list of failed replies with a known platform', () => {
    expect(
      validateElectronInvokeArgs('comments-window:chat-command-failures-push', [[failure]])
    ).toEqual([[failure]])
    expect(validateElectronInvokeResult('comments-window:chat-command-failures-get', [])).toEqual(
      []
    )
    expect(
      validateElectronEventPayload('comments-window:chat-command-failures', [failure])
    ).toEqual([failure])
    for (const forged of [
      [{ ...failure, platform: 'myspace' }],
      [{ ...failure, command: '!go' }],
      [{ ...failure, reason: '' }],
      [{ ...failure, viewer: 'coder_x' }],
      Array.from({ length: 21 }, () => failure),
      failure,
      null
    ]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:chat-command-failures-push', [forged])
      ).toThrow()
      expect(() =>
        validateElectronEventPayload('comments-window:chat-command-failures', forged)
      ).toThrow()
    }
  })

  it('opens the section with nothing but a request id, and tells the main window with nothing', () => {
    expect(
      validateElectronInvokeArgs('comments-window:open-chat-commands', [{ requestId: 'open-1' }])
    ).toEqual([{ requestId: 'open-1' }])
    for (const forged of [{ requestId: '' }, { requestId: 'r', tab: 'setup' }, 'open', null]) {
      expect(() =>
        validateElectronInvokeArgs('comments-window:open-chat-commands', [forged])
      ).toThrow()
    }
    expect(validateElectronInvokeResult('comments-window:open-chat-commands', true)).toBe(true)
    expect(validateElectronEventPayload('livestream:open-chat-commands', undefined)).toBeUndefined()
    expect(() =>
      validateElectronEventPayload('livestream:open-chat-commands', { section: 'x' })
    ).toThrow()
  })

  it('lets the Stream Manager read and ask, and only Studio push and answer', () => {
    for (const channel of [
      'comments-window:chat-commands-get',
      'comments-window:chat-command',
      'comments-window:chat-command-failures-get',
      'comments-window:open-chat-commands'
    ] as const) {
      expect(roleCanInvokeChannel('comments', channel)).toBe(true)
      expect(roleCanInvokeChannel('main', channel)).toBe(true)
      for (const role of ['notes', 'captions'] as const) {
        expect(roleCanInvokeChannel(role, channel)).toBe(false)
      }
    }
    for (const channel of [
      'comments-window:chat-commands-push',
      'comments-window:chat-command-result-push',
      'comments-window:chat-command-failures-push'
    ] as const) {
      expect(roleCanInvokeChannel('comments', channel)).toBe(false)
      expect(roleCanInvokeChannel('main', channel)).toBe(true)
    }
  })

  it('relays a `!go` through the broker and returns the counts or the refusal', async () => {
    const broker = new CommentsCommandBroker(1_000)
    const posted = broker.request<{ sent: number; failed: number }>('r-go', () => true)
    expect(broker.resolve({ requestId: 'r-go', ok: true, value: { sent: 3, failed: 0 } })).toBe(
      true
    )
    await expect(posted).resolves.toEqual({ sent: 3, failed: 0 })
    const refused = broker.request('r-no', () => true)
    expect(
      broker.resolve({ requestId: 'r-no', ok: false, error: "Couldn't post the !go reply." })
    ).toBe(true)
    await expect(refused).rejects.toThrow("Couldn't post the !go reply.")
    expect(broker.pendingCount).toBe(0)
  })
})

describe('Stream Manager clip IPC (plan 199)', () => {
  const clip = {
    available: true,
    seconds: 30,
    longSeconds: 60,
    shortcutLabel: '⌥⌘C',
    longShortcutLabel: '⌥⌘M'
  }
  const context = { sessionId: 'session-1', available: true, clip }

  it('pushes both clip lengths and both keys in the marker context', () => {
    for (const payload of [
      context,
      { ...context, clip: { available: false, seconds: 30, longSeconds: 60, off: 'switch' } },
      null
    ]) {
      expect(validateElectronEventPayload('comments-window:marker-context', payload)).toEqual(
        payload
      )
      expect(validateElectronInvokeResult('comments-window:marker-context-get', payload)).toEqual(
        payload
      )
    }
    const { longSeconds: _longSeconds, ...withoutLong } = clip
    for (const forged of [
      { ...context, clip: withoutLong },
      { ...context, clip: { ...clip, longSeconds: '60' } },
      { ...context, clip: { ...clip, extra: true } }
    ]) {
      expect(() => validateElectronEventPayload('comments-window:marker-context', forged)).toThrow()
    }
  })

  it('pushes Hide screen’s state, refusal and key for the Stream Manager (plan 210 S8b)', () => {
    for (const screen of [
      { hidden: false, accelerator: 'Control+Alt+H' },
      { hidden: true },
      { hidden: false, unavailable: "Hide screen isn't available on this recording." }
    ]) {
      const payload = { ...context, screen }
      expect(validateElectronEventPayload('comments-window:marker-context', payload)).toEqual(
        payload
      )
      expect(validateElectronInvokeResult('comments-window:marker-context-get', payload)).toEqual(
        payload
      )
    }
    for (const screen of [{}, { hidden: 'yes' }, { hidden: true, reason: 'you' }]) {
      expect(() =>
        validateElectronEventPayload('comments-window:marker-context', { ...context, screen })
      ).toThrow()
    }
  })

  it('carries a clip length on the relay command, and none for the 30-second clip', () => {
    for (const command of [
      { requestId: 'r-30' },
      { requestId: 'r-60', seconds: 60 },
      { requestId: 'r-30n', seconds: 30 }
    ]) {
      expect(validateElectronInvokeArgs('comments-window:clip-mark', [command])).toEqual([command])
      expect(validateElectronEventPayload('comments-window:clip-mark-request', command)).toEqual(
        command
      )
    }
  })
})

it('admits saved scene key maps and rejects empty or oversized ids', () => {
  expect(() =>
    validateElectronInvokeArgs('global-shortcuts:set', [{ scenes: { figma: 'Control+F13' } }])
  ).not.toThrow()
  for (const id of ['', ' '.repeat(2), 'a'.repeat(129)]) {
    expect(() =>
      validateElectronInvokeArgs('global-shortcuts:set', [{ scenes: { [id]: 'Control+F13' } }])
    ).toThrow()
  }
})

it('delivers saved-scene actions through the validated global shortcut event', () => {
  expect(validateElectronEventPayload('global-shortcuts:triggered', 'scene:figma')).toBe(
    'scene:figma'
  )
  for (const value of ['scene:', `scene:${'a'.repeat(129)}`, 'unknown']) {
    expect(() => validateElectronEventPayload('global-shortcuts:triggered', value)).toThrow()
  }
})

describe('the person card relay (plan 225 C2)', () => {
  it('lets only the allowlisted community methods through', async () => {
    const { validateElectronInvokeArgs } = await import('./electron-ipc-contract')
    const ok = { requestId: 'r1', method: 'cohost.community.person', params: { personId: 'p1' } }
    expect(validateElectronInvokeArgs('comments-window:community', [ok])).toEqual([ok])
    expect(() =>
      validateElectronInvokeArgs('comments-window:community', [
        { ...ok, method: 'cohost.community.forgetAll' }
      ])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('comments-window:community', [{ ...ok, method: 'liveChat.send' }])
    ).toThrow()
    expect(() =>
      validateElectronInvokeArgs('comments-window:community', [{ ...ok, extra: 1 }])
    ).toThrow()
  })
})

it('requires complete observed PCM counters and rejects inspection payloads', () => {
  expect(validateElectronInvokeArgs('room-pcm:inspect', [])).toEqual([])
  expect(() => validateElectronInvokeArgs('room-pcm:inspect', [{ origin: 'guest' }])).toThrow()
  expect(() =>
    validateElectronInvokeResult('room-pcm:inspect', { sockets: 0, ipcRequests: 0, timers: 0 })
  ).toThrow()
  expect(() =>
    validateElectronInvokeResult('room-pcm:inspect', {
      nativeSources: NaN,
      sockets: 0,
      ipcRequests: 0,
      timers: 0
    })
  ).toThrow()
  expect(
    validateElectronInvokeResult('room-pcm:inspect', {
      nativeSources: 1,
      sockets: 1,
      ipcRequests: 1,
      timers: 1
    })
  ).toEqual({ nativeSources: 1, sockets: 1, ipcRequests: 1, timers: 1 })
})

it('admits only bounded frame-fixture commands and complete frame counters', () => {
  const command = {
    action: 'pull',
    generation: 2,
    role: 'host-camera-test',
    width: 640,
    height: 360,
    fps: 30,
    packing: 'rgb-left-alpha-right',
    serial: 4,
    release: { sequence: 1, surfaceEpoch: 1 }
  }
  expect(validateElectronInvokeArgs('room-frame:test', [command])).toEqual([command])
  for (const bad of [
    { ...command, width: 1920 },
    { ...command, role: 'host-camera', width: 641 },
    { ...command, role: 'host-camera', width: 640, height: 640 },
    { ...command, role: 'other' },
    { ...command, action: 'open' },
    { ...command, extra: true },
    { ...command, generation: 0 },
    { ...command, release: { sequence: -1, surfaceEpoch: 1 } }
  ])
    expect(() => validateElectronInvokeArgs('room-frame:test', [bad])).toThrow()
  expect(() =>
    validateElectronInvokeResult('room-frame:inspect', {
      nativeSources: 0,
      sockets: 0,
      ipcRequests: 0,
      timers: 0
    })
  ).toThrow()
  expect(() =>
    validateElectronInvokeResult('room-frame:test', {
      header: { width: 1288, height: 360 },
      pixels: new Uint8Array(4)
    })
  ).toThrow()
  expect(
    validateElectronInvokeResult('room-frame:test', {
      frame: null,
      reason: 'not-due',
      staleReleases: 0,
      leaseStalls: 0
    })
  ).toMatchObject({ reason: 'not-due' })
})

it('admits the processed camera only at an S10-valid logical size and gates its fixture events', () => {
  const command = {
    action: 'open',
    generation: 3,
    role: 'host-camera',
    width: 554,
    height: 414,
    fps: 30,
    packing: 'rgb-left-alpha-right',
    serial: 1
  }
  expect(validateElectronInvokeArgs('room-camera:processed', [command])).toEqual([command])
  for (const bad of [
    { ...command, width: 556, height: 416 },
    { ...command, fps: 60 },
    { ...command, role: 'host-camera-test' }
  ])
    expect(() => validateElectronInvokeArgs('room-camera:processed', [bad])).toThrow()
  expect(validateElectronInvokeArgs('room-camera:fixture', ['fixture-switch'])).toEqual([
    'fixture-switch'
  ])
  expect(() => validateElectronInvokeArgs('room-camera:fixture', ['fixture-delete'])).toThrow()
  const resources = {
    nativeSources: 1,
    nativeLeases: 0,
    sockets: 1,
    ipcRequests: 0,
    timers: 0,
    logicalWidth: 554,
    logicalHeight: 414,
    keptForRoom: true,
    lentToBrowserRoom: false,
    fixture: true
  }
  expect(validateElectronInvokeResult('room-camera:inspect', resources)).toEqual(resources)
  expect(() =>
    validateElectronInvokeResult('room-camera:inspect', { ...resources, logicalHeight: null })
  ).toThrow()
})
