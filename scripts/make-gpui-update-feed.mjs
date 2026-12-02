#!/usr/bin/env node
// make-gpui-update-feed: the GPUI app's update archive and feed file (plan 260
// S5.2), written to a local folder. No signing, notarising, uploading or
// publishing: those are the owner's.
//
//   pnpm feed:gpui -- --app <Videorc.app> --out <dir> [--version X.Y.Z] [--arch arm64|x64|universal]
//                     [--release-date ISO] [--force]            (macOS)
//   pnpm feed:gpui -- --installer <Videorc-X.Y.Z-win-x64.exe> --out <dir>
//                     [--version X.Y.Z] [--release-date ISO] [--force]   (Windows)
//
// macOS writes `Videorc-<version>-mac-<arch>.zip` (a `ditto` archive of the app)
// and `latest-mac.yml`; Windows copies the installer in under its feed name and
// writes `latest.yml`. The version is a plain x.y.z (review I7: no tag or
// metadata may carry the hand-over from the bridge build). Run it on the FINAL
// bytes: the signed, notarised, stapled app; the signed installer. Existing files
// are never overwritten without --force.
//
// The files are what `/api/updates/gpui/` serves once the owner publishes them
// under `updates/gpui/<platform>/` (docs/downloads.md in videorc-web).
import { resolve } from 'node:path'

import { buildMacUpdate, buildWindowsUpdate } from './lib/gpui-update-feed.mjs'

const argv = process.argv.slice(2)
const flag = (name) => {
  const at = argv.indexOf(name)
  return at >= 0 ? argv[at + 1] : undefined
}
const log = (line) => console.log(`[feed:gpui] ${line}`)

try {
  const app = flag('--app')
  const installer = flag('--installer')
  const out = flag('--out')
  if (
    argv.includes('-h') ||
    argv.includes('--help') ||
    !out ||
    (!app && !installer) ||
    (app && installer)
  ) {
    console.error(
      'usage: pnpm feed:gpui -- (--app <Videorc.app> | --installer <Videorc-X.Y.Z-win-x64.exe>) --out <dir> [--version X.Y.Z] [--release-date ISO] [--force]'
    )
    process.exit(argv.includes('-h') || argv.includes('--help') ? 0 : 2)
  }
  const common = {
    out: resolve(out),
    version: flag('--version'),
    ...(flag('--arch') ? { arch: flag('--arch') } : {}),
    releaseDate: flag('--release-date'),
    force: argv.includes('--force'),
    log
  }
  const result = app
    ? await buildMacUpdate({ app: resolve(app), ...common })
    : await buildWindowsUpdate({ installer: resolve(installer), ...common })
  log(
    `done: version ${result.version}; ${result.files.map((file) => file.name).join(', ')} and ${result.feed}`
  )
} catch (error) {
  console.error(`[feed:gpui] ${error instanceof Error ? error.message : error}`)
  process.exit(1)
}
