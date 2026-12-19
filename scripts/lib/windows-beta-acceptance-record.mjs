// The public GPUI Windows Beta acceptance record.
//
// docs/acceptance/windows-beta/<x.y.z>-beta.N.json is the release owner's Beta
// waiver (`videorc-windows-beta-owner-waiver`), shaped like the Linux Beta one
// (`linux-acceptance-record.mjs`): it binds the exact signed installer, claims
// no physical gate, and says in plain words that no physical Windows PC pass
// ran. Its basis is the Windows 11 virtual machine acceptance run, whose result
// and evidence link it carries.
//
// Owner decision 2026-12-19 (Q348): the first GPUI Windows Beta,
// 0.39.7-beta.1, goes public on the VM acceptance (7/7 PASS), counted as an
// owner waiver because no physical Windows PC was used, as for Linux.
//
// Electron's Windows Alpha records (`windows-alpha/`, `windows-acceptance-record.mjs`)
// are a different track and are never read or written here: an Alpha record is
// refused as a Beta record. No physical Windows Beta PASS kind exists yet.

import { readdir, readFile } from 'node:fs/promises'
import { join } from 'node:path'

export const WINDOWS_BETA_OWNER_WAIVER_KIND = 'videorc-windows-beta-owner-waiver'
export const WINDOWS_BETA_OWNER_WAIVER_BASES = Object.freeze(['virtual-machine-acceptance'])
export const WINDOWS_BETA_RECORD_APP = 'gpui'

const BETA_RELEASE_ID = /^(\d+\.\d+\.\d+)-beta\.([1-9]\d*)$/
const BETA_RECORD_FILENAME = /^(\d+\.\d+\.\d+-beta\.[1-9]\d*)\.json$/
const SIGN_RUN_URL = /^https:\/\/github\.com\/TheOrcDev\/videorc\/actions\/runs\/\d+$/
// A PR comment, issue comment or committed file in the desktop repo.
const EVIDENCE_URL = /^https:\/\/github\.com\/TheOrcDev\/videorc\/(?:pull|issues|blob)\/\S+$/
// Every waiver statement carries this exact sentence. Outside it, the statement
// may not mention a physical pass, a PC or hardware at all, so it can never
// claim the test the waiver replaces (`physicalAcceptance.performed: false`).
export const WINDOWS_BETA_NO_PHYSICAL_PASS_SENTENCE =
  'No physical acceptance pass ran on a Windows PC.'
const PHYSICAL_CLAIM_WORDS = /physical|\bPCs?\b|hardware|real machine/i
const FUTURE_SKEW_MS = 5 * 60 * 1000

export class WindowsBetaAcceptanceRecordError extends Error {
  constructor(code, message) {
    super(message)
    this.name = 'WindowsBetaAcceptanceRecordError'
    this.code = code
  }
}

/** The installer a GPUI Windows Beta of `<x.y.z>-beta.N` ships. */
export function windowsBetaInstallerFilename(releaseId) {
  const match = BETA_RELEASE_ID.exec(String(releaseId ?? ''))
  if (!match) {
    throw new WindowsBetaAcceptanceRecordError(
      'invalid-release-id',
      'A Windows Beta releaseId must be <x.y.z>-beta.N.'
    )
  }
  return `Videorc-${match[1]}-win-x64.exe`
}

/** windows:gpui:<releaseId>:<sourceCommit>:sha256:<installerSha256> */
export function windowsBetaCandidateIdentity({ releaseId, sourceCommit, installerSha256 }) {
  windowsBetaInstallerFilename(releaseId)
  requireCommit(sourceCommit, 'sourceCommit')
  requireSha256(installerSha256, 'installerSha256')
  return `windows:${WINDOWS_BETA_RECORD_APP}:${releaseId}:${sourceCommit}:sha256:${installerSha256}`
}

/**
 * Validate one Windows Beta record against the exact candidate.
 *
 * expectations: { releaseId, sourceCommit, installerSha256, filename,
 *   sizeBytes?, publisherName?, releasedAt?, now? }
 */
