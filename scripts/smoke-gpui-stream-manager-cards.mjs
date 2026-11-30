#!/usr/bin/env node
// Sidekick's cards in the GPUI Stream Manager, on the real app (plan 260
// Phase 3, parity P992 to P1000).
//
//   pnpm smoke:gpui-stream-manager-cards
//
// Launches the real GPUI app and its debug backend against an isolated profile
// and local fakes (the co-host tick, the caption service with scripted
// realtime finals, the AI capabilities and the desktop service flags), drives
// the fake chat lanes and the scripted voice, and proves on the Stream
// Manager's own window, in dark and light:
//
//   A. Suggest mode: a first-time chatter's welcome waits as a "wants to post"
//      card ("Greeting · posts as you · to Twitch"), shot in both looks. ↵
//      sends the newest card (the engine says `sent`), Esc dismisses the next
//      (`dismissed`), and nothing reaches chat that no card answered.
//   B. Voice: "highlight the comment from coders" fits two comments, so the
//      chooser opens (shot); the key 2 picks the second.
//   C. Voice: "highlight the comment from quinn X" (the flagged one) asks "Show this comment
//      on stream?" (shot); its Show button answers it.
//   D. Voice: "remove it from our chat" asks before it removes (shot): Esc
//      cancels (the operation reads `cancelled`), the same words again and ↵
//      removes it (`removed`).
//
// Shots are the Stream Manager's window (`capture-page`), never the screen,
// kept in the output directory. The run takes the app-run lock; fake data
// only, no account, no network. The waits mirror the engine's own clocks
// (proposed cards leave after 45 s, a command card after 20 s).

import { chmodSync, existsSync, mkdirSync, mkdtempSync, statSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { randomUUID } from 'node:crypto'

import { launchDevApp, prebuildDevBackend, smokeAppIsGpui } from './lib/app-launcher.mjs'
import { requireAppRunLock } from './lib/app-run-lock.mjs'
import { startCaptionAudioPump } from './lib/cohost-caption-audio.mjs'
import { startFakeApiRouter } from './lib/fake-api-router.mjs'
import { BUDDY_COMMAND_FINALS, startFakeCaptionService } from './lib/fake-caption-service.mjs'
import {
  COHOST_SPOTLIGHT_PATH,
  COHOST_TICK_PATH,
  startFakeCohostService
} from './lib/fake-cohost-service.mjs'
import { startFakeTranscriptService } from './lib/fake-transcript-service.mjs'
import { removeProfileDir } from './lib/profile-dir-removal.mjs'
import { requestSmokeCommand } from './lib/smoke-command-client.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'

// This smoke is the GPUI app's: no shell has to say so.
process.env.VIDEORC_APP ||= 'gpui'

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 900_000)
const COMMAND_DEADLINE_MS = 8_000
const LOOKS = ['dark', 'light']
const WINDOW = 'stream-manager'
const BOUNDS = { x: 120, y: 80, width: 1100, height: 700 }
const FLAG_MARKER = '#2'

const outputDirectory =
  process.env.VIDEORC_SMOKE_OUTPUT_DIR ?? mkdtempSync(join(tmpdir(), 'videorc-gpui-sm-cards-'))
const stateRoot = join(outputDirectory, 'state')
// The GPUI app keeps its data in the user-data folder (as the talk-show smoke).
const userDataDir = join(stateRoot, 'user-data')
const appDataDir = userDataDir
const smokeSessionToken = `sm-cards-session-${randomUUID()}`
// No colons: message ids are `<session>:<platform>:<target>:<provider id>`.
const sessionId = `sm-cards-${Date.now()}`

// One comment each: "coders" fits two (#0 coders_x, #1 coders_y), so the chooser
// opens; #2 is quinn_x's, flagged by the fake tick, so naming quinn_x asks
// before it goes on stream, and "this one" is the comment a removal means.
const LANE = {
  platform: 'twitch',
  targetId: 'sm-cards-main',
  count: 3,
  intervalMs: 250,
  send: 'sent',
  authors: ['coders_x', 'coders_y', 'quinn_x']
}

