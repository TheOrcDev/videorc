'use strict'

// Plan 260 S5.5: the Electron BRIDGE build. It is `electron-builder.yml` and one
// more file: the bridge marker in the macOS app's Contents/Resources, which
// `src/main/updater-bridge.ts` (BRIDGE_MARKER_FILE) reads to move a packaged
// build onto the GPUI app's update feed. The marker is packaged before signing,
// so the signature seals it. Nothing else differs, and
// `src/main/updater-bridge.test.ts` pins that.
//
// Only `pnpm --filter @videorc/desktop dist:release:bridge` uses this file. The
// bridge release itself is the owner's (`.claude/skills/videorc-release/gpui.md`,
// "The order", step 1): an ordinary release never carries the marker.
//
// The base config is read and extended here, not through `extends`. Through
// `extends`, electron-builder ADDS an extending config's `mac.extraResources`
// to the base list (builder-util `deepAssign` concatenates arrays; the Windows
// bridge config relies on that, and its test resolves it with electron-builder's
// own `getConfig`); reading the YAML here keeps this config one plain object
// that `updater-bridge.test.ts` can compare with the base directly.
//
// The marker file itself is written to one fixed, ignored place
// (node_modules/.cache), so loading this config twice leaves nothing behind.

const { mkdirSync, readFileSync, writeFileSync } = require('node:fs')
const { join } = require('node:path')
const yaml = require('js-yaml')

const MARKER = 'bridge-to-gpui'

const config = yaml.load(readFileSync(join(__dirname, 'electron-builder.yml'), 'utf8'))
const markerDir = join(__dirname, 'node_modules', '.cache', 'videorc-bridge-marker')
const marker = join(markerDir, MARKER)
mkdirSync(markerDir, { recursive: true })
writeFileSync(marker, '')
config.mac = {
  ...config.mac,
  extraResources: [...(config.mac?.extraResources ?? []), { from: marker, to: MARKER }]
}

module.exports = config
