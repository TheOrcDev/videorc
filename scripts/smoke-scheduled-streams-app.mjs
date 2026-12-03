#!/usr/bin/env node
import assert from 'node:assert/strict'
import { spawn, execFileSync } from 'node:child_process'
import { mkdirSync, copyFileSync } from 'node:fs'
import { tmpdir, homedir } from 'node:os'
import { join, basename, dirname } from 'node:path'
import { randomUUID } from 'node:crypto'
import { launchDevApp, smokeAppIsGpui } from './lib/app-launcher.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'
import { analyzeRecording, writeReports } from './lib/recording-analyzer.mjs'
import { resolveFinalRecordingPath } from './lib/final-recording-path.mjs'
import { startScheduledStreamsFixture } from './lib/scheduled-streams-fixture.mjs'
import { isDataApiPath, summarizeYouTubeAttempts } from './lib/fake-youtube-api.mjs'

import { createLiveServiceGpui } from './lib/live-service-gpui.mjs'
const gpui = smokeAppIsGpui()
let shot = 0
const native = createLiveServiceGpui(() => smoke, {
  afterAction: async (action) => {
    const result = await requestSmokeCommand(
      smoke,
      'capture-page',
      { name: `scheduled-${++shot}-${action}` },
      { timeoutMs }
    )
    const mirror = join(
      homedir(),
      '.local/share/ghostex/i',
      basename(dirname(directory)),
      'scheduled-streams'
    )
    mkdirSync(mirror, { recursive: true })
    copyFileSync(result.file, join(mirror, basename(result.file)))
  }
})
const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 180000)
const directory =
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? join(tmpdir(), `videorc-scheduling-${Date.now()}`)
mkdirSync(directory, { recursive: true })
const port = Number(process.env.VIDEORC_SMOKE_RTMP_PORT ?? 12945)
const fixture = await startScheduledStreamsFixture({ ingestUrl: `rtmp://127.0.0.1:${port}/live` })
let app, smoke, ws, listener
const wait = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds))
const evaluate = async (code) => {
  const response = await requestSmokeCommand(smoke, 'eval-js', { code }, { timeoutMs })
  return response?.result ?? response
}
const waitFor = async (fn, label) => {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (await fn()) return
    await wait(100)
  }
  const diagnostics = await (
    gpui
      ? native.state()
      : evaluate(
          'return ({scene:window.__videorcSmokeScenePresets?.state(),streaming:window.__videorcSmokeScenePresets?.streamingState()})'
        )
  ).catch(() => null)
  throw new Error(`Timed out waiting for ${label}; ${JSON.stringify(diagnostics)}`)
}
const openUpcoming = async () => {
  await requestSmokeCommand(smoke, 'open-tab', { tab: 'streaming' }, { timeoutMs })
  await waitFor(
    () =>
      gpui
        ? native.openUpcoming()
        : evaluate(
            `const tab=[...document.querySelectorAll('[role="tab"]')].find(item=>item.textContent==='Upcoming'); if(tab) tab.click(); return Boolean(tab)`
          ),
    'Upcoming tab mounted'
  )
  await waitFor(
    () =>
      gpui
        ? native.scheduledState().then((s) => !s.loading)
        : evaluate(
            'return Boolean(window.__videorcSmokeScheduledStreams && !window.__videorcSmokeScheduledStreams.state().loading)'
          ),
    'Upcoming provider actions'
  )
  console.log('[scheduling] Upcoming ready')
}
const launch = async () => {
  app = await launchDevApp({
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    timeoutMs,
    onLine: (line) => {
      if (/error|failed|ready|Compiling|Finished/.test(line))
        console.log(line.replace(/("(?:token|capability)"\s*:\s*")[^"]*/g, '$1[redacted]'))
    },
    env: {
      VIDEORC_SMOKE_OUTPUT_DIR: directory,
      VIDEORC_SMOKE_STATE_DIR: directory,
      VIDEORC_SMOKE_PRINT_BACKEND_READY: '1',
      VIDEORC_SMOKE_COMMAND_SERVER: '1',
      VIDEORC_SMOKE_PREVIEW_MOTION: '1',
      VIDEORC_NATIVE_PREVIEW_SURFACE: '1',
      // Scheduling is offered only when YouTube sign-in is configured; the
      // fixture API never sees these.
      VIDEORC_YOUTUBE_CLIENT_ID: 'scheduled-smoke-client-id',
      VIDEORC_YOUTUBE_CLIENT_SECRET: 'scheduled-smoke-client-secret',
      VIDEORC_SCHEDULED_STREAMS_SMOKE_URL: fixture.origin,
      // Include background viewers/profile reads in the same wire accounting.
      VIDEORC_YOUTUBE_API_BASE_URL: fixture.origin
    }
  })
  smoke = app.connections['preview-motion-ready']
  if (gpui) await native.send('main-window-set-bounds', { width: 1650, height: 962 })
  ws = await connectBackend(app.connections['backend-ready'], timeoutMs)
  await openUpcoming()
}
const get = (eventId) => request(ws, timeoutMs, 'scheduledStreams.get', { eventId })
// Clips re-arms its buffer-only session after each Stop (plan 199), so the
// ring may hold the session slot; only a take or a stream counts.
const assertNoTake = async () => {
  const status = await request(ws, timeoutMs, 'recording.status')
  assert.ok(
    status.state === 'idle' || status.replayOnly === true,
    `expected no take or stream, got ${status.state}`
  )
}
const action = async (name, eventId, fields = {}) => {
  console.log(`[scheduling] ${name}`)
  const event = await get(eventId)
  return gpui
    ? native.mutate(name, { eventId, expectedRevision: event.revision, ...fields })
    : evaluate(
        `return window.__videorcSmokeScheduledStreams.mutate(${JSON.stringify(name)}, ${JSON.stringify({ eventId, expectedRevision: event.revision, ...fields })})`
      )
}
const create = async (title, thumbnailAssetId) => {
  const id = randomUUID()
  const metadata = {
    title,
    description: `${title} description`,
    privacy: 'private',
    madeForKids: false,
    localStart: '2035-01-01T12:00',
    timeZone: 'Europe/Madrid',
    offsetChoice: null,
    thumbnailAssetId
  }
  await (gpui
    ? native.mutate('saveDraft', {
        eventId: id,
        expectedRevision: 0,
        accountId: 'scheduled-smoke-channel',
        metadata
      })
    : evaluate(
        `return window.__videorcSmokeScheduledStreams.mutate('saveDraft', ${JSON.stringify({ eventId: id, expectedRevision: 0, accountId: 'scheduled-smoke-channel', metadata })})`
      ))
  return id
}
try {
  await (async () => {
    await launch()
    const thumbnails = []
    for (const [index, color] of ['red', 'blue'].entries()) {
      const file = join(directory, `thumbnail-${index}.png`)
      execFileSync('ffmpeg', [
        '-y',
        '-loglevel',
        'error',
        '-f',
        'lavfi',
        '-i',
        `color=c=${color}:s=1280x720`,
        '-frames:v',
        '1',
        file
      ])
      thumbnails.push(
        await requestSmokeCommand(
          smoke,
          'import-smoke-scheduled-thumbnail',
          { path: file },
          { timeoutMs }
        )
      )
    }
    // Opening the real form has no provider side effect.
    await (gpui
      ? native.ui().click({ id: 'schedule-on-youtube' })
      : evaluate(
          `const button=[...document.querySelectorAll('button')].find(item=>item.textContent==='Schedule on YouTube'); button.click(); return true`
        ))
    assert.equal(fixture.events.size, 0)
    // videorc-kit's Input marks its outer InputBase presentational while the
    // inner gpui-base InputEditor uses a fixed element id, so address the
    // TextInput node inside its enclosing schedule-title field group.
    const gpuiTitleInput = { role: 'text-input', within: { id: 'schedule-title' } }
    await waitFor(
      () =>
        gpui
          ? native.exists(gpuiTitleInput)
          : evaluate(`return Boolean(document.querySelector('#schedule-title'))`),
      'schedule form'
    )
    await (gpui
      ? native
          .ui()
          .type(
            gpuiTitleInput,
            'A detailed upcoming livestream title with a long channel name and international guests'
          )
      : evaluate(
          `const title=document.querySelector('#schedule-title'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(title,'A detailed upcoming livestream title with a long channel name and international guests'); title.dispatchEvent(new Event('input',{bubbles:true})); return true`
        ))
    await (gpui
      ? native.openSelect({ id: 'schedule-account' })
      : evaluate(
          `const channel=document.querySelector('#schedule-channel');channel.focus();channel.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.options().then((v) => v.length > 0)
          : evaluate(`return Boolean(document.querySelector('[role="option"]'))`),
      'keyboard channel menu'
    )
    await (gpui
      ? native.pickFirst()
      : evaluate(`document.querySelector('[role="option"]').click();return true`))
    for (const theme of ['dark', 'light']) {
      await (gpui
        ? native.ui().setAppearance({ theme })
        : evaluate(
            // The D key is gated while a dialog is open (plan 174 A-2), so set the
            // theme the way another window would: next-themes follows storage events.
            `localStorage.setItem('videorc.theme', '${theme}'); window.dispatchEvent(new StorageEvent('storage', { key: 'videorc.theme', newValue: '${theme}' })); return true`
          ))
      await waitFor(
        () =>
          gpui
            ? native.send('ui-appearance', { theme }).then((s) => s.theme === theme)
            : evaluate(
                `return document.documentElement.classList.contains('dark')===${theme === 'dark'}`
              ),
        `${theme} theme`
      )
      await (gpui
        ? native.ui().waitFor({ name: 'Schedule on YouTube', role: 'dialog' })
        : evaluate(
            `await new Promise(resolve=>setTimeout(resolve,350)); await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))); return getComputedStyle(document.querySelector('[role="dialog"]')).backgroundColor`
          ))
      console.log(
        await requestSmokeCommand(
          smoke,
          'capture-page',
          { name: `scheduled-form-${theme}` },
          { timeoutMs }
        )
      )
    }
    if (!gpui) {
      await requestSmokeCommand(smoke, 'set-page-zoom', { factor: 2 }, { timeoutMs })
      await evaluate(
        `await new Promise(resolve=>setTimeout(resolve,350)); await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))); return true`
      )
      assert.equal(
        await evaluate(
          `const dialog=document.querySelector('[role="dialog"]').getBoundingClientRect();return dialog.top>=0&&dialog.bottom<=innerHeight`
        ),
        true,
        '200% dialog must fit the CSS viewport'
      )
      console.log(
        await requestSmokeCommand(
          smoke,
          'capture-page',
          { name: 'scheduled-form-200-percent' },
          { timeoutMs }
        )
      )
      const scrolling = await evaluate(
        `const dialog=document.querySelector('[role="dialog"]');const scroller=dialog.querySelector('[data-slot="dialog-body"]')??dialog.querySelector('[data-slot="scroll-area-viewport"]');const footer=dialog.querySelector('[data-slot="dialog-footer"]');const initial=scroller.scrollTop;scroller.scrollTop=scroller.scrollHeight;await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));const thumbnail=[...dialog.querySelectorAll('button')].find(button=>button.textContent==='Choose thumbnail…');return {initial,after:scroller.scrollTop,viewportHeight:scroller.clientHeight,viewportBottom:scroller.getBoundingClientRect().bottom,footerTop:footer.getBoundingClientRect().top,thumbnailBottom:thumbnail.getBoundingClientRect().bottom}`
      )
      assert.ok(scrolling.viewportHeight >= 64, '200% form must retain a usable scroll viewport')
      assert.ok(scrolling.after > scrolling.initial, '200% form must actually scroll')
      assert.ok(
        scrolling.viewportBottom <= scrolling.footerTop,
        'scroll viewport must not overlap footer'
      )
      assert.ok(
        scrolling.thumbnailBottom <= scrolling.viewportBottom,
        'bottom thumbnail field must be reachable'
      )
      console.log('[scheduling] 200% scroll geometry', scrolling)
      console.log(
        await requestSmokeCommand(
          smoke,
          'capture-page',
          { name: 'scheduled-form-200-percent-footer' },
          { timeoutMs }
        )
      )
      await requestSmokeCommand(smoke, 'set-page-zoom', { factor: 1 }, { timeoutMs })
    } else {
      console.log(
        '[scheduling] Electron-only subcheck: CSS 200% page zoom/DOM scroll geometry; GPUI has no browser page zoom. Native form behavior remains asserted below.'
      )
    }
    await (gpui
      ? native.ui().press('Escape')
      : evaluate(
          `document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true})); return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.textIncludes('Discard changes?')
          : evaluate(`return document.body.textContent.includes('Discard changes?')`),
      'dirty dismissal guard'
    )
    await (gpui
      ? native.ui().click({ name: 'Discard changes', role: 'button' })
      : evaluate(
          `const button=[...document.querySelectorAll('button')].find(button=>button.textContent==='Discard changes');button.click();return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.exists(gpuiTitleInput).then((found) => !found)
          : evaluate(`return !document.querySelector('#schedule-title')`),
      'form dismissal'
    )
    // Focus returns after the dialog unmounts, a frame later; an occluded
    // window can hold that frame back, so wait instead of reading at once.
    await waitFor(
      () =>
        gpui
          ? native.find({ id: 'schedule-on-youtube' }).then((e) => e?.focused === true)
          : evaluate(`return document.activeElement?.textContent === 'Schedule on YouTube'`),
      'focus restoration to Schedule on YouTube'
    )
    // X has its own form: its planned end is filled from the start, it keeps
    // replay, and YouTube's visibility never appears.
    await (gpui
      ? native.ui().click({ id: 'schedule-on-x' })
      : evaluate(
          `const button=[...document.querySelectorAll('button')].find(item=>item.textContent==='Schedule on X'); button.click(); return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.exists({ id: 'schedule-end' })
          : evaluate(`return Boolean(document.querySelector('#schedule-end'))`),
      'X schedule form'
    )
    assert.deepEqual(
      await (gpui
        ? Promise.all([
            native.ui().readText({ id: 'schedule-end' }),
            native.exists({ id: 'schedule-replay' }),
            native.exists({ id: 'schedule-privacy' })
          ]).then(([end, replay, visibility]) => ({ end: end !== '', replay, visibility }))
        : evaluate(
            `return {end:document.querySelector('#schedule-end').value!=='',replay:Boolean(document.querySelector('#schedule-replay')),visibility:Boolean(document.querySelector('#schedule-privacy'))}`
          )),
      { end: true, replay: true, visibility: false },
      'the X form carries X fields only'
    )
    console.log(
      await requestSmokeCommand(smoke, 'capture-page', { name: 'scheduled-form-x' }, { timeoutMs })
    )
    await (gpui
      ? native.ui().press('Escape')
      : evaluate(
          `document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true})); return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.exists({ id: 'schedule-end' }).then((found) => !found)
          : evaluate(`return !document.querySelector('#schedule-end')`),
      'X form dismissal'
    )
    if (process.argv.includes('--ui-only')) {
      console.log(
        gpui
          ? 'Scheduled stream UI smoke PASS: native themes, keyboard, dirty-dismiss, focus restoration and provider fields; browser zoom excluded.'
          : 'Scheduled stream UI smoke PASS: theme, 200% viewport, scroll, keyboard, dirty-dismiss and focus restoration.'
      )
      return
    }
    const first = await create('Scheduled smoke A', thumbnails[0].id)
    fixture.controls.failThumbnail = true
    await assert.rejects(action('schedule', first))
    const partial = await get(first)
    assert.equal(partial.thumbnailState, 'error')
    assert.ok(partial.watchUrl)
    fixture.controls.failThumbnail = false
    await action('schedule', first)
    assert.equal(fixture.events.size, 1)
    const second = await create('Scheduled smoke B', thumbnails[1].id)
    await action('schedule', second)
    const remoteId = (await get(first)).providerEventId
    const watchUrl = (await get(first)).watchUrl
    assert.equal(fixture.streams.size, 0)
    assert.ok(
      [...fixture.events.values()].every(
        (event) =>
          !event.contentDetails.enableAutoStart &&
          !event.contentDetails.enableAutoStop &&
          event.thumbnailBytes > 0
      )
    )
    ws.close()
    await app.stop()
    app = null
    await launch()
    assert.equal((await get(first)).watchUrl, watchUrl)
    const originalSecond = JSON.stringify(fixture.events.get((await get(second)).providerEventId))
    const saved = await get(first)
    await action('update', first, {
      metadata: { ...saved.requested, title: 'Edited after restart' }
    })
    assert.equal(
      JSON.stringify(fixture.events.get((await get(second)).providerEventId)),
      originalSecond
    )
    // Accepted creation with a lost response requires explicit adoption, never a second POST.
    const unknown = await create('Unknown create response', null)
    fixture.controls.loseCreateResponse = true
    await assert.rejects(action('schedule', unknown))
    const count = fixture.events.size
    await assert.rejects(action('schedule', unknown))
    assert.equal(fixture.events.size, count)
    const candidate = [...fixture.events.values()].find(
      (event) => event.snippet.title === 'Unknown create response'
    )
    await action('recover', unknown, { candidateId: candidate.id })
    await action('cancel', unknown)
    await action('cancel', second)
    assert.equal((await get(second)).lifecycle, 'canceled')
    // Crossing the advertised time has no publishing/start side effect.
    if (!gpui)
      await evaluate(
        `window.__scheduleOriginalNow=Date.now; Date.now=()=>new Date('2036-01-01').getTime(); return true`
      )
    await wait(600)
    await assertNoTake()
    assert.equal(fixture.calls.filter((call) => call.path.endsWith('/transition')).length, 0)
    if (!gpui)
      await evaluate(
        `Date.now=window.__scheduleOriginalNow; delete window.__scheduleOriginalNow; return true`
      )
    if (gpui)
      console.log(
        '[scheduling] Electron-only subcheck: renderer Date.now override; no host clock mutation. No-take/provider assertions above still run.'
      )
    // Select an OAuth destination in the actual StudioProvider and use its
    // confirmation/cancel/prepare/start/Stop flow end to end.
    console.log('[scheduling] Preparing the Studio scene')
    await requestSmokeCommand(smoke, 'enable-synthetic-source', { settleMs: 500 }, { timeoutMs })
    await requestSmokeCommand(smoke, 'select-camera-device', { settleMs: 500 }, { timeoutMs })
    const video = { preset: 'custom', width: 640, height: 360, fps: 30, bitrateKbps: 2000 }
    const stamp = new Date().toISOString()
    const target = {
      id: 'youtube',
      platform: 'youtube',
      label: 'Scheduled fixture',
      enabled: true,
      authMode: 'oauth',
      accountId: 'scheduled-smoke-channel',
      accountLabel: 'Local scheduling fixture',
      scheduledEventId: first,
      scheduledEventTitle: 'Edited after restart',
      scheduledPrivacy: 'private',
      serverUrl: '',
      streamKey: '',
      streamKeyPresent: false,
      outputPreset: 'custom',
      outputBitrateKbps: 2000,
      createdAt: stamp,
      updatedAt: stamp
    }
    await (gpui
      ? native
          .configure({
            video,
            recordEnabled: true,
            streamEnabled: true,
            streaming: {
              enabled: true,
              mode: 'single',
              targets: [target],
              enabledTargetIds: ['youtube'],
              defaultOutputPreset: 'custom',
              defaultBitrateKbps: 2000
            }
          })
          .then(() => native.layout({ layoutPreset: 'screen-only' }))
      : evaluate(
          `window.__videorcSmokeScenePresets.configure(${JSON.stringify({ video, recordEnabled: true, streamEnabled: true, streaming: { enabled: true, mode: 'single', targets: [target], enabledTargetIds: ['youtube'], defaultOutputPreset: 'custom', defaultBitrateKbps: 2000 } })}); window.__videorcSmokeScenePresets.layout({layoutPreset:'screen-only'}); return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.sceneReady()
          : evaluate(`return window.__videorcSmokeScenePresets.state().canSave`),
      'confirmed synthetic scene'
    )
    await waitFor(
      () =>
        gpui
          ? native.ready()
          : evaluate('return window.__videorcSmokeScenePresets.streamingState().canStart'),
      'Studio ready to start'
    )
    await (gpui
      ? native.goLive('open')
      : evaluate('await window.__videorcSmokeScenePresets.start(); return true'))
    await waitFor(
      () =>
        gpui
          ? native.confirmationOpen()
          : evaluate('return window.__videorcSmokeScenePresets.streamingState().confirmationOpen'),
      'Go Live confirmation'
    )
    await (gpui
      ? native.goLive('cancel')
      : evaluate('window.__videorcSmokeScenePresets.cancelGoLive(); return true'))
    assert.equal(fixture.events.get(remoteId).status.lifeCycleStatus, 'ready')
    assert.equal(fixture.streams.size, 0)
    const receivePath = join(directory, 'received.flv')
    listener = spawn(
      'ffmpeg',
      [
        '-y',
        '-hide_banner',
        '-loglevel',
        'info',
        '-listen',
        '1',
        '-i',
        `rtmp://127.0.0.1:${port}/live/scheduled-smoke`,
        '-c',
        'copy',
        '-f',
        'flv',
        receivePath
      ],
      { stdio: ['ignore', 'ignore', 'pipe'] }
    )
    let listenerError = ''
    listener.stderr.on('data', (bytes) => {
      const text = bytes.toString()
      listenerError += text
      if (/Input #0|Video:/.test(text))
        for (const stream of fixture.streams.values()) stream.status.streamStatus = 'active'
    })
    await wait(1000)
    assert.equal(listener.exitCode, null, listenerError)
    await (gpui
      ? native.goLive('open')
      : evaluate('await window.__videorcSmokeScenePresets.start(); return true'))
    await waitFor(
      () =>
        gpui
          ? native.confirmationOpen()
          : evaluate('return window.__videorcSmokeScenePresets.streamingState().confirmationOpen'),
      'second Go Live confirmation'
    )
    fixture.controls.loseStreamResponse = true
    await (gpui
      ? native.goLive('confirm')
      : evaluate('await window.__videorcSmokeScenePresets.confirmGoLive(); return true'))
    assert.equal((await get(first)).preparation.phase, 'creating-stream')
    assert.equal(fixture.streams.size, 1)
    await (gpui
      ? native.goLive('cancel')
      : evaluate('window.__videorcSmokeScenePresets.cancelGoLive();return true'))
    await openUpcoming()
    const ingestCandidates = await request(ws, timeoutMs, 'scheduledStreams.candidates', {
      eventId: first
    })
    assert.equal(ingestCandidates.length, 1)
    assert.equal(ingestCandidates[0].candidateKind, 'ingest')
    assert.ok(!JSON.stringify(ingestCandidates).includes('ingestionInfo'))
    await (gpui
      ? native.ui().click({ name: 'Recover', role: 'button' })
      : evaluate(
          `const button=[...document.querySelectorAll('button')].find(button=>button.textContent==='Recover');button.click();return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.exists({ name: 'Ingest stream to recover' })
          : evaluate(
              `return Boolean(document.querySelector('[aria-label="Ingest stream to recover"]'))`
            ),
      'explicit ingest recovery dialog'
    )
    await (gpui
      ? native.openSelect({ name: 'Ingest stream to recover' })
      : evaluate(
          `const select=document.querySelector('[aria-label="Ingest stream to recover"]');select.focus();select.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.options().then((v) => v.length > 0)
          : evaluate(`return Boolean(document.querySelector('[role="option"]'))`),
      'compatible owned ingest candidate'
    )
    await (gpui
      ? native.pickFirst()
      : evaluate(`document.querySelector('[role="option"]').click();return true`))
    await (gpui
      ? native.ui().click({ name: 'Use selected candidate', role: 'button' })
      : evaluate(
          `const button=[...document.querySelectorAll('button')].find(button=>button.textContent==='Use selected candidate');button.click();return true`
        ))
    await waitFor(async () => {
      const event = await get(first)
      return !event.preparation && event.operationState === 'idle'
    }, 'ingest recovery checkpoint')
    assert.equal((await get(first)).watchUrl, watchUrl)
    // Failure cleanup follows the production Google gate and clears this debug-only
    // account. Restore only the fixture connection, then use the real selection UI.
    await (gpui
      ? native.configure({
          streamEnabled: false,
          streaming: {
            enabled: false,
            enabledTargetIds: [],
            targets: [{ ...target, enabled: false }]
          }
        })
      : evaluate(
          `const current=window.__videorcSmokeScenePresets.streamingState().captureConfig; window.__videorcSmokeScenePresets.configure({streamEnabled:false,streaming:{...current.streaming,enabled:false,enabledTargetIds:[],targets:[${JSON.stringify({ ...target, enabled: false })}]}}); return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.enabled({ name: 'Use for Go Live…', role: 'button' })
          : evaluate(
              `return [...document.querySelectorAll('button')].some(button=>button.textContent==='Use for Go Live…' && !button.disabled)`
            ),
      'recovered event selectable'
    )
    await (gpui
      ? native.ui().click({ name: 'Use for Go Live…', role: 'button' })
      : evaluate(
          `const button=[...document.querySelectorAll('button')].find(button=>button.textContent==='Use for Go Live…' && !button.disabled);button.click();return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.exists({ name: 'Livestream destination' })
          : evaluate(
              `return Boolean(document.querySelector('[aria-label="Livestream destination"]'))`
            ),
      'saved event destination dialog'
    )
    await (gpui
      ? native.openSelect({ name: 'Livestream destination' })
      : evaluate(
          `const select=document.querySelector('[aria-label="Livestream destination"]');select.focus();select.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.options().then((v) => v.length > 0)
          : evaluate(`return Boolean(document.querySelector('[role="option"]'))`),
      'saved event destination option'
    )
    await (gpui
      ? native.pickFirst()
      : evaluate(`document.querySelector('[role="option"]').click();return true`))
    await (gpui
      ? native.ui().click({ name: 'Use saved event', role: 'button' })
      : evaluate(
          `const button=[...document.querySelectorAll('button')].find(button=>button.textContent==='Use saved event');button.click();return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native
              .goLive('state')
              .then(
                ({ captureConfig: c }) =>
                  c.streamEnabled &&
                  c.streaming.enabled &&
                  c.streaming.targets.some((t) => t.enabled && t.scheduledEventId === first)
              )
          : evaluate(
              `const config=window.__videorcSmokeScenePresets.streamingState().captureConfig;return config.streamEnabled && config.streaming.enabled && config.streaming.targets.some(target=>target.enabled && target.scheduledEventId===${JSON.stringify(first)})`
            ),
      'saved selection enabled streaming and target'
    )
    await waitFor(
      () =>
        gpui
          ? native.ready()
          : evaluate('return window.__videorcSmokeScenePresets.streamingState().canStart'),
      'recovered Studio output path ready'
    )
    await (gpui
      ? native.goLive('open')
      : evaluate('await window.__videorcSmokeScenePresets.start();return true'))
    await waitFor(
      () =>
        gpui
          ? native.confirmationOpen()
          : evaluate('return window.__videorcSmokeScenePresets.streamingState().confirmationOpen'),
      'recovered Go Live confirmation'
    )
    await (gpui
      ? native.goLive('confirm')
      : evaluate('await window.__videorcSmokeScenePresets.confirmGoLive(); return true'))
    await waitFor(
      async () => fixture.events.get(remoteId).status.lifeCycleStatus === 'live',
      'same scheduled event live'
    )
    const started = await request(ws, timeoutMs, 'recording.status')
    assert.equal(fixture.streams.size, 1)
    await wait(3000)
    await (gpui
      ? native.stop()
      : evaluate('await window.__videorcSmokeScenePresets.stop(); return true'))
    await waitFor(
      async () => (await get(first)).lifecycle === 'completed',
      'provider-confirmed completion'
    )
    const stopped = await request(ws, timeoutMs, 'recording.status')
    assert.equal(fixture.events.get(remoteId).status.lifeCycleStatus, 'complete')
    const path = await resolveFinalRecordingPath({ started, stopped, timeoutMs })
    await waitFor(async () => listener.exitCode !== null, 'RTMP receiver finalization')
    for (const artifact of [path, receivePath]) {
      const report = await analyzeRecording(artifact, {
        ffmpegPath: 'ffmpeg',
        ffprobePath: 'ffprobe',
        intendedFps: 30,
        expectAudio: false,
        gates: { requireMotion: false, avSyncTargetMs: Infinity, avSyncHardFailMs: Infinity }
      })
      assert.ok(report.verdict.pass, report.verdict.failures.join('; '))
      console.log(`Scheduled stream artifact: ${writeReports(report).mdPath}`)
    }
    assert.equal(
      fixture.calls.filter(
        (call) => call.method === 'POST' && call.path === '/youtube/v3/liveBroadcasts'
      ).length,
      3
    )
    assert.deepEqual(
      fixture.calls.filter((call) => call.path.endsWith('/transition')).map((call) => call.id),
      [remoteId, remoteId]
    )
    // X: the same scheduler, second provider. A saved X broadcast owns a
    // dedicated source and goes live through its schedule, never through the
    // instant create+publish pair.
    console.log('[scheduling] X leg')
    const xId = randomUUID()
    await (gpui
      ? native.mutate('saveDraft', {
          eventId: xId,
          expectedRevision: 0,
          provider: 'x',
          accountId: 'scheduled-smoke-x',
          metadata: {
            title: 'Scheduled X smoke',
            description: 'X description',
            privacy: 'private',
            madeForKids: false,
            localStart: '2035-01-01T12:00',
            timeZone: 'Europe/Madrid',
            offsetChoice: null,
            thumbnailAssetId: thumbnails[1].id,
            plannedEndLocal: '2035-01-01T13:00',
            availableForReplay: false
          }
        })
      : evaluate(
          `return window.__videorcSmokeScheduledStreams.mutate('saveDraft', ${JSON.stringify({
            eventId: xId,
            expectedRevision: 0,
            provider: 'x',
            accountId: 'scheduled-smoke-x',
            metadata: {
              title: 'Scheduled X smoke',
              description: 'X description',
              privacy: 'private',
              madeForKids: false,
              localStart: '2035-01-01T12:00',
              timeZone: 'Europe/Madrid',
              offsetChoice: null,
              thumbnailAssetId: thumbnails[1].id,
              plannedEndLocal: '2035-01-01T13:00',
              availableForReplay: false
            }
          })})`
        ))
    await action('schedule', xId)
    const xEvent = await get(xId)
    assert.equal(xEvent.provider, 'x')
    assert.equal(xEvent.lifecycle, 'scheduled')
    assert.equal(xEvent.thumbnailState, 'uploaded')
    assert.ok(xEvent.watchUrl.startsWith('https://x.com/i/broadcasts/'))
    assert.equal(fixture.xSources.size, 1)
    const xSource = [...fixture.xSources.values()][0]
    assert.ok(xSource.name.startsWith('Videorc Scheduled '))
    const xSchedule = fixture.xSchedules.get(xEvent.providerEventId)
    assert.equal(xSchedule.manual_publish, true)
    assert.equal(xSchedule.source_id, xSource.id)
    assert.equal(xSchedule.scheduled_start_ms, String(Date.UTC(2035, 0, 1, 11, 0)))
    assert.equal(xSchedule.scheduled_end_ms, String(Date.UTC(2035, 0, 1, 12, 0)))
    assert.ok(/^\d+$/.test(xSchedule.thumbnail_media_id))
    await action('update', xId, {
      metadata: { ...xEvent.requested, title: 'Scheduled X smoke edited' }
    })
    // YouTube and X keep separate sections in Upcoming; keep a picture of both.
    console.log(
      await requestSmokeCommand(
        smoke,
        'capture-page',
        { name: 'scheduled-upcoming-platforms' },
        { timeoutMs }
      )
    )
    const xEdited = fixture.xSchedules.get(xEvent.providerEventId)
    assert.equal(xEdited.title, 'Scheduled X smoke edited')
    assert.equal(xEdited.manual_publish, true)
    assert.equal(xEdited.thumbnail_media_id, xSchedule.thumbnail_media_id)
    assert.equal(xEdited.scheduled_end_ms, xSchedule.scheduled_end_ms)
    const xTarget = {
      id: 'x',
      platform: 'x',
      label: 'Scheduled X fixture',
      enabled: true,
      authMode: 'oauth',
      accountId: 'scheduled-smoke-x',
      accountLabel: 'Local X scheduling fixture',
      scheduledEventId: xId,
      scheduledEventTitle: 'Scheduled X smoke edited',
      serverUrl: '',
      streamKey: '',
      streamKeyPresent: false,
      outputPreset: 'custom',
      outputBitrateKbps: 2000,
      createdAt: stamp,
      updatedAt: stamp
    }
    await (gpui
      ? native.configure({
          video,
          recordEnabled: true,
          streamEnabled: true,
          streaming: {
            enabled: true,
            mode: 'single',
            targets: [xTarget],
            enabledTargetIds: ['x'],
            defaultOutputPreset: 'custom',
            defaultBitrateKbps: 2000
          }
        })
      : evaluate(
          `window.__videorcSmokeScenePresets.configure(${JSON.stringify({ video, recordEnabled: true, streamEnabled: true, streaming: { enabled: true, mode: 'single', targets: [xTarget], enabledTargetIds: ['x'], defaultOutputPreset: 'custom', defaultBitrateKbps: 2000 } })}); return true`
        ))
    await waitFor(
      () =>
        gpui
          ? native.ready()
          : evaluate('return window.__videorcSmokeScenePresets.streamingState().canStart'),
      'X Studio ready to start'
    )
    const xReceivePath = join(directory, 'received-x.flv')
    listener = spawn(
      'ffmpeg',
      [
        '-y',
        '-hide_banner',
        '-loglevel',
        'info',
        '-listen',
        '1',
        '-i',
        `rtmp://127.0.0.1:${port}/live/scheduled-smoke-x`,
        '-c',
        'copy',
        '-f',
        'flv',
        xReceivePath
      ],
      { stdio: ['ignore', 'ignore', 'pipe'] }
    )
    listener.stderr.on('data', (bytes) => {
      if (/Input #0|Video:/.test(bytes.toString())) fixture.controls.xSourceActive = true
    })
    await wait(1000)
    assert.equal(listener.exitCode, null)
    await (gpui
      ? native.goLive('open')
      : evaluate('await window.__videorcSmokeScenePresets.start(); return true'))
    await waitFor(
      () =>
        gpui
          ? native.confirmationOpen()
          : evaluate('return window.__videorcSmokeScenePresets.streamingState().confirmationOpen'),
      'X Go Live confirmation'
    )
    await (gpui
      ? native.goLive('confirm')
      : evaluate('await window.__videorcSmokeScenePresets.confirmGoLive(); return true'))
    await waitFor(
      async () => fixture.xSchedules.get(xEvent.providerEventId).state === 'Running',
      'scheduled X broadcast live'
    )
    const xStarted = await request(ws, timeoutMs, 'recording.status')
    await wait(3000)
    await (gpui
      ? native.stop()
      : evaluate('await window.__videorcSmokeScenePresets.stop(); return true'))
    await waitFor(
      async () => (await get(xId)).lifecycle === 'completed',
      'X provider-confirmed completion'
    )
    const xStopped = await request(ws, timeoutMs, 'recording.status')
    assert.equal(fixture.xSchedules.get(xEvent.providerEventId).state, 'Ended')
    assert.equal(fixture.xSources.size, 0, 'completed schedule releases its source')
    assert.equal(
      fixture.calls.filter((call) => call.method === 'POST' && call.path === '/2/broadcasts')
        .length,
      0,
      'no instant X broadcast was created'
    )
    assert.equal(fixture.calls.filter((call) => call.path.endsWith('/live')).length, 1)
    const xPath = await resolveFinalRecordingPath({
      started: xStarted,
      stopped: xStopped,
      timeoutMs
    })
    await waitFor(async () => listener.exitCode !== null, 'X RTMP receiver finalization')
    for (const artifact of [xPath, xReceivePath]) {
      const report = await analyzeRecording(artifact, {
        ffmpegPath: 'ffmpeg',
        ffprobePath: 'ffprobe',
        intendedFps: 30,
        expectAudio: false,
        gates: { requireMotion: false, avSyncTargetMs: Infinity, avSyncHardFailMs: Infinity }
      })
      assert.ok(report.verdict.pass, report.verdict.failures.join('; '))
      console.log(`Scheduled X artifact: ${writeReports(report).mdPath}`)
    }
    await assertNoTake()
    const stoppedChat = await request(ws, timeoutMs, 'liveChat.stop', {})
    assert.equal(
      stoppedChat.sessionId ?? null,
      null,
      'viewer/chat owners stop before accounting snapshot'
    )
    assert.ok(
      fixture.calls.every((call) => call.path.startsWith('/2/') || isDataApiPath(call.path)),
      'every fixture attempt uses a recognized provider API root'
    )
    assert.ok(
      fixture.calls.some((call) => call.path === '/youtube/v3/videos'),
      'scheduled viewer polling uses the versioned YouTube API path'
    )
    const quota = await request(ws, timeoutMs, 'youtube.quota.status', {})
    const usage = summarizeYouTubeAttempts(fixture.calls)
    assert.equal(usage.unknown, 0, 'all scheduled YouTube methods have explicit costs')
    assert.equal(
      quota.budget.units,
      usage.estimatedUnits,
      'persisted usage matches every captured scheduled attempt across restart'
    )
    console.log(
      `Scheduled YouTube accounting: ${usage.calls} attempts, ${usage.estimatedUnits} estimated units`
    )
    console.log(
      'Scheduled streams smoke PASS: durable events, thumbnails, restart, recovery, cancellation, manual exact-ID start (YouTube and X) and final media artifacts.'
    )
  })()
} finally {
  ws?.close()
  if (listener && listener.exitCode === null) {
    listener.kill('SIGTERM')
    await wait(1000)
    if (listener.exitCode === null) {
      listener.kill('SIGKILL')
      await new Promise((resolve) => listener.once('exit', resolve))
    }
  }
  await app?.stop()
  await fixture.close()
}
