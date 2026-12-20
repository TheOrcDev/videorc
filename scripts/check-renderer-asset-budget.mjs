#!/usr/bin/env node

import { resolve } from 'node:path'

import {
  collectPerformanceMetadata,
  createPerformanceReport,
  failingChecks,
  passingCheck,
  writePerformanceReport
} from './lib/performance-contract.mjs'
import {
  evaluateRendererAssetBudget,
  measureEagerRendererAssets
} from './lib/renderer-asset-budget.mjs'

const htmlPath = resolve(
  process.env.VIDEORC_RENDERER_INDEX_HTML ?? 'apps/desktop/out/renderer/index.html'
)
// Calibrated 2026-07-10 after workspace-tab code splitting (1,758,284 raw /
// ~334 KiB gzip, 1,066,262-byte entry; ceilings kept 8-12% headroom).
// Recalibrated 2026-07-12: the audio-mixer rework (#80), standalone docked
// preview (#78), and the vertical scene work (#87, #88) grew the eager
// bundle to 1,901,844 raw / 364,060 gzip — the raw ceiling now keeps a
// deliberately TIGHT ~2.5% headroom so further eager growth gets challenged;
// the gzip ceilings were still honest and stay unchanged. If this trips
// again, prefer re-splitting the Studio dashboard chunks over bumping.
// Recalibrated 2026-08-29 after the capture-decay/session-lifecycle hardening
// grew the eager bundle to 1,951,766 raw / 375,456 gzip. The added bytes are
// Studio provider correctness logic rather than a newly eager dependency; the
// rounded ceilings retain the same ~2.5% challenge margin. Entry ceilings stay
// unchanged so an accidental dashboard collapse into the main entry still fails.
// Recalibrated 2026-09-25: Linux CPU/BMP proof present-policy helper
// (compositorStatusCanDriveProofScene) + Studio wiring tipped CI Linux gzip to
// 385,123 against the 385,000 ceiling. Prefer keeping the proof-path honesty in
// the eager Studio chunk over a split for ~123 bytes; raise gzip with the same
// ~2.5% challenge margin. Prefer re-splitting if this trips again on net-new UI.
// Recalibrated 2026-10-23: main measured 389,804 gzip (196 bytes of headroom)
// and the Screen None intent (release test 146, plan 0002: reconcile, scene
// visuals, live confirmations) is Studio correctness logic of ~300 gzip bytes,
// tipping it to 390,086. Raise gzip to 395,000 (~1.3%); keep re-splitting the
// answer for net-new UI.
// Recalibrated 2026-10-25 (Linux retests 148 and 150): main measured 394,848
// gzip (152 bytes of headroom). Two Studio correctness fixes need eager bytes:
// the source pickers stay live while only the Clips buffer runs (~700 bytes)
// and a start waits with plain copy when the scene shows a source turned off
// (~280 bytes). Raise gzip to 400,000 (~1.3%); keep re-splitting the answer
// for net-new UI.
// Recalibrated 2026-10-27 (plan 203 S5): main measured 399,287 gzip (713 bytes
// of headroom) and first-run setup's shell state (the surface switch, the
// replay opener, the preview and global-key gate in the provider, ~790 bytes)
// takes it to 400,072. The setup UI itself is lazy (its chunk is 308 KB raw,
// ~43 KB gzip). Raise gzip to 405,000 (~1.2%); keep re-splitting the answer
// for net-new UI.
// Recalibrated 2026-10-27 (plan 207): main measured 1,996,019 raw (3,981
// bytes of headroom). Setup's steps add 6,695 raw bytes of shell and Studio
// state: the record's step and goal (~1.9 KB), the provider applying a look
// as state or holding it behind a running session (~2.8 KB), Clips waiting
// for a chosen screen (~0.6 KB) and the shell's step wiring (~0.8 KB). The
// step UI and the look's helpers are lazy (setup's chunk is 357 KB raw).
// Raise raw to 2,030,000 (~1.4%); keep re-splitting the answer for net-new UI.
// Recalibrated 2026-10-28 (plan 209, Videorc MCP): main measured 404,071 gzip
// (929 bytes of headroom). The agents' Studio wiring needs ~1.9 KB of eager
// gzip: the Go Live path the dialog and agents share, the agent intent lane
// and its cancel handles, the agent surface input and the notices watcher's
// mount. Executors, the surface publisher, the headless Go Live, the Agents
// settings and the Connect dialog are lazy. Measured 405,989. Raise gzip to
// 410,000 (~1.2%); keep re-splitting the answer for net-new UI.
// Recalibrated 2026-10-29 (retest 154 B1): main measured 2,028,805 raw. The
// performance check now steps the default Clips ring aside and waits for a
// ready capture before its launch run (the hold, the step-aside, the gate,
// ~1.4 KB raw in the Studio provider; no new UI). Measured 2,030,166 raw /
// 409,985 gzip. Raise raw to 2,031,000 (~0.05%); gzip unchanged.
// Recalibrated 2026-10-29 (plan 210, smarter scenes): its base measured
// 2,028,805 raw / 409,745 gzip (255 bytes of headroom) and the branch added
// 49,353 raw / 11,841 gzip. Re-splitting took back 24,874 raw / 5,968 gzip:
// the follower with its reducer and the one password-manager list (macOS,
// once the backend is up), the window resolver and strict preflight (a chunk
// warmed at connect), the app-scene helpers and the Settings-only shortcut
// bindings are lazy. What stays is ~5.9 KB of eager gzip: the Studio's scene
// switch with D5's resolve-and-retry (~1.8 KB), Hide screen's state read at
// connect and its relays (~1.2 KB), each scene's app state and window memory
// from launch (~1.0 KB), D3's autosave and the scene library's edits
// (~1.0 KB) and the key walk through saved scenes (~0.7 KB). Measured
// 2,053,284 raw / 415,618 gzip. Raise raw to 2,060,000 (~1.5%) and gzip to
// 420,000 (~2.4%, two of the usual steps); keep re-splitting the answer for
// net-new UI.
// Recalibrated 2026-10-30 (videorc-ui plan 001, Phase 7, the leaf family):
// main measured 2,055,020 raw / 416,191 gzip. Button and Badge now come from
// the @videorc registry on Base UI, and Button is in the eager shell, so
// Base UI's button, render and merge-props core joins it: 19,200 raw (the
// renderer is not minified) and ~4.9 KB gzip, with no new UI. Radix stayed
// eager beside it until the migration removed radix-ui (the next note).
// Measured 2,076,549 raw / 421,102 gzip. Raise raw to 2,082,000 and gzip to
// 425,000, keeping the headroom main had (~5 KB raw, ~3.9 KB gzip); keep
// re-splitting the answer for net-new UI.
// Recalibrated 2026-10-30 (videorc-ui plan 001, Phase 7, the last family;
// owner-approved): every component now comes from the @videorc registry on
// Base UI, and radix-ui is gone. Main (7820df4a) measured 2,052,742 raw /
// 415,570 gzip; the migration measures 2,252,658 raw / 458,936 gzip
// (+199,916 raw, +43,366 gzip) with the same eager UI. The eager dropdown
// menu and tooltip are the two Radix had there, and Base UI's are heavier:
// ~341 KB raw of Base UI, ~149 KB of it its floating-ui layer. Removing
// radix-ui changed nothing eager (2,252,133 raw / 458,729 gzip before and
// after): its last import had already gone. Button's solid, chromatic and
// glitch variants add 617 raw / 230 gzip. The renderer is still
// unminified. Raise raw to 2,310,000 (~2.5%) and gzip to 470,000 (~2.4%),
// the usual challenge margin; the entry ceilings hold (946,770 raw /
// 196,998 gzip). Keep re-splitting the answer for net-new UI.
// Raised 2026-11-03 (owner-approved): plan 216 A (#1100) and plan 215 G
// (#1095) each fit, and together put main (e2509fe2) at 2,300,398 raw /
// 470,565 gzip; plan 216 B (#1102) on top measures 2,302,646 / 471,209.
// None of it is a new eager screen: it is wiring in use-studio (layout
// switch state, the chat-on-stream setting, the screen's picture size)
// plus the contract fields it reads. No inlined image is left to split
// out, and the next candidates (captions-preflight, performance-check)
// are called during render. Raise gzip to 475,000 (~3.8 KB over B); raw
// and the entry ceilings hold.
// 2026-11-04 (owner-approved): the issue sweep (#1118–#1153) merged 26 fixes
// that each fit alone; together main measures 2,315,909 raw / 474,854 gzip.
// The additions are small Studio wiring (the recent-drop window, the camera
// frame-rate tracker, the silent-mic meter source, the bridge envelope, the
// page-scoped loading line). Raise raw to 2,320,000; gzip holds at 475,000.
// 2026-11-04 (owner-approved): microphone noise reduction (PR #1036: the
// Sources switch, the live-update confirm and rollback, the silenced toast)
// adds 308 gzip bytes to main's 474,854, landing at 475,162. Raise gzip to
// 476,000.
// 2026-11-06 (release 0.20.2): post-0.20.1 product fixes on main (#1211
// hidden-window pause, #1213 custom Buddy display, #1212 Clips ring share,
// recording/folder and Linux OpenH264 wiring) measure 2,322,131 raw /
// 476,319 gzip. Raise raw to 2,325,000 and gzip to 477,000; keep
// re-splitting the answer for net-new UI.
// 2026-11-08 (owner-approved: "Raise to 485,000"): plans 221-225 on #727
// (Videorc Cloud, the stream watchdog, know your viewers, guests) measure
// 2,340,109 raw / 480,639 gzip against main's 476,939. The card, toasts,
// sections, Community, the person card and LiveKit already load lazily; what
// stays eager is Studio provider wiring (cloud state, alert list, arrival
// chips) and the strict contract schemas. Raise raw to 2,365,000 and gzip to
// 485,000, leaving room for the guests' remaining wiring; the entry ceilings
// hold. Keep new surfaces lazy.
// 2026-11-15 (owner-approved: "raise budget to 487,000"): main at ab8b8327
// measures 2,361,337 raw / 485,281 gzip, 281 bytes over. The new eager bytes
// are spread over the shell and Studio wiring (plans 238 and 239, #1375); the
// Avatar page, the Preview startup card, the green screen helpers and the RPC
// contract schemas already load lazily.
// Raise gzip to 487,000; raw and the entry ceilings hold. Keep new surfaces
// lazy.
// 2026-11-16 (owner-approved: merge #1411 with its open budget item): the
// takeover drop and multi-select from #704 measure 2,365,684 raw / 486,083
// gzip, 684 raw bytes over. The takeover and banner importers already load
// lazily; what stays eager is the provider wiring (pending state, the import
// callbacks). Raise raw to 2,367,000; gzip and the entry ceilings hold. Keep
// new surfaces lazy.
// 2026-11-17 (owner-approved: "Raise to fit"): the Plan 249 merge batch
// (desktop #1448-#1456, fixed by #1457) measures 2,404,872 raw / 494,943
// gzip. Main was already 2,389,552 / 491,658 before it; the batch's eager
// bytes are slice wiring (S12 +2,661 gzip, S15 +308, S7b +124, S9 +186).
// Raise raw to 2,405,000 and gzip to 495,000; the entry ceilings hold. Keep
// new surfaces lazy.
// 2026-11-17 (owner-approved: raise to 2,420,000 / 499,000): the last Plan
// 249 slices measure, cumulatively on main at 2,404,876 / 494,970: S17
// (#1460, H/V room outputs and their quality) 2,414,789 / 497,771, then S19
// (#1463, show markers) 2,417,078 / 498,241, then S8 (#1465, system audio
// routing) 2,419,971 / 498,975. Raise raw to 2,420,000 and gzip to 499,000;
// the entry ceilings hold. Keep new surfaces lazy.
// 2026-11-17 (owner-approved: raise to 2,425,000 / 500,000): the next Plan
// 249 slices measure, cumulatively on main at 2,419,971 / 498,975: S11
// (#1467, HTML banners) 2,420,009 / 498,984, then S21b (#1468, program Clips)
// 2,420,800 / 499,174, then S14 (#1470, scene screen and background)
// 2,423,683 / 499,767, then S23 (#1472, room program camera) 2,423,728 /
// 499,795, then S26 (#1471, program health) 2,424,257 / 499,909. Raise raw to
// 2,425,000 and gzip to 500,000; the entry ceilings hold. Keep new surfaces lazy.
// 2026-11-18 (PERF-01): the renderer is now minified (esbuild, keepNames, linked
// source maps; electron-vite's renderer default was `minify: false`, which every
// note above measured). Main at 661db494 measured 2,424,415 raw / 499,979 gzip,
// entry 1,100,155 / 233,081; minified it measures 1,112,296 raw / 354,508 gzip,
// entry 537,756 / 164,647. Ceilings unchanged in that PR: re-baselining them to
// the minified build is the owner's call.
// Re-baselined 2026-11-19 (owner-approved, after #1511 and #1512): main at
// 1b659ad0 measures 1,033,720 raw / 329,062 gzip, entry 535,152 / 164,562,
// minified. Every ceiling now keeps the usual ~2.5% challenge margin over that
// (eager 1,060,000 / 337,000, entry 549,000 / 169,000), which also covers the
// notification center's expected ~1-1.5 KB eager gzip. The old unminified
// ceilings (2,425,000 / 500,000, entry 1,200,000 / 235,000) left ~145 KB gzip
// of slack, so they caught nothing. Keep new surfaces lazy.
// Raised 2026-11-25 (owner-approved, 0.38.0 readiness): eager gzip 337,000 ->
// 339,000. Since 0.37.1 (333,733) the eager set grew +5.2 KB: #1884's local
// times from bundled tz data (~1.9 KB), #1833/#1840's UI settings store read
// before first paint (~1.6 KB), #1816's account avatar bytes (~0.85 KB). Moving
// `offsetTimeZone` out of schedule-time.ts cut 322; main then measured 338,622.
// Raised 2026-11-27 (owner-approved via coordinator, #2483): eager gzip
// 339,000 -> 340,000. Main 5e59e94f4 measured 1,048,050 / 338,835; #2483's
// sidebar keys that follow the visible rows (Q187) measure 1,047,944 /
// 339,124: fewer raw bytes, but the new keys code gzips worse. Cuts tried
// (flatMap shape -5, renderer-local guestsVisible -39, prop-drilling +23)
// could not free the 124 bytes. Raw and the entry ceilings hold.
// Raised 2026-12-20 (coordinator, main red): eager gzip 340,000 -> 340,500 for
// #3120's D3D11 rung verdicts (+228 gzip, synchronous in eager performance-check.ts);
// Electron is retired and GPUI is the shipping app, so no cut is worth the risk.
const budget = {
  maxTotalRawBytes: Number(process.env.VIDEORC_RENDERER_MAX_EAGER_RAW_BYTES ?? 1_060_000),
  maxTotalGzipBytes: Number(process.env.VIDEORC_RENDERER_MAX_EAGER_GZIP_BYTES ?? 340_500),
  maxEntryRawBytes: Number(process.env.VIDEORC_RENDERER_MAX_ENTRY_RAW_BYTES ?? 549_000),
  maxEntryGzipBytes: Number(process.env.VIDEORC_RENDERER_MAX_ENTRY_GZIP_BYTES ?? 169_000)
}

let measurement = null
let failures = []
try {
  measurement = await measureEagerRendererAssets({ htmlPath })
  failures = evaluateRendererAssetBudget(measurement, budget)
} catch (error) {
  failures = [error.message]
}

const report = createPerformanceReport({
  scenario: 'renderer-initial-asset-budget',
  mode: 'gate',
  metadata: await collectPerformanceMetadata(),
  timing: null,
  metrics: { measurement, budget },
  checks: failures.length
    ? failingChecks(failures)
    : [passingCheck('initial renderer JavaScript stayed inside the versioned budget')]
})
const reportPath = await writePerformanceReport(report)
console.log(`Renderer asset budget report: ${reportPath}`)
if (measurement) {
  console.log(
    `Initial eager JS: ${measurement.totalRawBytes} raw / ${measurement.totalGzipBytes} gzip bytes; entry ${measurement.entryRawBytes} raw / ${measurement.entryGzipBytes} gzip bytes.`
  )
}
if (failures.length) throw new Error(`Renderer asset budget failed:\n${failures.join('\n')}`)
