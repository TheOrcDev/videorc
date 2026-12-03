# The GPUI release (DRAFT: owner approval needed)

> **Status: a draft, not in force.** The owner has not approved this file. Until
> they do, an agent running the `videorc-release` skill must not run, prepare or
> offer any step below: the skill's other sections (Electron on macOS, Windows,
> Linux) are unchanged and are the only releases it cuts. Plan 260 step 7 says each
> change to a release, sign or promote workflow, and the skill learning the GPUI
> app, is approved by the owner first. This draft changes no workflow and no script.
>
> **How to read it.** **OWNER ONLY** marks a step an agent prepares and stops at:
> signing and notarising, any upload, any Vercel or workflow change, anything on
> the release Mac's keychain, the clean macOS account run, announcements. Every
> other step is a command or a check an agent may run on a candidate that is not
> being published. "(missing)" marks something this release needs that no
> maintained script does yet: the owner decides who builds it.

Plan 260 (`plans/260-gpui-rewrite.md`) replaces the Electron app with the GPUI
app. The switch is one release (S5.5): the **bridge build**, an Electron build,
hands every install over to the GPUI app through a second feed that only the
bridge build and the GPUI app read. This file is how that GPUI release is built,
checked, signed, published and switched on, on macOS. Windows (WC-4.2, the NSIS
installer signed by our workflow, S5.1b) and Linux (S5.1c) have their own steps in
plan 260 and are not covered here.

## What exists today, and what does not

| Step                                                                             | State on main                                                                                                                 |
| -------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| Unsigned bundle: `pnpm package:gpui:macos`                                       | exists (S5.1a)                                                                                                                |
| Sign inside out with an identity: `pnpm sign:gpui:macos:local -- --identity ...` | exists; ad hoc by default, a Developer ID with `--identity`                                                                   |
| DMG: `pnpm dmg:gpui:macos`                                                       | exists; unsigned, not notarised                                                                                               |
| Read it back: `pnpm check:gpui-packaged-app -- --release --notarized`            | exists (`--release` refuses ad hoc, another team and `--allow-unsigned`, review I8)                                           |
| `--bridge-version <V>` on that check                                             | **not on main**: the I7 fix, draft #2614                                                                                      |
| Notarise and staple the GPUI app and DMG                                         | (missing) no script; Electron's `staple-dmg.mjs` reads `apps/desktop/release/*.dmg` only                                      |
| The update zip and `latest-mac.yml` for the GPUI app                             | (missing) no maintained script; only the rehearsal generator `updateInfoYaml` in `scripts/lib/fake-update-feed.mjs`           |
| Upload to `updates/gpui/macos/` on every origin                                  | (missing) `release:upload:macos` writes Electron's `updates/macos/`                                                           |
| The bridge's marker file in the Electron build's resources                       | (missing) S5.5's packaging step; nothing adds it today, and `updater-bridge.test.ts` fails the day something does by accident |
| The web feed: `/api/updates/gpui/`, `/api/updates/mirror/gpui/`                  | web PR #211 (draft), behind `VIDEORC_GPUI_UPDATE_FEED`, off                                                                   |
| The crossover proof on signed builds: `pnpm crossover:proof`                     | #2641 (draft); `--owner-steps` lists what the owner provides                                                                  |
| Release workflows, `release:validate:macos`, the release record                  | know only Electron                                                                                                            |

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

The packaged-app check enforces it once #2614 is merged:
`pnpm check:gpui-packaged-app -- --release --bridge-version <V>` refuses a bundle
at or below `V`. Until then the rule is this paragraph and nothing else.

## The order

The feed stays **dark** until the very last step (a switch, off by default), so
every earlier step can be done, checked and undone without a streamer seeing it. An
Electron build that reads a dark GPUI feed gets a 404, which it reads as "no update
for this build": it stays on Electron and shows no error.

1. **Bridge release at `V`.** The existing sections of this skill, 1 to 6, with the
   bridge's marker in the build's resources (S5.5; missing). Electron's feed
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

Prerequisites, all **OWNER ONLY** to provide: the macOS prerequisites of this skill
(`APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD` from `~/.videorc-release.env`; the
Developer ID identity `Uros Miric (C2PA37RB58)` in the keychain; the one
provisioning profile `VIDEORC_MACOS_PROFILE_APP` for the Videorc Camera extension),
plus **Xcode's Metal Toolchain** on the release Mac. Without it the build uses
`runtime_shaders`, a development build that `--release` refuses.

