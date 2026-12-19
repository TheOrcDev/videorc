import assert from 'node:assert/strict'
import { mkdtemp, readdir, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { after, describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  assertWindowsBetaAcceptanceRecord,
  compareWindowsBetaReleaseIds,
  loadValidatedWindowsBetaAcceptanceHistory,
  WINDOWS_BETA_OWNER_WAIVER_KIND,
  windowsBetaCandidateIdentity,
  windowsBetaInstallerFilename
} from './windows-beta-acceptance-record.mjs'
import { WINDOWS_OWNER_WAIVER_KIND } from './windows-acceptance-record.mjs'

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
const acceptanceDir = join(repoRoot, 'docs', 'acceptance')

const sourceCommit = 'b'.repeat(40)
const installerSha256 = 'a'.repeat(64)
const releaseId = '0.40.0-beta.1'
const filename = 'Videorc-0.40.0-win-x64.exe'
const sizeBytes = 139_311_064

const expectations = {
  filename,
  installerSha256,
  now: new Date('2026-10-10T00:00:00.000Z'),
  publisherName: 'Uros Miric',
  releasedAt: '2026-10-01T00:00:00.000Z',
  releaseId,
  sizeBytes,
  sourceCommit
}

function validWaiver(overrides = {}) {
  return {
    schemaVersion: 1,
    kind: WINDOWS_BETA_OWNER_WAIVER_KIND,
    status: 'OWNER_WAIVED',
    app: 'gpui',
    releaseId,
    sourceCommit,
    candidateIdentity: windowsBetaCandidateIdentity({ releaseId, sourceCommit, installerSha256 }),
    signRun: 'https://github.com/TheOrcDev/videorc/actions/runs/50377991993',
    installer: { filename, sha256: installerSha256, sizeBytes, publisherName: 'Uros Miric' },
    decidedAt: '2026-10-02T00:00:00.000Z',
    decidedBy: 'release-owner',
    basis: 'virtual-machine-acceptance',
    statement:
      'Windows 0.40.0 is a Beta on the release owner waiver. No physical acceptance pass ran on a Windows PC.',
    virtualMachineAcceptance: {
      result: 'PASS',
      passedChecks: 7,
      totalChecks: 7,
      evidenceUrl: 'https://github.com/TheOrcDev/videorc/pull/3213#issuecomment-7853380645'
    },
    physicalAcceptance: { performed: false },
    ...overrides
  }
}

function rejects(record, code, extra = {}) {
  assert.throws(() => assertWindowsBetaAcceptanceRecord(record, { ...expectations, ...extra }), {
    code
  })
}

describe('windows beta acceptance record', () => {
  it('accepts an owner waiver bound to the exact candidate', () => {
    assert.equal(
      assertWindowsBetaAcceptanceRecord(validWaiver(), expectations).releaseId,
      releaseId
    )
  })

  it('names the GPUI identity and the installer of the version', () => {
    assert.equal(
      windowsBetaCandidateIdentity({ releaseId, sourceCommit, installerSha256 }),
      `windows:gpui:${releaseId}:${sourceCommit}:sha256:${installerSha256}`
    )
    assert.equal(windowsBetaInstallerFilename(releaseId), filename)
    assert.throws(() => windowsBetaInstallerFilename('0.40.0-alpha.1'), {
      code: 'invalid-release-id'
    })
  })

  it('refuses an Electron Alpha waiver or any other kind as a Beta record', () => {
    rejects(validWaiver({ kind: WINDOWS_OWNER_WAIVER_KIND }), 'acceptance-kind-mismatch')
    rejects(validWaiver({ kind: 'videorc-windows-beta-acceptance' }), 'acceptance-kind-mismatch')
  })

  it('refuses a record for another candidate', () => {
    // The identity carries the hash, so another installer fails there first.
    rejects(validWaiver(), 'acceptance-candidateIdentity-mismatch', {
      installerSha256: 'c'.repeat(64)
    })
    const otherSha = 'c'.repeat(64)
    rejects(
      validWaiver({
        candidateIdentity: windowsBetaCandidateIdentity({
          releaseId,
          sourceCommit,
          installerSha256: otherSha
        })
      }),
      'acceptance-installer.sha256-mismatch',
      { installerSha256: otherSha }
    )
    rejects(validWaiver(), 'acceptance-sourceCommit-mismatch', { sourceCommit: 'd'.repeat(40) })
    rejects(validWaiver(), 'acceptance-installer.sizeBytes-mismatch', { sizeBytes: 1 })
    rejects(validWaiver(), 'acceptance-installer.publisherName-mismatch', {
      publisherName: 'Someone Else'
    })
    rejects(
      validWaiver({
        candidateIdentity: `windows:${releaseId}:${sourceCommit}:sha256:${installerSha256}`
      }),
      'acceptance-candidateIdentity-mismatch'
    )
    rejects(validWaiver({ app: 'electron' }), 'acceptance-app-mismatch')
  })

  it('never lets a waiver claim the physical pass', () => {
    rejects(
      validWaiver({ physicalAcceptance: { performed: true } }),
      'acceptance-physicalAcceptance.performed-mismatch'
    )
    rejects(validWaiver({ status: 'PASS' }), 'acceptance-status-mismatch')
    rejects(validWaiver({ statement: 'ok' }), 'acceptance-statement-missing')
  })

  it('refuses a statement that claims a physical pass, even beside the denial', () => {
    // The reviewer's case: no denial, a physical claim instead.
    rejects(
      validWaiver({
        statement:
          'Physical acceptance passed and a clean Windows PC verified this installer today.'
      }),
      'acceptance-statement-missing'
    )
    for (const claim of [
      'Physical acceptance passed later the same day.',
      'A clean Windows PC verified this installer today.',
      'It was installed on real hardware by the owner.'
    ]) {
      rejects(
        validWaiver({
          statement: `Windows 0.40.0 is a Beta on the release owner waiver. No physical acceptance pass ran on a Windows PC. ${claim}`
        }),
        'acceptance-statement-claims-physical-pass'
      )
    }
    // A reworded denial is not the canonical sentence.
    rejects(
      validWaiver({
        statement: 'Windows 0.40.0 is a Beta. No physical pass was done on any Windows computer.'
      }),
      'acceptance-statement-missing'
    )
  })

  it('needs a passing VM run with every check and a link to it', () => {
    const vm = validWaiver().virtualMachineAcceptance
    rejects(
      validWaiver({ virtualMachineAcceptance: { ...vm, passedChecks: 6 } }),
      'acceptance-virtualMachineAcceptance.passedChecks-mismatch'
    )
    rejects(
      validWaiver({ virtualMachineAcceptance: { ...vm, result: 'FAIL' } }),
      'acceptance-virtualMachineAcceptance.result-mismatch'
    )
    rejects(
      validWaiver({ virtualMachineAcceptance: { ...vm, evidenceUrl: 'https://example.com/x' } }),
      'acceptance-virtualMachineAcceptance.evidenceUrl-mismatch'
    )
    const { virtualMachineAcceptance: _omit, ...withoutVm } = validWaiver()
    rejects(withoutVm, 'invalid-record-keys')
    rejects(validWaiver({ basis: 'owner-declared-stable' }), 'acceptance-basis-mismatch')
  })

  it('refuses a bad sign run, extra fields and decisions outside the candidate window', () => {
    rejects(
      validWaiver({ signRun: 'https://github.com/other/repo/actions/runs/1' }),
      'acceptance-signRun-mismatch'
    )
    rejects(validWaiver({ candidateStoragePrefix: 'x' }), 'invalid-record-keys')
    rejects(validWaiver({ decidedAt: '2026-09-30T00:00:00.000Z' }), 'waiver-before-candidate')
    rejects(validWaiver({ decidedAt: '2026-11-30T00:00:00.000Z' }), 'waiver-in-future')
    rejects(validWaiver({ decidedAt: '2026-10-02' }), 'invalid-decidedAt')
  })

  it('orders release ids by number', () => {
    assert.ok(compareWindowsBetaReleaseIds('0.39.7-beta.1', '0.39.10-beta.1') < 0)
    assert.ok(compareWindowsBetaReleaseIds('0.39.7-beta.2', '0.39.7-beta.1') > 0)
  })
})

describe('committed windows beta records', () => {
  const scratch = []
  after(async () => {
    await Promise.all(scratch.map((dir) => rm(dir, { recursive: true, force: true })))
  })
  async function scratchDir(files) {
    const dir = await mkdtemp(join(tmpdir(), 'videorc-windows-beta-acceptance-'))
    scratch.push(dir)
    for (const [name, content] of Object.entries(files)) {
      await writeFile(
        join(dir, name),
        typeof content === 'string' ? content : JSON.stringify(content)
      )
    }
    return dir
  }

  it('validates every committed Windows Beta record', async () => {
    const dir = join(acceptanceDir, 'windows-beta')
    const files = (await readdir(dir)).filter((name) => name.endsWith('.json'))
    const ids = await loadValidatedWindowsBetaAcceptanceHistory(dir)
    assert.equal(ids.length, files.length)
    assert.ok(ids.includes('0.39.7-beta.1'))
  })

  it('loads valid records in order and an empty or missing folder as none', async () => {
    const dir = await scratchDir({ [`${releaseId}.json`]: validWaiver() })
    assert.deepEqual(await loadValidatedWindowsBetaAcceptanceHistory(dir), [releaseId])
    assert.deepEqual(await loadValidatedWindowsBetaAcceptanceHistory(join(dir, 'missing')), [])
  })

  it('fails on a stray file, broken JSON or the installer of another version', async () => {
    const stray = await scratchDir({ [`${releaseId}-waiver.json`]: validWaiver() })
    await assert.rejects(loadValidatedWindowsBetaAcceptanceHistory(stray), {
      code: 'unexpected-record-file'
    })
    const alphaName = await scratchDir({ '0.40.0-alpha.1.json': validWaiver() })
    await assert.rejects(loadValidatedWindowsBetaAcceptanceHistory(alphaName), {
      code: 'unexpected-record-file'
    })
    const broken = await scratchDir({ [`${releaseId}.json`]: '{' })
    await assert.rejects(loadValidatedWindowsBetaAcceptanceHistory(broken), {
      code: 'acceptance-record-json'
    })
    const otherVersion = await scratchDir({
      [`${releaseId}.json`]: validWaiver({
        installer: { ...validWaiver().installer, filename: 'Videorc-0.39.0-win-x64.exe' }
      })
    })
    await assert.rejects(loadValidatedWindowsBetaAcceptanceHistory(otherVersion), {
      code: 'acceptance-installer.filename-mismatch'
    })
  })
})
