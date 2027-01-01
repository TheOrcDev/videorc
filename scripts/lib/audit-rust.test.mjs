import assert from 'node:assert/strict'
import test from 'node:test'

import {
  acceptedUnmaintainedAdvisories,
  acceptedVulnerabilities,
  ignoredAdvisories,
  rustAuditCommands
} from '../audit-rust.mjs'

const ignored = [
  '--ignore',
  'RUSTSEC-2026-0370',
  '--ignore',
  'RUSTSEC-2026-0371',
  '--ignore',
  'RUSTSEC-2026-0372',
  '--ignore',
  'RUSTSEC-2026-0543',
  '--ignore',
  'RUSTSEC-2024-0384',
  '--ignore',
  'RUSTSEC-2024-0436',
  '--ignore',
  'RUSTSEC-2026-0206',
  '--ignore',
  'RUSTSEC-2026-0192',
  '--ignore',
  'RUSTSEC-2026-0724',
  '--ignore',
  'RUSTSEC-2026-0740',
  '--ignore',
  'RUSTSEC-2026-0741',
  '--ignore',
  'RUSTSEC-2026-0752'
]

const today = '2026-12-30'

test('Rust audit clones a fresh database through system Git before auditing offline', () => {
  assert.deepEqual(
    rustAuditCommands({ databasePath: '/cache/rustsec', databaseExists: false, today }),
    [
      ['git', ['clone', '--quiet', 'https://github.com/RustSec/advisory-db.git', '/cache/rustsec']],
      ['cargo', ['fetch', '--locked']],
      ['cargo', ['audit', '--db', '/cache/rustsec', '--no-fetch', '--deny', 'warnings', ...ignored]]
    ]
  )
})

test('Rust audit fast-forwards its cached database before auditing offline', () => {
  assert.deepEqual(
    rustAuditCommands({ databasePath: '/cache/rustsec', databaseExists: true, today }),
    [
      ['git', ['-C', '/cache/rustsec', 'pull', '--ff-only', '--quiet']],
      ['cargo', ['fetch', '--locked']],
      ['cargo', ['audit', '--db', '/cache/rustsec', '--no-fetch', '--deny', 'warnings', ...ignored]]
    ]
  )
})

test('Rust audit ignores only the named unmaintained notices, each with its source', () => {
  for (const advisory of acceptedUnmaintainedAdvisories) {
    assert.match(advisory.id, /^RUSTSEC-\d{4}-\d{4}$/)
    assert.ok(advisory.crate, `${advisory.id} names its crate`)
    assert.ok(advisory.via, `${advisory.id} names the dependency that pulls it in`)
    assert.match(advisory.reviewed, /^\d{4}-\d{2}-\d{2}$/, `${advisory.id} names its review day`)
  }
  assert.deepEqual(
    acceptedUnmaintainedAdvisories.map(({ id }) => id),
    [
      'RUSTSEC-2026-0370',
      'RUSTSEC-2026-0371',
      'RUSTSEC-2026-0372',
      'RUSTSEC-2026-0543',
      'RUSTSEC-2024-0384',
      'RUSTSEC-2024-0436',
      'RUSTSEC-2026-0206',
      'RUSTSEC-2026-0192'
    ]
  )
})

test('Rust audit accepts named vulnerabilities only until their last day', () => {
  assert.deepEqual(
    acceptedVulnerabilities.map(({ id, until }) => [id, until]),
    [
      ['RUSTSEC-2026-0724', '2027-01-31'],
      ['RUSTSEC-2026-0740', '2027-01-31'],
      ['RUSTSEC-2026-0741', '2027-01-31'],
      ['RUSTSEC-2026-0752', '2027-01-31']
    ]
  )
  for (const advisory of acceptedVulnerabilities) {
    assert.match(advisory.id, /^RUSTSEC-\d{4}-\d{4}$/)
    assert.ok(advisory.crate, `${advisory.id} names its crate`)
    assert.ok(advisory.via, `${advisory.id} names the dependency that pulls it in`)
    assert.match(advisory.reviewed, /^\d{4}-\d{2}-\d{2}$/, `${advisory.id} names its review day`)
    assert.match(advisory.until, /^\d{4}-\d{2}-\d{2}$/, `${advisory.id} names its last day`)
  }
  for (const id of [
    'RUSTSEC-2026-0724',
    'RUSTSEC-2026-0740',
    'RUSTSEC-2026-0741',
    'RUSTSEC-2026-0752'
  ]) {
    assert.ok(ignoredAdvisories('2027-01-31').includes(id), `${id} is ignored on its last day`)
    assert.ok(!ignoredAdvisories('2027-02-01').includes(id), `${id} expires the day after`)
  }
  assert.equal(ignoredAdvisories('2027-02-01').length, acceptedUnmaintainedAdvisories.length)
})
