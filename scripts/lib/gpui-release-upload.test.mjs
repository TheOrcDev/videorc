import assert from 'node:assert/strict'
import {
  appendFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'

import { createFakeS3Target } from './fake-s3-target.mjs'
import {
  GPUI_MACOS_UPDATES_PREFIX,
  assertGpuiMacKeys,
  describeGpuiUploadOrigins,
  formatGpuiUploadPlan,
  parseGpuiMacFeed,
  planGpuiMacUpload,
  publishGpuiMacUpload,
  verifyGpuiMacUpload,
  zippedAppVersion
} from './gpui-release-upload.mjs'
import { buildMacUpdate, sha512Base64, updateInfoYamlFromDigests } from './gpui-update-feed.mjs'

const onMac = { skip: process.platform !== 'darwin' && 'the update zip is made on macOS' }
const RELEASE_DATE = '2026-12-07T02:00:00.000Z'
const scratch = () => mkdtempSync(join(tmpdir(), 'videorc-gpui-upload-test-'))
const SHA = sha512Base64(Buffer.from('zip bytes'))

function feedText(overrides = {}) {
  return updateInfoYamlFromDigests({
    version: '0.39.1',
    files: [{ name: 'Videorc-0.39.1-mac-arm64.zip', size: 9, sha512: SHA }],
    releaseDate: RELEASE_DATE,
    ...overrides
  })
}

function fakeApp(dir, version) {
  const app = join(dir, 'Videorc.app')
  mkdirSync(join(app, 'Contents', 'MacOS'), { recursive: true })
  writeFileSync(
    join(app, 'Contents', 'Info.plist'),
    `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Videorc</string>
<key>CFBundleShortVersionString</key><string>${version}</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>CFBundleVersion</key><string>${version}</string>
</dict></plist>
`
  )
  symlinkSync(process.execPath, join(app, 'Contents', 'MacOS', 'Videorc'))
  return app
}

/** A feed folder exactly as `pnpm feed:gpui` writes it. */
async function feedFolder(dir, version = '0.39.1', releaseDate = RELEASE_DATE, extra = null) {
  mkdirSync(dir, { recursive: true })
  const app = fakeApp(mkdtempSync(join(dir, `app-${version}-`)), version)
  if (extra) writeFileSync(join(app, 'Contents', 'extra.txt'), extra)
  const out = mkdtempSync(join(dir, 'feed-'))
  await buildMacUpdate({ app, out, arch: 'arm64', releaseDate, force: true })
  return out
}

test('the feed parser accepts what feed:gpui writes and nothing looser', () => {
  const parsed = parseGpuiMacFeed(feedText())
  assert.equal(parsed.version, '0.39.1')
  assert.equal(parsed.arch, 'arm64')
  assert.deepEqual(parsed.file, { name: 'Videorc-0.39.1-mac-arm64.zip', sha512: SHA, size: 9 })

  const two = feedText({
    files: [
      { name: 'Videorc-0.39.1-mac-arm64.zip', size: 9, sha512: SHA },
      { name: 'Videorc-0.39.1-mac-arm64.dmg', size: 9, sha512: SHA }
    ]
  })
  assert.throws(() => parseGpuiMacFeed(two), /exactly one file/)
  assert.throws(
    () => parseGpuiMacFeed(feedText().replace('version: 0.39.1', 'version: 0.39.1-beta.1')),
    /plain x\.y\.z/
  )
  assert.throws(
    () => parseGpuiMacFeed(feedText().replace('path: Videorc', 'path: Other')),
    /is not its one file/
  )
  assert.throws(
    () =>
      parseGpuiMacFeed(
        feedText({ files: [{ name: 'Videorc-0.39.0-mac-arm64.zip', size: 9, sha512: SHA }] })
      ),
    /is not Videorc-0\.39\.1-mac/
  )
  assert.throws(
    () =>
      parseGpuiMacFeed(
        feedText().replace(/^sha512: .*$/m, `sha512: ${sha512Base64(Buffer.from('x'))}`)
      ),
    /sha512 is not its file's/
  )
})

test('only files directly under updates/gpui/macos/ may be in a GPUI plan', () => {
  assertGpuiMacKeys([{ objectKey: `${GPUI_MACOS_UPDATES_PREFIX}/latest-mac.yml` }])
  for (const objectKey of [
    'updates/macos/latest-mac.yml',
    'updates/gpui/windows/latest.yml',
    'updates/gpui/macosx/latest-mac.yml',
    'updates/gpui/macos/sub/latest-mac.yml',
    'updates/gpui/macos/',
    'changelog/changelog.json'
  ]) {
    assert.throws(() => assertGpuiMacKeys([{ objectKey }]), /writes nowhere else/, objectKey)
  }
})

test(
  'the plan: the zip once and immutable, then latest-mac.yml as the pointer',
  onMac,
  async () => {
    const dir = scratch()
    try {
      const out = await feedFolder(dir)
      writeFileSync(join(out, 'Videorc-0.39.1-mac-arm64.dmg'), 'a download-page DMG')
      const plan = await planGpuiMacUpload({ dir: out })
      assert.equal(plan.version, '0.39.1')
      assert.deepEqual(
        plan.artifacts.map(({ label, immutable, objectKey, contentType }) => ({
          label,
          immutable,
          objectKey,
          contentType
        })),
        [
          {
            label: 'gpui-feed-zip',
            immutable: true,
            objectKey: 'updates/gpui/macos/Videorc-0.39.1-mac-arm64.zip',
            contentType: 'application/zip'
          },
          {
            label: 'gpui-feed-manifest',
            immutable: false,
            objectKey: 'updates/gpui/macos/latest-mac.yml',
            contentType: 'text/yaml; charset=utf-8'
          }
        ]
      )
      for (const artifact of plan.artifacts) assert.match(artifact.sha256, /^[0-9a-f]{64}$/)
      assert.deepEqual(plan.ignored, ['Videorc-0.39.1-mac-arm64.dmg'])
      const lines = formatGpuiUploadPlan(plan, { error: 'no credentials' })
      assert.match(lines.join('\n'), /origins: none configured here/)
      assert.match(lines.join('\n'), /not uploaded .*\.dmg/)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }
)

test('the zipped app version is read from inside the zip', onMac, async () => {
  const dir = scratch()
  try {
    const out = await feedFolder(dir, '0.39.4')
    assert.equal(zippedAppVersion(join(out, 'Videorc-0.39.4-mac-arm64.zip')), '0.39.4')
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test(
  'a zip that is not the one the feed describes, or holds another version, is refused',
  onMac,
  async () => {
    const dir = scratch()
    try {
      const out = await feedFolder(dir)
      await assert.rejects(
        planGpuiMacUpload({ dir: out, readZipVersion: () => '0.39.0' }),
        /the zipped app is 0\.39\.0, the feed says 0\.39\.1/
      )
      appendFileSync(join(out, 'Videorc-0.39.1-mac-arm64.zip'), 'tampered')
      await assert.rejects(planGpuiMacUpload({ dir: out }), /is not the file the feed describes/)
      rmSync(join(out, 'Videorc-0.39.1-mac-arm64.zip'))
      await assert.rejects(planGpuiMacUpload({ dir: out }), /is not in/)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }
)

test(
  'publishing into a fake origin runs the real path: objects land at their keys, re-runs are no-ops, the zip is never overwritten',
  onMac,
  async () => {
    const dir = scratch()
    try {
      const out = await feedFolder(dir)
      const plan = await planGpuiMacUpload({ dir: out })
      const fake = createFakeS3Target(join(dir, 'origin'))
      const targets = [{ name: 'fake', config: fake.config }]
      const transportFor = () => fake.transport

      const first = await publishGpuiMacUpload({ plan, targets, transportFor })
      assert.deepEqual(
        first[0].results.map((entry) => [
          entry.phase,
          entry.result.action,
          entry.artifact.objectKey
        ]),
        [
          ['immutable', 'uploaded', 'updates/gpui/macos/Videorc-0.39.1-mac-arm64.zip'],
          ['pointer', 'uploaded', 'updates/gpui/macos/latest-mac.yml']
        ]
      )
      for (const artifact of plan.artifacts) {
        assert.deepEqual(
          readFileSync(join(fake.root, artifact.objectKey)),
          readFileSync(artifact.path),
          `${artifact.objectKey} holds the local bytes`
        )
      }
      assert.ok(fake.requests.every((request) => request.key.startsWith('updates/gpui/macos/')))

      const again = await publishGpuiMacUpload({ plan, targets, transportFor })
      assert.deepEqual(
        again[0].results.map((entry) => entry.result.action),
        ['reused', 'skipped']
      )
      assert.deepEqual(
        (await verifyGpuiMacUpload({ plan, targets, transportFor })).map((check) => check.state),
        ['identical', 'identical']
      )

      // The same version zipped again (other bytes): the immutable zip refuses.
      const rezipped = await feedFolder(dir, '0.39.1', '2026-12-07T03:00:00.000Z', 'rebuilt')
      const replan = await planGpuiMacUpload({ dir: rezipped })
      assert.notEqual(replan.artifacts[0].sha256, plan.artifacts[0].sha256)
      await assert.rejects(
        publishGpuiMacUpload({ plan: replan, targets, transportFor }),
        /Existing immutable .* does not match/
      )

      // A newer version: its zip is new, the feed file moves with if-match.
      const next = await planGpuiMacUpload({ dir: await feedFolder(join(dir, 'next'), '0.39.2') })
      const moved = await publishGpuiMacUpload({ plan: next, targets, transportFor })
      assert.deepEqual(
        moved[0].results.map((entry) => entry.result.action),
        ['uploaded', 'uploaded']
      )
      assert.match(
        readFileSync(join(fake.root, 'updates/gpui/macos/latest-mac.yml'), 'utf8'),
        /version: 0\.39\.2/
      )
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }
)

test('origins are published in order, mirrors first and the primary last, each zip before its feed file', async () => {
  const plan = {
    artifacts: [
      { immutable: true, objectKey: 'updates/gpui/macos/Videorc-0.39.1-mac-arm64.zip' },
      { immutable: false, objectKey: 'updates/gpui/macos/latest-mac.yml' }
    ]
  }
  const seen = []
  await publishGpuiMacUpload({
    plan,
    targets: [
      { name: 'neon', config: {} },
      { name: 'r2', config: {} }
    ],
    publishPhases: async ({ artifacts, onPublished }) => {
      for (const artifact of artifacts) {
        await onPublished({ artifact, result: { action: 'uploaded' } })
      }
      return []
    },
    onPublished: ({ target, artifact }) =>
      seen.push(`${target} ${artifact.objectKey.split('/').at(-1)}`)
  })
  assert.deepEqual(seen, [
    'neon Videorc-0.39.1-mac-arm64.zip',
    'neon latest-mac.yml',
    'r2 Videorc-0.39.1-mac-arm64.zip',
    'r2 latest-mac.yml'
  ])
  await assert.rejects(
    publishGpuiMacUpload({
      plan: { artifacts: [{ immutable: false, objectKey: 'updates/macos/latest-mac.yml' }] },
      targets: [{ name: 'r2', config: {} }],
      publishPhases: () => assert.fail('nothing is sent for an Electron key')
    }),
    /writes nowhere else/
  )
})

test('the dry run names the configured origins and never a credential', () => {
  const secret = 'never-print-this-secret'
  const env = {
    VIDEORC_RELEASE_UPLOAD_S3_ACCESS_KEY_ID: 'r2-key-id',
    VIDEORC_RELEASE_UPLOAD_S3_SECRET_ACCESS_KEY: secret,
    VIDEORC_RELEASE_UPLOAD_S3_BUCKET: 'videorc-releases',
    VIDEORC_RELEASE_UPLOAD_S3_REGION: 'auto',
    VIDEORC_RELEASE_UPLOAD_S3_ENDPOINT_URL: 'https://account.r2.cloudflarestorage.com',
    VIDEORC_RELEASE_UPLOAD_NEON_S3_ACCESS_KEY_ID: 'neon-key-id',
    VIDEORC_RELEASE_UPLOAD_NEON_S3_SECRET_ACCESS_KEY: secret,
    VIDEORC_RELEASE_UPLOAD_NEON_S3_BUCKET: 'videorc-neon',
    VIDEORC_RELEASE_UPLOAD_NEON_S3_REGION: 'us-east-1',
    VIDEORC_RELEASE_UPLOAD_NEON_S3_ENDPOINT_URL: 'https://br-x.storage.c-2.us-east-1.aws.neon.tech',
    VIDEORC_RELEASE_UPLOAD_NEON_S3_TLS_ALLOWED_ISSUER_ORGANIZATIONS: 'Amazon',
    VIDEORC_RELEASE_UPLOAD_S3_TLS_ALLOWED_ISSUER_ORGANIZATIONS: 'Google Trust Services',
    VIDEORC_DOWNLOAD_STORAGE_PRIMARY: 'r2'
  }
  const info = describeGpuiUploadOrigins(env)
  assert.deepEqual(
    info.origins.map((origin) => [origin.name, origin.primary]),
    [
      ['neon', false],
      ['r2', true]
    ]
  )
  assert.ok(!JSON.stringify(info).includes(secret))
  assert.ok(!JSON.stringify(info).includes('key-id'))
  assert.match(describeGpuiUploadOrigins({}).error, /primary release origin r2 has no credentials/)
})

test('the fake origin refuses a body that is not its signed digest, and stale if-match', async () => {
  const dir = scratch()
  try {
    const fake = createFakeS3Target(dir)
    const url = `https://fake-release-origin.invalid/fake-target/updates/gpui/macos/latest-mac.yml`
    const bad = await fake.transport.request(url, {
      method: 'PUT',
      body: Buffer.from('bytes'),
      headers: { 'X-Amz-Content-Sha256': '0'.repeat(64), 'Content-Length': '5' }
    })
    assert.equal(bad.status, 400)
    const put = await fake.transport.request(url, {
      method: 'PUT',
      body: Buffer.from('bytes'),
      headers: { 'Content-Length': '5', 'if-none-match': '*' }
    })
    assert.equal(put.status, 200)
    const again = await fake.transport.request(url, {
      method: 'PUT',
      body: Buffer.from('bytes'),
      headers: { 'if-none-match': '*' }
    })
    assert.equal(again.status, 412)
    const stale = await fake.transport.request(url, {
      method: 'PUT',
      body: Buffer.from('other'),
      headers: { 'if-match': '"stale"' }
    })
    assert.equal(stale.status, 412)
    await assert.rejects(
      fake.transport.request('https://fake-release-origin.invalid/fake-target/..%2F..%2Fescape', {
        method: 'GET'
      }),
      /refuses key/
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
