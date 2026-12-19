import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import { buildDiscordReleaseMessage } from '../notify-discord-release.mjs'

describe('buildDiscordReleaseMessage', () => {
  it('drops the -beta suffix and renders a short titled bullet list', () => {
    const message = buildDiscordReleaseMessage({
      version: '0.9.17-beta.1',
      channel: 'beta',
      platforms: ['macos'],
      title: 'A calmer permission grant, a steadier preview',
      highlights: ['Grant no longer errors', 'Preview no longer stretches']
    })
    assert.match(message, /🚀 \*\*Videorc 0\.9\.17: A calmer permission grant/)
    assert.ok(!message.includes('beta'))
    assert.match(message, /• Grant no longer errors/)
    assert.match(message, /• Preview no longer stretches/)
    assert.doesNotMatch(message, /Update from Settings/)
    assert.doesNotMatch(message, /videorc\.com\/download/)
  })

  it('labels Windows Alpha and directs users to the Windows download', () => {
    const message = buildDiscordReleaseMessage({
      version: '0.10.0-alpha.1',
      channel: 'alpha',
      platforms: ['windows'],
      title: 'The first Windows test build',
      highlights: ['Signed for Windows 11 x64.']
    })

    assert.match(
      message,
      /🚀 \*\*Videorc 0\.10\.0 Alpha 1 for Windows: The first Windows test build\*\*/
    )
    assert.match(
      message,
      /Download the Windows Alpha: https:\/\/www\.videorc\.com\/download\/windows/
    )
    assert.doesNotMatch(message, /Update from Settings/)
  })

  it('preserves both platform names when an Alpha entry applies to both', () => {
    const message = buildDiscordReleaseMessage({
      version: '0.10.0-alpha.2',
      channel: 'alpha',
      platforms: ['macos', 'windows'],
      title: 'A shared Alpha build',
      highlights: ['Available on both desktop platforms.']
    })

    assert.match(message, /0\.10\.0 Alpha 2 for macOS and Windows/)
    assert.match(message, /Choose your Alpha download: https:\/\/www\.videorc\.com\/download/)
    assert.doesNotMatch(message, /download\/windows/)
    assert.doesNotMatch(message, /Update from Settings/)
  })

  it('labels Linux Alpha and directs users to the download page', () => {
    const message = buildDiscordReleaseMessage({
      version: '0.10.0-alpha.1',
      channel: 'alpha',
      platforms: ['linux'],
      title: 'The first Linux test build',
      highlights: ['Unsigned Ubuntu AppImage.']
    })

    assert.match(
      message,
      /🚀 \*\*Videorc 0\.10\.0 Alpha 1 for Linux: The first Linux test build\*\*/
    )
    assert.match(message, /Download the Linux Alpha: https:\/\/www\.videorc\.com\/download/)
    assert.doesNotMatch(message, /download\/windows/)
    assert.doesNotMatch(message, /Update from Settings/)
  })

  it('scopes a shared macOS and Linux Beta entry to its Linux Beta post', () => {
    const entry = {
      version: '0.39.2-beta.1',
      channel: 'beta',
      platforms: ['macos', 'linux'],
      title: 'Vertical streams go out full size',
      highlights: ['Vertical streams go out full size']
    }
    const mac = buildDiscordReleaseMessage(entry)
    assert.match(mac, /\*\*Videorc 0\.39\.2: Vertical streams/)
    assert.doesNotMatch(mac, /Linux/)
    const linux = buildDiscordReleaseMessage(entry, { platform: 'linux' })
    assert.match(linux, /\*\*Videorc 0\.39\.2 for Linux: Vertical streams/)
    assert.match(linux, /Download the Linux Beta: https:\/\/www\.videorc\.com\/download$/)
    assert.doesNotMatch(linux, /Alpha/)
    assert.throws(
      () => buildDiscordReleaseMessage(entry, { platform: 'windows' }),
      /does not list windows/
    )
  })

  it('labels a Windows-only Beta and links the Windows download', () => {
    const entry = {
      version: '0.39.7-beta.1',
      channel: 'beta',
      platforms: ['windows'],
      title: 'The new Videorc comes to Windows',
      highlights: ['The new Videorc app is now a Windows Beta.']
    }
    for (const message of [
      buildDiscordReleaseMessage(entry),
      buildDiscordReleaseMessage(entry, { platform: 'windows' })
    ]) {
      assert.match(message, /\*\*Videorc 0\.39\.7 for Windows: The new Videorc/)
      assert.match(
        message,
        /Download the Windows Beta: https:\/\/www\.videorc\.com\/download\/windows$/
      )
      assert.doesNotMatch(message, /Alpha/)
    }
  })

  it('never calls a stable Windows release a Beta', () => {
    const entry = {
      version: '0.40.0',
      channel: 'stable',
      platforms: ['windows'],
      title: 'Windows is stable',
      highlights: ['Stable on Windows.']
    }
    for (const message of [
      buildDiscordReleaseMessage(entry),
      buildDiscordReleaseMessage(entry, { platform: 'windows' })
    ]) {
      assert.match(message, /\*\*Videorc 0\.40\.0: Windows is stable\*\*/)
      assert.doesNotMatch(message, /Beta/)
      assert.doesNotMatch(message, /Download the/)
    }
  })

  it('names Windows and Linux on a shared Alpha entry', () => {
    const message = buildDiscordReleaseMessage({
      version: '0.10.0-alpha.3',
      channel: 'alpha',
      platforms: ['windows', 'linux'],
      title: 'A shared Alpha build',
      highlights: ['Available on Windows and Linux.']
    })

    assert.match(message, /0\.10\.0 Alpha 3 for Windows and Linux/)
    assert.match(message, /Choose your Alpha download: https:\/\/www\.videorc\.com\/download/)
    assert.doesNotMatch(message, /download\/windows/)
    assert.doesNotMatch(message, /Update from Settings/)
  })

  it('caps at 4 highlights and adds an "and more" line', () => {
    const message = buildDiscordReleaseMessage({
      version: '1.0.0',
      title: 'Big one',
      highlights: ['a', 'b', 'c', 'd', 'e', 'f']
    })
    assert.equal((message.match(/^• /gm) ?? []).length, 4)
    assert.match(message, /…and more\./)
    assert.doesNotMatch(message, /Update from Settings/)
  })

  it('strips inline markdown emphasis and links from highlights', () => {
    const message = buildDiscordReleaseMessage({
      version: '1.2.3',
      title: 'T',
      highlights: ['See **bold** and [the page](https://videorc.com/x) and `code`']
    })
    assert.match(message, /• See bold and the page and code$/m)
    assert.ok(!message.includes('https://videorc.com/x'))
    assert.doesNotMatch(message, /Update from Settings/)
  })
})
