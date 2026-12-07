#!/usr/bin/env node
// Plan 260 S5.1a: notarise and staple a signed GPUI Videorc.app, and with --dmg
// make, sign, notarise and staple its DMG. The release guide's steps 4 and 5
// (`.claude/skills/videorc-release/gpui.md`); the logic is
// `scripts/lib/gpui-notarize.mjs`.
//
//   pnpm notarize:gpui:macos -- --app <Videorc.app> [--dmg] [--out DIR]
//       [--identity <name|hash>] [--team-id C2PA37RB58] [--keychain-profile NAME]
//       [--evidence DIR] [--force] [--print-plan]
//
// The app must already be signed with the Developer ID (`pnpm sign:gpui:macos:local
// -- --identity ...`). An app that already carries a valid ticket is not sent
// again unless --force. The DMG is signed with the identity that signed the app
// unless --identity names another. --evidence writes notarization.json and Apple's
// logs. --print-plan reads the app's signature and the credential source, prints
// what would run, and sends nothing.
//
// Nothing here uploads or publishes. Run `pnpm feed:gpui` on the stapled app next.
import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import {
  DEFAULT_TEAM_ID,
  cleanupOnInterrupt,
  notarizeGpuiMac,
  parseCodesignDetails,
  requireDeveloperIdSignature,
  resolveNotaryCredentials,
  spawnRun,
  spawnRunAsync,
  summaryOf
} from './lib/gpui-notarize.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const log = (line) => console.log(`[notarize-gpui-macos] ${line}`)
const USAGE =
  'pnpm notarize:gpui:macos -- --app <Videorc.app> [--dmg] [--out DIR] [--identity ID] [--team-id TEAM] [--keychain-profile NAME] [--evidence DIR] [--force] [--print-plan]'

function parseArgs(argv) {
  const options = {}
  const valued = ['--app', '--out', '--identity', '--team-id', '--keychain-profile', '--evidence']
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--') continue
    if (valued.includes(arg)) {
      if (index + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++index]
    } else if (arg === '--dmg') options.dmg = true
    else if (arg === '--force') options.force = true
    else if (arg === '--print-plan') options.printPlan = true
    else if (arg === '-h' || arg === '--help') options.help = true
    else throw new Error(`unknown argument ${arg}`)
  }
  return options
}

function makeDmg(app, out) {
  const args = [path.join(root, 'scripts/dmg-gpui-macos.mjs'), '--app', app, '--out', out]
  const result = spawnSync(process.execPath, args, { encoding: 'utf8' })
  if (result.status !== 0) {
    throw new Error(`dmg-gpui-macos failed: ${(result.stderr || result.stdout).trim()}`)
  }
  const last = result.stdout.trim().split('\n').at(-1) ?? ''
  const dmg = last.replace(/^\[dmg-gpui-macos\]\s*/, '').trim()
  if (!dmg.endsWith('.dmg')) throw new Error(`dmg-gpui-macos named no DMG: ${last}`)
  log(`DMG ${dmg}`)
  return dmg
}

