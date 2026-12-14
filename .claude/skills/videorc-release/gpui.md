# The GPUI release

> **Status: approved by the owner (Q210, 7 December 2026).** This changes no
> workflow. The skill's other sections (Electron on macOS, Windows, Linux) are
> unchanged.
>
> **How to read it.** **OWNER ONLY** marks a step an agent prepares and stops at:
> any upload, any Vercel, feed or workflow change, the version bump, the Electron
> bridge release, the clean macOS account run, certificate renewal and keychain
> changes, announcements. Agents build, sign, notarise and staple GPUI release
> candidates themselves (owner, 3 and 7 December 2026). Every other step is a
> command or a check an agent may run on a candidate that is not being published.
> "(missing)" marks something this release needs that no maintained script does
> yet.

Plan 260 (`plans/260-gpui-rewrite.md`) replaces the Electron app with the GPUI
app. The switch is one release (S5.5): the **bridge build**, an Electron build,
hands every install over to the GPUI app through a second feed that only the
bridge build and the GPUI app read. This file is how that GPUI release is built,
checked, signed, published and switched on, on macOS. Windows (WC-4.2, the NSIS
installer signed by our workflow, S5.1b) and Linux (S5.1c) have their own steps in
plan 260 and are not covered here.

## What exists today, and what does not

