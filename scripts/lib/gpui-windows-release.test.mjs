// Gaps B1: the GPUI Windows candidate (what the signing job writes beside the
// signed installer), its validator, and the keys the feed upload and the
// download publish may write, down to the dry runs of both commands on a signed
// candidate fixture.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { createFakeS3Target } from './fake-s3-target.mjs'
import {
  CHANGELOG_KEY,
  assertGpuiPublishKeys,
  gpuiPublishKeys,
  parseGpuiReleaseId,
  planGpuiWindowsDownload,
  prepareGpuiChangelog,
  publishGpuiDownload,
  withChangelog
} from './gpui-download-publish.mjs'
import {
  GPUI_WINDOWS_UPDATES_PREFIX,
  assertGpuiFeedKeys,
  assertGpuiMacKeys,
  gpuiFeedUrls,
  planGpuiWindowsUpload,
  publishGpuiMacUpload,
  verifyGpuiMacUpload
} from './gpui-release-upload.mjs'
import {
  GPUI_WINDOWS_DOWNLOAD_MANIFEST_KEY,
  buildGpuiWindowsReleaseManifest,
  gpuiWindowsCandidateProblems,
  parseGpuiWindowsReleaseId,
  readGpuiWindowsCandidate,
  writeGpuiWindowsCandidate
} from './gpui-windows-release.mjs'

const RELEASE_ID = '0.39.4-beta.1'
const VERSION = '0.39.4'
const INSTALLER = `Videorc-${VERSION}-win-x64.exe`
const COMMIT = 'a'.repeat(40)
const PUBLISHER = 'Uros Miric'
const SUBJECT = 'CN=Uros Miric, O=Uros Miric, L=Belgrade, C=RS'
const RELEASED_AT = '2026-12-20T10:00:00.000Z'
const scratch = () => mkdtempSync(join(tmpdir(), 'videorc-gpui-windows-release-test-'))
const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex')
const repoScript = (name) => fileURLToPath(new URL(`../${name}`, import.meta.url))

/** A small file with a real DOS and PE header: what `isWindowsPe` asks for. */
function fakeInstaller(tag = 'signed GPUI installer') {
  const bytes = Buffer.alloc(512)
  bytes.write('MZ', 0, 'latin1')
  bytes.writeUInt32LE(0x80, 0x3c)
  bytes.write('PE\0\0', 0x80, 'latin1')
  bytes.write(tag, 0x100, 'utf8')
  return bytes
}

/** The signing job's folder just before the B1 step: installer and its two records. */
function signedFolder(dir, { installer = fakeInstaller(), signed = {}, staging = {} } = {}) {
  mkdirSync(dir, { recursive: true })
  writeFileSync(join(dir, INSTALLER), installer)
  const record = {
    schemaVersion: 1,
    kind: 'videorc.gpui-windows-signed-installer',
    version: VERSION,
    sourceCommit: COMMIT,
    workflowRunId: '123',
    installer: INSTALLER,
    installerSha256: sha256(installer),
    installerSize: installer.byteLength,
    authenticode: 'Valid',
    signerSubject: SUBJECT,
    productVersion: `${VERSION}.0`,
    updaterCheck: 'pass',
    ...signed
  }
  // PowerShell's ConvertTo-Json, as `Set-Content -Encoding utf8` writes it on 5.1.
  writeFileSync(join(dir, 'gpui-signed-installer.json'), `\uFEFF${JSON.stringify(record, null, 2)}`)
  writeFileSync(
    join(dir, 'gpui-unsigned-staging.json'),
    JSON.stringify({
      schemaVersion: 1,
      kind: 'videorc.gpui-windows-unsigned-staging',
      version: VERSION,
      sourceCommit: COMMIT,
      workflowRunId: '123',
      files: [],
      ...staging
    })
  )
  return dir
}

async function candidate(dir, options = {}) {
  signedFolder(dir, options)
  await writeGpuiWindowsCandidate({
    dir,
    publisherName: PUBLISHER,
    releaseId: RELEASE_ID,
    releasedAt: RELEASED_AT,
    sourceCommit: COMMIT
  })
  return dir
}