export function assertWindowsBetaAcceptanceRecord(record, expectations) {
  if (!isObject(record)) {
    throw new WindowsBetaAcceptanceRecordError(
      'invalid-acceptance-record',
      'Windows Beta acceptance record must be a JSON object.'
    )
  }
  if (record.kind !== WINDOWS_BETA_OWNER_WAIVER_KIND) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-kind-mismatch',
      `A Windows Beta record must be a ${WINDOWS_BETA_OWNER_WAIVER_KIND}; no physical Windows Beta PASS kind exists yet, and an Alpha record is never a Beta record.`
    )
  }
  assertKeys(
    record,
    [
      'schemaVersion',
      'kind',
      'status',
      'app',
      'releaseId',
      'sourceCommit',
      'candidateIdentity',
      'signRun',
      'installer',
      'decidedAt',
      'decidedBy',
      'basis',
      'statement',
      'virtualMachineAcceptance',
      'physicalAcceptance'
    ],
    [],
    'record'
  )
  requireEqual(record.schemaVersion, 1, 'schemaVersion')
  requireEqual(record.status, 'OWNER_WAIVED', 'status')
  requireEqual(record.app, WINDOWS_BETA_RECORD_APP, 'app')
  requireEqual(record.releaseId, expectations.releaseId, 'releaseId')
  requireEqual(record.sourceCommit, expectations.sourceCommit, 'sourceCommit')
  requireEqual(
    record.candidateIdentity,
    windowsBetaCandidateIdentity({
      installerSha256: expectations.installerSha256,
      releaseId: expectations.releaseId,
      sourceCommit: expectations.sourceCommit
    }),
    'candidateIdentity'
  )
  if (typeof record.signRun !== 'string' || !SIGN_RUN_URL.test(record.signRun)) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-signRun-mismatch',
      'signRun must be the https://github.com/TheOrcDev/videorc/actions/runs/<id> URL of the signing run.'
    )
  }

  assertKeys(
    record.installer,
    ['filename', 'sha256', 'sizeBytes', 'publisherName'],
    [],
    'installer'
  )
  requireEqual(record.installer.filename, expectations.filename, 'installer.filename')
  requireEqual(
    record.installer.filename,
    windowsBetaInstallerFilename(record.releaseId),
    'installer.filename'
  )
  requireSha256(record.installer.sha256, 'installer.sha256')
  requireEqual(record.installer.sha256, expectations.installerSha256, 'installer.sha256')
  if (!Number.isSafeInteger(record.installer.sizeBytes) || record.installer.sizeBytes <= 0) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-installer.sizeBytes-mismatch',
      'installer.sizeBytes must be a positive integer.'
    )
  }
  if (expectations.sizeBytes !== undefined) {
    requireEqual(record.installer.sizeBytes, expectations.sizeBytes, 'installer.sizeBytes')
  }
  if (
    typeof record.installer.publisherName !== 'string' ||
    !record.installer.publisherName.trim()
  ) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-installer.publisherName-mismatch',
      'installer.publisherName must name the Authenticode publisher.'
    )
  }
  if (expectations.publisherName !== undefined) {
    requireEqual(
      record.installer.publisherName,
      expectations.publisherName,
      'installer.publisherName'
    )
  }

  const decidedAt = canonicalTimestamp(record.decidedAt, 'decidedAt')
  if (
    expectations.releasedAt &&
    decidedAt < canonicalTimestamp(expectations.releasedAt, 'releasedAt')
  ) {
    throw new WindowsBetaAcceptanceRecordError(
      'waiver-before-candidate',
      'decidedAt must not predate the candidate releasedAt timestamp.'
    )
  }
  const now = expectations.now instanceof Date ? expectations.now : new Date()
  if (decidedAt.getTime() > now.getTime() + FUTURE_SKEW_MS) {
    throw new WindowsBetaAcceptanceRecordError(
      'waiver-in-future',
      'decidedAt must not be in the future.'
    )
  }
  requireEqual(record.decidedBy, 'release-owner', 'decidedBy')
  if (!WINDOWS_BETA_OWNER_WAIVER_BASES.includes(record.basis)) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-basis-mismatch',
      `Owner waiver basis must be one of: ${WINDOWS_BETA_OWNER_WAIVER_BASES.join(', ')}.`
    )
  }
  if (
    typeof record.statement !== 'string' ||
    !record.statement.includes(WINDOWS_BETA_NO_PHYSICAL_PASS_SENTENCE)
  ) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-statement-missing',
      `A Windows Beta owner waiver statement must say, word for word: "${WINDOWS_BETA_NO_PHYSICAL_PASS_SENTENCE}"`
    )
  }
  if (
    PHYSICAL_CLAIM_WORDS.test(
      record.statement.split(WINDOWS_BETA_NO_PHYSICAL_PASS_SENTENCE).join(' ')
    )
  ) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-statement-claims-physical-pass',
      'Outside the no-physical-pass sentence, a Windows Beta waiver statement may not mention a physical pass, a PC or hardware.'
    )
  }

  // The basis: every check of the VM run passed, and the record links to it.
  const vm = record.virtualMachineAcceptance
  assertKeys(
    vm,
    ['result', 'passedChecks', 'totalChecks', 'evidenceUrl'],
    [],
    'virtualMachineAcceptance'
  )
  requireEqual(vm.result, 'PASS', 'virtualMachineAcceptance.result')
  if (!Number.isSafeInteger(vm.totalChecks) || vm.totalChecks <= 0) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-virtualMachineAcceptance.totalChecks-mismatch',
      'virtualMachineAcceptance.totalChecks must be a positive integer.'
    )
  }
  requireEqual(vm.passedChecks, vm.totalChecks, 'virtualMachineAcceptance.passedChecks')
  if (typeof vm.evidenceUrl !== 'string' || !EVIDENCE_URL.test(vm.evidenceUrl)) {
    throw new WindowsBetaAcceptanceRecordError(
      'acceptance-virtualMachineAcceptance.evidenceUrl-mismatch',
      'virtualMachineAcceptance.evidenceUrl must link to the run result in TheOrcDev/videorc.'
    )
  }

  // A waiver may never claim the test it replaces.
  assertKeys(record.physicalAcceptance, ['performed'], [], 'physicalAcceptance')
  requireEqual(record.physicalAcceptance.performed, false, 'physicalAcceptance.performed')
  return record
}

