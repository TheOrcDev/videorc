'use strict'

// Windows gaps B3: the Windows Electron BRIDGE package. It is
// `electron-builder.windows-unsigned.cjs` (the unsigned `win-unpacked` the
// protected job signs) and one more file: the bridge marker in
// `resources\`, which `src/main/updater-bridge.ts` (BRIDGE_MARKER_FILE) reads
// from `process.resourcesPath` to move a packaged build onto the GPUI app's
// update feed. The marker rides in the signed staging manifest and inside the
// signed NSIS installer (`dist:windows:prepackaged` packs this exact folder),
// so the installer's signature seals it. Nothing else differs, and
// `src/main/updater-bridge.test.ts` pins that with electron-builder's own
// config loader.
//
// Only `pnpm --filter @videorc/desktop package:windows:unsigned:bridge` uses
// this file, and only `scripts/package-desktop-windows-unsigned.mjs` picks that
// script, at or above `WINDOWS_BRIDGE_FLOOR_VERSION`
// (`scripts/lib/gpui-bridge-version.mjs`), which is unset until the owner
// decides the Windows switch (plan 262 D18). An ordinary release never carries
// the marker, and the Windows release validator refuses one that does.
//
// `extends` chains to the unsigned config (which extends electron-builder.yml),
// so electron-builder applies the unsigned config's checks and publish
// settings itself. Only `win.extraResources` is set here. electron-builder's
// `extends` merge (builder-util `deepAssign`) CONCATENATES arrays, so this
// list holds the marker alone and the base list stays in front of it; the
// test loads all three configs through electron-builder's own `getConfig` to
// pin that.
//
// The marker file itself is the one the macOS bridge config writes (one fixed,
// ignored place under node_modules/.cache), so there is one writer of it.

const macBridge = require('./electron-builder.bridge.cjs')

const marker = macBridge.mac.extraResources[macBridge.mac.extraResources.length - 1]

module.exports = {
  extends: './electron-builder.windows-unsigned.cjs',
  win: {
    extraResources: [{ from: marker.from, to: marker.to }]
  }
}
