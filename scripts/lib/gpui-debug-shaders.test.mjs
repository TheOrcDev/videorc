import test from 'node:test'
import assert from 'node:assert/strict'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import {
  MANIFEST_FILE,
  binaryEmbeds,
  checkManifest,
  findCrateDir,
  restoreShaders,
  shaderFiles,
  stageShaders
} from './gpui-debug-shaders.mjs'

// W198b: the debug app on the parity runner stopped with "Creating DirectX
// render pipelines: The system cannot find the path specified": it compiles
// its shaders from the build machine's crate folder, which that runner lacks.

const windowsMetadata = {
  packages: [
    {
      name: 'gpui-pre',
      version: '0.3.14',
      manifest_path: 'D:\\a\\v\\patches\\gpui-pre\\Cargo.toml'
    },
    {
      name: 'gpui-pre-windows',
      version: '0.3.14',
      manifest_path:
        'C:\\Users\\runneradmin\\.cargo\\registry\\src\\index.crates.io-1949cf8c6b5b557f\\gpui-pre-windows-0.3.14\\Cargo.toml'
    }
  ]
}

test('findCrateDir takes the folder of the one gpui-pre-windows package', () => {
  assert.deepEqual(findCrateDir(windowsMetadata), {
    name: 'gpui-pre-windows',
    version: '0.3.14',
    dir: 'C:\\Users\\runneradmin\\.cargo\\registry\\src\\index.crates.io-1949cf8c6b5b557f\\gpui-pre-windows-0.3.14'
  })
  assert.equal(
    findCrateDir({
      packages: [
        {
          name: 'gpui-pre-windows',
          version: '1',
          manifest_path: '/r/gpui-pre-windows-1/Cargo.toml'
        }
      ]
    }).dir,
    '/r/gpui-pre-windows-1'
  )
  assert.throws(() => findCrateDir({ packages: [] }), /0 gpui-pre-windows package/)
})

test('binaryEmbeds looks for the exact folder text', () => {
  const dir = '/home/u/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-pre-windows-0.3.14'
  const binary = Buffer.concat([Buffer.from([0, 1, 2]), Buffer.from(dir), Buffer.from([0])])
  assert.equal(binaryEmbeds(binary, dir), true)
  assert.equal(binaryEmbeds(binary, dir.replace('0.3.14', '0.3.15')), false)
})

test('shaderFiles keeps the HLSL files and needs the entry shader', () => {
  assert.deepEqual(shaderFiles(['lib.rs', 'shaders.hlsl', 'alpha_correction.hlsl']), [
    'alpha_correction.hlsl',
    'shaders.hlsl'
  ])
  assert.throws(() => shaderFiles(['alpha_correction.hlsl']), /no shaders\.hlsl/)
})

test('checkManifest only accepts the crate folder and bare .hlsl names (#3031 review)', () => {
  const good = {
    crate: 'gpui-pre-windows',
    version: '0.3.14',
    dir: 'C:\\Users\\runneradmin\\.cargo\\registry\\src\\index.crates.io-1949cf8c6b5b557f\\gpui-pre-windows-0.3.14',
    files: ['alpha_correction.hlsl', 'shaders.hlsl']
  }
  assert.equal(checkManifest(good), good)
  assert.ok(
    checkManifest({ ...good, dir: '/home/u/.cargo/registry/src/x/gpui-pre-windows-0.3.14' })
  )
  const refuses = (change, pattern) =>
    assert.throws(() => checkManifest({ ...good, ...change }), pattern)
  // A short or empty dir is inside any binary, so the binary check can't catch it.
  refuses({ dir: '' }, /not an absolute path/)
  refuses({ dir: 'C:\\' }, /not a gpui-pre-windows-0\.3\.14 folder/)
  refuses({ dir: 'C:\\Windows' }, /not a gpui-pre-windows-0\.3\.14 folder/)
  refuses({ dir: 'gpui-pre-windows-0.3.14' }, /not an absolute path/)
  refuses({ dir: 'C:\\a\\..\\gpui-pre-windows-0.3.14' }, /\.\. segment/)
  refuses({ dir: 'C:\\x\\gpui-pre-windows-0.3.15' }, /not a gpui-pre-windows-0\.3\.14 folder/)
  refuses({ dir: 42 }, /not an absolute path/)
  refuses({ crate: 'gpui-pre' }, /manifest crate/)
  refuses({ crate: undefined }, /manifest crate/)
  refuses({ version: '../x' }, /not a crate version/)
  // Files must be bare names: no traversal, no folders, nothing but .hlsl.
  refuses(
    { files: ['../../evil.hlsl', 'shaders.hlsl'] },
    /not bare \.hlsl names: \.\.\/\.\.\/evil\.hlsl/
  )
  refuses({ files: ['..\\..\\evil.hlsl', 'shaders.hlsl'] }, /not bare/)
  refuses({ files: ['sub/shaders.hlsl'] }, /not bare/)
  refuses({ files: ['.hlsl', 'shaders.hlsl'] }, /not bare/)
  refuses({ files: ['shaders.hlsl', 'lib.rs'] }, /not bare/)
  refuses({ files: ['alpha_correction.hlsl'] }, /no shaders\.hlsl/)
  refuses({ files: [] }, /lists no files/)
  refuses({ files: 'shaders.hlsl' }, /lists no files/)
  assert.throws(() => checkManifest(null), /manifest crate/)
})

