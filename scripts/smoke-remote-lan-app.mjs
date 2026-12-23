// Phone remote (LAN, protocol 2) end-to-end smoke — docs/remote-control.md.
//
// Drives the REAL dev app and the REAL reference client
// (crates/videorc-backend/remote_web/remote-client.js) over the machine's LAN
// address — never 127.0.0.1, because the whole point is the off-loopback path:
//
//   1. enabling Phone remote binds a stable port and turns on remote control
//   2. the LAN listener serves the page with a strict CSP and NOTHING from the
//      main backend router; renderer/admin tokens do not authenticate on it
//   3. QR pairing derives a device key; the single-use ticket is dead after
//   4. re-auth with the derived key; describe + micToggle round trip against
//      backend-confirmed state; chat snapshot; commentHighlight refuses with a
//      human reason when the comment does not exist
//   5. no remote socket (LAN or loopback) ever receives backend.ready — it
//      carries the renderer token
//   6. revoking the phone cuts it and leaves the loopback Stream Deck client up
//   7. disabling closes the port
//
// No recording is started.

import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { WebSocket } from 'ws'

import { RemoteClient, parseFragment } from '../crates/videorc-backend/remote_web/remote-client.js'
import { launchDevApp, smokeAppIsGpui } from './lib/app-launcher.mjs'
import { connectRemote, remoteRequest } from './lib/remote-control-client.mjs'
import { connectBackend, request } from './smoke-recording-session.mjs'
import { removeProfileDir } from './lib/profile-dir-removal.mjs'

const timeoutMs = Number(process.env.VIDEORC_SMOKE_TIMEOUT_MS ?? 90000)
const userDataDir = mkdtempSync(join(tmpdir(), 'videorc-remote-lan-user-data-'))

class SkipSmoke extends Error {}

function fail(message) {
  throw new Error(`remote-lan smoke FAIL: ${message}`)
}

// Records EVERY frame from the first byte — backend.ready, if it were sent,
// would arrive immediately after the handshake.
const seenByPhone = []
class RecordingWebSocket extends WebSocket {
  constructor(url) {
    super(url)
    this.on('message', (raw) => seenByPhone.push(String(raw)))
  }
}

function phone(url, credentials) {
  return new RemoteClient({
    url,
    credentials,
    deviceName: 'Smoke · Node',
    WebSocketImpl: RecordingWebSocket,
    reconnect: false
  })
}

async function waitFor(predicate, label, deadlineMs = 15000) {
  const deadline = Date.now() + deadlineMs
  for (;;) {
    const value = await predicate()
    if (value) return value
    if (Date.now() > deadline) fail(`timed out waiting for ${label}`)
    await new Promise((resolveSleep) => setTimeout(resolveSleep, 200))
  }
}