const startedAt = Date.now()
const results = []
const shots = []
const log = (label) =>
  console.log(`[sm-cards +${((Date.now() - startedAt) / 1000).toFixed(1)}s] ${label}`)
const pass = (label) => {
  results.push(label)
  log(`PASS ${label}`)
}

let fakeCohost = null
let captionFake = null
let capabilities = null
let serviceFlags = null
let router = null
let launched = null
let pump = null
let lock = null
let exitCode = 1

try {
  if (!smokeAppIsGpui())
    throw new Error('smoke:gpui-stream-manager-cards requires VIDEORC_APP=gpui.')
  if (process.platform !== 'darwin') {
    console.log('SKIP: the window shots need macOS window capture (#2142).')
    process.exit(0)
  }
  mkdirSync(appDataDir, { recursive: true })
  mkdirSync(userDataDir, { recursive: true })
  const secretsPath = join(appDataDir, 'videorc-secrets.json')
  writeFileSync(
    secretsPath,
    JSON.stringify({ 'account:videorc:session': smokeSessionToken }, null, 2)
  )
  chmodSync(secretsPath, 0o600)

  fakeCohost = await startFakeCohostService({
    smokeSessionToken,
    flagMarker: FLAG_MARKER,
    // High: a voice highlight of the flagged comment asks "show it anyway?".
    flagSeverity: 'high'
  })
  captionFake = await startFakeCaptionService({
    smokeSessionToken,
    smokeRealtimeToken: `sm-cards-realtime-${randomUUID()}`,
    autoTranscript: false
  })
  capabilities = await startFakeTranscriptService({ smokeSessionToken })
  serviceFlags = await startServiceFlagsServer({ version: 1 })
  router = await startFakeApiRouter({
    routes: [
      { prefix: COHOST_TICK_PATH, origin: fakeCohost.httpOrigin },
      { prefix: COHOST_SPOTLIGHT_PATH, origin: fakeCohost.httpOrigin },
      { prefix: '/api/ai/cohost/' + 'command', origin: captionFake.httpOrigin },
      { prefix: '/api/ai/captions/', origin: captionFake.httpOrigin },
      { prefix: '/api/ai/capabilities', origin: capabilities.httpOrigin },
      { prefix: '/api/desktop/service-flags', origin: serviceFlags.httpOrigin }
    ],
    fallback: fakeCohost.httpOrigin
  })

  const appEnv = {
    VIDEORC_APP: 'gpui',
    VIDEORC_API_BASE_URL: router.httpOrigin,
    VIDEORC_ENABLE_SMOKE_RPC: '1',
    // Debug-only caption seam: captions run without a microphone and take
    // injected audio (never in release).
    VIDEORC_CAPTION_CONTRACT_TEST: '1',
    VIDEORC_CAPTION_CONTRACT_ALLOW_IDLE: '1',
    VIDEORC_DISABLE_AUTO_PREVIEW: '1',
    VIDEORC_DISABLE_BACKEND_REAP: '1',
    VIDEORC_SMOKE_COMMAND_SERVER: '1',
    // The app publishes the renderer-scoped backend credential only on ask
    // (never the admin one: debug RPCs go through `backend-debug-rpc`).
    VIDEORC_SMOKE_PRINT_BACKEND_READY: '1',
    VIDEORC_SMOKE_OUTPUT_DIR: outputDirectory,
    VIDEORC_SMOKE_STATE_DIR: stateRoot,
    VIDEORC_APP_DATA_DIR: appDataDir,
    VIDEORC_USER_DATA_DIR: userDataDir,
    VIDEORC_SECRETS_PATH: secretsPath,
    VIDEORC_DATABASE_PATH: join(appDataDir, 'videorc.sqlite3')
  }
  const prebuildFailure = await prebuildDevBackend({
    env: { ...process.env, ...appEnv },
    onLine: log
  })
  if (prebuildFailure) throw new Error(prebuildFailure)
  // Built; from here the run drives the app, and only one such run at a time.
  lock = await requireAppRunLock({
    lane: 'gpui-stream-manager-cards',
    onWait: (owner) => log(`waiting for the app-run lock held by ${owner?.lane ?? 'another run'}`)
  })

  log('launching the GPUI app')
  launched = await launchDevApp({
    timeoutMs,
    requiredMarkers: ['backend-ready', 'preview-motion-ready'],
    env: appEnv,
    skipPrebuild: true,
    onLine: (line) => {
      if (process.env.VIDEORC_SMOKE_VERBOSE === '1') console.log(line)
    }
  })
  const ready = launched.connections['backend-ready']
  const smoke = launched.connections['preview-motion-ready']
  const ws = await connectBackend(ready, timeoutMs)
  const events = collectEvents(ws)
  const command = (name, params = {}, opts = {}) =>
    requestSmokeCommand(smoke, name, params, { timeoutMs: opts.timeoutMs ?? 20_000 })
  // The caption audio seam is on the debug allowlist: the app sends it with
  // its own admin credential, so no admin socket leaves the app.
  let debugRpcFailure = null
  const debugRpc = (_socket, ms, method, params) =>
    command('backend-debug-rpc', { method, params, timeoutMs: ms }).catch((error) => {
      debugRpcFailure = String(error?.message ?? error)
      throw error
    })

  // The Stream Manager, wide enough for Chat and the Sidekick pane side by
  // side. No ⌘J: it would focus Sidekick's list, which keeps ↵ for itself. A
  // new card brings its pane forward without taking the keyboard.
  await command('comments-window-open')
  await command('comments-window-set-bounds', BOUNDS)
  await sleep(800)
  const key = (name, modifiers = []) => command('ui-key', { window: WINDOW, key: name, modifiers })

  const shoot = async (name) => {
    for (const look of LOOKS) {
      await command('ui-appearance', { theme: look })
      await sleep(700)
      const shot = await command('capture-page', { name: `${name}-${look}`, window: WINDOW })
      expect(
        typeof shot?.file === 'string' && existsSync(shot.file) && statSync(shot.file).size > 0,
        `capture ${name} ${look}: no file ${JSON.stringify(shot)}`
      )
      shots.push(shot.file)
      log(`shot ${name} ${look} -> ${shot.file}`)
    }
  }
  const stateAfter = (since, predicate, label, deadline = COMMAND_DEADLINE_MS) =>
    waitForEvent(
      events,
      'cohost.state',
      (state) => state.sessionId === sessionId && predicate(state),
      label,
      deadline,
      since
    )
  const treeHas = async (text) => {
    const answer = await command('ui-find', { window: WINDOW, label: text, timeoutMs: 8_000 })
    return Boolean(answer?.element)
  }

  // --- A. Suggest mode: a welcome waits as a card ------------------------------------
  log('A: Suggest mode, the chat session and Sidekick')
  const current = await request(ws, timeoutMs, 'cohost.settings.get', {})
  await request(ws, timeoutMs, 'cohost.settings.set', {
    enabled: true,
    listen: true,
    autoHighlight: false,
    voiceHighlight: false,
    wakeWordRequired: false,
    removeConfirm: 'confirm',
    autoChat: { ...current.autoChat, talk: 'suggest' }
  })
  await request(ws, timeoutMs, 'liveChat.start', {
    sessionId,
    destinations: [
      { platform: LANE.platform, targetId: LANE.targetId, read: 'ready', write: 'ready' }
    ],
    fakes: [LANE]
  })
  await request(ws, timeoutMs, 'captions.start', { language: 'en' })
  const cardsSince = Date.now()
  const started = await request(ws, timeoutMs, 'cohost.start', {
    sessionId,
    consentToProcessChat: true,
    streamTitle: 'Stream Manager cards smoke'
  })
  expect(started.status === 'listening', `cohost.start did not listen: ${JSON.stringify(started)}`)
  // Captions need audio from the start (an idle caption session times out), so
  // the pump runs through the card steps too, as the buddy-commands smoke does.
  pump = startCaptionAudioPump({ ws, request: debugRpc, captionFake })
  const proposed = await stateAfter(
    cardsSince,
    (state) => (state.utterances ?? []).some((utterance) => utterance.status === 'proposed'),
    'a proposed welcome card',
    30_000
  )
  const cards = proposed.payload.utterances.filter((utterance) => utterance.status === 'proposed')
  expect(cards.length >= 1, 'no proposed card')
  expect(
    await treeHas('Greeting · posts as you · to Twitch'),
    'the card is not drawn in the Stream Manager'
  )
  await shoot('sidekick-post-card')
  // ↵ sends the newest card (a newer one may have arrived since the state
  // above: read the latest at the press); the engine says so, and only then.
  const newestProposed = () => {
    const last = [...events.list].reverse().find((entry) => entry.event === 'cohost.state')
    return (last?.payload?.utterances ?? []).filter((u) => u.status === 'proposed').at(-1)
  }
  const newest = newestProposed() ?? cards.at(-1)
  const sentSince = Date.now()
  await key('Enter')
  await stateAfter(
    sentSince,
    (state) => (state.utterances ?? []).some((u) => u.id === newest.id && u.status === 'sent'),
    `the newest card ${newest.id} sent by Enter`
  )
  pass(`A post card: shot in both looks; Enter sent "${newest.id}"`)
  // Esc dismisses the card still waiting (the next one is proposed within the
  // engine's own pass; a card lasts 45 s).
  const waiting = await stateAfter(
    sentSince,
    (state) => (state.utterances ?? []).some((u) => u.status === 'proposed'),
    'a second proposed card to dismiss',
    30_000
  )
  // Esc goes to the NEWEST proposed card (as Electron's keys do), and a newer
  // one may have arrived since the state above: read the latest at the press.
  const nextCard =
    newestProposed() ?? waiting.payload.utterances.filter((u) => u.status === 'proposed').at(-1)
  const dismissSince = Date.now()
  await key('Escape')
  await stateAfter(
    dismissSince,
    (state) =>
      (state.utterances ?? []).some((u) => u.id === nextCard.id && u.status === 'dismissed'),
    `card ${nextCard.id} (the newest proposed) dismissed by Esc`
  )
  pass('A post card: Esc dismissed the next one')

  // --- the voice: captions fed by the audio pump -------------------------------------
  const chat = await waitUntil(
    () => {
      const rows = laneMessages(events)
      return rows.length >= LANE.count ? rows : null
    },
    20_000,
    'every scripted chat message'
  )
  const flagged = chat.find((message) => message.id.endsWith(':fake-2'))
  expect(flagged?.authorName === 'quinn_x', 'the flagged comment is not quinn_x')
  await stateAfter(
    0,
    (state) => state.flags?.some((flag) => flag.messageId === flagged.id),
    'the tick flagging the marker comment',
    45_000
  )
  try {
    await waitUntil(
      () => captionFake.state.audioAppends > 0,
      60_000,
      `caption audio reaching the fake realtime service (fake state: ${JSON.stringify({ audioAppends: captionFake.state.audioAppends, realtimeClients: captionFake.state.realtimeClients })}; last debug RPC failure: ${debugRpcFailure})`
    )

    // --- B. The chooser -------------------------------------------------------------
    log('B: "highlight the comment from coders" fits two comments')
    const chooserSince = Date.now()
    await say(events, captionFake, ['Sidekick, highlight the comment from coders.'])
    const chooser = await stateAfter(
      chooserSince,
      (state) => state.command?.status === 'ambiguous',
      'the chooser'
    )
    expect(
      chooser.payload.command.candidates.length === 2,
      'the chooser should offer both comments'
    )
    expect(await treeHas(chooser.payload.command.message), 'the chooser is not drawn')
    await shoot('sidekick-chooser')
    const pickSince = Date.now()
    await key('2')
    await stateAfter(
      pickSince,
      (state) => state.command?.status !== 'ambiguous',
      'the pick closing the chooser'
    )
    pass('B chooser: shot in both looks; the key 2 picked a comment')

    // --- C. A flagged highlight asks first ----------------------------------------------
    log('C: "highlight the comment from quinn X" (the flagged one)')
    const showSince = Date.now()
    await say(events, captionFake, ['Sidekick, highlight the comment from quinn X.'])
    const confirmCard = await stateAfter(
      showSince,
      (state) => state.command?.status === 'confirm' && state.command.kind === 'highlight',
      'the "show it anyway?" card'
    )
    expect(await treeHas(confirmCard.payload.command.message), 'the confirm card is not drawn')
    await shoot('sidekick-show-confirm')
    const confirmSince = Date.now()
    await command('ui-click', { window: WINDOW, label: 'Show', timeoutMs: 8_000 })
    await stateAfter(
      confirmSince,
      (state) => state.command?.status !== 'confirm',
      'Show answering the card'
    )
    pass('C flagged highlight: shot in both looks; the Show button answered it')

    // --- D. A voice removal asks before it removes --------------------------------------
    log('D: "remove it from our chat": Esc cancels, then Enter removes')
    const removeSince = Date.now()
    await say(events, captionFake, BUDDY_COMMAND_FINALS.removeThisOne)
    const card = await stateAfter(
      removeSince,
      (state) =>
        state.command?.kind === 'remove' &&
        state.command.status === 'confirm' &&
        Boolean(state.command.operationId),
      'the removal card'
    )
    const operationId = card.payload.command.operationId
    expect(await treeHas('Remove from chat?'), 'the removal card is not drawn')
    await shoot('sidekick-removal')
    const cancelSince = Date.now()
    await key('Escape')
    await waitForEvent(
      events,
      'liveChat.moderationOperation',
      (operation) => operation.operationId === operationId && operation.phase === 'cancelled',
      'Esc cancelling the removal',
      COMMAND_DEADLINE_MS
    )
    await stateAfter(
      cancelSince,
      (state) => state.command?.status === 'cancelled',
      'cohost noting the cancelled removal'
    )
    pass('D removal: shot in both looks; Esc kept the message (cancelled)')
    // Wait out the voice detector's 10 s same-command dedupe window (`COMMAND_DEDUPE`)
    // before repeating the identical removal phrase.
    const dedupeWaitMs = Math.max(0, 10_500 - (Date.now() - removeSince))
    if (dedupeWaitMs > 0) await sleep(dedupeWaitMs)
    const again = Date.now()
    await say(events, captionFake, BUDDY_COMMAND_FINALS.removeThisOne)
    const second = await stateAfter(
      again,
      (state) =>
        state.command?.kind === 'remove' &&
        state.command.status === 'confirm' &&
        Boolean(state.command.operationId) &&
        state.command.operationId !== operationId,
      'the second removal card'
    )
    await key('Enter')
    await waitForEvent(
      events,
      'liveChat.moderationOperation',
      (operation) =>
        operation.operationId === second.payload.command.operationId &&
        operation.phase === 'removed',
      'Enter removing the message',
      COMMAND_DEADLINE_MS
    )
    pass('D removal: Enter removed it (removed)')
  } finally {
    await pump?.stop?.()
  }

  console.log(
    `Stream Manager cards smoke PASS in ${((Date.now() - startedAt) / 1000).toFixed(1)}s\n${results
      .map((line) => `  ${line}`)
      .join('\n')}\nShots:\n${shots.map((file) => `  ${file}`).join('\n')}`
  )
  exitCode = 0
} catch (error) {
  console.error(`Stream Manager cards smoke FAIL: ${error?.stack ?? error}`)
} finally {
  pump?.stop?.()
  await launched?.stop?.().catch(() => {})
  await router?.close().catch(() => {})
  await serviceFlags?.close().catch(() => {})
  await capabilities?.close().catch(() => {})
  await captionFake?.close().catch(() => {})
  await fakeCohost?.close().catch(() => {})
  lock?.release?.()
  if (exitCode === 0) {
    // Fake data only: the profile goes, the shots stay (they are the evidence).
    await removeProfileDir(stateRoot, { label: 'gpui stream manager cards smoke' }).catch(() => {})
  }
  process.exit(exitCode)
}

