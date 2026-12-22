# The GPUI release

> **Status: approved by the owner (Q210, 7 December 2026); rewritten for the
> macOS and Linux switch by plan 262 B5 (owner answers Q1 to Q8, 14 December
> 2026).** This changes no workflow.
>
> **How to read it.** **OWNER ONLY** marks a step an agent prepares and stops at:
> any upload, any Vercel, feed or workflow change, the version bump, the Electron
> bridge release, the clean macOS account run, certificate renewal and keychain
> changes, announcements. Agents build, sign, notarise and staple GPUI release
> candidates themselves (owner, 3 and 7 December 2026). Every other step is a
> command or a check an agent may run on a candidate that is not being published.
> One standing exception: an agent may dispatch the GPUI Windows candidate and
> approve its environment ([Windows](#windows-gaps-b1)).

Plan 260 (`plans/260-gpui-rewrite.md`) replaces the Electron app with the GPUI
app. Plan 262 (`plans/262-gpui-final-switch-mac-linux.md`, owner D18) switches
**macOS and Linux now** and leaves Windows for later:

- **macOS:** the Electron **bridge build** (0.39.0) hands every install over to
  the GPUI app (0.39.1) through a second feed that only the bridge build and the
  GPUI app read. New downloads become the GPUI DMG.
- **Linux:** there is no bridge and no self-update. The switch is a download
  swap (the GPUI AppImage) plus a published changelog entry, which is what the
  Electron AppImage's About notice reads.
- **Windows:** the first GPUI Windows Beta, `0.39.7-beta.1` (version and
  changelog in #3213), is public since 2026-12-19 on the owner's waiver
  ([Windows](#windows-gaps-b1), `docs/releases/0.39.7.md`): the Windows
  download serves it. Installed Electron Alphas stay on Electron
  (`docs/releases/windows-alpha-runbook.md`): no Windows bridge is released yet.

This file is how the GPUI release is built, checked, signed, published and
switched on, and how it is rolled back.

## What exists today, and what does not

| Step                                                                                 | State on main                                                                                                                           |
| ------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------- |
| Unsigned bundle: `pnpm package:gpui:macos`                                           | exists (S5.1a)                                                                                                                          |
| Sign inside out with an identity: `pnpm sign:gpui:macos:local -- --identity ...`     | exists; ad hoc by default, a Developer ID with `--identity`                                                                             |
| DMG: `pnpm dmg:gpui:macos`                                                           | exists; unsigned, not notarised                                                                                                         |
| Read it back: `pnpm check:gpui-packaged-app -- --release --notarized`                | exists (`--release` refuses ad hoc, another team and `--allow-unsigned`, review I8)                                                     |
| `--bridge-version <V>` on that check                                                 | exists (review I7, #2614: `scripts/lib/gpui-bridge-version.mjs`)                                                                        |
| Notarise and staple the GPUI app and DMG: `pnpm notarize:gpui:macos`                 | exists (`scripts/notarize-gpui-macos.mjs`); `--dmg` also makes, signs, notarises and staples the DMG                                    |
| The update zip and `latest-mac.yml` for the GPUI app                                 | exists: `pnpm feed:gpui` (#2661; the rehearsal feed uses the same writer, `scripts/lib/gpui-update-feed.mjs`)                           |
| Upload to `updates/gpui/macos/` on every origin: `pnpm release:upload:gpui:macos`    | exists (`scripts/upload-gpui-macos-release.mjs`); a dry run unless the owner passes `--upload --confirm-version <V'>`                   |
| The bridge's marker file in the Electron build's resources                           | exists: `dist:release:bridge` (`apps/desktop/electron-builder.bridge.cjs`); `updater-bridge.test.ts` allows that file only              |
| The web feed: `/api/updates/gpui/`, `/api/updates/mirror/gpui/`                      | **live**: web #211 merged 2026-12-13, `VIDEORC_GPUI_UPDATE_FEED` on, serving Beta 5 (`0.38.4`) on 2026-12-14                            |
| A 404 on the feed reads "feed unavailable" and both apps keep re-checking            | exists (plan 262 B7, #3094): GPUI `UnsupportedReason::FeedUnavailable`, Electron `reason: 'feed-unavailable'`                           |
| The bridge build picked by version, and the bridge above the live GPUI feed          | exists (plan 262 B2 + B3, #3100): `scripts/dist-desktop-macos-release.mjs`, `release:upload:preflight:macos`                            |
| The GPUI Linux AppImage candidate: `release-linux-alpha.yml -f app=gpui`             | exists (plan 262 B6, #3097); its own candidate prefix and identity, the 7 bundled sign-ins compiled in                                  |
| The web download per platform (`VIDEORC_DOWNLOAD_APP`, `VIDEORC_LINUX_DOWNLOAD_APP`) | videorc-web #218 (plan 262 B4), open: the owner merges it; production serves Electron until the owner flips it                          |
| The crossover proof on signed builds: `pnpm crossover:proof`                         | exists (#2641, merged); `--owner-steps` lists what the owner provides                                                                   |
| Validate a GPUI candidate: `pnpm release:validate:gpui:macos -- --version <V'> ...`  | exists (`scripts/validate-gpui-macos-release.mjs`; `pnpm release:validate:macos -- --app gpui` dispatches to the same)                  |
| The GPUI release record: `pnpm release:record:gpui:macos`                            | exists (`scripts/generate-gpui-macos-release-record.mjs`)                                                                               |
| The Mac download, its manifest and the changelog: `pnpm release:publish:gpui:macos`  | exists (plan 262 B8, `scripts/publish-gpui-release.mjs`); a dry run unless the owner passes `--upload --confirm-release-id <releaseId>` |
| The Linux changelog entry: `pnpm release:publish:gpui:linux-changelog`               | exists (plan 262 B8, same script); `changelog/changelog.json` only                                                                      |
| The Linux public download: `pnpm release:publish:gpui:linux-download`                | exists (W280, `scripts/publish-linux-public-release.mjs`); a dry run unless the owner adds `--upload --confirm-release-id <releaseId>`  |
| A GPUI macOS release workflow                                                        | none: the Mac GPUI release runs on the release Mac (below)                                                                              |
| The GPUI Windows candidate: `sign-windows-alpha.yml -f app=gpui`                     | exists (gaps B1); with `latest.yml`, `release.json`, `.sha256`; an artifact only ([Windows](#windows-gaps-b1))                          |
| Check it: `pnpm release:validate:gpui:windows -- --dir <dir>`                        | exists (gaps B1, `scripts/lib/gpui-windows-release.mjs`)                                                                                |
| The Windows feed: `pnpm release:upload:gpui:windows`                                 | exists (gaps B1, `updates/gpui/windows/` only); a dry run unless the owner passes `--upload`                                            |
| The Windows download and changelog: `pnpm release:publish:gpui:windows`              | exists (gaps B1); a dry run unless the owner passes `--upload --confirm-release-id <V>-beta.<N>`                                        |
| The Windows bridge build: `pnpm package:desktop:windows:unsigned`                    | exists (gaps B2, #3178); `WINDOWS_BRIDGE_FLOOR_VERSION` is `null`, so no Windows release is a bridge yet                                |
| The Windows crossover proof: `pnpm crossover:proof` on Windows                       | exists (gaps B3, #3178: `scripts/crossover-proof-windows.mjs`); `--windows-steps` lists what a run needs                                |
| The Windows update way back: `pnpm smoke:gpui-updater:windows`                       | exists (WC-4.3, B7, #3179); [`docs/gpui/windows-updater.md`](../../../docs/gpui/windows-updater.md)                                     |

## The two versions (review I7)

The GPUI app's version is compiled in from `apps/desktop/package.json`
(`apps/videorc/build.rs`), the same file the Electron build reads. electron-updater
offers an update only when the feed's version is **strictly greater** than the
running one (`AppUpdater.js:339-360`). So:

- The Electron **bridge build** is cut at `V` (a plain `x.y.z`) on Electron's feed.
- The **GPUI app** on the GPUI feed is a plain `x.y.z` at least one patch above
  `V`: `V'`. A pair cut at one version never hands over.
- No prerelease tag or build metadata may carry the difference: a prerelease
  bridge switches electron-updater to that tag's channel file, and metadata is
  ignored by the comparison.
- Both apps keep reading the one version source. Do not compute "desktop version
  plus one" inside the GPUI app: every consumer keyed by the release version
  (changelog notice, release-notes link, `Videorc-Desktop/<v>`) would break.
- Record two source commits, as the Windows Alpha does: the bridge's (at `V`) and
  the GPUI app's (at `V'`, a later commit). The version source moves out of
  `apps/desktop` in Phase 6.

The packaged-app check enforces it:
`pnpm check:gpui-packaged-app -- --release --bridge-version <V>` refuses a bundle
at or below `V` (`scripts/lib/gpui-bridge-version.mjs`, tested against
electron-updater's own comparison).

**The switch numbers (owner Q2, 14 December 2026):** the bridge `V` is
**`0.39.0`** and the GPUI app `V'` is **`0.39.1`**. Nothing else may take either
number first: a Windows Alpha cut before the switch takes `0.38.5` or a number
above `0.39.1`. After the switch Windows Alphas and GPUI releases share
`apps/desktop/package.json` and each takes the next number (for example GPUI
`0.39.1`, Windows `0.39.2-alpha.1`, GPUI `0.39.3`); each feed only compares within
itself.

## The order (the GPUI feed is live)

The GPUI feed is **not dark**: since web #211 (2026-12-13)
`VIDEORC_GPUI_UPDATE_FEED` is on and `/api/updates/gpui/latest-mac.yml` serves the
newest beta (`0.38.4` on 2026-12-14). A bridge build reads that feed the moment it
is installed. So the bridge is published **above** what the GPUI feed serves:
every bridge then sees an older GPUI version and stays on Electron, and
publishing `V'` on the GPUI feed is the switch moment. Every step is the owner's
(plan 262 Phase D) unless it says an agent may.

**Before step 1:** plan 262's switch gates are PASS or carry an owner waiver
(Readiness), in particular C3 (the signed bridge cases and the rollback
rehearsal) and C4 (`pnpm crossover:proof` reporting `QUALIFYING RUN` in a clean
macOS account, never the owner's profile, then the swapped GPUI app launched).
B7 (#3094) must be in the bridge source, so an un-swapped bridge recovers when a
turned-off feed comes back.

1. **Bridge version PR. OWNER ONLY (D1).** `apps/desktop/package.json` to `0.39.0`
   and `changelog/0.39.0-beta.1.md` (`channel: beta`, `platforms: [macos]`, saying
   the next update brings the new app), through a reviewed PR to protected `main`.
   Record the bridge source commit.
2. **Publish the bridge `0.39.0` on Electron's feed. OWNER ONLY (D2).** Sections 1
   and 2 of `SKILL.md` (macOS only). From `0.39.0` on,
   `node scripts/dist-desktop-macos-release.mjs` builds `dist:release:bridge`
   (B3), `release:validate:macos` requires the bridge's marker file in the app's Resources,
   and `release:upload:preflight:macos` reads the live GPUI `latest-mac.yml` and
   refuses a bridge at or below it (B2). It must pass against `0.38.4`; a refusal
   is a STOP, never a bypass. Every Electron Mac install then updates to `0.39.0`
   and stays on Electron. Installs with an HTML banner (D17 R3) keep reading
   Electron's feed. Beta users already on the GPUI app see nothing. Verify that
   `/api/updates/latest-mac.yml` says `0.39.0` and `/api/updates/gpui/latest-mac.yml`
   still says the beta. This step may sit for days: a soak of the bridge with no
   change a streamer sees.
3. **Switch version PR. OWNER ONLY (D1).** `apps/desktop/package.json` to `0.39.1`
   with `changelog/0.39.1-beta.1.md` (`platforms: [macos]`) and
   `changelog/0.39.1-alpha.1.md` (`platforms: [linux]`), through a reviewed PR.
   Record the GPUI source commit (a later commit than the bridge's).
4. **Build, sign, notarise and check GPUI `0.39.1`** (next section) with
   `--bridge-version 0.39.0`, then the feed (`pnpm feed:gpui`) and the record:
   `pnpm release:record:gpui:macos` with `--app <Videorc.app>`, `--dmg <dmg>`,
   `--feed-dir <feed dir>`,
   `--version 0.39.1`, `--bridge-version 0.39.0` and `--bridge-commit <bridge commit>`
   writes `<feed dir>/gpui-release.json`. An agent may run this local macOS part. The
   Linux candidate from the same commit is **OWNER ONLY**
   ([The Linux switch](#the-linux-switch), step 1). Nothing is public yet.
5. **Publish the GPUI feed files: the Mac switch. OWNER ONLY (D3).**
   `pnpm release:upload:gpui:macos -- --dir <feed dir> --upload --confirm-version 0.39.1`
   (Publishing). The feed is live, so the primary's `latest-mac.yml` write is the
   moment every bridge on `0.39.0` and every GPUI beta sees `0.39.1` and installs
   it at quit. Verify at once (Switching on and verifying).
6. **Publish the Mac download, its manifest and the changelog. OWNER ONLY (D3,
   B8).**
   `pnpm release:publish:gpui:macos -- --record <feed dir>/gpui-release.json --dmg <Videorc-0.39.1-mac-arm64.dmg> --release-id 0.39.1-beta.1`,
   a dry run first, then the same with
   `--upload --confirm-release-id 0.39.1-beta.1` (Publishing). It needs the
   record from step 4 and the stapled DMG. After step 5, so the public changelog
   never names a version the feed does not serve.
7. **Point the Mac download at the GPUI app. OWNER ONLY.** With videorc-web #218
   (B4) merged and deployed: set `VIDEORC_DOWNLOAD_APP=gpui` and
   `VIDEORC_DOWNLOAD_MANIFEST_OBJECT_KEY=releases/macos/gpui/latest/release.json`
   together (an explicit key always wins over the app setting), leave the previous
   key at its default (Electron's `releases/macos/latest/release.json`, which the
   GPUI publisher never writes), then `pnpm release:web:redeploy` and
   `pnpm release:web:check` (`web-production: PASS`). The settings, their defaults
   and the previous-version route are videorc-web's
   [`docs/downloads.md`](https://github.com/TheOrcDev/videorc-web/blob/main/docs/downloads.md),
   "The app each platform serves (plan 262 B4)".
8. **Linux (D4):** [The Linux switch](#the-linux-switch), the same day or later.
9. **Record and announce. OWNER ONLY (D5).** Write `docs/releases/0.39.0.md`
   (bridge) and `docs/releases/0.39.1.md` (GPUI macOS and Linux, both source
   commits), keep the previous Electron downloads for one cycle, then announce
   each platform from its changelog entry once it is live.

### Electron Mac releases after the switch

Electron's Mac feed stays at `0.39.0` and is never edited by a GPUI step. It still
serves installs held by an HTML banner (R3) and any Electron install that had not
updated yet. A later Electron Mac release (a fix for held installs) is always a
bridge build (B3 builds it by version) and must pass B2, so its version `W` is
above the live GPUI version. A not-yet-updated Electron install that takes `W`
then reads the GPUI feed and stays on Electron until the GPUI feed serves a
version above `W`. Publish such a release only with the owner's go, and follow it
with a GPUI release above `W`.

## Build, sign, notarise, check (macOS arm64)

Prerequisites, all provided and renewed by the owner: the macOS prerequisites of
this skill (`APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, and the seven
`VIDEORC_BUNDLED_*` OAuth sign-in variables from `~/.videorc-release.env`;
the Developer ID identity `Uros Miric (C2PA37RB58)` in the keychain; the one
provisioning profile `VIDEORC_MACOS_PROFILE_APP` for the Videorc Camera extension),
plus **Xcode's Metal Toolchain** on the release Mac. Without it the build uses
`runtime_shaders`, a development build that `--release` refuses.

1. Release-profile binaries on the release Mac: load every `VIDEORC_BUNDLED_*`
   entry from `~/.videorc-release.env` into the same shell (the way the
   per-release sign script does, never printing values), then run
   `pnpm build:gpui:macos:release` (#2817). It builds `Videorc` (the GPUI app),
   `videorc-backend` (with the 7 bundled sign-ins compiled in via `option_env!`),
   `videorc-mcp`, the bundled LGPL FFmpeg (`pnpm ffmpeg:build:macos`),
   `libsrt.dylib` (`pnpm libsrt:build:macos`), and the Videorc Camera extension.
   It waits while Videorc is streaming live (`wait-until-not-live.mjs`); never
   bypass that wait unless the owner asks. The extension is embedded and signed
   from the same profile as Electron's. FFmpeg and libsrt compile for the app's
   floor (`LSMinimumSystemVersion` 12.0, `scripts/lib/macos-minos.mjs`) with a
   static OpenSSL built from source (`scripts/build-openssl-macos.sh`), not
   Homebrew's: a staged copy built for a newer macOS (every copy before plan
   262's fix said minos 26.0) is rebuilt once, which adds about ten minutes.
2. `pnpm package:gpui:macos -- --binaries target/release --out <dir> --version <V'>`
   builds `Videorc.app` **unsigned**. It fails if any Mach-O in the bundle needs
   a newer macOS than the bundle's `LSMinimumSystemVersion`
   (`pnpm check:macos-minos -- --app <Videorc.app>` runs the same check alone).
3. **Sign** (an agent may, owner 3 December 2026):
   `pnpm sign:gpui:macos:local -- --app <dir>/Videorc.app --identity "Developer ID Application: Uros Miric (C2PA37RB58)"`.
   Inside out, never `--deep`, hardened runtime everywhere, the app's entitlements
   on the main executable only and the five-key inherit plist on every helper.
4. **Notarise and staple, app and DMG:**
   `pnpm notarize:gpui:macos -- --app <dir>/Videorc.app --dmg --evidence <dir>/notary`.
   It refuses an app that is not signed by the team's Developer ID before anything
   goes to Apple, zips it, runs `notarytool submit --wait` (and `notarytool log`
   whatever the answer), staples and validates the **app**, then makes the DMG
   for the download page from the stapled app (`dmg:gpui:macos`), signs it with
   the identity that signed the app, notarises, staples and validates it, and
   requires Gatekeeper's `Notarized Developer ID` on both. Credentials: a
   notarytool keychain profile (`--keychain-profile`), else `APPLE_ID`,
   `APPLE_APP_SPECIFIC_PASSWORD` and `APPLE_TEAM_ID` from the environment or
   `~/.videorc-release.env`, stored through notarytool's stdin in a throwaway
   keychain file deleted afterwards, so the password is never on a command line
   and never printed. `--print-plan` sends nothing.
   An app that already carries a ticket is not sent again without `--force`.
5. Staple before the zip in step 8, or the zip carries an unstapled app:
   `notarize:gpui:macos` comes first.
6. Read it back, on the app and on the DMG, in the same shell with the
   `VIDEORC_BUNDLED_*` entries from `~/.videorc-release.env` loaded:
   `pnpm check:gpui-packaged-app -- --app <Videorc.app|.dmg> --version <V'> --release --notarized --bridge-version <V>`.
   It must pass with no problem: every code object signed by the Developer ID of
   team `C2PA37RB58`, the layout whole (including `videorc-mcp` and its
   `Contents/Resources/videorc-mcp` symlink, `ffmpeg`, `ffprobe`, and
   `libsrt.dylib`), all 7 bundled OAuth credentials compiled into
   `Contents/MacOS/videorc-backend` (presence and byte length only, stripped
   from child tools), entitlements exact, Gatekeeper accepting it as notarised,
   each staple valid, and `V'` above `V`. `--allow-unsigned` and an ad hoc
   signature fail `--release`.
7. Also on the signed build: `pnpm smoke:virtual-camera`, and the Screen Recording
   prompt appearing once with a single entry. Real-screen, camera and microphone
   gates need the owner's OK and a quiet Mac.
8. **The update zip and its feed file:**
   `pnpm feed:gpui -- --app <dir>/Videorc.app --out <feed dir>`, on the stapled
   app. It writes `Videorc-<V'>-mac-arm64.zip` (a `ditto` archive, as Electron's)
   and `latest-mac.yml` in electron-builder's shape, refuses a version that is not
   a plain `x.y.z` and never overwrites a file without `--force`. electron-updater
   downloads the zip and checks its SHA-512 and size against the feed file. The
   shape the GPUI updater reads is pinned by `crates/videorc-updater/src/feed.rs`
   (`MACOS_FEED`, `reads_what_the_rehearsal_feed_writes` and a golden of this
   generator's output in `protocol-fixtures/gpui-update-feed/`). The updater reads
   the file named by `path` (the zip); a DMG listed in `files` is never downloaded.

## Publishing (OWNER ONLY, every step)

- **Archive and verify private debug symbols first (Plan 280, before any cleanup or public upload).**
  `package:gpui:macos` splits `.dSYM` bundles into `<dir>/symbols/` and writes
  `<dir>/Videorc-<V'>-mac-arm64-symbols.tar.gz` plus `<dir>/symbols-manifest.json`
  (stamped with the build's `sourceCommit`) outside `Videorc.app`. Before
  cleaning `<dir>` or publishing the feed, store them permanently in private
  release storage (never under `releases/`, `updates/`, or `changelog/`) and
  verify the final signed/stapled binaries match. From `0.39.12` onward,
  `release:upload:gpui:macos`, `release:upload:gpui:windows`, and
  `release:publish:gpui:linux-download` enforce this check before their first
  write on both `--fake-target` and `--upload` (dry runs report symbol readiness
  without writing), and refuse to publish if stored symbols are missing or IDs
  differ. For macOS betas after `-beta.1`, pass `--release-id <V'>-beta.<N>` to
  `release:upload:gpui:macos`:
  ```sh
  pnpm release:symbols:upload -- --platform macos \
    --file <dir>/Videorc-<V'>-mac-arm64-symbols.tar.gz \
    --manifest <dir>/symbols-manifest.json \
    --release-id <V'>-beta.<N> --source-commit <sha> \
    --upload --confirm-release-id <V'>-beta.<N>
  pnpm release:symbols:verify -- --platform macos \
    --app <dir>/Videorc.app \
    --release-id <V'>-beta.<N> --source-commit <sha>
  ```
  - **Windows:** `gpui-build` secret-scans the PDBs, encrypts the zip with
    `config/release-windows-symbols-public.pem` (fresh random AES-256-GCM key
    wrapped with RSA-OAEP), deletes the plain zip, and uploads only
    `Videorc-<V>-win-x64-symbols.zip.enc` and `symbols-manifest.json` as a
    **1-day** handoff artifact (`gpui-windows-symbols-*`). `gpui-sign` records
    the signed PE CodeView `RSDS` IDs in `release.json` (`binaryIds`), so the
    release Mac never needs to unpack the NSIS installer. **Within 1 day of the
    build and BEFORE publishing the installer**, download both
    `gpui-windows-signed-*` and `gpui-windows-symbols-*` on the release Mac,
    point `VIDEORC_SYMBOLS_PRIVATE_KEY_FILE` at the release Mac private key
    (`~/.videorc-signing/windows-symbols-private.pem`; never in GitHub, the
    repo, logs, or CLI args), decrypt/verify/archive the symbols in one
    command, and verify against `release.json` (also enforced automatically by
    `release:upload:gpui:windows` for `0.39.12+`):
    ```sh
    VIDEORC_SYMBOLS_PRIVATE_KEY_FILE="$HOME/.videorc-signing/windows-symbols-private.pem" \
      pnpm release:symbols:decrypt-upload -- --platform windows \
        --encrypted <symbols-dir>/Videorc-<V>-win-x64-symbols.zip.enc \
        --manifest <symbols-dir>/symbols-manifest.json \
        --release-id <V>-beta.<N> --source-commit <sha> \
        --upload --confirm-release-id <V>-beta.<N>
    pnpm release:symbols:verify -- --platform windows \
      --release-manifest <signed-dir>/release.json \
      --release-id <V>-beta.<N> --source-commit <sha>
    ```
    - **Private key policy (no backup):** `~/.videorc-signing/windows-symbols-private.pem`
      exists **only on the release Mac** (no backup). Already-archived symbols in
      private storage (`symbols/windows/...`) are stored decrypted and remain
      usable. If the release Mac or the key file is lost, symbols of earlier
      Windows builds that were **not decrypted and uploaded yet** cannot be
      decrypted; those builds need a new key pair and a rebuild, and all next
      builds use the new pair.
    - **Replacing the Windows symbols key pair:**
      1. First archive (decrypt and upload) all pending Windows builds whose
         symbols are still needed. On the release Mac, confirm no private key
         exists (move or delete an old one explicitly only after archiving
         pending builds; `openssl genpkey -out` overwrites silently), then
         generate a new 4096-bit RSA pair and export only the public half:
         ```sh
         mkdir -p ~/.videorc-signing && chmod 700 ~/.videorc-signing
         test ! -e ~/.videorc-signing/windows-symbols-private.pem || { echo "Key exists; archive pending builds first" >&2; exit 1; }
         (umask 077 && openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:4096 \
           -out ~/.videorc-signing/windows-symbols-private.pem)
         openssl pkey -in ~/.videorc-signing/windows-symbols-private.pem \
           -pubout -out /tmp/release-windows-symbols-public.pem
         ```
      2. Copy `/tmp/release-windows-symbols-public.pem` to
         `config/release-windows-symbols-public.pem` in the repo (never copy or
         commit the private key), validate it, and confirm the repo public key
         and the release Mac private key's public half produce the exact same
         SPKI DER SHA-256 hash:
         ```sh
         node scripts/encrypt-gpui-symbols.mjs --check-key \
           --public-key config/release-windows-symbols-public.pem
         openssl pkey -pubin -in config/release-windows-symbols-public.pem \
           -outform DER | shasum -a 256
         # On the release Mac (prints only the hash):
         openssl pkey -in ~/.videorc-signing/windows-symbols-private.pem \
           -pubout -outform DER | shasum -a 256
         ```
      3. Commit and merge `config/release-windows-symbols-public.pem` before
         starting the next Windows build. Any rebuild of an unarchived Windows
         release must use a `source_commit` that contains the new public key
         (building an older commit would encrypt to the lost key again without
         error).
  - **Linux:** `package:gpui:linux --appimage` extracts the finished AppImage on
    Ubuntu 24.04, verifies every binary's ELF GNU Build ID against the split
    `.debug` files, and records the AppImage's `artifactSha256` in
    `symbols-manifest.json`; `release-linux-alpha.yml` (`app=gpui`) stores both
    under `candidates/linux-alpha/<releaseId>/<sourceCommit>/gpui/symbols/`
    (never copied to public `releases/linux-*`). On the release Mac,
    `release:publish:gpui:linux-download` (and `release:symbols:verify`) checks
    stored symbols by AppImage SHA-256 without executing the AppImage or needing
    `readelf`:
    ```sh
    pnpm release:symbols:verify -- --platform linux \
      --app <work-dir>/Videorc-<V>-linux-x64.AppImage \
      --release-id <V>-beta.<N> --source-commit <sha>
    ```
  - **Symbolicating crash records:** match the record's `buildId` (`LC_UUID` on
    macOS, ELF GNU Build ID on Linux) to `symbols-manifest.json` in private
    storage, then feed the recorded `[<module>+0x<offset>]` (already adjusted to
    `frame.ip() - 1` minus load base) directly to the platform tool. On macOS,
    after `strip -x`, the inline symbol names printed by `backtrace` in the raw
    crash log can name the nearest remaining exported symbol rather than the
    stripped local function; always trust the offset and resolve it with `atos`:
    ```sh
    # macOS (dSYM matching buildId / LC_UUID)
    atos -o symbols/Videorc.dSYM/Contents/Resources/DWARF/Videorc -offset 0x<offset>
    # Linux (.debug matching buildId / GNU Build ID)
    addr2line -f -C -i -e symbols/Videorc.debug 0x<offset>
    ```

- Credentials are the macOS release ones of this skill: `VIDEORC_RELEASE_UPLOAD_*`
  for every configured origin, host-only endpoints, mirrors first and the primary
  last, the same `release:sync:origins` replay for a blocked mirror.
- Upload the zip and `latest-mac.yml` to **`updates/gpui/macos/`** on every origin.
  Never under `updates/macos/`: that is Electron's feed, and a GPUI file there
  would be offered to every installed Electron build. Immutable release bytes are
  never overwritten.
- `pnpm release:upload:gpui:macos -- --dir <feed dir>` is the uploader (owner
  approval Q210, 7 December 2026). `<feed dir>` is what `feed:gpui` wrote. It
  checks the feed against the zip (SHA-512, size, the zipped app's version) and
  that the zipped app is stapled and notarised, then by default only prints the
  plan and the configured origins: a dry run anyone may run. The owner publishes
  with `--upload --confirm-version <V'>`: the zip once and immutable, then
  `latest-mac.yml` as a conditional pointer, origin by origin, mirrors first and
  the primary last, every object read back. It refuses any key outside
  `updates/gpui/macos/`. `release:upload:macos` is Electron's and must not be
  pointed at the GPUI files. `--fake-target <dir>` publishes into a local folder
  through the same code (rehearsals, loopback feeds), and `--verify` reads every
  object back without writing.
- The feed is live, so an upload is public as soon as the primary's
  `latest-mac.yml` is written ([The order](#the-order-the-gpui-feed-is-live),
  step 5). The dry run and `--fake-target` are how a candidate is checked before
  that; `pnpm release:upload:gpui:macos -- --dir <feed dir> --verify` reads every
  object back on each origin without going through videorc.com (the way to check
  them while the feed is turned off for a rollback).
- **The download and the changelog** (plan 262 B8) are a second, separate
  command, so the feed uploader keeps refusing everything outside
  `updates/gpui/macos/`:
  ```sh
  pnpm release:publish:gpui:macos -- --record <feed dir>/gpui-release.json \
    --dmg <Videorc-<V'>-mac-arm64.dmg> --release-id <V'>-beta.<N>
  ```
  It binds the DMG to the record `release:record:gpui:macos` wrote (name, size,
  SHA-256), requires it stapled and notarised (on the release Mac), and needs a
  `changelog/<V'>-beta.<N>.md` entry whose `platforms` list `macos`. It writes:
  `releases/macos/<releaseId>/<dmg>`, `<dmg>.sha256` and `release.json` once and
  immutable; the GPUI download manifest at its own stable key
  **`releases/macos/gpui/latest/release.json`** (Electron's
  `releases/macos/latest/release.json` is refused: it stays the previous Electron
  download, and a held Electron Mac release keeps moving it); then
  `changelog/changelog.json`. The changelog is merged additively with the
  Electron uploader's code: it reads every reachable origin's copy first, keeps
  every published entry on any of them (origins that disagree stop the run:
  `release:sync:origins` first), adds only this release's entry and logs
  `withholding <releaseId>` for another platform's unpublished entry. Every
  other key, `updates/*` included, is refused before a request is made.
  `--dry-run` (the default) prints every key and body and reads no origin
  (`--remote-changelog <file>` merges into a saved copy instead of an empty
  document); `--fake-target <dir>` and `--verify` work as above; the owner
  publishes with `--upload --confirm-release-id <V'>-beta.<N>`, origin by
  origin, mirrors first and the primary last, every object read back. A re-run
  reuses the immutable objects and leaves an unchanged changelog alone.
- The Mac download page serves the GPUI DMG only once videorc-web reads
  `releases/macos/gpui/latest/release.json`: `VIDEORC_DOWNLOAD_APP=gpui` and
  `VIDEORC_DOWNLOAD_MANIFEST_OBJECT_KEY` set together (B4, videorc-web #218),
  applied with `pnpm release:web:redeploy` ([The order](#the-order-the-gpui-feed-is-live),
  step 7). Going back is in [Rollback](#rollback).
- **Linux:** `pnpm release:publish:gpui:linux-changelog -- --release-id <V'>-alpha.1`
  publishes only the `changelog/changelog.json` entry (it must list `linux`), with
  the same modes. That entry is what Electron's Linux notice and the GPUI
  AppImage's notice read. The AppImage and its `release.json` are
  `pnpm release:publish:gpui:linux-download` ([The Linux switch](#the-linux-switch),
  step 3).
- The web side is fixed: prefixes `updates/gpui/macos` and `updates/gpui/windows`,
  presigned 302 with `Cache-Control: public, max-age=60`, a mirror route to the
  second origin (videorc-web's `docs/downloads.md`, "The GPUI app's feed").

## Switching on and verifying (OWNER ONLY)

1. The feed switch is already on (web #211, 2026-12-13). It only needs turning on
   again after a rollback: set `VIDEORC_GPUI_UPDATE_FEED=1` in Vercel production,
   then `pnpm release:web:redeploy` and `pnpm release:web:check` (an env change
   takes effect only in a new deployment). Bridges and GPUI installs pick it up
   on their next background check, with no relaunch (B7).
2. Follow every redirect to the final storage response (a `302` alone is not
   proof), primary and mirror:
   ```sh
   curl -sL https://www.videorc.com/api/updates/gpui/latest-mac.yml | head
   curl -sL https://www.videorc.com/api/updates/mirror/gpui/latest-mac.yml | head
   curl -s -o /dev/null -w '%{http_code}\n' -L \
     https://www.videorc.com/api/updates/gpui/Videorc-<V'>-mac-arm64.zip
   ```
   `version:` is `V'`. Then the same for `https://www.videorc.com/api/updates/latest-mac.yml`:
   it must still say Electron's `V`. Electron's feed is never edited by this release.
3. On a clean macOS account: an installed bridge build checks, downloads `V'`, and
   after a quit the app is the GPUI app, signed in with its settings and grants.
4. After step 7 of the order: the signed-in Mac download serves the GPUI DMG with
   its SHA-256, and `/api/downloads/macos/previous` serves Electron's last DMG.
5. Update `docs/releases/<V'>.md` with the evidence and the rollback status
   (the release record knows only Electron today: a hand-written entry).

## The Linux switch

Linux has no bridge and no updater. The Electron AppImage (public Alpha
`0.37.1-alpha.1`) and the GPUI AppImage both read the public changelog and say a
newer version is out for the newest entry whose `platforms` list `linux`
(`apps/desktop/src/main/linux-update-notice.ts`), linking to the download page. So
the switch is the download plus that entry, in this order: the download first,
the entry last, so the notice never sends a streamer to the old app. Linux stays
an owner-waived Alpha (runbook, "Linux Alpha Is A Separate, Owner-Waived Public
Track"); physical acceptance is plan 257's Beta. Plan 262's Linux gates (C6 on
this AppImage, C7's three nightly runs, C8's unmigrated-profile crossover) come
first.

1. **The candidate. OWNER ONLY.** The dispatch runs unattended in the
   `linux-alpha-release` environment and uploads immutable candidate objects to
   real storage, so an agent dispatches it only when the owner has started this
   release or says so. From protected `main` at the `0.39.1` commit:

   ```sh
   gh workflow run release-linux-alpha.yml --ref main \
     -f release_id=0.39.1-alpha.1 -f app=gpui
   ```

   `app` is required and has no default. The GPUI run builds the AppImage with
   the 7 `VIDEORC_BUNDLED_*` sign-ins compiled in, checks it with
   `release:validate:linux -- --app gpui` and
   `check:gpui-packaged-app --release`, and stores it privately under its own
   prefix, `candidates/linux-alpha/0.39.1-alpha.1/<sourceCommit>/gpui/`, with
   the identity `linux:gpui:0.39.1-alpha.1:<sourceCommit>:sha256:<appImageSha256>`
   (`scripts/lib/linux-release-candidate.mjs`), so it never collides with an
   Electron candidate at the same release and commit. Record the run URL, the
   AppImage SHA-256 and size, and the prefix. The candidate is private: never
   call it shipped.

2. **The waiver record. OWNER decides.** A docs-record PR adds
   `docs/acceptance/linux-alpha/0.39.1-alpha.1.json` in the shape of
   `0.37.1-alpha.1.json` (`kind: videorc-linux-alpha-owner-waiver`,
   `status: OWNER_WAIVED`, `physicalAcceptance.performed: false`), plus
   `"app": "gpui"` and the `linux:gpui:` identity above. Without `"app": "gpui"`
   the identity check in `scripts/lib/linux-acceptance-record.mjs` fails. Use
   the commit-pinned URL of that record from here on.
3. **The public download objects. OWNER ONLY.** videorc-web's Linux key check
   refuses the six-part GPUI candidate key, so the AppImage is copied to the key
   the candidate's own `release.json` already names. With step 2 merged and
   `git fetch origin main` done:

   ```sh
   pnpm release:publish:gpui:linux-download -- --release-id 0.39.1-alpha.1
   ```

   That is a dry run that writes nothing. It reads the waiver record from
   `origin/main` (the newest commit that touched it, or `--record-commit <sha>`;
   a pinned commit is refused when the record on `origin/main` was removed or
   changed since). Only the owner's waiver is accepted: this is the Alpha track,
   and a physical PASS record (`videorc-linux-beta-acceptance`) is refused on an
   Alpha. It takes the source commit from the record, reads the candidate's
   `release.json` from every reachable origin (every origin that has it must hold
   the same text) and checks the `.sha256` on each of those origins, downloads the
   AppImage to `apps/desktop/release/linux-public/<releaseId>/` and checks its
   size and SHA-256, checks the record against that exact candidate
   (`scripts/lib/linux-acceptance-record.mjs`, with `artifact.sizeBytes` required),
   and inspects every public key on every reachable origin. It refuses when any
   key already holds other bytes, and names any origin it could not reach. Then
   the same command with `--upload --confirm-release-id 0.39.1-alpha.1` writes,
   origin by origin (mirrors first, the primary last), create-only, in this
   order: `releases/linux-alpha/0.39.1-alpha.1/Videorc-0.39.1-linux-x64.AppImage`,
   its `.sha256`, and last `release.json`: the candidate's, with `stage: release`,
   `acceptanceStatus: waived` and the commit-pinned record URL. Every object is
   read back after its PUT, and `release.json` must read back as exactly the text
   sent. Objects that already match are reused, so a run that stopped half way is
   repeated as is. `--verify` reads everything back later without writing; it
   fails when an origin is unreachable unless `VIDEORC_RELEASE_ALLOW_MIRROR_ONLY=1`,
   and then says which origins it did not verify. `--json` prints only the public
   `release.json` on stdout once every check has passed (status lines go to
   stderr). An empty flag value is an error, never a default. Rehearse with
   `--fake-target <dir>` (a local folder that holds a copy of the candidate).

   For `0.39.1-alpha.1` this step was a hand copy (W280 made it this command);
   the command rebuilds that `release.json` byte for byte.

4. **The download. OWNER ONLY.** With videorc-web #218 (B4) deployed, set
   together in Vercel production:
   - `VIDEORC_LINUX_DOWNLOAD_APP=gpui`;
   - `VIDEORC_LINUX_DOWNLOAD_MANIFEST_OBJECT_KEY=releases/linux-alpha/0.39.1-alpha.1/release.json`;
   - `VIDEORC_LINUX_DOWNLOAD_PREVIOUS_MANIFEST_OBJECT_KEY=releases/linux-alpha/0.37.1-alpha.1/release.json`,
     the last Electron AppImage (owner Q5). Linux has no stable pointer, so this
     key must be explicit; the account card then shows "previous version" with
     the note that scenes with HTML banners need it until the new app draws
     them.

   Then `pnpm release:web:redeploy` and `pnpm release:web:check`. Verify the
   signed-in Linux download returns the GPUI AppImage with the recorded SHA-256,
   and `/api/downloads/linux/previous` returns `Videorc-0.37.1-linux-x64.AppImage`
   (SHA-256 `9911db6d…1801`). Settings and routes: videorc-web
   [`docs/downloads.md`](https://github.com/TheOrcDev/videorc-web/blob/main/docs/downloads.md),
   "The app each platform serves (plan 262 B4)".

5. **The changelog entry. OWNER ONLY.**
   `pnpm release:publish:gpui:linux-changelog -- --release-id 0.39.1-alpha.1`
   (a dry run), then the same with
   `--upload --confirm-release-id 0.39.1-alpha.1`. Verify
   `https://www.videorc.com/api/changelog?since=0.37.1-alpha.0` lists
   `0.39.1-alpha.1` with `linux`: from then on Electron's About says 0.39.1 is
   available.
6. **Record and announce. OWNER ONLY.** Record it in `docs/releases/0.39.1.md`
   as "owner-waived", never PASS, then send the Linux announcement (`SKILL.md`,
   section 6).

## Linux Beta (from 0.39.2)

Owner decision 2026-12-16: "lets move linux to beta instead of alpha", "it's
pretty stable". From `0.39.2` on Linux is a **Beta**, still on the owner's
waiver (no physical acceptance pass; plan 257 D11 overridden). What changes:

- Release id `<V>-beta.N`, and the candidate is **built** as that id:
  `-f release_id=<V>-beta.1 -f app=gpui`. A packaged Linux build shows
  `Beta` in Settings > About (`release_track_label`,
  `crates/videorc-app-core/src/settings_page/about.rs`), so never publish
  `-alpha.N` bytes as a Beta.
- The public objects go under `releases/linux-beta/<id>/` (videorc-web's Beta
  key check), `release.json` says `channel: beta`, `stage: public`,
  `knownIssuesUrl` `https://www.videorc.com/linux-beta` and the Beta's
  minimum-OS words. The private candidate stays under `candidates/linux-alpha/`
  (the CI credentials' prefix) and the workflow keeps its name,
  `release-linux-alpha.yml`.
- The record is `docs/acceptance/linux-beta/<id>.json`, kind
  `videorc-linux-beta-owner-waiver`, basis `owner-declared-stable`, with a
  plain `statement` that no physical pass ran
  (`scripts/lib/linux-acceptance-record.mjs`).
- The changelog entry can be the macOS entry of the same version with `linux`
  added to `platforms`, text unchanged (`changelog/0.39.2-beta.1.md`). Each
  publish lists only the platforms that are out (`prepareGpuiChangelog`), so
  the macOS publish never announces Linux early.

  0.39.2, step by step. macOS 0.39.2 shipped from
  `b7c93846178a91a617c33dd6bf013b44af2bb9a0`; Linux 0.39.2 is built from the
  `main` that has the Linux Beta change (record both source commits in
  `docs/releases/0.39.2.md`). The `0.39.2-alpha.1` candidate (run 49835055785)
  is not published.

1. **The candidate.** From current protected `main`:

   ```sh
   gh workflow run release-linux-alpha.yml --ref main \
     -f release_id=0.39.2-beta.1 -f app=gpui
   ```

   It stores `candidates/linux-alpha/0.39.2-beta.1/<sourceCommit>/gpui/`.
   Take the AppImage SHA-256, size, `releasedAt` and source commit from its
   `release.json` (the run log prints the identity).

2. **The record, by a reviewed PR.** `docs/acceptance/linux-beta/0.39.2-beta.1.json`
   (it replaces the `linux-alpha/0.39.2-alpha.1.json` draft):

   ```json
   {
     "schemaVersion": 1,
     "kind": "videorc-linux-beta-owner-waiver",
     "status": "OWNER_WAIVED",
     "app": "gpui",
     "releaseId": "0.39.2-beta.1",
     "sourceCommit": "<sourceCommit>",
     "candidateIdentity": "linux:gpui:0.39.2-beta.1:<sourceCommit>:sha256:<appImageSha256>",
     "candidateStoragePrefix": "candidates/linux-alpha/0.39.2-beta.1/<sourceCommit>/gpui",
     "artifact": {
       "filename": "Videorc-0.39.2-linux-x64.AppImage",
       "sha256": "<appImageSha256>",
       "sizeBytes": <sizeBytes>
     },
     "decidedAt": "<UTC ISO time with milliseconds, not before the candidate's releasedAt>",
     "decidedBy": "release-owner",
     "basis": "owner-declared-stable",
     "statement": "Linux 0.39.2 is a Beta on the release owner's waiver. No physical acceptance pass ran on the Tier 1 boxes. The owner judged the Linux app stable from Alpha use.",
     "physicalAcceptance": { "performed": false }
   }
   ```

   `pnpm test:scripts` validates it (`loadValidatedLinuxBetaAcceptanceHistory`).

3. **The download. OWNER ONLY.** `pnpm release:publish:gpui:linux-download --
--release-id 0.39.2-beta.1` (dry run), then the same with `--upload
--confirm-release-id 0.39.2-beta.1`, then `--verify`. It writes
   `releases/linux-beta/0.39.2-beta.1/` only.
4. **The web. OWNER ONLY.** With the videorc-web Linux Beta change on
   production: `VIDEORC_LINUX_DOWNLOAD_CHANNEL=beta`,
   `VIDEORC_LINUX_BETA_STATE=public`, `VIDEORC_LINUX_DOWNLOAD_APP=gpui`,
   `VIDEORC_LINUX_DOWNLOAD_MANIFEST_OBJECT_KEY=releases/linux-beta/0.39.2-beta.1/release.json`;
   keep `VIDEORC_LINUX_DOWNLOAD_PREVIOUS_MANIFEST_OBJECT_KEY=releases/linux-alpha/0.37.1-alpha.1/release.json`
   and `VIDEORC_LINUX_ALPHA_STATE`. Apply with `pnpm release:web:redeploy`;
   check the signed-in Linux download (the recorded SHA-256), `/linux-beta`,
   `/linux-alpha` (redirects to `/linux-beta`) and `/api/downloads/linux/previous`.
5. **The changelog, last.** `pnpm release:publish:gpui:linux-changelog --
--release-id 0.39.2-beta.1`, then `--upload --confirm-release-id
0.39.2-beta.1`. `https://www.videorc.com/api/changelog?since=0.39.1-alpha.0`
   then lists `0.39.2-beta.1` with `macos` and `linux`: the 0.39.1 AppImage's
   About says 0.39.2-beta.1 is out.
6. **Record and announce. OWNER ONLY.** `docs/releases/0.39.2.md` says Linux
   Beta, owner-waived, never PASS, with both source commits. `pnpm
release:notify:discord 0.39.2-beta.1 --platform linux --dry-run`, then
   without `--dry-run`.

## Windows (gaps B1)

The GPUI Windows lane, built the way the Mac lane is: the signing job makes the
candidate, and the feed and the download are two separate owner commands run
from the downloaded artifact. Since 2026-12-19 the GPUI Windows Beta is the
public Windows download (videorc-web `VIDEORC_WINDOWS_DOWNLOAD_APP=gpui`,
`VIDEORC_WINDOWS_BETA_STATE=public`). The lane never touches Electron's Windows
Alpha (`release-windows-alpha.yml`, `promote-windows-alpha.yml`,
`updates/windows/`, `releases/windows/latest/` and `releases/windows/pilot/`):
installed Electron Alpha copies stay on their own feed (`0.37.1`) until a
Windows bridge is released, and the Beta installer installs over them.

The first GPUI Windows Beta is `0.39.7-beta.1`: `apps/desktop/package.json` at
`0.39.7` and `changelog/0.39.7-beta.1.md` (`platforms: [windows]`) come in
#3213. The owner published it on 2026-12-19 (`docs/releases/0.39.7.md`).

- **The release id is `<V>-beta.<N>`.** `sign-windows-alpha.yml` with
  `app: gpui` refuses anything else before it builds (Electron keeps `-alpha.1`).
  The version shares `apps/desktop/package.json` with every other release, so it
  takes the next number.
- **The candidate. An agent may run it** (standing owner approval). The dispatch
  signs in the protected `windows-alpha-release` environment. An agent may
  dispatch `sign-windows-alpha.yml -f app=gpui` and approve that environment's
  deployment for its own run. Never weaken, bypass or remove the environment's
  required reviewers or its protected-main rule. The approval covers this
  candidate only: the feed upload and the download publish below stay
  **OWNER ONLY**, and so does any `app=electron` dispatch.

  ```sh
  gh workflow run sign-windows-alpha.yml --ref main -f app=gpui \
    -f release_id=<V>-beta.<N> -f source_commit=<sha> -f request_id=... -f correlation=...
  ```

  After signing and the updater's own signature check, the job writes beside the
  installer, from the signed bytes: `latest.yml` (the same generator as
  `feed:gpui`), `release.json` (Electron's Windows shape with `app: gpui`,
  `channel: beta`, the `releases/windows/<V>-beta.<N>/` key and the publisher)
  and `Videorc-<V>-win-x64.exe.sha256`
  (`scripts/write-gpui-windows-candidate.mjs`), then checks the whole folder
  (`release:validate:gpui:windows`, with Authenticode re-read). The workflow
  artifact `gpui-windows-signed-<run>-<attempt>` holds those files plus
  `gpui-signed-installer.json` and `gpui-unsigned-staging.json`, for 14 days.
  Nothing goes to release storage.

  `release.json`'s `knownIssuesUrl` is `https://www.videorc.com/windows-alpha`
  (`GPUI_WINDOWS_KNOWN_ISSUES_URL` in `scripts/lib/gpui-windows-release.mjs`),
  even for a Beta. The candidate only names the page. What the page shows is
  the website's call (videorc-web), not this repo's.

- **Check it anywhere:** `gh run download <run> -n gpui-windows-signed-<run>-<attempt> -D <dir>`,
  then `pnpm release:validate:gpui:windows -- --dir <dir> --release-id <V>-beta.<N> --source-commit <sha>`.
  It requires `release.json` byte for byte as its own fields make it, the
  installer's size and SHA-256, the `.sha256` text, `latest.yml`'s SHA-512, size,
  version and date against the installer, the signing record (Valid, the
  publisher's CN, the updater check passed, the same bytes, version and commit)
  and the staging manifest. On Windows it re-reads Authenticode too; elsewhere it
  says so and relies on the signing record, which is bound to the bytes by
  SHA-256.
- **The feed. OWNER ONLY.** `pnpm release:upload:gpui:windows -- --dir <dir> --release-id <V>-beta.<N>`
  is a dry run that prints the two keys and the addresses the app reads:

  ```
  PUT once (immutable)  updates/gpui/windows/Videorc-<V>-win-x64.exe
  PUT pointer (if-match) updates/gpui/windows/latest.yml
  the GPUI app reads https://www.videorc.com/api/updates/gpui/latest.yml
    (mirror https://www.videorc.com/api/updates/mirror/gpui/latest.yml)
  ```

  The dry run lists the storage origins only from the shell's environment. Load
  the `VIDEORC_RELEASE_UPLOAD_*` and `VIDEORC_DOWNLOAD_STORAGE_PRIMARY` entries
  from `~/.videorc-release.env` into the same shell first, never printing a
  value. Without them it prints `origins: none configured here (...)`, which
  says nothing about the real origins.

  The owner publishes with `--upload --confirm-version <V>`; `--fake-target`
  and `--verify` work as for macOS. Keys outside `updates/gpui/windows/` are
  refused before any request. The GPUI feed is live (`VIDEORC_GPUI_UPDATE_FEED`),
  and the web route already maps `latest.yml` to `updates/gpui/windows/`, so the
  primary's `latest.yml` write is what every GPUI Windows install sees.

- **The download and changelog. OWNER ONLY.**
  `pnpm release:publish:gpui:windows -- --candidate <dir> --release-id <V>-beta.<N>`
  (a dry run), then `--upload --confirm-release-id <V>-beta.<N>`. It writes
  `releases/windows/<V>-beta.<N>/` (the installer, its `.sha256` and the
  candidate's own `release.json` bytes, immutable), then the GPUI pointer
  `releases/windows/gpui/latest/release.json`, then the changelog entry, which
  must list `windows`. `releases/windows/latest/release.json` and
  `releases/windows/pilot/release.json` are refused by name.
  **Known gap:** unlike the Linux download, this command reads no acceptance or
  waiver record. Nothing in it ties a public Windows download to a physical
  PASS or an owner waiver, so it will publish a candidate that has neither.
- **The record, by a reviewed PR.** `docs/acceptance/windows-beta/<V>-beta.<N>.json`,
  kind `videorc-windows-beta-owner-waiver`
  (`scripts/lib/windows-beta-acceptance-record.mjs`; `pnpm test:scripts`
  validates every committed one): `app: gpui`, the identity
  `windows:gpui:<releaseId>:<sourceCommit>:sha256:<installerSha256>`, the sign
  run URL, the installer's name, SHA-256, size and publisher, basis
  `virtual-machine-acceptance` with the VM run's result and link, the one
  fixed `statement` (`WINDOWS_BETA_OWNER_WAIVER_STATEMENT`, no free text: the
  other fields carry the details), and `physicalAcceptance.performed: false`.
  `0.39.7-beta.1.json` is the first. Electron's `windows-alpha/` records are a
  different kind and are refused here.
- **The web. OWNER ONLY.** videorc-web #228 is deployed, and production
  already has `VIDEORC_WINDOWS_DOWNLOAD_APP=gpui`,
  `VIDEORC_WINDOWS_BETA_STATE=public` and
  `VIDEORC_WINDOWS_DOWNLOAD_MANIFEST_OBJECT_KEY=releases/windows/gpui/latest/release.json`
  (set for 0.39.7; all three were unset before). A later Windows Beta moves the
  stable GPUI pointer through `release:publish:gpui:windows` and needs no
  Vercel change. Only a switch or a rollback changes these settings: write
  down what they were first, then `pnpm release:web:redeploy` and
  `pnpm release:web:check`. Windows `-beta.N` changelog entries are listed
  only while the Beta state is `public`.
- **Record and announce. OWNER ONLY.** `docs/releases/<V>.md` says Windows
  Beta and owner-waived, never PASS. Then
  `pnpm release:notify:discord <V>-beta.<N> --platform windows --dry-run`,
  then the same without `--dry-run`. A Windows Beta entry says "for Windows"
  and links `/download/windows`. `docs/releases/0.39.7.md` is the first run.
- **Publish order: the feed first, then the download and changelog.** Upload
  the feed (`release:upload:gpui:windows`) and check it before running
  `release:publish:gpui:windows`, so the download pointer and the changelog
  never name a release the feed does not serve. **A new beta number needs a new
  version.** The feed's installer key is named by the version only
  (`updates/gpui/windows/Videorc-<V>-win-x64.exe`, immutable), while the
  download folder is named by the release id. So a re-signed `<V>-beta.2` of a
  version already on the feed is refused at the feed upload as an immutable
  collision; had the download been published first, its pointer and the
  changelog would name `beta.2` while the feed kept `beta.1`'s bytes. A fix is a
  new version (`apps/desktop/package.json`) and `<V'>-beta.1`, never a second
  beta of the same version. The macOS lane has the same shape (the zip is keyed
  by version, the DMG folder by release id).
- **The bridge build (gaps B2, #3178).** `pnpm package:desktop:windows:unsigned`
  runs `scripts/package-desktop-windows-unsigned.mjs`. At or above
  `WINDOWS_BRIDGE_FLOOR_VERSION` (`scripts/lib/gpui-bridge-version.mjs`) it
  builds `package:windows:unsigned:bridge`
  (`apps/desktop/electron-builder.windows-bridge.cjs`, the unsigned config plus
  the bridge marker file in `resources\`, named by `BRIDGE_MARKER_FILE` in
  `apps/desktop/src/main/updater-bridge.ts`); below it, the ordinary package.
  `--dry-run` prints the choice. At or above the floor, the GPUI feed's
  `latest.yml` must be strictly below the bridge version. Only storage answering
  `NoSuchKey` for the key ending in `/updates/gpui/windows/latest.yml` counts as
  a dark feed; any other answer fails closed. The release validator's
  `bridge-marker` check requires the marker at or above the floor and refuses it
  below. The GPUI installer deletes the marker.
  **The floor is `null` on main.** So no Windows release is a bridge, the
  validator refuses a marked build, and no Windows release step reads the GPUI
  feed. Setting the floor is the owner's switch decision (plan 262 D18), made
  through a reviewed PR.
- **The crossover proof (gaps B3, #3178).** `pnpm crossover:proof` on Windows
  runs `scripts/crossover-proof-windows.mjs`: it installs or takes an Electron
  build, seeds its data, lets it update into the GPUI installer (or runs that
  installer by hand), then reads everything back with the GPUI backend and
  checks Settings > Apps, the Start menu, `videorc://`, the install folder and
  leftover processes. `pnpm crossover:proof -- --windows-steps` prints what a
  run needs, on any OS. A qualifying run needs a signed Electron Windows build
  with the bridge code, which only the owner's Windows release workflow makes.
  No public Windows Electron Alpha has that code yet (the newest,
  `0.38.0-alpha.1`, predates #2612).
- **The update way back (WC-4.3, B7, #3179).** The GPUI app installs an update
  at quit without writing over the installed version: it stages the new files,
  swaps them in, and puts every item back if a step fails.
  [`docs/gpui/windows-updater.md`](../../../docs/gpui/windows-updater.md) is how
  it works, its tests, and `pnpm smoke:gpui-updater:windows` on a disposable
  Windows 11 machine.
- **Not done yet (each needs the owner):** `release.json` names
  `/windows-alpha` as the known-issues page; videorc-web shows a card there
  that sends Beta users to `/windows-beta`. No Windows bridge is
  released: the bridge build exists, but with no floor set no Electron Alpha
  install is handed over to the GPUI feed. `release:publish:gpui:windows`
  checks no acceptance or waiver record (above). Physical acceptance on a
  Windows PC (install, first launch, an update from the feed) has not run on a
  signed GPUI candidate.

## Rollback

Owner answer Q4: the feed off plus the previous Electron download. A reverse
bridge (plan 262 E4) only if C3 finds trouble. Every step here is **OWNER ONLY**.

- **After step 2, before step 5 of the order:** nothing has moved. Bridges on
  `0.39.0` sit on Electron. Remove or fix the unpublished GPUI files. A broken
  bridge rolls forward with a higher Electron version, which moves `V'` up too
  (`V'` must stay above it): renumber the pair with the owner first.
- **After step 5 (macOS), in this order:**
  1. **Feed off.** In Vercel production set `VIDEORC_GPUI_UPDATE_FEED=0` (or
     remove it), then `pnpm release:web:redeploy` and `pnpm release:web:check`.
     The switch is videorc-web `lib/updates-route.ts`: `isGpuiUpdateFeedOn`
     (`:187-193`) accepts only `1`, `true`, `yes` or `on`, and
     `handleGpuiUpdateFeed` returns
     `jsonError("not_found", "Unknown update feed file.", 404)` before storage is
     read when it is off (`:204-206`). Both routes call it:
     `app/api/updates/gpui/[...path]/route.ts:15` and
     `app/api/updates/mirror/gpui/[...path]/route.ts:16-19`.
  2. **Check the 404 on the route itself** (no `-L`: an off feed has no redirect;
     a `302` means it is still on). Allow a minute for the 60-second cache of
     earlier redirects (`lib/updates-route.ts:481`, `:526`):
     ```sh
     curl -s -o /dev/null -w '%{http_code}\n' https://www.videorc.com/api/updates/gpui/latest-mac.yml
     curl -s -o /dev/null -w '%{http_code}\n' https://www.videorc.com/api/updates/mirror/gpui/latest-mac.yml
     ```
     Both print `404`.
  3. **The download back to Electron.** Set `VIDEORC_DOWNLOAD_APP=electron` and
     `VIDEORC_DOWNLOAD_MANIFEST_OBJECT_KEY=releases/macos/latest/release.json`
     together, redeploy and check as above. That manifest is the bridge `0.39.0`
     DMG (the GPUI publisher never writes it).
- **Never delete, rename or overwrite an `updates/gpui/macos/` object (R2, Neon
  or any origin) to roll back.** With the feed on, the route does not look at
  storage: it presigns the key and answers `302` (`lib/updates-route.ts:519-523`),
  so a missing object is answered by storage, through the presigned URL (a `403`
  on an S3 store without list rights), not by the route. Neither app nor the B2
  check reads that as "feed off": the GPUI updater files a storage `403` as a
  transport failure and tries the mirror (`crates/videorc-updater/src/mirror.rs:63-67`),
  Electron's quiet "feed unavailable" state needs a `404` on `latest-mac.yml`
  (`apps/desktop/src/main/updater-status.ts:36-41`), and B2 passes only on a
  `404` and fails closed on any other answer
  (`scripts/lib/gpui-bridge-version.mjs:145-168`), which would block the next
  Electron fix. Release bytes are immutable in any case.
- **Where installs are after a macOS rollback:** bridges that have not swapped
  stay on Electron `0.39.0`; installs already on the GPUI app (the betas and
  everyone who swapped) stay on it. Both say "No update is available right now"
  and keep checking (B7). GPUI installs are fixed forward with a plain `x.y.z`
  above `0.39.1` and the feed turned back on, never by overwriting `0.39.1`'s
  bytes. A streamer may go back by hand with the Electron DMG; the UI never
  changes the backend schema, so Electron reads the same data. That DMG is the
  bridge, so it moves to the GPUI app again once the feed is back on with a
  higher version.
- **Linux:** set `VIDEORC_LINUX_DOWNLOAD_APP=electron` and
  `VIDEORC_LINUX_DOWNLOAD_MANIFEST_OBJECT_KEY=releases/linux-alpha/0.37.1-alpha.1/release.json`
  together, then redeploy and check. Streamers run the old AppImage again; the
  data folder is shared. The published `0.39.1-alpha.1` entry stays (published
  entries are not retracted; a wrong one is a content incident, `SKILL.md`
  section 3), so the Electron notice keeps pointing at the download page until
  a fixed GPUI AppImage replaces it.

## Certificate renewal (S5-CERT, plan 262 E1)

Owner answer Q6: the Developer ID certificate and the Videorc Camera profile are
renewed **after** the switch, not before it, and before **2027-02-01**, when the
certificate expires. After that date no signed build ships, so neither a GPUI
hotfix nor an Electron fix for held installs. **STOP:** if it is 2027-01-15 and
the renewal is not done, raise it with the owner before any other release step.

- **OWNER ONLY:** the renewal, the keychain identity, `CSC_LINK`, and the new
  `VIDEORC_MACOS_PROFILE_APP` (`docs/releases/macos-signing.md`, "Renewal";
  `SKILL.md`, "Videorc Camera").
- Then an agent proves a signed GPUI build with the new certificate passes
  `pnpm check:gpui-packaged-app -- --release --notarized` and updates over the
  feed, and records the profile's new date.

## Rules

- GPUI files live under `updates/gpui/` only. A GPUI action never moves an Electron
  pointer, and an Electron release never moves a GPUI one.
- `V'` is strictly above `V`, plain `x.y.z`, no tag or metadata doing the work.
- A signed build that fails `pnpm check:gpui-packaged-app -- --release --notarized`
  is not a release. An ad hoc or `runtime_shaders` build never ships.
- Agents build, sign, notarise and staple candidates (owner, 3 and 7 December
  2026). Never run an upload, Vercel, feed or workflow step on an agent's own
  initiative: the owner runs them, and the owner approves each change to a release,
  sign or promote workflow before it is written. The one standing exception is
  the GPUI Windows candidate: an agent may dispatch `sign-windows-alpha.yml -f app=gpui`
  and approve the `windows-alpha-release` environment for that run, never
  weakening its reviewer rule ([Windows](#windows-gaps-b1)).
- The signed bridge and crossover runs (plan 262 C3 and C4, before step 1 of the
  order) are what make the bridge release safe; a dry run with ad hoc builds
  proves the harness, not the hand-over.
- Roll back the GPUI feed with `VIDEORC_GPUI_UPDATE_FEED` (the route answers
  `404`), never by deleting feed objects ([Rollback](#rollback)).
- Windows is not part of the macOS and Linux switch. The GPUI Windows lane writes
  only under `updates/gpui/windows/`, `releases/windows/<V>-beta.<N>/`,
  `releases/windows/gpui/latest/` and the changelog. No GPUI step touches
  `updates/windows/`, the Windows pilot route or the Windows web state.