function zipApp(app, zip) {
  const result = spawnRun('/usr/bin/ditto', [
    '-c',
    '-k',
    '--sequesterRsrc',
    '--keepParent',
    app,
    zip
  ])
  if (result.status !== 0) throw new Error(`ditto ${app} failed: ${result.stderr.trim()}`)
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(USAGE)
    return
  }
  if (!options.app) throw new Error(`--app is required\n${USAGE}`)
  if (process.platform !== 'darwin') throw new Error('notarisation runs on macOS')
  const app = path.resolve(options.app)
  const teamId = options['team-id'] ?? DEFAULT_TEAM_ID
  const credentials = resolveNotaryCredentials({ keychainProfile: options['keychain-profile'] })
  const credentialSource =
    credentials.kind === 'keychain-profile'
      ? `notarytool keychain profile ${credentials.profile}`
      : `APPLE_ID + app-specific password from ${credentials.source}, team ${credentials.teamId}, through a throwaway keychain (never on a command line)`

  if (options.printPlan) {
    const signature = spawnRun('/usr/bin/codesign', ['-dvv', app])
    const identity = requireDeveloperIdSignature(
      parseCodesignDetails(`${signature.stdout}\n${signature.stderr}`),
      { teamId, what: app }
    )
    const steps = [
      `check ${app}: signed by ${identity}, codesign --verify --deep --strict`,
      options.force
        ? 'ditto the app to a scratch zip, notarytool submit --wait, notarytool log'
        : 'unless the app already carries a valid ticket: ditto it to a scratch zip, notarytool submit --wait, notarytool log',
      'stapler staple + validate the app; spctl -t exec must say Notarized Developer ID'
    ]
    if (options.dmg) {
      steps.push(
        `dmg:gpui:macos from the stapled app into ${path.resolve(options.out ?? path.dirname(app))}`,
        `codesign --timestamp the DMG with ${options.identity ?? identity}`,
        'notarytool submit --wait + log the DMG; stapler staple + validate; spctl -t open must say Notarized Developer ID'
      )
    }
    log(`credentials: ${credentialSource}`)
    for (const [index, step] of steps.entries()) log(`plan ${index + 1}. ${step}`)
    log('PRINT-PLAN: nothing was sent to Apple')
    return
  }

  log(`credentials: ${credentialSource}`)
  const scratch = mkdtempSync(path.join(tmpdir(), 'videorc-gpui-notary-'))
  // The scratch zip goes too if a signal ends the run (a finally would not run).
  const unregister = cleanupOnInterrupt(() => rmSync(scratch, { recursive: true, force: true }))
  let record
  try {
    record = await notarizeGpuiMac({
      app,
      dmg: Boolean(options.dmg),
      identity: options.identity,
      teamId,
      force: Boolean(options.force),
      credentials,
      run: spawnRun,
      runLong: spawnRunAsync,
      zipApp,
      makeDmg: (stapledApp) =>
        makeDmg(stapledApp, path.resolve(options.out ?? path.dirname(stapledApp))),
      scratchZip: path.join(scratch, 'Videorc-app.zip'),
      log
    })
  } catch (error) {
    if (options.evidence && error?.notary?.log) {
      mkdirSync(options.evidence, { recursive: true })
      writeFileSync(path.join(options.evidence, 'rejected.notary-log.json'), error.notary.log)
      log(`Apple's log: ${path.join(options.evidence, 'rejected.notary-log.json')}`)
    }
    throw error
  } finally {
    unregister()
    rmSync(scratch, { recursive: true, force: true })
  }

  const summary = summaryOf(record)
  if (options.evidence) {
    const dir = path.resolve(options.evidence)
    mkdirSync(dir, { recursive: true })
    writeFileSync(path.join(dir, 'notarization.json'), `${JSON.stringify(summary, null, 2)}\n`)
    if (record.app.notarization?.log) {
      writeFileSync(path.join(dir, 'app.notary-log.json'), record.app.notarization.log)
    }
    if (record.dmg?.notarization?.log) {
      writeFileSync(path.join(dir, 'dmg.notary-log.json'), record.dmg.notarization.log)
    }
    log(`evidence in ${dir}`)
  }
  const appNotary = record.app.notarization
  log(
    `app: ${appNotary.reused ? 'already stapled' : `Accepted ${appNotary.id}`}, Gatekeeper ${record.app.gatekeeper.source}`
  )
  if (record.dmg) {
    log(
      `dmg: Accepted ${record.dmg.notarization.id}, Gatekeeper ${record.dmg.gatekeeper.source}, sha256 ${record.dmg.sha256}`
    )
  }
  log('done. Next: pnpm check:gpui-packaged-app -- --release --notarized, then pnpm feed:gpui')
}

main().catch((error) => {
  console.error(`[notarize-gpui-macos] ${error instanceof Error ? error.message : error}`)
  process.exitCode = 1
})