// --- Speech, events and waits ----------------------------------------------------

/** Speak: scripted realtime finals. The proof is the engine's own command state, awaited by the caller. */
async function say(_collection, fake, texts) {
  for (const [index, text] of texts.entries()) {
    if (index > 0) await sleep(600)
    const reached = await fake.emitRealtimeFinal(text)
    expect(reached > 0, `No realtime caption client heard "${text}".`)
  }
}

function laneMessages(collection) {
  const byId = new Map()
  for (const entry of collection.list) {
    if (entry.event !== 'liveChat.message') continue
    const message = entry.payload
    if (message?.platform !== LANE.platform || message.targetId !== LANE.targetId) continue
    byId.set(message.id, message)
  }
  return [...byId.values()]
}

function collectEvents(ws) {
  const collection = { list: [], waiters: [] }
  ws.addEventListener('message', (event) => {
    let parsed
    try {
      parsed = JSON.parse(event.data)
    } catch {
      return
    }
    if (typeof parsed.event !== 'string') return
    const entry = { event: parsed.event, payload: parsed.payload, at: Date.now() }
    collection.list.push(entry)
    for (const waiter of [...collection.waiters]) waiter(entry)
  })
  return collection
}

// Resolves with the entry ({ event, payload, at }) of the first event at or
// after `since` (an event already seen counts when `since` is 0).
function waitForEvent(collection, name, predicate, label, deadlineMs, since = 0) {
  const matches = (entry) => entry.event === name && entry.at >= since && predicate(entry.payload)
  const existing = collection.list.find(matches)
  if (existing) return Promise.resolve(existing)
  return new Promise((resolveWait, rejectWait) => {
    const onEntry = (entry) => {
      if (!matches(entry)) return
      clearTimeout(timer)
      collection.waiters.splice(collection.waiters.indexOf(onEntry), 1)
      resolveWait(entry)
    }
    const timer = setTimeout(() => {
      collection.waiters.splice(collection.waiters.indexOf(onEntry), 1)
      const last = [...collection.list].reverse().find((entry) => entry.event === 'cohost.state')
      rejectWait(
        new Error(
          `Timed out after ${deadlineMs}ms waiting for ${label}. Last cohost.state command: ${JSON.stringify(last?.payload?.command ?? null)}; utterances: ${JSON.stringify((last?.payload?.utterances ?? []).map((u) => [u.id, u.status]))}`
        )
      )
    }, deadlineMs)
    collection.waiters.push(onEntry)
  })
}