test("the GPUI Windows release id is X.Y.Z-beta.N, never Electron's -alpha.1", () => {
  assert.deepEqual(parseGpuiWindowsReleaseId('0.39.4-beta.2'), { version: '0.39.4', number: 2 })
  assert.deepEqual(parseGpuiReleaseId('windows', '0.39.4-beta.1'), { version: '0.39.4', number: 1 })
  for (const id of [
    '0.39.4-alpha.1',
    '0.39.4',
    '0.39.4-beta.0',
    '0.39.4-beta.1.1',
    'v0.39.4-beta.1'
  ]) {
    assert.throws(() => parseGpuiWindowsReleaseId(id), /not a GPUI Windows release id/, id)
    assert.throws(() => parseGpuiReleaseId('windows', id), /X\.Y\.Z-beta\.N/, id)
  }
})

test("the manifest: Electron's Windows shape with app gpui, the Beta channel and the GPUI keys", () => {
  const bytes = fakeInstaller()
  const manifest = buildGpuiWindowsReleaseManifest({
    publisherName: ` ${PUBLISHER} `,
    releaseId: RELEASE_ID,
    releasedAt: RELEASED_AT,
    sha256: sha256(bytes),
    sizeBytes: bytes.byteLength,
    sourceCommit: COMMIT
  })
  assert.deepEqual(manifest, {
    product: 'Videorc',
    app: 'gpui',
    channel: 'beta',
    releaseId: RELEASE_ID,
    displayVersion: '0.39.4 beta 1',
    bundleVersion: VERSION,
    platform: 'windows',
    architecture: 'x64',
    filename: INSTALLER,
    objectKey: `releases/windows/${RELEASE_ID}/${INSTALLER}`,
    sha256: sha256(bytes),
    sizeBytes: 512,
    minimumOS: 'Windows 11 or later',
    minimumWindows: 'Windows 11 or later',
    releasedAt: RELEASED_AT,
    releaseNotesUrl: `https://www.videorc.com/releases/${RELEASE_ID}`,
    knownIssuesUrl: 'https://www.videorc.com/windows-alpha',
    signingStatus: 'signed',
    publisherName: PUBLISHER,
    sourceCommit: COMMIT
  })
  const base = { ...manifest }
  for (const [field, value, why] of [
    ['sha256', 'A'.repeat(64), /lowercase hex/],
    ['sizeBytes', 0, /positive integer/],
    ['sourceCommit', 'abc', /40-character/],
    ['publisherName', ' ', /publisherName is empty/],
    ['releasedAt', '2026-12-20T10:00:00Z', /canonical UTC/]
  ]) {
    assert.throws(() => buildGpuiWindowsReleaseManifest({ ...base, [field]: value }), why, field)
  }
})

