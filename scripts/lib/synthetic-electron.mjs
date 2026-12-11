// A packaged Electron build assembled from the npm Electron, for rehearsals that
// need `app.isPackaged` to be true (scripts/rehearse-bridge-update.mjs and
// scripts/crossover-proof.mjs). It runs the real apps/desktop updater.ts with the
// real electron-updater, bundled next to a tiny main process
// (scripts/lib/bridge-rehearsal-main.cjs). It is not a Videorc release: no window,
// no backend, and a team signature it cannot have.
import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  writeFileSync
} from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'

const MAIN = new URL('./bridge-rehearsal-main.cjs', import.meta.url)

export const plistValue = (bundle, key) =>
  execFileSync('plutil', ['-extract', key, 'raw', join(bundle, 'Contents', 'Info.plist')], {
    encoding: 'utf8'
  }).trim()

/**
 * apps/desktop's updater.ts bundled to one CommonJS file. esbuild comes with
 * electron-vite. The two modules that need the real app (the IPC registry, the
 * safe console) are stubs; the rest of the updater is its own code. Returns the
 * file's path.
 */
export async function bundleUpdater({ desktop, outDir }) {
  const esbuildRequire = createRequire(
    realpathSync(join(desktop, 'node_modules', 'electron-vite', 'package.json'))
  )
  const esbuild = esbuildRequire('esbuild')
  mkdirSync(outDir, { recursive: true })
  writeFileSync(
    join(outDir, 'secure-ipc-stub.cjs'),
    'exports.secureIpcHandle = () => {}\nexports.sendElectronEvent = () => {}\n'
  )
  writeFileSync(
    join(outDir, 'safe-console-stub.cjs'),
    'const quiet = () => {}\nexports.safeConsole = { log: quiet, warn: quiet, error: quiet }\n'
  )
  const outfile = join(outDir, 'updater.cjs')
  await esbuild.build({
    entryPoints: [join(desktop, 'src', 'main', 'updater.ts')],
    outfile,
    bundle: true,
    platform: 'node',
    format: 'cjs',
    target: 'node22',
    external: ['electron'],
    logLevel: 'warning',
    plugins: [
      {
        name: 'rehearsal-stubs',
        setup(build) {
          build.onResolve({ filter: /^\.\/secure-ipc$/ }, () => ({
            path: join(outDir, 'secure-ipc-stub.cjs')
          }))
          build.onResolve({ filter: /^\.\/safe-console$/ }, () => ({
            path: join(outDir, 'safe-console-stub.cjs')
          }))
          // updater.ts default-imports electron-updater, a CommonJS package: Node (and
          // electron-vite's build) hand back module.exports, esbuild's bundle would not.
          build.onResolve({ filter: /^electron-updater$/ }, (args) =>
            args.namespace === 'updater-shim'
              ? undefined
              : { path: 'shim', namespace: 'updater-shim' }
          )
          build.onLoad({ filter: /.*/, namespace: 'updater-shim' }, () => ({
            contents:
              "const real = require('electron-updater')\nmodule.exports = { __esModule: true, default: real, ...real }\n",
            resolveDir: desktop,
            loader: 'js'
          }))
        }
      }
    ]
  })
  return outfile
}

/**
 * A scratch copy of `electronApp` at `bundle`, named Videorc so `app.isPackaged`
 * is true, running as `bundleId` (Squirrel.Mac swaps in an update only for the
 * bundle id it runs as: the bridge release's two apps share one), with an
 * app-update.yml baked with `feedUrl` and, for a bridge, `markerFile` in its
 * resources. Not re-signed: the npm Electron's frameworks cannot be re-sealed, and
 * a direct launch only checks the executable's own ad-hoc signature. Returns the
 * executable's path.
 */
export function syntheticElectronCopy({
  electronApp,
  bundle,
  bundleId,
  version,
  updaterCjs,
  feedUrl,
  markerFile = null
}) {
  mkdirSync(dirname(bundle), { recursive: true })
  // An APFS clone: fast and no extra space.
  execFileSync('cp', ['-cR', electronApp, bundle])
  const executable = join(bundle, 'Contents', 'MacOS', 'Videorc')
  renameSync(
    join(bundle, 'Contents', 'MacOS', plistValue(electronApp, 'CFBundleExecutable')),
    executable
  )
  const info = join(bundle, 'Contents', 'Info.plist')
  execFileSync('plutil', ['-replace', 'CFBundleExecutable', '-string', 'Videorc', info])
  execFileSync('plutil', ['-replace', 'CFBundleIdentifier', '-string', bundleId, info])
  const resources = join(bundle, 'Contents', 'Resources')
  const appDir = join(resources, 'app')
  mkdirSync(appDir, { recursive: true })
  writeFileSync(
    join(appDir, 'package.json'),
    `${JSON.stringify({ name: 'videorc', productName: 'Videorc', version, main: 'main.cjs' })}\n`
  )
  writeFileSync(join(appDir, 'main.cjs'), readFileSync(MAIN))
  copyFileSync(updaterCjs, join(appDir, 'updater.cjs'))
  // What electron-builder bakes into an installed build.
  writeFileSync(
    join(resources, 'app-update.yml'),
    `provider: generic\nurl: ${feedUrl}\nupdaterCacheDirName: videorc-rehearsal-updater\n`
  )
  if (markerFile) writeFileSync(join(resources, markerFile), '')
  return executable
}
