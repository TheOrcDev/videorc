// Plan 274 S5: the files Point reads the screen with on Linux, for the backend
// tests that need them. The app downloads them itself, from our release
// storage (`model_store.rs`); this takes them from where they were published,
// as `crates/videorc-backend/models/manifest.json` names it, and keeps only
// the exact bytes the manifest lists.
//
//   pnpm point-ocr:fetch
//
// The tests that need them run with VIDEORC_REQUIRE_POINT_OCR=1 on the Linux
// CI job.

import { createHash } from 'node:crypto'
import { mkdir, readFile, rename, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const TRIES = 3

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const folder = join(repoRoot, 'vendor', 'point-ocr')
const manifest = JSON.parse(
  await readFile(join(repoRoot, 'crates', 'videorc-backend', 'models', 'manifest.json'), 'utf8')
)
const { files } = manifest.models.find(({ id }) => id === 'point-ocr')

const isTheFile = (bytes, file) =>
  bytes.length === file.bytes &&
  createHash('sha256').update(bytes).digest('hex') === file.sha256

async function download(file) {
  for (let left = TRIES; ; left -= 1) {
    try {
      const response = await fetch(file.source, { signal: AbortSignal.timeout(120_000) })
      if (!response.ok) throw new Error(`HTTP ${response.status}`)
      const bytes = Buffer.from(await response.arrayBuffer())
      if (!isTheFile(bytes, file)) throw new Error('not the file the manifest names')
      return bytes
    } catch (error) {
      console.error(`fetch-point-ocr: ${file.name}: ${error.message}`)
      if (left <= 1) process.exit(1)
    }
  }
}

await mkdir(folder, { recursive: true })
for (const file of files) {
  const path = join(folder, file.name)
  const here = await readFile(path).catch(() => null)
  if (here && isTheFile(here, file)) {
    console.log(`${file.name} is here already`)
    continue
  }
  const bytes = await download(file)
  await writeFile(`${path}.part`, bytes)
  await rename(`${path}.part`, path)
  console.log(`${file.name} fetched from ${new URL(file.source).host}`)
}
