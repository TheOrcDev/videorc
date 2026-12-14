# The GPUI app's macOS package (plan 260 S5.1a)

`pnpm package:gpui:macos` (`scripts/package-gpui-macos.mjs`) builds
`Videorc.app` **unsigned, for local runs**. Signing, notarising, uploading
and the release workflows are the owner's and are not here.

- `Contents/MacOS/Videorc`: the GPUI app, with `videorc-backend` and
  Connect an agent's `videorc-mcp` beside it (where `main.rs` looks).
- `Contents/Resources`: electron-builder's `extraResources` under the same
  names (`background-assets/bundled`, `buddy-assets/bundled`,
  `sounds/starter`, `licenses/rnnoise-rs`, `ffmpeg`, `videorc-logo.png`),
  Electron's `icon.icns`, and a relative symlink `videorc-mcp -> ../MacOS/videorc-mcp`
  (plan 262) so Electron-era MCP client configs keep working across the Mac swap.
  `videorc_app_core::bundled` finds the assets there.
- `Info.plist`: Electron's keys for `dev.theorcdev.videorc` (the same
  permission words), less Electron's own.

The entitlements here are Electron's less V8's two JIT keys
(`com.apple.security.cs.allow-jit`, `allow-unsigned-executable-memory`):
`entitlements.mac.plist` for the app, `entitlements.mac.inherit.plist` for
the backend, the bridge and FFmpeg. None of them runs a JIT. **If HTML
banners come back through CEF, its renderer needs both keys again.** A test
keeps these plists equal to Electron's less exactly those two. An unsigned
bundle carries none. The
Videorc Camera extension, its app group and its profile come with the
signed build.

## Sign, DMG, check

```sh
pnpm package:gpui:macos -- --binaries <dir with Videorc and videorc-backend>
pnpm sign:gpui:macos:local          # ad hoc unless --identity names one
pnpm dmg:gpui:macos                 # Videorc-<version>-mac-<arch>.dmg beside the app
pnpm check:gpui-packaged-app -- --app target/gpui-package/macos/Videorc-<version>-mac-arm64.dmg
```

- `sign:gpui:macos:local` (`scripts/sign-gpui-macos.mjs`) signs as Electron's
  build is signed (plan 214 P0a): inside out, never `--deep`, the hardened
  runtime on every code object, the inherit plist on every helper, and the app
  plist on the main executable last. One difference from Electron's layout:
  the backend and the bridge sit in `Contents/MacOS` beside the app (where
  `main.rs` looks), so they're signed as helpers from there. With
  `VIDEORC_MACOS_PROFILE_APP` and a Developer ID identity it embeds the Videorc
  Camera extension, its two keys, the restricted system-extension key and the
  app group (Electron's `embedCameraExtension`). Ad hoc, it never does.
- `dmg:gpui:macos` (`scripts/dmg-gpui-macos.mjs`): the app (copied with
  `ditto`) and an `/Applications` link on a compressed, read-only volume,
  checked with `hdiutil verify`. It isn't signed or stapled here.
- `check:gpui-packaged-app` (`scripts/check-gpui-packaged-app.mjs`), the GPUI
  `check-packaged-app`, reads an app or the one inside a DMG. It fails on:
  - The layout or `Info.plist`: version, permission words, `videorc://`.
  - Mixed architectures.
  - An unsigned bundle (unless `--allow-unsigned`; the arm64 linker's own ad
    hoc signature counts as unsigned).
  - A code object without the hardened runtime, or signed by another
    identity.
  - A failed `codesign --verify --deep --strict`.
  - Entitlements other than the app plist's on the main executable, or the
    inherit plist's on every helper.
  - A restricted camera key without the embedded profile, or on a helper.
  - An embedded extension of the wrong shape (Electron's own check).
  - With `--release`, a GPUI `runtime_shaders` build (Metal shader source in
    the binary): release builds need the Metal Toolchain.

Developer ID signing, notarising, stapling and publishing are the owner's
release steps and are not in these scripts.

Run it on an isolated profile:

```sh
pnpm package:gpui:macos -- --binaries ~/cloud-test/gpui-builds/latest
target/gpui-package/macos/Videorc.app/Contents/MacOS/Videorc --profile ~/videorc-profiles/package-check
```

## Links (`videorc://`)

The bundle declares `videorc` in `CFBundleURLTypes`. Electron registers it at
run time instead (`setAsDefaultProtocolClient`). AppKit hands the URL to
GPUI's `application:openURLs:`, and `main.rs` passes it to the core through
`on_open_urls`, so the account sign-in callback (`videorc://account/callback`)
reaches a running bundle.

A local bundle shares Electron's bundle id. LaunchServices registers it when
it runs, and on a Mac with the installed Electron app it may then get the
links meant for that app. Build local bundles with a low `--version`, and
unregister one once you're done with it:

```sh
/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister -u target/gpui-package/macos/Videorc.app
```
