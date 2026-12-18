import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

import { createFakeS3Target } from './fake-s3-target.mjs'
import {
  CHANGELOG_KEY,
  ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY,
  GPUI_MACOS_DOWNLOAD_MANIFEST_KEY,
  assertGpuiPublishKeys,
  buildGpuiMacosDownloadManifest,
  formatGpuiPublishPlan,
  parseGpuiReleaseId,
  planGpuiLinuxChangelog,
  planGpuiMacosDownload,
  prepareGpuiChangelog,
  publishGpuiDownload,
  readPublishedChangelogs,
  verifyGpuiDownload,
  withChangelog
} from './gpui-download-publish.mjs'
import { gpuiRecordProblems } from './gpui-release-record.mjs'
import { readRemoteTextObject } from './windows-release-publication.mjs'

const RELEASE_ID = '0.39.1-beta.1'
const LINUX_ID = '0.39.1-alpha.1'
const DMG = 'Videorc-0.39.1-mac-arm64.dmg'
const DMG_BYTES = Buffer.from('the signed, notarised GPUI DMG')
const COMMIT = 'c'.repeat(40)
const GENERATED_AT = '2026-12-20T10:00:00.000Z'
const scratch = () => mkdtempSync(join(tmpdir(), 'videorc-gpui-publish-test-'))
const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex')

function record(overrides = {}) {
  return {
    schema: 1,
    product: 'Videorc',
    app: 'gpui',
    platform: 'macos',
    architecture: 'arm64',
    version: '0.39.1',
    bridge: { version: '0.39.0', sourceCommit: 'b'.repeat(40) },
    gpui: { version: '0.39.1', sourceCommit: COMMIT },
    signing: { teamId: 'C2PA37RB58', notarized: true, stapled: true },
    dmg: { filename: DMG, sha256: sha256(DMG_BYTES), sizeBytes: DMG_BYTES.length },
    update: {
      prefix: 'updates/gpui/macos',
      feedFile: 'latest-mac.yml',
      feedSha256: 'f'.repeat(64),
      zip: 'Videorc-0.39.1-mac-arm64.zip',
      zipSize: 9,
      zipSha512: 'x',
      releaseDate: '2026-12-20T02:00:00.000Z'
    },
    validatedAt: '2026-12-20T03:00:00.000Z',
    ...overrides
  }
}

function candidate(dir, { recordOverrides = {}, dmgBytes = DMG_BYTES, dmgName = DMG } = {}) {
  const recordPath = join(dir, 'gpui-release.json')
  const dmgPath = join(dir, dmgName)
  writeFileSync(recordPath, `${JSON.stringify(record(recordOverrides), null, 2)}\n`)
  writeFileSync(dmgPath, dmgBytes)
  return { recordPath, dmgPath }
}

function entry(version, platforms, overrides = {}) {
  const channel = version.includes('-alpha.')
    ? 'alpha'
    : version.includes('-beta.')
      ? 'beta'
      : 'stable'
  return {
    version,
    date: '2026-12-20',
    channel,
    platforms,
    title: `Videorc ${version}`,
    summary: `What ${version} brings.`,
    highlights: ['One thing'],
    body: `## ${version}\n\nThe notes.`,
    ...overrides
  }
}

const OLD_MAC = entry('0.38.0-beta.1', ['macos'], { date: '2026-12-01' })
const OLD_LINUX = entry('0.37.1-alpha.1', ['linux'], { date: '2026-11-20' })
const MAC = entry(RELEASE_ID, ['macos'])
const LINUX = entry(LINUX_ID, ['linux'])
const LOCAL = [MAC, LINUX, OLD_MAC, OLD_LINUX]

const published = (entries, generatedAt = '2026-12-01T00:00:00.000Z') => ({
  schemaVersion: 1,
  generatedAt,
  entries
})

test('a record fixture the release record code accepts', () => {
  assert.deepEqual(gpuiRecordProblems(record()), [])
})