async function waitUntil(probe, deadlineMs, label) {
  const deadline = Date.now() + deadlineMs
  for (;;) {
    const value = probe()
    if (value) return value
    if (Date.now() >= deadline)
      throw new Error(`Timed out after ${deadlineMs}ms waiting for ${label}.`)
    await sleep(100)
  }
}

function expect(condition, message) {
  if (!condition) throw new Error(`[sm-cards] ${message}`)
}

function sleep(ms) {
  return new Promise((resolveSleep) => setTimeout(resolveSleep, ms))
}

// The desktop service flags (contract part D) from a local origin.
async function startServiceFlagsServer(document) {
  const server = createServer((req, res) => {
    req.resume()
    if (req.method !== 'GET' || !req.url?.startsWith('/api/desktop/service-flags')) {
      res.writeHead(404, { 'content-type': 'application/json' }).end('{}')
      return
    }
    const body = JSON.stringify(document)
    res
      .writeHead(200, {
        'content-type': 'application/json',
        'content-length': Buffer.byteLength(body)
      })
      .end(body)
  })
  await new Promise((resolveListen, rejectListen) => {
    server.once('error', rejectListen)
    server.listen(0, '127.0.0.1', () => {
      server.off('error', rejectListen)
      resolveListen()
    })
  })
  const { port } = server.address()
  return {
    httpOrigin: `http://127.0.0.1:${port}`,
    close() {
      return new Promise((resolveClose) => {
        server.closeAllConnections?.()
        server.close(() => resolveClose())
      })
    }
  }
}
