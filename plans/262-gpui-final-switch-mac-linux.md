# Plan 262: The final switch to the GPUI app on macOS and Linux

> **Executor instructions**: this plan prepares the switch; it publishes
> nothing. Work the slices in [Slices](#slices) in order, one PR each, each
> with its own "Done when". A step marked **OWNER** is the owner's to do or
> approve: agents prepare it and stop. Uploads, feed or web environment
> changes, the version bump, release and promote workflow changes, the
> Electron bridge release and announcements are always the owner's
> (`.claude/skills/videorc-release/gpui.md`). Read [STOP](#stop-conditions)
> before each slice.

## Status

- **Asked by** the owner on 2026-12-14: "ok prepare final switch for mac and
  linux". Earlier, on 2026-12-03: "can we make a switch for mac and linux and
  leave win for later?" (answered yes; lane G5umc's switch-path result).
- **Decided** 2026-12-14: the owner answered Q1 to Q8 the same day (page
  `351b32da`); see [Owner answers](#owner-answers-2026-12-14). Plan 260 records
  them as D18.
- **State:** slice A1 done on this PR. B1 (the recordings folder) runs on
  another lane. Neon's review (G1m7q, at `05caf5560`, CHANGES, 11 findings) is
  folded in; every finding was checked against the code first. Nothing was built, launched, uploaded or changed on the web
  for this plan.
- **Base:** `origin/main` `88c0777bb` (GPUI Beta 5, 0.38.4).
- **Route:** Release + Orchestrator planning, fit 9, Claude Hub Opus. Each
  slice names its own route.
- **Parent:** [Plan 260](260-gpui-rewrite.md), Phase 5 (S5.0 to S5.5) and
  Phase 6.

## Goal

Every Electron install on macOS and Linux moves to the GPUI app, and every new
macOS and Linux download is the GPUI app. Windows stays on Electron, keeps
its own Alpha track, and switches later under plan 260.

## Where it stands today (2026-12-14)

- **Electron (the shipping app):** macOS Beta feed `latest-mac.yml` at
  `0.38.0`. Linux Alpha is a public, owner-waived AppImage; the newest Linux
  waiver record is `0.37.1-alpha.1`
  (`docs/acceptance/linux-alpha/0.37.1-alpha.1.json`).
- **GPUI (opt-in beta, S5.4 done):** Betas 1 to 5 published as GitHub
  prereleases between 2026-12-08 and 2026-12-14 (`v0.38.0-gpui-beta.1` to
  `v0.38.4-gpui-beta.5`), each a signed and notarised Mac DMG and a Linux
  x64 AppImage. The GPUI Mac feed is **live**, not dark: videorc-web #211
  merged on 2026-12-13, `VIDEORC_GPUI_UPDATE_FEED` is on, and
  `/api/updates/gpui/latest-mac.yml` serves `0.38.4` (Beta 5 evidence,
  `~/cloud-test/reports/2026-11-23-plan-260/evidence/beta5-88c0777bb/RESULT.md`).
  Beta 4 in `/Applications` updated itself to Beta 5 over the live feed.
- **Web:** `/account/download` shows Electron's download card first and a
  separate "new app" card (`lib/new-app-beta.ts`, links to the GitHub
  prerelease). No setting makes GPUI the default download on any platform.
- **Progress numbers** (`progress/numbers.mjs --dry --no-gh` on `88c0777bb`,
  after A1 ticked S5.2-FEED and S5.4 in `progress/checklist.json`): Mac switch
  90 % built, 81 % proven; Linux switch 95 % built, 91 % proven. The tracker
  still counts S5-CERT, S5.3-MAC and L-CLOUD on the switch paths; Q3, Q6 and
  Q7 moved them (a tracker follow-up, not done here).

## Decisions this plan rests on

| Decision             | What it says                                                                                                        | What this plan does                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| -------------------- | ------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D18 (2026-12-14, Q1) | macOS and Linux switch now; Windows stays on Electron and switches later.                                           | Replaces D17 R1's "one release for all three". The bridge (S5.5) is macOS only, Linux switches by download, Phase 6 waits for Windows. Slice A1 wrote it into plan 260. What the split costs is under [What the split needs](#what-the-split-needs).                                                                                                                                                                                                                                                                                                                                                                                     |
| D17 R3               | Installs that use an HTML banner stay on Electron at the bridge release until the page host ships.                  | **Stands on macOS.** The GPUI app still has no HTML banner page host: no CEF code exists, Import HTML is off (`crates/videorc-app-core/src/assets/view.rs:109`) and the app shows the D16 state (`crates/videorc-app-core/src/assets/copy.rs:65-70`). The backend can composite page frames (`crates/videorc-backend/src/compositor.rs:12327`), but only Electron main renders them (`crates/videorc-backend/src/html_overlay.rs:1-4`). R3 cannot be retired. **On Linux** R3 cannot hold a download; Q5 keeps the Electron AppImage as the previous version with a note (owner: "noone is using this, it's ok we will build it later"). |
| D17 R5               | The beta and the bridge wait for S4.M1 (a session survives an app crash).                                           | **Met on both.** macOS: M-CRASH-LIVE PASS on `5a5c7a349` (`evidence/m-crash-live/`). Linux: L-CRASH-LIVE PASS on ogre at `4b963b1a5`, SIGKILL and panic, stream gaps 91 and 87 ms, crash notice once (`evidence/linux-crash-live/README.md`). Both ran on debug builds; slice C6 repeats them on the release candidate.                                                                                                                                                                                                                                                                                                                  |
| Q6 (2026-12-14)      | Renew the Developer ID certificate after the switch, not before.                                                    | S5-CERT leaves the pre-switch gates and becomes slice E1, due before 2027-02-01. A STOP guards the date.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| D15, D16             | The switch does not wait for cloud comparison checks, the page host or S7a/S13a; HTML banners show an honest state. | Unchanged.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| D9                   | The room is required before Electron is deleted.                                                                    | Phase 6 is not in this plan: it waits for Windows.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |

## What "switched" means, per platform

|                    | macOS                                                                                                                                                              | Linux                                                                                                                                                                                                                  | Windows                  |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------ |
| Who moves          | Every Electron install that updates itself (a signed copy in a writable folder, usually `/Applications`), except installs with an HTML banner (R3)                 | Every Electron AppImage user who downloads again                                                                                                                                                                       | Nobody                   |
| How                | The Electron **bridge build** (version V, on Electron's feed) reads the GPUI feed and installs the GPUI app (V') through Squirrel.Mac, at quit                     | Electron's Settings, About notice says a newer version is out (from the public changelog) and links to the download page, which now serves the GPUI AppImage. The user downloads it, runs it, deletes the old AppImage | No change                |
| What they see      | One normal update ("Restart to update"). After the quit, the same app name and icon in the same place, the new UI, their recordings, scenes, settings and sign-ins | "Version V' is available" in About, then the new AppImage                                                                                                                                                              | Nothing                  |
| New downloads      | GPUI DMG                                                                                                                                                           | GPUI AppImage                                                                                                                                                                                                          | Electron Alpha installer |
| Updates afterwards | GPUI app's own updater on `/api/updates/gpui/`                                                                                                                     | None (as today): a notice from the changelog                                                                                                                                                                           | Electron, as today       |

## The bridge release (macOS)

### Mechanics that exist on main

- **The bridge build** is Electron plus one file: `dist:release:bridge`
  (`apps/desktop/electron-builder.bridge.cjs`) packages
  `Contents/Resources/bridge-to-gpui` before signing. Only `mac.extraResources`
  gets it, so the Linux and Windows builds are never bridges.
- **Feed choice** (`apps/desktop/src/main/updater-bridge.ts:87-163`): with the
  marker, a check reads `https://www.videorc.com/api/updates/gpui/` and its
  mirror. With an HTML banner (`bridgeBannerHold` is `held`), or before main has
  read the banner list (`unknown`), it reads Electron's own feed, like any other
  Electron build.
- **Late hold** (#2731 `a780d5909`, #2788 `e3bb9bd82`): Squirrel.Mac installs a
  staged update at quit no matter what, so the Mac bridge keeps a GPUI download
  unstaged and stages it only at the final `will-quit`, when the hold is free.
  About hides Restart & install while the hold is on (`bridge-held`).
- **Identity:** the GPUI bundle has the same bundle id `dev.theorcdev.videorc`,
  the same `videorc://` scheme and the same minimum macOS as Electron
  (`scripts/lib/gpui-macos-bundle.mjs:22-79`), and is signed by the same team.
  Squirrel.Mac replaces the app in place: there is no second app to
  uninstall, no rename, no new TCC entry expected (M-TCC PASS, one entry).
- **Login items and file associations:** Electron has neither (plan 260,
  "Windows, menus and the shell"). Nothing to hand over.
- **Videorc Camera:** the GPUI package embeds the same extension from the same
  provisioning profile, stamped with V' (`package:gpui:macos --version`). An
  update replaces an activated extension without approval
  (`.claude/skills/videorc-release/SKILL.md`, Videorc Camera). M-VCAM is PASS
  on a signed GPUI build in `/Applications` (owner hand test on `380aca6c4`);
  the hand-over from an Electron-activated extension to the GPUI one is not
  proven yet (slice C4).
- **Data:** both apps start the same backend on the same data folder and
  database (`~/Library/Application Support/Videorc`), so recordings, scenes,
  banners, sounds and platform sign-ins carry over. UI settings moved to the
  backend's `app_settings` with a one-time migration in Electron (S1.4,
  #1833, 2026-11-24). Electron 0.38.0 on the Mac feed has it, and the bridge
  0.39.0 runs it before any swap. The Library lists Electron-era rows
  (fixture test, PR #2984).
- **Connect an agent (MCP):** Electron ships `videorc-mcp` in
  `Contents/Resources/` (`apps/desktop/electron-builder.yml:99-100`) and
  writes that absolute path into Claude Desktop, Cursor, Codex and Claude
  Code configs (`apps/desktop/src/main/agent-bridge.ts:8-12`). The GPUI app
  ships it in `Contents/MacOS/` (`scripts/lib/gpui-macos-bundle.mjs:149`,
  `crates/videorc-app-core/src/desktop/agent_bridge.rs:8-11`). After the
  swap every Electron-era config points at a file that is gone. Linux is safe:
  both apps copy it to `~/.local/share/videorc/bin/`.
- **Version rule** (plan 260 review I7, `scripts/lib/gpui-bridge-version.mjs`):
  V' is a plain `x.y.z` at least one patch above V; neither carries a
  prerelease tag or build metadata.

### What is not built yet

1. **The recordings folder does not cross over.** Electron keeps the folder a
   streamer chose in `output-directory-authority.json` under `safeStorage`;
   the GPUI app reads a plain path from the backend key
   `videorc.recordingsFolder` and expects "Electron's bridge release" to
   write it (`crates/videorc-app-core/src/studio/recordings_folder.rs:10-16`,
   `settings.rs:69-72`). No Electron code writes that key (`git grep
videorc.recordingsFolder -- apps/desktop/src` finds nothing). Today a
   streamer with a custom folder would record into the default folder after
   the switch, without being told. Electron does keep `outputDirectory` and
   `outputDirectoryHandle` in `videorc.settings`, which the GPUI app ignores.
   Slice B1.
2. **The live GPUI feed changes the order in `gpui.md`.** "The order" assumes
   a dark feed until the last step. The feed is now live for beta users, so
   the safe order is: publish the bridge V **above** what the GPUI feed serves
   (bridges then see an older version and stay), and make publishing V' the
   switch moment. Slice B2 adds a check that V is above the live GPUI feed's
   version, and B5 rewrites the order.
3. **Every later Electron Mac release must be a bridge build.** Held installs
   (R3) keep reading Electron's feed. A fix for them published without the
   marker would end the hold-and-move behaviour for whoever installs it.
   `dist:desktop:release` (`package.json:124`) and
   `scripts/release-build-macos.mjs:69` both run `dist:release`, not
   `dist:release:bridge`. Slice B3.
4. **A 404 stops both apps from checking again.** On a 404 the GPUI app maps
   `MissingFeed` on macOS to `Unsupported { reason: None }`
   (`crates/videorc-updater/src/flow.rs:382-395`), which
   `should_background_recheck` refuses (`status.rs:127-135`), and About says
   "This build doesn't update itself". Electron does the same on macOS
   (`apps/desktop/src/main/updater.ts:343-353`, `updater-status.ts:102-120`).
   A rollback (feed off) would leave GPUI installs and un-swapped bridges with
   wrong words and no background re-check until a relaunch. Slice B7, which
   must ride in the bridge 0.39.0.
5. **Nothing publishes a GPUI download.** `release:record:gpui:macos` writes a
   local `gpui-release.json` and never `release.json`
   (`scripts/generate-gpui-macos-release-record.mjs:2-6`);
   `release:upload:gpui:macos` refuses every key outside `updates/gpui/macos/`
   (`scripts/lib/gpui-release-upload.mjs:10-13`), so it publishes no DMG, no
   download manifest and no `changelog/changelog.json`. Only Electron's
   uploaders publish the changelog. Slice B8.
6. **MCP configs break at the swap** (above). Slice B9.

### Order on release day (OWNER runs every step)

1. GPUI feed at its current beta (`0.38.4`). Electron feed at `0.38.0`.
2. Publish the **bridge V** on Electron's feed (V above the live GPUI version,
   checked by B2). Every Electron Mac install updates to V and stays on
   Electron, because the GPUI feed's version is lower than V.
3. Publish **GPUI V'** to `updates/gpui/macos/` and as the Mac download. This
   is the switch: bridges and beta users both see V' and install it at quit.
4. Verify (gpui.md, "Switching on and verifying"), then announce.

Step 2 can happen days before step 3: a soak of the bridge itself with no
user-visible change.

## The Linux path

- There is an Electron Linux install base: the public, owner-waived AppImage
  Alpha. It has **no updater** (`apps/desktop/src/main/linux-update-notice.ts:1-16`):
  About reads `/api/changelog`, and for the newest entry whose `platforms`
  include `linux` it says a newer version is out and links to the download
  page. The GPUI AppImage behaves the same (`crates/videorc-updater/src/launch.rs:22`,
  `linux_notice.rs`). So there is nothing to bridge on Linux.
- The web has an Electron Linux feed route (`updates/linux-<channel>`,
  `latest-linux.yml`, videorc-web `lib/updates-route.ts:21-25`) but no build
  reads it, and the GPUI route refuses Linux file names (`:209-216`). This
  plan does not add a Linux self-update (plan 257 S19 stays separate).
- **The Linux switch is a download swap plus a changelog entry:**
  1. The GPUI AppImage 0.39.1 becomes the Linux Alpha download (create-only
     `releases/linux-alpha/0.39.1-alpha.1/release.json`, an exact-candidate
     owner-waiver record, `VIDEORC_LINUX_DOWNLOAD_MANIFEST_OBJECT_KEY` through
     `pnpm release:web:redeploy`). Today GPUI AppImages are only on GitHub
     prereleases; `release-linux-alpha.yml` still builds Electron (Q8 teaches
     it the GPUI AppImage, slice B6), and `gpui-linux-appimage.yml` publishes
     nothing. `validate-linux-release-artifact.mjs:31-54` reads Electron's
     `linux-unpacked/resources/` layout and `latest-linux.yml`, so it fails on
     a GPUI AppImage today (B6).
  2. A changelog entry `0.39.1-alpha.1` that names `linux`, **published** in
     `changelog/changelog.json`. `upload-linux-alpha-release.mjs` stores
     private candidates only and never touches the changelog, so without B8
     the Electron notice never fires. Betas 1 to 5 had no entries, so no
     Electron Linux user has been told about GPUI in the app.
  3. Data: the GPUI AppImage opens Electron's data in place (the same
     `~/.config/Videorc` and `~/.videorc`, the `videorc.desktop` entry and
     `videorc://`). S5.0-X-LINUX: crossover rehearsal 31/31 on Wayland and
     31/31 on X11 with rollback, and again on candidate `a4e219d2a`
     (Warchief lab, 2026-12-08). Those runs used a modern Electron build that
     had already migrated its settings. The public Linux Alpha
     `0.37.1-alpha.1` (source `3aeaf6516`) predates S1.4, so real Linux users
     depend on the GPUI app's own LevelDB import
     (`crates/videorc-app-core/src/studio/local_storage_import.rs`); a failed
     import holds settings writes in memory for that run. Slice C8 tests that
     profile shape.
  4. Platform sign-ins: `gpui-linux-appimage.yml` passes none of the
     `VIDEORC_BUNDLED_*` keys that `crates/videorc-backend/src/oauth.rs:23-45`
     and `x_live.rs:32-34` compile in with `option_env!`, so the Linux
     AppImages of Betas 1 to 5 have the bundled platform sign-ins compiled
     out. `release-linux-alpha.yml` already passes them (14 references); B6
     keeps that when it learns the GPUI build.
  5. Both AppImages are built on Ubuntu 24.04, so the glibc floor (2.39) does
     not change for users.
- The recordings-folder gap (B1) applies on Linux too, and Linux has no
  bridge build to carry the fix, since users go from `0.37.1-alpha.1`
  straight to the GPUI app. B1 therefore also makes the GPUI app notice an
  Electron-era folder it cannot read and ask the streamer to pick it again.

## Web changes (videorc-web, the owner merges and deploys)

- **Download default per platform.** Add a per-platform "app" setting next to
  `getPlatformDownloadAvailability` (`lib/download.ts:985`): macOS and Linux
  serve the GPUI build, Windows the Electron Alpha. Which manifest key the Mac
  GPUI download uses (the existing `releases/macos/latest/release.json` or a
  GPUI-specific key) is decided in B8; no script writes either for GPUI today.
- **Keep the previous app downloadable for one cycle** (plan 260 rollback
  rule, Q4 and Q5): a "previous version" link to the last Electron DMG and
  AppImage. The Linux one carries a note that HTML banners need it until the
  new app draws them.
- **Retire the beta card** (`components/download/new-app-beta-card.tsx`); its
  copy also says "The beta doesn't update itself yet", which is no longer true
  on the Mac.
- **Feeds:** no change. `/api/updates/gpui/` already serves macOS, and the
  Electron routes keep serving Windows and the held Mac installs.
- **Changelog:** `/api/changelog` filters by version only. Windows Electron
  already drops entries that do not name `windows`
  (`apps/desktop/src/renderer/src/lib/whats-new.ts:143-163`, with tests), so a
  GPUI `[macos]` or `[linux]` entry is not shown there.

## What the split needs

What keeping Windows on Electron while Mac and Linux switch costs, which the
owner accepted with Q1 on 2026-12-14:

- **Feeds:** Electron's Mac feed freezes at the bridge V (later Mac Electron
  releases only for held installs, each a bridge build). Windows keeps
  `updates/windows/` and its pilot route. GPUI Mac stays on `updates/gpui/macos/`.
- **Web:** the per-platform download default above; the Windows state
  (`disabled | pilot | public`) is untouched.
- **Version numbers:** one `apps/desktop/package.json` still feeds all three.
  Each Windows Alpha and each GPUI release takes the next number, so the two
  lines interleave (for example GPUI 0.39.1, Windows 0.39.2-alpha.1, GPUI
  0.39.3). That is allowed: each feed only compares within itself. The macOS
  Electron line stops at V.
- **Changelog:** macOS entries come from the GPUI app, Linux entries from the
  GPUI AppImage, Windows entries from Electron. One numeric version can have a
  `-beta.N` (macOS) and an `-alpha.1` (Linux or Windows) entry, as today.
- **Code:** `apps/desktop` keeps shipping on Windows, so D7 (Electron takes
  bug fixes only) continues until the Windows switch, and Phase 6 (delete
  Electron) waits for it. The GPUI version source stays inside `apps/desktop`
  until then.
- **Release skill:** "coordinated release" becomes GPUI macOS, GPUI Linux
  AppImage and Electron Windows Alpha.

## Version numbering and changelog

Decided (Q2): the bridge is `0.39.0` and the GPUI app `0.39.1`.

- **V (bridge) = 0.39.0:** above everything published (`0.38.4` today), so the
  switch reads as a new line. Entry `changelog/0.39.0-beta.1.md`,
  `platforms: [macos]`, saying the next update brings the new app.
- **V' (GPUI) = 0.39.1:** V plus one patch. Entries `0.39.1-beta.1`
  (`[macos]`) and `0.39.1-alpha.1` (`[linux]`).
- **Records:** `docs/releases/0.39.0.md` (bridge, macOS) and `0.39.1.md`
  (GPUI macOS and Linux) with the two source commits, as the Windows Alpha
  does. `pnpm release:record:gpui:macos` writes only a local
  `gpui-release.json` for the Mac half; publishing the download, its manifest
  and the changelog is B8.
- **The Mac changelog gate:** `scripts/validate-gpui-macos-release.mjs:64`
  finds an entry by package version without checking that it names `macos`,
  so the Linux-only `0.39.1-alpha.1` would satisfy it. B6 fixes the check.
- **Nothing else may take 0.39.0 or 0.39.1 first.** A Windows Alpha cut before
  the switch takes 0.38.5 or a number above 0.39.1, never these two.

## Rollback

Decided (Q4): the feed off plus the previous Electron download; a reverse
bridge only if slice C3 finds trouble.

- **Before V' is published:** nothing has moved. Bridges on V sit on
  Electron. Remove or fix the GPUI files.
- **After V' (macOS):** set `VIDEORC_GPUI_UPDATE_FEED` off and redeploy. Every
  GPUI route answers 404: bridges that have not swapped yet stay on Electron,
  and GPUI installs stop receiving updates (beta users included). Installs
  already on GPUI stay there and are fixed forward with a higher version, or
  go back by downloading the previous Electron DMG (kept for one cycle). The
  UI never changes the backend schema, so Electron reads the same data.
- **A reverse bridge (not built, only if C3 finds trouble):** the GPUI updater
  accepts any bundle signed by team `C2PA37RB58` with id
  `dev.theorcdev.videorc` (`crates/videorc-updater/src/signature.rs:68`). An
  Electron build published on the GPUI feed at a higher version would
  therefore install over the GPUI app. It would need its own rehearsal and an
  Electron feed at or above that version (slice E4). **The marker trap:** a
  reverse-bridge Electron build on the GPUI feed also reaches un-swapped
  bridges on 0.39.0. If it carries `bridge-to-gpui` (as B3 requires of every
  Mac Electron release), rolled-back installs keep reading the GPUI feed; if
  it does not, they return to Electron's feed, and a later re-switch needs a
  second bridge and GPUI pair (for example 0.39.3 and 0.39.4). E4 must pick
  one on purpose.
- **Linux:** point `VIDEORC_LINUX_DOWNLOAD_MANIFEST_OBJECT_KEY` back at the
  last Electron `release.json` and redeploy. Users run the old AppImage again;
  the data folder is shared.

## Readiness

Status on 2026-12-14, after the owner's answers and Neon's review. PASS has
evidence; **owed** is known work not done; **unknown** has no evidence either
way. Evidence paths are under `~/cloud-test/reports/2026-11-23-plan-260/`
unless they are repo paths. Gate ids stay stable: M24 and L10 moved to
[After the switch](#after-the-switch); M27 to M29 and L17 to L18 came from the
review.

### macOS, before the switch

| #   | Gate                                                                                                                                                                                                           | Status             | Evidence                                                                                                                                                                                | Closes it                                                 |
| --- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| M1  | Screen parity lines                                                                                                                                                                                            | PASS               | `docs/gpui/parity.md`: 1,487 of 1,487; A1 marked P604 and P1453 `deferred` (R3), as on Linux and Windows                                                                                | -                                                         |
| M2  | OS integration lines                                                                                                                                                                                           | PASS               | numbers.mjs: 54 of 54                                                                                                                                                                   | -                                                         |
| M3  | Crash survival (S4.M1) and crash notice (S4.M2)                                                                                                                                                                | PASS               | `evidence/m-crash-live/` (`5a5c7a349`), `evidence/c7-app-crash-notice/`                                                                                                                 | Repeat on the candidate (C6)                              |
| M4  | Signed, notarised GPUI app (S5.1a-SIGN)                                                                                                                                                                        | PASS               | Beta 5 RESULT.md, Part 2                                                                                                                                                                | -                                                         |
| M5  | GPUI updates itself, signed (S5.2-APP)                                                                                                                                                                         | PASS               | Beta 5 RESULT.md, Parts 3 and 4 (loopback and live feed, 0.38.3 to 0.38.4)                                                                                                              | -                                                         |
| M6  | GPUI feed live on videorc.com (S5.2-FEED)                                                                                                                                                                      | PASS               | videorc-web #211 merged 2026-12-13; route serves 0.38.4; ticked by A1                                                                                                                   | -                                                         |
| M7  | Opt-in beta (S5.4)                                                                                                                                                                                             | PASS               | GitHub prereleases beta 1 to 5; ticked by A1                                                                                                                                            | -                                                         |
| M8  | Videorc Camera from a signed GPUI app (M-VCAM)                                                                                                                                                                 | PASS               | owner hand test, `evidence/owner-build-380aca6c4/RESULT.md`                                                                                                                             | -                                                         |
| M9  | Videorc Camera hand-over from Electron's activation                                                                                                                                                            | owed               | not run; `crossover:proof` starts only the backend after the swap                                                                                                                       | C4                                                        |
| M10 | Signed bridge test: an HTML banner before the download stays on Electron; the 3 late-hold cases (quit with hold free; banner added after download stays; Restart & install relaunches into GPUI) (S5.2-BRIDGE) | owed               | ad hoc rehearsal 4/4 only (`s52-updater/bridge-rehearsal/`)                                                                                                                             | C3                                                        |
| M11 | Crossover in a clean macOS account, `crossover:proof` QUALIFYING RUN, then the swapped GPUI app launched (S5.0-X-MAC)                                                                                          | owed               | kit at `/Users/Shared/videorc-crossover/`                                                                                                                                               | **OWNER** creates the account, then C4                    |
| M12 | Data migration on a copy of a real-shaped profile                                                                                                                                                              | owed               | fixture tests only (#2984); the owner's 12-08 report of missing Electron recordings has no root cause                                                                                   | C4 with a synthetic long-lived profile, never the owner's |
| M13 | Recordings folder crosses over                                                                                                                                                                                 | owed               | not built (see above)                                                                                                                                                                   | B1 (another lane)                                         |
| M14 | Recording-studio gates on GPUI, one candidate (M-LOCAL-GATES, S5-CANDIDATE)                                                                                                                                    | owed               | `evidence/candidate-night-a4e219d2a/RESULT.md`: 41/42 plus a `smoke:rnnoise` GPUI port gap; four camera rows waived after the real-camera incident; 60-minute endurance waived for disk | C6                                                        |
| M15 | The record check skipped in the Beta 5 smoke (record and stream on the signed 0.38.4 build)                                                                                                                    | owed               | Beta 5 smoke opened Studio and About only                                                                                                                                               | C1                                                        |
| M16 | Memory leak runs                                                                                                                                                                                               | owed (in progress) | lane G8jnb; soak harness #3080                                                                                                                                                          | C2                                                        |
| M17 | VoiceOver pass over every page (M-VOICEOVER, S0.6-mac, D13)                                                                                                                                                    | owed               | none                                                                                                                                                                                    | C5, in an owner-idle window                               |
| M18 | Owner's preview verdict, docked and floating (S2.3a)                                                                                                                                                           | owed               | probes PASS on `f0ae06f04`                                                                                                                                                              | **OWNER**                                                 |
| M19 | A week on signed builds (S5.3-MAC)                                                                                                                                                                             | PASS               | owner, Q3 (2026-12-14): the signed betas used since 2026-12-08 count                                                                                                                    | -                                                         |
| M20 | Parity list at the candidate (S5.0-FINAL)                                                                                                                                                                      | owed               | last at `a4e219d2a` (draft #2998)                                                                                                                                                       | C6                                                        |
| M21 | Bridge version above the live GPUI feed                                                                                                                                                                        | owed               | `--bridge-version` checks V' > V only                                                                                                                                                   | B2                                                        |
| M22 | Release skill, scripts, workflows know a Mac-only bridge, GPUI Linux and Electron Windows (S5.2-RELEASE)                                                                                                       | owed               | `gpui.md` assumes a dark feed; `dist:desktop:release` and `release-build-macos.mjs:69` build without the marker                                                                         | B3, B5, **OWNER** approves workflow changes               |
| M23 | Web download default to GPUI on macOS                                                                                                                                                                          | owed               | no setting exists                                                                                                                                                                       | B4, **OWNER** merges                                      |
| M25 | A 404 leaves both apps quiet, re-checking and correctly worded                                                                                                                                                 | owed               | `flow.rs:382-395`, `status.rs:127-135`, `updater.ts:343-353`, `updater-status.ts:102-120`                                                                                               | B7                                                        |
| M26 | Rollback rehearsal: feed off leaves a bridge and a GPUI install quiet and correct                                                                                                                              | owed               | ad hoc 404 behaviour only                                                                                                                                                               | C3 (after B7)                                             |
| M27 | MCP clients keep working after the swap                                                                                                                                                                        | owed               | Electron configs name `Contents/Resources/videorc-mcp`; GPUI ships `Contents/MacOS/videorc-mcp`                                                                                         | B9, checked in C4                                         |
| M28 | The GPUI DMG, its download manifest and `changelog/changelog.json` can be published                                                                                                                            | owed               | no uploader does it (`gpui-release-upload.mjs:10-13`)                                                                                                                                   | B8, **OWNER** publishes                                   |
| M29 | GPUI release checks cover bundled sign-ins, required binaries (FFmpeg, ffprobe, libsrt, `videorc-mcp`) and a `macos` changelog entry                                                                           | owed               | `--release` leaves those binaries optional (`gpui-macos-bundle.mjs:149, 197, 204`); no OAuth check; `validate-gpui-macos-release.mjs:64` ignores platforms                              | B6                                                        |

### Linux, before the switch

| #   | Gate                                                                                                                                  | Status               | Evidence                                                                                                             | Closes it                           |
| --- | ------------------------------------------------------------------------------------------------------------------------------------- | -------------------- | -------------------------------------------------------------------------------------------------------------------- | ----------------------------------- |
| L1  | Screen parity lines                                                                                                                   | PASS                 | parity.md: 1,417 of 1,417                                                                                            | -                                   |
| L2  | OS integration lines                                                                                                                  | PASS                 | numbers.mjs: 35 of 35                                                                                                | -                                   |
| L3  | Plan 257 matrix on GPUI, Wayland and X11 (L-MATRIX)                                                                                   | PASS                 | checklist L-MATRIX, `evidence/linux-lmatrix-ogre/`                                                                   | Repeat on the candidate (C6)        |
| L4  | Crash survival on Linux (L-CRASH-LIVE, R5)                                                                                            | PASS                 | `evidence/linux-crash-live/README.md` (`4b963b1a5`, debug build)                                                     | Repeat on the release AppImage (C6) |
| L5  | Crossover from Electron's data (S5.0-X-LINUX)                                                                                         | PASS                 | 31/31 Wayland and X11 with rollback, `380aca6c4` and candidate `a4e219d2a` (migrated Electron profiles)              | Repeat on the candidate (C6)        |
| L6  | Linux gate on a candidate (S5-CANDIDATE-LINUX)                                                                                        | PASS (old candidate) | `a4e219d2a`, Warchief lab; some rows lab-limited `n/a`                                                               | C6 at the new candidate             |
| L7  | Text and screen reader (S0.5-linux, S0.6-linux)                                                                                       | PASS                 | queues.md lines 2425-2426                                                                                            | -                                   |
| L8  | GPUI AppImage built in CI (S5.1c)                                                                                                     | PASS                 | Beta 5 run 49311873371 (without bundled sign-ins, see L17)                                                           | -                                   |
| L9  | Owner's look at the Wayland chrome (S0.4-linux)                                                                                       | owed                 | `evidence/s0-4-linux-chrome/`                                                                                        | **OWNER**, 5 minutes                |
| L11 | Linux candidate path: GPUI AppImage through `release-linux-alpha.yml`, its validator and manifest, plus the published changelog entry | owed                 | the validator is Electron-only (`validate-linux-release-artifact.mjs:31-54`); no GPUI Linux entry was ever published | B6, B8, B5                          |
| L12 | Recordings folder crosses over, with no bridge on Linux                                                                               | owed                 | same gap as M13                                                                                                      | B1 (another lane)                   |
| L13 | HTML-banner users on Linux keep a way back                                                                                            | owed                 | decided (Q5): the Electron AppImage stays as the previous version, with a note                                       | B4                                  |
| L14 | Nightly runs in place of a week (S5.3-LINUX)                                                                                          | owed                 | decided (Q3)                                                                                                         | C7                                  |
| L15 | Memory leak runs on Linux                                                                                                             | unknown              | G8jnb runs on the Mac                                                                                                | C2                                  |
| L16 | Web download default to GPUI on Linux                                                                                                 | owed                 | Linux manifest key today points at Electron                                                                          | B4, **OWNER**                       |
| L17 | Bundled platform sign-ins in the Linux GPUI build                                                                                     | owed                 | `gpui-linux-appimage.yml` passes no `VIDEORC_BUNDLED_*` key                                                          | B6                                  |
| L18 | Crossover from an unmigrated `0.37.1-alpha.1` profile (pre-S1.4 LevelDB)                                                              | owed                 | not run                                                                                                              | C8                                  |

**Counts before the switch:** macOS 9 PASS, 19 owed (28). Linux 8 PASS,
8 owed, 1 unknown (17). Together 17 PASS, 27 owed, 1 unknown.

### After the switch

Not switch gates (owner answers Q4, Q6 and Q7, and R3).

| #   | Item                                                                                                | Due               | Slice                         |
| --- | --------------------------------------------------------------------------------------------------- | ----------------- | ----------------------------- |
| M24 | Developer ID certificate and Videorc Camera profile renewed (S5-CERT)                               | before 2027-02-01 | E1, **OWNER**                 |
| L10 | Cloud once on Linux (L-CLOUD)                                                                       | after the switch  | E2, **OWNER** sign-in on ogre |
| -   | HTML banners in the GPUI app (the page host, D15), which ends R3's hold on macOS and the Linux note | later             | E3                            |
| -   | A reverse bridge, only if C3 finds trouble                                                          | if needed         | E4                            |

## Top blockers

1. **Signed bridge proof** (M10, M11, M9, M12): the HTML-banner and late-hold
   cases and the clean-account crossover on signed builds, with the swapped
   GPUI app launched. Needs the owner's clean macOS account once.
2. **What does not cross over** (M13, L12, M27, L18): the recordings folder
   (B1, another lane), MCP configs on the Mac (B9), and real Linux users'
   unmigrated settings (C8).
3. **Nothing can publish the switch yet** (M28, M29, L11, L17): no uploader
   for the GPUI DMG, its manifest or `changelog.json` (without it the Linux
   notice never fires), Electron-only Linux validators, and no release check
   for bundled sign-ins (the Linux betas shipped without them).
4. **One candidate commit through every gate** (M14, M15, M16, M20, L3 to L6):
   the Mac gate bundle has never passed whole on one build, the Beta 5 smoke
   recorded nothing, and the leak runs are still going.
5. **Release order and rollback tooling** (M21, M22, M25, M26): the bridge
   above the live feed, Mac Electron releases always bridges, and a 404 path
   that stops both apps from checking again; plus the D13 bar and the
   owner's eyes (M17, M18, L9).

## Slices

Cut in the `cut-it` shape: each slice is one PR or one run, leaves main green,
and has a check that proves it. Phases A and B can run in parallel. C needs
B1, B2, B3, B6, B7 and B9 merged (B7 must also ride in the bridge 0.39.0); D
needs B4, B5 and B8 as well; E follows the switch.

### Phase A: paperwork

**A1. Plan 260 and the trackers follow the split. Done 2026-12-14 (PR #3093).**
Plan 260 gained D18 and amendment notes in its status, migration strategy,
D8, D17 R1, Phase 5, Phase 6, risks and STOP conditions. P604 and P1453 are
`deferred` on macOS in `docs/gpui/parity.md` (R3), and its Counts block says
1,487. S5.2-FEED and S5.4 are ticked in `progress/checklist.json` with the
Beta 5 evidence (outside the repo; backup
`checklist.json.bak-plan262-a1-20261214`).
_Done when:_ `node scripts/gpui-parity.mjs check` passes (it does: 1,534
lines, macOS 1,487 of 1,487), and `numbers.mjs --dry` no longer lists
S5.2-FEED or S5.4 as open (it does not).
Risk: low.

### Phase B: build what is missing

**B1. The recordings folder crosses over. Running on another lane (G04c8).**
Electron writes its chosen folder to the backend key `videorc.recordingsFolder`
on launch and whenever it changes (every Electron build, so the Linux Alpha
and the Mac bridge both carry it), from the stored authority entry
(`canonicalPath`, `displayName`), not `resolve()`, so a folder on an unplugged
drive still migrates. The GPUI app treats an Electron-era
`outputDirectoryHandle` in `videorc.settings` with no
`videorc.recordingsFolder` as "pick your folder again", never as a silent
fall back to the default folder: Linux users and Mac users who download the
GPUI app directly never run a bridge.
_Done when:_ unit tests cover the write, the unplugged-drive case and the
GPUI prompt; `crossover:proof` and `rehearse-gpui-linux-crossover` gain a
custom-folder step that passes; a take in the GPUI app lands in the folder
chosen in Electron.
Risk: medium (recording output path). Route: Diagnose/Implementation, fit 9,
Opus; review by Neon.

**B2. The bridge version is checked against the live GPUI feed.**
A release step reads `latest-mac.yml` from `/api/updates/gpui/` and refuses a
bridge V at or below it.
_Done when:_ a test with a fake feed at 0.38.4 refuses V=0.38.4 and accepts
0.39.0.
Risk: low. Route: Implementation, fit 8.

**B3. Every macOS Electron release after the switch is a bridge build.**
`dist:desktop:release` (`package.json:124`) and
`scripts/release-build-macos.mjs:69` run `dist:release:bridge` from 0.39.0
on, and the macOS release validator refuses a build without
`Contents/Resources/bridge-to-gpui` at or above 0.39.0.
_Done when:_ the validator test fails a 0.39.0 build without the marker and
passes one with it; both entry points name the bridge script.
Risk: low. Route: Implementation, fit 8. **OWNER** approves if a workflow
changes.

**B4. videorc-web: download default per platform.**
A per-platform app setting (macOS and Linux GPUI, Windows Electron), the
previous Electron DMG and AppImage kept for one cycle (the AppImage with the
HTML-banner note, Q5), the beta card retired, docs updated.
_Done when:_ tests cover each platform's default and the previous-version
links; Vercel preview green; production unchanged until the owner flips the
setting.
Risk: medium (production web). Route: Implementation, Opus. **OWNER** merges
and sets the environment.

**B5. The release skill and runbook learn the split (S5.2-RELEASE).**
`gpui.md` "The order" rewritten for a live feed (bridge 0.39.0 first, 0.39.1
is the switch), a Linux GPUI section (candidate, waiver record, manifest,
changelog entry), Windows unchanged, S5-CERT moved after the switch, and the
B8 publish step in place. Windows What's New filtering already exists
(`whats-new.ts:143-163`) and needs no work here.
_Done when:_ the docs PR passes `pnpm format:check`.
Risk: medium (shipping surface). Route: Release, Opus. **OWNER** approves each
workflow change.

**B6. Linux GPUI candidates and the GPUI release checks (Q8).**
`release-linux-alpha.yml` builds the GPUI AppImage with
`gpui-linux-appimage.yml`'s recipe instead of Electron's, keeping its
`VIDEORC_BUNDLED_*` secrets and Linux release preflight;
`validate-linux-release-artifact.mjs` and `generate-linux-alpha-manifest.mjs`
learn the GPUI AppImage layout (they read Electron's `linux-unpacked/` today).
The GPUI release checks on both platforms require, under `--release`, the
bundled sign-in credentials, FFmpeg, ffprobe, libsrt and `videorc-mcp`; and
`validate-gpui-macos-release.mjs` requires a changelog entry that names
`macos`. The last Electron Linux build (the previous-version link, Q5) is
the one already public, so the workflow need not keep building Electron.
_Done when:_ a dispatch on a branch produces a private GPUI candidate with
the sign-ins compiled in; a `--fake-target` publish of it gives a
`release.json` that videorc-web's Linux checks accept; the check tests refuse
a bundle with a missing binary or credential and a Linux-only entry for the
Mac.
Risk: medium (release workflow). Route: Release, Opus, Neon review. **OWNER**
approves the workflow change before it is written.

**B7. A 404 keeps both apps quiet and checking.**
GPUI: `MissingFeed` on macOS becomes a reason that keeps the background
re-check on and reads "No update right now"
(`crates/videorc-updater/src/flow.rs`, `status.rs`, `about_view.rs`).
Electron: the same in `apps/desktop/src/main/updater.ts` and
`updater-status.ts`, so un-swapped bridges recover when the feed comes back.
It rides in the bridge 0.39.0.
_Done when:_ tests on both sides cover the 404 status, its words and
`should_background_recheck` / `shouldBackgroundRecheck`.
Risk: low to medium (updater). Route: Implementation, fit 8, Neon review.

**B8. Publish the GPUI download, its manifest and the changelog.**
An owner-run uploader (or a mode of an existing one) that publishes the
signed GPUI DMG and its manifest for the Mac download (key decided here with
B4), and merges `changelog/changelog.json` with the `0.39.1-beta.1` (`macos`)
and `0.39.1-alpha.1` (`linux`) entries, with the same dry-run default,
origin order and read-back as `release:upload:gpui:macos`. Linux's public
`release.json` stays the owner-waiver path.
_Done when:_ a `--fake-target` run writes the DMG, the manifest and a
changelog that `/api/changelog` logic and the Linux notice
(`evaluateLinuxChangelog`) read as 0.39.1; it refuses Electron's keys.
Risk: medium (publication). Route: Release, Opus. **OWNER** runs it for real.

**B9. MCP configs survive the Mac swap.**
Either the GPUI bundle keeps a `Contents/Resources/videorc-mcp` (a copy or a
link, signed), or the GPUI app rewrites Electron-era client configs that name
the old path on launch. Pick the one that keeps the signature and the
packaged-app check clean.
_Done when:_ a config written by Electron 0.38.0 starts `videorc-mcp` after
a simulated swap; `check:gpui-packaged-app --release` passes.
Risk: low to medium. Route: Implementation, fit 8.

### Phase C: proofs

**C1. Record and stream on the signed Beta 5.**
On a quiet Mac, fixture devices only, device guard on: a take and a loopback
RTMP stream from the signed 0.38.4 bundle.
_Done when:_ the take passes the recording analyzer and the stream receiver
sees no gap.
Risk: low. Who: lane, when the Mac is free (never while G8jnb runs).

**C2. Leak runs closed.**
G8jnb's soak on macOS reports flat memory; one Linux soak in the Warchief lab.
_Done when:_ both soaks pass their budgets on one commit.
Risk: low. Who: G8jnb, then a Linux lane.

**C3. Signed bridge proof and rollback rehearsal (S5.2-BRIDGE).**
A signed Electron bridge build from main (test version, never uploaded) and a
signed GPUI build above it, on a loopback feed, in a clean macOS account: a
profile with an HTML banner before the download stays on Electron (R3); the
three late-hold cases; then, with B7 in both builds, the feed turned to 404
with one bridge not yet swapped and one GPUI install, and back.
_Done when:_ all three cases and both 404 cases behave as written in
`videorc-bridge-squirrel-late-hold` and this plan's Rollback section. Trouble
here is what opens E4 (Q4).
Risk: high (the hand-over). Route: Release, Opus. Needs the **OWNER**'s clean
account.

**C4. Clean-account crossover on a real-shaped profile (S5.0-X-MAC).**
`crossover:proof` with a synthetic long-lived profile (thousands of Library
rows, a custom recordings folder, scenes and image banners but no HTML
banner, Videorc Camera activated by Electron, an MCP client config written
by Electron, a test account signed in). Never the owner's profile. The proof
only starts the backend after the swap, so the run then launches the swapped
GPUI app itself.
_Done when:_ the report says `QUALIFYING RUN`; the launched GPUI app keeps
the Screen Recording and camera grants with no new prompt, Videorc Camera
works without a new approval, a take lands in the custom folder (B1), and
the MCP client still starts `videorc-mcp` (B9).
Risk: high. Route: Release, Opus.

**C5. VoiceOver (M-VOICEOVER).**
One VoiceOver pass over every page, in a window the owner names.
_Done when:_ every page's controls are read with names; gaps filed and fixed.
Risk: low. Route: UI/Product Design, Opus.

**C6. The candidate night.**
Pick the candidate commit; S5.0-FINAL; the Mac gate bundle and soaks
(M-LOCAL-GATES, S5-CANDIDATE) with fixture cameras only; the Linux gate
(S5-CANDIDATE-LINUX), crossover and crash survival on the release AppImage.
_Done when:_ every row passes or carries an owner-accepted waiver, on one
commit.
Risk: medium. Who: lane; **OWNER** gives the quiet night and the OK for the
two real-screen smokes.

**C7. Three nightly Linux runs (S5.3-LINUX, Q3).**
Plan 257's matrix and the Linux soaks on three nights at the candidate (or
its successors), in the Warchief lab.
_Done when:_ three nights pass with no new failure.
Risk: low. Who: Linux lane.

**C8. Linux crossover from an unmigrated profile.**
`rehearse-gpui-linux-crossover` gains a profile shaped like the public
`0.37.1-alpha.1` (`3aeaf6516`, before S1.4: settings only in Chromium's
LevelDB, `localStorageMigrated` false), and the GPUI AppImage must import it.
_Done when:_ the rehearsal passes on Wayland and X11 with that profile, and
no setting write is held in memory after the import.
Risk: medium. Route: Implementation, fit 8, Warchief lab.

### Phase D: release (OWNER)

**D1.** Version PR: 0.39.0 (bridge) and its changelog entry; later 0.39.1 and
its entries (B5's rules).
**D2.** Publish the bridge 0.39.0 on Electron's feed (B2 passes). Wait as long
as wanted: nothing moves.
**D3.** Publish GPUI 0.39.1 on `updates/gpui/macos/` and, with B8, as the Mac
download with its changelog entry (B4's setting): the Mac switch.
**D4.** Publish the GPUI AppImage 0.39.1 as the Linux download with its
waiver record, and the `-alpha.1` entry in `changelog.json` (B8): the Linux
switch.
**D5.** Verify both, write the release records, keep the previous Electron
downloads for one cycle, then announce.

### Phase E: after the switch

**E1. Renew the Developer ID certificate and the Videorc Camera profile (Q6).**
**OWNER**, before 2027-02-01 (`docs/releases/macos-signing.md`, "Renewal").
Agents then prove a signed GPUI build with the new certificate passes
`check:gpui-packaged-app --release --notarized` and updates over the feed.
_Done when:_ that proof passes and the profile's new date is recorded.
Risk: high if missed: after 2027-02-01 no hotfix and no new signed build
can ship.

**E2. Cloud once on Linux (L-CLOUD, Q7).** A solo cloud stream and a talk
show from ogre on the unlisted lab key, after the owner signs in there.

**E3. HTML banners in the GPUI app (the page host, D15).** Ends R3's hold on
macOS and the Linux previous-version note.

**E4. A reverse bridge, only if C3 finds trouble (Q4).**

### Size

About 17 agent slices left (B2 to B9, C1 to C8; A1 is done and B1 is on
another lane), roughly 7 to 10 lane-days with two lanes, plus one quiet night
and three Linux nights, plus the owner's steps (clean account, verdicts, the
workflow approvals, D1 to D5). With S5.3 counted from the betas (Q3), the Mac
switch could be ready in about two to three weeks; Linux follows the same
candidate.

## Owner answers (2026-12-14)

The owner answered all eight on 2026-12-14 (page `351b32da`).

| #   | Question                                                              | Answer                                                                                                                                                    |
| --- | --------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Q1  | Switch Mac and Linux now and keep Windows on Electron?                | **Yes, split.** Plan 260 D18.                                                                                                                             |
| Q2  | Version numbers for the switch?                                       | **Bridge 0.39.0, GPUI 0.39.1.**                                                                                                                           |
| Q3  | Does the week on signed builds count from the betas used since 12-08? | **Yes for Mac; nightly runs for Linux** (C7).                                                                                                             |
| Q4  | Rollback for Mac users already on GPUI?                               | **Feed off and keep the old Electron download**; a reverse bridge only if C3 finds trouble (E4).                                                          |
| Q5  | Linux users with HTML banners?                                        | **Keep the Electron AppImage as the previous version, with a note.** Owner: "noone is using this, it's ok we will build it later".                        |
| Q6  | Renew the Developer ID certificate before the bridge?                 | **Later, after the switch** (not the recommendation). S5-CERT leaves the pre-switch gates; E1 is due before 2027-02-01.                                   |
| Q7  | Cloud once on Linux?                                                  | **After the switch** (E2).                                                                                                                                |
| Q8  | Linux GPUI candidates: which workflow?                                | **Teach `release-linux-alpha.yml` to build the GPUI AppImage** (B6). It already carries the bundled sign-in secrets that `gpui-linux-appimage.yml` lacks. |

## STOP conditions

- A signed bridge case (C3) installs GPUI while an HTML banner is present, or
  stays on Electron with the hold free: stop before any release step.
- A crossover (C4) loses a setting, sign-in, recording or the folder: stop.
- The bridge V would be at or below the live GPUI feed's version: stop.
- Any step would edit Electron's Windows feed or the Windows web state: stop.
- It is 2027-01-15 and E1 (the certificate) is not done: raise it with the
  owner before any other release step.
- Any step touches the owner's real profile, `~/Movies`, `~/Downloads` or
  `~/Library` data: stop.

## Sources

- Plan 260 (`plans/260-gpui-rewrite.md`), Phase 4 and 5, D8, D15 to D17.
- `.claude/skills/videorc-release/SKILL.md` and `gpui.md`;
  `docs/releases/release-runbook.md`.
- Code: `apps/desktop/src/main/updater-bridge.ts`,
  `apps/desktop/electron-builder.bridge.cjs`,
  `apps/desktop/src/main/linux-update-notice.ts`,
  `crates/videorc-updater/src/{signature,launch}.rs`,
  `crates/videorc-app-core/src/studio/{recordings_folder,settings}.rs`,
  `scripts/lib/gpui-macos-bundle.mjs`, `scripts/lib/gpui-linux-crossover.mjs`.
- videorc-web `origin/main` `fcbcb870`: `lib/updates-route.ts`,
  `lib/download.ts`, `lib/new-app-beta.ts`, `docs/downloads.md` (231-263).
- Review: Neon G1m7q at `05caf5560`,
  `~/cloud-test/reports/2026-11-23-plan-260/reviews/plan262-neon-G1m7q-05caf5560.md`.
- Evidence: `~/cloud-test/reports/2026-11-23-plan-260/evidence/`
  (`beta5-88c0777bb`, `candidate-night-a4e219d2a`, `m-crash-live`,
  `linux-crash-live`), `briefs/shift-1203/mac-linux-switch-path-result.md`,
  `progress/checklist.json`, `progress/numbers.mjs`.