test('release ids: macOS publishes a -beta.N, Linux an -alpha.N or (from 0.39.2) a -beta.N', () => {
  assert.deepEqual(parseGpuiReleaseId('macos', RELEASE_ID), { version: '0.39.1', number: 1 })
  assert.deepEqual(parseGpuiReleaseId('linux', LINUX_ID), { version: '0.39.1', number: 1 })
  assert.deepEqual(parseGpuiReleaseId('linux', '0.39.2-beta.1'), { version: '0.39.2', number: 1 })
  for (const [platform, id] of [
    ['macos', LINUX_ID],
    ['macos', '0.39.1'],
    ['macos', '0.39.1-beta.0'],
    ['linux', '0.39.1'],
    ['linux', '0.39.2-beta.0'],
    ['linux', '0.39.2-rc.1'],
    ['linux', '../0.39.1-alpha.1']
  ]) {
    assert.throws(() => parseGpuiReleaseId(platform, id), /is not a GPUI/, `${platform} ${id}`)
  }
  // Gaps B1: Windows is a GPUI platform too, as a Beta only (never Electron's
  // -alpha.1; gpui-windows-release.test.mjs has the rest).
  assert.throws(() => parseGpuiReleaseId('windows', '0.39.2-alpha.1'), /X\.Y\.Z-beta\.N/)
  assert.throws(
    () => parseGpuiReleaseId('ios', '0.39.2-beta.1'),
    /--platform is macos, linux or windows/
  )
})