| Step                                                                                | State on main                                                                                                              |
| ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| Unsigned bundle: `pnpm package:gpui:macos`                                          | exists (S5.1a)                                                                                                             |
| Sign inside out with an identity: `pnpm sign:gpui:macos:local -- --identity ...`    | exists; ad hoc by default, a Developer ID with `--identity`                                                                |
| DMG: `pnpm dmg:gpui:macos`                                                          | exists; unsigned, not notarised                                                                                            |
| Read it back: `pnpm check:gpui-packaged-app -- --release --notarized`               | exists (`--release` refuses ad hoc, another team and `--allow-unsigned`, review I8)                                        |
| `--bridge-version <V>` on that check                                                | exists (review I7, #2614: `scripts/lib/gpui-bridge-version.mjs`)                                                           |
| Notarise and staple the GPUI app and DMG: `pnpm notarize:gpui:macos`                | exists (`scripts/notarize-gpui-macos.mjs`); `--dmg` also makes, signs, notarises and staples the DMG                       |
| The update zip and `latest-mac.yml` for the GPUI app                                | exists: `pnpm feed:gpui` (#2661; the rehearsal feed uses the same writer, `scripts/lib/gpui-update-feed.mjs`)              |
| Upload to `updates/gpui/macos/` on every origin: `pnpm release:upload:gpui:macos`   | exists (`scripts/upload-gpui-macos-release.mjs`); a dry run unless the owner passes `--upload --confirm-version <V'>`      |
| The bridge's marker file in the Electron build's resources                          | exists: `dist:release:bridge` (`apps/desktop/electron-builder.bridge.cjs`); `updater-bridge.test.ts` allows that file only |
| The web feed: `/api/updates/gpui/`, `/api/updates/mirror/gpui/`                     | web PR #211 (still open: the owner merges it), behind `VIDEORC_GPUI_UPDATE_FEED`, off                                      |
| The crossover proof on signed builds: `pnpm crossover:proof`                        | exists (#2641, merged); `--owner-steps` lists what the owner provides                                                      |
| Validate a GPUI candidate: `pnpm release:validate:gpui:macos -- --version <V'> ...` | exists (`scripts/validate-gpui-macos-release.mjs`; `pnpm release:validate:macos -- --app gpui` dispatches to the same)     |
| The GPUI release record: `pnpm release:record:gpui:macos`                           | exists (`scripts/generate-gpui-macos-release-record.mjs`)                                                                  |
| The Mac download, its manifest and the changelog: `pnpm release:publish:gpui:macos` | exists (plan 262 B8, `scripts/publish-gpui-release.mjs`); a dry run unless the owner passes `--upload`                     |
| The Linux changelog entry: `pnpm release:publish:gpui:linux-changelog`              | exists (plan 262 B8, same script); `changelog/changelog.json` only                                                         |
| Release workflows                                                                   | know only Electron (owner only; there is no GPUI workflow)                                                                 |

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

## The order

The feed stays **dark** until the very last step (a switch, off by default), so
every earlier step can be done, checked and undone without a streamer seeing it. An
Electron build that reads a dark GPUI feed gets a 404, which it reads as "no update
for this build": it stays on Electron and shows no error.

1. **Bridge release at `V`.** The existing sections of this skill, 1 to 6, with the
   bridge's marker in the build's resources: `pnpm --filter @videorc/desktop
dist:release:bridge` in place of `dist:release` (S5.5). Electron's feed
   moves to `V`; the GPUI feed is still dark, so installs get the bridge code and
   nothing else changes for them. Condition from plan 260 (D15, R3): an install
   that uses an HTML banner stays on Electron's feed until the banner page host
   ships, so the bridge build must leave such an install where it is.
2. **Bump to `V'`** through a reviewed PR (a higher plain `x.y.z`, its own
   `changelog/` entry), and merge to protected `main`. Record the GPUI source
   commit.
3. **Build, sign, notarise and check the GPUI app at `V'`** (next section). Nothing
   is published.
4. **The crossover proof on the signed pair:** the bridge build from step 1,
   installed, updates into the GPUI app from step 3 in a clean macOS user account
   (never the owner's profile), with every setting, grant and sign-in kept.
   `pnpm crossover:proof` prepares it; its report must say `QUALIFYING RUN`.
   **OWNER ONLY** (the clean account, the grants, the test account).
5. **Publish the GPUI files** under `updates/gpui/macos/` on every origin
   (publishing section). The feed is still dark.
6. **Switch the feed on. OWNER ONLY.** Set `VIDEORC_GPUI_UPDATE_FEED=1` in Vercel
   (web #211 merged and deployed first), redeploy, verify (verification
   section).
7. Announce from the changelog entry only after step 6 verified. **OWNER ONLY.**

Why bridge first: a bridge that finds a dark feed does nothing, so the base moves
to the bridge ahead of any GPUI byte being public, and rollback is a switch, not a
release. If the owner prefers the two on one day, the order inside the day is the
same, and no step may be skipped.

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
   from the same profile as Electron's.
2. `pnpm package:gpui:macos -- --binaries target/release --out <dir> --version <V'>`
   builds `Videorc.app` **unsigned**.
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
- While the switch is off the route answers 404, so check the objects with
  `pnpm release:upload:gpui:macos -- --dir <feed dir> --verify` on each origin,
  not through videorc.com.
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
  `releases/macos/gpui/latest/release.json` (B4: `VIDEORC_DOWNLOAD_MANIFEST_OBJECT_KEY`,
  applied with `pnpm release:web:redeploy`). Rollback is pointing it back at
  `releases/macos/latest/release.json`.
- **Linux:** `pnpm release:publish:gpui:linux-changelog -- --release-id <V'>-alpha.1`
  publishes only the `changelog/changelog.json` entry (it must list `linux`), with
  the same modes. That entry is what Electron's Linux notice and the GPUI
  AppImage's notice read; the AppImage's `release.json` stays the owner-waiver
  path in the release runbook.
- The web side is fixed: prefixes `updates/gpui/macos` and `updates/gpui/windows`,
  presigned 302 with `Cache-Control: public, max-age=60`, a mirror route to the
  second origin (videorc-web's `docs/downloads.md`, "The GPUI app's feed").

## Switching on and verifying (OWNER ONLY)

1. With web #211 deployed, set `VIDEORC_GPUI_UPDATE_FEED=1` in Vercel and
   redeploy (`pnpm release:web:redeploy`, as in section 6 above; the web repo's own
   gates apply).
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
4. Update `docs/releases/<V'>.md` with the evidence and the rollback status
   (the release record knows only Electron today: a hand-written entry).

## Rollback

- **Before step 6:** nothing was offered. Remove or fix the files; the feed is dark.
- **After step 6:** set `VIDEORC_GPUI_UPDATE_FEED` off (unset or `0`) and redeploy:
  every GPUI route answers 404 again and bridge builds and GPUI apps go quiet.
  Installs already on the GPUI app stay there; fix them forward with a higher
  plain `x.y.z` than `V'`, never by overwriting `V'`'s bytes.
- The last Electron build stays downloadable for one release cycle (plan 260),
  and the backend's schema is never changed by the UI, so a manual downgrade reads
  the same data.

## Rules

- GPUI files live under `updates/gpui/` only. A GPUI action never moves an Electron
  pointer, and an Electron release never moves a GPUI one.
- `V'` is strictly above `V`, plain `x.y.z`, no tag or metadata doing the work.
- A signed build that fails `pnpm check:gpui-packaged-app -- --release --notarized`
  is not a release. An ad hoc or `runtime_shaders` build never ships.
- Agents build, sign, notarise and staple candidates (owner, 3 and 7 December
  2026). Never run an upload, Vercel, feed or workflow step on an agent's own
  initiative: the owner runs them, and the owner approves each change to a release,
  sign or promote workflow before it is written.
- The signed crossover run (step 4) is what makes the bridge release safe; a dry
  run with ad hoc builds proves the harness, not the hand-over.
