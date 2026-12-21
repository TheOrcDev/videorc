// Plan 278 F3a: fetch the pinned ONNX Runtime for Linux x64 (Microsoft's CPU
// release build) and stage the exact files the package carries in
// `resources/onnxruntime/`: the library, its LICENSE and ThirdPartyNotices,
// and SOURCE.txt. The archive must match the pin's SHA-256, and the library
// must meet the package's glibc and libstdc++ floors (Ubuntu 24.04) with no
// RUNPATH outside its own folder, or nothing is staged.
//
//   pnpm onnxruntime:fetch [-- --force]
//
// A debug backend finds the staged copy itself (`ml_runtime.rs`); the backend
// tests that need it run with VIDEORC_REQUIRE_ONNXRUNTIME=1 on the Linux CI
// job. Windows is a follow-up: Microsoft's DLL imports the VC runtime, which a
// package may not (gate W199), so Windows needs a static-CRT build.

import { createHash } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { createReadStream, createWriteStream } from 'node:fs'
import { copyFile, mkdir, readFile, rm, stat, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { Readable } from 'node:stream'
import { pipeline } from 'node:stream/promises'
import { fileURLToPath } from 'node:url'

import { sharedLibraryProblems } from './lib/gpui-linux-package-check.mjs'
import {
  LINUX_LIBRARY,
  LINUX_STAGED_FILES,
  assessOnnxruntimePin,
  sourceText
} from './lib/onnxruntime-pin.mjs'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const pinPath = join(repoRoot, 'vendor', 'onnxruntime', 'pin.json')
const downloadPath = join(repoRoot, 'vendor', 'onnxruntime', '_build', 'linux-download.tgz')
const extractDir = join(repoRoot, 'vendor', 'onnxruntime', '_build', 'linux-extract')
const outputDir = join(repoRoot, 'vendor', 'onnxruntime', 'linux-x64')
const force = process.argv.includes('--force')

function fail(message) {
  console.error(`fetch-onnxruntime: ${message}`)
  process.exit(1)
}

async function fileExists(path) {
  try {
    await stat(path)
    return true
  } catch {
    return false
  }
}

async function sha256Of(path) {
  const hash = createHash('sha256')
  for await (const chunk of createReadStream(path)) hash.update(chunk)
  return hash.digest('hex')
}

if (process.platform !== 'linux' || process.arch !== 'x64') {
  fail(
    `stages the Linux x64 runtime only, got ${process.platform}/${process.arch} (Windows needs the static-CRT build, a follow-up)`
  )
}

const pin = JSON.parse(await readFile(pinPath, 'utf8'))
const assessment = assessOnnxruntimePin(pin)
if (!assessment.ok) fail(`${pinPath} is unusable:\n  - ${assessment.problems.join('\n  - ')}`)
const linux = pin['linux-x64']

const staged = async () => {
  for (const file of LINUX_STAGED_FILES) {
    if (!(await fileExists(join(outputDir, file)))) return false
  }
  return (await readFile(join(outputDir, 'SOURCE.txt'), 'utf8')).includes(linux.sha256)
}

if (!force && (await staged())) {
  console.log(`Pinned ONNX Runtime ${pin.version} already staged at ${outputDir}`)
  process.exit(0)
}

let haveArchive = false
if (!force && (await fileExists(downloadPath))) {
  haveArchive = (await sha256Of(downloadPath)) === linux.sha256
}
if (!haveArchive) {
  console.log(`Downloading ${linux.url}`)
  await mkdir(dirname(downloadPath), { recursive: true })
  const response = await fetch(linux.url, { redirect: 'follow' })
  if (!response.ok || !response.body) {
    fail(`download failed: HTTP ${response.status} for ${linux.url}`)
  }
  await pipeline(Readable.fromWeb(response.body), createWriteStream(downloadPath))
}

const actual = await sha256Of(downloadPath)
if (actual !== linux.sha256) {
  await rm(downloadPath, { force: true })
  fail(`checksum mismatch for ${downloadPath}\n  expected: ${linux.sha256}\n  actual:   ${actual}`)
}

await rm(extractDir, { recursive: true, force: true })
await mkdir(extractDir, { recursive: true })
execFileSync('tar', ['-xzf', downloadPath, '-C', extractDir], { stdio: 'inherit' })
const root = join(extractDir, linux.root)
const library = join(root, linux.library)

const libraryBytes = await readFile(library).catch(() =>
  fail(`archive layout drift: ${linux.root}/${linux.library} is missing`)
)
const problems = sharedLibraryProblems(LINUX_LIBRARY, libraryBytes)
if (problems.length > 0) {
  fail(`the library breaks the package's floors:\n  - ${problems.join('\n  - ')}`)
}

await rm(outputDir, { recursive: true, force: true })
await mkdir(outputDir, { recursive: true })
await copyFile(library, join(outputDir, LINUX_LIBRARY))
for (const notice of ['LICENSE', 'ThirdPartyNotices.txt']) {
  await copyFile(join(root, notice), join(outputDir, notice)).catch(() =>
    fail(`archive layout drift: ${linux.root}/${notice} is missing`)
  )
}
await writeFile(join(outputDir, 'SOURCE.txt'), sourceText(pin))
await rm(extractDir, { recursive: true, force: true })

console.log(`ONNX Runtime ${pin.version} staged at ${outputDir}`)