test('the signing job writes latest.yml, release.json and the .sha256, and the folder checks clean', async () => {
  const dir = scratch()
  try {
    await candidate(dir)
    const feed = readFileSync(join(dir, 'latest.yml'), 'utf8')
    const installer = readFileSync(join(dir, INSTALLER))
    const sha512 = createHash('sha512').update(installer).digest('base64')
    assert.equal(
      feed,
      [
        `version: ${VERSION}`,
        'files:',
        `  - url: ${INSTALLER}`,
        `    sha512: ${sha512}`,
        '    size: 512',
        `path: ${INSTALLER}`,
        `sha512: ${sha512}`,
        `releaseDate: '${RELEASED_AT}'`,
        ''
      ].join('\n')
    )
    assert.equal(
      readFileSync(join(dir, `${INSTALLER}.sha256`), 'utf8'),
      `${sha256(installer)}  ${INSTALLER}\n`
    )
    const { problems, manifest } = gpuiWindowsCandidateProblems(dir, {
      expect: { releaseId: RELEASE_ID, sourceCommit: COMMIT, publisherName: PUBLISHER }
    })
    assert.deepEqual(problems, [])
    assert.equal(
      readFileSync(join(dir, 'release.json'), 'utf8'),
      `${JSON.stringify(manifest, null, 2)}\n`
    )
    await assert.rejects(
      writeGpuiWindowsCandidate({
        dir,
        publisherName: PUBLISHER,
        releaseId: RELEASE_ID,
        sourceCommit: COMMIT
      }),
      /already exists: never overwritten/
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the writer refuses an installer that is missing or is not a PE file', async () => {
  const dir = scratch()
  try {
    await assert.rejects(
      writeGpuiWindowsCandidate({
        dir,
        publisherName: PUBLISHER,
        releaseId: RELEASE_ID,
        sourceCommit: COMMIT
      }),
      /is not in/
    )
    signedFolder(dir, { installer: Buffer.alloc(512, 1) })
    await assert.rejects(
      writeGpuiWindowsCandidate({
        dir,
        publisherName: PUBLISHER,
        releaseId: RELEASE_ID,
        sourceCommit: COMMIT
      }),
      /not a Windows executable/
    )
    await assert.rejects(
      writeGpuiWindowsCandidate({
        dir,
        publisherName: PUBLISHER,
        releaseId: '0.39.4-alpha.1',
        sourceCommit: COMMIT
      }),
      /not a GPUI Windows release id/
    )
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the validator names every way a candidate can be wrong', async () => {
  const cases = [
    {
      name: 'an installer changed after the files were written',
      change: (dir) => {
        const bytes = readFileSync(join(dir, INSTALLER))
        bytes[0x110] ^= 0xff
        writeFileSync(join(dir, INSTALLER), bytes)
      },
      want: [/is not the installer release\.json names/, /latest\.yml's SHA-512 or size/]
    },
    {
      name: 'a .sha256 for another file',
      change: (dir) =>
        writeFileSync(join(dir, `${INSTALLER}.sha256`), `${'0'.repeat(64)}  ${INSTALLER}\n`),
      want: [/\.sha256 is not/]
    },
    {
      name: 'a feed for another version',
      change: (dir) =>
        writeFileSync(
          join(dir, 'latest.yml'),
          readFileSync(join(dir, 'latest.yml'), 'utf8').replace(
            `version: ${VERSION}`,
            'version: 0.39.5'
          )
        ),
      want: [/latest\.yml says 0\.39\.5/]
    },
    {
      name: 'a feed that is not the GPUI shape',
      change: (dir) => writeFileSync(join(dir, 'latest.yml'), 'version: 0.39.4\nextra: 1\n'),
      want: [/latest\.yml: latest\.yml must contain only/]
    },
    {
      name: 'a release.json with an extra field',
      change: (dir) => {
        const manifest = JSON.parse(readFileSync(join(dir, 'release.json'), 'utf8'))
        writeFileSync(
          join(dir, 'release.json'),
          `${JSON.stringify({ ...manifest, stage: 'release' }, null, 2)}\n`
        )
      },
      want: [/not the GPUI Windows manifest its own fields make/]
    },
    {
      name: 'an Electron Alpha release.json',
      change: (dir) => {
        const manifest = JSON.parse(readFileSync(join(dir, 'release.json'), 'utf8'))
        writeFileSync(
          join(dir, 'release.json'),
          JSON.stringify({ ...manifest, releaseId: '0.39.4-alpha.1', channel: 'alpha' })
        )
      },
      want: [/not a GPUI Windows release id/]
    },
    {
      name: 'a signing record that is not Valid',
      signed: { authenticode: 'NotSigned', updaterCheck: 'fail' },
      want: [/authenticode is NotSigned/, /updaterCheck is fail/]
    },
    {
      name: 'a signer other than the publisher',
      signed: { signerSubject: 'CN=Someone Else, O=Else' },
      want: [/signer CN=Someone Else, O=Else is not the publisher Uros Miric/]
    },
    {
      name: 'a signing record for other bytes or another version',
      signed: { installerSha256: 'f'.repeat(64), productVersion: '0.39.3.0', version: '0.39.3' },
      want: [/installerSha256 is not/, /productVersion 0\.39\.3\.0/, /version 0\.39\.3 is not/]
    },
    {
      name: 'a staging manifest from another commit',
      staging: { sourceCommit: 'b'.repeat(40) },
      want: [/gpui-unsigned-staging\.json: another version or source commit/]
    },
    {
      name: 'a missing signing record',
      change: (dir) => rmSync(join(dir, 'gpui-signed-installer.json')),
      want: [/gpui-signed-installer\.json is missing/]
    }
  ]
  for (const item of cases) {
    const dir = scratch()
    try {
      await candidate(dir, { signed: item.signed, staging: item.staging })
      item.change?.(dir)
      const { problems } = gpuiWindowsCandidateProblems(dir)
      for (const want of item.want) {
        assert.ok(
          problems.some((problem) => want.test(problem)),
          `${item.name}: ${want} in ${problems.join(' | ')}`
        )
      }
      assert.throws(() => readGpuiWindowsCandidate(dir), /the GPUI Windows candidate in/)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }
})

test('the validator holds the candidate to what the caller expects, and re-reads Authenticode when it can', async () => {
  const dir = scratch()
  try {
    await candidate(dir)
    const expected = gpuiWindowsCandidateProblems(dir, {
      expect: { releaseId: '0.39.4-beta.2', sourceCommit: 'b'.repeat(40) }
    }).problems
    assert.ok(
      expected.some((problem) =>
        /releaseId is 0\.39\.4-beta\.1, expected 0\.39\.4-beta\.2/.test(problem)
      )
    )
    assert.ok(expected.some((problem) => /sourceCommit is a{40}, expected b{40}/.test(problem)))
    const read = (answer) => () => answer
    assert.deepEqual(
      gpuiWindowsCandidateProblems(dir, {
        readSignature: read({ status: 'Valid', publisher: PUBLISHER, timestampPresent: true })
      }).problems,
      []
    )
    for (const [answer, why] of [
      [
        { status: 'HashMismatch', publisher: PUBLISHER, timestampPresent: true },
        /Authenticode HashMismatch/
      ],
      [{ status: 'Valid', publisher: PUBLISHER, timestampPresent: false }, /no timestamp/],
      [
        { status: 'Valid', publisher: 'Someone Else', timestampPresent: true },
        /signed by Someone Else/
      ]
    ]) {
      const { problems } = gpuiWindowsCandidateProblems(dir, { readSignature: read(answer) })
      assert.ok(
        problems.some((problem) => why.test(problem)),
        `${why}: ${problems}`
      )
    }
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the GPUI Windows feed: only files directly under updates/gpui/windows/', async () => {
  assertGpuiFeedKeys([{ objectKey: `${GPUI_WINDOWS_UPDATES_PREFIX}/latest.yml` }], 'windows')
  for (const objectKey of [
    'updates/windows/latest.yml',
    'updates/windows/pilot/latest.yml',
    'updates/gpui/macos/latest-mac.yml',
    'updates/gpui/windowsx/latest.yml',
    'updates/gpui/windows/sub/latest.yml',
    'updates/gpui/windows/',
    'releases/windows/latest/release.json'
  ]) {
    assert.throws(
      () => assertGpuiFeedKeys([{ objectKey }], 'windows'),
      /writes nowhere else/,
      objectKey
    )
  }
  // The macOS check is unchanged: a Windows key is refused there.
  assert.throws(
    () => assertGpuiMacKeys([{ objectKey: 'updates/gpui/windows/latest.yml' }]),
    /writes nowhere else/
  )
  assert.throws(() => assertGpuiFeedKeys([], 'linux'), /macos or windows/)

  const dir = scratch()
  try {
    await candidate(dir)
    const plan = await planGpuiWindowsUpload({ dir, expect: { releaseId: RELEASE_ID } })
    assert.deepEqual(
      plan.artifacts.map(({ objectKey, immutable, contentType }) => ({
        objectKey,
        immutable,
        contentType
      })),
      [
        {
          objectKey: `updates/gpui/windows/${INSTALLER}`,
          immutable: true,
          contentType: 'application/vnd.microsoft.portable-executable'
        },
        {
          objectKey: 'updates/gpui/windows/latest.yml',
          immutable: false,
          contentType: 'text/yaml; charset=utf-8'
        }
      ]
    )
    assert.deepEqual(plan.ignored.sort(), [
      `${INSTALLER}.sha256`,
      'gpui-signed-installer.json',
      'gpui-unsigned-staging.json',
      'release.json'
    ])
    assert.deepEqual(gpuiFeedUrls(plan), {
      feed: 'https://www.videorc.com/api/updates/gpui/latest.yml',
      mirrorFeed: 'https://www.videorc.com/api/updates/mirror/gpui/latest.yml',
      download: `https://www.videorc.com/api/updates/gpui/${INSTALLER}`
    })
    await assert.rejects(
      planGpuiWindowsUpload({ dir, expect: { releaseId: '0.39.4-beta.2' } }),
      /releaseId is 0\.39\.4-beta\.1, expected 0\.39\.4-beta\.2/
    )

    // Through the real publishing path into a local fake origin.
    const fake = createFakeS3Target(join(dir, '..', `${RELEASE_ID}-origin-${process.pid}`))
    try {
      const targets = [{ name: 'fake', config: fake.config }]
      await publishGpuiMacUpload({ plan, targets, transportFor: () => fake.transport })
      assert.ok(fake.requests.every((request) => request.key.startsWith('updates/gpui/windows/')))
      assert.deepEqual(
        readFileSync(join(fake.root, 'updates/gpui/windows', INSTALLER)),
        readFileSync(join(dir, INSTALLER))
      )
      const checks = await verifyGpuiMacUpload({
        plan,
        targets,
        transportFor: () => fake.transport
      })
      assert.ok(checks.every((check) => check.state === 'identical'))
      // A Windows plan never goes through as a macOS one, nor the other way.
      await assert.rejects(
        publishGpuiMacUpload({
          plan: { ...plan, platform: 'macos' },
          targets,
          transportFor: () => fake.transport
        }),
        /writes nowhere else/
      )
    } finally {
      rmSync(fake.root, { recursive: true, force: true })
    }
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test("the GPUI Windows download: releases/windows/<beta id>/ and its own pointer, never Electron's", async () => {
  assert.deepEqual(
    gpuiPublishKeys({ platform: 'windows', releaseId: RELEASE_ID, dmgFilename: INSTALLER }),
    [
      `releases/windows/${RELEASE_ID}/${INSTALLER}`,
      `releases/windows/${RELEASE_ID}/${INSTALLER}.sha256`,
      `releases/windows/${RELEASE_ID}/release.json`,
      GPUI_WINDOWS_DOWNLOAD_MANIFEST_KEY,
      CHANGELOG_KEY
    ]
  )
  assert.equal(GPUI_WINDOWS_DOWNLOAD_MANIFEST_KEY, 'releases/windows/gpui/latest/release.json')
  const keyed = { platform: 'windows', releaseId: RELEASE_ID, dmgFilename: INSTALLER }
  for (const [objectKey, why] of [
    ['releases/windows/latest/release.json', /Electron's download manifest/],
    ['releases/windows/pilot/release.json', /Electron's download manifest/],
    ['updates/gpui/windows/latest.yml', /update feeds are/],
    ['updates/windows/latest.yml', /update feeds are/],
    [`releases/windows/0.39.4-alpha.1/${INSTALLER}`, /it is not one of/],
    ['releases/macos/gpui/latest/release.json', /it is not one of/]
  ]) {
    assert.throws(() => assertGpuiPublishKeys([{ objectKey }], keyed), why, objectKey)
  }

  const dir = scratch()
  try {
    await candidate(dir)
    const plan = planGpuiWindowsDownload({
      candidateDir: dir,
      releaseId: RELEASE_ID,
      sourceCommit: COMMIT
    })
    assert.deepEqual(
      plan.artifacts.map(({ objectKey, immutable }) => [objectKey, immutable]),
      [
        [`releases/windows/${RELEASE_ID}/${INSTALLER}`, true],
        [`releases/windows/${RELEASE_ID}/${INSTALLER}.sha256`, true],
        [`releases/windows/${RELEASE_ID}/release.json`, true],
        ['releases/windows/gpui/latest/release.json', false]
      ]
    )
    // The candidate's own bytes, not a rewrite.
    assert.deepEqual(plan.artifacts[2].body, readFileSync(join(dir, 'release.json')))
    assert.deepEqual(plan.artifacts[3].body, readFileSync(join(dir, 'release.json')))
    assert.deepEqual(plan.artifacts[1].body, readFileSync(join(dir, `${INSTALLER}.sha256`)))
    assert.throws(
      () => planGpuiWindowsDownload({ candidateDir: dir, releaseId: '0.39.4-beta.2' }),
      /expected 0\.39\.4-beta\.2/
    )
    assert.throws(
      () => planGpuiWindowsDownload({ candidateDir: dir, releaseId: '0.39.4-alpha.1' }),
      /X\.Y\.Z-beta\.N/
    )

    // The changelog entry must list windows; a macOS+Linux entry is not enough.
    const entry = (platforms) => ({
      version: RELEASE_ID,
      date: '2026-12-20',
      channel: 'beta',
      platforms,
      title: 'Windows moves to the new app',
      summary: 'The Windows Beta.',
      highlights: ['New app.'],
      body: '## New\n\n- New app.'
    })
    assert.throws(
      () =>
        prepareGpuiChangelog({
          entries: [entry(['macos'])],
          generatedAt: RELEASED_AT,
          platform: 'windows',
          releaseId: RELEASE_ID,
          remotes: []
        }),
      /windows/
    )
    const changelog = prepareGpuiChangelog({
      entries: [entry(['macos', 'windows'])],
      generatedAt: RELEASED_AT,
      platform: 'windows',
      releaseId: RELEASE_ID,
      remotes: []
    })
    assert.deepEqual(changelog.document.entries[0].platforms, ['windows'])
    const full = withChangelog(plan, changelog)
    assert.equal(full.artifacts.at(-1).objectKey, CHANGELOG_KEY)

    const fake = createFakeS3Target(join(dir, '..', `${RELEASE_ID}-download-${process.pid}`))
    try {
      await publishGpuiDownload({
        plan: full,
        targets: [{ name: 'fake', config: fake.config }],
        transportFor: () => fake.transport
      })
      assert.ok(
        fake.requests.every(
          (request) =>
            request.key.startsWith(`releases/windows/${RELEASE_ID}/`) ||
            request.key === GPUI_WINDOWS_DOWNLOAD_MANIFEST_KEY ||
            request.key === CHANGELOG_KEY
        )
      )
      assert.ok(!existsSync(join(fake.root, 'releases/windows/latest')))
    } finally {
      rmSync(fake.root, { recursive: true, force: true })
    }
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the commands: dry runs on a signed candidate print the exact keys and the feed URL, and send nothing', async () => {
  const dir = scratch()
  try {
    const candidateDir = await candidate(join(dir, 'candidate'))
    const changelogDir = join(dir, 'changelog')
    mkdirSync(changelogDir)
    writeFileSync(
      join(changelogDir, `${RELEASE_ID}.md`),
      [
        '---',
        `version: ${RELEASE_ID}`,
        'date: 2026-12-20',
        'channel: beta',
        'platforms:',
        '  - windows',
        'title: Windows moves to the new app',
        'summary: The Windows Beta of the new app.',
        'highlights:',
        '  - The new app on Windows.',
        '---',
        '',
        '## New',
        '',
        '- The new app on Windows.',
        ''
      ].join('\n')
    )
    const env = Object.fromEntries(
      Object.entries(process.env).filter(
        ([key]) =>
          !key.startsWith('VIDEORC_RELEASE_UPLOAD_') && !key.startsWith('VIDEORC_DOWNLOAD_')
      )
    )
    // The fake installer is not really signed. On a Windows host the commands
    // re-read Authenticode through PowerShell and would rightly refuse it, so
    // each child loads a hook that swaps the probe module for a stub reading
    // Valid, the same answer the unit test above hands `readSignature`. The
    // commands still choose the reader by host; only the probe is stubbed, and
    // only in these test children. Off Windows no reader is chosen at all.
    const stub = join(dir, 'authenticode-stub.mjs')
    writeFileSync(
      stub,
      `export const readAuthenticodeSignature = () => (${JSON.stringify({
        status: 'Valid',
        publisher: PUBLISHER,
        timestampPresent: true
      })})\n`
    )
    const hooks = join(dir, 'authenticode-hooks.mjs')
    writeFileSync(
      hooks,
      [
        "import { registerHooks } from 'node:module'",
        'registerHooks({',
        '  resolve(specifier, context, nextResolve) {',
        "    if (specifier === './windows-authenticode.mjs' && context.parentURL?.endsWith('/scripts/lib/gpui-windows-release.mjs')) {",
        `      return { url: ${JSON.stringify(pathToFileURL(stub).href)}, shortCircuit: true }`,
        '    }',
        '    return nextResolve(specifier, context)',
        '  }',
        '})',
        ''
      ].join('\n')
    )
    const node = (script, args, { stubAuthenticode = true } = {}) =>
      spawnSync(
        process.execPath,
        [
          ...(stubAuthenticode ? ['--import', pathToFileURL(hooks).href] : []),
          repoScript(script),
          ...args
        ],
        { encoding: 'utf8', env }
      )

    const validate = node('validate-gpui-windows-release.mjs', [
      '--dir',
      candidateDir,
      '--release-id',
      RELEASE_ID
    ])
    assert.equal(validate.status, 0, validate.stderr)
    assert.match(validate.stdout, /PASS: 0\.39\.4-beta\.1 Videorc-0\.39\.4-win-x64\.exe/)
    const notReRead = /not Windows: Authenticode is not re-read/
    if (process.platform === 'win32') {
      // The stub answered, so the re-read ran; without it the real probe
      // must still refuse the unsigned fake installer.
      assert.doesNotMatch(validate.stdout, notReRead)
      const real = node(
        'validate-gpui-windows-release.mjs',
        ['--dir', candidateDir, '--release-id', RELEASE_ID],
        { stubAuthenticode: false }
      )
      assert.equal(real.status, 1, real.stdout)
      assert.match(real.stderr, /Authenticode/)
    } else {
      assert.match(validate.stdout, notReRead)
    }

    const feed = node('upload-gpui-macos-release.mjs', [
      '--platform',
      'windows',
      '--',
      '--dir',
      candidateDir
    ])
    assert.equal(feed.status, 0, feed.stderr)
    for (const line of [
      `PUT once (immutable)  updates/gpui/windows/${INSTALLER}`,
      'PUT pointer (if-match) updates/gpui/windows/latest.yml',
      'the GPUI app reads https://www.videorc.com/api/updates/gpui/latest.yml (mirror https://www.videorc.com/api/updates/mirror/gpui/latest.yml)',
      'DRY RUN: nothing was uploaded'
    ]) {
      assert.ok(feed.stdout.includes(line), `${line}\n${feed.stdout}`)
    }
    assert.match(feed.stdout, /^\[release:upload:gpui:windows\]/m)
    const unnotarized = node('upload-gpui-macos-release.mjs', [
      '--platform',
      'windows',
      '--dir',
      candidateDir,
      '--allow-unnotarized'
    ])
    assert.equal(unnotarized.status, 1)
    const wrongId = node('upload-gpui-macos-release.mjs', [
      '--platform',
      'windows',
      '--dir',
      candidateDir,
      '--release-id',
      '0.39.4-beta.9'
    ])
    assert.equal(wrongId.status, 1)
    assert.match(wrongId.stderr, /expected 0\.39\.4-beta\.9/)

    const publish = node('publish-gpui-release.mjs', [
      '--platform',
      'windows',
      '--',
      '--candidate',
      candidateDir,
      '--release-id',
      RELEASE_ID,
      '--source-commit',
      COMMIT,
      '--changelog-dir',
      changelogDir
    ])
    assert.equal(publish.status, 0, publish.stderr)
    for (const key of [
      `PUT once (immutable)  releases/windows/${RELEASE_ID}/${INSTALLER} `,
      `PUT once (immutable)  releases/windows/${RELEASE_ID}/${INSTALLER}.sha256 `,
      `PUT once (immutable)  releases/windows/${RELEASE_ID}/release.json `,
      'PUT pointer (if-match) releases/windows/gpui/latest/release.json ',
      'PUT pointer (if-match) changelog/changelog.json ',
      'DRY RUN: nothing was sent and no origin was read'
    ]) {
      assert.ok(publish.stdout.includes(key), `${key}\n${publish.stdout}`)
    }
    assert.doesNotMatch(
      publish.stdout,
      /releases\/windows\/latest\/|releases\/windows\/pilot\/|updates\//
    )
    const withDmg = node('publish-gpui-release.mjs', [
      '--platform',
      'windows',
      '--candidate',
      candidateDir,
      '--dmg',
      'x.dmg',
      '--release-id',
      RELEASE_ID
    ])
    assert.equal(withDmg.status, 1)
    assert.match(withDmg.stderr, /--candidate <dir>, not --record or --dmg/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