test('the macOS key layout: the DMG, its .sha256 and release.json once, then the GPUI pointer', async () => {
  const dir = scratch()
  try {
    const plan = await planGpuiMacosDownload({ ...candidate(dir), releaseId: RELEASE_ID })
    assert.deepEqual(
      plan.artifacts.map(({ objectKey, immutable, contentType }) => [
        objectKey,
        immutable,
        contentType
      ]),
      [
        [`releases/macos/${RELEASE_ID}/${DMG}`, true, 'application/x-apple-diskimage'],
        [`releases/macos/${RELEASE_ID}/${DMG}.sha256`, true, 'text/plain; charset=utf-8'],
        [`releases/macos/${RELEASE_ID}/release.json`, true, 'application/json'],
        [GPUI_MACOS_DOWNLOAD_MANIFEST_KEY, false, 'application/json']
      ]
    )
    assert.equal(GPUI_MACOS_DOWNLOAD_MANIFEST_KEY, 'releases/macos/gpui/latest/release.json')
    const [dmg, checksum, versioned, latest] = plan.artifacts
    assert.equal(dmg.sha256, sha256(DMG_BYTES))
    assert.equal(checksum.body.toString(), `${sha256(DMG_BYTES)}  ${DMG}\n`)
    assert.deepEqual(versioned.body, latest.body)
    for (const artifact of plan.artifacts.slice(1)) {
      assert.equal(artifact.sha256, sha256(artifact.body))
      assert.equal(artifact.sizeBytes, artifact.body.byteLength)
    }
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the DMG must be the one the record names, byte for byte', async () => {
  const dir = scratch()
  try {
    await assert.rejects(
      planGpuiMacosDownload({
        ...candidate(dir, { dmgBytes: Buffer.from('another build') }),
        releaseId: RELEASE_ID
      }),
      /is not the DMG the record describes/
    )
    await assert.rejects(
      planGpuiMacosDownload({
        ...candidate(dir, { dmgName: 'Videorc-0.39.1-mac-x64.dmg' }),
        releaseId: RELEASE_ID
      }),
      /the record names Videorc-0.39.1-mac-arm64.dmg/
    )
    await assert.rejects(
      planGpuiMacosDownload({ ...candidate(dir), releaseId: '0.39.2-beta.1' }),
      /is not the record's version 0.39.1/
    )
    await assert.rejects(
      planGpuiMacosDownload({
        ...candidate(dir, {
          recordOverrides: { gpui: { version: '0.39.1', sourceCommit: 'nope' } }
        }),
        releaseId: RELEASE_ID
      }),
      /the GPUI release record: the GPUI commit/
    )
    await assert.rejects(
      planGpuiMacosDownload({
        recordPath: join(dir, 'missing.json'),
        dmgPath: join(dir, DMG),
        releaseId: RELEASE_ID
      }),
      /release:record:gpui:macos/
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test("the manifest is Electron's release.json shape for the GPUI DMG, deterministic", () => {
  const manifest = buildGpuiMacosDownloadManifest({ record: record(), releaseId: RELEASE_ID })
  assert.deepEqual(manifest, {
    product: 'Videorc',
    app: 'gpui',
    channel: 'beta',
    releaseId: RELEASE_ID,
    displayVersion: '0.39.1 beta 1',
    bundleVersion: '0.39.1',
    platform: 'macos',
    architecture: 'arm64',
    filename: DMG,
    // videorc-web presigns a macOS download only under releases/macos/<releaseId>/.
    objectKey: `releases/macos/${RELEASE_ID}/${DMG}`,
    sha256: sha256(DMG_BYTES),
    sizeBytes: DMG_BYTES.length,
    minimumMacOS: 'macOS 13 Ventura or later',
    releasedAt: '2026-12-20T02:00:00.000Z',
    releaseNotesUrl: `https://www.videorc.com/releases/${RELEASE_ID}`,
    sourceCommit: COMMIT
  })
  assert.deepEqual(
    buildGpuiMacosDownloadManifest({ record: record(), releaseId: RELEASE_ID }),
    manifest
  )
})

test("unknown keys are refused: Electron's manifest, every feed, other folders", () => {
  const mac = { platform: 'macos', releaseId: RELEASE_ID, dmgFilename: DMG }
  assertGpuiPublishKeys(
    [
      { objectKey: `releases/macos/${RELEASE_ID}/${DMG}` },
      { objectKey: GPUI_MACOS_DOWNLOAD_MANIFEST_KEY },
      { objectKey: CHANGELOG_KEY }
    ],
    mac
  )
  const refused = [
    [ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY, /Electron's download manifest/],
    ['updates/macos/latest-mac.yml', /update feeds/],
    ['updates/gpui/macos/latest-mac.yml', /update feeds/],
    ['updates/macos/Videorc-0.39.1-mac-arm64.zip', /update feeds/],
    ['releases/macos/0.39.0-beta.1/release.json', /is not one of/],
    [`releases/macos/${RELEASE_ID}/other.dmg`, /is not one of/],
    [`releases/macos/${RELEASE_ID}/sub/release.json`, /is not one of/],
    ['releases/macos/gpui/latest/extra.json', /is not one of/],
    ['releases/windows/latest/release.json', /Electron's download manifest/],
    ['releases/windows/gpui/latest/release.json', /is not one of/],
    ['changelog/changelog.md', /is not one of/]
  ]
  for (const [objectKey, why] of refused) {
    assert.throws(() => assertGpuiPublishKeys([{ objectKey }], mac), why, objectKey)
  }
  const linux = { platform: 'linux', releaseId: LINUX_ID }
  assertGpuiPublishKeys([{ objectKey: CHANGELOG_KEY }], linux)
  for (const objectKey of [
    GPUI_MACOS_DOWNLOAD_MANIFEST_KEY,
    `releases/linux-alpha/${LINUX_ID}/release.json`
  ]) {
    assert.throws(() => assertGpuiPublishKeys([{ objectKey }], linux), /refuses/, objectKey)
  }
})

test('the changelog merge keeps every published entry and adds only this release', () => {
  const remote = published([OLD_MAC, OLD_LINUX, entry('0.38.5-alpha.1', ['windows'])])
  const changelog = prepareGpuiChangelog({
    entries: LOCAL,
    generatedAt: GENERATED_AT,
    platform: 'macos',
    releaseId: RELEASE_ID,
    remotes: [{ name: 'neon', document: remote }]
  })
  assert.deepEqual(
    changelog.document.entries.map((item) => item.version),
    [RELEASE_ID, '0.38.5-alpha.1', OLD_MAC.version, OLD_LINUX.version]
  )
  assert.equal(changelog.document.generatedAt, GENERATED_AT)
  assert.equal(changelog.added, true)
  assert.equal(changelog.unchanged, false)
  assert.equal(changelog.publishedVersions, 3)
  // The Linux entry at the same version waits for the Linux publication.
  assert.deepEqual(changelog.withheld, [{ version: LINUX_ID, platforms: ['linux'] }])
})

test('one entry for two platforms: each publish lists only the platforms that are out (0.39.2)', () => {
  const SHARED = '0.39.2-beta.1'
  const both = entry(SHARED, ['macos', 'linux'])
  // macOS first: the entry goes out listing macOS only, so Linux's notice stays quiet.
  const mac = prepareGpuiChangelog({
    entries: [both, OLD_MAC],
    generatedAt: GENERATED_AT,
    platform: 'macos',
    releaseId: SHARED,
    remotes: [{ name: 'neon', document: published([OLD_MAC]) }]
  })
  const macEntry = mac.document.entries.find((item) => item.version === SHARED)
  assert.deepEqual(macEntry.platforms, ['macos'])
  // Then Linux adds itself to the published entry; nothing else changes.
  const linux = prepareGpuiChangelog({
    entries: [both, OLD_MAC],
    generatedAt: GENERATED_AT,
    platform: 'linux',
    releaseId: SHARED,
    remotes: [{ name: 'neon', document: mac.document }]
  })
  const linuxEntry = linux.document.entries.find((item) => item.version === SHARED)
  assert.deepEqual(linuxEntry.platforms, ['macos', 'linux'])
  assert.deepEqual({ ...linuxEntry, platforms: [] }, { ...macEntry, platforms: [] })
  assert.equal(linux.added, false)
  // A repeat of either publish changes nothing.
  for (const platform of ['linux', 'macos']) {
    const again = prepareGpuiChangelog({
      entries: [both, OLD_MAC],
      generatedAt: GENERATED_AT,
      platform,
      releaseId: SHARED,
      remotes: [{ name: 'neon', document: linux.document }]
    })
    assert.equal(again.unchanged, true, platform)
  }
  // The Linux publish never edits the words macOS published.
  assert.throws(
    () =>
      prepareGpuiChangelog({
        entries: [{ ...both, summary: 'Different words.' }, OLD_MAC],
        generatedAt: GENERATED_AT,
        platform: 'linux',
        releaseId: SHARED,
        remotes: [{ name: 'neon', document: mac.document }]
      }),
    /conflicts with the trusted repository entry/
  )
  // An entry that does not list Linux is never published for Linux.
  assert.throws(
    () =>
      prepareGpuiChangelog({
        entries: [entry(SHARED, ['macos']), OLD_MAC],
        generatedAt: GENERATED_AT,
        platform: 'linux',
        releaseId: SHARED,
        remotes: [{ name: 'neon', document: mac.document }]
      }),
    /must explicitly include platform "linux"/
  )
})

test('the changelog keeps an entry that only one origin has (never drops remote entries)', () => {
  const mirrorOnly = entry('0.38.4-beta.1', ['macos'], { date: '2026-12-10' })
  const changelog = prepareGpuiChangelog({
    entries: LOCAL,
    generatedAt: GENERATED_AT,
    platform: 'macos',
    releaseId: RELEASE_ID,
    remotes: [
      { name: 'hetzner', document: published([OLD_MAC, mirrorOnly]) },
      { name: 'neon', document: published([OLD_MAC]) }
    ]
  })
  assert.ok(changelog.document.entries.some((item) => item.version === mirrorOnly.version))
})

test('the changelog refuses origins that disagree, an entry without the platform, and a missing entry', () => {
  assert.throws(
    () =>
      prepareGpuiChangelog({
        entries: LOCAL,
        generatedAt: GENERATED_AT,
        platform: 'macos',
        releaseId: RELEASE_ID,
        remotes: [
          { name: 'hetzner', document: published([OLD_MAC]) },
          { name: 'neon', document: published([{ ...OLD_MAC, title: 'Edited' }]) }
        ]
      }),
    /the origins disagree on changelog entry 0.38.0-beta.1 .*release:sync:origins/
  )
  assert.throws(
    () =>
      prepareGpuiChangelog({
        entries: [entry(RELEASE_ID, ['linux']), OLD_MAC],
        generatedAt: GENERATED_AT,
        platform: 'macos',
        releaseId: RELEASE_ID,
        remotes: []
      }),
    /must explicitly include platform "macos"/
  )
  assert.throws(
    () =>
      prepareGpuiChangelog({
        entries: [OLD_MAC],
        generatedAt: GENERATED_AT,
        platform: 'macos',
        releaseId: RELEASE_ID,
        remotes: []
      }),
    /No changelog entry for release 0.39.1-beta.1/
  )
  assert.throws(
    () =>
      prepareGpuiChangelog({
        entries: LOCAL,
        generatedAt: GENERATED_AT,
        platform: 'macos',
        releaseId: RELEASE_ID,
        remotes: [{ name: 'neon', document: { entries: [] } }]
      }),
    /neon's changelog\/changelog.json/
  )
})

test('a changelog every origin already has is not rewritten', () => {
  const first = prepareGpuiChangelog({
    entries: LOCAL,
    generatedAt: GENERATED_AT,
    platform: 'macos',
    releaseId: RELEASE_ID,
    remotes: [{ name: 'neon', document: published([OLD_MAC]) }]
  })
  const again = prepareGpuiChangelog({
    entries: LOCAL,
    generatedAt: '2026-12-21T00:00:00.000Z',
    platform: 'macos',
    releaseId: RELEASE_ID,
    remotes: [
      { name: 'hetzner', document: first.document },
      { name: 'neon', document: first.document }
    ]
  })
  assert.equal(again.unchanged, true)
  assert.equal(again.added, false)
  const plan = withChangelog(planGpuiLinuxChangelog({ releaseId: LINUX_ID }), {
    ...again,
    unchanged: true
  })
  assert.deepEqual(plan.artifacts, [])
  // One origin still without it: written everywhere.
  const partial = prepareGpuiChangelog({
    entries: LOCAL,
    generatedAt: GENERATED_AT,
    platform: 'macos',
    releaseId: RELEASE_ID,
    remotes: [
      { name: 'hetzner', document: published([OLD_MAC]) },
      { name: 'neon', document: first.document }
    ]
  })
  assert.equal(partial.unchanged, false)
})

test("the Linux entry makes Electron's Linux notice see 0.39.1, and the macOS one does not", async () => {
  // A file URL, not a path: import() reads Windows' D:\ as a URL scheme.
  const { evaluateLinuxChangelog } = await import(
    new URL('../../apps/desktop/src/main/linux-update-notice.ts', import.meta.url).href
  )
  const afterMac = prepareGpuiChangelog({
    entries: LOCAL,
    generatedAt: GENERATED_AT,
    platform: 'macos',
    releaseId: RELEASE_ID,
    remotes: [{ name: 'neon', document: published([OLD_MAC, OLD_LINUX]) }]
  }).document
  assert.deepEqual(evaluateLinuxChangelog(afterMac, '0.37.1-alpha.1'), { kind: 'current' })
  const afterLinux = prepareGpuiChangelog({
    entries: LOCAL,
    generatedAt: GENERATED_AT,
    platform: 'linux',
    releaseId: LINUX_ID,
    remotes: [{ name: 'neon', document: afterMac }]
  })
  assert.deepEqual(afterLinux.withheld, [])
  assert.deepEqual(
    afterLinux.document.entries.map((item) => item.version),
    [RELEASE_ID, LINUX_ID, OLD_MAC.version, OLD_LINUX.version]
  )
  assert.deepEqual(evaluateLinuxChangelog(afterLinux.document, '0.37.1-alpha.1'), {
    kind: 'newer',
    version: LINUX_ID
  })
})

test('the dry-run plan prints every key and every body', async () => {
  const dir = scratch()
  try {
    const plan = withChangelog(
      await planGpuiMacosDownload({ ...candidate(dir), releaseId: RELEASE_ID }),
      prepareGpuiChangelog({
        entries: LOCAL,
        generatedAt: GENERATED_AT,
        platform: 'macos',
        releaseId: RELEASE_ID,
        remotes: []
      })
    )
    const text = formatGpuiPublishPlan(plan, { error: 'no origin configured' }).join('\n')
    for (const artifact of plan.artifacts) assert.ok(text.includes(artifact.objectKey))
    assert.ok(text.includes(`withholding ${LINUX_ID} (linux)`))
    assert.ok(
      text.includes('"objectKey": "releases/macos/0.39.1-beta.1/Videorc-0.39.1-mac-arm64.dmg"')
    )
    assert.ok(text.includes(`"version": "${RELEASE_ID}"`))
    assert.ok(text.includes(`${sha256(DMG_BYTES)}  ${DMG}`))
    assert.ok(!text.includes('the signed, notarised GPUI DMG'), 'the DMG bytes are never printed')
    assert.ok(!text.includes(ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('a fake origin: macOS then Linux, additive, Electron untouched, re-runs are no-ops', async () => {
  const dir = scratch()
  try {
    const fake = createFakeS3Target(join(dir, 'origin'))
    const targets = [{ name: 'fake', config: fake.config }]
    const transportFor = () => fake.transport
    // What the origin holds before the switch: Electron's download and a changelog.
    const seed = withChangelog(planGpuiLinuxChangelog({ releaseId: LINUX_ID }), {
      document: published([OLD_MAC, OLD_LINUX]),
      unchanged: false
    })
    await publishGpuiDownload({ plan: seed, targets, transportFor })
    const electronManifest = Buffer.from('{"releaseId":"0.39.0-beta.1"}\n')
    mkdirSync(join(fake.root, 'releases/macos/latest'), { recursive: true })
    mkdirSync(join(fake.root, '.fake-s3/releases/macos/latest'), { recursive: true })
    writeFileSync(join(fake.root, ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY), electronManifest)
    writeFileSync(
      join(fake.root, '.fake-s3', `${ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY}.json`),
      JSON.stringify({
        checksumSha256: Buffer.from(sha256(electronManifest), 'hex').toString('base64'),
        contentType: 'application/json',
        etag: '"electron"',
        sha256: sha256(electronManifest),
        size: electronManifest.length
      })
    )
    fake.requests.length = 0

    const macPlan = async () => {
      const base = await planGpuiMacosDownload({
        ...candidate(join(dir, 'candidate')),
        releaseId: RELEASE_ID
      })
      const remotes = await readPublishedChangelogs({
        readText: readRemoteTextObject,
        targets,
        transportFor
      })
      return withChangelog(
        base,
        prepareGpuiChangelog({
          entries: LOCAL,
          generatedAt: GENERATED_AT,
          platform: 'macos',
          releaseId: RELEASE_ID,
          remotes
        })
      )
    }
    mkdirSync(join(dir, 'candidate'))
    const mac = await macPlan()
    const first = await publishGpuiDownload({ plan: mac, targets, transportFor })
    assert.deepEqual(
      first[0].results.map(({ artifact, result }) => [artifact.objectKey, result.action]),
      [
        [`releases/macos/${RELEASE_ID}/${DMG}`, 'uploaded'],
        [`releases/macos/${RELEASE_ID}/${DMG}.sha256`, 'uploaded'],
        [`releases/macos/${RELEASE_ID}/release.json`, 'uploaded'],
        [GPUI_MACOS_DOWNLOAD_MANIFEST_KEY, 'uploaded'],
        [CHANGELOG_KEY, 'uploaded']
      ]
    )
    assert.deepEqual(
      readFileSync(join(fake.root, `releases/macos/${RELEASE_ID}/${DMG}`)),
      DMG_BYTES
    )
    const latest = JSON.parse(
      readFileSync(join(fake.root, GPUI_MACOS_DOWNLOAD_MANIFEST_KEY), 'utf8')
    )
    assert.equal(latest.objectKey, `releases/macos/${RELEASE_ID}/${DMG}`)
    assert.deepEqual(
      readFileSync(join(fake.root, ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY)),
      electronManifest
    )
    assert.ok(
      fake.requests.every(
        ({ key }) => !key.startsWith('updates/') && key !== ELECTRON_MACOS_DOWNLOAD_MANIFEST_KEY
      ),
      'no request touches a feed or the Electron manifest'
    )
    const afterMac = JSON.parse(readFileSync(join(fake.root, CHANGELOG_KEY), 'utf8'))
    assert.deepEqual(
      afterMac.entries.map((item) => item.version),
      [RELEASE_ID, OLD_MAC.version, OLD_LINUX.version]
    )

    // Re-run: immutable objects reused, the pointer skipped, the changelog not rewritten.
    const rerun = await macPlan()
    assert.equal(rerun.changelog.unchanged, true)
    const again = await publishGpuiDownload({ plan: rerun, targets, transportFor })
    assert.deepEqual(
      again[0].results.map(({ result }) => result.action),
      ['reused', 'reused', 'reused', 'skipped']
    )
    const checks = await verifyGpuiDownload({
      plan: rerun,
      readText: readRemoteTextObject,
      targets,
      transportFor
    })
    assert.ok(checks.every((check) => ['identical', 'lists-release'].includes(check.state)))

    // Another DMG under the same release id never overwrites the published one.
    const otherDir = join(dir, 'other')
    mkdirSync(otherDir)
    const otherBytes = Buffer.from('a different build')
    const other = await planGpuiMacosDownload({
      ...candidate(otherDir, {
        dmgBytes: otherBytes,
        recordOverrides: {
          dmg: { filename: DMG, sha256: sha256(otherBytes), sizeBytes: otherBytes.length }
        }
      }),
      releaseId: RELEASE_ID
    })
    await assert.rejects(
      publishGpuiDownload({ plan: other, targets, transportFor }),
      /does not match the local SHA-256/
    )

    // The Linux switch: the changelog entry only.
    const remotes = await readPublishedChangelogs({
      readText: readRemoteTextObject,
      targets,
      transportFor
    })
    const linux = withChangelog(
      planGpuiLinuxChangelog({ releaseId: LINUX_ID }),
      prepareGpuiChangelog({
        entries: LOCAL,
        generatedAt: GENERATED_AT,
        platform: 'linux',
        releaseId: LINUX_ID,
        remotes
      })
    )
    assert.deepEqual(
      linux.artifacts.map((artifact) => artifact.objectKey),
      [CHANGELOG_KEY]
    )
    await publishGpuiDownload({ plan: linux, targets, transportFor })
    const afterLinux = JSON.parse(readFileSync(join(fake.root, CHANGELOG_KEY), 'utf8'))
    assert.deepEqual(
      afterLinux.entries.map((item) => item.version),
      [RELEASE_ID, LINUX_ID, OLD_MAC.version, OLD_LINUX.version]
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the command: a dry run prints every key and body, reads no origin and refuses mixed modes', () => {
  const dir = scratch()
  try {
    const { recordPath, dmgPath } = candidate(dir)
    const changelogDir = join(dir, 'changelog')
    mkdirSync(changelogDir)
    for (const item of [MAC, LINUX, OLD_MAC]) {
      writeFileSync(
        join(changelogDir, `${item.version}.md`),
        [
          '---',
          `version: ${item.version}`,
          `date: ${item.date}`,
          `channel: ${item.channel}`,
          'platforms:',
          ...item.platforms.map((platform) => `  - ${platform}`),
          `title: ${item.title}`,
          `summary: ${item.summary}`,
          'highlights:',
          ...item.highlights.map((highlight) => `  - ${highlight}`),
          '---',
          '',
          item.body,
          ''
        ].join('\n')
      )
    }
    const script = fileURLToPath(new URL('../publish-gpui-release.mjs', import.meta.url))
    const env = Object.fromEntries(
      Object.entries(process.env).filter(
        ([key]) =>
          !key.startsWith('VIDEORC_RELEASE_UPLOAD_') && !key.startsWith('VIDEORC_DOWNLOAD_')
      )
    )
    const run = (...args) =>
      spawnSync(
        process.execPath,
        [
          script,
          '--platform',
          'macos',
          '--',
          '--record',
          recordPath,
          '--dmg',
          dmgPath,
          '--release-id',
          RELEASE_ID,
          '--changelog-dir',
          changelogDir,
          '--allow-unnotarized',
          ...args
        ],
        { encoding: 'utf8', env }
      )
    const dry = run('--dry-run')
    assert.equal(dry.status, 0, dry.stderr)
    for (const key of [
      `releases/macos/${RELEASE_ID}/${DMG}`,
      `releases/macos/${RELEASE_ID}/${DMG}.sha256`,
      `releases/macos/${RELEASE_ID}/release.json`,
      GPUI_MACOS_DOWNLOAD_MANIFEST_KEY,
      CHANGELOG_KEY
    ]) {
      assert.ok(dry.stdout.includes(key), key)
    }
    assert.match(dry.stdout, /withholding 0.39.1-alpha.1 \(linux\)/)
    assert.match(dry.stdout, /DRY RUN: nothing was sent and no origin was read/)
    assert.match(dry.stdout, /origins: none configured here/)
    assert.ok(!existsSync(join(dir, 'origin')))

    const mixed = run('--dry-run', '--fake-target', join(dir, 'origin'))
    assert.equal(mixed.status, 1)
    assert.match(mixed.stderr, /different modes: pick one/)
    const unconfirmed = run('--upload')
    assert.equal(unconfirmed.status, 1)
    assert.match(unconfirmed.stderr, /a real upload is always checked/)

    const fake = run('--fake-target', join(dir, 'origin'))
    assert.equal(fake.status, 0, fake.stderr)
    assert.match(fake.stdout, /FAKE TARGET: published into/)
    assert.ok(existsSync(join(dir, 'origin', GPUI_MACOS_DOWNLOAD_MANIFEST_KEY)))
    assert.ok(existsSync(join(dir, 'origin', CHANGELOG_KEY)))
    const verify = run('--verify', '--fake-target', join(dir, 'origin'))
    assert.equal(verify.status, 0, verify.stderr)
    assert.match(verify.stdout, /VERIFY: every object matches and the changelog lists the release/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