1. Release-profile binaries on the release Mac: `Videorc` (the GPUI app) and
   `videorc-backend`, with `videorc-mcp`, in one folder (default `target/release`).
   The backend path waits while Videorc is streaming live (`package:backend:macos`
   does); never bypass that wait unless the owner asks. The Videorc Camera
   extension is embedded and signed from the same profile as Electron's.
2. `pnpm package:gpui:macos -- --binaries target/release --out <dir> --version <V'>`
   builds `Videorc.app` **unsigned**.
3. **Sign, OWNER ONLY** (keychain):
   `pnpm sign:gpui:macos:local -- --app <dir>/Videorc.app --identity "Developer ID Application: Uros Miric (C2PA37RB58)"`.
   Inside out, never `--deep`, hardened runtime everywhere, the app's entitlements
   on the main executable only and the five-key inherit plist on every helper.
4. **Notarise and staple, OWNER ONLY, (missing script):** Apple's `notarytool`
   with `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD` and team `C2PA37RB58`, wait for
   `Accepted`, then `stapler staple` the **app**. Staple before the zip below, or
   the zip carries an unstapled app.
5. DMG for the download page: `pnpm dmg:gpui:macos -- --app <dir>/Videorc.app`,
   then sign, notarise and staple the DMG itself **(OWNER ONLY, missing script;
   `staple-dmg.mjs` is Electron's).**
6. Read it back, on the app and on the DMG:
   `pnpm check:gpui-packaged-app -- --app <Videorc.app|.dmg> --version <V'> --release --notarized --bridge-version <V>`.
   It must pass with no problem: every code object signed by the Developer ID of
   team `C2PA37RB58`, the layout whole, entitlements exact, Gatekeeper accepting it
   as notarised, each staple valid, and `V'` above `V` (`--bridge-version` needs
   #2614). `--allow-unsigned` and an ad hoc signature fail `--release`.
7. Also on the signed build: `pnpm smoke:virtual-camera`, and the Screen Recording
   prompt appearing once with a single entry. Real-screen, camera and microphone
   gates need the owner's OK and a quiet Mac.
8. **The update zip and its feed file (missing).** electron-updater downloads a
   zip of the stapled app and checks its SHA-512 and size against the feed file.
   Zip the stapled app as Electron's does (`ditto -c -k --keepParent Videorc.app
Videorc-<V'>-mac-arm64.zip`) and write `latest-mac.yml` in electron-builder's
   shape: `version`, `files` (`url`, `sha512` in base64, `size`), `path`, `sha512`,
   `releaseDate`. The shape the GPUI updater reads is pinned by
   `crates/videorc-updater/src/feed.rs` (`MACOS_FEED` and
   `reads_what_the_rehearsal_feed_writes`); `scripts/lib/fake-update-feed.mjs`
   (`updateInfoYaml`) writes exactly that for rehearsals. The updater reads the
   file named by `path` (the zip); a DMG listed in `files` is never downloaded.

## Publishing (OWNER ONLY, every step)

- Credentials are the macOS release ones of this skill: `VIDEORC_RELEASE_UPLOAD_*`
  for every configured origin, host-only endpoints, mirrors first and the primary
  last, the same `release:sync:origins` replay for a blocked mirror.
- Upload the zip and `latest-mac.yml` to **`updates/gpui/macos/`** on every origin.
  Never under `updates/macos/`: that is Electron's feed, and a GPUI file there
  would be offered to every installed Electron build. Immutable release bytes are
  never overwritten.
- An upload script for this prefix does not exist (missing): `release:upload:macos`
  is Electron's and must not be pointed at the GPUI files by hand. A new or
  extended script is a release-script change the owner approves first.
- While the switch is off the route answers 404, so check the objects with the
  uploader's own HEAD/GET checks on each origin, not through videorc.com.
- The web side is fixed: prefixes `updates/gpui/macos` and `updates/gpui/windows`,
  presigned 302 with `Cache-Control: public, max-age=60`, a mirror route to the
  second origin (`docs/downloads.md`, "The GPUI app's feed").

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
- A signed build that fails `check:gpui-packaged-app --release --notarized` is not
  a release. An ad hoc or `runtime_shaders` build never ships.
- Never run a signing, notarising, upload or Vercel step on an agent's own
  initiative: the owner runs them, and the owner approves each change to a release,
  sign or promote workflow before it is written.
- The signed crossover run (step 4) is what makes the bridge release safe; a dry
  run with ad hoc builds proves the harness, not the hand-over.
