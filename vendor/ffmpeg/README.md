# Bundled FFmpeg

Videorc packages FFmpeg as a separate executable resource for the public macOS
Beta and for gated Windows Alpha candidates. Public users must not need a
separate Homebrew, Chocolatey, or manual FFmpeg installation.

The bundle must be built without `--enable-gpl` and without `--enable-nonfree`.
The macOS build script stages the current architecture at:

```text
vendor/ffmpeg/current/
```

That directory is intentionally ignored by git. Build it locally or in CI with:

```sh
pnpm ffmpeg:status:macos   # prints whether the existing bundle can be reused
pnpm ffmpeg:build:macos
```

`pnpm ffmpeg:build:macos` already reuses `vendor/ffmpeg/current` when the
binaries exist and pass the capture-clock check. It also reuses a previously
downloaded tarball in `vendor/ffmpeg/_src`. On the owner's release Mac, keep
those directories and `target/` between releases. Do not `cargo clean` and do
not set `FFMPEG_REBUILD=1` unless the FFmpeg version, OpenSSL prefix, or
AVFoundation clock patch changed. The first compile after a clean clone is
cold; later releases on the same machine should skip the FFmpeg compile.

The staged bundle includes:

- `bin/ffmpeg`
- `NOTICE.txt`
- `SOURCE.txt`
- `BUILD-CONFIG.txt`
- FFmpeg LGPL license texts and upstream license overview from the exact source archive

Do not commit generated FFmpeg binaries to this repository. Release artifacts
should include the staged bundle as an Electron extra resource.

## Linux and Windows trimmed LGPL bundles

Linux x64 and Windows x64 build Videorc's trimmed static LGPL FFmpeg from the
SHA-256-pinned source tarballs in `trimmed-pin.json` using the shared allowlist
in `scripts/lib/ffmpeg-trimmed-flags.mjs` (plan 280 B5). Build or reuse them
with:

```sh
pnpm ffmpeg:fetch:linux     # requires gcc/g++, make, pkg-config, libva-dev, libdrm-dev, libpulse-dev, nasm, meson, ninja
pnpm ffmpeg:fetch:windows   # requires MSYS2 UCRT64 (make, patch, gcc, pkgconf, nasm, meson, ninja, cmake)
```

The ignored staging directories are:

```text
vendor/ffmpeg/linux-x64/
vendor/ffmpeg/windows-x64/
```

Each must contain:

- `bin/ffmpeg` / `bin/ffmpeg.exe`
- `bin/ffprobe` / `bin/ffprobe.exe`
- `LICENSE.txt` and `licenses/` (FFmpeg LGPL plus statically linked third-party licenses)
- `NOTICE.txt`
- `SOURCE.txt`, including the exact source archive URLs, SHA-256 hashes, and recipe SHA-256
- `BUILD-CONFIG.txt`

Both builders refuse any GPL or nonfree configure flag, fail closed on a
checksum mismatch, missing allowlisted runtime component, or unexpected shared
library dependency, and verify a real `libopenh264` encode before staging.
`ffprobe` is release-critical: recording analysis, repair, and acceptance gates
derive it as the sibling of the bundled `ffmpeg`.

Keep downloaded archives and staged binaries out of git; publish the
corresponding-source breadcrumb beside the installer according to
[../../docs/distribution.md](../../docs/distribution.md).
