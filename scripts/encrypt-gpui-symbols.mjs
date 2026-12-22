#!/usr/bin/env node
// Plan 280: encrypts the Windows PDB symbols archive with the repo's RSA
// public key (`config/release-windows-symbols-public.pem`) using a fresh
// random AES-256-GCM key before the 1-day GitHub Actions handoff artifact.
// Fails closed if the public key is missing or invalid; never falls back to a
// plain upload.
//
//   node scripts/encrypt-gpui-symbols.mjs \
//     --input <Videorc-X.Y.Z-win-x64-symbols.zip> \
//     --output <Videorc-X.Y.Z-win-x64-symbols.zip.enc> \
//     [--public-key config/release-windows-symbols-public.pem] \
//     [--delete-input]

import { rmSync } from 'node:fs'
import { resolve } from 'node:path'

import {
  SYMBOLS_PUBLIC_KEY_REPO_PATH,
  encryptSymbolsArchive,
  loadSymbolsPublicKey
} from './lib/gpui-release-symbols-crypto.mjs'

function parseArgs(argv) {
  const options = {
    'public-key': SYMBOLS_PUBLIC_KEY_REPO_PATH,
    deleteInput: false,
    checkKey: false
  }
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i]
    if (arg === '--') continue
    if (['--input', '--output', '--public-key'].includes(arg)) {
      if (i + 1 >= argv.length) throw new Error(`${arg} needs a value`)
      options[arg.slice(2)] = argv[++i]
    } else if (arg === '--delete-input') {
      options.deleteInput = true
    } else if (arg === '--check-key') {
      options.checkKey = true
    } else if (arg === '-h' || arg === '--help') {
      options.help = true
    } else {
      throw new Error(`unknown argument ${arg}`)
    }
  }
  return options
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(
      'node scripts/encrypt-gpui-symbols.mjs (--check-key | --input <symbols.zip> --output <symbols.zip.enc> [--delete-input]) [--public-key <pem>]'
    )
    return
  }
  const publicKeyPath = resolve(options['public-key'])
  if (options.checkKey) {
    const key = loadSymbolsPublicKey(publicKeyPath)
    console.log(
      `[encrypt-gpui-symbols] OK public key ${publicKeyPath} (${key.asymmetricKeyDetails?.modulusLength}-bit RSA)`
    )
    return
  }
  if (!options.input || !options.output) {
    throw new Error('--input and --output are required')
  }
  const inputPath = resolve(options.input)
  const outputPath = resolve(options.output)
  const result = await encryptSymbolsArchive({ inputPath, outputPath, publicKeyPath })
  if (options.deleteInput) {
    rmSync(inputPath, { force: true })
    rmSync(`${inputPath}.sha256`, { force: true })
  }
  console.log(
    `[encrypt-gpui-symbols] OK ${outputPath} (${result.outputSizeBytes} bytes, plaintext sha256 ${result.plaintextSha256}${options.deleteInput ? ', deleted plain input' : ''})`
  )
}

main().catch((error) => {
  console.error(`[encrypt-gpui-symbols] FAIL (${error instanceof Error ? error.message : error})`)
  process.exitCode = 1
})
