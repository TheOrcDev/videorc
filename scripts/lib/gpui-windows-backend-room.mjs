// Gaps B4: the GPUI app on Windows has no room of its own; it launches the
// backend with VIDEORC_ROOM_HOST=backend and the backend holds the talk show's
// room (apps/videorc/src/screens/studio/talk_show_host.rs). On Windows the
// backend only carries the room when it is built with the `windows-room`
// feature (crates/videorc-backend/build.rs `backend_room`); without it
// `cloud.room.owner` answers `backend: false` and the shipped app cannot host
// guests. The release build is `pnpm package:backend:gpui:windows`.
//
// The backend says what it was built with on
// `videorc-backend.exe --windows-incident-capabilities` (one JSON line, then
// it exits before it starts anything). package:gpui:windows runs it on the
// staged backend and refuses a backend without the room.
//
// Nothing extra ships for the room: libwebrtc is a static library linked into
// videorc-backend.exe with the static CRT (.cargo/config.toml), so the PE
// import check (windows-pe-imports.mjs) already covers what it needs at run
// time (system DLLs only).

import { spawnSync } from 'node:child_process'

export const CAPABILITIES_FLAG = '--windows-incident-capabilities'
export const BACKEND_ROOM_BUILD = 'pnpm package:backend:gpui:windows'

/**
 * The problems with a backend's capability answer for a GPUI Windows package.
 *
 * @param {{ status: number | null, stdout?: string, stderr?: string, error?: Error }} result
 *   what spawning `videorc-backend.exe --windows-incident-capabilities` gave
 * @param {{ label?: string }} [options]
 * @returns {{ problems: string[], capabilities: Record<string, unknown> | null }}
 */
export function backendRoomProblems(result, { label = 'videorc-backend.exe' } = {}) {
  if (result.error) {
    return {
      problems: [`${label} could not run ${CAPABILITIES_FLAG}: ${result.error.message}`],
      capabilities: null
    }
  }
  if (result.status !== 0) {
    const detail = `${result.stderr ?? ''}`.trim().split('\n').at(-1) ?? ''
    return {
      problems: [
        `${label} ${CAPABILITIES_FLAG} exited ${result.status}${detail ? ` (${detail})` : ''}`
      ],
      capabilities: null
    }
  }
  const line = `${result.stdout ?? ''}`
    .split(/\r?\n/)
    .map((text) => text.trim())
    .find((text) => text.startsWith('{'))
  let capabilities = null
  try {
    capabilities = line ? JSON.parse(line) : null
  } catch {
    capabilities = null
  }
  if (!capabilities || typeof capabilities !== 'object') {
    return {
      problems: [`${label} ${CAPABILITIES_FLAG} printed no capability JSON`],
      capabilities: null
    }
  }
  const problems = []
  if (capabilities.debugBuild !== false) {
    problems.push(`${label} is a debug build; the package ships the release backend`)
  }
  if (capabilities.backendRoom !== true) {
    problems.push(
      `${label} has no talk-show room (backendRoom ${JSON.stringify(capabilities.backendRoom)}): cloud.room.owner would answer backend:false and the app could not host guests. Build it with \`${BACKEND_ROOM_BUILD}\` (the windows-room feature).`
    )
  }
  return { problems, capabilities }
}

/** Runs the capability probe on a Windows backend binary (Windows only). */
export function probeBackendRoom(backendPath, run = spawnSync) {
  const result = run(backendPath, [CAPABILITIES_FLAG], {
    encoding: 'utf8',
    timeout: 15_000,
    maxBuffer: 64 * 1024,
    windowsHide: true
  })
  return backendRoomProblems(result)
}