test('restore refuses a manifest pointing outside the crate folder before writing anything', () => {
  const root = mkdtempSync(join(tmpdir(), 'gpui-debug-shaders-'))
  try {
    const binary = join(root, 'Videorc.exe')
    writeFileSync(binary, `MZ ${root} `)
    const staged = join(root, 'staged')
    mkdirSync(join(staged, 'src'), { recursive: true })
    writeFileSync(join(staged, 'src', 'shaders.hlsl'), '')
    writeFileSync(
      join(staged, MANIFEST_FILE),
      JSON.stringify({
        crate: 'gpui-pre-windows',
        version: '0.3.14',
        dir: root,
        files: ['shaders.hlsl']
      })
    )
    assert.throws(
      () => restoreShaders({ from: staged, binary }),
      /not a gpui-pre-windows-0\.3\.14 folder/
    )
    assert.equal(existsSync(join(root, 'src')), false)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('stage then restore puts the shaders back at the folder the binary opens', () => {
  const root = mkdtempSync(join(tmpdir(), 'gpui-debug-shaders-'))
  try {
    // The build machine's crate folder and a binary that names it.
    const crateDir = join(root, 'build-home', 'gpui-pre-windows-0.3.14')
    mkdirSync(join(crateDir, 'src'), { recursive: true })
    writeFileSync(join(crateDir, 'src', 'shaders.hlsl'), '#include "alpha_correction.hlsl"\n')
    writeFileSync(join(crateDir, 'src', 'alpha_correction.hlsl'), '// alpha\n')
    writeFileSync(join(crateDir, 'src', 'lib.rs'), '')
    const binary = join(root, 'Videorc.exe')
    writeFileSync(
      binary,
      Buffer.concat([Buffer.from([0x4d, 0x5a, 0]), Buffer.from(crateDir), Buffer.from([0])])
    )
    const metadata = {
      packages: [
        { name: 'gpui-pre-windows', version: '0.3.14', manifest_path: join(crateDir, 'Cargo.toml') }
      ]
    }
    const staged = join(root, 'staged')
    const manifest = stageShaders({ binary, out: staged, metadata })
    writeFileSync(join(staged, MANIFEST_FILE), JSON.stringify(manifest))
    assert.deepEqual(manifest.files, ['alpha_correction.hlsl', 'shaders.hlsl'])

    // The other machine has no such folder.
    rmSync(crateDir, { recursive: true })
    const restored = restoreShaders({ from: staged, binary })
    assert.equal(restored.dir, crateDir)
    assert.equal(restored.written.length, 2)
    assert.match(readFileSync(join(crateDir, 'src', 'shaders.hlsl'), 'utf8'), /alpha_correction/)
    assert.ok(existsSync(join(crateDir, 'src', 'alpha_correction.hlsl')))

    // A second restore writes nothing.
    assert.deepEqual(restoreShaders({ from: staged, binary }).written, [])
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('stage and restore refuse a binary that does not name the folder', () => {
  const root = mkdtempSync(join(tmpdir(), 'gpui-debug-shaders-'))
  try {
    const crateDir = join(root, 'gpui-pre-windows-0.3.14')
    mkdirSync(join(crateDir, 'src'), { recursive: true })
    writeFileSync(join(crateDir, 'src', 'shaders.hlsl'), '')
    const binary = join(root, 'Videorc.exe')
    writeFileSync(binary, 'MZ some other build')
    const metadata = {
      packages: [
        { name: 'gpui-pre-windows', version: '0.3.14', manifest_path: join(crateDir, 'Cargo.toml') }
      ]
    }
    assert.throws(
      () => stageShaders({ binary, out: join(root, 'out'), metadata }),
      /does not embed/
    )
    const staged = join(root, 'staged')
    mkdirSync(join(staged, 'src'), { recursive: true })
    writeFileSync(
      join(staged, MANIFEST_FILE),
      JSON.stringify({
        crate: 'gpui-pre-windows',
        version: '0.3.14',
        dir: crateDir,
        files: ['shaders.hlsl']
      })
    )
    assert.throws(() => restoreShaders({ from: staged, binary }), /for another build/)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
