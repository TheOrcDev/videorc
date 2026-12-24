<p align="center">
  <a href="https://videorc.com"><img src="assets/social/videorc-og.png" alt="Videorc: Go live everywhere. Free. One open-source desktop studio streams to YouTube, Twitch, Kick, X, TikTok, Instagram, and any RTMP server." /></a>
</p>

<p align="center">
  <a href="https://videorc.com"><img src="https://shieldcn.dev/badge/download-videorc.com-e11d48.svg?variant=branded" alt="Download at videorc.com" /></a>
</p>

# Videorc

Videorc is an open-source, AI-native desktop studio for creators: record your
screen and camera, stream to multiple platforms at once, and bring Sidekick, an
AI producer that keeps up with your chat while you're live. All from one window.

Videorc is a native Rust desktop app built with GPUI on macOS, Windows, and
Linux.

**Current release tracks**

- **[macOS Beta →](https://www.videorc.com/download/mac)**: macOS 13+, Apple
  Silicon (`arm64`). Signed, notarized, and stapled DMG.
- **[Windows Beta →](https://www.videorc.com/windows-beta)**: Windows 11 x64.
  Authenticode-signed installer, published as an owner-waived Beta (verified in
  a clean Windows 11 VM; no acceptance pass on a physical PC yet).
- **[Linux Beta →](https://www.videorc.com/linux-beta)**: Linux x64 AppImage,
  built on Ubuntu 24.04 LTS. Supported desktops: Ubuntu 24.04 GNOME and Omarchy
  Hyprland, both on Wayland. No physical acceptance pass has run yet. Unsigned,
  published as an owner-waived Beta.

Downloads are available at [videorc.com/download](https://www.videorc.com/download)
(sign-in required) and on
[GitHub Releases](https://github.com/TheOrcDev/videorc/releases) (no sign-in
required). All three tracks are pre-release Beta software: expect fast-moving
releases, rough edges, and occasional recording or streaming bugs while the app
is being hardened.

## Why Videorc

Most capture tools make you choose between "simple but shallow" and "powerful
but a cockpit". Videorc aims for the third option: a studio that is genuinely
simple to run (pick a scene, hit record) while the heavy lifting (a native
capture engine, multi-platform streaming, live captions, an AI producer)
happens underneath.

- **Scenes, not knobs.** Screen + camera, screen only, camera only, or
  side-by-side splits, with draggable camera placement, corner snapping,
  shapes, and framing controls.
- **Backgrounds with taste.** Bring your own wallpaper (PNG/WebP/JPEG), tune
  its visibility with one slider, or remove it for a full-bleed recording.
- **Record and stream in one pipeline.** Local MKV recording (with automatic
  MP4 remux), RTMP streaming, or both from a single encode, including
  simulcast fan-out to multiple destinations with per-target health status.
  Streaming quality is free on every plan: up to 1080p60, and true 4K30 on
  YouTube (other platforms ingest up to 1080p).
- **Live captions.** Streaming speech-to-text (~1s latency) on macOS and
  Windows, with optional caption burn-in on the stream, the recording, both, or
  neither. Live captions are not yet available on Linux.
- **Your avatar and Sidekick.** Your avatar is the character on your stream:
  name it, give it a personality and a look, and it greets people and reacts
  in a comic bubble, free (it starts off stream until you turn it on).
  Sidekick is the AI helper only you see: it catches questions from every
  platform with a drafted reply you approve, flags spam and abuse against your
  own rules, points out first-timers and reminds you of your promises. Sidekick
  is off by default and posts in chat only when you click. Cloud AI is opt-in,
  and after each stream a short report stays on your computer. See
  [docs/avatar.md](docs/avatar.md) and [docs/buddy.md](docs/buddy.md).
- **Platform-aware preview.** macOS presents leased GPU frames through a native
  `CAMetalLayer` sublayer on its own thread, docked or in a floating Preview
  window. Linux presents frames from the CPU preview ring through a Wayland
  subsurface (`wl_subsurface`) or X11 child window, falling back to a
  GPUI-drawn image where a child surface is unavailable. Windows paints frames
  from the CPU preview ring as a GPUI image, docked or floating (not a native
  D3D11 preview surface yet).
- **Signed auto-updates.** Signed, notarized macOS Beta builds and
  Authenticode-signed Windows Beta builds check the GPUI update feed, verify
  downloads against the feed checksum and publisher signature, and install on
  quit (or via Restart & install). Linux AppImage builds do not self-update
  yet; the app checks the public changelog and shows a notice when a newer
  Linux release is available.

## How it works

- **Native Rust desktop app (`apps/videorc`)** built with **GPUI** and the
  `videorc-kit` UI crate for the studio UI on macOS, Windows, and Linux.
- **Rust backend (`crates/videorc-backend`)** owns capture, composition,
  recording, and streaming; the desktop app talks to it over an authenticated
  localhost WebSocket protocol (`crates/videorc-protocol`).
- **FFmpeg** (an LGPL-compliant build, bundled in packaged releases) drives
  encoding and output.
- **SQLite** local session library: your recordings and Sidekick's stream
  reports stay on your machine.

## Open source & pricing

The desktop app (capture, scenes, recording, streaming, captions UI) is free
software under **AGPL-3.0**. You can build it, run it, and audit every line
that touches your camera, microphone, and screen.

Cloud AI features (live captions and Sidekick) require Videorc Premium through
a signed-in Videorc account: the desktop app never holds AI provider keys, and
nothing goes to the cloud until you turn it on. Hosted AI is what funds the
project.

## Build from source

Prerequisites: `rustup` (`rust-toolchain.toml` pins the Rust version, with
`rustfmt` and `clippy`, and `rustup` installs it) and FFmpeg. Packaging, FFmpeg fetch
scripts, and the smoke/test suites also use Node.js 24.x and pnpm 11
(`.node-version`, `engines`, and `packageManager` keep local tools aligned with
CI; Corepack installs the pinned pnpm 11).

- **macOS**: uses `ffmpeg` on `PATH` for source development.
- **Windows**: requires the MSVC toolchain (Visual Studio Build Tools). Fetch
  the pinned LGPL FFmpeg bundle with `pnpm ffmpeg:fetch:windows` (dev builds
  pick up `vendor/ffmpeg/windows-x64/bin/ffmpeg.exe` automatically).
- **Linux**: uses `ffmpeg` on `PATH` for source development (or fetch the
  pinned LGPL bundle with `pnpm ffmpeg:fetch:linux` for packaging and matrix
  smokes). Building GPUI and Linux capture requires system development headers
  (Wayland, X11, Vulkan, fontconfig, PipeWire, and GLib; see
  `.github/workflows/gpui-compile.yml`), plus PipeWire and `xdg-desktop-portal`
  running in your user session for screen capture.

Build and run the native desktop app:

```sh
cargo build -p videorc-backend
cargo run -p videorc-app --bin Videorc -- --profile /tmp/videorc-profile
```

The app launches `videorc-backend` automatically (pass `--cargo-run` after `--`
to let it invoke `cargo run -p videorc-backend`). Without `--profile`, the dev
app opens your real Videorc data directory.

Default data and recording paths:

- **macOS**: recordings in `~/Movies/Videorc/Recordings`; app data and
  `videorc.sqlite3` in `~/Library/Application Support/Videorc/`.
- **Windows**: recordings in `%USERPROFILE%\Videos\Videorc\Recordings`; app
  data and `videorc.sqlite3` in `%APPDATA%\Videorc\`.
- **Linux**: recordings in `<XDG_VIDEOS_DIR>/Videorc/Recordings` (typically
  `~/Videos/Videorc/Recordings`); app settings and logs in
  `~/.config/Videorc/` (`$XDG_CONFIG_HOME/Videorc`) and `videorc.sqlite3` in
  `~/.videorc/videorc.sqlite3`.

Platform dev guides: [docs/windows-dev-loop.md](docs/windows-dev-loop.md) and
[docs/linux-dev-loop.md](docs/linux-dev-loop.md).

Install Node/pnpm tooling when running packaging or test scripts:

```sh
corepack enable
corepack install
pnpm install
```

To produce a local unsigned GPUI package:

```sh
# macOS (requires Xcode's Metal Toolchain for precompiled shaders;
# drop `--no-default-features` on `videorc-app` for a local runtime-shader build)
pnpm build:gpui:macos:release
pnpm package:gpui:macos
```

Local unsigned packaging also exists for Windows (`pnpm package:gpui:windows`
after `pnpm ffmpeg:fetch:windows`, `pnpm ffmpeg:build:capture:windows`,
`pnpm package:backend:gpui:windows`, and
`cargo build --release -p videorc-app --bin Videorc`, with NSIS `makensis`
installed or `--stage-only`) and Linux (`pnpm package:gpui:linux -- --appimage`
after `pnpm ffmpeg:fetch:linux`, `pnpm onnxruntime:fetch`, and release builds
of `videorc-backend`, `videorc-mcp`, and `videorc-app`). See
[docs/distribution.md](docs/distribution.md) and
[docs/releases/](docs/releases/) for signing, notarization, and FFmpeg
distribution details.

For live microphone noise suppression, see [RNNoise setup and behavior](docs/rnnoise.md).

> **Note for contributors on `apps/desktop`:** the legacy Electron + React
> shell still lives in `apps/desktop` because `apps/desktop/package.json` is
> currently the shared release version source (`apps/videorc/build.rs`),
> bundled assets (backgrounds, avatar packs, starter sounds) still live there,
> the macOS `0.39.0` Electron bridge and existing Electron-based smoke scripts
> still depend on it, and `pnpm dev` still launches Electron.

## Development & verification

[AGENTS.md](AGENTS.md) is the contributor guide: verification gates, recording
and preview rules, and repo conventions. The short loop:

```sh
cargo fmt --check --all
cargo test -p videorc-backend
cargo clippy -p videorc-backend --all-targets -- -D warnings
cargo check -p videorc-app-core -p videorc-kit -p videorc-protocol -p videorc-app --all-targets
pnpm format:check
pnpm lint
pnpm typecheck
pnpm test:scripts
```

Hosted PR CI runs the Rust advisory audit, `cargo fmt`, `clippy`, Rust unit
tests, JS advisory audit, format/lint/typecheck, desktop unit tests, and Node
script tests (the Rust and desktop unit test jobs are skipped while a PR is a
draft). Device, preview, recording, and packaging smokes need a local machine;
the full local non-packaged acceptance gate is:

```sh
pnpm smoke:local-gates
```

App smokes start the legacy Electron shell by default; set `VIDEORC_APP=gpui`
to run them on the native app. Notable smokes: `pnpm smoke:gpui-studio`
launches the GPUI app on an isolated profile and records a test-pattern take,
`pnpm smoke:multistream` proves simulcast fan-out end to end against local
RTMP listeners (including the offline-destination failure guarantee), and
`pnpm check:gpui-packaged-app` verifies a packaged GPUI bundle. None of the
default cross-platform smokes require camera, microphone, or screen
permissions.

## Contributing

Videorc is in Beta on macOS, Windows, and Linux. Bug reports with reproduction
steps are very welcome; never attach credentials, recordings, or an unverified
support bundle to a public issue (Windows testers can use the privacy-safe
Windows issue form). For larger changes, please open an issue first so we can
agree on the shape before you invest in a PR. Read [AGENTS.md](AGENTS.md)
before touching recording or preview code: those areas have non-negotiable
verification gates.

## Contributors

- **[TheOrcDev](https://github.com/TheOrcDev)**: Warchief
- **[Jay](https://github.com/radiumcoders)**: Grunt

<p align="center">
  <a href="https://github.com/TheOrcDev/videorc/graphs/contributors">
    <img src="https://contrib.rocks/image?repo=TheOrcDev/videorc" alt="Contributors" />
  </a>
</p>

## License

Code: [AGPL-3.0](LICENSE). Brand: the Videorc name, logo, and app icon are not
part of the code license; see [TRADEMARK.md](TRADEMARK.md) before distributing
a modified build. The bundled FFmpeg is built LGPL-compliant; see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and
[docs/distribution.md](docs/distribution.md) for third-party licensing notes.
