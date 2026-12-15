// Windows refuses file symlinks without Developer Mode or an elevated token
// (EPERM). Tests that build symlinks to prove a macOS release gate skip with
// this reason on such a host instead of failing; any other error is left to
// the test so a real fault still shows.

import { mkdtempSync, readlinkSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, sep } from 'node:path'

/** `false` when this host can create file symlinks, else the skip reason. */
export function symlinkSkipReason() {
  const directory = mkdtempSync(join(tmpdir(), 'videorc-symlink-probe-'))
  try {
    const target = join(directory, 'target')
    writeFileSync(target, '')
    symlinkSync(target, join(directory, 'link'))
    return false
  } catch (error) {
    return error?.code === 'EPERM' ? 'this host cannot create symlinks (EPERM)' : false
  } finally {
    rmSync(directory, { recursive: true, force: true })
  }
}

/**
 * A link's target with `/` separators. Windows stores a relative target such as
 * `../MacOS/videorc-mcp` as `..\\MacOS\\videorc-mcp` (Node writes it with the
 * platform's separator), so a test proving a macOS bundle's link reads it back
 * the way macOS would. Elsewhere it is `readlinkSync` unchanged.
 */
export function readLinkPosix(file) {
  const target = readlinkSync(file)
  return sep === '/' ? target : target.split(sep).join('/')
}