let stopApp = async () => {}
try {
  console.log('remote-lan smoke: waiting for app admission + backend readiness')
  const launch = await launchDevApp({
    env: {
      VIDEORC_USER_DATA_DIR: userDataDir,
      // The GPUI app prints its `backend-ready` marker from the smoke
      // command server's start (Electron prints it on its own).
      ...(smokeAppIsGpui() ? { VIDEORC_SMOKE_COMMAND_SERVER: '1' } : {})
    },
    timeoutMs,
    requiredMarkers: ['backend-ready'],
    onLine: (line) => {
      // Admission precedes the launch timeout and may wait with no app PID.
      // Keep those waits visible without printing credential-bearing markers.
      if (/^\[(?:smoke:(?:host-lock|memory|build-slot|prebuild)|host:live)\]/.test(line)) {
        console.log(line)
      } else if (process.env.VIDEORC_REMOTE_SMOKE_DEBUG === '1') console.log('[app]', line)
    }
  })
  stopApp = launch.stop
  console.log('remote-lan smoke: backend ready; connecting renderer socket')
  const backend = launch.connections['backend-ready']
  const renderer = await connectBackend(backend, timeoutMs)

  // 1. Enable.
  console.log('remote-lan smoke: enabling LAN listener')
  const status = await request(renderer, timeoutMs, 'remote.lan.enable')
  if (!status.enabled) fail('remote.lan.enable did not enable')
  if (status.bindError) fail(`listener did not bind: ${status.bindError}`)
  if (!(status.port >= 7420 && status.port < 7430)) fail(`unexpected port ${status.port}`)
  const master = await request(renderer, timeoutMs, 'remote.control.status')
  if (!master.enabled) fail('Phone remote must switch Remote control on')
  if (JSON.stringify(status).includes('"key"')) fail('status leaked device key material')
  if (status.addresses.length === 0) {
    console.log(
      'remote-lan smoke: SKIP — this machine has no private LAN address (no Wi-Fi/Ethernet), so the off-loopback path cannot be exercised here.'
    )
    await request(renderer, timeoutMs, 'remote.lan.disable')
    throw new SkipSmoke()
  }
  console.log(`remote-lan smoke: bound ${status.addresses[0]}:${status.port}`)

  // 2. Page + isolation.
  const pairing = await request(renderer, timeoutMs, 'remote.lan.pairing.begin', {})
  const pairUrl = new URL(pairing.url)
  if (pairUrl.hostname === '127.0.0.1' || pairUrl.hostname === 'localhost') {
    fail('pairing URL must use the LAN address')
  }
  const origin = pairUrl.origin
  console.log('remote-lan smoke: checking page + router isolation over LAN')
  const page = await fetch(`${origin}/`)
  const csp = page.headers.get('content-security-policy') ?? ''
  if (page.status !== 200 || !csp.includes("default-src 'self'")) {
    fail(`page not served with a strict CSP (status ${page.status}, csp "${csp}")`)
  }
  const html = await page.text()
  if (/https?:\/\//.test(html)) fail('page references a third-party URL')
  for (const asset of [
    '/app.js',
    '/remote-client.js',
    '/hmac.js',
    '/stage.js',
    '/notes.js',
    '/app.css',
    '/icon.svg'
  ]) {
    if ((await fetch(`${origin}${asset}`)).status !== 200) fail(`${asset} not served`)
  }
  // Plan 208 S6: the chrome ground under the page, as WebP.
  for (const ground of ['/chrome-ground-dark.webp', '/chrome-ground-light.webp']) {
    const response = await fetch(`${origin}${ground}`)
    if (response.status !== 200 || response.headers.get('content-type') !== 'image/webp') {
      fail(`${ground} not served as image/webp (status ${response.status})`)
    }
  }
  // Main-backend routes, probed WITHOUT credentials on purpose: they must not
  // exist here at all. (Segments, not literals — smoke-command-callers.test
  // statically requires a bearer next to any smoke-command-server path.)
  const mainRouterRoutes = ['health', 'preview/live.jpg', 'compositor/status', 'oauth/callback']
  for (const route of mainRouterRoutes) {
    const response = await fetch(`${origin}/${route}`)
    if (response.status !== 404) fail(`/${route} answered ${response.status} on the LAN listener`)
  }
  // The loopback port must NOT be reachable through the LAN address either.
  const leaked = await fetch(`http://${pairUrl.hostname}:${backend.port}/${mainRouterRoutes[0]}`)
    .then((response) => response.status)
    .catch(() => 'refused')
  if (leaked !== 'refused') fail(`main backend port answered on the LAN address (${leaked})`)
  console.log('remote-lan smoke: page + router isolation OK')

  const wsUrl = `ws://${pairUrl.host}/ws`
  {
    const probe = new WebSocket(`${wsUrl}?token=${encodeURIComponent(backend.token)}`)
    const frames = []
    await new Promise((resolveProbe, rejectProbe) => {
      probe.on('message', (raw) => {
        frames.push(JSON.parse(String(raw)))
        if (frames.length === 1) probe.send('{"id":"1","method":"remote.describe"}')
      })
      probe.on('close', resolveProbe)
      probe.on('error', rejectProbe)
    })
    if (frames[0]?.t !== 'hello' || frames[1]?.t !== 'error' || frames.length !== 2) {
      fail(`backend token was not refused on the LAN socket: ${JSON.stringify(frames)}`)
    }
  }
  console.log('remote-lan smoke: backend tokens refused OK')

  // 3. Pair.
  const first = phone(wsUrl, parseFragment(pairUrl.hash))
  const credentials = await first.connect()
  if (credentials.kind !== 'device') fail('pairing did not yield device credentials')
  const replay = phone(wsUrl, parseFragment(pairUrl.hash))
  const replayError = await replay.connect().then(
    () => null,
    (error) => error
  )
  if (replayError?.code !== 'pairing-expired') fail('the pairing ticket was usable twice')
  first.close()
  console.log('remote-lan smoke: pairing + single-use ticket OK')

  // 4. Re-auth + round trips.
  const device = phone(wsUrl, credentials)
  await device.connect()
  const paired = await request(renderer, timeoutMs, 'remote.lan.status')
  const row = paired.devices.find((candidate) => candidate.id === credentials.deviceId)
  if (!row?.connected || row.name !== 'Smoke · Node') {
    fail(`paired device not reported connected: ${JSON.stringify(paired.devices)}`)
  }

  const described = await waitFor(
    async () => {
      const answer = await device.describe()
      return answer.describe && answer.state ? answer : null
    },
    'the renderer to publish its remote surface',
    timeoutMs
  )
  const micBefore = described.state.micMuted
  const micState = new Promise((resolveState) => {
    const off = device.on('state', (state) => {
      if (state.micMuted === !micBefore) {
        off()
        resolveState(state)
      }
    })
  })
  const mic = await device.intent({ kind: 'micToggle' })
  if (!mic.ok) fail(`micToggle was refused: ${mic.message}`)
  await Promise.race([
    micState,
    new Promise((_, rejectState) =>
      setTimeout(
        () => rejectState(new Error('remote-lan smoke FAIL: mic state never confirmed')),
        15000
      )
    )
  ])
  console.log('remote-lan smoke: signed intent + confirmed state OK')

  // Plan 069 S6 leak argument: the phone learns two booleans about system
  // audio and can send the toggle; the renderer refuses it without the device.
  const { systemAudioOn, systemAudioAvailable } = described.state
  if (typeof systemAudioOn !== 'boolean' || typeof systemAudioAvailable !== 'boolean') {
    fail(`phone state lacks the system-audio booleans: ${JSON.stringify(described.state)}`)
  }
  const systemAudio = await device.intent({ kind: 'systemAudioToggle' })
  if (systemAudioAvailable) {
    if (!systemAudio.ok) fail(`systemAudioToggle was refused: ${systemAudio.message}`)
    await new Promise((resolveSleep) => setTimeout(resolveSleep, 250))
    const back = await device.intent({ kind: 'systemAudioToggle' })
    if (!back.ok) fail(`systemAudioToggle back was refused: ${back.message}`)
  } else if (systemAudio.ok || systemAudio.message !== "System audio isn't available.") {
    fail(`systemAudioToggle without the device: ${JSON.stringify(systemAudio)}`)
  }
  console.log(
    `remote-lan smoke: systemAudioToggle ${systemAudioAvailable ? 'applied' : 'refused without the device'} OK`
  )

  const snapshot = await device.chatSnapshot()
  if (!Array.isArray(snapshot.messages) || snapshot.highlight?.phase !== 'idle') {
    fail(`unexpected chat snapshot: ${JSON.stringify(snapshot)}`)
  }
  const refused = await device.intent({ kind: 'commentHighlight', messageId: 'youtube:missing' })
  if (refused.ok || !/no longer available/i.test(refused.message ?? '')) {
    fail(`commentHighlight for a missing comment: ${JSON.stringify(refused)}`)
  }
  const forbidden = await device.request('liveChat.snapshot').then(
    () => null,
    (error) => error
  )
  if (forbidden?.code !== 'forbidden-method') fail('liveChat.snapshot was reachable from a phone')
  console.log('remote-lan smoke: chat snapshot + highlight refusal + allowlist OK')

  // 5. backend.ready never reaches a remote socket, and Notes stays off by
  // default, respects Producer gating, never leaks to the loopback Deck, and
  // clears immediately on disable/revoke.
  const deck = await connectRemote('127.0.0.1', master.port, master.token, { timeoutMs })
  const seenByDeck = []
  deck.on('message', (raw) => seenByDeck.push(String(raw)))
  await remoteRequest(deck, 'remote.describe', undefined, { timeoutMs })

  const notesFrames = []
  device.on('notes', (payload) => notesFrames.push(payload))
  const secretNote = 'SMOKE_PRIVATE_NOTES_DO_NOT_LEAK_42'
  // Notes starts off: publishing must not deliver text to the phone.
  await request(renderer, timeoutMs, 'remote.lan.notes.publish', {
    text: secretNote,
    fontScale: 'lg',
    prompter: null
  })
  await new Promise((resolveSleep) => setTimeout(resolveSleep, 250))
  if (notesFrames.some((frame) => (frame.text ?? '').includes(secretNote))) {
    fail('phone received Notes while Notes sharing was off')
  }
  // Turn Notes on: wait for initial sync (the GPUI app pushes its current
  // empty note on enable), then publish live text + prompter state.
  const notesOn = await request(renderer, timeoutMs, 'remote.lan.notes.set', { enabled: true })
  if (!notesOn.notesEnabled) fail('remote.lan.notes.set did not enable Notes')
  await waitFor(
    () => notesFrames.find((frame) => frame.allowed === true),
    'phone to receive initial allowed Notes frame',
    10000
  )
  await new Promise((resolveSleep) => setTimeout(resolveSleep, 250))
  await request(renderer, timeoutMs, 'remote.lan.notes.publish', {
    text: secretNote,
    fontScale: 'lg',
    prompter: { state: 'playing', placeChars: 0, progress: 120, wordsPerMinute: 150 }
  })
  await waitFor(
    () =>
      notesFrames.find(
        (frame) =>
          frame.allowed === true && frame.text === secretNote && frame.prompter?.state === 'playing'
      ),
    'phone to receive live Notes update',
    10000
  )
  // Demoting the phone to Producer pushes a clear frame and cuts the socket so
  // the phone reconnects with its new role.
  notesFrames.length = 0
  const roleCut = new Promise((resolveClose) => device.ws.addEventListener('close', resolveClose))
  await request(renderer, timeoutMs, 'remote.lan.devices.role', {
    id: credentials.deviceId,
    role: 'producer'
  })
  await waitFor(
    () => notesFrames.find((frame) => frame.allowed === false && frame.cleared === true),
    'Producer demotion to clear Notes',
    10000
  )
  await Promise.race([
    roleCut,
    new Promise((_, rejectClose) =>
      setTimeout(
        () => rejectClose(new Error('remote-lan smoke FAIL: role change did not cut socket')),
        10000
      )
    )
  ])
  // Reconnect as Producer: must NOT receive Notes until explicitly granted.
  const producerDevice = phone(wsUrl, credentials)
  const producerNotes = []
  producerDevice.on('notes', (payload) => producerNotes.push(payload))
  await producerDevice.connect()
  await new Promise((resolveSleep) => setTimeout(resolveSleep, 250))
  if (producerNotes.some((frame) => frame.allowed === true)) {
    fail('Producer phone received Notes before explicit grant')
  }
  await request(renderer, timeoutMs, 'remote.lan.devices.notes', {
    id: credentials.deviceId,
    allowed: true
  })
  await waitFor(
    () => producerNotes.find((frame) => frame.allowed === true && frame.text === secretNote),
    'explicitly granted Producer to receive Notes',
    10000
  )
  // Live edit reaches the newly granted Producer immediately too.
  const secretNoteUpdated = `${secretNote}_v2`
  await request(renderer, timeoutMs, 'remote.lan.notes.publish', {
    text: secretNoteUpdated,
    fontScale: 'xl',
    prompter: null
  })
  await waitFor(
    () => producerNotes.find((frame) => frame.allowed === true && frame.text === secretNoteUpdated),
    'granted Producer to receive live Notes edit',
    10000
  )
  // Turning Notes off clears the phone immediately.
  producerNotes.length = 0
  await request(renderer, timeoutMs, 'remote.lan.notes.set', { enabled: false })
  await waitFor(
    () => producerNotes.find((frame) => frame.allowed === false && frame.cleared === true),
    'disabling Notes to clear phone immediately',
    10000
  )
  // Offline reconnect while Notes is turned off: ready.notesAllowed must be
  // forwarded as false so the phone clears any stale text on reconnect.
  await request(renderer, timeoutMs, 'remote.lan.notes.set', { enabled: true })
  await waitFor(
    () => producerNotes.find((frame) => frame.allowed === true),
    're-enabled Notes on granted Producer',
    10000
  )
  producerDevice.close()
  await request(renderer, timeoutMs, 'remote.lan.notes.set', { enabled: false })
  const reconnectedDevice = phone(wsUrl, credentials)
  let reconnectDetail = null
  reconnectedDevice.on('status', ({ status: connStatus, detail }) => {
    if (connStatus === 'connected') reconnectDetail = detail
  })
  await reconnectedDevice.connect()
  if (reconnectDetail?.notesAllowed !== false) {
    fail(
      `offline reconnect did not forward notesAllowed=false: ${JSON.stringify(reconnectDetail)}`
    )
  }
  console.log(
    'remote-lan smoke: Notes off-by-default, live push, Producer gate, immediate clear & offline reconnect OK'
  )

  for (const [label, frames] of [
    ['phone', seenByPhone],
    ['deck', seenByDeck]
  ]) {
    const joined = frames.join('\n')
    if (joined.includes('backend.ready') || joined.includes(backend.token)) {
      fail(`${label} socket received the renderer credential`)
    }
  }
  if (seenByDeck.join('\n').includes(secretNote)) {
    fail('loopback Stream Deck socket received Notes text')
  }
  console.log('remote-lan smoke: no renderer credential or Notes leak on remote sockets OK')

  // 6. Revoke cuts the phone only.
  const phoneClosed = new Promise((resolveClose) =>
    reconnectedDevice.ws.addEventListener('close', resolveClose)
  )
  await request(renderer, timeoutMs, 'remote.lan.devices.revoke', { id: credentials.deviceId })
  await Promise.race([
    phoneClosed,
    new Promise((_, rejectClose) =>
      setTimeout(
        () => rejectClose(new Error('remote-lan smoke FAIL: revoked phone stayed connected')),
        10000
      )
    )
  ])
  const stillUp = await remoteRequest(deck, 'remote.describe', undefined, { timeoutMs })
  if (!stillUp.ok) fail('revoking a phone cut the loopback client')
  const revoked = await phone(wsUrl, credentials)
    .connect()
    .then(
      () => null,
      (error) => error
    )
  if (revoked?.code !== 'unknown-device') fail('a revoked phone could re-authenticate')
  console.log('remote-lan smoke: revoke cuts one device OK')

  // 7. Disable closes the port.
  await request(renderer, timeoutMs, 'remote.lan.disable')
  await waitFor(
    () =>
      fetch(`${origin}/`).then(
        () => false,
        () => true
      ),
    'the LAN port to close'
  )
  deck.close()
  console.log('remote-lan smoke: PASS')
} catch (error) {
  if (!(error instanceof SkipSmoke)) {
    process.exitCode = 1
    console.error(error instanceof Error ? (error.stack ?? error.message) : String(error))
  }
} finally {
  try {
    await stopApp()
  } finally {
    await removeProfileDir(userDataDir, { label: 'remote-lan smoke' })
  }
}