/**
 * Validate every committed Windows Beta record. A file that is not named
 * <x.y.z>-beta.N.json fails, so nothing hides beside the records. Each record
 * must agree with itself (identity from its own fields, the installer of its
 * own version). Returns the release ids in release order.
 */
export async function loadValidatedWindowsBetaAcceptanceHistory(directory) {
  let names
  try {
    names = await readdir(directory)
  } catch (error) {
    if (error?.code === 'ENOENT') return []
    throw error
  }
  const releaseIds = []
  for (const name of names) {
    if (!name.endsWith('.json')) continue
    const match = BETA_RECORD_FILENAME.exec(name)
    if (!match) {
      throw new WindowsBetaAcceptanceRecordError(
        'unexpected-record-file',
        `${name} is not a Windows Beta record name (<x.y.z>-beta.N.json).`
      )
    }
    releaseIds.push(match[1])
  }
  releaseIds.sort(compareWindowsBetaReleaseIds)
  for (const releaseId of releaseIds) {
    let record
    try {
      record = JSON.parse(await readFile(join(directory, `${releaseId}.json`), 'utf8'))
    } catch (error) {
      throw new WindowsBetaAcceptanceRecordError(
        'acceptance-record-json',
        `Windows Beta record ${releaseId} is not valid JSON: ${error?.message ?? 'parse error'}.`
      )
    }
    assertWindowsBetaAcceptanceRecord(record, {
      filename: windowsBetaInstallerFilename(releaseId),
      installerSha256: record?.installer?.sha256,
      releaseId,
      sourceCommit: record?.sourceCommit
    })
  }
  return releaseIds
}

export function compareWindowsBetaReleaseIds(left, right) {
  const parse = (id) => {
    const match = /^(\d+)\.(\d+)\.(\d+)-beta\.(\d+)$/.exec(id)
    if (!match) {
      throw new WindowsBetaAcceptanceRecordError(
        'invalid-release-id',
        `Bad Windows Beta releaseId ${id}.`
      )
    }
    return match.slice(1).map(Number)
  }
  const a = parse(left)
  const b = parse(right)
  for (let index = 0; index < a.length; index += 1) {
    if (a[index] !== b[index]) return a[index] - b[index]
  }
  return 0
}

function canonicalTimestamp(value, label) {
  const milliseconds = typeof value === 'string' ? Date.parse(value) : Number.NaN
  if (!Number.isFinite(milliseconds) || new Date(milliseconds).toISOString() !== value) {
    throw new WindowsBetaAcceptanceRecordError(
      `invalid-${label}`,
      `Acceptance ${label} must be a canonical UTC ISO-8601 timestamp.`
    )
  }
  return new Date(milliseconds)
}

function assertKeys(value, requiredKeys, optionalKeys, label) {
  if (!isObject(value)) {
    throw new WindowsBetaAcceptanceRecordError(
      `invalid-${label}`,
      `Acceptance ${label} must be an object.`
    )
  }
  const allowed = new Set([...requiredKeys, ...optionalKeys])
  if (
    requiredKeys.some((key) => !(key in value)) ||
    Object.keys(value).some((key) => !allowed.has(key))
  ) {
    throw new WindowsBetaAcceptanceRecordError(
      `invalid-${label}-keys`,
      `Acceptance ${label} has missing or unsupported fields.`
    )
  }
}

function requireEqual(actual, expected, label) {
  if (actual !== expected) {
    throw new WindowsBetaAcceptanceRecordError(
      `acceptance-${label}-mismatch`,
      `Acceptance ${label} does not match the exact candidate contract.`
    )
  }
}

function requireSha256(value, label) {
  if (typeof value !== 'string' || !/^[a-f0-9]{64}$/.test(value)) {
    throw new WindowsBetaAcceptanceRecordError(
      `acceptance-${label}-mismatch`,
      `${label} must be a lowercase SHA-256 digest.`
    )
  }
}

function requireCommit(value, label) {
  if (typeof value !== 'string' || !/^[a-f0-9]{40}$/.test(value)) {
    throw new WindowsBetaAcceptanceRecordError(
      `acceptance-${label}-mismatch`,
      `${label} must be a lowercase 40-character Git SHA.`
    )
  }
}

function isObject(value) {
  return Boolean(value && typeof value === 'object' && !Array.isArray(value))
}
